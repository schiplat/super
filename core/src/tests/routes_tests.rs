use super::sanitize_return;

#[test]
fn return_paths_stay_on_site() {
    assert_eq!(sanitize_return(None), "/");
    assert_eq!(sanitize_return(Some("/programs/x")), "/programs/x");
    assert_eq!(sanitize_return(Some("  /programs  ")), "/programs");
    // Open-redirect attempts fall back to the dashboard root.
    assert_eq!(sanitize_return(Some("//evil.example")), "/");
    assert_eq!(sanitize_return(Some("/\\evil")), "/");
    assert_eq!(sanitize_return(Some("https://evil.example")), "/");
    assert_eq!(sanitize_return(Some("javascript:alert(1)")), "/");
    assert_eq!(sanitize_return(Some("/a\nb")), "/");
}
