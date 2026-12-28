# Testing Keeper News

Two layers: the automated gate (`scripts/ci.sh`) and a scripted console walkthrough (~10–15 min).

---

## 0. Start the app

**Mock mode — no API key needed** (deterministic fallback briefs; good for exploring the machinery):

```bash
# Terminal 1 — API + poller/digest loops (http://127.0.0.1:8787, SSE at /api/stream)
cargo run --release -- serve --provider mock --clock-scale 0
#    Want zero external network (offline demo/CI)? add --news-seed-default-sources false
#    Want to test against a local HTML/RSS fixture site? add --news-allow-private-hosts true

# Terminal 2 — console (http://localhost:3000)
cd ui && npm install && npm run dev        # or: npm run build && npm run start
```

A fresh data dir seeds **five example sources** (Anthropic Engineering, Anthropic
Research, Claude Dev, OpenAI Engineering, Google DeepMind) and default news
settings (08:00 GMT/UTC, offset 0, top 8). The header chip shows the live SSE status,
simulated clock and scale; **Today** shows the brief (initially empty until the
first digest, with **Run digest now**).

**Real model (Fireworks).** Put `FIREWORKS_API_KEY=...` in `./.env` and run
`cargo run --release -- serve` (auto → fireworks, model
`accounts/fireworks/models/deepseek-v4p1-flash-1214`, base URL
`https://api.fireworks.ai/inference/v1`). `keeper serve` reads `./.env`
automatically. The digest then uses the model JSON plan (`AI edition` badge);
with mock or on provider errors it falls back (`fallback edition`, reason shown).

**Stopping / reset:** `Ctrl+C` exits cleanly; `rm -rf data` resets state. Ports:
API `127.0.0.1:8787`, UI `localhost:3000`; if you change them, match
`--ui-origin` and `ui/.env.local` (`NEXT_PUBLIC_API_BASE`).

---

## 1. Automated suite

```bash
cargo test                              # full unit + integration suite (see below)
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cd ui && npm run build                  # TypeScript + production build (routes: /, /sources, /items, /runs, /runs/[id], /settings)
scripts/smoke.sh                        # real binary, mock, no-network flow → SMOKE PASS
./target/debug/keeper eval --base http://127.0.0.1:8787
./target/debug/keeper eval-export --base http://127.0.0.1:8787 --limit 50 --out cases.jsonl
scripts/ci.sh                           # fmt + clippy + tests + UI build + smoke + eval gate + export → ALL CHECKS PASSED
```

What the suite covers (news): `tests/free_sources.rs` (Bluesky handle/HN query parsing, mock
Bluesky/HN APIs, dedupe, HN incremental cursor, errors, API normalization + comma kind filters
+ scoped mark-all-read, `follow.toml` sync, seed migration + pausing seeded X without token),
`tests/x_source.rs` (X handle parsing, mock X API polling with Bearer auth, `since_id`/cached
user id, `t.co` expansion, 401/429/missing-token errors, separate social/digest section),
`tests/news_store.rs` (sources CRUD/due/cascade,
items dedupe/filter/read, digest upsert/items), `tests/news_parse.rs` (canonical
URL, RSS/Atom parsing, feed discovery incl. feed-like anchors & section
preference, HTML extraction/filters/nav-skipping, escaping), `tests/news_poll.rs`
(local fake RSS/HTML/discovery/500 site, dedupe across polls & variants, SSRF
refusal, due selection), `tests/news_digest.rs` (GMT/offset due logic, fallback
rendering + HTML escaping of malicious titles/`javascript:` links, valid JSON
model plan ranking + invented-id drop, malformed JSON/provider error fallback,
quiet day, outbox once per content change, concurrent due generation),
`tests/news_runtime.rs` (runtime loop polls local feed + catch-up digest, kill
switch pauses both), `tests/news_api.rs` (roles, validation, audit, poll-now
SSRF, items filters/read, settings, digests + HTML content type), `tests/evals.rs`
(live eval checks + export). Legacy runtime tests (seed/assistant profile,
timers, approvals, goals, feedback, streaming, webhooks, SSE replay, load
latency, shutdown) still run.

---

## 2. Manual scenarios (news watcher)

Run from a fresh data dir with the server + console started (§0).

