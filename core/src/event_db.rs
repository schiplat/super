use anyhow::Context;
use common::{EventStats, ProgramEventRecord};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use uuid::Uuid;

/// Event history persistence backed by SQLite.
///
/// `events.db` is the **source of truth** for lifecycle/run history. All events
/// are recorded (not just anomalies). Retention defaults to 30 days via
/// `events_keep_days` (`0` = unlimited); pruning runs once per UTC day.
/// Queries (filter, stats, aggregation) run as SQL so large histories stay
/// efficient.
#[derive(Clone)]
pub struct EventDb {
    pool: SqlitePool,
}

/// Filters for `EventDb::query`.
#[derive(Debug, Clone, Default)]
pub struct EventQuery {
    pub program_id: Option<Uuid>,
    /// Inclusive lower bound on `ts` (Unix seconds).
    pub from: Option<u64>,
    /// Inclusive upper bound on `ts` (Unix seconds).
    pub to: Option<u64>,
    pub event_type: Option<String>,
    pub exit_code: Option<i32>,
    /// Free-text match on `msg`.
    pub q: Option<String>,
    /// Row limit.
    pub limit: Option<u32>,
    /// Offset for pagination.
    pub offset: Option<u32>,
    /// Column to sort by (whitelist — never interpolated from raw user input).
    pub sort_by: EventSortBy,
    /// Sort descending when true.
    pub sort_desc: bool,
}

/// Whitelisted sort columns for event queries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EventSortBy {
    #[default]
    Time,
    Event,
    ExitCode,
    Signal,
    RetryCount,
    Duration,
    Msg,
}

impl EventSortBy {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("event") => Self::Event,
            Some("exit_code") | Some("exit") => Self::ExitCode,
            Some("signal") => Self::Signal,
            Some("retry_count") | Some("retry") => Self::RetryCount,
            Some("duration_secs") | Some("duration") => Self::Duration,
            Some("msg") | Some("message") => Self::Msg,
            _ => Self::Time,
        }
    }

    fn sql_expr(self) -> &'static str {
        match self {
            Self::Time => "ts_ms",
            Self::Event => "event",
            Self::ExitCode => "exit_code",
            Self::Signal => "signal",
            Self::RetryCount => "retry_count",
            Self::Duration => "duration_secs",
            Self::Msg => "msg",
        }
    }
}

/// Hard cap for one query's `LIMIT`. An explicit `limit=u32::MAX` used to
/// select the whole retained table in one response; rows are retention-pruned
/// anyway, so 5000 is a generous page.
const MAX_EVENT_QUERY_LIMIT: u32 = 5000;

