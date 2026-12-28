# Keeper News Watcher Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Convert Keeper into a website-monitoring daily news feed: UI-managed sources, deterministic polling/extraction/dedupe, a daily model-ranked HTML brief with deterministic fallback, and a news-focused console (Today / Sources / Items / Runs / Settings).

**Architecture:** New `src/news/` module (url, parse, poller, settings, render, digest) + `src/store/{sources,news_items,digests}.rs` on SQLite schema v6, wired into `Runtime::start` as background loop tasks. Polling is deterministic Rust using the existing SSRF-safe `web::net` fetcher (with a private-host opt-in); the digest makes one direct `provider.complete` call for strict JSON, validated and rendered by a fixed Rust HTML template, with a deterministic fallback. UI becomes a Next.js news console keeping AuthGate/SSE/theme.

**Tech Stack:** Rust (tokio, axum, sqlx/SQLite, reqwest), `feed-rs`, `scraper`, Next.js 16 + Tailwind, existing Keeper test/CLI/CI harness.

**Spec:** `docs/superpowers/specs/2026-12-28-keeper-news-watcher-design.md`

## Global Constraints

- Default timezone: **GMT/UTC offset 0** (`tz_offset_minutes: 0`), digest time default **08:00**; both editable in Settings/API (offset range -720..=840).
- SSRF: news fetches use `web::net` protections by default (public IPs only, ports 80/443, DNS-pinned, redirect re-validation, 2 MB cap, text/XML/JSON only). `news_allow_private_hosts` defaults **false** and is only for tests/intranet opt-in.
- Model output is never trusted as HTML: strict JSON plan parsed/validated, then rendered by `render.rs` with HTML escaping of all dynamic text.
- `--profile news` (default) seeds news content only; `--profile assistant` preserves the legacy GTM seed. Existing backend APIs/features stay compiled.
- Schema version bumps 5 → 6 (additive tables only). All writes go through existing `crate::db::write_guard()`/`BEGIN IMMEDIATE` patterns.
- Never log secrets; audit source CRUD, settings changes, digest generation. Roles: GET = viewer, mutations = operator (existing `auth::required_role` defaults).
- No new JS dependencies; reuse `ui/components/ui.tsx`, `Badge`, `Time`, `useResource`, `LiveProvider`.
- TDD: every task writes a failing test first, then implements, runs the targeted tests, then commits. Final gate: `scripts/ci.sh`.

## Review Focus

1. **Untrusted titles/summaries/URLs in digest HTML & Markdown** — a feed title like `<script>alert(1)</script>`, `"><img ...>`, or a `javascript:` link must be escaped/rendered inert, and `javascript:`/`data:` URLs dropped. Pinned in Task 3 (canonical rejects non-http) and Task 5 (`render` escapes and drops unsafe URLs).
2. **SSRF on monitored URLs** — source URL `http://127.0.0.1:9000/`, `http://169.254.169.254/`, or a non-80/443 port must be refused when `news_allow_private_hosts=false`, recorded as source error, never hang or crash. Pinned in Task 1 (net option) and Task 4 (`poll_refuses_private_destination`).
3. **Duplicate items across polls / canonical URL variants** — same story with `utm_*`, `#fragment`, trailing slash, or default port must dedupe; polling twice yields 0 new items and one row. Pinned in Task 3 + Task 4.
4. **Provider failure / malformed model JSON on digest day** — must still produce a complete HTML brief (`generated_by="fallback"`, reason recorded), never lose the brief or emit broken HTML; empty day yields a quiet-day brief. Pinned in Task 5.
5. **Duplicate/catch-up digest generation** — scheduler tick racing manual `Run digest now`, or server starting after 08:00, must produce exactly one digest row per local date, no duplicate outbox push when content unchanged, and a catch-up digest when due. Pinned in Task 5 + Task 6.

---

### Task 0: Branch

- [ ] `git checkout -b news-watcher` (from `main`). All task commits go here; finish with `git checkout main && git merge --ff-only news-watcher && git branch -d news-watcher`.

### Task 1: Dependencies, profile config, private-host fetch option

**Files:**
- Modify: `Cargo.toml`, `src/config.rs`, `src/main.rs`, `src/web/net.rs`
- Test: `tests/config.rs`, `tests/web.rs`

**Interfaces:**
- Produces: `config::Profile { News, Assistant }` with `Profile::parse(&str) -> Result<Profile, String>` and `Profile::name(self) -> &'static str`; `Config.profile`, `Config.news_allow_private_hosts`; `web::net::FetchOptions { allow_private: bool }` (Default false) and `web::net::fetch_with_options(url: &str, extra_headers: &[(String,String)], opts: FetchOptions) -> Result<Page, FetchError>`.
- CLI flags: `--profile` env `KEEPER_PROFILE` default `news`; `--news-allow-private-hosts` env `KEEPER_NEWS_ALLOW_PRIVATE_HOSTS` bool default false.

