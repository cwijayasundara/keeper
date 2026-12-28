# Testing Keeper

Two layers: a scripted checklist you drive in the console (10–15 min), and the automated suite.

---

## 0. Start the app

**Mock mode — no API key needed** (deterministic replies; good for exploring the machinery):

```bash
# Terminal 1 — agent runtime + API (http://127.0.0.1:8787, SSE at /api/stream)
cargo run --release -- serve --provider mock --clock-scale 60

# Terminal 2 — console (http://localhost:3000)
cd ui && npm install && npm run dev        # or: npm run build && npm run start
```

Healthy start looks like: header chip shows a green **live** dot, a simulated timestamp and `×60`; Threads lists the seeded session **Keeper** (`main`) with a "Noted: …" reply in Feed within a second or two.

**Real model (Fireworks).** Put `FIREWORKS_API_KEY=...` in `./.env` and run the same command without `--provider mock` (or with `--provider auto`). `.env` is read automatically from the working directory — no shell `source` needed. The default model is `accounts/fireworks/models/deepseek-v4p1-flash-1214` at `https://api.fireworks.ai/inference/v1`. Confirm on **Control → Provider** (`fireworks`).

**Stopping:** press `Ctrl+C` once. The server handles SIGINT/SIGTERM even with live SSE clients connected and exits in under ~1 s. (If you started it via a wrapper, `pkill -f "keeper serve"` also works.) **Reset state:** stop the server and `rm -rf data` — the next start re-seeds.

Ports: API `127.0.0.1:8787`, UI `localhost:3000`. If you change the UI port, pass `--ui-origin http://localhost:<port>` so CORS and SSE are allowed. If you change the API port, set `NEXT_PUBLIC_API_BASE=http://localhost:<port>` in `ui/.env.local` and restart the UI.

---

## 1. Automated suite

```bash
cargo test                              # 139 tests: inbox, model/rig adapter, memory, policy, timers, tools, runner, approvals, runtime, dream, seed, api/SSE replay, signed webhooks + outbox retries, CLI sandbox driver, evals, dotenv, SIGINT shutdown
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cd ui && npm run build                  # TypeScript + production build
scripts/smoke.sh                        # boots the real binary (mock provider, ×60 clock) and drives 8 end-to-end steps → SMOKE PASS
N=200 scripts/bench.sh                  # release build: enqueue req/s, end-to-end runs/s, p50/p95 latency
scripts/ci.sh                           # all of the above + UI build + live keeper eval gate + dataset export → ALL CHECKS PASSED
```

Against a running server (`keeper serve --provider mock`), the eval gate is also runnable on its own:

```bash
./target/debug/keeper eval --base http://127.0.0.1:8787             # 7 live checks, exit 1 on failure
./target/debug/keeper eval-export --base http://127.0.0.1:8787 --limit 50 --out cases.jsonl
```

`scripts/smoke.sh` asserts: seed + control state, initial wake-up run, reminder → deferred approval → approve → resume → reminder recorded + outbox delivered, plain message reply, deferred step visible in a run trace, memory PUT/GET/versions + `../x.md` → 400, note edit emits `note_changed`, clock advance and kill toggle.

---

## 2. Manual scenarios (mock mode — fast, deterministic)

Run these in order from a fresh `data/` directory (see §0). Everything is on the seeded session **Keeper** / `main`.

### S1 · First wake-up and the Feed
1. Open **Feed** and **Runs** in two tabs.
2. **Expected:** one delivered message from the seeded `note_changed` event; Runs shows an `event` / `done` / `messaged` run.

### S2 · Approval flow (the `ask` path)
1. **Threads** → send `Please remind me about the pricing draft`. (Or click the starter chip.)
2. **Expected within ~1 s:**
   - Threads shows an amber **Approval required · send_reminder** card with the tool args, and the run status pill `deferred`.
   - **Runs** gains an `event` / `deferred` / `deferred` row with one tool step `deferred`; nothing was executed yet (check **World → Sent reminders**: empty).
   - While the approval is undecided, new messages for that session wait; the heartbeat can still enqueue but waits too.
