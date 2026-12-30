use super::inject_pro_into_toml;

fn sample_generator_toml() -> String {
    String::from(
        "# Bench instance config.\n\n\
         [server]\n\
         host = \"127.0.0.1\"\n\
         port = 9002\n\
         enable_docs = false\n\n\
         [logging]\n\
         log_level = \"warn\"\n\n\
         [include]\n\
         files = [\"conf/conf.d/*.json\"]\n\n\
         # Filled by orchestrator.\n\
         # [server] auth_secret = \"\"\n\
         # [license]\n\
         # key = \"\"\n",
    )
}

#[test]
fn injects_auth_secret_under_server_not_top_level() {
    let out = inject_pro_into_toml(&sample_generator_toml(), "bench-secret", "jwt.placeholder")
        .expect("inject");
    let server = out.split("[logging]").next().unwrap();
    assert!(
        server.contains("auth_secret = \"bench-secret\""),
        "expected auth_secret in [server] block:\n{server}"
    );
    let before = out.split("[server]").next().unwrap();
    assert!(
        !before.lines().any(|l| l.trim().starts_with("auth_secret")),
        "top-level auth_secret must not appear:\n{before}"
    );
    assert!(out.contains("[license]"));
    assert!(out.contains("key = \"jwt.placeholder\""));
    assert!(out.contains("strict = true"));
}

#[test]
fn inject_is_idempotent_for_auth_secret() {
    let once = inject_pro_into_toml(&sample_generator_toml(), "s1", "k1").expect("first");
    let twice = inject_pro_into_toml(&once, "s2", "k2").expect("second");
    let live = twice
        .lines()
        .filter(|l| {
            let t = l.trim();
            t.starts_with("auth_secret") && !t.starts_with('#')
        })
        .count();
    assert_eq!(live, 1, "duplicate live auth_secret lines:\n{twice}");
    assert!(twice.contains("auth_secret = \"s2\""), "{twice}");
    assert!(twice.contains("key = \"k2\""), "{twice}");
}

#[test]
fn missing_server_section_errors() {
    let err = inject_pro_into_toml("log_level = \"warn\"\n", "s", "k").unwrap_err();
    assert!(
        err.to_string().contains("[server]"),
        "unexpected err: {err}"
    );
}
