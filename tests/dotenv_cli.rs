use std::process::{Command, Stdio};
use std::time::Duration;

#[tokio::test]
async fn serve_reads_api_key_from_cwd_dotenv() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), "FIREWORKS_API_KEY=from-dotenv\n").unwrap();
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_keeper"))
        .current_dir(dir.path())
        .env_remove("FIREWORKS_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .env_remove("KEEPER_PROVIDER")
        .args([
            "serve",
            "--data-dir",
            dir.path().join("data").to_str().unwrap(),
            "--addr",
            &format!("127.0.0.1:{port}"),
            "--provider",
            "auto",
            "--seed",
            "false",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let client = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{port}");
    let mut ready = false;
    for _ in 0..100 {
        if let Ok(r) = client.get(format!("{base}/api/control")).send().await
            && let Ok(v) = r.json::<serde_json::Value>().await
            && v["provider"] == "fireworks"
        {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = child.kill();
    let out = child.wait_with_output().unwrap();
    let logs = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(ready, "provider was not fireworks; logs: {logs}");
    assert!(
        logs.contains("provider=\"fireworks\""),
        "log missing provider: {logs}"
    );
    assert!(
        logs.contains("model=accounts/fireworks/models/deepseek-v4p1-flash-1214"),
        "log missing default fireworks model: {logs}"
    );
}
