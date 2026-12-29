# Keeper — a website-watching daily news brief (in Rust)

Keeper watches the websites you choose, extracts what's new, and writes a **daily
HTML news brief** — ranked, summarized and grouped for you. It started as a
persistent "always-on" agent (waking on events, timers and heartbeats); the
default `news` profile turns that engine into a focused news watcher, while the
original assistant/GTM demo remains available behind `--profile assistant`.

- **Sources** — maintained entirely in the console UI (or seeded from
  `sources.toml`): RSS/Atom feeds are auto-discovered; plain HTML news pages fall
  back to headline-link extraction. A fresh data dir starts with five example
  sources (Anthropic Engineering/Research, Claude Dev, OpenAI Engineering,
  Google DeepMind) plus free follows: Bluesky accounts (Bluesky/X-mirror accounts for
  OpenAI, Anthropic, Addy Osmani, LangChain), three Hacker News searches and two extra
  RSS feeds (LangChain Blog, Addy Osmani Blog) — all editable/deletable in the UI and
  extensible from `follow.toml`. Paid X accounts remain optional via
  `X_BEARER_TOKEN`.
- **Deterministic ingestion** — polling runs in Rust with no model involved:
  SSRF-safe fetch (`crates/keeper-web/src/net.rs`), feed parsing (`feed-rs`), HTML extraction
  (`scraper`), canonical-URL dedupe (tracking params stripped).
- **Daily Brief** — once a day (default **08:00 GMT/UTC**, configurable time +
  offset) one model call turns the last 24h of new items into a strict JSON plan
  (headline, intro, 2–4 sections, ranked blurbs). Keeper validates the plan,
  renders a fixed, escaped, **self-contained HTML page** (saved under
  `<data-dir>/digests/YYYY-MM-DD.html` and served over the API), pushes the
  Markdown version to the outbox (optional webhook delivery), and records the run
  in the Runs view. Provider errors or invalid JSON fall back to a deterministic
  edition — the brief is never lost.
- **Console** — Today (embedded HTML brief + Open/Download/Run now), Sources,
  Items (search/filter/read state), Runs, Settings (schedule, timezone, interests,
  kill switch, audit tail). Live updates over SSE; bearer-token auth/roles;
  Prometheus metrics; `/healthz`, `/readyz`.

## Framework & applications

Keeper is also a reusable framework. The workspace is split so other projects can depend on
the engine without pulling in the news watcher or any URL logic:

- `crates/keeper-core` — the framework: durable event inbox, worker/scheduler/dispatcher,
  model provider layer (rig + retries), policy/approvals, memory files, outbox delivery,
  audit/auth/metrics, SSE + replay, signed webhooks, core API and the `App` / `Job` / `Tool`
  extension traits. **No news, no URL checking, no assistant concepts.**
- `crates/keeper-web` — optional capability pack: SSRF-safe URL fetching, keyless web search
  and the `fetch_url` / `web_search` / `web_fetch` tools (the only crate with URL logic).
- `crates/keeper-news` — the news watcher app (sources, poller, items, daily HTML brief).
- `crates/keeper-assistant` — the legacy commitments/goals/dream/sandbox app.
- root `keeper` — CLI binary (`--profile news|assistant`) + compatibility facade.

See **[docs/framework.md](docs/framework.md)** for a minimal custom-app example, the full
`App` trait surface, core API/schema/config reference and the cleanliness guarantees
(`tests/framework_extension.rs` boots a custom app alone and asserts no news/web/assistant
tables, routes or tools leak into core).

## White paper & head-to-head benchmark (Rust vs Python Deep Agents)

The white paper is **[docs/whitepaper/index.html](docs/whitepaper/index.html)** — a
measured comparison of this Rust framework + update checker against a compatible **Python 3.15 +
LangChain Deep Agents** implementation of the same platform (`bench/deepagents_ref/`), run with
the same load harness, SQLite schema, fixtures and Fireworks model. Python is measured twice with
the same platform code: a single-loop **asyncio** arm (stock GIL build) and a **multithreaded**
arm — OS-thread workers on the **free-threaded Python 3.15 build** (`python3.15t`, GIL off).

Headlines (Apple M4 Max, 16 cores, mock model, 1,000 concurrent sessions, medians of 3 repeats):

- **End-to-end runs:** 841 (Rust) vs 235 (Python asyncio) / 420 (Python threads) runs/s — 3.58× / 2.00×
- **Single-session reply:** 1.4 vs 6.2 / 6.6 ms p50 (mock); 615–680 vs 614–694 ms p50 (real model, parity)
- **Update checker poll** (4 identical fixtures, 100 items): 98 vs 288 / 263 ms, 0.10 vs 0.28 / 0.25 s CPU
- **HTTP ingest / reads:** 1.26× / 1.11× vs asyncio — close; the threads arm is slower at HTTP/SSE
- **Real model, 100 concurrent sessions (3 repeats):** 4 workers 20.74 s (20.71–21.97) vs 17.47 s (16.48–20.31) for Python threads; 16 workers 6.42 s (5.63–6.70) vs 5.65 s (5.14–5.77) — provider-bound; the small Python lead tracks output tokens per request (interleaved per-call probe: Rust 45.8 vs 14.1/11.0 mean output tokens; wall ≈ 507 ms + 4.1 ms × output tokens; runtime per run ≈0.7 ms vs ≈4 ms), not the runtime
- **Real model, 1,000 concurrent sessions (16 workers, 3 repeats):** all arms 1,000/1,000 done, 0 errors, 1.00 model calls/run; wall 39.98 s Rust (38.47–41.18) vs 37.79 s asyncio (36.64–42.80) vs 35.82 s threads (34.23–36.22); peak RSS 144 / 244 / 392 MB
- **Equal-request probe** (identical messages through rig vs ChatFireworks, 3 × 10 calls): p50 935 vs 698 ms, overlapping ranges; identical raw requests vary 14–292 reasoning tokens / 0.56–1.75 s per call
- **Footprint:** 20 vs 127 / 159 MB idle, 20 vs 553 / 2,347 ms cold start, 21.6 MB binary vs 165 / 180 MB venvs (75 packages)

