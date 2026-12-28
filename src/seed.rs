use crate::clock::Clock;
use crate::db::Db;
use std::path::Path;

/// Seed the data directory with the default session, memory, notes, schedules, and policy.
/// Returns `true` when seeding happened. Implemented in Task 13.
pub async fn seed(_db: &Db, _clock: &Clock, _data_dir: &Path) -> anyhow::Result<bool> {
    Ok(false)
}
