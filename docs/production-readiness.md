# Keeper — Production readiness

Status of Phase 0 hardening, configuration reference, remaining gaps, and the Phase 1 sandbox decision
(OpenShell vs Firecracker). Companion to the white paper (`docs/whitepaper/index.html`) and the load
tests (`docs/perf/2026-12-29-scaling-audit/`).

## Phase 0 — what shipped

### 1. Authentication, roles, actors, audit
- **Bearer tokens** from `--auth-tokens` / `KEEPER_AUTH_TOKENS`: `token:actor:role,...` with roles
  `viewer < operator < admin`. Empty = dev mode: every caller is actor `local` (admin) and a WARN is logged.
  - `viewer`: GETs (sessions, runs, memory, events, `/metrics`, stream).
  - `operator`: mutations — messages, approvals, memory/notes, timers, event injection.
  - `admin`: `/api/control/*`, `/api/audit`, `/api/events/{id}/retry`.
- SSE accepts `?token=` (EventSource cannot set headers); logged query strings redact `token=`.
- Every request gets an `x-request-id` (incoming header reused or generated), echoed in the response and
  written to logs and audit rows.
- **Audit log** (`audit_log` table) records actor, action, target, detail JSON, request id, timestamp for:
  `message.posted`, `approval.decided` (also stored on `approvals.decided_by`), `memory.written`,
  `note.updated`, `timer.created/cancelled`, `event.posted`, `event.retried`, `control.kill`,
  `control.clock`. Admin endpoint: `GET /api/audit?limit=`.
- Console: sign-in card when the API reports `auth_required`; token stored in localStorage; sent as
  `Authorization: Bearer` (and `?token=` for SSE); header "sign out" control. When auth is disabled
  the gate is invisible (existing dev flow unchanged).

### 2. Delivery semantics
- **Provider reliability**: `RetryingProvider` decorator around `rig`/mock:
  - error classification in the rig adapter (`Retryable` for timeout / 429 / 5xx / connection errors),
  - per-call timeout (`--provider-timeout-secs`, default 60),
  - bounded retries (`--provider-retries`, default 3) with exponential backoff ×2 + jitter
    (`--retry-base-ms`, default 250),
  - **circuit breaker**: opens after `--breaker-failures` (5) consecutive failed calls for
    `--breaker-open-secs` (30), half-opens to probe, closes on success; fast-fails while open.
- **Idempotent side effects**: `tool_effects` table keyed by `(run_id, tool_call_id)`. `send_reminder`
  executes effect + reminder row + recorded result in one transaction; a replay after crash/resume returns
  the recorded result instead of sending twice.
- **Dead-letter queue**: events fail after 3 attempts (`status='failed'`); `POST /api/events/{id}/retry`
  (admin) requeues with attempts reset. `GET /events?status=failed` lists them.
- **Atomicity/recovery** unchanged from the core design (atomic step transactions, startup recovery via
  `resume` events, kill switch with resume).

### 3. Cost & rate controls
- `policy.toml` additions:
  ```toml
  [budgets]
  max_cost_usd_per_day = 0.0            # 0 = disabled
  max_messages_per_min_per_actor = 0    # 0 = disabled
  [pricing]
  input_per_mtok = 0.0
  output_per_mtok = 0.0
  ```
- Runs now persist `input_tokens`, `output_tokens`, `cost_usd` (summed from model-step usage in the
  finishing transaction). The runner checks the trailing-24 h spend before each model call and aborts with
  `budget_exceeded_daily` (+ outbox notice) when exceeded.
- Per-actor sliding-window message rate limit → `429` with `Retry-After` (HTTP API), independent per actor.
- Metrics expose token totals and spend (total + 24 h).

### 4. Secrets / credential proxy foundation
- `<data>/secrets.toml` or `--secrets-file` / `KEEPER_SECRETS_FILE`:
  ```toml
  [hosts."api.example.com"]
  "Authorization" = "Bearer ${EXAMPLE_API_KEY}"
  ```
  Values are env-expanded at startup; only exact-host matches get headers; headers are injected in the
  egress layer (`fetch_url`, `web_fetch`) so the model, tools, logs and (future) sandboxes never see them.
  Tool output and web text are passed through `secrets.redact()` before reaching the model. Missing env var
  or malformed file fails startup (fail fast, no silent empty credential).
