use keeper::config::{
    FIREWORKS_BASE_URL, FIREWORKS_DEFAULT_MODEL, OPENAI_BASE_URL, ProviderKind, resolve_provider,
};

#[test]
fn resolve_provider_rules() {
    let fw = resolve_provider(None, "fw-key", "", None, None).unwrap();
    assert_eq!(fw.kind, ProviderKind::Fireworks);
    assert_eq!(fw.base_url, FIREWORKS_BASE_URL);
    assert_eq!(fw.model, FIREWORKS_DEFAULT_MODEL);
    assert_eq!(fw.api_key, "fw-key");

    let oa = resolve_provider(None, "", "oa-key", None, None).unwrap();
    assert_eq!(oa.kind, ProviderKind::OpenAi);
    assert_eq!(oa.base_url, OPENAI_BASE_URL);
    assert_eq!(oa.model, "gpt-4o-mini");

    let both = resolve_provider(None, "fw-key", "oa-key", None, None).unwrap();
    assert_eq!(both.kind, ProviderKind::Fireworks);

    let none = resolve_provider(None, "", "", None, None).unwrap();
    assert_eq!(none.kind, ProviderKind::Mock);
    assert_eq!(
        resolve_provider(Some("auto"), "", "", None, None)
            .unwrap()
            .kind,
        ProviderKind::Mock
    );

    assert_eq!(
        resolve_provider(Some("mock"), "fw-key", "", None, None)
            .unwrap()
            .kind,
        ProviderKind::Mock
    );

    let err = resolve_provider(Some("fireworks"), "", "", None, None).unwrap_err();
    assert!(err.contains("FIREWORKS_API_KEY"), "{err}");
    let err = resolve_provider(Some("openai"), "", "", None, None).unwrap_err();
    assert!(err.contains("OPENAI_API_KEY"), "{err}");
    assert!(resolve_provider(Some("nope"), "", "", None, None).is_err());

    let custom = resolve_provider(
        Some("fireworks"),
        "k",
        "",
        Some("http://localhost:9/v1"),
        Some("my-model"),
    )
    .unwrap();
    assert_eq!(custom.base_url, "http://localhost:9/v1");
    assert_eq!(custom.model, "my-model");
}

#[test]
fn serve_help_lists_flags() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_keeper"))
        .args(["serve", "--help"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--clock-scale",
        "--data-dir",
        "--provider",
        "--model",
        "--base-url",
    ] {
        assert!(stdout.contains(flag), "missing {flag} in: {stdout}");
    }
}

#[test]
fn core_config_defaults_and_app_profile_parsing() {
    let c = keeper::config::Config::for_data_dir("x");
    assert_eq!(c.tick_ms, 100);
    assert_eq!(c.run_workers, 4);
    assert_eq!(
        keeper::apps::Profile::parse("assistant").unwrap().name(),
        "assistant"
    );
    assert_eq!(keeper::apps::Profile::parse("news").unwrap().name(), "news");
    assert!(keeper::apps::Profile::parse("nope").is_err());
    let nc = keeper::apps::NewsConfig::default();
    assert!(!nc.allow_private_hosts);
    assert!(nc.seed_default_sources);
}