### S1 · First run and Today
1. Open **Today** (`/`). If the current UTC time is past 08:00, a brief already
   exists (auto catch-up); otherwise the onboarding panel offers **Run digest now**.
2. Header badges show sources count / ok count, unread count, edition type
   (`AI edition` or `fallback edition`).
3. If sources were polled (default five on a networked machine), **Latest items**
   fills with real headlines; **Sources health** shows status per source.

### S2 · Sources — add, edit, pause, delete
1. **Sources** (`/sources`) lists the configured sources with category, type
   (`auto|rss|atom|html`), status badge (`never`/`ok`/`error`), URL, discovered
   feed URL, counts (items/unread/new in 24h), interval/limit, last polled.
2. Add an RSS source (e.g. `https://claude.dev/rss.xml`, category `AI`) → notice
   “Added …”; within a tick (or after **Poll now**) status becomes `ok`, type
   `rss`, item counts update live.
3. Add the same URL again → inline error (409, “already exists”). Invalid URL,
   kind `xml`, interval `1`, or max items `0` → 400 error shown inline.
4. Add an HTML page without a feed (e.g. `https://www.anthropic.com/engineering`
   or a local fixture with `--news-allow-private-hosts true`) → type becomes
   `html` (or `rss` if a feed is discovered), items extracted.
5. Create a source for a bad destination, e.g. `http://127.0.0.1:9/feed.xml`
   (or `http://169.254.169.254/`) → **Poll now** returns
   `Poll failed: … not a public address / only ports 80 and 443 are allowed`;
   the card shows red `error` status + `last_error`.
6. **Edit**: change category/interval, toggle advanced (CSS selector
   `article`, URL must contain `/news/`), Save changes → card updates.
7. **Pause** → badge `paused`, background polling skips it; **Enable** resumes.
   **Delete** (confirm dialog) → row disappears, digest history is preserved.

### S3 · Items — search, filter, read state
1. **Items** (`/items`) lists extracted items newest first with source badge,
   `new`/`read` badge, excerpt, first-seen (and published/author when available),
   external title link.
2. Type in search (`model`, `rust`, …) → results filter after a short debounce;
   select a source → combined with search; check **Unread only**.
3. **Mark read** flips the badge and reduces the unread counter (header and
   Today update live via `news_item_read`); **Mark unread** restores it.
4. **Mark all read** (with a source selected it scopes to that source) → count 0.
5. Re-polling a source does not duplicate existing URLs (counts stay put).

### S4 · Daily Brief — fallback, model, HTML output
1. With mock provider: **Run digest now** on Today → toast/refresh, brief appears
   in the iframe (`fallback edition`, reason “model reply was not a valid JSON
   digest plan”). Sections are grouped by source, newest first.
2. With Fireworks configured: **Run digest now** → `AI edition`, top `top_n`
   stories ranked 1..N with model blurbs under 2–4 themed sections, plus an
   “Also new” list of remaining items.
3. **Open HTML** opens the standalone page in a new tab; **Download .html** saves
   `keeper-brief-YYYY-MM-DD.html`. The same file exists at
   `<data-dir>/digests/YYYY-MM-DD.html` and at
   `GET /api/digests/{date}/html` (`content-type: text/html; charset=utf-8`).
4. Verify unsafe content is inert: add a local fixture feed/HTML with a title
   containing `<script>alert(1)</script>` (or `"><img onerror=…>`) and an item
   with a `javascript:` link; regenerate → the brief shows the escaped text and
   never renders raw tags/unsafe hrefs ([`tests/news_digest.rs`] pins this).
5. Re-running with unchanged items and identical output updates the same date
   row without adding another outbox message; content changes add one.
6. Quiet day (fresh data dir, no items): brief says “No new items in the last 24
   hours.”, run outcome `quiet`.
7. **Runs** (`/runs`) shows the `digest` run; open it → one `model` step `digest`
   with `ok`/`fallback`/`error` outcome, request summary and response/usage;
   tokens and cost are recorded for real-model runs.

### S5 · Schedule, timezone, catch-up
1. **Settings** (`/settings`): set digest time `07:15`, timezone `Europe CET
   (UTC+01:00)`, top stories `6`, interests `AI research and tooling` → **Save
   settings** → “News settings saved.” Reload → values persist.