Reports and raw data: `docs/perf/2026-12-28-deepagents-comparison.md` / `.json`, `micro.json`,
`real-model-100.json`, `real-model-request.json`, `equal-request-probe.json`, `prompt-size-probe.json`,
`tool-selector-probe.json`, `tuning-probe.json`, `real-fair-probe.json` (interleaved per-call probe: real-model wall vs output tokens); tuning deep dive
`docs/perf/2026-12-28-tuning-deep-dive.md` (layer split, Rust/Python tuning backlog, measured
`LLMToolSelectorMiddleware` cost/benefit, and how NVIDIA OpenShell is wired in); fact check
`docs/whitepaper/factcheck.json` (Gemini 4 Neon: 11/11 external claims supported) and
`docs/whitepaper/factcheck-full.json` (full-paper check: 5 high / 20 medium / 17 low found in pass 1,
0 high / 0 medium / 4 low in pass 4 after fixes — the four fixed; confirmation pass hit Gemini API
HTTP 402 after 11/14 sections, prepaid credits depleted). Reproduce
everything with `scripts/compare.sh` (add `FACTCHECK=1` to re-run the Gemini fact check; the
multithreaded arm needs `bench/deepagents_ref/.venv-ft` — see `bench/deepagents_ref/README.md`).

## How to run

### Prerequisites

- **Rust 1.85+** (edition 2024) with Cargo — builds the workspace (`keeper-core`, `keeper-web`,
  `keeper-news`, `keeper-assistant` + the `keeper` binary).
- **Node.js 20+** and npm — only for the Next.js console in `ui/`.
- Optional: a **Fireworks AI** (or OpenAI/OpenAI-compatible) API key for AI-written briefs and
  the legacy assistant agent. Without a key Keeper uses the deterministic `mock` provider and
  writes fallback editions — everything still runs offline.
- `curl` for the health/API checks below.

### 1) Configure the model (optional but recommended)

Create `./.env` in the repository root (it is gitignored; copy `.env.example` as a template) with your key:

```bash
echo 'FIREWORKS_API_KEY=fw_your_key_here' > .env
```

`keeper serve` reads `./.env` automatically from the working directory — no `set -a; source .env`
needed. With `--provider auto` (default): Fireworks if `FIREWORKS_API_KEY` is present, else OpenAI
if `OPENAI_API_KEY` is present, else the mock provider. Explicit override:
`--provider mock|fireworks|openai` and optionally `--model ... --base-url ...`.

### 2) Start the API + runtime (Terminal 1)

```bash
# From the repository root. First run compiles the workspace (a few minutes); later runs are quick.
cargo run --release -- serve
```

This starts `keeper serve` on **http://127.0.0.1:8787** (SSE stream at `/api/stream`) with the
default `news` profile: it creates `./data/keeper.db`, seeds the five default sources (Anthropic
Engineering/Research, Claude Dev, OpenAI Engineering, Google DeepMind), and starts polling +
the daily-brief schedule (default 08:00 GMT/UTC).

Want a deterministic offline demo instead (no API key, no real-site polling)?

```bash
cargo run --release -- serve --provider mock --clock-scale 0 --news-seed-default-sources false
```

Prefer a compiled binary rather than `cargo run`?

```bash
cargo build --release --bin keeper
./target/release/keeper serve                     # add the same flags as above
```

### 3) Start the console (Terminal 2)

```bash
cd ui
npm install                 # first time only
npm run dev                 # development server on http://localhost:3000
# or a production build:
# npm run build && npm run start
```

Open **http://localhost:3000** (or **http://127.0.0.1:3000** — loopback aliases on the same
port are allowed automatically by the API's CORS allowlist):
- **Today** — the daily HTML brief (falls back to `Run digest now` until the first scheduled brief
  exists); **Sources** — add/edit/pause/delete sites or press **Poll now**; **Items** — search,
  filter and mark read; **Runs** — digest/agent traces; **Settings** — digest time, timezone,
  interests, kill switch and audit log.

The UI talks to `http://localhost:8787` by default. If the API runs elsewhere or the console is on
a different origin, set both sides:

```bash
# Terminal 1: allow the console origin
keeper serve --ui-origin http://localhost:3000

# ui/.env.local: point the browser at a different API
NEXT_PUBLIC_API_BASE=http://localhost:8787
```

### 4) Verify it is running

