//! Audit query/export/verify API: admin-only access, filtering, NDJSON
//! export, and chain verification (including tamper detection).

use std::sync::OnceLock;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::audit_chain::{genesis_hash, seal_record};
use serde_json::{Value, json};
use super_core::auth::audit::{AuditConfig, AuditLog, install_with_config};
use super_core::auth::{AuthState, install_core_auth};
use tempfile::TempDir;
use tower::util::ServiceExt;

fn install_once() -> &'static TempDir {
    static DIR: OnceLock<TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let mut prev = genesis_hash();
        let records = [
            json!({
                "schema": 1,
                "ts": "2026-12-17T00:00:01.000+08:00",
                "event": "http.request",
                "outcome": "success",
                "actor": {"id": "root", "name": "Administrator", "role": "admin", "credential": "secret"},
                "method": "POST",
                "path": "/api/v1/programs/a/start",
                "status": 200,
            }),
            json!({
                "schema": 1,
                "ts": "2026-12-17T00:00:02.000+08:00",
                "event": "auth.token_created",
                "outcome": "success",
                "detail": "needle-created",
            }),
            json!({
                "schema": 1,
                "ts": "2026-12-17T00:00:03.000+08:00",
                "event": "http.request",
                "outcome": "success",
                "actor": {"id": "root", "name": "Administrator", "role": "admin", "credential": "secret"},
                "method": "POST",
                "path": "/api/v1/programs/b/stop",
                "status": 200,
            }),
        ];
        let mut body = String::new();
        for (i, record) in records.into_iter().enumerate() {
            let (line, hash) = seal_record(i as u64 + 1, &prev, None, record);
            body.push_str(&line);
            body.push('\n');
            prev = hash;
        }
        std::fs::write(dir.path().join("audit.jsonl"), body).unwrap();
        let config = AuditConfig::for_dir(dir.path().to_path_buf());
        install_with_config(AuditLog::new(config.clone()), config);
        dir
    })
}

fn app() -> Router {
    install_once();
    install_core_auth(Router::new(), AuthState::new("secret"))
}

fn get(path: &str) -> Request<Body> {
    Request::builder()
        .uri(path)
        .header(header::AUTHORIZATION, "Bearer secret")
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn audit_api_queries_exports_and_verifies() {
    let app = app();

    // Unauthenticated access is rejected.
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/audit")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // Event filter returns only matching records.
    let response = app
        .clone()
        .oneshot(get("/api/v1/audit?event=auth.token_created"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let page: Value = serde_json::from_slice(&body).unwrap();
    let records = page["records"].as_array().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["event"], "auth.token_created");
    assert_eq!(records[0]["detail"], "needle-created");
    assert_eq!(page["total"], 1);

    // Substring + prefix filters.
    let response = app
        .clone()
        .oneshot(get("/api/v1/audit?event=http.*&q=programs%2Fa"))
        .await
        .unwrap();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let page: Value = serde_json::from_slice(&body).unwrap();
    let records = page["records"].as_array().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["path"], "/api/v1/programs/a/start");

    // Export returns NDJSON with the total in headers.
    let response = app
        .clone()
        .oneshot(get("/api/v1/audit/export?event=auth.token_created"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/x-ndjson"
    );
    assert_eq!(response.headers().get("x-audit-total").unwrap(), "1");
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8(body.to_vec()).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert!(text.contains("needle-created"));

    // Chain verifies before tampering.
    let response = app
        .clone()
        .oneshot(get("/api/v1/audit/verify"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let report: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(report["ok"], true, "{report}");
    assert!(report["chained_records"].as_u64().unwrap() >= 3);

    // Tamper with a sealed record: verification must fail.
    let dir = install_once();
    let path = dir.path().join("audit.jsonl");
    let content = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        content.replace("/programs/a/start", "/programs/a/stop"),
    )
    .unwrap();

    let response = app
        .clone()
        .oneshot(get("/api/v1/audit/verify"))
        .await
        .unwrap();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let report: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(report["ok"], false);
    let errors = report["errors"].as_array().unwrap();
    assert!(
        errors
            .iter()
            .any(|e| e["reason"].as_str().unwrap_or("").contains("hash mismatch")),
        "{report}"
    );
}