2. Restore defaults (`08:00`, `GMT / UTC — UK (default)`, `8`, empty interests).
3. Catch-up: delete `data` (fresh dir), start the server at a current UTC time
   after 08:00 with `--provider mock --news-seed-default-sources false` → a quiet-day
   digest for today is created shortly after start. Changing the digest time to a
   future local time and clearing today's digest row (or fresh day) waits for
   that time.
4. Timezone boundary: set offset +05:30 (`India / Sri Lanka`) and time such that
   local time is past due; regenerate → digest_date follows the local date.

### S6 · Settings system panel, kill switch, audit
1. **System** card shows provider (`mock-heuristic`/`fireworks`), schema `v6`,
   model calls last hour, kill switch badge and buttons; Metrics/Health links open
   raw endpoints.
2. **Engage kill switch** → red banner appears across pages, button changes to
   **Release kill switch**; while engaged, source polling and digest generation
   pause; **Release** resumes (queued work / next tick continues).
3. **Audit log** lists recent actions (`source.created`, `source.updated`,
   `source.deleted`, `news.settings_updated`, `digest.generated`,
   `control.kill`). With `--auth-tokens`, only an admin token sees entries; others
   see the hint.
4. Legacy GTM routes (`/feed`, `/goals`, `/memory`, `/world`, `/timers`,
   `/control`) return 404 — the console is news-only.

### S7 · Auth roles
1. Start with `--auth-tokens 'tok-admin:alice:admin,tok-op:bob:operator,tok-view:carol:viewer'`
   → UI auth gate asks for a token. Sign in with viewer token: pages load; Save
   settings / add source → 403 error shown.
2. Operator token: source CRUD, poll now, settings save, digest run work; audit
   log shows hint (admin only) and `GET /api/audit` → 403.
3. Admin token: everything including kill switch, clock, audit, DLQ retry.

### S8 · Outbox webhook delivery (optional)
1. Restart with `--outbox-webhook-url http://127.0.0.1:9999/hook
   --outbox-webhook-token wh-tok --outbox-max-attempts 3 --outbox-retry-base-ms 500`
   and a local receiver (first two calls 500 then 200).
2. **Run digest now** → receiver gets `POST` with `Authorization: Bearer wh-tok`
   and JSON `{id, run_id, session_id, body, created_at}` where `body` is the
   Markdown brief; failed deliveries retry with backoff, then dead-letter
   (`GET /api/outbox?status=failed`, requeue via `POST /api/outbox/{id}/retry`,
   audited as `outbox.retry`). Without the URL, delivery stays in-DB for the
   console/API.

### S9 · Signed inbound webhook (optional)
1. Start with `--webhook-secret s3cret`. `POST /api/events` with
   `X-Keeper-Signature: sha256=<hmac-sha256 of raw body>` (+ optional fresh
   `X-Keeper-Timestamp`) → 200; missing/wrong/stale signature → 401. Other routes
   keep bearer-token rules. Audit entry actor `webhook`.

### S10 · Real model end-to-end (Fireworks)
1. With `FIREWORKS_API_KEY` in `./.env`, start `keeper serve` (no `--provider`).
   **Settings → System** shows provider `fireworks`.
2. Poll Now on configured sources (first poll may take a few seconds each) → items
   ingested. **Run digest now** → `AI edition` with ranked blurbs; `/runs` shows
   the digest run with token usage and cost > 0.
3. Add a real HTML-only source (no feed) → items extracted; feed sites show the
   discovered `feed_url` on the source card.

### S11 · SSE live updates / reconnect
1. With the console open, poll a source from a second tab (or curl) → Sources and
   Today refresh without reload (`source_polled`, `news_items_added`,
   `digest_published`, `news_item_read` events).
2. Stop the API and restart it → chip shows `reconnecting` then `live`; pages
   refetch on the `resync` frame; raw reconnects with `Last-Event-ID` replay
   missed events when they fit in the ring buffer.

### S23 · Free Following feed (Bluesky + Hacker News) and `follow.toml`
1. Fresh start (`rm -rf data`, `keeper serve`): Sources seeds the 5 web sites plus 5 Bluesky
   accounts, 3 HN searches (`OpenAI`, `Anthropic`, `AI agents`) and 2 RSS blogs (LangChain,
   Addy Osmani). After one poll round all 15 show `ok` (no tokens needed).