```bash
curl -s http://127.0.0.1:8787/api/health        # {"ok":true,...}
curl -s http://127.0.0.1:8787/readyz            # {"ok":true,"schema_version":6}
curl -s http://127.0.0.1:8787/api/news/settings # digest_time "08:00", tz_offset_minutes 0, top_n 8
curl -s http://127.0.0.1:8787/api/sources       # seeded sources with last_status/last_error
curl -s http://127.0.0.1:8787/api/news/items?limit=5
curl -s -X POST http://127.0.0.1:8787/api/news/digest/run   # write today's brief now
curl -s http://127.0.0.1:8787/api/digests/latest
curl -s -D - http://127.0.0.1:8787/api/digests/YYYY-MM-DD/html -o /tmp/brief.html   # standalone HTML
```

The first poll happens within a tick of startup and may take a few seconds per source (real
network); watch progress in `GET /api/sources` (`last_status`, `last_error`) or the **Sources**
page. The digest can take several seconds with a real model.

### 5) Stop, restart, reset

- Stop the API with **Ctrl+C** (handles SIGINT/SIGTERM cleanly even with open SSE clients) and the
  UI with Ctrl+C in Terminal 2.
- State lives in `./data/` (SQLite `keeper.db`, `policy.toml`, `digests/*.html`). **Reset
  everything:** stop the server and `rm -rf data` — the next start re-seeds (including the five
  default sources, or none with `--news-seed-default-sources false`).
- Upgrading an existing `./data` from the older assistant profile: just start the news profile
  once — it imports the default sources once and leaves the old hidden tables untouched. Data
  directories already on the news profile are never re-seeded (deleted sources stay deleted).
### Updating after pulling changes

```bash
# 1. Backend: rebuild and restart (Ctrl+C the old process first)
cargo build --release --bin keeper
./target/release/keeper serve            # or: cargo run --release -- serve

# 2. Console: restart if you use `npm run start` (production); `npm run dev` hot-reloads code
cd ui && npm run build && npm run start # production build (or keep `npm run dev` running)
```

Database migrations run automatically on start (schema v6), so your `./data` is kept.
If you changed `--ui-origin`, `--auth-tokens`, `.env`, or upgraded the backend, a restart is
required. If the browser still shows stale errors after an upgrade, hard-refresh the tab; the
API now allows both `http://localhost:3000` and `http://127.0.0.1:3000` by default (other
origins need `--ui-origin`).


### 6) Running with auth tokens (optional)

By default every local caller is admin (`local`). To require bearer tokens:

```bash
keeper serve --auth-tokens 'tok-admin:alice:admin,tok-op:bob:operator,tok-view:carol:viewer'
```

The console shows a sign-in gate; enter one of the tokens. Roles: `viewer` (read-only), `operator`
(source CRUD, poll, settings, digest run), `admin` (kill switch, clock, audit, DLQ retry).

### 7) Other CLI subcommands

```bash
# Online backup of the SQLite database (VACUUM INTO)
keeper backup --data-dir ./data --out ./backup-$(date +%F).db

# Live 7-check eval gate against a running server (health, metrics, SSE, settings, sources, digest HTML, items)
keeper eval --base http://127.0.0.1:8787
# exit code 1 if any check fails; --out writes JSON; --token for auth-enabled servers

# Export recorded runs + steps as JSONL "golden cards" for offline regression checks
keeper eval-export --base http://127.0.0.1:8787 --limit 50 --out cases.jsonl 
```

### 8) Using Keeper as a framework in another project

The workspace crates are independent; a new project depends on `keeper-core` (and optionally
`keeper-web`) and implements `keeper_core::app::App`. Full guide with a minimal custom-app example:
**[docs/framework.md](docs/framework.md)**. Quick check that the framework is clean
(no news/URL logic in core) and everything still builds:

```bash
cargo test --workspace          # includes tests/framework_extension.rs (custom app alone, no leaks)
scripts/ci.sh                   # fmt + clippy + tests + UI build + smoke + eval gate + export
```

## Provider configuration

### Using a real model (Fireworks / OpenAI)

`--provider auto` (default) picks Fireworks when `FIREWORKS_API_KEY` is set (env
or `.env`), else OpenAI when `OPENAI_API_KEY` is set, else the mock provider.
With only `FIREWORKS_API_KEY` in `./.env`, `keeper serve` uses
`https://api.fireworks.ai/inference/v1` and
`accounts/fireworks/models/deepseek-v4p1-flash-1214`. Override with
`--provider mock|fireworks|openai`, `--model`, `--base-url`.

### Useful flags

