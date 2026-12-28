use crate::agent::context;
use crate::app::AppRegistry;
use crate::bus::EventBus;
use crate::clock::Clock;
use crate::db::Db;
use crate::model::{ChatMessage, Provider, ToolCall};
use crate::policy::{Decision, Policy};
use crate::store::events::{self, ClaimedBatch, NewEvent, PRIORITY_RESUME};
use crate::store::runs::{self, NewStep, Run};
use crate::store::sessions::{self, PendingTool, Session};
use crate::store::{approvals, outbox};
use crate::tools::ToolContext;
use serde_json::json;
use sqlx::SqliteConnection;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

pub struct LoopDeps<'a> {
    pub db: &'a Db,
    pub clock: &'a Clock,
    pub provider: &'a dyn Provider,
    pub policy: &'a Policy,
    pub kill_path: &'a Path,
    pub bus: &'a EventBus,
    pub apps: Arc<AppRegistry>,
}

#[allow(clippy::large_enum_variant)]
enum Flow {
    Continue,
    Finished(Run),
}

pub async fn run_batch(deps: &LoopDeps<'_>, batch: ClaimedBatch) -> anyhow::Result<Run> {
    let now = deps.clock.now_ms();
    let session_id = batch.session_id.clone();
    let event_ids: Vec<i64> = batch.events.iter().map(|e| e.id).collect();

    // The run row was created atomically with the claim.
    let Some(run) = runs::get(deps.db, &batch.run_id).await? else {
        anyhow::bail!("claimed batch references missing run {}", batch.run_id);
    };
    let trigger = run.trigger.clone();
    let trigger_ctx = deps.apps.trigger_context(&trigger, deps.db, now).await;
    let memory_only = trigger_ctx
        .as_ref()
        .map(|c| c.memory_tools_only)
        .unwrap_or(false);
    let allow_stream = trigger_ctx.as_ref().map(|c| c.allow_stream).unwrap_or(true);
    let replace_system = trigger_ctx.as_ref().and_then(|c| c.replace_system.clone());
    let control_run = replace_system.is_some() || memory_only;
    tracing::info!(
        run_id = %run.id,
        session = %session_id,
        trigger,
        events = event_ids.len(),
        "run started"
    );
    deps.bus.publish(
        "run_started",
        json!({"run_id": run.id, "session_id": session_id, "trigger": trigger}),
    );
    sessions::touch(deps.db, &session_id, now).await?;

    let Some(mut session) = sessions::get(deps.db, &session_id).await? else {
        return terminal_failure(
            deps,
            &run,
            &session_id,
            &event_ids,
            "failed",
            "session_not_found",
            now,
        )
        .await;
    };

    // Available tools come from the app registry; denied tools are hidden entirely.
    let tools: Vec<crate::model::ToolSpec> = deps.apps.available_specs(&deps.policy, memory_only);
    let mut history = sessions::history(deps.db, &session_id, context::HISTORY_LIMIT).await?;
    let memory_text = context::memory_block(deps.db).await?;
    context::maybe_compact(
        deps.db,
        deps.provider,
        &run.id,
        &mut session,
        &mut history,
        now,
    )
    .await?;

    if let Some(pt) = PendingTool::load(&session)? {
        match resolve_pending(deps, &run, &mut history, pt, &event_ids, now, &tools).await? {
            Flow::Continue => {}
            Flow::Finished(done) => return Ok(done),
        }
    }

    // Render batch events as user messages AFTER any deferred tool results so the
    // tool-call/tool-result pairing stays valid. Control events (approval_decision, resume)
    // render to None; control runs (replaced system prompt) skip event rendering.
    if !control_run {
        let mut appended = false;
        for ev in &batch.events {
            if let Some(text) = context::render_event(ev) {
                let msg = ChatMessage::user(text);
                sessions::append_message(deps.db, &session_id, Some(&run.id), &msg, now).await?;
                history.push(msg);
                appended = true;
            }
        }
        if appended {
            deps.bus.publish(
                "message",
                json!({"session_id": session_id, "run_id": run.id}),
            );
        }
    }

    let system = match replace_system {
        Some(prompt) => prompt,
        None => {
            let blocks = deps.apps.prompt_blocks(deps.db, now).await.join("\n\n");
            context::system_prompt(now, &memory_text, session.summary.as_deref(), &blocks)
        }
    };
    let mut steps_taken = runs::model_step_count(deps.db, &run.id).await?;

    loop {
        if deps.kill_path.exists() {
            return abort_with_resume(deps, &run, &session_id, &event_ids, "kill_switch", now)
                .await;
        }
        // Interactive latency: a new human message preempts whatever run is in flight for this
        // session. Persisted work is safe; a resume event continues it after the reply.
        if events::has_pending_human_message(deps.db, &session_id).await? {
            tracing::info!(run_id = %run.id, session = %session_id, "run preempted: newer human message pending");
            return abort_with_resume(deps, &run, &session_id, &event_ids, "preempted", now).await;
        }
        let calls_last_hour = crate::policy::model_calls_last_hour(deps.db, now).await?;
        if calls_last_hour >= deps.policy.budgets.max_model_calls_per_hour {
            return terminal_failure(
                deps,
                &run,
                &session_id,
                &event_ids,
                "aborted",
                "budget_exceeded",
                now,
            )
            .await;
        }
        if deps.policy.budgets.max_cost_usd_per_day > 0.0 {
            let spent = crate::policy::cost_last_24h(deps.db, now).await?;
            if spent >= deps.policy.budgets.max_cost_usd_per_day {
                return terminal_failure(
                    deps,
                    &run,
                    &session_id,
                    &event_ids,
                    "aborted",
                    "budget_exceeded_daily",
                    now,
                )
                .await;
            }
        }
        if steps_taken >= deps.policy.budgets.max_steps_per_run as i64 {
            return terminal_failure(
                deps,
                &run,
                &session_id,
                &event_ids,
                "failed",
                "max_steps",
                now,
            )
            .await;
        }

        let req = context::request(system.clone(), history.clone(), tools.clone());
        let started = Instant::now();
        // Live token streaming: text deltas are broadcast as `message_delta` events while the
        // run is in flight (control runs such as dream never stream).
        let on_delta = |delta: &str| {
            if allow_stream && !delta.is_empty() {
                deps.bus.publish(
                    "message_delta",
                    json!({"run_id": run.id, "session_id": session_id, "delta": delta}),
                );
            }
        };
        let resp = match deps.provider.stream(&req, &on_delta).await {
            Ok(r) => r,
            Err(e) => {
                let err = format!("provider_error: {e}");
                return terminal_failure(deps, &run, &session_id, &event_ids, "failed", &err, now)
                    .await;
            }
        };
        let dur = started.elapsed().as_millis() as i64;
        let output = json!({
            "text": resp.text,
            "tool_calls": resp.tool_calls,
            "usage": {"input_tokens": resp.usage.input_tokens, "output_tokens": resp.usage.output_tokens},
        });
        runs::append_step(
            deps.db,
            &run.id,
            NewStep {
                kind: "model".into(),
                name: deps.provider.name().to_string(),
                input: Some(json!({"messages": req.messages.len()}).to_string()),
                output: Some(output.to_string()),
                outcome: Some("ok".into()),
                duration_ms: dur,
            },
            now,
        )
        .await?;
        steps_taken += 1;
        tracing::info!(
            run_id = %run.id,
            provider = deps.provider.name(),
            latency_ms = dur,
            tool_calls = resp.tool_calls.len(),
            "model call finished"
        );
        deps.bus.publish("step", json!({"run_id": run.id}));

        if resp.tool_calls.is_empty() {
            let final_text = resp.text.clone();
            let msg = ChatMessage::assistant(final_text.clone(), Vec::new());
            if control_run || final_text.trim().is_empty() {
                sessions::append_message(deps.db, &session_id, Some(&run.id), &msg, now).await?;
                deps.bus.publish(
                    "message",
                    json!({"session_id": session_id, "run_id": run.id}),
                );
                return finish_ok(deps, &run, &session_id, &event_ids, "quiet", now).await;
            }
            let outbox_id = {
                let _w = crate::db::write_guard().await;
                let mut tx = deps.db.begin_with("BEGIN IMMEDIATE").await?;
                tx_insert_message(&mut tx, &session_id, Some(&run.id), &msg, now).await?;
                let id =
                    tx_push_outbox(&mut tx, Some(&run.id), &session_id, &final_text, now).await?;
                tx.commit().await?;
                id
            };
            deps.bus.publish(
                "message",
                json!({"session_id": session_id, "run_id": run.id}),
            );
            deps.bus.publish(
                "outbox_pushed",
                json!({"id": outbox_id, "session_id": session_id, "run_id": run.id}),
            );
            return finish_ok(deps, &run, &session_id, &event_ids, "messaged", now).await;
        }

        let assistant_msg = ChatMessage::assistant(resp.text.clone(), resp.tool_calls.clone());
        match handle_calls(
            deps,
            &run,
            &session_id,
            &mut history,
            assistant_msg,
            true,
            &resp.tool_calls,
            &event_ids,
            now,
            &tools,
        )
        .await?
        {
            Flow::Continue => continue,
            Flow::Finished(done) => return Ok(done),
        }
    }
}

