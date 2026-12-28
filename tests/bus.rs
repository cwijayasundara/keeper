use keeper::bus::EventBus;
use serde_json::json;

#[tokio::test]
async fn bus_publishes_in_order_and_ignores_no_receivers() {
    let bus = EventBus::new(16);
    let _ = bus.publish("before", json!({}));
    let mut rx = bus.subscribe();
    let seq = bus.publish("run_finished", json!({"run_id": "r1"}));
    assert_eq!(seq, 2);
    let ev = rx.recv().await.unwrap();
    assert_eq!((ev.seq, ev.kind.as_str()), (2, "run_finished"));
    assert_eq!(ev.payload["run_id"], "r1");
    let rx2 = bus.subscribe();
    drop(rx2);
    assert!(bus.publish("after", json!(null)) > 2);
}

#[tokio::test]
async fn bus_reports_lag_for_slow_receivers() {
    let bus = EventBus::new(2);
    let mut rx = bus.subscribe();
    for i in 0..5 {
        bus.publish("step", json!(i));
    }
    assert!(matches!(
        rx.recv().await,
        Err(tokio::sync::broadcast::error::RecvError::Lagged(_))
    ));
}