| Flag / env | Default | Meaning |
|---|---|---|
| `--profile` `KEEPER_PROFILE` | `news` | `news` watcher or `assistant` (legacy seeded GTM demo) |
| `--news-seed-default-sources` `KEEPER_NEWS_SEED_DEFAULT_SOURCES` | `true` | seed the 5 example sources on a fresh data dir (bool value required: `true`/`false`) |
| `--news-allow-private-hosts` `KEEPER_NEWS_ALLOW_PRIVATE_HOSTS` | `false` | opt-in for intranet/tests: allow loopback/private IPs and non-80/443 ports |
| `--x-bearer-token` `KEEPER_X_BEARER_TOKEN` (or `X_BEARER_TOKEN` in `.env`) | none | app-only X API v2 Bearer token for `kind = "x"` sources |
| `--x-api-base` `KEEPER_X_API_BASE` | `https://api.x.com` | X API base URL override (tests/mock servers) |
| `--bluesky-api-base` `KEEPER_BLUESKY_API_BASE` | `https://public.api.bsky.app` | Bluesky public API base URL override (tests/mock servers) |
| `--hn-api-base` `KEEPER_HN_API_BASE` | `https://hn.algolia.com` | Hacker News Algolia API base URL override (tests/mock servers) |
| `--follow-config` `KEEPER_FOLLOW_CONFIG` | auto: `<data-dir>/follow.toml` else `./follow.toml` | declarative `follow.toml` synced into sources on startup |
| `--clock-scale`, `--clock-start` | `1.0`, now | simulated clock (e.g. `--clock-scale 0` freezes time for demos/tests) |
| `--ui-origin` | `http://localhost:3000` | allowed console origin(s), comma-separated; loopback aliases (`localhost`, `127.0.0.1`, `[::1]`) on the same port are added automatically |
| `--run-workers` | `4` | legacy agent loop workers (unused by news polling) |
| `--auth-tokens` | empty (dev: local admin) | `token:actor:role,...` (`viewer < operator < admin`) |
| `--webhook-secret` | none | HMAC secret for signed inbound `POST /api/events` (`X-Keeper-Signature: sha256=…`) |
| `--outbox-webhook-url` / `-token` | none | deliver outbox messages (incl. the daily brief Markdown) with retries/DLQ |
| `--outbox-max-attempts`, `--outbox-retry-base-ms` | `5`, `5000` | webhook retry policy; dead-lettered rows can be requeued via `POST /api/outbox/{id}/retry` |
| `--sandbox-url` / `--sandbox-cli` | none | optional sandbox lifecycle (used by legacy assistant tools) |

## Default sources

A fresh `news` data dir seeds (marked `seeded=1`, editable/deletable in **Sources**):

- Anthropic Engineering — https://www.anthropic.com/engineering
- Anthropic Research — https://www.anthropic.com/research
- Claude Dev — https://claude.dev/
- OpenAI Engineering — https://openai.com/news/engineering/
- Google DeepMind — https://blog.google/innovation-and-ai/models-and-research/google-deepmind/

Default sources are **X-aware and switch automatically** on startup:

- **Always**: the 6 web sites above, **Hacker News** searches (`kind = "hn"`: `OpenAI`,
  `Anthropic`, `AI agents`) and two RSS blogs (LangChain Blog
  `https://blog.langchain.com/rss.xml`, Addy Osmani Blog `https://addyosmani.com/feed.xml`).
- **When no working `X_BEARER_TOKEN` is configured** (missing, invalid, or no credits): five
  free **Bluesky** accounts (`kind = "bluesky"`): OpenAI (Bluesky mirror) `openai.xmirror.bot`,
  Anthropic (Bluesky mirror) `anthropicai.xmirror.bot`, Addy Osmani (Bluesky bot)
  `addyosmanibot.bsky.social`, LangChain (Bluesky) `langchain.bsky.social`, Addy Osmani
  (Bluesky) `addyosmani.bsky.social`. Any seeded default X sources are paused (cleared of
  errors). If X mode previously removed the mirrors, they are restored here.
- **When a working `X_BEARER_TOKEN` is configured** (validated at startup with one X API user
  lookup, ~$0.010/day deduped; ~0 cost with no token): the five default **X** accounts
  (`kind = "x"`: @hwchase17, @LangChain, @AnthropicAI, @addyosmani, @OpenAI) are created/enabled
  and the five seeded Bluesky mirror defaults (plus their stored items) are removed. Your own
  Bluesky additions (`seeded = 0`, e.g. via follow.toml or UI) are never removed. If the token
  is invalid or out of credits, validation fails and the free mirrors stay active (a warning is
  logged).

Existing data directories from the legacy `assistant` profile are upgraded on the
first start with the news profile: the default sources are imported once and the
old assistant tables are left in place (hidden from the news UI). A data dir
already running the news profile is never re-seeded for web sources; older news data dirs
receive the default free follows once on the next startup (guarded separately, so a deleted
account is not restored).

You can also drop a `<data-dir>/sources.toml` before first start:

```toml
[[source]]
name = "Custom Feed"
url = "https://example.com/feed.xml"
kind = "rss"            # optional: auto|rss|atom|html (default auto)
category = "Custom"
fetch_interval_minutes = 30
max_items = 20
# item_selector = "article"     # optional CSS selector for HTML pages
# include_pattern = "/news/"    # optional URL substring filter
```

## Following people: free sources (Bluesky, Hacker News, RSS) + optional X

Keeper keeps people/lab updates in a separate **Following** feed, distinct from website stories.
The **free stack** needs no API keys or credits:

- **Bluesky** (`kind = "bluesky"`) — free, keyless public API
  (`https://public.api.bsky.app`). Auto-managed free fallback: when X is unavailable Keeper
  seeds/enables `openai.xmirror.bot`, `anthropicai.xmirror.bot`, `addyosmanibot.bsky.social`,
  `langchain.bsky.social`, `addyosmani.bsky.social`; when a valid X token is active those
  seeded defaults are removed. You can still add extra Bluesky people explicitly in
  `follow.toml` (`[[bluesky]]`) or Sources — those are never auto-removed. Mirror bots are
  third-party/unofficial (can lag or stop), which is why a working X token replaces them.