2. **Following** (`/following`, also reached from the `Following` nav): posts from the Bluesky
   accounts with blue Bluesky avatars, account filter chips, All/Unread toggle, optimistic
   Mark read/unread and Mark all read (only affects followed accounts). `/x` redirects here.
3. **Today**: web **Latest stories** contain no Bluesky/X posts; a separate **From people you
   follow** strip shows the latest 3 social posts and links to Following; the brief ends with a
   separate **Following** section.
4. **Items**: website + HN + RSS items only (no Bluesky/X in list or source dropdown); header
   has **Open Following**.
5. **Automatic X switch**: with a valid `X_BEARER_TOKEN` (and credits) restart Keeper → on
   startup it validates the token, enables the 5 default X accounts (`@hwchase17`, `@LangChain`,
   `@AnthropicAI`, `@addyosmani`, `@OpenAI`), removes the seeded Bluesky mirrors (their items
   disappear from Following), keeps custom `seeded=0` Bluesky sources, and logs “X API token
   validated”. With an invalid/no-credit token (or none) the X defaults stay paused and the 5
   Bluesky mirrors stay/are restored. Restarting with the token removed restores the mirrors.
6. **Sources → New source**:
   - type **`bluesky — Bluesky (free)`**, URL `@bsky.app` (name optional) → card kind `bluesky`,
     `https://bsky.app/profile/bsky.app`, polls via the public API.
   - type **`hn — Hacker News search (free)`**, URL/query `LangChain` → card `HN: LangChain`,
     `https://hn.algolia.com/?query=LangChain`; new matching stories appear in Items.
   - invalid handles/queries → 400.
7. **`follow.toml`**: add an entry to `follow.toml` in the repo root (e.g. a `[[bluesky]]`
   handle or `[[rss]]` feed), restart `keeper serve` → the source appears/updates in Sources
   (name/category/enabled/kind), existing poll settings preserved; removing an entry from the
   file does not delete the source. Invalid entries log a warning and are skipped.
8. Optional extra **X** accounts: add type `x` with `@someone` or `[[x]]` in `follow.toml` →
   posts join the same Following feed with black X avatars; explicit X sources without a working
   token show the `X_BEARER_TOKEN`/credit error while free sources continue.

---

## 3. Raw API checks

```bash
curl -s localhost:8787/api/health
curl -s localhost:8787/api/news/settings
curl -s -X POST localhost:8787/api/sources -H 'content-type: application/json' \
  -d '{"name":"My feed","url":"https://claude.dev/rss.xml","category":"AI"}'
curl -s localhost:8787/api/sources
curl -s -X POST localhost:8787/api/sources/<id>/poll
curl -s 'localhost:8787/api/news/items?limit=10&unread=1'
curl -s -X POST localhost:8787/api/news/digest/run
curl -s localhost:8787/api/digests/latest
curl -s -D - localhost:8787/api/digests/YYYY-MM-DD/html -o /tmp/brief.html
curl -s -o /dev/null -w '%{http_code}\n' localhost:8787/readyz      # schema v6
```

## 4. What "passing" looks like

- `scripts/ci.sh` ends with `ALL CHECKS PASSED` (fmt, clippy clean, all tests
  pass, UI builds, `SMOKE PASS`, 7/7 live eval checks, ≥1 exported golden case).
- Manual walkthrough: every S1–S11 step behaves as described, the HTML brief is
  readable/printable, and nothing requires a page reload to see new data.

## 5. Reading the server logs

`keeper serve` logs to stdout; default level `info`, override with `RUST_LOG`.
Expect lines like:

```
INFO starting keeper provider="fireworks" model=accounts/... data_dir=./data clock_scale=1
INFO api listening on http://127.0.0.1:8787 (sse at /api/stream)
INFO http request method=GET path=/api/sources query= status=200 latency_ms=1 request_id=...
INFO news source polled source=1d7ff4b2ba23 new_items=2
WARN news poll failed source=af5bd33f401e error="HTTP 500"
INFO news poll tick failed: ...            # DB-level failure only; polling loop keeps running
INFO daily digest published date=2026-12-28 generated_by=fallback items=4
INFO http request method=POST path=/api/news/digest/run query= status=200 latency_ms=3 ...
```

