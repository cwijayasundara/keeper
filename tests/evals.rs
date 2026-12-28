//! Live eval suite + dataset export against a real in-process runtime (mock provider).
use keeper::apps::{NewsConfig, Profile};
use keeper::config::Config;
use keeper::evals;
use keeper::runtime::Runtime;
use serde_json::Value;

#[tokio::test]
async fn live_eval_suite_passes_and_dataset_exports_golden_cases() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        data_dir: dir.path().to_path_buf(),
        tick_ms: 10,
        clock_scale: 0.0,
        seed: true,
        ..Config::for_data_dir(dir.path())
    };
    let apps = keeper::apps::for_profile(
        Profile::News,
        NewsConfig {
            allow_private_hosts: false,
            seed_default_sources: false,
            ..Default::default()
        },
    );
    let rt = Runtime::start(cfg, apps).await.unwrap();
    let app = keeper::api::router(rt.state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let base = format!("http://{addr}");

    let checks = evals::run_evals(&base, None).await;
    assert_eq!(checks.len(), 7, "{checks:?}");
    let failed: Vec<_> = checks.iter().filter(|c| !c.passed).collect();
    assert!(failed.is_empty(), "eval failures: {failed:#?}");
    let names: Vec<&str> = checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "health",
            "metrics",
            "sse_stream",
            "settings_roundtrip",
            "sources_crud",
            "digest_html",
            "items_read_api"
        ]
    );

    let cases: Vec<Value> = evals::export_dataset(&base, None, 100).await.unwrap();
    assert!(
        !cases.is_empty(),
        "expected at least the digest run to be exported"
    );
    for c in &cases {
        assert_eq!(c["case_version"], 1);
        assert!(c["run_id"].as_str().is_some());
        assert!(c["expected"]["status"].as_str().is_some());
        assert!(c["expected"]["tools_used"].is_array());
        assert!(c["steps"].is_array());
        assert!(c["input"]["trigger"].is_string());
    }
    assert!(
        cases.iter().any(|c| c["trigger"] == "digest"),
        "digest run should be exported: {cases:#?}"
    );
}