struct StepOut {
    msg: ChatMessage,
    step: NewStep,
    memory_changed: bool,
}

async fn execute_call(
    deps: &LoopDeps<'_>,
    run_id: &str,
    session_id: &str,
    call: &ToolCall,
    force_allow: bool,
    allowed: bool,
) -> StepOut {
    let started = Instant::now();
    if !allowed {
        // Not offered to the model. If policy denies it, say so (clearer than "unknown tool").
        let (content, outcome) = match deps.policy.evaluate(&call.name) {
            Decision::Deny(reason) => (format!("error: {reason}"), "denied"),
            _ => (format!("error: unknown tool: {}", call.name), "error"),
        };
        return StepOut {
            msg: ChatMessage::tool(call.id.clone(), call.name.clone(), content.clone()),
            step: NewStep {
                kind: "tool".into(),
                name: call.name.clone(),
                input: Some(call.args.to_string()),
                output: Some(json!({"content": content, "is_error": true}).to_string()),
                outcome: Some(outcome.into()),
                duration_ms: 0,
            },
            memory_changed: false,
        };
    }
    let decision = if force_allow {
        Decision::Allow
    } else {
        deps.policy.evaluate(&call.name)
    };
    let (content, outcome, is_err) = match decision {
        Decision::Deny(reason) => (format!("error: {reason}"), "denied", true),
        Decision::Ask => (
            "error: tool requires approval but was not deferred".to_string(),
            "denied",
            true,
        ),
        Decision::Allow => {
            let ctx = ToolContext {
                db: deps.db,
                clock: deps.clock,
                run_id,
                session_id,
                policy: deps.policy,
            };
            let res = deps.apps.execute_tool(&ctx, call).await;
            (
                res.content,
                if res.is_error { "error" } else { "ok" },
                res.is_error,
            )
        }
    };
    let dur = started.elapsed().as_millis() as i64;
    let memory_changed = deps
        .apps
        .find_tool(&call.name)
        .map(|t| t.mutates_memory())
        .unwrap_or(false);
    StepOut {
        msg: ChatMessage::tool(call.id.clone(), call.name.clone(), content.clone()),
        step: NewStep {
            kind: "tool".into(),
            name: call.name.clone(),
            input: Some(call.args.to_string()),
            output: Some(json!({"content": content, "is_error": is_err}).to_string()),
            outcome: Some(outcome.to_string()),
            duration_ms: dur,
        },
        memory_changed,
    }
}

