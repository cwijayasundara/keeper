use std::process::{Command, Stdio};
use std::time::Duration;

/// Regression: Ctrl+C (SIGINT) must stop `keeper serve` even while an SSE client is connected.
#[tokio::test]
async fn sigint_exits_with_open_sse_client() {
    let dir = tempfile::tempdir().unwrap();
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_keeper"))
        .current_dir(dir.path())
        .env_remove("FIREWORKS_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .args([
            "serve",
            "--data-dir",
            dir.path().join("data").to_str().unwrap(),
            "--addr",
            &format!("127.0.0.1:{port}"),
            "--provider",
            "mock",
            "--seed",
            "false",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let client = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{port}");
    let mut ready = false;
    for _ in 0..100 {
        if client
            .get(format!("{base}/api/health"))
            .send()
            .await
            .is_ok()
        {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ready, "server did not start");
    // Hold an SSE connection open, like the console UI does.
    let sse = client
        .get(format!("{base}/api/stream"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse.status().as_u16(), 200);
    let _stream = sse.bytes_stream();

    let pid = child.id().to_string();
    let sent = Command::new("kill").args(["-INT", &pid]).status().unwrap();
    assert!(sent.success(), "failed to send SIGINT");

    let mut exited = false;
    for _ in 0..100 {
        if let Ok(Some(_)) = child.try_wait() {
            exited = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !exited {
        let _ = child.kill();
    }
    assert!(
        exited,
        "keeper serve did not exit within 5s of SIGINT with an SSE client connected"
    );
}
