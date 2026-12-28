//! Legacy "assistant" (commitments / goals / dream) application built on `keeper-core`.
//! The core framework has no knowledge of notes, reminders, goals, dream runs or sandboxes.
pub mod app;
pub mod dream;
pub mod goals;
pub mod handlers;
pub mod sandbox;
pub mod schema;
pub mod seed;
pub mod store;
pub mod tools;

pub use app::{AssistantApp, migrate_assistant};