- `news source polled` — source id, count of newly inserted items.
- `news poll failed` — per-source failure (SSRF refusal, HTTP error, parse error);
  the source row keeps `last_error`.
- `daily digest published` — automatic scheduled/catch-up digest.
- HTTP access log includes method, path, redacted query (`token=[redacted]`),
  status, latency, request id (echoed as `x-request-id`, recorded in audit log).

## 6. Comparison harness (Rust vs Python 3.15 + Deep Agents)

`scripts/compare.sh` runs the same `examples/loadtest.rs` harness against both Keeper and the
Python reference (`bench/deepagents_ref/`), plus the update-checker fixtures, the sequential
latency loop, resource sampling and the in-process micro-benchmarks, then regenerates
`docs/perf/2026-12-28-deepagents-comparison.{json,md}` and the white paper.

```bash
# full run (mock + real Fireworks cells + footprint)
scripts/compare.sh
# quick smoke (small counts)
COUNT=200 WORKERS=4 REPEATS=1 scripts/compare.sh
# also re-run the Gemini 4 Neon fact check (needs GEMINI_API_KEY)
FACTCHECK=1 scripts/compare.sh
```

What "passing" means for this harness:

- Every load-test and sequential scenario reports `errors=0`; all e2e runs end `done / messaged`
  with `avg_calls_per_run=1.00`.
- Both implementations store the same item count from the identical fixtures and report `0` new
  items on the second poll round (dedupe).
- The digest is `fallback` under the mock provider and `model` under Fireworks on both sides.
- `python3 bench/whitepaper/verify.py` passes: no unreplaced placeholders, every number bound to
  the results JSON, embedded chart data matches the results, fact-check claims valid.

Notes: the machine must be reasonably quiet (the harness waits for TIME_WAIT sockets to drain
between 1,000-connection repeats), `lsof`/`netstat` are used to recycle ports, and only the
real-model cells plus the fact check need network access.

## 7. Troubleshooting

| Symptom | Cause / fix |
|---|---|
| Brief stuck on “fallback edition — model reply was not a valid JSON digest plan” | Provider returned non-JSON (mock heuristic always does this). Configure a real model (`FIREWORKS_API_KEY`) for AI editions, or keep the deterministic edition. |
| Source shows `error: … is not a public address` / `only ports 80 and 443 are allowed` | SSRF protection refused a local/private destination. Use public URLs; for intranet/local fixtures start with `--news-allow-private-hosts true`. |
| HTML source yields 0 items | Site renders content in JavaScript (no article links/feed in HTML) or links are filtered. Check the page has RSS (add the feed URL or let auto-discovery find it) or set a CSS `item_selector`/`include_pattern` in Edit. |
| `409` on adding a source | A source with that URL already exists (check the list); validation errors are `400`. |
| Browser shows **“Failed to fetch”** / UI shows “Cannot reach Keeper API …” | API is not running, or the console is open on an origin not allowlisted for CORS. The API now allows `localhost` / `127.0.0.1` / `[::1]` aliases on the same port automatically; restart `keeper serve` with the current build. For other origins set `--ui-origin http://<host>:<port>` (comma-separated) and `ui/.env.local` (`NEXT_PUBLIC_API_BASE`) if the API is not on `localhost:8787`. `useResource` retries automatically and action errors show an actionable message instead of the raw browser error. |
| `unauthorized` / `forbidden` | Auth tokens are enabled; sign in with a token of sufficient role (viewer < operator < admin). |
| Digest didn't run at 08:00 | Timezone is a fixed offset (default GMT/UK = 0). Check **Settings** timezone and that the server was running or restarted after due time (catch-up creates today's digest on start). |
| `--news-allow-private-hosts` rejected by clap | Boolean flags need an explicit value: `--news-allow-private-hosts true` (or env `KEEPER_NEWS_ALLOW_PRIVATE_HOSTS=true`). |
| Server processes still running old code | Restart `keeper serve` and `next dev` after rebuilds; schema upgrades from v5 → v6 happen on start. |
