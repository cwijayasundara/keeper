# X Source Integration Plan

**Spec:** `docs/superpowers/specs/2026-12-28-keeper-x-source-design.md`

## Tasks
1. **X client (`crates/keeper-news/src/x.rs`)**: handle parsing/normalization, JSON fetch with Bearer token + base URL, error mapping (missing token, 401/403, 429, HTTP/parse), tweet→RawItem mapping with t.co expansion & created_at. Unit-testable pure helpers.
2. **Config & poller wiring**: `NewsConfig { x_bearer_token, x_api_base }`; CLI flags/.env; `poll_source/poll_due` take `&NewsConfig`; `kind=="x"` branch resolves uid/cursor meta, fetches, inserts, updates cursor; `sources::KINDS` + API validation/normalization (handle input, default name).
3. **Default sources & upgrade**: add 5 X accounts to seed defaults + one-time `seeded:news:x` migration for existing news dirs; update seed tests.
4. **Queries/read-all**: `news_items` kind/exclude_kind filters, filtered unread count, scoped mark-all-read, `source_kind` in API rows; update handlers/store tests.
5. **Digest separation**: split web/X items in `digest.rs`; model only web; `render.rs` separate "From X" HTML/Markdown section; tests.
6. **Tests**: new `tests/x_source.rs` with mock X API; update existing poll/seed/news_api/digest tests.
7. **UI**: X icon/nav `/x` page; Today separate From X strip + web-only latest; Items web-only & scoped mark-all; Sources x kind form/hints; API client params; QA via Playwright with mock X API.
8. **Docs + verification**: README How-to-run/X section/flags/API; design+plan; full `scripts/ci.sh`; self-review; ff merge.