- **Hacker News** (`kind = "hn"`) — free keyless Algolia API (`https://hn.algolia.com`) with an
  incremental `created_at_i` cursor per query. Default queries: `OpenAI`, `Anthropic`,
  `AI agents`. HN stories are links/news, so they appear in the web **Items**/Latest stories and
  the main brief sections (not in Following).
- **Direct RSS/Atom** — LangChain Blog (`https://blog.langchain.com/rss.xml`) covers
  @LangChain; Addy Osmani Blog (`https://addyosmani.com/feed.xml`); plus existing web sources
  (Anthropic Engineering/Research, Claude Dev, OpenAI Engineering, Google DeepMind).
- **Optional extras** — `https://simonwillison.net/atom/everything/` (high-volume AI link blog,
  commented example in `follow.toml`), Hugging Face blog
  `https://huggingface.co/blog/feed.xml`, Lobsters `https://lobste.rs/rss`.

### Adding more people from `follow.toml` (config)

Drop people in **`follow.toml`** and restart Keeper — no UI clicking required (the default
Bluesky mirrors and default X accounts are managed automatically as described above; list
explicit `[[bluesky]]`/`[[x]]` entries here only for extra people). The repo root ships a
`follow.toml`; Keeper resolves it as: `--follow-config <path>` /
`KEEPER_FOLLOW_CONFIG` → `<data-dir>/follow.toml` → `./follow.toml` in the working directory
(auto-detected only when default seeding is on). On every startup it **upserts** entries by
normalized URL: creates missing sources and updates name/category/enabled/kind; it never deletes
sources (UI-added sources and entries removed from the file stay in Sources). Invalid entries
are logged and skipped.

```toml
[[bluesky]]
handle = "someone.bsky.social"     # or https://bsky.app/profile/<handle>
name = "Someone"                    # optional (defaults to @handle)
category = "AI"
# enabled = true                    # optional; omit to preserve the UI pause state

[[hn]]
query = "LangChain"                 # raw query or hn.algolia.com/?query=...

[[rss]]
name = "Some Blog"
url = "https://example.com/feed.xml"
category = "AI"

# Optional paid X accounts (needs X_BEARER_TOKEN + credits):
# [[x]]
# handle = "@OpenAI"
```

You can also add people in the console: **Sources → New source** with type
**`bluesky — Bluesky (free)`** (enter `@handle` or profile URL), **`hn — Hacker News search (free)`**
(enter a query), **`x — X (Twitter, paid)`**, or standard `auto`/`rss`/`atom`/`html`.

### Where followed accounts appear

- **Following** page (`/following`; legacy `/x` redirects here) — dedicated feed for X + Bluesky
  sources: platform avatars (blue Bluesky / black X), account filter chips, All/Unread toggle,
  optimistic mark read/unread, mark-all-read scoped to social accounts.
- **Today** — "From people you follow" strip with the latest 3 social posts; web "Latest stories"
  exclude X/Bluesky.
- **Items** — web archive (websites, RSS, Hacker News); social accounts hidden from its filter
  and mark-all-read.
- **Daily brief** — website/HN sections as before plus a separate **Following** section at the
  end of the HTML and Markdown (social posts, newest first; model only ranks web/HN stories).

### Optional paid X (Twitter) accounts

Complete X coverage uses the official X API v2 with pay-per-use credits and fits the same
Following feed. Once a valid token is present, Keeper automatically enables the five default X
accounts and removes the seeded Bluesky mirror defaults (see "Default sources" above); no
`follow.toml` edit is needed for those five. Setup:

1. X developer account + app (`console.x.com` / `developer.x.com`), add pay-per-use credits
   ($0.005 per post read, $0.010 per user lookup; same resource within a UTC day not billed
   again; new payers get $20 free credits after adding a card + first purchase). See
   `docs/x-twitter-feasibility.md`.
2. Generate an app-only Bearer token and add it to `./.env`, then restart:
   `printf '\nX_BEARER_TOKEN=your_app_bearer_token\n' >> .env` (never commit it). Also
   accepted: `KEEPER_X_BEARER_TOKEN`, `--x-bearer-token`.
3. On restart Keeper validates the token (one user lookup), enables the five default X
   accounts and removes the seeded Bluesky mirrors. Add extra X accounts via Sources (type `x`,
   `@handle` / `x.com/handle` / profile URL) or `[[x]]` in `follow.toml`.

Incremental `since_id` cursors mean only new posts are billed; 15–60 minute intervals are
recommended (~$0.25/day for 10 accounts at ~50 new posts/day, plus one deduped $0.010 user
lookup at startup to validate the token). If the token is missing/invalid/out of credits,
validation fails and the free Bluesky mirrors stay active; explicitly added X sources would
record the error on Sources. X polling excludes replies/retweets, expands `t.co` links, and
maps posts to `https://x.com/<handle>/status/<id>`.

## How polling works

