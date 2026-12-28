//! Keeper news watcher application: UI-managed sources, deterministic polling/extraction,
//! dedupe, and a daily model-ranked HTML brief with deterministic fallback.
pub mod app;
pub mod bluesky;
pub mod digest;
pub mod eval;
pub mod follow;
pub mod handlers;
pub mod hn;
pub mod parse;
pub mod poller;
pub mod render;
pub mod schema;
pub mod seed;
pub mod settings;
pub mod store;
pub mod url;
pub mod x;

pub use app::{NewsApp, NewsConfig, migrate_news};