impl EventDb {
    /// Open (or create) the SQLite store at `path`, applying migrations.
    ///
    /// The event history is auxiliary (the bootstrap site calls it "never
    /// fatal"): if the store is corrupt or otherwise unopenable, quarantine it
    /// (rename aside) and start fresh instead of refusing to boot lifecycle
    /// supervision over optional history.
    pub async fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .with_context(|| format!("create data dir for events db: {}", parent.display()))?;
        }
        let pool = match SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(Self::connect_options(path)?)
            .await
        {
            Ok(pool) => pool,
            Err(e) => {
                tracing::error!(
                    path = %path.display(),
                    error = %e,
                    "events database unopenable; quarantining it and starting a fresh store"
                );
                Self::quarantine(path).await;
                SqlitePoolOptions::new()
                    .max_connections(1)
                    .connect_with(Self::connect_options(path)?)
                    .await
                    .context("open events database after quarantine")?
            }
        };

        // Apply embedded migrations (PRAGMA user_version tracked).
        if let Err(e) = sqlx::migrate!("./migrations").run(&pool).await {
            tracing::error!(
                path = %path.display(),
                error = %e,
                "events database migrations failed; quarantining it and starting a fresh store"
            );
            drop(pool);
            Self::quarantine(path).await;
            let pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(Self::connect_options(path)?)
                .await
                .context("open events database after migration quarantine")?;
            sqlx::migrate!("./migrations")
                .run(&pool)
                .await
                .context("run events database migrations after quarantine")?;
            Self::harden_sidecar_modes(path);
            return Ok(Self { pool });
        }

        Self::harden_sidecar_modes(path);
        Ok(Self { pool })
    }

    fn connect_options(path: &Path) -> anyhow::Result<SqliteConnectOptions> {
        Ok(
            SqliteConnectOptions::from_str(&format!("sqlite://{}", path.to_string_lossy()))?
                .create_if_missing(true)
                .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
                .synchronous(sqlx::sqlite::SqliteSynchronous::Normal)
                .busy_timeout(std::time::Duration::from_secs(5))
                .foreign_keys(true)
                // High-throughput tuning for the batch writer + query workload.
                .pragma("cache_size", "-65536") // 64 MiB shared page cache
                .pragma("journal_size_limit", "67108864") // cap WAL growth at 64 MiB
                .pragma("temp_store", "2") // sorts live in memory, not temp files
                .pragma("mmap_size", "268435456") // mmap reads for long-running queries
                .pragma("wal_autocheckpoint", "4000") // batch checkpoints instead of per-commit
                .statement_cache_capacity(256),
        ) // reuse prepared INSERT/SELECT plans
    }

    /// Move an unopenable store (plus its WAL/SHM sidecars) aside so a fresh
    /// one can be created. Best-effort: failures are logged and the original
    /// error path continues.
    async fn quarantine(path: &Path) {
        let stamp = unix_millis();
        for suffix in ["", "-wal", "-shm"] {
            let src = PathBuf::from(format!("{}{suffix}", path.to_string_lossy()));
            if !src.exists() {
                continue;
            }
            let dst = PathBuf::from(format!(
                "{}.corrupt.{stamp}{suffix}",
                path.to_string_lossy()
            ));
            if let Err(e) = tokio::fs::rename(&src, &dst).await {
                tracing::warn!(
                    from = %src.display(),
                    to = %dst.display(),
                    error = %e,
                    "could not quarantine events database file"
                );
            } else {
                tracing::warn!(
                    moved_to = %dst.display(),
                    "events database quarantined (previous history preserved in the .corrupt file)"
                );
            }
        }
    }

    fn harden_sidecar_modes(path: &Path) {
        // SQLite creates -wal/-shm with umask-derived modes, so a 0600
        // database can leave 0644 sidecars holding the same rows. Migrations
        // have run by now, which is what materializes the sidecars.
        for (failed, error) in common::sensitive_file::ensure_sqlite_owner_only(path) {
            tracing::warn!(
                path = %failed.display(),
                error = %error,
                "could not restrict SQLite file mode to 0600"
            );
        }
    }

    /// Persist a single event.
    pub async fn insert(&self, e: &ProgramEventRecord) -> anyhow::Result<()> {
        sqlx::query(
            r#"INSERT INTO events
               (program_id, program_name, ts, ts_ms, event, exit_code, signal, retry_count, duration_secs, msg)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"#,
        )
        .bind(e.program_id.map(|id| id.to_string()))
        .bind(e.program_name.as_deref())
        .bind(e.ts as i64)
        .bind(e.ts_ms as i64)
        .bind(&e.event)
        .bind(e.exit_code)
        .bind(e.signal)
        .bind(e.retry_count.map(|v| v as i64))
        .bind(e.duration_secs.map(|v| v as i64))
        .bind(&e.msg)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Insert many events in a single transaction (batch flush).
    pub async fn insert_batch(&self, events: &[ProgramEventRecord]) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        for e in events {
            sqlx::query(
                r#"INSERT INTO events
                   (program_id, program_name, ts, ts_ms, event, exit_code, signal, retry_count, duration_secs, msg)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"#,
            )
            .bind(e.program_id.map(|id| id.to_string()))
            .bind(e.program_name.as_deref())
            .bind(e.ts as i64)
            .bind(e.ts_ms as i64)
            .bind(&e.event)
            .bind(e.exit_code)
            .bind(e.signal)
            .bind(e.retry_count.map(|v| v as i64))
            .bind(e.duration_secs.map(|v| v as i64))
            .bind(&e.msg)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Query events with filters, newest first.
    pub async fn query(&self, q: &EventQuery) -> anyhow::Result<Vec<ProgramEventRecord>> {
        let mut sql = String::from(
            r#"SELECT program_id, program_name, ts, ts_ms, event, exit_code, signal,
                       retry_count, duration_secs, msg
                 FROM events
                 WHERE 1=1"#,
        );
        if q.program_id.is_some() {
            sql.push_str(" AND program_id = ?");
        }
        if q.from.is_some() {
            sql.push_str(" AND ts >= ?");
        }
        if q.to.is_some() {
            sql.push_str(" AND ts <= ?");
        }
        if q.event_type.is_some() {
            sql.push_str(" AND event = ?");
        }
        if q.exit_code.is_some() {
            sql.push_str(" AND exit_code = ?");
        }
        if q.q.is_some() {
            sql.push_str(" AND msg LIKE ?");
        }
        // Whitelisted column + direction (never format raw user strings into SQL).
        let dir = if q.sort_desc { "DESC" } else { "ASC" };
        sql.push_str(" ORDER BY ");
        sql.push_str(q.sort_by.sql_expr());
        sql.push(' ');
        sql.push_str(dir);
        // Stable tie-breakers so pages don't reshuffle.
        if q.sort_by != EventSortBy::Time {
            sql.push_str(", ts_ms ");
            sql.push_str(dir);
        }
        sql.push_str(", id ");
        sql.push_str(dir);
        // SQLite requires OFFSET to follow LIMIT: `?offset=50` without a
        // limit is a syntax error (HTTP 500). Emit a default LIMIT when only
        // the offset is requested so pagination composes either way.
        if q.limit.is_some() || q.offset.is_some() {
            sql.push_str(" LIMIT ?");
        }
        if q.offset.is_some() {
            sql.push_str(" OFFSET ?");
        }

        // Audited for SQL injection (sqlx 0.9 SqlSafeStr): the statement is
        // assembled only from constant fragments, the whitelisted
        // `EventSortBy::sql_expr()` column and a DESC/ASC constant; every
        // user-controlled value is bound via `?` below.
        let mut qb = sqlx::query(sqlx::AssertSqlSafe(sql.as_str()));
        if let Some(pid) = q.program_id {
            qb = qb.bind(pid.to_string());
        }
        if let Some(from) = q.from {
            qb = qb.bind(from as i64);
        }
        if let Some(to) = q.to {
            qb = qb.bind(to as i64);
        }
        if let Some(et) = &q.event_type {
            qb = qb.bind(et.clone());
        }
        if let Some(code) = q.exit_code {
            qb = qb.bind(code);
        }
        if let Some(text) = &q.q {
            qb = qb.bind(format!("%{}%", text));
        }
        if q.limit.is_some() || q.offset.is_some() {
            qb = qb.bind(
                q.limit
                    .unwrap_or(MAX_EVENT_QUERY_LIMIT)
                    .min(MAX_EVENT_QUERY_LIMIT) as i64,
            );
        }
        if let Some(off) = q.offset {
            qb = qb.bind(off as i64);
        }

        let rows = qb.fetch_all(&self.pool).await?;
        Ok(rows.iter().map(row_to_event).collect())
    }

    /// Retention statistics, optionally scoped to one program.
    /// Event counts, optionally scoped to one program and a time window.
    /// Event counts, optionally scoped to one program, a time window, and the
    /// same event-type / message filters the list query accepts — so a summary
    /// always agrees with the page it is rendered next to.
    pub async fn stats(
        &self,
        program_id: Option<Uuid>,
        from: Option<u64>,
        to: Option<u64>,
        event_type: Option<&str>,
        q: Option<&str>,
    ) -> anyhow::Result<EventStats> {
        use sqlx::QueryBuilder;

        fn scope(
            builder: &mut QueryBuilder<sqlx::Sqlite>,
            program_id: Option<Uuid>,
            from: Option<u64>,
            to: Option<u64>,
            event_type: Option<&str>,
            q: Option<&str>,
        ) {
            builder.push(" WHERE 1 = 1");
            if let Some(pid) = program_id {
                builder
                    .push(" AND program_id = ")
                    .push_bind(pid.to_string());
            }
            if let Some(from) = from {
                builder.push(" AND ts >= ").push_bind(from as i64);
            }
            if let Some(to) = to {
                builder.push(" AND ts <= ").push_bind(to as i64);
            }
            if let Some(et) = event_type {
                builder.push(" AND event = ").push_bind(et.to_string());
            }
            if let Some(text) = q {
                builder
                    .push(" AND msg LIKE ")
                    .push_bind(format!("%{text}%"));
            }
        }

        let mut stats = EventStats::default();

        let mut total = QueryBuilder::new("SELECT COUNT(*) FROM events");
        scope(&mut total, program_id, from, to, event_type, q);
        stats.total = total
            .build_query_scalar::<i64>()
            .fetch_one(&self.pool)
            .await? as u64;

        let mut first = QueryBuilder::new("SELECT MIN(ts) FROM events");
        scope(&mut first, program_id, from, to, event_type, q);
        stats.first_ts = first
            .build_query_scalar::<Option<i64>>()
            .fetch_one(&self.pool)
            .await?
            .map(|v| v as u64);

        let mut last = QueryBuilder::new("SELECT MAX(ts) FROM events");
        scope(&mut last, program_id, from, to, event_type, q);
        stats.last_ts = last
            .build_query_scalar::<Option<i64>>()
            .fetch_one(&self.pool)
            .await?
            .map(|v| v as u64);

        let mut by_type = QueryBuilder::new("SELECT event, COUNT(*) AS c FROM events");
        scope(&mut by_type, program_id, from, to, event_type, q);
        by_type.push(" GROUP BY event ORDER BY c DESC");
        for row in by_type.build().fetch_all(&self.pool).await? {
            stats.by_type.push(common::EventTypeCount {
                event: row.try_get("event")?,
                count: row.try_get::<i64, _>("c")? as u64,
            });
        }
        Ok(stats)
    }

    /// Prune events older than `keep_days` (0 = keep everything). Returns the
    /// number of deleted rows.
    pub async fn prune_older_than(&self, keep_days: u64) -> anyhow::Result<u64> {
        if keep_days == 0 {
            return Ok(0);
        }
        let cutoff = chrono::Utc::now().timestamp() - (keep_days as i64) * 86_400;
        let res = sqlx::query("DELETE FROM events WHERE ts < ?")
            .bind(cutoff)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected())
    }

    /// Remove every event for a program (used on program removal).
    pub async fn delete_program(&self, program_id: Uuid) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM events WHERE program_id = ?")
            .bind(program_id.to_string())
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

fn unix_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn row_to_event(row: &sqlx::sqlite::SqliteRow) -> ProgramEventRecord {
    ProgramEventRecord {
        ts: row.get::<i64, _>("ts") as u64,
        ts_ms: row.get::<i64, _>("ts_ms") as u64,
        program_id: row
            .get::<Option<String>, _>("program_id")
            .and_then(|s| Uuid::parse_str(&s).ok()),
        program_name: row.get::<Option<String>, _>("program_name"),
        event: row.get::<String, _>("event"),
        exit_code: row.get::<Option<i64>, _>("exit_code").map(|v| v as i32),
        signal: row.get::<Option<i64>, _>("signal").map(|v| v as i32),
        retry_count: row.get::<Option<i64>, _>("retry_count").map(|v| v as u32),
        duration_secs: row.get::<Option<i64>, _>("duration_secs").map(|v| v as u64),
        msg: row.get::<String, _>("msg"),
    }
}
