//! Keeper core — a persistent, always-on agent runtime framework.
//!
//! Core provides the durable event inbox, run worker loop, timers/scheduler, model/provider
//! layer with retries, policy/approvals, memory files, outbox with retry/DLQ delivery, audit
//! log, auth/roles, metrics, SSE bus, signed webhooks and a REST/SSE API. Applications are
//! plugged in through the [`app::App`] trait (migrations, seed, jobs, routes, tools, prompt
//! blocks, eval checks, hooks). Core contains no website/URL/news or assistant-specific logic.
pub mod agent;
pub mod api;
pub mod app;
pub mod auth;
pub mod bus;
pub mod clock;
pub mod config;
pub mod db;
pub mod evals;
pub mod metrics;
pub mod model;
pub mod policy;
pub mod rate_limit;
pub mod runtime;
pub mod secrets;
pub mod seed;
pub mod store;
pub mod tools;
pub mod webhook;
