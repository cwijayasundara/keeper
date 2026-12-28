# Free Following Sources Implementation Plan

**Spec:** `docs/superpowers/specs/2026-12-28-keeper-free-following-design.md`

1. Core modules: `bluesky.rs`, `hn.rs`, `follow.rs` (+ normalization helpers) with unit tests.
2. Config/CLI: `NewsConfig { bluesky_api_base, hn_api_base, follow_file }`; flags; facade exports; tests defaults compile.
3. Store/API: comma-separated `kind`/`exclude_kind` in list, unread count, mark-all-read; validation/normalization for `bluesky`, `hn`; KINDS add `bluesky`, `hn`.
4. Poller: branches for `bluesky` and `hn` (cursor meta, mapping, errors, SSE), using cfg bases.
5. Seed: replace default X seeds with free defaults (Bluesky/HN/RSS), one-time `seeded:news:free` migration, pause seeded X sources when no X token; follow.toml sync in `NewsApp::seed`; update seed tests.
6. Digest: X + Bluesky social items excluded from model/web groups and rendered in a separate "Following" section (HTML+Markdown); update tests.
7. Tests: `tests/free_sources.rs` with mock Bluesky/HN; API validation/filter/read-all; update existing tests.
8. UI: `/following` page (X+Bluesky), `/x` redirect, Today Following strip + web excludes, Items web excludes + link, Sources form kinds/hints, API params; Playwright QA with mocks.
9. Docs (`README`, `TESTING`, `docs/x-twitter-feasibility.md`, `follow.toml` example), full `scripts/ci.sh`, self-review, ff merge.