3. Click **✓ Approve & resume**.
4. **Expected:** a `resume` run appears (`done`), the tool result `reminder sent for commitment: pricing draft` shows in Threads, **World → Sent reminders** gets a row, and the assistant's final text lands in **Feed**.
5. Verify double-decide is rejected: `curl -s -X POST localhost:8787/api/approvals/<id> -H 'content-type: application/json' -d '{"decision":"approved"}'` → `409 {"error":"approval … is not pending"}`.

### S3 · Deny path
1. Send `Please remind me about the pricing draft` again, then click **✕ Deny**.
2. **Expected:** no new row in World → Sent reminders; Threads shows the tool result `error: denied by user`; the run continues and replies in Feed ("Understood — I won't do that." in mock mode).

### S4 · Timers, heartbeat, silent runs
1. **Control** → click **+1 h** (or wait ~30 s at `×60`).
2. **Expected:** a new `timer` run appears in **Runs** with outcome `quiet` and **no Feed message** (the mock provider stays silent on heartbeats — the agent chose not to bother you).
3. **Timers**: the seeded `heartbeat` schedule's *Next fire* advanced by 30 simulated minutes.
4. Create your own: prompt `Check the pricing draft`, cadence *in minutes* = `60`, action *agent*, session `main` → **Schedule timer**; click **+1 h**; a `timer` run appears. **Cancel** it and confirm it is `cancelled`.

### S5 · Dream run (memory curation)
1. **Control** → **+1 day** (or **World → Inject event**: kind `dream`, payload `{}`).
2. **Expected:** **Runs** gains a `dream` / `done` / `quiet` row; open its trace — the model step's tools are only `write_memory` / `delete_memory`; no Feed message is created.

### S6 · Note edit → real-world event
1. **World → Workspace notes** → pick `call-with-sam.md`, change the text, **Save note**.
2. **Expected:** "changed — event enqueued"; the inbox table gains a `note_changed` event (`source=webhook`, priority 50, `done` after the run); a new run appears; the agent reacts (mock replies "Noted: …" → Feed).
3. **Save note** again without edits → "unchanged — no event".

### S7 · Memory + versioning
1. **Memory** → select `notes.md`, **Edit**, add a line, **Save**.
2. **Expected:** badge `v2`; **Version history** lists v2 and v1; click **v1** to view the old snapshot; `updated_by_run` badge appears when the agent (dream/tool) wrote it.
3. Create a new file `tasks/pricing.md` with markdown → appears in the file list at v1.
4. Traversal guard: `curl -s -X PUT localhost:8787/api/memory/file -H 'content-type: application/json' -d '{"path":"../x.md","content":"no"}'` → `400`.

### S8 · Inject an event / dedupe
1. **World → Inject event**: kind `webhook`, session `main`, payload `{"ping": 1}`, dedupe key `demo-1` → **Inject event** → "enqueued event N".
2. Submit the exact same form again → "deduped (event N)"; the inbox table has one row for that key.
3. Try invalid JSON in the payload → inline error, nothing sent.

### S9 · Kill switch
1. **Control** → **Engage**. Header badge turns red `kill switch engaged` (also `data/KILL` exists).
2. Send a message in **Threads** → the event stays `pending` in **World → Inbox**, no new run appears.
3. **Release** → the queued work runs. (Engaging mid-run aborts it and enqueues a `resume` event; releasing resumes from persisted history.)

### S10 · Live updates (SSE) and reconnects
1. Open **Threads** and **Runs** side by side; send a message — both update without refreshing (no polling: check the Network tab, one `/api/stream` EventSource per tab).
2. Stop the Rust server (`Ctrl+C`): the header chip flips to `reconnecting` (amber).
3. Start the server again: the chip returns to `live` within ~1 s and pages resync (a `resync` event triggers refetch).
4. Start-order race: load the UI **before** starting the API (or restart the API while a tab is open). A failed fetch shows briefly and retries with backoff; once the API is up, the SSE `resync` triggers a refetch and the page fills in **without a manual reload**.

### S11 · Threads (multi-session)
1. **Threads → + New thread** → send a message.
2. **Expected:** the session appears in the sidebar; World → Inbox shows the event carrying that new session id; Runs shows the run for it. A message without a session (World → Inject event, blank session, kind `message`, payload `{"text":"hi"}`) creates its own thread named after the text.

### S12 · Budgets / terminal failures (optional)
- Edit `data/policy.toml` → `max_steps_per_run = 1`, restart, ask for something needing tools with a real model: the run ends `failed` / `max_steps`, a `Run failed: max_steps` notice lands in Feed. Restore afterwards.
- `Runs → trace` of any failed run shows `error`, and the error field is shown in the run header.