- Provider API keys remain process-env only and are never exposed to tools.

### 5. Observability
- `GET /healthz` (liveness), `GET /readyz` (DB ping + schema version), `GET /metrics` (Prometheus text):
  `keeper_http_requests_total`, `keeper_http_4xx_total`, `keeper_http_5xx_total`, `keeper_runs_started_total`,
  `keeper_runs_finished_total`, `keeper_model_calls_total`, `keeper_provider_retries_total`,
  `keeper_provider_errors_total`, `keeper_sse_clients`, `keeper_events_pending`, `keeper_events_failed`,
  `keeper_runs_running`, `keeper_approvals_pending`, `keeper_outbox_pending`, `keeper_timers_active`,
  `keeper_tokens_input_total`, `keeper_tokens_output_total`, `keeper_cost_usd_total`, `keeper_cost_usd_24h`.
- Structured logs: `--log-format json` / `KEEPER_LOG_FORMAT=json` (non-blocking writer).
- Request logging with request id; run lifecycle logs include model call latency, provider errors/retries.
- Trace record remains the `runs`/`steps` tables (per-run, per-tool JSON) — export to OpenTelemetry OTLP is
  the remaining Phase 0 item (see gaps).

### 6. Storage & migrations
- Versioned idempotent migration (`schema_version` in `meta`, `ensure_column` for existing DBs) upgrading
  v1 data dirs in place (new runs/approvals columns, `tool_effects`, `audit_log`).
- `keeper backup --data-dir ./data --out backup.db` writes a consistent online snapshot (`VACUUM INTO`);
  refuses to overwrite. Restore = point `--data-dir` at a directory containing the snapshot as `keeper.db`.
- For single-node production: Litestream continuous replication of `keeper.db` (WAL) to object storage or a
  periodic `keeper backup` cron; verified restore drill.

## Phase 0 configuration quick reference
```bash
KEEPER_AUTH_TOKENS='tok-alice:alice:admin,tok-bob:bob:operator,tok-view:viewer:viewer' \
KEEPER_LOG_FORMAT=json \
cargo run --release -- serve --data-dir ./data --run-workers 4 \
  --provider-timeout-secs 60 --provider-retries 3 --retry-base-ms 250 \
  --breaker-failures 5 --breaker-open-secs 30
```

## Remaining gaps after Phase 0 (honest list)
| Area | Gap | Next step |
|---|---|---|
| Storage | SQLite single-writer; no Postgres adapter yet; no automated restore drill | Postgres backend behind `store::*` (sqlx supports both), `sqlx` migrations, PITR; split API/worker processes + leader election or advisory-lock claim |
| Observability | No OpenTelemetry OTLP *export* (traces/metrics are local: steps + Prometheus); no dashboards/alerts shipped | `tracing-opentelemetry` + OTLP collector config, Grafana dashboard JSON, alert rules on lag/error/spend |
| Provider | Retry/breaker only; no request-level spend cap per call; no model fallback chain; prompt caching left to provider | cost-aware router (cheap model for heartbeat, strong for reasoning), per-run token cap, fallback provider |
| Auth | Static env tokens (no rotation endpoint), single tenant, no per-user sessions/memory; SSE token in query (redacted in logs) | OIDC login for console + short-lived tokens; `tenant_id`/`actor` on rows; per-user memory & permissions |
| Secrets | File-based proxy headers; no OAuth flow, no vault, no per-user credentials | HashiCorp/Vault or cloud secret manager; OAuth connections (per-user), credential broker |
| Delivery | Outbox sink is in-DB (UI feed); no external channels with delivery retries | channel adapters (Slack/email/webhook) as outbox consumers with retry + DLQ |
| Rate limits | Messages per minute per actor only | per-tool, per-user token budgets, egress rate limits |
| Sandbox | Not built | See next section |

## Phase 1 decision: OpenShell vs Firecracker

**Recommendation: use OpenShell as the sandbox runtime for Phase 1, behind a `Sandbox` trait so the driver
can be swapped (Firecracker later if you need microVM isolation at cloud scale on Linux).**

