use keeper::secrets::Secrets;

#[test]
fn parses_hosts_expands_env_and_matches_exact_host() {
    // SAFETY: test-local env var name unique to this test.
    unsafe { std::env::set_var("KEEPER_TEST_API_KEY_9F3", "sk-test-secret-value") };
    let secrets = Secrets::from_toml(
        r#"
[hosts."api.example.com"]
"Authorization" = "Bearer ${KEEPER_TEST_API_KEY_9F3}"
"X-Tenant" = "keeper"
[hosts."other.io"]
"X-Key" = "plain"
"#,
    )
    .unwrap();
    let h = secrets.headers_for_url("https://api.example.com/v1/items?x=1");
    assert_eq!(h.len(), 2);
    assert!(h.contains(&("Authorization".into(), "Bearer sk-test-secret-value".into())));
    // exact host only: subdomains and other hosts get nothing
    assert!(
        secrets
            .headers_for_url("https://evil.api.example.com/")
            .is_empty()
    );
    assert!(
        secrets
            .headers_for_url("https://api.example.com.evil.io/")
            .is_empty()
    );
    assert!(secrets.headers_for_url("not a url").is_empty());
    // redaction removes secret values from text
    let red = secrets.redact("error: sk-test-secret-value leaked");
    assert_eq!(red, "error: [redacted] leaked");
    assert!(!red.contains("sk-test-secret"));
}

#[test]
fn missing_env_var_and_bad_toml_are_errors() {
    let err =
        Secrets::from_toml("[hosts.\"x.io\"]\n\"A\" = \"${KEEPER_UNSET_VAR_XYZ}\"\n").unwrap_err();
    assert!(err.to_string().contains("unset env var"), "{err}");
    let err = Secrets::from_toml("[hosts.\"x.io\"]\n\"A\" = \"${NOPE\"\n").unwrap_err();
    assert!(err.to_string().contains("unterminated"), "{err}");
    assert!(Secrets::from_toml("hosts = 5").is_err());
}
