# Free Following Sources (Bluesky + Hacker News + follow.toml) — Design

Date: 2026-12-28
Status: approved by user ("lets go for the alternatives then, I need to add few more folks to follow and should be picked up from a config")

## Intent

Make the free alternatives first-class in Keeper while keeping the paid X integration optional:
- **Bluesky source (`kind = "bluesky"`)** via the free, keyless public AppView API
  (`https://public.api.bsky.app/xrpc/app.bsky.feed.getAuthorFeed`) — official accounts and
  active X→Bluesky mirror bots cover OpenAI, Anthropic, Addy Osmani and LangChain.
- **Hacker News source (`kind = "hn"`)** via the free, keyless Algolia HN API
  (`/api/v1/search_by_date?query=...&tags=story&numericFilters=created_at_i>{cursor}`) with an
  incremental cursor per source.
- **`follow.toml` config file** to add more people/sources declaratively:
  `[[bluesky]]`, `[[x]]`, `[[hn]]`, `[[rss]]` sections. Synced on every startup (upsert by
  normalized URL: create missing / update name, category, enabled; never deletes sources).
- **Shared Following feed** (`/following`, sidebar "Following"): posts from X + Bluesky sources
  kept separate from the web archive. Today gets a "Following" strip; web Latest stories/Items
  exclude social kinds. X-only UI is generalized; X accounts remain supported when
  `X_BEARER_TOKEN` is set.
- **Free seed defaults replace paid-X defaults** on fresh data dirs (with one-time migration
  for existing news dirs): Bluesky accounts (`openai.xmirror.bot`, `anthropicai.xmirror.bot`,
  `addyosmanibot.bsky.social`, `langchain.bsky.social`, `addyosmani.bsky.social`), HN queries
  (`OpenAI`, `Anthropic`, `AI agents`), RSS extras (LangChain Blog, Addy Osmani Blog, Simon
  Willison Atom). Previously seeded default X sources are paused when no X token is configured
  (they stay editable in Sources if the user later adds credits/token).

## Details

### Bluesky (`crates/keeper-news/src/bluesky.rs`)
- Handle parsing: `@handle`, `handle`, `bsky.app/profile/<handle>`, `https://bsky.app/profile/<handle>`;
  validates domain-like handle (`labels` of alnum/hyphen, dots) or `did:...`; lowercase; profile URL
  `https://bsky.app/profile/<handle>`.
- `fetch_posts(handle, api_base, max_items)`: GET
  `{base}/xrpc/app.bsky.feed.getAuthorFeed?actor=<handle>&limit=<max_items>&filter=posts_no_replies`.
  Each `feed[].post`: web URL from `post.author.handle` + rkey from `post.uri` (`at://.../app.bsky.feed.post/<rkey>`);
  text = `record.text` (+ external embed URL if not present), collapse; title first 140 chars,
  summary 500; author `@<post.author.handle>`; `published_at` from `record.createdAt` (RFC3339);
  skip empty text / missing uri/rkey. Dedupe via canonical URL. Errors: 400 "Bluesky account not
  found", 429 limit, HTTP/network mapped clearly. Config: `NewsConfig.bluesky_api_base`
  (`--bluesky-api-base` / `KEEPER_BLUESKY_API_BASE`, default public API base).
- UI validation accepts handle/profile URL; default name `@<handle>`; category default "Bluesky"
  if omitted.

### Hacker News (`crates/keeper-news/src/hn.rs`)
- Query normalization: accept a raw query (`OpenAI`), `hn:OpenAI`, or `https://hn.algolia.com/?query=OpenAI`
  / `?q=OpenAI`; store canonical `https://hn.algolia.com/?query=<encoded>`; default name `HN: <query>`,
  category default "Hacker News".
- `fetch_stories(query, api_base, since_unix, max_items)`: GET
  `{base}/api/v1/search_by_date?query=...&tags=story&hitsPerPage=<clamp 1..50>[&numericFilters=created_at_i>{cursor}]`.
  First poll uses `created_at_i > now - 7 days` cap only from cursor (none → backend caps last
  7 days using `now` or just fetch without filter? use `created_at_i>now-7d`). Cursor stored in
  `meta` `news:hn:since:<source_id>` = max `created_at_i` seen; updated only if greater.
  Map hits → items: url = `hit.url` or `https://news.ycombinator.com/item?id=<objectID>`;
  title = hit.title; summary = `"<points> points · <num_comments> comments"` (+ `story_text` stripped
  if present, truncated); author = hit.author; published_at = created_at_i*1000.
  Config `NewsConfig.hn_api_base` (`--hn-api-base` / `KEEPER_HN_API_BASE`, default `https://hn.algolia.com`).

### `follow.toml` (`crates/keeper-news/src/follow.rs`)
```toml
[[bluesky]]
handle = "some.bsky.social"
name = "Optional Name"
category = "AI"

[[x]]
handle = "@OpenAI"
name = "@OpenAI"

[[hn]]
query = "LangChain"
name = "HN: LangChain"

[[rss]]
name = "Some Blog"
url = "https://example.com/feed.xml"
category = "AI"
```
Path: explicit `--follow-config`/`KEEPER_FOLLOW_CONFIG`; else `<data-dir>/follow.toml`; else
`./follow.toml` in the working directory (auto-detect skipped when `--news-seed-default-sources
false`, and never in library/tests unless configured). Sync runs on every startup with
`config.seed` (`NewsApp::seed` → `follow::sync_follow_config`), logs warnings for invalid entries
and never deletes sources; existing source URL is updated (name/category/enabled/kind) while
poll interval/max items/selector are preserved. Repo root ships a `follow.toml` example with the
default free mappings + commented examples for adding more people.

### Multi-kind social filters & API
- `kind` / `exclude_kind` query params (and `read-all` body) accept comma-separated kinds
  (`x,bluesky`); store filters expand the list into `IN (...)`/`NOT IN (...)` subqueries;
  `unread_total` respects scope. `source_kind` returned on item rows.
- Social feed page `/following` fetches `kind=x,bluesky`; web Today/Items use
  `exclude_kind=x,bluesky`; scoped mark-all-read matches.

### UI
- Sidebar "Following" (`/following`) with platform avatars (black X / blue Bluesky), account
  chips, unread toggle, mark-all-read scoped to social; keep `/x` redirecting to `/following`.
- Today: "Following" strip (latest 3 social posts) replaces "From X"; web Latest stories exclude
  social; Items is web-only; digest "From X" section renamed "Following" and includes both X and
  Bluesky posts separately from web sections.
- Sources form: types `bluesky`, `hn`, `x` with tailored labels/placeholders/hints; add via
  `@handle` / profile URL / raw query. Source cards show kind; errors clear.

## Verification
- `tests/free_sources.rs`: handle/query parsing; mock Bluesky + HN APIs (feed mapping, rkeys,
  incremental HN cursor, errors); follow.toml sync (create/update/idempotent/invalid/never delete);
  kind comma filters + read-all scopes.
- Updated seed/digest tests; Playwright QA with mock Bluesky/HN APIs + fixture web; full ci.sh.