What [OpenShell](https://github.com/ai-openshell/openshell) is (Apache-2.0, Rust, CNCF, ~22k stars, v0.1.x):
an agent-oriented sandbox runtime for fleets of autonomous agents.
- **Kernel-level enforcement** per sandbox: filesystem, syscalls, and every network connection checked
  against a policy before leaving the sandbox.
- **Policy as code + formal verification** of policy changes (flags risky new host/method/credential grants
  for human review before applying).
- **Credential providers / inference routing**: agents never see real credentials; they are added only on
  requests to approved endpoints — the same model Keeper's Phase-0 secrets proxy implements, one layer up.
- **Gateways + Kubernetes (Helm)**, CLI + local gateway; runs on Linux and Apple Silicon macOS via
  Docker/Podman/host virtualization.

Firecracker is a **microVM isolation primitive** (KVM, Linux-only, no macOS dev): tiny VMs with fast boot
and snapshot/restore. It gives strong hardware-level isolation, but you build everything around it:
image/tooling, orchestration, filesystem mounts, network/egress policy, credential injection, and lifecycle.
It is the right building block for a cloud fleet of untrusted multi-tenant code where you already own that
control-plane stack — not a turnkey agent sandbox.

Why OpenShell fits Keeper better now:
1. **It solves what Keeper still lacks** (egress policy, per-sandbox filesystem/process policy, credential
   injection) instead of only providing the VM boundary; our Phase-0 secrets proxy maps directly onto
   OpenShell providers, and its egress rules complement `web::net`'s SSRF guard.
2. **Local parity**: runs on the Mac dev machine (Docker/host virtualization) and on K8s, so the same
   sandbox setup is testable locally and deployable.
3. **Agent-native policy UX**: policy files + change verification align with Keeper's code-side policy
   (`policy.toml`, allow/ask/deny) and give a natural place to ask for approval on new egress targets.
4. **Less code for Keeper**: the "split brain from hands" boundary becomes: runner (brain, ours) → sandbox
   tool (OpenShell) for code/browser/file work; sandbox crash never touches Keeper's durable state.

Risks / when to switch or add Firecracker:
- OpenShell is young (0.1.x) — pin versions, treat its gateway as infrastructure, and keep the
  `Sandbox` trait boundary (`create`, `exec`, `read_file`, `write_file`, `destroy`, policy sync) so a
  Firecracker/Kata/gVisor driver can be added without touching the agent loop.
- Firecracker wins when: you must run **untrusted, multi-tenant** code with hardware-level isolation on a
  Linux/KVM fleet, or need VM snapshot/restore for long-lived sandboxes. In that case OpenShell can stay as
  the policy/credential/control plane and you add a Firecracker compute driver (OpenShell's compute drivers
  are extensible) — or run gVisor/Kata via OpenShell in the interim.

Integration sketch for Keeper Phase 1:
- `tools`: add `sandbox_exec`, `sandbox_read`, `sandbox_write` (and later `browser`) that call the OpenShell
  gateway for the run's sandbox id; record a `tool_effects` entry per action for idempotency; egress through
  OpenShell policy + our `secrets` provider for configured hosts.
- Runner: one sandbox per session (or per run) created lazily, snapshotted/slept when idle; kill switch and
  `tool_effects` still apply; nothing inside the sandbox holds provider keys or memory files (mount only the
  run's workspace, read-only where possible).
- Governance: every new egress host/method granted to a sandbox policy is `ask`-gated (OpenShell's advisor /
  prover output can feed the approval card).

**Bottom line**: Firecracker is an isolation primitive; OpenShell is an agent sandbox runtime with policy
and credential handling. For Keeper's next phase, adopt OpenShell, keep the sandbox driver behind a trait,
and revisit Firecracker only for cloud-scale untrusted multi-tenant isolation.

## Phase 1 — started

### Goal-oriented operation (shipped)
- `goals` / `goal_snapshots` tables (schema v3); deterministic SQL metric registry
  (`commitments_tracked`, `quiet_ratio`, `approval_acceptance_rate`, `messages_delivered`,
  `runs_completed`) in `src/goals.rs` — the model cannot supply or inflate a value.
- Prompt: every wake-up includes a compact Goals block (metric, current, target, on-track, last snapshot).
- Tools: `list_goals`, `record_goal_progress` (server computes the metric + records a snapshot with
  `run_id`; unknown/extra arguments ignored), `revise_plan` (writes `plans/<id>.md` memory file),
  `escalate` (outbox message to the user). Dream runs keep the memory-only tool set.
- Seed: two example goals + a weekly review schedule (`0 8 * * 5`) whose prompt runs the
  measure → compare → plan → follow-up loop.
- API: `GET/POST /api/goals`, `GET /api/goals/{id}`, `POST /api/goals/{id}/status`,
  `POST /api/goals/{id}/snapshot` (operator), audit entries `goal.created`, `goal.snapshot_recorded`,
  `goal.status_changed`, SSE `goal_changed`; Console **Goals** tab (progress bars, history, controls).
- Still to do for full goal maturity: delayed outcome attribution (linking metric changes to the
  actions that caused them), user-editable goal prompts/KPI definitions, weekly digest message.

### Sandbox seam + OpenShell integration path (shipped seam, gateway adapter contract)
- `src/sandbox.rs`: `Sandbox` trait (`exec(sandbox_id, command, timeout_secs) -> ExecResult`) +
  `HttpSandbox` gateway adapter:
  `POST {base}/v1/sandboxes/{id}/exec` with `{"command","timeout_secs"}` and optional bearer token
  → `{"stdout","stderr","exit_code"}`. Configure with `--sandbox-url` / `KEEPER_SANDBOX_URL`
  (+ `--sandbox-token` / `KEEPER_SANDBOX_TOKEN`); `sandbox_id_for(session)` is one sandbox per thread
  (`keeper-<session>`).
- Tool `sandbox_exec {command, timeout_secs?}` (clamped 1–120 s): advertised to the model **only**
  when the gateway is configured; output truncated to 8 KB per stream and passed through
  `secrets.redact()`; gateway errors become `SANDBOX FAILED: …` tool errors.
- To use **OpenShell**: start Keeper with `--profile assistant` and
  `KEEPER_SANDBOX_CLI=scripts/openshell-shim.sh` (needs the `openshell` CLI and a running gateway).
  Tested with 0.1.14 on Docker. The script turns `policy.toml [egress] allow_hosts` into an OpenShell
  network policy, creates one sandbox per session, and shortens ids to OpenShell's 19-character limit.
  Not connected yet: OpenShell credential providers and policy-change review. `sandbox_exec` is allowed
  by default; add it to `[tools] ask` to approve each command. Live test:
  `cargo test --test openshell_live -- --ignored`. The HTTP contract above is for a network adapter,
  which is not written. The `Sandbox` trait keeps a Firecracker/Kata/gVisor driver a drop-in later.

### Remaining Phase 1 items (not yet built)
- OpenShell gateway-specific adapter (sandbox create/sleep/snapshot lifecycle, policy sync, approval
  routing for new egress grants), browser/file tools inside the sandbox.
- Evals: offline dataset from traces, online judges, CI gates; memory feedback extraction from user
  edits; delayed outcome attribution; vector retrieval over memory.
- Real-world connectors (signed webhooks for GitHub/Slack/email/calendar) and outbound channel
  adapters over the outbox; token streaming over SSE.

### Feedback, outcome attribution & online evals (shipped)
- Schema v4: `outbox.feedback/feedback_at/feedback_by`, `feedback` table (kind, target, detail, actor, at).
- Signals captured: **message feedback** (`POST /api/outbox/{id}/feedback` acted/dismissed, Feed UI buttons),
  **memory edits** (operator PUT with changed content → old/new diff), **approval decisions**
  (approved/denied + tool + run id). All are audited and broadcast (`outbox_feedback`).
- **Dreaming** consumes recent feedback: the dream digest includes a *Recent user feedback* section and
  the prompt instructs the model to fold corrections into `notes.md`/task files.
- New deterministic goal metric **`acted_on_ratio`** (acted / acted+dismissed) and a third seeded goal
  “Check-ins earn attention”; Goals tab picks the metric up automatically.
- **Online evals summary** (`GET /api/evals/summary`, Control → *Quality & outcomes*): run outcomes,
  tool error rate, approval rate, engagement ratio, cost/tokens (total + per run), memory size, goals on/off
  track. This is the measurable loop the proactive-agents paper calls “share of check-ins you act on”.
- Remaining for evals: offline dataset extraction from traces + CI eval gate, LLM-judge scoring of
  message quality, automatic weekly digest message from the weekly review.

### Token streaming over SSE (shipped)
- `Provider::stream(req, on_delta)` added next to `complete` (default falls back to a single
  non-streamed call). `RigProvider` uses rig's native stream (`model.stream(req)` → `Streamed<Completion>`
  → `finish()`), verified against a fake OpenAI SSE wire test (`stream: true`, `data: …` deltas);
  `MockProvider` emits word-boundary deltas (`KEEPER_MOCK_DELAY_MS` optional demo pacing).
- Runner streams every non-dream model call and broadcasts `message_delta {run_id, session_id, delta}`
  on the existing `/api/stream` SSE bus; final assistant message + outbox remain the durable truth.
- Retry policy for streams: retry only before the first delta is emitted (`RetryingProvider::stream`);
  mid-stream failures surface as `provider_error` instead of duplicating tokens.
- Console Threads renders a live streaming bubble per active run (`streaming…` + cursor), cleared when
  `run_finished` arrives and the persisted message is refetched.
- Still open: streaming for tool-call argument deltas in the trace view, SSE `Last-Event-ID` replay,
  and per-run token persistence for partial runs that fail mid-stream.

### OpenShell gateway lifecycle (shipped seam + contract)
- `Sandbox` trait now covers the lifecycle: `ensure(sandbox_id, &SandboxSpec)` (idempotent create +
  policy sync), `exec`, `destroy` (404 tolerated). Default `ensure`/`destroy` are no-ops so simple
  drivers only implement `exec`.
- `SandboxSpec { egress_allow_hosts, credential_hosts }` is derived by `sandbox::spec_for(policy)`:
  egress hosts come from `policy.toml [egress] allow_hosts`; credential hosts are **names only** from
  `secrets.toml` (secret values never cross into the sandbox or its gateway).
- `HttpSandbox` contract (adapter shim for the OpenShell gateway):
  - `PUT {base}/v1/sandboxes/{id}` `{"name", "policy": {"egress_allow_hosts", "credential_hosts"}}`
  - `POST {base}/v1/sandboxes/{id}/exec` `{"command", "timeout_secs"}` → `{stdout, stderr, exit_code}`
  - `DELETE {base}/v1/sandboxes/{id}` (2xx or 404 = ok)
- `sandbox_exec` calls `ensure` before every exec (idempotent; picks up policy changes); `POST
  /api/sandboxes/{session_id}/reset` (admin) destroys the session sandbox — the next exec re-creates it.
- Mapping to OpenShell: run a small adapter that translates that contract to the OpenShell gateway —
  `PUT` → `openshell sandbox create/apply` with the egress/credential policy, `POST exec` →
  execute inside that sandbox, `DELETE` → sandbox delete. Keeper keeps durable state, approvals,
  budgets and audit; OpenShell enforces kernel-level fs/syscall/network policy and injects credentials
  at approved endpoints. `Sandbox` remains the swap point for Firecracker/Kata/gVisor drivers.


### Hardening slices landed after Phase 1 (shipped)
- **SSE `Last-Event-ID` replay**: `EventBus` now keeps a bounded ring buffer of sequenced events; `/api/stream` replays anything missed after a reconnect and falls back to `resync` on a gap or buffer lag (fresh connects still start with `resync`).
- **Signed inbound webhooks**: `POST /api/events` verifies `X-Keeper-Signature: sha256=<HMAC-SHA256(raw body)>` with an optional 300 s `X-Keeper-Timestamp` window when `KEEPER_WEBHOOK_SECRET` is set; the route is authenticated by signature (actor `webhook`), every other route still enforces bearer tokens. Constant-time compare in `src/webhook.rs`.
- **Outbound webhook delivery + DLQ**: schema v5 adds `outbox.attempts`, `last_error`, `next_attempt_at`; the dispatcher POSTs outbox rows to `KEEPER_OUTBOX_WEBHOOK_URL` with bearer auth, exponential backoff, and dead-letters after `--outbox-max-attempts`; `POST /api/outbox/{id}/retry` requeues (audited). Default (no URL) keeps in-DB delivery for the console Feed.
- **CLI sandbox driver**: `sandbox::CliSandbox` + `KEEPER_SANDBOX_CLI` and `scripts/openshell-shim.sh` implement the `ensure`/`exec`/`destroy` contract directly on top of the `openshell` CLI, taking precedence over the HTTP gateway; the `HttpSandbox` contract remains for a network adapter.
- **Eval gate & dataset export**: `keeper eval` (7 live end-to-end checks, non-zero exit on failure) and `keeper eval-export` (JSONL golden cards from runs + steps); `scripts/ci.sh` chains fmt, clippy, tests, UI build, smoke, eval gate and export check.
- **Open items unchanged**: per-run token persistence for mid-stream failures, delayed outcome attribution, multi-tenant Postgres/queue backends, OIDC login, OTLP traces.

## News watcher conversion (default `--profile news`)

- Keeper now defaults to a website-monitoring daily-news product: `sources` /
  `news_items` / `digests` / `digest_items` (schema v6), `src/news/{url,parse,poller,settings,render,digest}.rs`,
  background loop in `Runtime::start` (poll due sources deterministically; generate
  the daily brief when the configured local time passes, with catch-up and a
  process-wide digest mutex), and a news-only Next.js console (Today / Sources /
  Items / Runs / Settings). The legacy assistant/GTM seed and modules remain
  available via `--profile assistant` and the existing APIs.
- Security posture kept and extended: polling goes through the existing
  SSRF-safe `web::net` fetcher (public addresses, ports 80/443, DNS pinning,
  redirect re-checks, 2 MB/text-only caps); `--news-allow-private-hosts` is the
  explicit opt-in for intranet/tests. Feed/HTML titles and summaries are
  untrusted data: HTML extraction skips chrome (nav/header/footer/aside) and
  filters non-article paths; the digest model returns strict JSON only (ids
  validated against the window's items, lengths capped) and Rust renders a fixed
  HTML template with escaping and `http(s)`-only links — the model never writes
  HTML. Provider/JSON failures produce a deterministic fallback edition recorded
  with `fallback_reason`; outbox pushes happen only when digest content changes.
- Operations: source CRUD, settings changes, digest generation and poll actions
  are audited; roles unchanged (GET viewer, mutations operator, audit/admin
  actions admin); new SSE invalidation kinds; `keeper eval` now gates the news
  flow (health, metrics, SSE, settings round-trip, source CRUD, digest HTML,
  items API) and `scripts/smoke.sh` drives the same path offline; `scripts/ci.sh`
  remains the single full gate. Default sources seeded on a fresh data dir are
  editable/deletable in the UI; `--news-seed-default-sources false` starts empty
  (used by smoke/CI to avoid external network in tests).
- Still open (unchanged): multi-instance/Postgres + fan-out SSE, OIDC login,
  per-user read state, JS-rendered site support (headless browser adapter),
  semantic search over items, DST-aware schedules (fixed offset today).


## Framework extraction (core vs applications)

- The workspace is now split into `keeper-core` (generic always-on agent framework:
  events/runs/approvals/outbox/timers/memory/model/policy/auth/audit/SSE/webhooks/API +
  `App`/`Job`/`Tool` extension traits), `keeper-web` (optional SSRF-safe URL fetch/search
  pack and web tools — the only crate with URL/DNS/SSRF logic), `keeper-news` (the website
  watcher app) and `keeper-assistant` (legacy commitments/goals/dream/sandbox app), with the
  root `keeper` crate as CLI + compatibility facade.
- Core `db::migrate` creates only core tables; apps own their tables, migrations, seeding,
  routes, background jobs, tools, prompt blocks, trigger overrides, feedback hooks, eval
  checks and summary fields. Core `Config` has no news/profile/sandbox fields; `Runtime::start`
  takes an `AppRegistry` and knows nothing about specific apps.
- `tests/framework_extension.rs` proves a custom app runs alone and that no news/assistant
  tables, routes or web/assistant tools exist in a core-only runtime; the bundled apps keep
  all 173+ existing tests, UI, smoke and 7-check eval suite green.
- Still open (next hardening track): multi-instance/Postgres storage + external scheduling,
  OIDC/multi-tenant auth, OTLP export, packaged releases, parser/fetch security audit,
  per-crate API stability/versioning.
