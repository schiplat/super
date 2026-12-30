use super::*;

#[test]
fn matches_event_and_program_filters() {
    let hook = EventHookConfig {
        command: "true".into(),
        url: None,
        headers: None,
        events: vec!["process_fatal".into()],
        programs: vec!["web".into()],
        r#async: true,
        timeout_secs: 5,
        id: None,
    };
    let id = uuid::Uuid::new_v4();
    let event = SystemEvent::ProcessFatal {
        program_id: id,
        program_name: "web".into(),
        pid: None,
        uptime_secs: 0,
        exit_code: None,
        signal: None,
        msg: "x".into(),
        log_tail: None,
    };
    assert!(matches_hook(&hook, &event));
    let other = SystemEvent::ProcessFatal {
        program_id: id,
        program_name: "worker".into(),
        pid: None,
        uptime_secs: 0,
        exit_code: None,
        signal: None,
        msg: "x".into(),
        log_tail: None,
    };
    assert!(!matches_hook(&hook, &other));
}

#[test]
fn health_restart_event_has_type_and_filter() {
    let id = uuid::Uuid::new_v4();
    let event = SystemEvent::HealthRestart {
        program_id: id,
        program_name: "api".into(),
        pid: Some(42),
        uptime_secs: 9,
        retry_count: 2,
        msg: "probe failed".into(),
    };
    assert_eq!(event.event_type(), "health_restart");
    assert_eq!(event.program_name(), Some("api"));

    let hook = EventHookConfig {
        command: "true".into(),
        url: None,
        headers: None,
        events: vec!["health_restart".into()],
        programs: vec!["api".into()],
        r#async: true,
        timeout_secs: 5,
        id: None,
    };
    assert!(matches_hook(&hook, &event));
    assert!(!matches_hook(&hook, &SystemEvent::SystemShutdown));
}

#[test]
fn health_restart_payload_serializes_retry_and_msg() {
    let id = uuid::Uuid::new_v4();
    let event = SystemEvent::HealthRestart {
        program_id: id,
        program_name: "api".into(),
        pid: Some(42),
        uptime_secs: 9,
        retry_count: 2,
        msg: "probe failed".into(),
    };
    let payload = build_payload(&event).unwrap();
    let v: serde_json::Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(v["event"], "health_restart");
    assert_eq!(v["program"]["name"], "api");
    assert_eq!(v["payload"]["retry_count"], 2);
    assert_eq!(v["payload"]["msg"], "probe failed");

    // Event hooks receive SUPER_RETRY_COUNT in the environment.
    let env = build_env(&event);
    assert_eq!(env.get("SUPER_RETRY_COUNT").map(String::as_str), Some("2"));
    assert_eq!(env.get("SUPER_UPTIME_SECS").map(String::as_str), Some("9"));
    assert_eq!(env.get("SUPER_PID").map(String::as_str), Some("42"));
}

/// The webhook client must reject a redirect hop that lands on a blocked
/// (link-local/metadata) address instead of following it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn webhook_client_rejects_redirect_to_metadata() {
    use std::error::Error as _;
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf);
        let _ = stream.write_all(
            b"HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    });

    let client = webhook_client(5).expect("client");
    let err = client
        .post(format!("http://{addr}/hook"))
        .body("{}")
        .send()
        .await
        .expect_err("redirect to metadata must be rejected");
    let mut chain = format!("{err}");
    let mut src: Option<&(dyn std::error::Error + 'static)> = err.source();
    while let Some(e) = src {
        chain.push_str(" / ");
        chain.push_str(&e.to_string());
        src = e.source();
    }
    assert!(
        chain.contains("redirect target rejected") || chain.contains("not allowed"),
        "unexpected error chain: {chain}"
    );
    let _ = tokio::task::spawn_blocking(move || server.join().unwrap()).await;
}
