//! CliSandbox driver contract, exercised with a fake CLI script (no OpenShell needed).
use chrono::{TimeZone, Utc};
use keeper::clock::Clock;
use keeper::db::{connect, migrate};
use keeper::model::ToolCall;
use keeper::policy::Policy;
use keeper::sandbox::{CliSandbox, Sandbox, spec_for};
use keeper::tools::{ToolContext, execute};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn cli_sandbox_driver_speaks_ensure_exec_destroy() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let script = dir.path().join("fake-sandbox.sh");
    std::fs::write(
        &script,
        format!(
            r#"#!/usr/bin/env python3
import json, sys
log = open({log:?}, "a")
log.write(json.dumps(sys.argv[1:]) + "\n"); log.close()
sub = sys.argv[1]
if sub == "ensure":
    sys.exit(0)
if sub == "exec":
    cmd = sys.argv[4]
    if "boom" in cmd:
        print("sandbox exploded", file=sys.stderr); sys.exit(3)
    print(json.dumps({{"stdout": "cli-out:" + cmd, "stderr": "", "exit_code": 0}})); sys.exit(0)
if sub == "destroy":
    sys.exit(0)
sys.exit(2)
"#,
            log = log.display().to_string()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let sb = CliSandbox::new(&script);
    let mut policy = Policy::default();
    policy.egress.allow_hosts = vec!["example.com".into()];
    let spec = spec_for(&policy);
    sb.ensure("keeper-main", &spec).await.unwrap();
    let out = sb.exec("keeper-main", "echo hi", 20).await.unwrap();
    assert_eq!(out.stdout, "cli-out:echo hi");
    assert_eq!(out.exit_code, 0);
    let err = sb.exec("keeper-main", "boom", 20).await.unwrap_err();
    assert!(err.to_string().contains("sandbox exploded"), "{err}");
    sb.destroy("keeper-main").await.unwrap();

    let calls: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[0][0], "ensure");
    assert_eq!(calls[0][1], "keeper-main");
    assert_eq!(
        serde_json::from_str::<Value>(calls[0][2].as_str().unwrap()).unwrap(),
        json!(spec)
    );
    assert_eq!(calls[1][0], "exec");
    assert_eq!(calls[1][2], "20");
    assert_eq!(calls[1][3], "echo hi");
    assert_eq!(calls[3][0], "destroy");
    assert_eq!(calls[3][1], "keeper-main");

    // The tool layer calls ensure() before exec() through the same contract.
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    keeper::sandbox::init(std::sync::Arc::new(CliSandbox::new(&script)));
    let clock = Clock::manual(Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap());
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "main",
        policy: &policy,
    };
    let r = execute(
        &ctx,
        &ToolCall {
            id: "c1".into(),
            name: "sandbox_exec".into(),
            args: json!({"command": "echo tool"}),
        },
    )
    .await;
    assert!(!r.is_error, "{}", r.content);
    assert!(r.content.contains("cli-out:echo tool"), "{}", r.content);
    let calls: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(calls[4][0], "ensure");
    assert_eq!(calls[5][0], "exec");
    assert!(calls[5][3].as_str().unwrap().contains("echo tool"));
}
