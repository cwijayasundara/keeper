//! The real OpenShell path: CliSandbox -> scripts/openshell-shim.sh -> a running gateway.
//! Needs `openshell` and a gateway, so it is skipped by default:
//!   cargo test --test openshell_live -- --ignored
use keeper::policy::Policy;
use keeper::sandbox::{CliSandbox, Sandbox, sandbox_id_for, spec_for};

const HEAD: &str = "/80 && printf 'HEAD / HTTP/1.0\\r\\n\\r\\n' >&3 && timeout 8 head -1 <&3";

#[tokio::test]
#[ignore = "needs a running OpenShell gateway"]
async fn openshell_isolates_files_and_network() {
    let shim = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/openshell-shim.sh");
    let sb = CliSandbox::new(shim);
    // Longer than OpenShell's 19-character limit, like a real session id.
    let id = sandbox_id_for(&format!("live-test-{}-session", std::process::id()));
    let mut policy = Policy::default();
    policy.egress.allow_hosts = vec!["example.com".into()];
    let spec = spec_for(&policy);

    sb.ensure(&id, &spec).await.unwrap();
    sb.ensure(&id, &spec).await.unwrap(); // a second call must not fail
    let ok = sb.exec(&id, "echo hi", 20).await;
    let etc = sb.exec(&id, "echo x > /etc/keeper", 20).await;
    let allowed = sb
        .exec(&id, &format!("exec 3<>/dev/tcp/example.com{HEAD}"), 20)
        .await;
    let blocked = sb
        .exec(&id, &format!("exec 3<>/dev/tcp/wikipedia.org{HEAD}"), 20)
        .await;
    sb.destroy(&id).await.unwrap(); // before the asserts, so a failure leaves nothing behind

    assert_eq!(ok.unwrap().stdout, "hi\n");
    assert_ne!(etc.unwrap().exit_code, 0);
    assert!(allowed.unwrap().stdout.starts_with("HTTP/"));
    assert!(!blocked.unwrap().stdout.contains("HTTP/1.1 200"));
}