- [ ] **Step 1:** Add crates: `cargo add feed-rs scraper` (record resolved versions in Cargo.toml).
- [ ] **Step 2:** Write failing tests in `tests/config.rs`:
```rust
#[test]
fn profile_defaults_to_news_and_parses_assistant() {
    let c = Config::for_data_dir("x");
    assert_eq!(c.profile, keeper::config::Profile::News);
    assert!(!c.news_allow_private_hosts);
    assert_eq!(keeper::config::Profile::parse("assistant").unwrap().name(), "assistant");
    assert!(keeper::config::Profile::parse("nope").is_err());
}
```
and in `tests/web.rs` (test using a `tokio::net::TcpListener` returning `text/html`):
```rust
#[tokio::test]
async fn fetch_options_allow_private_only_when_opted_in() {
    // bind 127.0.0.1:0, serve "hello"
    // default fetch -> Err(Refused); fetch_with_options(..., FetchOptions{allow_private:true}) -> Ok(body containing "hello")
}
```
- [ ] **Step 3:** Run `cargo test --test config profile_defaults -- --nocapture` and `cargo test --test web fetch_options` → FAIL (missing items).
- [ ] **Step 4:** Implement:
  - `Profile` enum + parse/name in `config.rs`; add fields to `Config` and `for_data_dir` defaults (`News`, `false`); parse `--profile` in `main.rs::serve` (error on invalid) and copy `news_allow_private_hosts`.
  - `FetchOptions` + `fetch_with_options` in `src/web/net.rs`: internal `parse_url_with(raw, allow_private)` skips the port 80/443 restriction when `allow_private`; the loop skips the `is_public_ip` rejection when `allow_private` (still enforce scheme, no userinfo, host syntax, blocked host list, redirect count, size cap, text-type check). `fetch()` and `fetch_with_headers()` delegate with `FetchOptions::default()`.
- [ ] **Step 5:** Run `cargo test --test config --test web` → PASS; `cargo clippy --all-targets -- -D warnings` clean; commit `news: profile config + private-host fetch option, deps`.

### Task 2: Schema v6 + news stores

**Files:**
- Modify: `src/db.rs`, `src/store/mod.rs`, `tests/phase0.rs` (schema_version 5 → 6 assertions)
- Create: `src/store/sources.rs`, `src/store/news_items.rs`, `src/store/digests.rs`
- Test: `tests/news_store.rs`

**Interfaces:**
- `store::sources`: `Source` (FromRow + Serialize; fields per spec: id, name, url, feed_url, kind, category, enabled, fetch_interval_minutes, max_items, item_selector, include_pattern, last_polled_at, last_status, last_error, last_new_count, seeded, created_at, updated_at), `NewSource { name, url, kind: Option<String>, category: Option<String>, fetch_interval_minutes: Option<i64>, max_items: Option<i64>, item_selector: Option<String>, include_pattern: Option<String>, enabled: Option<bool>, seeded: bool }`, fns `create(db, NewSource, now) -> Result<Source>`, `get`, `get_by_url`, `list`, `update(db, id, &NewSource, now) -> Option<Source>`, `delete(db, id) -> bool` (cascades items + digest_items), `due(db, now, limit) -> Vec<Source>`, `mark_polled(db, id, status: &str, error: Option<&str>, new_count: i64, feed_url: Option<&str>, kind: Option<&str>, now)`.
- `store::news_items`: `NewsItem` (FromRow + Serialize: id, source_id, url, title, summary, author, published_at, first_seen_at, read_at), `NewNewsItem { source_id, url, title, summary, author, published_at }`, `ItemFilter { source_id: Option<String>, q: Option<String>, unread_only: bool, since: Option<i64>, before_id: Option<i64>, limit: i64 }`; fns `insert_ignore(db, &[NewNewsItem], now) -> Vec<NewsItem>`, `list(db, &ItemFilter) -> Vec<NewsItem>`, `get`, `set_read(db, id, read: bool, now) -> Option<NewsItem>`, `mark_all_read(db, source_id: Option<&str>, now) -> u64`, `unread_count(db) -> i64`, `unread_for_source(db, source_id) -> i64`, `count_for_source(db, source_id) -> i64`, `list_between(db, start_ms, end_ms, limit) -> Vec<NewsItem>`.
- `store::digests`: `Digest` (FromRow + Serialize; fields per spec), `NewDigest`, fns `get_by_date`, `latest`, `list(db, limit)`, `exists_date(db, date) -> bool`, `upsert(db, NewDigest, now) -> Result<(Digest, bool /*inserted*/)>` (preserve id/created_at/outbox_id on update), `set_outbox(db, date, outbox_id)`, `set_items(db, digest_id, &[(item_id: i64, rank: Option<i64>)])`.
- Schema SQL copied verbatim from the spec (`sources`, `news_items`, `digests`, `digest_items` + indexes), `SCHEMA_VERSION = 6`.