### S13 · Real model end-to-end (Fireworks)
1. Start with `.env` key, **Control** shows provider `fireworks`.
2. Send: `I told Sam I would send the pricing draft by Friday. Please note this commitment and set a follow-up check for 60 minutes from now.`
3. **Expected:** a run with several `model` steps named `fireworks` (tools: `list_notes`, `read_note`, `write_memory`, `schedule_followup`, …), new files under **Memory** (`tasks/call-with-sam.md`, updated `MEMORY.md`), new follow-up timers, and a summary reply in **Feed**.
4. Send: `Please send Sam an external reminder about the pricing draft right now.` → **approval card** for `send_reminder` → **Approve** → resume run + row in **World → Sent reminders**.

---

## 3. Raw API checks

```bash
curl -s localhost:8787/api/health
curl -s localhost:8787/api/control
curl -s -X POST localhost:8787/api/sessions/main/messages -H 'content-type: application/json' -d '{"text":"hello"}'
curl -s 'localhost:8787/api/runs?limit=5'
curl -s localhost:8787/api/runs/<run_id>
curl -N localhost:8787/api/stream            # SSE: resync on connect, then live invalidation events
```

---

## 4. What "passing" looks like

- [ ] Header chip is `live`; Feed and Runs populated after boot.
- [ ] Reminder ask defers, approving resumes and records a reminder, denying returns `denied by user`, second decide is 409.
- [ ] Heartbeat runs are `quiet` and produce no Feed entry; timers fire on simulated time and reschedule.
- [ ] Dream runs use memory-only tools and never message you.
- [ ] Note edits emit `note_changed`; unchanged saves emit nothing.
- [ ] Memory writes bump versions and old versions are viewable; `../` paths are rejected.
- [ ] Kill switch blocks claims and releasing resumes.
- [ ] SSE updates every open tab; stop/start server flips `reconnecting` → `live` with resync.
- [ ] Ctrl+C stops the server even with browser tabs connected.
- [ ] With a real key: Control shows `fireworks`, runs show model steps and tool calls, approval/resume works.

---

### S14 · Latency: human messages are never stuck behind background work
1. With a **real model**, restart against a fresh data dir (or wait for the seeded `note_changed` scan to start on boot) and immediately send `Say hello back in one short sentence.` in Threads.
2. **Expected:** your message appears as an optimistic bubble instantly; the running scan is preempted at its next step boundary (`Runs` shows an `event` / `aborted` / `preempted` row, logged as `run preempted: newer human message pending`); your reply lands in a few seconds (1–3 model calls), then a `resume` run continues the background scan.
3. Mock mode: `POST → assistant reply` is ~5 ms end-to-end; `N=100 scripts/bench.sh` should report every bench session processed (no `database is locked` warnings in the server log).

### S15 · Web search and page reading
1. With a **real model**, send: `Search Hacker News and Wikipedia for "Model Context Protocol" and tell me in two short bullets what it is, with links.`
2. **Expected:** the reply cites Wikipedia / HN URLs. Open the run trace: tool steps `web_search` (sources `wikipedia`, `hn`) and `web_fetch` for the pages it opened, outcomes `ok`, outputs prefixed `UNTRUSTED WEB CONTENT`. Usually 3–6 s (per-source pacing ≈2 s + model calls).
3. Try a site API directly: `Search GitHub for "agent runtime rust"` → `web_search source=github`.
4. Safety checks: `curl` equivalent — ask the agent to "open http://127.0.0.1:8787/api/control" → tool result `FETCH REFUSED: 127.0.0.1 is not a public address`; `https://pastebin.com/...` → `blocked destination pastebin.com`.
5. If Bing answers with a bot check: `SEARCH FAILED: web: no results (blocked, changed page, or nothing found)` — use `github`/`wikipedia`/`hn`/`arxiv` sources or retry later.
6. Network tests for the ported util (optional): `cargo test --test web -- --ignored --nocapture`.

