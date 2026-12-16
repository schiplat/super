//! `super audit verify|export` — audit stream integrity and export.
//!
//! `verify` is purely local: it reads `audit.jsonl*` from the instance's audit
//! directory (no daemon, no credentials) and checks the hash chain / HMAC.
//! `export` is an Admin API call (`GET /api/v1/audit/export`).

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context as _, bail};

use crate::args::AuditCommands;
use crate::handlers::Context;

pub async fn run(ctx: &Context, action: &AuditCommands) -> anyhow::Result<()> {
    match action {
        AuditCommands::Verify {
            dir,
            hmac_key,
            hmac_key_file,
            json,
        } => verify_local(
            dir.clone(),
            hmac_key.clone(),
            hmac_key_file.clone(),
            *json,
        ),
        AuditCommands::Export {
            from,
            to,
            event,
            outcome,
            actor,
            q,
            limit,
            out,
        } => {
            export(
                ctx,
                from.as_deref(),
                to.as_deref(),
                event.as_deref(),
                outcome.as_deref(),
                actor.as_deref(),
                q.as_deref(),
                *limit,
                out.clone(),
            )
            .await
        }
    }
}

fn read_key_file(path: &std::path::Path) -> anyhow::Result<Vec<u8>> {
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read HMAC key file {}", path.display()))?;
    let key = content.trim().to_string();
    if key.is_empty() {
        bail!("HMAC key file {} is empty", path.display());
    }
    Ok(key.into_bytes())
}

/// Resolve the audit directory and HMAC key from flags, then `[audit]` /
/// `[storage]` in `$SUPER_ROOT/conf/super.toml`, then defaults.
fn resolve_local(
    dir: Option<PathBuf>,
    hmac_key: Option<String>,
    hmac_key_file: Option<PathBuf>,
) -> anyhow::Result<(PathBuf, Option<Vec<u8>>)> {
    let root = common::resolve_super_root();
    let config_path = root.join("conf/super.toml");
    let config: common::config::ServerConfig = match std::fs::read_to_string(&config_path) {
        Ok(content) => toml::from_str(&content)
            .with_context(|| format!("failed to parse {}", config_path.display()))?,
        Err(_) => Default::default(),
    };
    let storage = config.storage.resolve_under_root(&root);
    let audit = &config.audit;

    let resolved_dir = match dir {
        Some(dir) => dir,
        None => match &audit.dir {
            Some(dir) => common::resolve_storage_path(&root, dir),
            None => storage.log_dir,
        },
    };

    let key = if let Some(file) = hmac_key_file {
        Some(read_key_file(&file)?)
    } else if let Some(key) = hmac_key {
        let key = key.trim().to_string();
        if key.is_empty() {
            bail!("--hmac-key must not be empty");
        }
        Some(key.into_bytes())
    } else if let Some(file) = &audit.hmac_key_file {
        Some(read_key_file(&common::resolve_storage_path(&root, file))?)
    } else {
        audit
            .hmac_key
            .as_ref()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .map(String::into_bytes)
    };
    Ok((resolved_dir, key))
}

pub fn verify_local(
    dir: Option<PathBuf>,
    hmac_key: Option<String>,
    hmac_key_file: Option<PathBuf>,
    json_out: bool,
) -> anyhow::Result<()> {
    let (dir, key) = resolve_local(dir, hmac_key, hmac_key_file)?;
    let report = common::audit_chain::verify_dir(&dir, key.as_deref());

    if json_out {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!("Audit directory: {}", report.dir);
        println!("Files:           {}", report.files);
        println!(
            "Records:         {} ({} chained, {} legacy skipped)",
            report.records, report.chained_records, report.skipped_legacy
        );
        println!(
            "HMAC checked:    {}",
            if report.hmac_checked { "yes" } else { "no" }
        );
        if let Some(seq) = report.head_seq {
            println!(
                "Head:            seq {seq} {}",
                report.head_hash.as_deref().unwrap_or("-")
            );
        }
        if report.ok {
            println!("Result:          OK — chain intact");
        } else {
            println!(
                "Result:          FAILED — {} problem(s)",
                report.errors.len()
            );
            for err in &report.errors {
                let location = if err.file.is_empty() {
                    String::new()
                } else if err.line > 0 {
                    format!("{}:{}: ", err.file, err.line)
                } else {
                    format!("{}: ", err.file)
                };
                println!("  - {location}{}", err.reason);
            }
        }
    }

    if !report.ok {
        bail!("audit chain verification failed");
    }
    Ok(())
}

/// Parse `--from` / `--to`: unix seconds, `YYYY-MM-DD`, or RFC3339.
/// A bare date means start-of-day UTC, or end-of-day UTC when `end_of_day`.
fn parse_time(input: &str, end_of_day: bool) -> anyhow::Result<u64> {
    let s = input.trim();
    if let Ok(secs) = s.parse::<u64>() {
        return Ok(secs);
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Ok(dt.timestamp().max(0) as u64);
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let naive = if end_of_day {
            date.and_hms_opt(23, 59, 59)
        } else {
            date.and_hms_opt(0, 0, 0)
        }
        .expect("valid time");
        return Ok(naive.and_utc().timestamp().max(0) as u64);
    }
    bail!("invalid time '{input}' (use unix seconds, YYYY-MM-DD, or RFC3339)")
}

#[allow(clippy::too_many_arguments)]
async fn export(
    ctx: &Context,
    from: Option<&str>,
    to: Option<&str>,
    event: Option<&str>,
    outcome: Option<&str>,
    actor: Option<&str>,
    q: Option<&str>,
    limit: Option<usize>,
    out: Option<PathBuf>,
) -> anyhow::Result<()> {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    if let Some(from) = from {
        query.append_pair("from", &parse_time(from, false)?.to_string());
    }
    if let Some(to) = to {
        query.append_pair("to", &parse_time(to, true)?.to_string());
    }
    if let Some(event) = event {
        query.append_pair("event", event);
    }
    if let Some(outcome) = outcome {
        query.append_pair("outcome", outcome);
    }
    if let Some(actor) = actor {
        query.append_pair("actor", actor);
    }
    if let Some(q) = q {
        query.append_pair("q", q);
    }
    if let Some(limit) = limit {
        query.append_pair("limit", &limit.to_string());
    }
    let qs = query.finish();
    let base = ctx.base_url.trim_end_matches('/');
    let url = if qs.is_empty() {
        format!("{base}/api/v1/audit/export")
    } else {
        format!("{base}/api/v1/audit/export?{qs}")
    };

    let response = ctx.client.get(&url).send().await?;
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        return Err(crate::handlers::api_error_from_body(status, &body));
    }

    match out {
        Some(path) => {
            std::fs::write(&path, body.as_bytes())
                .with_context(|| format!("writing {}", path.display()))?;
            let count = body.lines().filter(|l| !l.trim().is_empty()).count();
            println!("Exported {count} audit record(s) to {}", path.display());
        }
        None => {
            std::io::stdout().write_all(body.as_bytes())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::parse_time;

    #[test]
    fn parse_time_accepts_unix_dates_and_rfc3339() {
        assert_eq!(parse_time("1700000000", false).unwrap(), 1_700_000_000);
        assert_eq!(
            parse_time("2026-12-17", false).unwrap(),
            1_797_465_600 // 2026-12-17T00:00:00Z
        );
        assert_eq!(
            parse_time("2026-12-17", true).unwrap(),
            1_797_465_600 + 86_399
        );
        assert_eq!(
            parse_time("2026-12-17T08:00:00+08:00", false).unwrap(),
            1_797_465_600
        );
        assert!(parse_time("not-a-time", false).is_err());
    }
}
