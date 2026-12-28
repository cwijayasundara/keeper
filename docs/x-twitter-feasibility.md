# Can Keeper consume feeds from X (Twitter)? — Feasibility (checked 2026-12-28)

> **Status:** paid X support is implemented as the optional `x` source kind
> (`crates/keeper-news/src/x.rs`), and the **free-first stack is implemented**:
> `bluesky` source kind (Bluesky public API, including X→Bluesky mirrors), `hn` source kind
> (HN Algolia API), extra RSS defaults, a shared **Following** page/feed, and `follow.toml`
> config sync. Automatic preference at startup: a **validated** `X_BEARER_TOKEN` enables the
> five default X accounts and removes the seeded Bluesky mirrors; without a working token the
> free mirrors stay/restore active (invalid/no-credit tokens fall back to free).
> See README "Following people: free sources (Bluesky, Hacker News, RSS) + optional X".

**Short answer: yes, via the official X API v2 using an app-only Bearer token and pay-per-use
credits. There is no real RSS feed for X accounts.** Direct HTML scraping of x.com requires
JavaScript/login and third-party RSS bridges are unreliable. An incremental-polling X source
fits Keeper's existing source/poller model cleanly.

## Official X API v2 (recommended)

Docs checked at `docs.x.com` on 2026-12-28:

- **Pricing is pay-per-use credits (no subscription tiers)** — buy credits in the X Developer
  Console; different endpoints have per-resource prices:
  - **Posts: Read — $0.005 per post returned** (capped at 3M post reads per monthly billing cycle)
  - **User: Read — $0.010 per user returned**
  - **Deduplication:** the same resource requested again within the same **UTC day** is not
    charged again (soft guarantee).
  - New payers get **$20 free credits** after saving a payment card + first credit purchase;
    first auto-recharge matched up to $50.
- **Endpoints needed**
  1. `GET https://api.x.com/2/users/by/username/{handle}` → user id (charge $0.010, cache it).
  2. `GET https://api.x.com/2/users/{id}/tweets?max_results=5..100&since_id={last_id}&exclude=replies,retweets&tweet.fields=created_at,text,entities,author_id`
     → newest posts (charge $0.005 each returned post; `since_id` returns only new ones).
     Rate limit: `/2/users/:id/tweets` 10,000 requests/15 min per app (900 per user);
     `/2/users/by/username/:username` 300/15 min per app.
- **Auth:** app-only OAuth 2.0 Bearer token from an X developer app (`Authorization: Bearer …`),
  stored as `X_BEARER_TOKEN` / `KEEPER_X_BEARER_TOKEN` (never committed/logged).
- **Real-time option:** Filtered Stream (`GET /2/tweets/search/stream`, rules like
  `from:OpenAI`) — 1 connection, up to 1000 rules, 250 posts/sec, also $0.005 per delivered
  post. More infrastructure (persistent connection + reconnect) for little benefit over
  polling when the output is a daily brief.

### Cost estimate with incremental polling

Cost is per **returned post**, and `since_id` means only new posts are returned and billed;
an empty poll returns no post resources. Cache the numeric user id so user lookup ($0.010)
happens once. Example: 10 accounts polled every 30 minutes, 50 new posts/day total:

- Posts: 50 × $0.005 = **$0.25/day ≈ $7.50/month**
- First-run backfill: `max_items` per source (e.g. 10 accounts × 25 posts × $0.005 = $1.25)
- User lookups: 10 × $0.010 = $0.10 (day-deduped)

⚠️ Do **not** poll the full timeline without `since_id` (re-fetching 5 posts every 15 min across
10 accounts would be ~4,800 reads/day ≈ $24/day). Keeper should enforce `since_id` cursor
storage and a minimum X poll interval (e.g. 15 min) by default.

## Alternatives evaluated

| Option | Verdict |
|---|---|
| **x.com profile HTML scraping** | Not usable: `https://x.com/<handle>` returns a JS-only shell (no posts in HTML), requires login/JS for timelines. |
| **X syndication timeline endpoint** (`syndication.twitter.com/srv/timeline-profile/screen-name/...`) | Unofficial, undocumented, and returned HTTP 429 from our server; no stability/ToS guarantee. Not recommended. |
| **Nitter instances** | Most public instances are dead/blocked and rate-limit heavily; self-hosting requires guest tokens/cookies and breaks often. |
| **RSSHub / RSS.app / similar bridges for X** | Routes need X auth cookies/session tokens or paid plans, are frequently broken, and risk account/ToS problems. |
| **Google News search `site:x.com/<handle>` / web search scraping** | Incomplete and delayed; doesn't reliably index individual X posts. |
| **Existing Keeper web search tools** | Not dependable for X posts. |

## Proposed implementation (if we build it)

1. **`kind = "x"` source.** URL `https://x.com/{handle}` (also accept `twitter.com`); validation
   accepts `x` in the kind dropdown in **Sources** UI. Poller routes `x` sources to a dedicated
   X module; no RSS/HTML extraction involved.
2. **Config:** `X_BEARER_TOKEN` (or `KEEPER_X_BEARER_TOKEN`) read by `keeper-news`;
   `x_api_base` overridable for tests (`http://127.0.0.1:...` mock server).
3. **Polling flow** (per source, on its `fetch_interval_minutes`, minimum 15 for X):
   - resolve/cache user id in `meta` (`news:x:uid:<handle>`);
   - fetch timeline with `since_id` cursor stored in `meta` (`news:x:since:<source_id>`),
     `exclude=replies,retweets`, `tweet.fields=created_at,text,entities,author_id`;
   - map posts → news items: canonical URL `https://x.com/{handle}/status/{id}`, title from
     first line/first ~120 chars, summary = full tweet text with `t.co` links expanded via
     `entities.urls` (truncated), author = handle, published_at from `created_at`;
   - update cursor to newest post id; record `last_error` on 401/403/429/5xx with actionable
     messages (missing token, credits exhausted, rate/credit limit) — never log the token.
4. **UI/docs:** Sources § Type gains **x**; card shows monogram + feed status; README "Monitoring
   X accounts" setup steps (create developer app → buy credits → create app-only Bearer token →
   `.env` → add X sources → costs/limits note). The daily brief works unchanged (tweets become
   normal items with links).
5. **Tests:** local mock X API server (user lookup + timeline + `since_id` assertion + 401/429
   cases) covering first poll, dedupe on second poll, t.co expansion, retweet/reply exclusion,
   cursor persistence, UI/API validation.

Requires an X developer account with credits and a Bearer token to test live.
