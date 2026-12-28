use keeper::db::{connect, migrate};
use keeper::policy::{Decision, Policy, model_calls_last_hour};

#[test]
fn default_policy_values() {
    let p = Policy::default();
    assert_eq!(p.budgets.max_model_calls_per_hour, 60);
    assert_eq!(p.budgets.max_steps_per_run, 12);
    assert!(p.tools.ask.contains(&"send_reminder".to_string()));
    assert!(matches!(p.evaluate("send_reminder"), Decision::Ask));
    assert!(matches!(p.evaluate("list_notes"), Decision::Allow));
}

#[test]
fn evaluate_deny_beats_ask_and_default_allow() {
    let mut p = Policy::default();
    p.tools.ask.push("list_notes".into());
    p.tools.deny.push("list_notes".into());
    assert!(matches!(p.evaluate("list_notes"), Decision::Deny(_)));
    assert!(matches!(p.evaluate("write_memory"), Decision::Allow));
}

#[test]
fn load_missing_file_is_default() {
    let dir = tempfile::tempdir().unwrap();
    let p = Policy::load(dir.path()).unwrap();
    assert!(matches!(p.evaluate("send_reminder"), Decision::Ask));
}

#[test]
fn load_reads_toml_and_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("policy.toml"), Policy::DEFAULT_TOML).unwrap();
    let p = Policy::load(dir.path()).unwrap();
    assert_eq!(p.budgets.max_model_calls_per_hour, 60);
    assert_eq!(p.budgets.max_steps_per_run, 12);
    assert!(p.tools.ask.contains(&"send_reminder".to_string()));
    assert!(p.egress.allow_hosts.is_empty());
    let parsed: Policy = toml::from_str(&p.to_toml()).unwrap();
    assert_eq!(parsed.tools.ask, p.tools.ask);
}

#[test]
fn host_allowed_rules() {
    let mut p = Policy::default();
    assert!(!p.host_allowed("example.com", 443));
    p.egress.allow_hosts = vec!["example.com".into(), "other.io:8443".into()];
    assert!(p.host_allowed("example.com", 443));
    assert!(p.host_allowed("example.com", 80));
    assert!(!p.host_allowed("api.example.com", 443));
    assert!(p.host_allowed("other.io", 8443));
    assert!(!p.host_allowed("other.io", 443));
}

#[tokio::test]
async fn model_calls_last_hour_counts_recent_model_steps() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let now = 10_000_000i64;
    sqlx::query("INSERT INTO runs(id,session_id,trigger,status,started_at) VALUES('r1','s1','event','done',?)")
        .bind(now)
        .execute(&db)
        .await
        .unwrap();
    // Two model steps this hour, one model step 3 hours ago, one tool step this hour.
    for (kind, created) in [
        ("model", now - 1000),
        ("model", now - 1000),
        ("model", now - 10_800_000),
        ("tool", now - 1000),
    ] {
        sqlx::query(
            "INSERT INTO steps(run_id, seq, kind, name, created_at) VALUES('r1', 0, ?, 'x', ?)",
        )
        .bind(kind)
        .bind(created)
        .execute(&db)
        .await
        .unwrap();
        if kind == "model" {
            let hour = created.div_euclid(3_600_000);
            sqlx::query("INSERT INTO model_usage(hour, calls) VALUES(?, 1) ON CONFLICT(hour) DO UPDATE SET calls = calls + 1")
                .bind(hour)
                .execute(&db)
                .await
                .unwrap();
        }
    }
    assert_eq!(model_calls_last_hour(&db, now).await.unwrap(), 2);
}
