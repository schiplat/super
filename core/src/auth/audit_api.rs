//! Admin-only audit query API over the JSONL stream (`logs/audit.jsonl*`).
//!
//! Read-only: queries and exports scan the rotated segments plus the active
//! file, newest first. Integrity verification reuses the same chain rules as
//! `super audit verify`.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use axum::{
    Json,
    extract::Query,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use common::audit_chain::list_jsonl_files;
use serde::Deserialize;
use serde_json::{Value, json};

use super::audit;

#[derive(Debug, Default, Deserialize)]
pub struct AuditQueryParams {
    /// Unix seconds (inclusive lower bound on `ts`).
    pub from: Option<u64>,
    /// Unix seconds (inclusive upper bound on `ts`).
    pub to: Option<u64>,
    /// Exact event name, or a prefix ending with `*` (e.g. `auth.*`).
    pub event: Option<String>,
    /// Exact outcome (`success`, `failure`, `denied`, `warning`, `error`, `info`).
    pub outcome: Option<String>,
    /// Case-insensitive substring of the actor name (or exact actor id).
    pub actor: Option<String>,
    /// Case-insensitive substring over the whole record.
    pub q: Option<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

fn error(status: StatusCode, message: &str) -> Response {
    (
        status,
        Json(json!({ "status": "error", "message": message })),
    )
        .into_response()
}

fn record_ts(record: &Value) -> Option<u64> {
    let ts = record.get("ts")?.as_str()?;
    chrono::DateTime::parse_from_rfc3339(ts)
        .ok()
        .map(|dt| dt.timestamp().max(0) as u64)
}

fn non_empty(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn matches(record: &Value, raw_lower: &str, params: &AuditQueryParams) -> bool {
    if params.from.is_some() || params.to.is_some() {
        let Some(ts) = record_ts(record) else {
            return false;
        };
        if params.from.is_some_and(|from| ts < from) {
            return false;
        }
        if params.to.is_some_and(|to| ts > to) {
            return false;
        }
    }
    if let Some(filter) = non_empty(&params.event) {
        let event = record.get("event").and_then(Value::as_str).unwrap_or("");
        match filter.strip_suffix('*') {
            Some(prefix) => {
                if !event.starts_with(prefix) {
                    return false;
                }
            }
            None => {
                if event != filter {
                    return false;
                }
            }
        }
    }
    if let Some(outcome) = non_empty(&params.outcome)
        && record.get("outcome").and_then(Value::as_str) != Some(outcome)
    {
        return false;
    }
    if let Some(actor) = non_empty(&params.actor) {
        let actor_lower = actor.to_lowercase();
        let name = record
            .get("actor")
            .and_then(|a| a.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let id = record
            .get("actor")
            .and_then(|a| a.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !name.to_lowercase().contains(&actor_lower) && !id.eq_ignore_ascii_case(actor) {
            return false;
        }
    }
    if let Some(q) = non_empty(&params.q)
        && !raw_lower.contains(&q.to_lowercase())
    {
        return false;
    }
    true
}

/// Scan every JSONL segment and return the newest `limit` matches after
/// skipping `offset`, plus the total match count.
fn collect(
    dir: &Path,
    params: &AuditQueryParams,
    limit: usize,
    offset: usize,
) -> std::io::Result<(Vec<Value>, usize)> {
    let cap = offset.saturating_add(limit).max(1);
    let mut ring: VecDeque<Value> = VecDeque::new();
    let mut total = 0usize;
    for path in list_jsonl_files(dir) {
        let file = File::open(&path)?;
        for line in BufReader::new(file).lines() {
            let Ok(line) = line else {
                continue;
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(record) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let raw_lower = trimmed.to_ascii_lowercase();
            if !matches(&record, &raw_lower, params) {
                continue;
            }
            total += 1;
            if ring.len() == cap {
                ring.pop_front();
            }
            ring.push_back(record);
        }
    }
    let mut records = Vec::new();
    let mut skipped = 0usize;
    for record in ring.into_iter().rev() {
        if skipped < offset {
            skipped += 1;
            continue;
        }
        if records.len() >= limit {
            break;
        }
        records.push(record);
    }
    Ok((records, total))
}

/// `GET /api/v1/audit` — newest-first page of audit records.
pub async fn list_audit(Query(params): Query<AuditQueryParams>) -> Response {
    let Some(config) = audit::installed_config() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit stream is not initialized",
        );
    };
    let limit = params.limit.unwrap_or(100).clamp(1, 500);
    let offset = params.offset.unwrap_or(0).min(1_000_000);
    match collect(&config.dir, &params, limit, offset) {
        Ok((records, total)) => Json(json!({
            "records": records,
            "total": total,
            "limit": limit,
            "offset": offset,
            "has_more": total > offset + records.len(),
        }))
        .into_response(),
        Err(e) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("cannot read audit stream: {e}"),
        ),
    }
}

/// `GET /api/v1/audit/export` — filtered NDJSON download (same filters as the
/// query endpoint, no pagination offset; newest first).
pub async fn export_audit(Query(params): Query<AuditQueryParams>) -> Response {
    let Some(config) = audit::installed_config() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit stream is not initialized",
        );
    };
    let limit = params.limit.unwrap_or(50_000).clamp(1, 200_000);
    match collect(&config.dir, &params, limit, 0) {
        Ok((records, total)) => {
            let mut body = String::new();
            for record in &records {
                body.push_str(&record.to_string());
                body.push('\n');
            }
            let filename = format!(
                "super-audit-{}.jsonl",
                chrono::Utc::now().format("%Y%m%dT%H%M%SZ")
            );
            let mut headers = HeaderMap::new();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/x-ndjson"),
            );
            if let Ok(value) =
                HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
            {
                headers.insert(header::CONTENT_DISPOSITION, value);
            }
            if let Ok(value) = HeaderValue::from_str(&total.to_string()) {
                headers.insert("x-audit-total", value);
            }
            if let Ok(value) = HeaderValue::from_str(&records.len().to_string()) {
                headers.insert("x-audit-exported", value);
            }
            (StatusCode::OK, headers, body).into_response()
        }
        Err(e) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("cannot read audit stream: {e}"),
        ),
    }
}

/// `GET /api/v1/audit/verify` — verify the chain across all segments.
pub async fn verify_audit() -> Response {
    let Some(config) = audit::installed_config() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit stream is not initialized",
        );
    };
    let report = common::audit_chain::verify_dir(&config.dir, config.hmac_key.as_deref());
    Json(report).into_response()
}