fn denied_by_user(call: &ToolCall, reason: &str) -> StepOut {
    let content = format!("error: {reason}");
    StepOut {
        msg: ChatMessage::tool(call.id.clone(), call.name.clone(), content.clone()),
        step: NewStep {
            kind: "tool".into(),
            name: call.name.clone(),
            input: Some(call.args.to_string()),
            output: Some(json!({"content": content, "is_error": true}).to_string()),
            outcome: Some("denied".into()),
            duration_ms: 0,
        },
        memory_changed: false,
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_calls(
    deps: &LoopDeps<'_>,
    run: &Run,
    session_id: &str,
    history: &mut Vec<ChatMessage>,
    assistant_msg: ChatMessage,
    persist_assistant: bool,
    calls: &[ToolCall],
    event_ids: &[i64],
    now: i64,
    tools: &[crate::model::ToolSpec],
) -> anyhow::Result<Flow> {
    let offers = |name: &str| tools.iter().any(|t| t.name == name);
    let ask_idx = calls
        .iter()
        .position(|c| matches!(deps.policy.evaluate(&c.name), Decision::Ask));
    if let Some(i) = ask_idx {
        let gated = &calls[i];
        let approval_id = uuid::Uuid::new_v4().to_string();
        let pt = PendingTool {
            calls: calls.to_vec(),
            deferred_index: i,
            approval_id: approval_id.clone(),
        };
        let _w = crate::db::write_guard().await;
        let mut tx = deps.db.begin_with("BEGIN IMMEDIATE").await?;
        if persist_assistant {
            tx_insert_message(&mut tx, session_id, Some(&run.id), &assistant_msg, now).await?;
        }
        tx_insert_approval(&mut tx, &approval_id, session_id, &run.id, gated, now).await?;
        tx_set_pending_tool(&mut tx, session_id, Some(&pt)).await?;
        tx_insert_step(
            &mut tx,
            &run.id,
            NewStep {
                kind: "tool".into(),
                name: gated.name.clone(),
                input: Some(gated.args.to_string()),
                output: None,
                outcome: Some("deferred".into()),
                duration_ms: 0,
            },
            now,
        )
        .await?;
        tx_mark_events_done(&mut tx, event_ids).await?;
        tx_finish(
            &mut tx,
            &run.id,
            "deferred",
            Some("deferred"),
            None,
            now,
            &deps.policy.pricing,
        )
        .await?;
        tx.commit().await?;
        if persist_assistant {
            history.push(assistant_msg);
            deps.bus.publish(
                "message",
                json!({"session_id": session_id, "run_id": run.id}),
            );
        }
        deps.bus.publish("step", json!({"run_id": run.id}));
        deps.bus.publish(
            "approval_created",
            json!({"approval_id": approval_id, "session_id": session_id, "tool": gated.name}),
        );
        deps.bus.publish(
            "run_finished",
            json!({"run_id": run.id, "session_id": session_id, "status": "deferred", "outcome": "deferred"}),
        );
        let done = runs::get(deps.db, &run.id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("run vanished"))?;
        return Ok(Flow::Finished(done));
    }

    let mut outs = Vec::with_capacity(calls.len());
    let mut any_memory = false;
    for c in calls {
        let out = execute_call(deps, &run.id, session_id, c, false, offers(&c.name)).await;
        any_memory |= out.memory_changed;
        outs.push(out);
    }
    let _w = crate::db::write_guard().await;
    let mut tx = deps.db.begin_with("BEGIN IMMEDIATE").await?;
    if persist_assistant {
        tx_insert_message(&mut tx, session_id, Some(&run.id), &assistant_msg, now).await?;
    }
    for out in &outs {
        tx_insert_message(&mut tx, session_id, Some(&run.id), &out.msg, now).await?;
        tx_insert_step(&mut tx, &run.id, out.step.clone(), now).await?;
    }
    tx_touch_session(&mut tx, session_id, now).await?;
    tx.commit().await?;
    if persist_assistant {
        history.push(assistant_msg);
        deps.bus.publish(
            "message",
            json!({"session_id": session_id, "run_id": run.id}),
        );
    }
    for out in &outs {
        history.push(out.msg.clone());
    }
    deps.bus.publish("step", json!({"run_id": run.id}));
    if any_memory {
        deps.bus
            .publish("memory_changed", json!({"run_id": run.id}));
    }
    Ok(Flow::Continue)
}

async fn resolve_pending(
    deps: &LoopDeps<'_>,
    run: &Run,
    history: &mut Vec<ChatMessage>,
    pt: PendingTool,
    event_ids: &[i64],
    now: i64,
    tools: &[crate::model::ToolSpec],
) -> anyhow::Result<Flow> {
    let offers = |name: &str| tools.iter().any(|t| t.name == name);
    let session_id = run.session_id.clone();
    let approval = approvals::get(deps.db, &pt.approval_id).await?;
    let Some(approval) = approval else {
        return terminal_failure(
            deps,
            run,
            &session_id,
            event_ids,
            "failed",
            "approval_not_decided",
            now,
        )
        .await
        .map(Flow::Finished);
    };
    if approval.status == "pending" {
        return terminal_failure(
            deps,
            run,
            &session_id,
            event_ids,
            "failed",
            "approval_not_decided",
            now,
        )
        .await
        .map(Flow::Finished);
    }

    let calls = pt.calls.clone();
    let idx = pt.deferred_index.min(calls.len().saturating_sub(1));
    let mut prefix_out: Vec<StepOut> = Vec::new();
    for (i, c) in calls[..=idx].iter().enumerate() {
        let out = if i == idx {
            if approval.status == "approved" {
                execute_call(deps, &run.id, &session_id, c, true, offers(&c.name)).await
            } else {
                denied_by_user(c, "denied by user")
            }
        } else {
            match deps.policy.evaluate(&c.name) {
                Decision::Allow => {
                    execute_call(deps, &run.id, &session_id, c, false, offers(&c.name)).await
                }
                Decision::Deny(reason) => denied_by_user(c, &reason),
                Decision::Ask => denied_by_user(c, "tool now requires approval; skipped"),
            }
        };
        prefix_out.push(out);
    }

    let suffix = &calls[idx + 1..];
    let suffix_ask = suffix
        .iter()
        .position(|c| matches!(deps.policy.evaluate(&c.name), Decision::Ask));

    if let Some(j) = suffix_ask {
        let mut suffix_prefix = Vec::new();
        for c in &suffix[..j] {
            suffix_prefix
                .push(execute_call(deps, &run.id, &session_id, c, false, offers(&c.name)).await);
        }
        let gated = &suffix[j];
        let approval_id = uuid::Uuid::new_v4().to_string();
        let new_pt = PendingTool {
            calls: suffix.to_vec(),
            deferred_index: j,
            approval_id: approval_id.clone(),
        };
        let _w = crate::db::write_guard().await;
        let mut tx = deps.db.begin_with("BEGIN IMMEDIATE").await?;
        for out in prefix_out.iter().chain(suffix_prefix.iter()) {
            tx_insert_message(&mut tx, &session_id, Some(&run.id), &out.msg, now).await?;
            tx_insert_step(&mut tx, &run.id, out.step.clone(), now).await?;
        }
        tx_insert_approval(&mut tx, &approval_id, &session_id, &run.id, gated, now).await?;
        tx_set_pending_tool(&mut tx, &session_id, Some(&new_pt)).await?;
        tx_insert_step(
            &mut tx,
            &run.id,
            NewStep {
                kind: "tool".into(),
                name: gated.name.clone(),
                input: Some(gated.args.to_string()),
                output: None,
                outcome: Some("deferred".into()),
                duration_ms: 0,
            },
            now,
        )
        .await?;
        tx_mark_events_done(&mut tx, event_ids).await?;
        tx_finish(
            &mut tx,
            &run.id,
            "deferred",
            Some("deferred"),
            None,
            now,
            &deps.policy.pricing,
        )
        .await?;
        tx.commit().await?;
        for out in prefix_out.iter().chain(suffix_prefix.iter()) {
            history.push(out.msg.clone());
        }
        deps.bus.publish(
            "message",
            json!({"session_id": session_id, "run_id": run.id}),
        );
        deps.bus.publish("step", json!({"run_id": run.id}));
        deps.bus.publish(
            "approval_created",
            json!({"approval_id": approval_id, "session_id": session_id, "tool": gated.name}),
        );
        deps.bus.publish(
            "run_finished",
            json!({"run_id": run.id, "session_id": session_id, "status": "deferred", "outcome": "deferred"}),
        );
        let done = runs::get(deps.db, &run.id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("run vanished"))?;
        return Ok(Flow::Finished(done));
    }

    let mut suffix_out = Vec::new();
    for c in suffix {
        suffix_out.push(execute_call(deps, &run.id, &session_id, c, false, offers(&c.name)).await);
    }
    let mut any_memory = false;
    let _w = crate::db::write_guard().await;
    let mut tx = deps.db.begin_with("BEGIN IMMEDIATE").await?;
    for out in prefix_out.iter().chain(suffix_out.iter()) {
        any_memory |= out.memory_changed;
        tx_insert_message(&mut tx, &session_id, Some(&run.id), &out.msg, now).await?;
        tx_insert_step(&mut tx, &run.id, out.step.clone(), now).await?;
    }
    tx_set_pending_tool(&mut tx, &session_id, None).await?;
    tx_touch_session(&mut tx, &session_id, now).await?;
    tx.commit().await?;
    for out in prefix_out.iter().chain(suffix_out.iter()) {
        history.push(out.msg.clone());
    }
    deps.bus.publish(
        "message",
        json!({"session_id": session_id, "run_id": run.id}),
    );
    deps.bus.publish("step", json!({"run_id": run.id}));
    if any_memory {
        deps.bus
            .publish("memory_changed", json!({"run_id": run.id}));
    }
    Ok(Flow::Continue)
}

pub(crate) fn log_run_finished(done: &Run, wall_ms: u128) {
    if done.status == "aborted" && done.error.as_deref() == Some("preempted") {
        tracing::info!(
            run_id = %done.id,
            session = %done.session_id,
            trigger = %done.trigger,
            status = %done.status,
            error = "preempted",
            model_calls = done.model_calls,
            steps = done.steps_count,
            wall_ms = wall_ms as u64,
            "run preempted by a newer human message (resume queued)"
        );
        return;
    }
    if done.status == "done" || done.status == "deferred" {
        tracing::info!(
            run_id = %done.id,
            session = %done.session_id,
            trigger = %done.trigger,
            status = %done.status,
            outcome = ?done.outcome,
            model_calls = done.model_calls,
            steps = done.steps_count,
            wall_ms = wall_ms as u64,
            "run finished"
        );
    } else {
        tracing::warn!(
            run_id = %done.id,
            session = %done.session_id,
            trigger = %done.trigger,
            status = %done.status,
            outcome = ?done.outcome,
            error = ?done.error,
            model_calls = done.model_calls,
            steps = done.steps_count,
            wall_ms = wall_ms as u64,
            "run finished abnormally"
        );
    }
}

async fn finish_ok(
    deps: &LoopDeps<'_>,
    run: &Run,
    session_id: &str,
    event_ids: &[i64],
    outcome: &str,
    now: i64,
) -> anyhow::Result<Run> {
    let _w = crate::db::write_guard().await;
    let mut tx = deps.db.begin_with("BEGIN IMMEDIATE").await?;
    tx_mark_events_done(&mut tx, event_ids).await?;
    tx_touch_session(&mut tx, session_id, now).await?;
    tx_finish(
        &mut tx,
        &run.id,
        "done",
        Some(outcome),
        None,
        now,
        &deps.policy.pricing,
    )
    .await?;
    tx.commit().await?;
    deps.bus.publish(
        "run_finished",
        json!({"run_id": run.id, "session_id": session_id, "status": "done", "outcome": outcome}),
    );
    let done = runs::get(deps.db, &run.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("run vanished"))?;
    Ok(done)
}

async fn terminal_failure(
    deps: &LoopDeps<'_>,
    run: &Run,
    session_id: &str,
    event_ids: &[i64],
    status: &str,
    error: &str,
    now: i64,
) -> anyhow::Result<Run> {
    let body = format!("Run failed: {error}");
    let _w = crate::db::write_guard().await;
    let mut tx = deps.db.begin_with("BEGIN IMMEDIATE").await?;
    tx_mark_events_done(&mut tx, event_ids).await?;
    let outbox_id = tx_push_outbox(&mut tx, Some(&run.id), session_id, &body, now).await?;
    tx_finish(
        &mut tx,
        &run.id,
        status,
        Some("failed"),
        Some(error),
        now,
        &deps.policy.pricing,
    )
    .await?;
    tx.commit().await?;
    deps.bus.publish(
        "outbox_pushed",
        json!({"id": outbox_id, "session_id": session_id, "run_id": run.id}),
    );
    deps.bus.publish(
        "run_finished",
        json!({"run_id": run.id, "session_id": session_id, "status": status, "outcome": "failed"}),
    );
    let done = runs::get(deps.db, &run.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("run vanished"))?;
    Ok(done)
}

async fn abort_with_resume(
    deps: &LoopDeps<'_>,
    run: &Run,
    session_id: &str,
    event_ids: &[i64],
    reason: &str,
    now: i64,
) -> anyhow::Result<Run> {
    let _w = crate::db::write_guard().await;
    let mut tx = deps.db.begin_with("BEGIN IMMEDIATE").await?;
    tx_mark_events_done(&mut tx, event_ids).await?;
    tx_finish(
        &mut tx,
        &run.id,
        "aborted",
        Some("failed"),
        Some(reason),
        now,
        &deps.policy.pricing,
    )
    .await?;
    let event_id = tx_enqueue_event(
        &mut tx,
        NewEvent {
            source: "system".into(),
            kind: "resume".into(),
            session_id: Some(session_id.to_string()),
            priority: PRIORITY_RESUME,
            payload: json!({"reason": reason}),
            dedupe_key: None,
        },
        now,
    )
    .await?;
    tx.commit().await?;
    if let Some(id) = event_id {
        deps.bus
            .publish("event_enqueued", json!({"event_id": id, "kind": "resume"}));
    }
    deps.bus.publish(
        "run_finished",
        json!({"run_id": run.id, "session_id": session_id, "status": "aborted", "outcome": "failed"}),
    );
    let done = runs::get(deps.db, &run.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("run vanished"))?;
    Ok(done)
}

// --- transaction helpers (atomicity invariant: all writes in one tx) ---

async fn tx_insert_message(
    db: &mut SqliteConnection,
    session_id: &str,
    run_id: Option<&str>,
    msg: &ChatMessage,
    now: i64,
) -> anyhow::Result<()> {
    let role = serde_json::to_value(msg.role)?;
    let role = role.as_str().unwrap_or("user").to_string();
    let content = serde_json::to_string(msg)?;
    sqlx::query(
        "INSERT INTO messages(session_id, run_id, role, content, created_at) VALUES(?,?,?,?,?)",
    )
    .bind(session_id)
    .bind(run_id)
    .bind(role)
    .bind(content)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

async fn tx_insert_step(
    db: &mut SqliteConnection,
    run_id: &str,
    step: NewStep,
    now: i64,
) -> anyhow::Result<()> {
    let seq: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(seq) + 1, 0) FROM steps WHERE run_id=?")
        .bind(run_id)
        .fetch_one(&mut *db)
        .await?;
    sqlx::query(
        "INSERT INTO steps(run_id, seq, kind, name, input, output, outcome, duration_ms, created_at)
         VALUES(?,?,?,?,?,?,?,?,?)",
    )
    .bind(run_id)
    .bind(seq)
    .bind(&step.kind)
    .bind(&step.name)
    .bind(&step.input)
    .bind(&step.output)
    .bind(&step.outcome)
    .bind(step.duration_ms)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

async fn tx_insert_approval(
    db: &mut SqliteConnection,
    approval_id: &str,
    session_id: &str,
    run_id: &str,
    call: &ToolCall,
    now: i64,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO approvals(id, session_id, run_id, tool, args, status, created_at) VALUES(?,?,?,?,?,'pending',?)",
    )
    .bind(approval_id)
    .bind(session_id)
    .bind(run_id)
    .bind(&call.name)
    .bind(call.args.to_string())
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

async fn tx_set_pending_tool(
    db: &mut SqliteConnection,
    session_id: &str,
    pending: Option<&PendingTool>,
) -> anyhow::Result<()> {
    let json = match pending {
        Some(p) => Some(serde_json::to_string(p)?),
        None => None,
    };
    sqlx::query("UPDATE sessions SET pending_tool=? WHERE id=?")
        .bind(json)
        .bind(session_id)
        .execute(db)
        .await?;
    Ok(())
}

async fn tx_touch_session(
    db: &mut SqliteConnection,
    session_id: &str,
    now: i64,
) -> anyhow::Result<()> {
    sqlx::query("UPDATE sessions SET last_active_at=? WHERE id=?")
        .bind(now)
        .bind(session_id)
        .execute(db)
        .await?;
    Ok(())
}

async fn tx_mark_events_done(db: &mut SqliteConnection, event_ids: &[i64]) -> anyhow::Result<()> {
    for id in event_ids {
        sqlx::query("UPDATE events SET status='done' WHERE id=?")
            .bind(id)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

async fn tx_push_outbox(
    db: &mut SqliteConnection,
    run_id: Option<&str>,
    session_id: &str,
    body: &str,
    now: i64,
) -> anyhow::Result<i64> {
    let res = sqlx::query(
        "INSERT INTO outbox(run_id, session_id, body, status, created_at) VALUES(?,?,?,'pending',?)",
    )
    .bind(run_id)
    .bind(session_id)
    .bind(body)
    .bind(now)
    .execute(db)
    .await?;
    Ok(res.last_insert_rowid())
}

async fn tx_enqueue_event(
    db: &mut SqliteConnection,
    ev: NewEvent,
    now: i64,
) -> anyhow::Result<Option<i64>> {
    let res = sqlx::query(
        "INSERT INTO events(source, kind, session_id, priority, payload, dedupe_key, status, attempts, created_at)
         VALUES(?,?,?,?,?,?,'pending',0,?)
         ON CONFLICT(dedupe_key) DO NOTHING",
    )
    .bind(&ev.source)
    .bind(&ev.kind)
    .bind(&ev.session_id)
    .bind(ev.priority)
    .bind(serde_json::to_string(&ev.payload)?)
    .bind(&ev.dedupe_key)
    .bind(now)
    .execute(db)
    .await?;
    if res.rows_affected() == 0 {
        return Ok(None);
    }
    Ok(Some(res.last_insert_rowid()))
}

async fn tx_finish(
    db: &mut SqliteConnection,
    run_id: &str,
    status: &str,
    outcome: Option<&str>,
    error: Option<&str>,
    now: i64,
    pricing: &crate::policy::Pricing,
) -> anyhow::Result<()> {
    let steps_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM steps WHERE run_id=?")
        .bind(run_id)
        .fetch_one(&mut *db)
        .await?;
    let model_calls: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM steps WHERE run_id=? AND kind='model'")
            .bind(run_id)
            .fetch_one(&mut *db)
            .await?;
    // Token totals and cost come from the model steps' recorded usage.
    let outputs: Vec<String> = sqlx::query_scalar(
        "SELECT COALESCE(output, '') FROM steps WHERE run_id=? AND kind='model'",
    )
    .bind(run_id)
    .fetch_all(&mut *db)
    .await?;
    let (mut input_tokens, mut output_tokens) = (0i64, 0i64);
    for raw in &outputs {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw)
            && let Some(u) = v.get("usage")
        {
            input_tokens += u.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0) as i64;
            output_tokens += u.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(0) as i64;
        }
    }
    let cost_usd = crate::policy::call_cost(pricing, input_tokens, output_tokens);
    sqlx::query(
        "UPDATE runs SET status=?, outcome=?, error=?, ended_at=?, steps_count=?, model_calls=?, input_tokens=?, output_tokens=?, cost_usd=? WHERE id=?",
    )
    .bind(status)
    .bind(outcome)
    .bind(error)
    .bind(now)
    .bind(steps_count)
    .bind(model_calls)
    .bind(input_tokens)
    .bind(output_tokens)
    .bind(cost_usd)
    .bind(run_id)
    .execute(&mut *db)
    .await?;
    Ok(())
}

#[allow(dead_code)]
fn _unused(_: &Session, _: &ClaimedBatch, _: &events::Event, _: &outbox::OutboxItem) {}