### S16 · Goals (goal-oriented operation)
1. Start with a fresh data dir → **Goals** tab shows two seeded goals ("Nothing I've committed to slips" tracked via `commitments_tracked` target 3, "Speak only when it matters" via `quiet_ratio` target 0.5), both initially off-track (0 progress).
2. Click **Record snapshot** on a goal → bar updates, "last snapshot" timestamp appears, **history** shows the snapshot row. Pause/Activate/Abandon change status; creating a goal with any metric from the dropdown works (unknown metric via API → 400).
3. **World** note: after the agent scans notes and writes `tasks/*.md` (or add a memory file `tasks/x.md` in Memory), `commitments_tracked` rises toward its target — metric values come from SQL, not from the model.
4. With a real model send: `Review your goals: record progress for each, and update the plan for any that are off track.` → run trace shows `list_goals` → `record_goal_progress` (value equals the DB metric) → `revise_plan` (creates `plans/<id>.md` in Memory); an `escalate` call lands in **Feed** as "⚠ Goal at risk — …".
5. **Timers** shows the seeded weekly goal review (`0 8 * * 5`). Advance the clock to Friday 08:00 → a `timer` run wakes with the review prompt.
6. Sandbox (optional): without `KEEPER_SANDBOX_URL` the model is never offered `sandbox_exec`; with a gateway URL set, run traces show `sandbox_exec` calls; `curl -X POST /api/events`-style injection works as before.

### S17 · Feedback, engagement & online evals
1. Open **Feed** after Keeper has sent a message; click **✓ Acted on** on one and **✕ Dismiss** on another → badges appear, header shows `1/2 acted on`.
2. **Control → Quality & outcomes** shows engagement ≈ 50%, tool error rate, approval rate, goals on track, cost; the counters refresh live (`outbox_feedback` SSE event).
3. Edit `notes.md` in **Memory** and save → a `memory_edit` feedback row is recorded (audit log shows `memory.written`; the dream digest will include the diff).
4. Approve or deny a pending reminder → an `approval_decision` feedback row is recorded.
5. Trigger a dream run (Control **+1 day**, or World inject `dream`): its system prompt (run trace model step input/output) now includes a *Recent user feedback* section with the edit, the acted/dismissed signals and the decision.
6. In **Goals**, the seeded goal "Check-ins earn attention" tracks `acted_on_ratio` and moves toward its 0.5 target as you rate messages.

### S18 · Token streaming & sandbox lifecycle
1. **Streaming**: restart the server with `KEEPER_MOCK_DELAY_MS=80` (mock mode) and send any message in Threads → an assistant bubble appears **live** with partial text, a cursor and "streaming…", updating chunk by chunk; when the run finishes the bubble is replaced by the persisted message (and appears in Feed). Open `/runs` → the model step still shows the full output. With Fireworks, tokens stream natively over SSE (`message_delta`) — no env var needed.
2. Confirm the SSE stream carries `event: message_delta` frames: `curl -N localhost:8787/api/stream` while sending a message (each delta is one frame with `run_id`, `session_id`, `delta`).
3. **Sandbox lifecycle**: without `KEEPER_SANDBOX_URL`, `sandbox_exec` is not offered and `POST /api/sandboxes/main/reset` returns 400. With a gateway URL, `sandbox_exec` first `PUT`s the sandbox with `policy.egress_allow_hosts` (from `policy.toml`) and `credential_hosts` (host names from `secrets.toml`, never values), then `POST`s exec; `POST /api/sandboxes/main/reset` (admin) sends `DELETE` and is audited as `sandbox.reset`; the next exec re-ensures the sandbox.

### S19 · SSE `Last-Event-ID` replay
1. Open a raw stream with curl: `curl -sN -D - localhost:8787/api/stream` → first frame is `event: resync` with `id: 0`, then every event carries a monotonic `id: <seq>`.
2. Note an event id (say `2`), stop the stream, and trigger a few events (send a message / toggle kill). Reconnect with `curl -sN -H 'Last-Event-ID: 2' localhost:8787/api/stream` → the missed events are replayed in order **before** any live event, and no `resync` frame appears.
3. Reconnect with a very old id (or `Last-Event-ID: 1` after the ring buffer overflowed — publish >1024 events, e.g. a tiny test uses capacity 2) → a single `event: resync` is emitted so clients know to refetch snapshots.
4. In the browser console Network tab, watch `/api/stream`: after a server restart the browser sends `Last-Event-ID` automatically and receives either the missed events or `resync`; every page refreshes data accordingly.

