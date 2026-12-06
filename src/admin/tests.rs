use super::access::aud_matches;

#[test]
fn aud_matches_rejects_unexpected_shapes() {
    assert!(!aud_matches(&serde_json::json!(123), "abc"));
    assert!(!aud_matches(&serde_json::json!(null), "abc"));
}
