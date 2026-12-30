use super::*;

#[test]
fn tokens_are_url_safe_and_distinct() {
    let a = random_token();
    let b = random_token();
    assert_eq!(a.len(), 43);
    assert_ne!(a, b);
    assert!(
        a.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
}

/// RFC 7636 appendix B test vector.
#[test]
fn pkce_s256_matches_the_rfc_vector() {
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    assert_eq!(
        pkce_challenge(verifier),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

#[test]
fn token_hash_is_stable_and_not_the_token() {
    let hash = token_hash("su_example");
    assert_eq!(hash, token_hash("su_example"));
    assert_ne!(hash, token_hash("su_example2"));
    assert_eq!(hash.len(), 32);
}