- [ ] **Step 1:** Write failing tests `tests/news_store.rs`:
  - `sources_crud_due_and_cascade`: create 2 sources (one enabled, one disabled); `list` len 2; duplicate url insert → Err (UNIQUE); update name/interval; `due(now)` returns enabled one then after `mark_polled(ok)` not due until interval elapsed; delete removes source + its items; `get_by_url`.
  - `items_dedupe_filter_and_read`: `insert_ignore` 2 items then repeat with same URLs → second call returns empty; `list` filters source/q/unread/before_id/limit; `set_read(true)` sets `read_at`, `mark_all_read` returns count, `unread_count`.
  - `digest_upsert_single_row_per_date_and_items`: upsert date "2026-12-28" → inserted true; upsert same date new html → inserted false, same id/created_at, updated html, preserved `outbox_id` after `set_outbox`; `set_items` replaces ranks; `latest`/`get_by_date`/`list`/`exists_date`.
- [ ] **Step 2:** Run `cargo test --test news_store` → FAIL (missing modules/tables).
- [ ] **Step 3:** Implement schema in `db.rs` (SCHEMA_VERSION=6, CREATE TABLE IF NOT EXISTS statements in `migrate` before version write), add `pub mod` lines, implement stores with `write_guard` + `BEGIN IMMEDIATE` for multi-statement writes (`insert_ignore`, `delete` cascade, `upsert`). Source id: `uuid::Uuid::new_v4().simple().to_string()[..12]`.
- [ ] **Step 4:** Update `tests/phase0.rs` schema version expectations to 6. Run `cargo test --test news_store --test phase0 --test db --test store_runs --test store_memory` → PASS; clippy clean; commit `news: schema v6 + sources/items/digests stores`.

### Task 3: Canonical URLs + feed/HTML parsing

**Files:**
- Create: `src/news/mod.rs`, `src/news/url.rs`, `src/news/parse.rs`, `tests/fixtures/news/{feed.xml,atom.xml,page.html,discover.html}`
- Modify: `src/lib.rs` (add `pub mod news;`)
- Test: `tests/news_parse.rs`

