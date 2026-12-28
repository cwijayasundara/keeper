use keeper::bus::EventBus;
use keeper::db::{Db, connect, migrate};
use keeper::model::{ChatMessage, ToolCall};
use keeper::runtime::dispatcher::dispatch_pending;
use keeper::store::runs::NewStep;
use keeper::store::sessions::{self, PendingTool};
use keeper::store::{approvals, outbox, runs};
use serde_json::json;

async fn db() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    (dir, db)
}

#[tokio::test]
async fn session_roundtrip_and_pending_tool() {
    let (_d, db) = db().await;
    let s = sessions::create(&db, "First", 1).await.unwrap();
    assert_eq!(
        sessions::get(&db, &s.id).await.unwrap().unwrap().title,
        "First"
    );
    sessions::touch(&db, &s.id, 5).await.unwrap();
    assert_eq!(sessions::list(&db).await.unwrap().len(), 1);
    let pt = PendingTool {
        calls: vec![ToolCall {
            id: "c1".into(),
            name: "send_reminder".into(),
            args: json!({"a":1}),
        }],
        deferred_index: 0,
        approval_id: "ap1".into(),
    };
    sessions::set_pending_tool(&db, &s.id, Some(&pt))
        .await
        .unwrap();
    let got = sessions::get(&db, &s.id).await.unwrap().unwrap();
    let loaded = PendingTool::load(&got).unwrap().unwrap();
    assert_eq!(loaded.approval_id, "ap1");
    assert_eq!(loaded.calls[0].args, json!({"a":1}));
    sessions::set_pending_tool(&db, &s.id, None).await.unwrap();
    let got = sessions::get(&db, &s.id).await.unwrap().unwrap();
    assert!(PendingTool::load(&got).unwrap().is_none());
}

#[tokio::test]
async fn history_returns_last_n_oldest_first() {
    let (_d, db) = db().await;
    let s = sessions::create(&db, "t", 1).await.unwrap();
    for i in 0..5 {
        let m = if i == 2 {
            ChatMessage::assistant(
                "a",
                vec![ToolCall {
                    id: "c".into(),
                    name: "list_notes".into(),
                    args: json!({}),
                }],
            )
        } else if i == 3 {
            ChatMessage::tool("c", "list_notes", "res")
        } else {
            ChatMessage::user(format!("u{i}"))
        };
        sessions::append_message(&db, &s.id, None, &m, i)
            .await
            .unwrap();
    }
    let h = sessions::history(&db, &s.id, 3).await.unwrap();
    assert_eq!(h.len(), 3);
    assert_eq!(h[0].content, "a");
    assert_eq!(h[0].tool_calls[0].name, "list_notes");
    assert_eq!(h[1].tool_name.as_deref(), Some("list_notes"));
    assert_eq!(h[2].content, "u4");
}

#[tokio::test]
async fn runs_and_steps() {
    let (_d, db) = db().await;
    let s = sessions::create(&db, "t", 1).await.unwrap();
    let r = runs::create(&db, &s.id, "event", 10).await.unwrap();
    assert_eq!(r.status, "running");
    runs::append_step(
        &db,
        &r.id,
        NewStep {
            kind: "model".into(),
            name: "m".into(),
            input: None,
            output: None,
            outcome: Some("ok".into()),
            duration_ms: 1,
        },
        11,
    )
    .await
    .unwrap();
    runs::append_step(
        &db,
        &r.id,
        NewStep {
            kind: "tool".into(),
            name: "t".into(),
            input: None,
            output: None,
            outcome: Some("ok".into()),
            duration_ms: 2,
        },
        12,
    )
    .await
    .unwrap();
    runs::append_step(
        &db,
        &r.id,
        NewStep {
            kind: "model".into(),
            name: "m".into(),
            input: None,
            output: None,
            outcome: Some("ok".into()),
            duration_ms: 3,
        },
        13,
    )
    .await
    .unwrap();
    let steps = runs::steps(&db, &r.id).await.unwrap();
    assert_eq!(
        steps.iter().map(|x| x.seq).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert_eq!(runs::model_step_count(&db, &r.id).await.unwrap(), 2);
    runs::finish(&db, &r.id, "done", Some("messaged"), None, 20)
        .await
        .unwrap();
    let done = runs::get(&db, &r.id).await.unwrap().unwrap();
    assert_eq!(done.ended_at, Some(20));
    assert_eq!(done.steps_count, 3);
    assert_eq!(done.model_calls, 2);
    let r2 = runs::create(&db, &s.id, "event", 30).await.unwrap();
    assert_eq!(runs::interrupted(&db).await.unwrap().len(), 1);
    assert_eq!(runs::list(&db, 10).await.unwrap().len(), 2);
    assert!(runs::get(&db, "missing").await.unwrap().is_none());
    let _ = r2;
}

#[tokio::test]
async fn approval_decide_once() {
    let (_d, db) = db().await;
    let a = approvals::create(&db, "s1", "r1", "send_reminder", &json!({"c":"x"}), 1)
        .await
        .unwrap();
    assert_eq!(
        approvals::pending_for_session(&db, "s1")
            .await
            .unwrap()
            .unwrap()
            .id,
        a.id
    );
    assert_eq!(approvals::pending(&db).await.unwrap().len(), 1);
    let decided = approvals::decide(&db, &a.id, "approved", 2).await.unwrap();
    assert_eq!(decided.status, "approved");
    assert_eq!(decided.decided_at, Some(2));
    assert_eq!(decided.args, json!({"c":"x"}));
    assert!(
        approvals::decide(&db, &a.id, "denied", 3)
            .await
            .unwrap_err()
            .to_string()
            .contains("not pending")
    );
    assert!(approvals::decide(&db, &a.id, "maybe", 4).await.is_err());
    assert!(approvals::pending(&db).await.unwrap().is_empty());
    assert!(approvals::get(&db, &a.id).await.unwrap().is_some());
}

#[tokio::test]
async fn outbox_push_dispatch_list() {
    let (_d, db) = db().await;
    let bus = EventBus::new(16);
    let mut rx = bus.subscribe();
    outbox::push(&db, Some("r1"), "s1", "first", 1)
        .await
        .unwrap();
    outbox::push(&db, Some("r1"), "s1", "second", 2)
        .await
        .unwrap();
    let pending = outbox::pending(&db, 10).await.unwrap();
    assert_eq!(pending[0].body, "first");
    assert_eq!(pending[1].body, "second");
    assert_eq!(
        dispatch_pending(&db, &bus, 3, &Default::default())
            .await
            .unwrap(),
        2
    );
    assert!(outbox::pending(&db, 10).await.unwrap().is_empty());
    let list = outbox::list(&db, 10).await.unwrap();
    assert_eq!(list[0].body, "second");
    assert_eq!(list[0].status, "delivered");
    assert_eq!(list[0].delivered_at, Some(3));
    let mut n = 0;
    while let Ok(ev) = rx.try_recv() {
        if ev.kind == "outbox_delivered" {
            n += 1;
        }
    }
    assert_eq!(n, 2);
}