1. A background loop (every tick, disabled while the KILL switch is engaged)
   claims sources whose interval elapsed (`fetch_interval_minutes`, default 60,
   range 5–1440; `max_items` default 25, range 1–100) and polls up to 8 at a time
   with bounded concurrency (4). `kind = "x"` uses the official X API v2 (cached user
   id + `since_id`), `kind = "bluesky"` the public Bluesky AppView API, `kind = "hn"`
   the Algolia HN search API (`since` cursor); everything else uses the feed/HTML path
   below (RSS/Atom entries are capped to the source `max_items`). News polling allows
   feed/page bodies up to 12 MB (METR's full-content RSS feed is ~6.6 MB) while the
   `web_fetch` tool keeps its 2 MB cap.
2. **Auto discovery**: fetch the source URL. If the body parses as a feed, use it.
   Otherwise look for `<link rel="alternate" type="application/rss+xml|atom+xml">`
   and for feed-like `href`s (`/rss/`, `/feed.xml`, `…`), preferring one in the
   same path section as the page; the discovered `feed_url` and `kind` are stored
   on the source. If no feed exists, extract headline anchors from the HTML page
   (heuristics: skip nav/header/footer/aside, require headline-like text, same
   host/subdomain, skip tag/login/about/privacy/etc paths, optional
   `item_selector` + `include_pattern`, score article/h1–h3/title-class contexts).
3. Each extracted item is canonicalized (`news::url::canonical`: lowercase host,
   no fragment/default port/lang, tracking params `utm_*`/`fbclid`/`gclid`/… removed,
   query sorted, trailing slash stripped) and inserted with `INSERT OR IGNORE`
   keyed on the unique canonical URL — re-polling is idempotent.
4. The source row records `last_polled_at`, `last_status` (`ok`/`error`),
   `last_error`, `last_new_count`; SSE publishes `source_polled`,
   `source_changed` and (when new items arrive) `news_items_added`.

Fetch safety: `web::net` refuses non-http(s), userinfo, blocked drop-box hosts,
non-public DNS answers (loopback, private, link-local, CGNAT, metadata, …),
packets are DNS-pinned to checked addresses, redirects re-validated per hop, only
ports 80/443 by default, 2 MB body cap, text/XML/JSON content types only.
`--news-allow-private-hosts true` is the explicit opt-in for intranet sites and
integration tests.

## The daily brief

- **Schedule**: `news.settings` (Settings page / API) holds `digest_time`
  (`HH:MM`, default `08:00`), `tz_offset_minutes` (fixed offset, default `0` =
  GMT/UTC — UK; range -720..840), `top_n` (default 8, range 1–30) and `interests`
  (free text guiding ranking/blurbs). The loop checks each tick: once local time
  has passed `digest_time` and no digest exists for that local date, it generates
  one (catch-up after downtime works by date).
- **Window**: rolling last 24 hours (`first_seen_at` in window or `published_at`
  in window), up to 200 items fed to the editor prompt (title/summary/URL,
  truncated, labelled untrusted data).
- **Model step**: one direct `provider.complete` call (no tools) asking for strict
  JSON `{headline, intro, sections:[{title, items:[{id, blurb}]}]}`. The reply is
  parsed leniently (code fences stripped) and validated: only real item ids,
  no duplicates, ≤ `top_n`, non-empty sections/blurbs, lengths capped. The model
  never writes HTML.
- **Followed accounts**: items from social sources (`x` and `bluesky`) are excluded from
  the model prompt and rendered in a separate **Following** section at the end of the HTML
  and Markdown (author badge + post text/link). If there are only social posts, no model
  call is made and the fallback edition still carries the Following section.
- **Render**: Rust builds the Markdown (outbox/webhook payload) and a
  self-contained HTML document (inline CSS, light editorial styling + print styles, all dynamic text
  HTML-escaped, non-http(s) URLs rendered inert, `target="_blank"
  rel="noopener noreferrer"`). With a plan: ranked section cards + an “Also new”
  list of the remaining items. Without a plan: deterministic edition grouped by
  source (newest first). Zero items: a “Quiet day” brief.
- **Persistence**: one row per local date in `digests` (`digest_items` holds
  included ids + ranks), standalone file `<data-dir>/digests/YYYY-MM-DD.html`,
  a `runs` row (`trigger='digest'`) with one model `step` (usage/tokens/cost
  recorded), and an outbox message pushed only when the digest is new or its
  content hash changed. `POST /api/news/digest/run` regenerates today's edition
  on demand; a process-wide mutex ensures concurrent calls produce one digest.
- **Fallback**: provider error or invalid JSON → deterministic edition with
  `generated_by='fallback'` and `fallback_reason` set; the HTML is still complete.

## Console (`ui/`)

A light, Apple News–inspired editorial console: warm-off-white canvas, white cards with
hairline borders and a news-red accent, persistent left sidebar (brand, icon nav, live SSE
status + simulated clock), SF-style typography and updated standalone brief template.
Navigation is cached in memory (stale-while-revalidate, invalidated by SSE events) with
skeleton loaders and optimistic read-state toggles so pages feel instant; no extra
dependencies were added.

- **Today** (`/`) — editorial date header, status badges (sources/unread/edition type),
  embedded HTML brief (`iframe` with `srcDoc` + CSP/sandbox), **Open HTML** / **Download**
  (standalone file `keeper-brief-YYYY-MM-DD.html`) / **Run digest now**; fallback
  reason when applicable; "From people you follow" strip; web "Latest stories" feed;
  coverage stats and source health rail.
- **Following** (`/following`) — dedicated feed for X + Bluesky accounts: platform avatars
  (blue Bluesky / black X), account filter chips, All/Unread toggle, post cards with
  author/time/text and "View on Bluesky"/"View on X", optimistic mark read/unread and
  mark-all-read scoped to social accounts; "Add account" links to Sources.
- **Sources** (`/sources`) — add/edit form (name, URL, category, type (auto/rss/atom/html/x/bluesky/hn), poll
  interval, max items, advanced CSS selector + URL filter, enabled), per-source
  status/error/last-polled/counts, Poll now, Pause/Enable, Edit, Delete.
- **Items** (`/items`) — source filter, debounced search, unread-only toggle,
  mark read/unread, mark all read (all or current source).
- **Runs** (`/runs`, `/runs/[id]`) — run list and step trace, including digest
  runs (model plan vs fallback, timing, usage/cost).
- **Settings** (`/settings`) — digest time, timezone (GMT/UK default + common
  offsets/custom), top N, interests; System card (provider, schema version,
  kill switch, model calls/hour, metrics/health links) and audit log tail.
- Auth gate (bearer token), kill-switch banner, live SSE status and simulated clock are
  shared across pages; mobile gets a compact top bar with horizontal nav.

## HTTP API

JSON, `snake_case`, timestamps are simulated-clock unix ms; CORS origin is
`--ui-origin`. Roles: `GET` → viewer, mutations → operator, kill/clock/audit/
DLQ-retry → admin (dev mode without `--auth-tokens`: every caller is `local`
admin).

News:
- `GET /api/sources` → `{sources:[{…, unread, item_count, new_24h}]}`;
  `POST /api/sources`; `GET|PUT|DELETE /api/sources/{id}`;
  `POST /api/sources/{id}/poll` (synchronous poll result `{status,new_items,error}`)
- `GET /api/news/items?source_id=&kind=&exclude_kind=&q=&unread=1&limit=&before_id=&since=` →
  `{items:[{…, source_name, source_kind}], unread_total}` (`kind`/`exclude_kind` accept
  comma-separated kinds, e.g. `kind=x,bluesky` for the Following feed and
  `exclude_kind=x,bluesky` for the web archive; `unread_total` reflects the same scope)
- `POST /api/news/items/{id}/read` `{"read":true|false}`;
  `POST /api/news/read-all` `{"source_id"?, "kind"?, "exclude_kind"?}` (e.g.
  `{"kind":"x,bluesky"}` marks only followed posts read; `{"exclude_kind":"x,bluesky"}`
  only web/HN items)
- Source validation/normalization: `kind:"x"` accepts `@handle` / handle / x.com/twitter.com
  URL → `https://x.com/<handle>`; `kind:"bluesky"` accepts `@handle` / handle / bsky.app
  profile URL → `https://bsky.app/profile/<handle>`; `kind:"hn"` accepts a raw query (or
  `hn.algolia.com/?query=…`) → `https://hn.algolia.com/?query=<encoded>`; missing names
  default to `@handle` / `HN: query`
- `GET|PUT /api/news/settings` (`digest_time`, `tz_offset_minutes`, `top_n`,
  `interests`)
- `GET /api/digests?limit=30`; `GET /api/digests/latest`;
  `GET /api/digests/{date}` (metadata + `markdown`);
  `GET /api/digests/{date}/html` (`text/html; charset=utf-8`, the standalone
  brief); `POST /api/news/digest/run` (regenerate today, returns metadata +
  `regenerated:true`)

Operations (kept from Phase 0/1): `GET /api/health`, `/healthz`, `/readyz`,
`/metrics`, `/api/control`, `POST /api/control/kill`, `POST /api/control/clock`,
`GET /api/audit`, `GET /api/runs`, `GET /api/runs/{id}`, `GET /api/evals/summary`,
`GET /api/outbox`, `POST /api/outbox/{id}/feedback`, `POST /api/outbox/{id}/retry`,
`GET/POST /api/events` (signed webhook entry + dedupe), `POST /api/events/{id}/retry`,
plus the legacy assistant routes (sessions/messages, approvals, timers, memory,
notes, reminders, goals, sandboxes).

`GET /api/stream` — SSE: `id: <seq>`, `event: <kind>`, `data: <json>`; fresh
connects get `event: resync`; reconnects with `Last-Event-ID` replay missed
events from the in-process ring buffer (or resync on gap/lag). Kinds include
`source_changed`, `source_polled`, `news_items_added`, `news_item_read`,
`news_settings_changed`, `digest_published`, `run_started`, `step`,
`run_finished`, `outbox_delivered`, `outbox_delivery_failed`, `control_changed`,
plus the legacy kinds.

## Data layout (SQLite schema v6)

`<data-dir>/keeper.db` (WAL). Core tables (`crates/keeper-core`): `events`,
`timers`, `sessions`, `messages`, `runs`, `steps`, `approvals`, `outbox`,
`memory_files`, `memory_versions`, `model_usage`, `tool_effects`, `audit_log`,
`meta`. News app tables (`crates/keeper-news`): `sources`, `news_items` (unique
canonical `url`; X posts use `https://x.com/<handle>/status/<id>`, Bluesky
`https://bsky.app/profile/<handle>/post/<rkey>`, HN story URLs or `news.ycombinator.com/item`),
`digests`
(unique `digest_date`), `digest_items`, settings and cursors in `meta`
(`news.settings`, `news:x:uid:*`, `news:x:since:*`, `news:hn:since:*`). Assistant app tables (`crates/keeper-assistant`):
`goals`, `goal_snapshots`, `feedback`, `workspace_notes`, `sent_reminders`.
Digest files live in `<data-dir>/digests/`. `keeper backup --data-dir ./data --out
snap.db` takes a consistent online snapshot (`VACUUM INTO`).

## Testing and verification

```bash
cargo test --workspace                       # full suite incl. framework extension test + social/free-source mock tests (tests/x_source.rs, tests/free_sources.rs)
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cd ui && npm run build                       # TypeScript + production build
scripts/smoke.sh                             # boots the real binary (mock, no network) and drives the news flow → SMOKE PASS
./target/debug/keeper eval --base http://127.0.0.1:8787
./target/debug/keeper eval-export --base http://127.0.0.1:8787 --limit 50 --out cases.jsonl
scripts/ci.sh                                # fmt + clippy + tests + UI build + smoke + eval gate + export
```

- `keeper eval` — 7 live checks against a running server: `health`, `metrics`,
  `sse_stream`, `settings_roundtrip`, `sources_crud`, `digest_html`,
  `items_read_api`; exits 1 on any failure (usable as a deploy gate).
- `keeper eval-export` — JSONL "golden cards" from recorded runs + steps
  (`expected {status, outcome, tools_used, model_calls}`, `usage`), including
  digest runs.
- `scripts/bench.sh` / `scripts/loadtest.sh` / `examples/loadtest.rs` remain from
  the runtime load tests (see `docs/perf/`); they exercise the legacy
  session-message/run path.
- Manual scenarios: [TESTING.md](TESTING.md). Architecture/history:
  `docs/superpowers/specs/2026-12-28-keeper-news-watcher-design.md`,
  `docs/superpowers/plans/2026-12-28-keeper-news-watcher-plan.md`,
  `docs/production-readiness.md`, `docs/whitepaper/index.html`.

## Troubleshooting

| Symptom | Cause / fix |
|---|---|
| **“Failed to fetch”** / “Cannot reach Keeper API at http://localhost:8787” | The browser could not reach the API: either `keeper serve` is not running, or the console was opened on an origin the API's CORS allowlist rejects (most common: opening `http://127.0.0.1:3000` against an old binary that only allowed `http://localhost:3000`). Restart `keeper serve` with the current build — loopback aliases (`localhost` / `127.0.0.1` / `[::1]` on the same port) are now allowed automatically. For any other origin (LAN IP, custom port, reverse proxy), start the API with `--ui-origin <that origin>` (comma-separated list supported). Also check `curl http://127.0.0.1:8787/api/health` and that `ui/.env.local` does not point `NEXT_PUBLIC_API_BASE` at the wrong host/port. |
| Console stuck on “Connecting to Keeper…” | API unreachable from the browser (same CORS/not-running causes above). The UI now times out after 5 s and shows the actionable retry notice; verify the API is listening on `127.0.0.1:8787` and restart it with the current build. |
| `401 authentication required` / `403 forbidden` | Auth tokens are enabled (`--auth-tokens`); sign in with a token of a sufficient role (`viewer < operator < admin`). |
| `--news-allow-private-hosts` error from clap | Boolean flags need an explicit value: `--news-allow-private-hosts true` (env `KEEPER_NEWS_ALLOW_PRIVATE_HOSTS=true`). |
| Digest is stuck on “fallback edition” | Provider returned non-JSON (the mock provider always does this). Add `FIREWORKS_API_KEY` to `./.env` and restart for AI editions; fallback briefs are complete and deterministic. |
| Sources show errors / 0 items | Check the source card's `last_error` (SSRF refusal, HTTP error, or JS-rendered HTML with no links/feed). Add an RSS feed URL or a CSS `item_selector`. |
| Old process still running after pulling changes | Restart `keeper serve` (Ctrl+C, rerun — old processes keep the old CORS/schema behavior) and restart `next dev` after UI changes. |

## Known limits

- Timezone is a fixed UTC offset (default GMT/UK offset 0): correct year-round
  for GMT/UTC and suitable for manual schedules, but it does not apply UK/EU
  daylight-saving transitions automatically — adjust the offset in Settings if
  you want 08:00 local during BST (set offset +60).
- HTML extraction is heuristic: sites whose content is rendered entirely by
  JavaScript (no article links/feed in the HTML) yield 0 candidates; add an RSS
  feed URL or a CSS `item_selector` when available. Sites behind bot protection
  report the HTTP refusal/error on the source row.
- Single server process, SQLite storage, in-process SSE replay buffer (bounded);
  reconnect gaps trigger `resync` and snapshot refetch. Static bearer tokens (no
  OIDC yet); single operator view (no per-user read state across users).
- Polling only goes to public addresses unless `--news-allow-private-hosts` is set;
  DNS pinning, redirect and content-type rules still apply.
- The legacy `assistant` profile (notes/goals/approvals/dream/chat) keeps its
  backend modules and APIs but has no console pages in the news UI.
- Without a working X token, Following relies on third-party X→Bluesky mirror bots for
  OpenAI/Anthropic/Addy and has no mirror for @hwchase17; mirror accounts can lag or disappear.
  A valid `X_BEARER_TOKEN` + pay-per-use credits switches Keeper to real X automatically
  (replies/retweets and media are not collected). Hacker News search covers lab news/links
  rather than personal posts.

## Source articles

- White paper: `docs/whitepaper/index.html` (Rust vs Python Deep Agents, measured)
- https://www.langchain.com/blog/building-persistent-agents
- https://www.langchain.com/blog/what-weve-learned-building-proactive-agents
- https://claude.com/resources/articles/building-always-on-agents