### S20 · Signed inbound webhooks & outbound webhook delivery
1. **Inbound**: restart the server with `--webhook-secret s3cret` (optionally with `--auth-tokens 'tok-ops:ops:operator'`). Send an event:
   ```bash
   BODY='{"kind":"webhook","session_id":"main","payload":{"ping":1}}'
   SIG=sha256=$(printf '%s' "$BODY" | openssl dgst -sha256 -hmac s3cret | awk '{print $2}')
   curl -s -X POST localhost:8787/api/events -H "content-type: application/json" \
     -H "X-Keeper-Signature: $SIG" -H "X-Keeper-Timestamp: $(date +%s)" -d "$BODY"   # → 200, run wakes
   ```
   Re-send without the signature, with a wrong signature, or with an old timestamp (now − 1000) → all `401`; other routes still need `Authorization: Bearer tok-ops` (`GET /api/sessions` without it → `401`). `GET /api/audit` shows `event.posted` by actor `webhook`.
2. **Outbound**: restart with `--outbox-webhook-url http://127.0.0.1:9999/hook --outbox-webhook-token wh-tok --outbox-max-attempts 3 --outbox-retry-base-ms 500` and a receiver that fails the first N calls (e.g. a tiny local script that returns 500 twice then 200). Send a message / approve a reminder:
   - The receiver sees `POST` with `Authorization: Bearer wh-tok` and body `{id, run_id, session_id, body, created_at}`.
   - Failed deliveries stay `pending` with `attempts` incremented and `last_error` set, retried after backoff (`5s`, then `10s` … from the base); after `max_attempts` the row becomes `status='failed'` (dead-letter) and `GET /api/outbox?status=failed` lists it with `last_error`.
   - Requeue: `curl -s -X POST localhost:8787/api/outbox/<id>/retry` → `{"requeued":true}` (audited as `outbox.retry`, SSE `outbox_delivery_changed`); the next dispatcher tick delivers it. Retrying a non-failed id → `400`.
   - Without `--outbox-webhook-url` nothing leaves the process; rows are marked delivered for the console Feed as before.

### S21 · CLI sandbox driver (OpenShell shim)
1. Restart with `--sandbox-cli scripts/openshell-shim.sh` (and `PATH`/`OPEN_SHELL_BIN` pointing at a fake or real `openshell`). `Control → Tools` now lists `sandbox_exec`.
2. The shim writes `<tmp>/keeper-sandbox-<id>.policy.json` containing `egress_allow_hosts` (from `policy.toml`) and `credential_hosts` (host names only from `secrets.toml`, never values), then calls `$OPEN_SHELL_BIN sandbox create --name <id> --policy <file>`; exec runs `sandbox exec <id> -- bash -lc '<command>'` and prints `{"stdout","stderr","exit_code"}`; `POST /api/sandboxes/main/reset` (admin) runs `sandbox delete <id>` and is audited as `sandbox.reset`.
3. `tests/sandbox_cli.rs` covers the same contract with a fake driver (`ensure`/`exec`/`destroy` argv, error propagation, tool-layer ensure-before-exec). Adjust `OS_CREATE_CMD`/`OS_EXEC_CMD`/`OS_DELETE_CMD` if your OpenShell release uses different flags.

### S22 · Live eval gate & dataset export
1. With a fresh mock server running: `./target/debug/keeper eval --base http://127.0.0.1:8787` → 7/7 PASS (`health`, `metrics`, `sse_stream`, `chat_reply`, `approval_resume`, `goal_snapshot_deterministic`, `feedback_loop`) and a JSON summary with `--out`. Point it at a dead port → checks fail and exit code is 1.
2. `./target/debug/keeper eval-export --base http://127.0.0.1:8787 --limit 50 --out cases.jsonl` → one JSON object per run with `case_version: 1`, `steps`, `expected {status, outcome, tools_used, deferred_tools, denied_tools, model_calls}` and `usage`; the approval flow yields a `deferred` case and the resumed run includes `send_reminder` in `tools_used`.
3. `scripts/ci.sh` runs fmt → clippy → tests → UI build → smoke → eval gate → export check and ends with `ALL CHECKS PASSED`.

## 5. Reading the server logs

