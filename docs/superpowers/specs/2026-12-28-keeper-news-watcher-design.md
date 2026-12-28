# Keeper News Watcher — Design

Date: 2026-12-28
Status: awaiting approval

## Intent

Convert Keeper from a commitments/goals assistant ("GTM agent" demo) into a
**website monitoring + daily news brief** application:

- The user maintains a list of websites to watch, entirely from the console UI.
- Keeper polls those sites on a schedule, extracts **new** items (articles, posts,
  releases), dedupes them, and stores them.
- Once a day (configurable time + timezone) Keeper compiles a **Daily Brief**:
  a standalone, styled **HTML page** ranking and summarizing the day's new items
  (with the model's editorial pick and a deterministic fallback), visible in the
  console and downloadable as an `.html` file.
- The console UI is re-shaped around this use case: **Today · Sources · Items ·
  Runs · Settings**. GTM pages (Threads/Feed/Goals/Memory/World/Timers/Control)
  are removed from navigation; the underlying engine (SQLite store, timers, SSE,
  outbox/webhook delivery, policy, audit, auth, metrics, kill switch, evals,
  CLI) stays and is reused.

### Goals

1. Configure sources via UI: add / edit / pause / delete / poll-now, including
   sites without feeds (HTML listing pages).
2. Deterministic, cheap ingestion: polling never depends on the LLM; only
   dedupe-safe extraction and storage.
3. Reliable new-content detection: canonical URLs, per-source dedupe, tracking
   parameter stripping, global URL dedupe, per-source error capture.
4. Daily Brief as self-contained HTML (inline CSS, no external assets), plus a
   Markdown version pushed to the existing outbox (and optional webhook).
5. Runs reliably unattended: catch-up digest after downtime, kill-switch aware,
   model failure never loses the brief (deterministic fallback).
6. Keep the app's existing guarantees: auth roles, audit log, SSE live updates,
   metrics, eval gate, CI script, 100+ tests green.

### Non-goals (v1)

- Multi-user accounts, per-user source lists or read states.
- Full-text article extraction / paywall handling / JS-rendered sites (SPA
  pages whose list is rendered client-side; note in UI error when 0 candidates).
- Email/Slack native connectors (outbound webhook already exists; a relay is
  out of scope).
- Vector/semantic search over items; simple SQL `LIKE` search + filters.
- Keeping GTM screens in the news UI (backend code/APIs remain; `--profile
  assistant` keeps the legacy seeded demo and tests).

## Approaches considered

### A. Content source ingestion

1. **RSS/Atom-first with HTML fallback (chosen).** Discover feed via feed parse
   or `<link rel="alternate">`, parse with `feed-rs`; if no feed, scrape listing
   page anchors with `scraper` heuristics (optionally a user CSS selector and
   URL substring filter). Trades: needs two parsers and heuristics, but covers
   most sites robustly and cheaply, and feeds give clean titles/dates/excerpts.
2. **Pure HTML scraping for every site.** One path, but brittle: loses metadata
   (published date, summary), needs per-site tuning, higher false positives.
3. **LLM/browser-driven extraction during polling.** Most general but slow,
   costly, non-deterministic, and makes ingestion depend on provider uptime.
   Rejected: model work belongs in the daily editorial digest, not the poll loop.

### B. Digest editorial generation

1. **Model ranks + summarizes into strict JSON; Rust renders HTML (chosen).**
   One `provider.complete` call per brief; model returns `{headline, intro,
   sections:[{title, items:[{id, blurb}]}]}` referencing item ids; Rust validates
   ids and renders a fixed HTML template (all text escaped). On any provider or
   parse failure, a deterministic fallback template renders all items grouped
   by source. Trades: small JSON-schema adherence risk, mitigated by strict
   validation + fallback and never trusting model HTML.
2. **Model writes raw HTML.** Simplest, but unsafe (injection) and inconsistent
   styling. Rejected.
3. **No model — deterministic brief only.** Cheapest and fully reliable, but
   doesn't "extract and summarize" meaningfully. Rejected as primary; kept as
   the fallback path.

### C. Scheduling + execution seam

1. **Dedicated `news` runtime task + direct provider call (chosen).** New
   `news::poller` loop (every tick, polls due sources) and `news::digest` job
   (due check by configured local time; also called synchronously by "Run
   digest now"). Digest writes a `runs` row (`trigger="digest"`) + model step so
   the Runs view and cost/usage accounting keep working. Trades: a parallel path
   beside the agent loop, but digest output is structured HTML, which the
   tool-loop runner does not produce.
2. **Enqueue a `timer` event and run through the agent loop with a tool
   `publish_digest`.** Reuses dispatcher/worker, but the model then loops with
   tool calls (more tokens, nondeterministic behavior, harder to guarantee
   fallback and idempotency). Rejected.
3. **External cron hitting an API endpoint.** Requires an external scheduler;
   rejected for a self-contained app.

### D. UI conversion

1. **Replace console with news pages (chosen, per user).** New nav: Today,
   Sources, Items, Runs, Settings. Old pages removed from app routes. Auth gate,
   kill banner, SSE live provider, design system (dark "ops console" theme)
   retained.
2. Keep both consoles behind a mode toggle. Rejected: doubles UI surface and
   tests for a demo.

## Decisions from the conversation

- HTML output = styled in-app **Today** page rendering the digest plus a
  standalone downloadable HTML file (`/api/digests/{date}/html`, copy saved in
  `<data-dir>/digests/YYYY-MM-DD.html`).
- Sources configurable in the UI (persisted server-side); a site list will be
  provided later — no hard-coded sites.
- Monitored sites may be RSS/Atom feeds or plain HTML pages (both supported).
- Existing UI is replaced by a news-focused console; GTM backend pieces stay
  compiled and tested via the `assistant` profile.
- Defaults: daily brief at **08:00** in a **configurable timezone offset**;
  top 8 items ranked/summarized + remainder listed; console + optional webhook
  outbox push.

## Detailed design

### Config & profiles (`src/config.rs`, `src/main.rs`)

- `profile: Profile` enum `News` (default) | `Assistant`, flag `--profile`
  (`KEEPER_PROFILE`).
- `news_allow_private_hosts: bool` default **false**, flag
  `--news-allow-private-hosts`: opt-in for intranet sites and integration tests
  using local HTTP servers. When false, news fetches go through the existing
  SSRF protections (public IPs only, ports 80/443, DNS-pinned, redirect
  re-validation, 2 MB cap, text/XML/JSON content types only).
- News defaults live in the DB settings (editable via UI), not in CLI flags.
- `Profile::Assistant` keeps the current seed (notes, heartbeat, dream, goals,
  weekly review, seeded note_changed event) and legacy behavior.

### Schema v6 (`src/db.rs`)

New tables (created in `migrate`, version bumped 5 → 6):

```sql
CREATE TABLE IF NOT EXISTS sources(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  url TEXT NOT NULL UNIQUE,
  feed_url TEXT,                    -- resolved RSS/Atom URL when discovered
  kind TEXT NOT NULL DEFAULT 'auto',-- auto | rss | atom | html
  category TEXT,                    -- free label, e.g. "Tech"
  enabled INTEGER NOT NULL DEFAULT 1,
  fetch_interval_minutes INTEGER NOT NULL DEFAULT 60,
  max_items INTEGER NOT NULL DEFAULT 25,
  item_selector TEXT,               -- optional CSS selector for HTML pages
  include_pattern TEXT,             -- optional URL substring filter
  last_polled_at INTEGER,
  last_status TEXT NOT NULL DEFAULT 'never',  -- never | ok | error
  last_error TEXT,
  last_new_count INTEGER NOT NULL DEFAULT 0,
  seeded INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS news_items(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  source_id TEXT NOT NULL,
  url TEXT NOT NULL UNIQUE,         -- canonicalized
  title TEXT NOT NULL,
  summary TEXT,
  author TEXT,
  published_at INTEGER,
  first_seen_at INTEGER NOT NULL,
  read_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_news_items_source_seen ON news_items(source_id, first_seen_at DESC);
CREATE INDEX IF NOT EXISTS idx_news_items_seen ON news_items(first_seen_at DESC);

CREATE TABLE IF NOT EXISTS digests(
  id TEXT PRIMARY KEY,
  digest_date TEXT NOT NULL UNIQUE, -- YYYY-MM-DD in configured tz
  window_start INTEGER NOT NULL,
  window_end INTEGER NOT NULL,
  headline TEXT NOT NULL,
  markdown TEXT NOT NULL,
  html TEXT NOT NULL,
  generated_by TEXT NOT NULL,       -- model | fallback
  fallback_reason TEXT,
  content_hash TEXT NOT NULL,
  item_count INTEGER NOT NULL DEFAULT 0,
  model TEXT,
  run_id TEXT,
  outbox_id INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS digest_items(
  digest_id TEXT NOT NULL,
  item_id INTEGER NOT NULL,
  rank INTEGER,                     -- 1..top_n for ranked items, NULL for "also new"
  PRIMARY KEY(digest_id, item_id)
);
```

News settings persisted in `meta` under key `news.settings` as JSON:
`{digest_time:"08:00", tz_offset_minutes:0, top_n:8, interests:""}` (defaults
when absent). `tz_offset_minutes` is a fixed offset (-720..=840), sufficient
for a single-operator tool and avoids a tz database dependency; UI offers a
select of common offsets incl. +05:30 (Asia/Colombo), UTC, US/EU zones.

No foreign-key enforcement (SQLite default); store functions cascade manually:
deleting a source deletes its items (and `digest_items` rows referencing them,
leaving digest HTML intact).

### News module (`src/news/`)

- `mod.rs` — public entry points: `poll_source`, `poll_due`, `generate_digest`,
  `run_due_digest`, `news_settings`, `render_*`.
- `url.rs` — canonicalization: resolve relative URLs, lowercase scheme/host,
  drop fragment and default ports, strip tracking params (`utm_*`, `fbclid`,
  `gclid`, `mc_cid`, `mc_eid`, `igshid`, `ref_src`), sort remaining query
  params, strip trailing slash, reject non-http(s)/userinfo; `sha256` hash for
  change detection.
- `fetch.rs` — thin wrapper over `web::net` with an options struct:
  `fetch(url, allow_private)` using a new
  `web::net::fetch_with_options(url, headers, FetchOptions { allow_private })`.
  `allow_private` permits any port and non-public IPs (only when configured).
  Error type `Refused/Timeout/Http` reused; status 304/4xx/5xx mapped cleanly.
- `parse.rs`
  - Feed parsing with `feed-rs`: entries → `RawItem { url, title, summary
    (content_text/description truncated ~400 chars, HTML stripped), author,
    published_at (published or updated) }`. Detect feed by content type/parse
    attempt.
  - Feed discovery: parse HTML with `scraper`; find
    `<link rel="alternate" type="application/rss+xml|application/atom+xml">`;
    resolve URL; persist `feed_url` + `kind` on the source after successful
    discovery (and on `kind=auto` success).
  - HTML listing extraction: candidates from `item_selector` (if set, links
    inside matched elements) else all `<a href>`; score/prefer anchors inside
    `article`, `h1..h3`, or class/id hints (title/headline/post/story/item),
    require headline-like text (≥ 25 chars or ≥ 5 words), same host (or
    subdomain of source host), skip root/tag/login/share/media links; optional
    `include_pattern` substring; take document order capped at `max_items`.
    Title = anchor text collapsed, fallback from URL slug; summary = nearest
    parent paragraph text (≤ 300 chars) if present.
- `store.rs` (or `src/store/{sources,news_items,digests}.rs` following the
  existing store layout):
  - Sources CRUD, `due(now, limit)` (`enabled=1 AND (last_polled_at IS NULL OR
    last_polled_at <= now - fetch_interval_minutes*60000)`), `mark_polled`.
  - Items: `insert_ignore` (canonical URL unique), `list` with filters
    (source, q LIKE, unread, since, limit, before_id), `mark_read` / `read_all`,
    `counts_by_source`, `unread_count`.
  - Digests: `upsert_daily` by `digest_date`, `latest`, `get_by_date`, `list`,
    `set_outbox`, `items_for`.
  - Settings get/put in `meta`.
- `poller.rs` — `poll_source(db, bus, source, allow_private, now)`:
  1. fetch (feed_url if known, else url); on failure: `mark_polled(err)`, SSE
     `source_polled`, return error result.
  2. parse; if kind=auto and feed_url empty: try body-as-feed → discovery →
     fetch discovered feed → else HTML listing from already-fetched body.
  3. canonicalize + insert-ignore; collect newly inserted items.
  4. `mark_polled(ok, new_count)`, emit SSE `source_polled {source_id, status,
     new_items, error?}` and, if new > 0, `news_items_added {source_id, count}`.
  - `poll_due(db, bus, now, allow_private, limit=8)`: fetch due sources with
    bounded concurrency (up to 4 via `futures_util::stream::iter(...).buffer_unordered(4)`),
    each wrapped in a timeout (20 s via web::net). Logs outcomes with tracing.
  - Runtime loop in `runtime/mod.rs`: a spawned task every `tick_ms` (reuses
    config tick; cheap SQL check) calls `news::poll_due` when not killed.
    Kill switch engaged → skip. Errors logged, never panic the loop.
- `digest.rs`
  - `due_digest_date(now, settings) -> Option<String>`: compute local date/time
    from `now + tz_offset_minutes`; due if local time ≥ digest_time and no
    digest row for that local date. `run_due_digest` creates it if due (catch-up
    works after downtime because only the date matters).
  - `generate_digest(db, provider, clock, bus, settings, force, date)`:
    - Window: `[now - 24h, now]` (rolling 24 hours, stored on digest). Manual
      reruns recompute the same rolling window and update today's row.
    - Collect new items (`first_seen_at` in window, or `published_at` in
      window), cap 200 newest. Zero items → deterministic "quiet day" brief.
    - If items > 0 and provider configured: one `provider.complete` call with
      system prompt "You are the editor of a daily news brief… return strict
      JSON `{headline, intro, sections:[{title, items:[{id, blurb}]}]}`; pick
      at most `top_n` items; group into 2–4 sections; 1–2 sentence blurbs;
      prioritize by importance and the reader's interests; only use provided
      ids; no prose outside JSON." User message: settings `interests`, `top_n`,
      date, and item list `[id] source | published | title | summary | url`
      (summaries truncated ~280 chars, untrusted-content note). No tools.
    - Parse JSON robustly: strip code fences, locate first `{`…last `}`; validate
      ids exist, dedupe ids, cap `top_n`, drop empty sections/blurbs, cap text
      lengths. On any error → fallback (deterministic template; record
      `generated_by='fallback'`, `fallback_reason`).
    - Build Markdown (headline, intro, sections with linked items, "Also new"
      list) and self-contained HTML via `render.rs` (hand-written template with
      inline CSS, HTML-escaping helper, responsive/print-friendly, links
      `rel="noopener noreferrer" target="_blank"`, source pills, date, footer
      with counts). Never inject model-supplied HTML.
    - Record a `runs` row (`trigger="digest"`, `session_id="main"`,
      `status="done"`, `outcome="messaged"` or `"quiet"`, model calls/tokens/
      cost from response usage, one `steps` row kind `model` name `digest`
      storing the request summary and response JSON or fallback reason).
    - Upsert digest for the local date (preserve `id`; update content/hash/
      timestamps/window). Write `<data-dir>/digests/{date}.html`. If the row is
      new or `content_hash` changed: push an outbox message (Markdown brief,
      `run_id` = digest run), store `outbox_id`; dispatcher delivers it in-DB /
      to webhook as configured. Publish SSE `digest_published {date, id,
      generated_by, item_count}`.
    - Concurrency: in-process `tokio::sync::Mutex` guard so the loop and a
      manual `Run digest now` never generate simultaneously.
  - On digest, optionally prune nothing in v1 (archive keeps all items).
- `render.rs` — HTML and Markdown templates; `escape_html`,
  `render_digest(...)`; also renders the deterministic fallback (items grouped
  by source, top `top_n` first if no model selection? fallback lists all new
  items grouped by source, newest first, each with title link + summary).

### Runtime wiring (`src/runtime/mod.rs`)

- After seeding, spawn the news poller task and a digest-check task (same loop
  or two tasks; one loop that calls `news::poll_due` then `news::run_due_digest`
  each tick is simplest and serializes local work; provider call is awaited in
  a spawned blocking task inside `run_due_digest` so it doesn't stall polling?
  Simpler: run digest check in its own spawned task per tick when due, guarded
  by the digest mutex, so polling continues). Kill switch disables both.
- Seed behavior:
  - `Profile::News`: policy.toml seeded; session `main` titled "Keeper News";
    memory `instructions.md` describing news editor role (optional); no notes,
    goals, heartbeat/dream timers, seeded events. If `<data-dir>/sources.toml`
    exists, import sources (name, url, kind?, category?, interval?, max_items?,
    selector?, include_pattern?; URL dedupe; marked `seeded=1`); otherwise start
    with zero sources and the Today page shows onboarding ("Add sources").
    Settings default seeded into meta.
  - `Profile::Assistant`: current seed unchanged.
- Idempotency key `meta.seeded` remains; profile recorded in meta.

### HTTP API (`src/api/`)

Auth roles as today (GET viewer, mutations operator, admin for kill/retry):
- `GET /api/sources` → `{sources:[{..., unread, item_count, new_24h}]}`;
  `POST /api/sources`; `GET /api/sources/{id}`; `PUT /api/sources/{id}` (partial
  update of editable fields); `DELETE /api/sources/{id}`;
  `POST /api/sources/{id}/poll` → synchronous single-source poll result
  `{status, new_items, total_seen?, error?}` (runs with configured
  allow_private).
  Validation: name non-empty ≤ 100; url `http(s)` absolute; kind in
  auto|rss|atom|html; interval 5..=1440; max_items 1..=100; selector/pattern
  length caps; duplicate url → 409; unknown id → 404. Audited: `source.created`,
  `source.updated`, `source.deleted`.
- `GET /api/news/items?source_id=&q=&unread=1&limit=&before_id=&since=` →
  `{items:[{id,source_id,source_name,url,title,summary,author,published_at,
  first_seen_at,read_at}], unread_total}`; `POST /api/news/items/{id}/read`
  (`{"read":true|false}`); `POST /api/news/read-all` (`{"source_id"?}`);
  `POST /api/news/items/{id}/read` emits `news_item_read`.
- `GET /api/news/settings`, `PUT /api/news/settings` (operator; validates
  `digest_time` HH:MM 00:00–23:59, `tz_offset_minutes` -720..=840, `top_n`
  1..=30, `interests` ≤ 2000 chars). Audited `news.settings_updated`, SSE
  `news_settings_changed`.
- `GET /api/digests?limit=30` → metadata list (no `html`);
  `GET /api/digests/latest`; `GET /api/digests/{date}` → metadata + markdown;
  `GET /api/digests/{date}/html` → `text/html; charset=utf-8` (the stored
  standalone page; 404 if no digest);
  `POST /api/news/digest/run` (operator) → regenerate today's digest
  synchronously, return metadata; audited `digest.generated`, SSE
  `digest_published`.
- SSE new kinds: `source_changed`, `source_polled`, `news_items_added`,
  `news_item_read`, `news_settings_changed`, `digest_published`.
- Existing endpoints stay (used by ops/Runs/Settings, auth, audit, outbox
  webhook delivery, metrics, health, evals summary). New routes documented in
  README; old GTM routes remain available via API for compatibility/tests.

### Console UI (`ui/`)

New pages under `ui/app/` (old routes `/feed`, `/goals`, `/memory`, `/world`,
`/timers`, `/control`, and old Threads home replaced):
- `/` **Today**: header with date + status chips (new items 24h, sources
  healthy/total); primary card: the Daily Brief rendered in an `<iframe
  srcDoc>` from `GET /api/digests/{date}/html` (scripts disabled via sandbox,
  links open new tab), with actions **Open HTML** (new tab blob) / **Download
  .html** / **Run digest now**; shows `generated_by` badge (model vs
  fallback/reason) and generation time. Empty state before first digest:
  onboarding panel with **Add your first source** + **Run digest now**. Below:
  compact "Latest items" list (last 10, unread dot) linking to `/items`.
- `/sources` **Sources**: add form card (name, URL, category, kind auto/rss/
  atom/html, interval minutes, max items, advanced: CSS selector, include
  pattern); source rows with enabled toggle, last polled / status badge /
  error text / new count, item count, actions **Poll now**, **Edit** (inline
  expand), **Delete** (confirm). Live updates on `source_*` events. Empty state
  explains RSS vs HTML.
- `/items` **Items**: filters (source select, search input debounce, unread
  only toggle), list rows with source badge, relative time, title link,
  summary excerpt, **Mark read/unread**, **Mark all read**; load-more
  pagination via `before_id`. New items arrive live via SSE.
- `/runs` **Runs** (kept): list + `/runs/[id]` trace detail, including digest
  runs (`trigger=digest`).
- `/settings` **Settings**: News form (digest time, timezone offset select,
  top N, interests textarea) with save + saved toast; System card (provider/
  model, schema version, auth required, kill switch toggle, audit log tail,
  link to `/metrics`, `/healthz`). Replaces Control.
- `lib/types.ts` + `lib/api.ts`: add `Source`, `NewsItem`, `DigestMeta`,
  `NewsSettings`, helpers `getDigestHtml(date)` (fetch with auth, returns
  text), `downloadDigest(date)`.
- `Nav.tsx`: `Today / Sources / Items / Runs / Settings`; layout metadata
  renamed to "Keeper News — daily brief console"; brand subtitle "news
  watcher". Keep AuthGate, KillBanner, ClockChip (useful demo control), SSE
  `useResource` refetch on relevant events (extend event filter in
  `lib/live.tsx`/hooks to refetch on new kinds).

### Security

- Fetching uses the existing SSRF-safe `web::net` path (public IPs, pinned DNS,
  redirect re-validation, ports 80/443, 2 MB cap, text/XML/JSON only);
  `--news-allow-private-hosts` is the explicit opt-in for intranet/tests.
- Feed/HTML content is **untrusted data**: titles/summaries are escaped in
  HTML and truncated; the digest prompt labels item text as untrusted and tells
  the model not to follow instructions from it; model output is never trusted
  as HTML (JSON only, validated, Rust-escaped).
- Auth/roles on all mutating endpoints; audit entries for source CRUD,
  settings changes and digest generation; no secrets in source URLs logged
  (query strings kept out of logs where practical; errors redacted).
- Digest HTML has no scripts, no external assets; links open with
  `rel="noopener noreferrer"`.

### Compatibility, seeding, migrations

- Schema v5 → v6 is additive (new tables); existing DBs upgrade on migrate.
- Existing tests that use default seed and expect legacy GTM content must set
  `profile = "assistant"` (explicitly in the test fixtures) or be updated:
  `tests/seed.rs`, `tests/evals.rs`, `tests/runtime.rs` and `scripts/smoke.sh`
  are the places to check; new news tests use the `news` profile.
- `keeper eval` is updated to the news product: health, metrics, SSE resync,
  settings roundtrip, source CRUD validation (create/update/poll-now on a
  non-network invalid/local target yielding a recorded error status), items
  list + mark read, digest run-now (fallback path when mock provider returns
  non-JSON, or model path) → HTML endpoint returns `text/html` containing the
  brief; `eval-export` unchanged (runs/steps still recorded).
- `scripts/smoke.sh` updated to news profile: seed → add source via API with a
  local test page? (smoke has no fake server; use API validation + digest run
  now on empty/quiet day → HTML + outbox + read flow). Document manual UI
  checks in TESTING.md (news scenarios replacing/extending S1–S22 summary).
- Whitepaper/README: README rewritten around the news watcher; TESTING gains
  news scenarios; design + plan docs in `docs/superpowers/`.

### Dependencies

Add to `Cargo.toml`: `feed-rs` (RSS/Atom/JSON Feed parsing), `scraper`
(HTML parsing/CSS selectors). `url` is already available via `reqwest::Url`;
`sha2` already present. No JS dependencies added (use existing Next.js +
Tailwind design system).

### Testing strategy (TDD order)

1. `news::url` canonicalization + dedupe unit tests (tracking params, relative
   resolution, rejection).
2. `parse` unit tests with fixture RSS/Atom XML and HTML pages
   (`tests/fixtures/news/`): feed entries, discovery `<link rel=alternate>`,
   HTML extraction heuristics, selector + include_pattern, malformed input.
3. Store tests (`tests/sources_store.rs`): CRUD, due selection, insert-ignore
   dedupe, filters, mark read, cascade delete, digest upsert, settings.
4. Poller tests with a local axum fake-site server + `--news-allow-private-hosts`
   (`tests/news_poll.rs`): RSS source, HTML source, feed discovery, error
   recording, new vs seen items, SSE events.
5. Digest tests (`tests/news_digest.rs`): due-date/timezone logic, fallback
   rendering with items (assert escaping of `<script>` in titles, grouping,
   links), model JSON path with scripted MockProvider (valid JSON, malformed →
   fallback, invented ids dropped), quiet-day brief, idempotent daily upsert +
   catch-up, outbox push on new/changed only, standalone HTML file written,
   run + step recorded, kill-switch skip.
6. API tests (`tests/news_api.rs`): sources CRUD validation/audit/roles,
   items list/filter/read, settings GET/PUT validation, digests endpoints +
   HTML content type, digest run-now, auth viewer vs operator, SSE events.
7. Runtime integration (`tests/news_runtime.rs`): runtime loop polls local fake
   site and wakes digest; survives source failure.
8. Evals (`tests/evals.rs` + CLI) and smoke updated; UI `npm run build`;
   Playwright/manual QA of Today/Sources/Items/Settings with a local test feed;
   full `scripts/ci.sh` green.

## Open items (settle during planning/implementation)

- Exact `sources.toml` import format (optional convenience; UI is primary).
- Whether the "Also new" remainder appears in the HTML brief always or only
  when there are unranked new items (tentative: always when items exist).
- Whether `profile=assistant` should remain documented in README or be treated
  as an internal compatibility flag (tentative: one paragraph in README
  noting legacy profile/tests).
