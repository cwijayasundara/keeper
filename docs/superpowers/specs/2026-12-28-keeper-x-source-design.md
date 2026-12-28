# X (Twitter) Source Integration — Design

Date: 2026-12-28
Status: approved by user request (accounts + UI-configurable + separate X feed)

## Intent

Consume posts from X accounts via the **official X API v2** (pay-per-use credits, app-only
Bearer token) as a first-class news-source kind, seeded with
@hwchase17, @LangChain, @AnthropicAI, @addyosmani, @OpenAI, addable/editable in the Sources UI,
and **displayed separately** from website stories everywhere:

- dedicated **X Feed** page in the console (own nav item, account filter chips, unread state),
- Today page: website "Latest stories" excludes X; a separate **From X** strip shows recent posts,
- Items page is the web archive (excludes X sources);
- daily brief HTML/Markdown: website sections as before + a separate **From X** section
  (deterministic, chronological, not mixed into the model-ranked web sections).

## Decisions

- **API**: `GET /2/users/by/username/{handle}` (cached in `meta` `news:x:uid:<handle>`) then
  `GET /2/users/{id}/tweets?max_results=5..100&exclude=replies,retweets&tweet.fields=created_at,text,entities,author_id`
  with `since_id` cursor stored in `meta` `news:x:since:<source_id>` (only new posts are
  returned/billed). Costs: $0.005/post read, $0.010/user read, UTC-day dedupe; configurable
  interval (validation min 5 min, UI default 60; docs recommend 15–60 min for X).
- **Auth/config**: `NewsConfig.x_bearer_token` (CLI `--x-bearer-token` / env `X_BEARER_TOKEN`
  / `.env`), `x_api_base` (default `https://api.x.com`, CLI `--x-api-base` for tests/mock).
  Token is never logged or included in errors. Missing token produces a clear source error.
- **Source shape**: `kind = "x"`; URL normalized to `https://x.com/<lowercase-handle>`; API
  accepts `@handle`, `handle`, `x.com/handle`, `twitter.com/handle`, or profile URL. If `name`
  is omitted for an X source it defaults to `@handle`. Validation regex `[A-Za-z0-9_]{1,15}`.
- **Seeding**: default sources add the five X accounts (`seeded=1`, category "X"). Existing
  news-profile data dirs get them once via `meta` key `seeded:news:x` when
  `seed_default_sources` is on; user deletions are never restored.
- **Item mapping**: URL `https://x.com/<handle>/status/<id>`; title = first line / first ~120
  chars; summary = full text with `t.co` links expanded via `entities.urls` (truncated 500);
  author = `@handle`; `published_at` from `created_at`. Existing canonical-URL dedupe applies.
- **Queries**: `GET /api/news/items` supports `kind=` and `exclude_kind=` filters (source
  kind); `unread_total` respects the filters; `POST /api/news/read-all` accepts `kind` /
  `exclude_kind`; item rows include `source_kind`.
- **Digest**: items split into web vs X (by source kind). Model ranks/summarizes web items
  only; X items from the window render in a separate "From X" section in HTML + Markdown
  (newest first, author + text/link), and are recorded in `digest_items`. If only X items
  exist, no model call is made (fallback edition with the X section).
- **UI**: new **X Feed** page `/x` (nav after Today) with account chips, unread toggle, post
  cards, mark-all-read scoped to X, and a link to Sources to add accounts. Sources form gains
  type `x` with handle-friendly URL input, optional name, hint. Today/Items exclude X; Today
  gets a separate "From X" strip (latest 3 posts, link to `/x`).

## Verification

- `tests/x_source.rs` with a local mock X API (asserts Bearer header, params
  `exclude=replies,retweets`, `since_id` on second poll, cursor/uid meta, t.co expansion,
  401/429/missing-token errors, API validation & normalization, kind filters/read-all scope).
- Updated seed/digest/news tests; Playwright QA with mock X API covering `/x`, Today strip,
  Sources add-X, Items web-only, digest "From X" section; full `scripts/ci.sh`.
