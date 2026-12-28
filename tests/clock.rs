use chrono::{TimeZone, Utc};
use keeper::clock::Clock;
use std::time::Duration;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

#[test]
fn manual_clock_is_stable_until_advanced() {
    let c = Clock::manual(t0());
    assert_eq!(c.now_ms(), t0().timestamp_millis());
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(c.now_ms(), t0().timestamp_millis());
    c.advance(chrono::Duration::minutes(5));
    assert_eq!(c.now_ms(), t0().timestamp_millis() + 300_000);
}

#[test]
fn set_scale_does_not_jump_time() {
    let c = Clock::scaled(t0(), 60.0);
    std::thread::sleep(Duration::from_millis(20));
    let before = c.now_ms();
    c.set_scale(0.0);
    let after = c.now_ms();
    assert!((after - before).abs() < 100, "jumped by {}", after - before);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(c.now_ms(), after, "scale 0 must freeze");
}

#[test]
fn scaled_clock_runs_fast() {
    let c = Clock::scaled(t0(), 100.0);
    std::thread::sleep(Duration::from_millis(50));
    assert!(c.now_ms() >= t0().timestamp_millis() + 2_000);
}