**Interfaces:**
- `news::url::canonical(raw: &str, base: Option<&str>) -> Option<String>`: resolve against base; http/https only; no userinfo; lowercase host, drop default port, fragment; strip tracking query keys (prefix `utm_`, plus `fbclid`, `gclid`, `mc_cid`, `mc_eid`, `igshid`, `ref_src`, `ref`); sort remaining query pairs; strip trailing slash except root; returns normalized URL string.
- `news::parse`:
  - `pub struct RawItem { pub url: String, pub title: String, pub summary: Option<String>, pub author: Option<String>, pub published_at: Option<i64> }`
  - `pub struct Feed { pub title: Option<String>, pub items: Vec<RawItem> }`
  - `pub fn parse_feed(bytes: &[u8]) -> Option<Feed>` (feed-rs; `published` else `updated` → ms; summary from `summary` else `content.body`; strip HTML → text ≤ 400 chars; drop entries with no link or no title).
  - `pub fn html_to_text(fragment: &str) -> String` (collapse whitespace, strip tags, trim; cap by caller).
  - `pub fn discover_feed_links(html: &str, base_url: &str) -> Vec<String>` (`link[rel~=alternate]` with rss/atom type, absolutized, deduped).
  - `pub fn extract_html_items(html: &str, base_url: &str, selector: Option<&str>, include_pattern: Option<&str>, max_items: usize) -> Vec<RawItem>`: candidate anchors (roots = `selector` matches' descendant `a[href]`, else all `a[href]`); skip empty/`javascript:`/`mailto:`/`#` links; canonicalize; keep same host or subdomain of source host; skip root path and common non-article paths (login, signup, subscribe, tag/, tags/, category/, categories/, author/, search, about, contact, privacy, terms, share, feed, rss); apply `include_pattern` substring on canonical URL if set; require headline-like text (chars ≥ 25 or words ≥ 5); score +1 for ancestor `article`/`h1`/`h2`/`h3` or class/id matching `title|headline|post|story|item`; stable sort by score desc then document order; dedupe canonical URL; cap `max_items`; title = collapsed anchor text, fallback slug from URL path; summary = nearest ancestor `p` text ≤ 300 chars (may be None).

- [ ] **Step 1:** Add fixtures (small RSS 2.0 with 3 items incl. HTML in description + one missing link; Atom with 2 entries; HTML page with nav/footer/root/tag links + 4 article anchors; discovery page with `<link rel="alternate" type="application/rss+xml" href="/feed.xml">`).
- [ ] **Step 2:** Write failing tests `tests/news_parse.rs`:
  - `canonical_strips_tracking_and_normalizes`: `canonical("https://Example.COM:443/post/?utm_source=x&b=2&a=1#frag", None) == Some("https://example.com/post?a=1&b=2")`; root `https://example.com` → `https://example.com/`; relative `/post` with base resolves; rejects `javascript:alert(1)`, `ftp://x`, `https://user:pw@x/`.
  - `feed_and_atom_parse_entries`: feed.xml → 2 valid items (missing-link entry dropped), summary stripped to text, published ms correct; atom.xml → 2 items.
  - `discovery_finds_feed_links` resolves `/feed.xml`; `extract_html_items_filters_noise_and_applies_options`: page.html → article links only (no `/tag/...`, `/about`, root, `javascript:`), titles/summary present; selector narrows; include_pattern filters.
  - `malformed_feed_and_page_return_none_or_empty`: `parse_feed(b"not xml") == None`; garbage HTML → empty vec; `<script>` remains text and is escaped at render stage.
- [ ] **Step 3:** Run `cargo test --test news_parse` → FAIL; implement `url.rs`/`parse.rs` (+ module exports in `news/mod.rs`, `lib.rs`); tests PASS; clippy clean; commit `news: canonical url + feed/html parsing and extraction`.
  Notes: `feed_rs::parser::parse(bytes)`; `scraper::{Html, Selector}`; HTML→text via `Html::parse_fragment(...).root_element().text()`; URL manipulation with `reqwest::Url`.

### Task 4: Poller (deterministic ingestion) + tests with local fake sites

**Files:**
- Create: `src/news/poller.rs` (export from `news/mod.rs`)
- Test: `tests/news_poll.rs`

**Interfaces:**
- `#[derive(Clone, Debug, Serialize)] pub struct PollOutcome { pub source_id: String, pub status: String, pub new_items: usize, pub error: Option<String> }`
- `pub async fn poll_source(db: &Db, bus: &EventBus, source: &Source, allow_private: bool, now: i64) -> anyhow::Result<PollOutcome>`
- `pub async fn poll_due(db: &Db, bus: &EventBus, now: i64, allow_private: bool, concurrency: usize, limit: usize) -> anyhow::Result<Vec<PollOutcome>>`
- Behavior: fetch `feed_url` if set else `url` via `web::net::fetch_with_options(..., FetchOptions{allow_private})`.
  - On fetch error: `sources::mark_polled(id, "error", Some(err), 0, None, None, now)`, publish `source_polled` + `source_changed`, return outcome `status="error"`.
  - Auto mode (feed_url None): try `parse_feed(body.as_bytes())`; if None and HTML: discover feed links → fetch first discovered link (same options) → parse; persist `feed_url`+`kind` on success. If no feed → `extract_html_items(body, final_url, selector, include_pattern, max_items)`.
  - Explicit `kind=rss|atom`: parse feed body (error recorded if invalid). `kind=html`: extract.
  - For each RawItem: `canonical(&raw.url, Some(&page_url))`, require http(s), title non-empty; build `NewNewsItem { source_id, url, title: truncate 300, summary: truncate 500, author, published_at }`.
  - `news_items::insert_ignore(&db, &items, now)` → new count; emit `news_items_added {source_id, count}` when > 0; `mark_polled(id,"ok",None,new_count, feed_url_update, kind_update, now)`; emit `source_polled {source_id, status:"ok", new_items, error:null}` + `source_changed {source_id}`.
  - `poll_due`: `sources::due(db, now, limit)`, run with `futures_util::stream::iter(...).map(...).buffer_unordered(concurrency.max(1))`, collect outcomes, log warn on errors.

- [ ] **Step 1:** Write failing tests `tests/news_poll.rs` using a local axum site server (routes `/feed.xml` → RSS fixture, `/page` → HTML fixture, `/discover` → HTML with feed link to `/feed.xml`, `/fail` → 500) and temp DB (migrate; create source rows via `sources::create`); `EventBus::new(128)` + `bus.subscribe()` capture.
  - `poll_rss_extracts_and_dedupes`: source url `http://127.0.0.1:{port}/feed.xml`; poll with `allow_private=true` → status ok, new_items 2; rows in `news_items::list`; second poll → new_items 0; poll with `allow_private=false` → status error mentioning "not a public address"/"ports", source `last_status="error"` (Review Focus 2 & 3); SSE receiver saw `source_polled` and `news_items_added`.
  - `poll_html_and_discovery`: `/page` kind html → items extracted (no nav links); `/discover` auto → discovers `/feed.xml`, `source.feed_url == Some(http://127.0.0.1:{port}/feed.xml)`, `kind` updated (`rss` or `atom`), items 2; selector/include_pattern respected via source fields.
  - `poll_due_selects_due_and_records_errors`: 2 due sources (one `/fail`), poll_due(now, true, 2, 8) → 2 outcomes, one ok one error; failed source last_error contains "500" or "HTTP"; passed source not due again until interval passes.
  - `canonical_variants_do_not_duplicate`: feed with same story URL variants (`utm_source`, trailing slash, fragment) → one row only.
- [ ] **Step 2:** `cargo test --test news_poll` → FAIL; implement `poller.rs`; PASS; clippy clean; commit `news: poller with feed discovery, html extraction, dedupe, SSE`.

### Task 5: Settings, rendering, digest generation (model + fallback)

**Files:**
- Create: `src/news/settings.rs`, `src/news/render.rs`, `src/news/digest.rs` (export in `news/mod.rs`)
- Modify: `src/store/runs.rs` (add `finish_usage`)
- Test: `tests/news_digest.rs`

**Interfaces:**
- `news::settings`: `NewsSettings { digest_time: String, tz_offset_minutes: i64, top_n: usize, interests: String }` (Serialize/Deserialize, Default = `"08:00"`, `0`, `8`, `""`), `SETTINGS_KEY = "news.settings"`, `load_settings(db) -> Result<NewsSettings>`, `save_settings(db, &NewsSettings)`, `validate_settings(&NewsSettings) -> Result<(), String>`.
- `news::render`: `DigestPick { id: i64, blurb: String }`, `DigestSection { title: String, items: Vec<DigestPick> }`, `DigestPlan { headline: String, intro: String, sections: Vec<DigestSection> }`; `parse_model_plan(content: &str, items: &[NewsItem], top_n: usize) -> Option<DigestPlan>`; `RenderInput { date: &str, window_start: i64, window_end: i64, items: &[NewsItem], source_names: &HashMap<String,String>, settings: &NewsSettings, plan: Option<&DigestPlan>, generated_by: &str, fallback_reason: Option<&str> }`; `Rendered { headline: String, markdown: String, html: String, ranked: Vec<(i64, Option<i64>)> }`; `render_digest(&RenderInput) -> Rendered`; `escape_html(&str) -> String`.
  - HTML: `<!doctype html>` self-contained, inline CSS, escaped dynamic text; `plan Some` → sections with ranked items (rank 1..n), blurbs, source pill, links `target="_blank" rel="noopener noreferrer"`; unpicked items → "Also new" list; `plan None` → sections grouped by source, newest first; always headline, date, intro (fallback text), footer counts; quiet day (0 items) → friendly "No new items in the last 24 hours." brief; drop URLs whose scheme is not http/https.
- `news::digest`: `local_date_time(now_ms: i64, tz_offset_minutes: i64) -> (String, u32)`; `due_digest_date(db, now_ms, settings) -> Result<Option<String>>`; `run_due_digest(state: &AppState, now: i64) -> Result<Option<Digest>>`; `generate_digest(state: &AppState, date: &str, now: i64) -> Result<Digest>`:
  - mutex guard `OnceLock<tokio::sync::Mutex<()>>`; window `[now-86_400_000, now]`; items `news_items::list_between(db, start, end, 200)`.
  - run row `runs::create(db, "main", "digest", now)`; if items non-empty: `state.provider.complete(CompletionRequest { system: NEWS_EDITOR_SYSTEM, messages: vec![ChatMessage::user(user_prompt)], tools: vec![] })`; plan = `parse_model_plan`; append step `NewStep { kind: "model", name: "digest", input: Some(summary json), output: Some(json!({"content": text, "usage": {"input_tokens":u,"output_tokens":u}}).to_string()), outcome: Some("ok"|"fallback"|"error"), duration_ms }`; provider error → plan None, fallback_reason = error.
  - render; content_hash = sha256 hex(markdown + html) (use `sha2`); upsert digest for `date` (preserve id/outbox); outbox push only if inserted or hash changed (`outbox::push(db, Some(&run_id), "main", &markdown, now)` + `digests::set_outbox`); `digests::set_items`; write `<data-dir>/digests/{date}.html`; finish run via `runs::finish_usage` with usage + `call_cost(&state.policy.pricing, ...)`, outcome `"quiet"` when 0 items else `"messaged"`; publish `digest_published {date, id, generated_by, item_count}`.
- `store::runs::finish_usage(db, id, status, outcome, error, input_tokens: i64, output_tokens: i64, cost_usd: f64, now) -> Result<()>`: updates status/outcome/error/ended_at + steps_count/model_calls (like `finish`) + token/cost.

- [ ] **Step 1:** Write failing tests `tests/news_digest.rs` with helper build state (db temp + migrate + session main + sources/items) and `MockProvider::scripted`/heuristic:
  - `local_date_time_and_due_respect_gmt`: 07:59Z → ("2026-12-28", 479), not due; 08:00Z due; existing digest date → None; offset +330 shifts date/time; validate +00:00.
  - `digest_fallback_renders_escaped_html_grouped_by_source`: heuristic mock + items incl. title `<script>alert(1)</script>`, summary `"><img src=x onerror=1>`, URL with tracking params + an item with `javascript:` URL inserted directly → `generated_by == "fallback"`, `fallback_reason` Some, HTML has `&lt;script&gt;` and NOT raw `<script>alert(1)</script>`, no unescaped `onerror=`/`<img`, no `javascript:` href, starts `<!doctype html>`, has `<style>` + `target="_blank"`, markdown has links, digest_items rows match, file at `<data_dir>/digests/2026-12-28.html` matches html, run trigger `digest` with 1 model step & outcome `messaged`, outbox row with markdown body.
  - `digest_model_json_plan_ranks_and_validates_ids`: scripted mock returning JSON plan (valid item id + invented 999999) with usage `{input_tokens:100, output_tokens:50}` → `generated_by=="model"`, headline/blurb in HTML, invented id absent, rank 1 stored, run tokens/cost > 0, one outbox row; re-run same date identical → same digest id, still one outbox row; add/change item + new output → same digest id, outbox pushed again (2 rows).
  - `digest_malformed_json_and_provider_error_fall_back`: malformed JSON → fallback with reason; `ScriptedItem::Error("boom")` → fallback with reason containing "boom"; both valid HTML + digest row.
  - `quiet_day_digest_with_zero_items`: 0 items → HTML mentions no new items, item_count 0, run outcome `quiet`, digest row exists (outbox brief still pushed once).
  - `run_due_digest_catches_up_once`: after 08:00 no digest → Some; second call → None; before 08:00 → None.
- [ ] **Step 2:** Run `cargo test --test news_digest` → FAIL; implement settings/render/digest + `finish_usage`; PASS; clippy clean; commit `news: digest generation with model JSON plan, html renderer, fallback, outbox`.

### Task 6: Seed profiles + runtime wiring (poller & digest loops)

**Files:**
- Modify: `src/seed.rs`, `src/runtime/mod.rs`
- Test: `tests/seed.rs`, `tests/news_runtime.rs`

**Interfaces:**
- `seed::seed_profile(profile: Profile, db: &Db, clock: &Clock, data_dir: &Path) -> Result<bool>`; `seed(db, clock, data_dir)` delegates to `seed_profile(Profile::News, ...)`.
- News seed: policy.toml; session `main` titled `Keeper News`; memory `instructions.md` = news editor role; settings defaults into meta if absent; optional `<data_dir>/sources.toml` import (`[[source]]` entries: name, url, optional kind/category/fetch_interval_minutes/max_items/item_selector/include_pattern; skips duplicate URLs; seeded=1); sets `meta.seeded=1` + `meta.profile`. No notes/goals/timers/events.
- Assistant seed = existing legacy content unchanged.
- `Runtime::start` calls `seed::seed_profile(config.profile, ...)`; when `profile == News`, spawns a news loop task (every `tick`, skipped while kill switch engaged): `news::poll_due(&state.db, &state.bus, now, config.news_allow_private_hosts, 4, 8)`; if `due_digest_date` returns Some, spawn `run_due_digest` (mutex prevents overlap; log errors). Assistant profile spawns no news loop.

- [ ] **Step 1:** Update `tests/seed.rs`: existing 3 tests call `seed_profile(Profile::Assistant, ...)`; add `news_seed_has_no_legacy_content_and_imports_sources` (session "Keeper News", 0 notes/goals/timers/events, settings defaults, sources.toml import with seeded=1 & duplicate URL skipped, second seed no-op).
- [ ] **Step 2:** Write `tests/news_runtime.rs`: temp data dir; local axum feed server; write `sources.toml` before start with source pointing to local feed; config `profile: News, seed: true, tick_ms: 10, clock_scale: 0.0, clock_start: 2026-12-28T08:01:00Z, news_allow_private_hosts: true` → start runtime → poll until `news_items` non-empty (3s) → digest auto-created for 2026-12-28 (catch-up fallback), html file exists, outbox row exists. Second test: create KILL file before start → no items/digest after 200ms.
- [ ] **Step 3:** Implement profile split + runtime loop; run `cargo test --test seed --test news_runtime --test runtime --test latency --test feedback` → PASS; clippy clean; commit `news: seed profile + runtime poller/digest loop`.

### Task 7: News HTTP API

**Files:**
- Modify: `src/api/handlers.rs`, `src/api/mod.rs`
- Test: `tests/news_api.rs`

**Routes / handlers:**
- `GET /api/sources` → `{ "sources": [ SourceView ] }` (Source fields + `unread`, `item_count`, `new_24h`); `POST /api/sources` body `{name, url, kind?, category?, fetch_interval_minutes?, max_items?, item_selector?, include_pattern?, enabled?}` → SourceView; `GET /api/sources/{id}`; `PUT /api/sources/{id}` (partial; merge with existing); `DELETE /api/sources/{id}` → `{"deleted":true}`; `POST /api/sources/{id}/poll` → `PollOutcome` (uses `state.config.news_allow_private_hosts`).
- Validation: name trimmed non-empty ≤100; url http(s) absolute via `news::url::canonical(&url, None)` ≤500; kind auto|rss|atom|html; interval 5..=1440; max_items 1..=100; selector/pattern ≤200; duplicate url → 409; missing → 404.
- Audit `source.created/updated/deleted`; SSE `source_changed {source_id}` after mutations (delete adds `deleted:true`).
- `GET /api/news/items?source_id=&q=&unread=1&limit=&before_id=&since=` → `{ "items": [ {..NewsItem, "source_name": String} ], "unread_total": i64 }` (limit default 50 max 200); `POST /api/news/items/{id}/read` body `{read: bool}` → `{ok:true, item}` (404 missing; SSE `news_item_read {id, read}`); `POST /api/news/read-all` body `{source_id?}` → `{updated:n}` (SSE `news_item_read {all:true, source_id}`).
- `GET /api/news/settings` → NewsSettings; `PUT /api/news/settings` body NewsSettings → validate (400 on error), save, audit `news.settings_updated`, SSE `news_settings_changed`.
- `GET /api/digests?limit=30` → list of DigestMeta (all fields except `html`); `GET /api/digests/latest` → `{ "digest": DigestMeta | null }`; `GET /api/digests/{date}` → DigestMeta + `markdown` (400 invalid date format, 404 missing); `GET /api/digests/{date}/html` → 200 `text/html; charset=utf-8` stored html (404 JSON if missing); `POST /api/news/digest/run` → `news::digest::generate_digest` for local date (clock now), audit `digest.generated`, return `{...DigestMeta, "regenerated": true}`.
- Roles: existing `required_role` gives GET viewer / mutations operator; `/api/audit` admin.

- [ ] **Step 1:** Write failing tests `tests/news_api.rs` (helper like `webhook_delivery::spawn_state` with configurable Config + auth tokens):
  - `sources_crud_validation_roles_and_audit`: viewer GET 200, viewer POST 403, operator invalid bodies (bad url/kind/interval) 400, valid create 200 with id, duplicate url 409, PUT updates, list includes counts, DELETE then GET 404; audit (admin) has source.created/updated/deleted.
  - `poll_now_refuses_private_destination`: allow_private false; source URL `http://127.0.0.1:9/feed.xml`; POST poll → `status=="error"`, error mentions public address/port; GET sources shows last_status error.
  - `items_list_filters_and_read_actions`: insert items via store (2 sources, mixed titles/read/time); filter source_id/q/unread/limit/before_id; mark read + read-all; unread_total changes; SSE bus receives `news_item_read`.
  - `settings_roundtrip_and_validation`: GET defaults (08:00, 0, 8); PUT valid persists + SSE; PUT bad time/tz/top_n → 400; audit entry.
  - `digest_endpoints_render_html_and_run_now`: with items inserted, POST digest/run (heuristic mock → fallback) 200; latest matches; GET date includes markdown; GET html → 200 content-type text/html, body starts `<!doctype html>`, escaped title; unknown date 404; invalid date 400; list limit works.
- [ ] **Step 2:** Run `cargo test --test news_api` → FAIL; implement handlers + routes; PASS; clippy clean; commit `news: sources/items/settings/digests API + audit + tests`.

### Task 8: Console UI conversion (Today / Sources / Items / Runs / Settings)

**Files:**
- Modify: `ui/lib/types.ts`, `ui/lib/api.ts`, `ui/lib/live.tsx` (EVENT_KINDS add `source_changed`, `source_polled`, `news_items_added`, `news_item_read`, `news_settings_changed`, `digest_published`), `ui/components/Nav.tsx`, `ui/app/layout.tsx` (title/description/subtitle)
- Rewrite: `ui/app/page.tsx` → **Today**
- Create: `ui/app/sources/page.tsx`, `ui/app/items/page.tsx`, `ui/app/settings/page.tsx`
- Delete: `ui/app/feed`, `ui/app/goals`, `ui/app/memory`, `ui/app/world`, `ui/app/timers`, `ui/app/control`

**lib/api.ts additions:** types `Source`, `SourceView`, `SourceInput`, `NewsItemView`, `ItemsResponse`, `NewsSettings`, `DigestMeta`, `DigestDetail`, `PollOutcome`; fns `getSources`, `createSource`, `updateSource`, `deleteSource`, `pollSource`, `getNewsItems(params)`, `setItemRead(id, read)`, `markAllRead(sourceId?)`, `getNewsSettings`, `saveNewsSettings`, `getDigests(limit?)`, `getLatestDigest`, `getDigest(date)`, `getDigestHtml(date)` (fetch with auth, text), `runDigestNow`.
**Nav:** Today `/`, Sources `/sources`, Items `/items`, Runs `/runs`, Settings `/settings`.

**Pages:**
- **Today** (`/`): PageHeader "Daily Brief — {date}" + badges (generated_by model/fallback, item count); iframe `sandbox="" srcDoc={html}` preview; actions **Open HTML** (blob URL new tab), **Download .html** (anchor download `keeper-brief-{date}.html`), **Run digest now** (busy/error states, refresh); empty state before first digest: onboarding (link to Sources + Run digest now); "Latest items" mini list (last 10) linking to `/items`. Live kinds `["digest_published","news_items_added","source_polled","resync"]`.
- **Sources** (`/sources`): add/edit form (name, url, category, kind select, interval, max items, collapsible advanced: CSS selector, include pattern, enabled) + source cards with status badge, last polled `<Time>`, error text, new/item counts, buttons Enable/Disable, Poll now (show outcome), Edit, Delete (confirm). Live `["source_changed","source_polled","resync"]`.
- **Items** (`/items`): source select, debounced search, unread toggle; list rows (source badge, `<Time>`, title external link, excerpt, Mark read/unread); **Mark all read**; load limit 100. Live `["news_items_added","news_item_read","source_changed","resync"]`.
- **Settings** (`/settings`): News form (digest_time, timezone select with GMT/UK default 0 + Sri Lanka +330, India +330, Singapore +480, Tokyo +540, Sydney +600, CET +60, New York -300, Los Angeles -480, custom number; top_n; interests textarea; Save) + System panel (provider/model/schema/auth from `/api/health` + `/api/control`, kill switch toggle, audit tail via getAudit with graceful 403 hint, links to metrics/health). Live `["news_settings_changed","control_changed","resync"]`.
- Runs page unchanged (digest runs appear with trigger `digest`). Keep AuthGate, KillBanner, ClockChip, LiveProvider.
- [ ] **Step 1:** Update types/api/live/layout/Nav; implement pages; remove old page dirs; `cd ui && npm run build` → clean.
- [ ] **Step 2:** QA: build backend, start mock server (`--profile news --provider mock --clock-scale 0 --news-allow-private-hosts`) + local fixture HTTP site + UI (`npm run dev` or `npm run start`); verify via headless browser/Playwright if available (else curl HTML + API assertions) that Today iframe/brief renders, Sources add/poll/edit/delete works, Items filters/mark-read work, Settings save persists after reload, Runs lists the digest run. Record results.
- [ ] **Step 3:** `cd ui && npm run build` PASS; commit `ui: news console — Today (HTML brief), Sources, Items, Settings, Nav`.

### Task 9: Evals, smoke, CI, docs

**Files:** `src/evals.rs`, `tests/evals.rs`, `scripts/smoke.sh`, `README.md`, `TESTING.md`, `docs/production-readiness.md`

**Evals (7 live checks):**
1. `health`; 2. `metrics` (keeper counters); 3. `sse_stream` (resync frame); 4. `settings_roundtrip` (GET defaults 08:00/0/8 → PUT changed → GET matches → restore); 5. `sources_crud` (invalid url 400; create `https://example.com/feed.xml`; list contains; PUT category; DELETE → subsequent GET 404); 6. `digest_html` (POST `/api/news/digest/run` → 200 meta with digest_date; GET html → `text/html`, `<!doctype html>`, contains "Keeper Daily"; latest matches; generated_by model|fallback); 7. `items_read_api` (GET items → `{items, unread_total}` shape).
`export_dataset` unchanged; tests assert exported cases include a `trigger=="digest"` run.

- [ ] **Step 1:** Rewrite checks in `src/evals.rs`; update `tests/evals.rs` (news profile default; 7 checks pass; export includes digest run). `cargo test --test evals` → PASS.
- [ ] **Step 2:** Rewrite `scripts/smoke.sh` news flow (health; settings defaults; invalid source 400; add source `http://127.0.0.1:1/feed.xml`; poll → error recorded without allow_private; items shape; digest run-now; latest + html `text/html` `<!doctype html>` "Keeper Daily"; read-all) → `SMOKE PASS`. Run it.
- [ ] **Step 3:** Run `./scripts/ci.sh` → `ALL CHECKS PASSED`.
- [ ] **Step 4:** Docs: rewrite `README.md` for news watcher (what/quickstart/UI tour/sources HTML vs RSS/digest time+GMT/standalone HTML path+endpoint/model+fallback/API routes/schema v6/profile assistant note/testing); rewrite `TESTING.md` news scenarios + automation; brief addendum in `docs/production-readiness.md`.
- [ ] **Step 5:** Commit `news: evals, smoke, ci and docs for news watcher`.

### Task 10: Final verification & merge

- [ ] `./scripts/ci.sh` → `ALL CHECKS PASSED`; `git status` clean.
- [ ] `git checkout main && git merge --ff-only news-watcher && git branch -d news-watcher`.
- [ ] Report summary + how to run + restart note.

---

## Self-review notes

- Spec coverage: config/profile/private fetch (T1), schema+stores (T2), url/parse (T3), poller (T4), settings/render/digest/fallback/outbox/runs (T5), seed+runtime loops/kill switch (T6), API+validation+audit+roles+SSE (T7), UI replacement + pages + build/QA (T8), evals/smoke/ci/docs (T9), final gate/merge (T10). `sources.toml` import in T6; `news_allow_private_hosts` in T4/T7.
- Review Focus pinned: escape/drop unsafe URLs (T5), SSRF refusal (T1/T4/T7), dedupe across polls/canonical variants (T3/T4), malformed JSON/provider error/quiet day fallback (T5), duplicate/catch-up digest/outbox once (T5/T6).
- Type names consistent across tasks: `sources::{Source, NewSource}`, `news_items::{NewsItem, NewNewsItem, ItemFilter}`, `digests::{Digest, NewDigest}`, `news::settings::NewsSettings`, `news::render::{DigestPlan, RenderInput, Rendered}`, `news::poller::PollOutcome`, `runs::finish_usage`.
- Timezone default GMT offset 0 (UK per user); fixed-offset caveat documented in README.