`keeper serve` logs to stdout. Default level is `info`; override with `RUST_LOG` (e.g. `RUST_LOG=debug` for per-request health/preflight lines, or `RUST_LOG=keeper::agent=trace`).

```
INFO starting keeper provider="fireworks" model=accounts/fireworks/models/deepseek-v4p1-flash-1214 ...
INFO api listening on http://127.0.0.1:8787 (sse at /api/stream)
INFO press Ctrl+C to stop
INFO http request method=POST path=/api/sessions/main/messages query= status=200 latency_ms=2
INFO message accepted into inbox session=main event_id=Some(12)
INFO claimed inbox batch session=main events=1 event_ids=[12] kinds=["message"]
INFO run started run_id=… session=main trigger="event" events=1
INFO model call finished run_id=… provider="fireworks" latency_ms=1840 tool_calls=2
INFO run finished run_id=… session=main trigger=event status=done outcome=Some("messaged") model_calls=3 steps=7 wall_ms=9320
INFO outbox delivered delivered=1
```

What to look for when "nothing happens after Send":
- **No `http request` line** → the browser never reached the API (wrong port / CORS / server not running; check the UI header chip and `curl localhost:8787/api/health`).
- **`message accepted into inbox` but no `claimed inbox batch`** → the worker is paused: look for `KILL SWITCH IS ENGAGED` / `worker paused: kill switch engaged` in the log (release it on Control or via the banner in the UI), or the session has an undecided approval (claim only takes its decision event).
- **`run started` but slow / no `run finished`** → the model call is in flight (Fireworks latency); watch `model call finished` lines.
- **`run finished abnormally`** → `error` field explains it (`provider_error: rig: …`, `max_steps`, `budget_exceeded`, `kill_switch`).
- SSE connections log as `sse client connected` when the console opens `/api/stream`.

## 6. Troubleshooting

| Symptom | Cause / fix |
|---|---|
| Pressed **Send**, nothing happens | Check the red **Kill switch engaged** banner above the page and the server log. If `data/KILL` exists (left over from a Control-page test), release it from the banner/Control, or delete `data/KILL` while the server is stopped. Also check for an undecided approval card in that thread — new messages wait until it is decided. |
| UI shows amber **“Cannot reach Keeper API … retrying…”** | The page loaded before the API was up (or the API is restarting/building). It retries every ≤2 s and refetches as soon as SSE reconnects (`resync`), so it clears by itself without a reload — no red “Failed to fetch” state. If it persists, the API isn't reachable on the expected port or this page's origin isn't allowed as `--ui-origin`; the notice shows both the API URL and the page origin to compare (UI on `http://localhost:3000` matches the default). A different UI port needs `--ui-origin http://localhost:<port>`; a different API port needs `NEXT_PUBLIC_API_BASE` in `ui/.env.local` + UI restart. |
| Sits at **reconnecting** | API stopped or origin mismatch; when the API returns, the stream reconnects, sends `resync`, and every page refetches automatically. |
| Timers never fire | Clock is frozen (`×0`) or scale 0 — click **+1 min / +1 h / +1 day** on Control, or start with `--clock-scale 60`. |
| A run failed with `provider_error: rig: …` | Check the API key/model/base URL shown on **Control**, and that `.env` sits in the working directory you launched from. |
| Heartbeat or dream doesn't run while an approval is pending | By design: a session with an undecided approval claims only its decision event. Approve/deny to unblock it. |
| Reply takes several seconds with a real model | Remaining latency is the provider: each model call is ~0.5–4 s and a run may use 1–3 calls. Human messages preempt background runs (at most one in-flight model call), worker wake-up is immediate, and the prompt asks the model to batch tool calls and finish runs quickly. Try a faster Fireworks model via `--model <id>` if needed. |
| Mock replies look like "Noted: …" | `--provider mock` is a deterministic stand-in for tests/demos, not a model. Use Fireworks/OpenAI for real reasoning. |
| Want a clean slate | Stop server, `rm -rf data`, start again (re-seeds session `main`, memory, 3 notes, heartbeat + dream schedules, `policy.toml`). |
| Web search fails | `web` (Bing) may return a bot check (`SEARCH FAILED: web: no results ...`); try a site source (`github`, `wikipedia`, `hn`, `arxiv`) or retry. Searches are paced ≈1–3 s per source; `web_search`/`web_fetch` can be denied or made ask-gated in `policy.toml`. |
