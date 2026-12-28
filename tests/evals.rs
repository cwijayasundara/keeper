//! Live eval suite + dataset export against a real in-process runtime (mock provider).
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
    let rt = Runtime::start(cfg).await.unwrap();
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
            "chat_reply",
            "approval_resume",
            "goal_snapshot_deterministic",
            "feedback_loop"
        ]
    );

    let cases: Vec<Value> = evals::export_dataset(&base, None, 100).await.unwrap();
    assert!(
        cases.len() >= 3,
        "expected chat + approval + resumed runs: {}",
        cases.len()
    );
    for c in &cases {
        assert_eq!(c["case_version"], 1);
        assert!(c["run_id"].as_str().is_some());
        assert!(c["expected"]["status"].as_str().is_some());
        assert!(c["expected"]["tools_used"].is_array());
        assert!(c["steps"].is_array());
        assert!(c["input"]["trigger"].is_string());
    }
    let reminded: Vec<&Value> = cases
        .iter()
        .filter(|c| {
            c["expected"]["tools_used"]
                .as_array()
                .map(|t| t.iter().any(|n| n == "send_reminder"))
                .unwrap_or(false)
        })
        .collect();
    assert!(
        !reminded.is_empty(),
        "approval-resumed send_reminder run should be exported: {cases:#?}"
    );
    // the deferred run carries the pending approval decision in its expected card
    assert!(
        cases.iter().any(|c| c["expected"]["outcome"] == "deferred"),
        "deferred approval run missing: {cases:#?}"
    );
}
