//! Core seeding: only the policy file (apps seed their own data).
use crate::policy::Policy;
use std::path::Path;

/// Write the default `policy.toml` if it does not exist yet.
pub fn ensure_policy(data_dir: &Path) -> anyhow::Result<()> {
    let path = data_dir.join("policy.toml");
    if !path.exists() {
        std::fs::create_dir_all(data_dir).ok();
        std::fs::write(&path, Policy::DEFAULT_TOML)?;
    }
    Ok(())
}
