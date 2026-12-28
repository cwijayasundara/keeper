# Keeper Console UI Redesign Implementation Plan

> For agentic workers: steps use checkbox (`- [ ]`). Execute inline; verify with tsc/build/Playwright/ci.

**Goal:** Apple News-style light editorial console: sidebar shell, refined Today/Sources/Items/Settings/Runs pages, light digest HTML, SWR cache + skeletons + optimistic read-state.

**Spec:** `docs/superpowers/specs/2026-12-28-keeper-ui-redesign-design.md`

## Global Constraints
- Light palette (`#f5f5f7` canvas, white surfaces, `#1d1d1f` ink, hairline borders, news-red accent), system font stack (SF/Helvetica), serif only for digest display headline.
- No new npm dependencies; keep existing API routes/shapes; keep auth/kill-switch/SSE/live/clock functionality and accessibility (labels, focus rings, contrast).
- Keep bundle lean; no external images/fonts.

## Tasks

### Task 1: Theme + shared primitives
- [ ] Rewrite `ui/app/globals.css` tokens + base styles + skeleton/pulse animations.
- [ ] Add `ui/components/Icons.tsx` (inline SVG icon set).
- [ ] Rewrite `ui/components/ui.tsx` (`Card`, `PageHeader`, `SectionLabel`, `Button` classes, inputs, `EmptyState`, `InlineError`, `Skeleton`, `Segmented`, `StatCard`, `Notice`), `Badge.tsx`, `Time.tsx`, `Json.tsx`, `Markdown.tsx`, `KillBanner.tsx`, `ClockChip.tsx`, `AuthGate.tsx` (light editorial styling).
- [ ] Verify `npx tsc --noEmit` compiles after dependent pages updated.

### Task 2: App shell (sidebar + layout)
- [ ] `ui/components/Nav.tsx`: sidebar with brand, icon nav links (active pill), bottom live status + clock slot; mobile top horizontal nav.
- [ ] `ui/app/layout.tsx`: sidebar + main shell grid; brand wordmark; SignOut; KillBanner placement; page max-width & padding.
- [ ] Keep `LiveProvider`, `AuthGate`.

### Task 3: SWR cache + skeletons
- [ ] `ui/lib/useResource.ts`: module-level cache keyed by optional 4th `key` arg: paint stale data immediately (`loading=false`, `refreshing=true`), revalidate on mount/SSE events; TTL 30s; `mutateCache(key, updater)` exported for optimistic updates; `clearCache` helper; keep existing 3-arg call signature working.
- [ ] Skeleton components + `useResource` loading/refreshing flags used in pages.

### Task 4: Pages
- [ ] Today: header (date, badges, actions), hero brief (iframe seamless), latest stories feed, right rail stats/source health; cache keys `today:digest`, `today:html:{date}`, `sources`, `items:latest`.
- [ ] Sources: form card + source rows with monogram, status dot, metrics, actions; cache `sources`.
- [ ] Items: filter bar, reader rows, optimistic read/unread + mark all read via cache mutate; cache keyed by filters.
- [ ] Settings: two-column cards, audit panel, system rail; cache `settings`, `control`.
- [ ] Runs + Runs/[id]: restyle with new primitives, keep data/trace behavior.

### Task 5: Light editorial digest HTML (`render.rs`)
- [ ] Update `render.rs` STYLE/markup to light Apple News-style: white paper, serif display title, red kickers, numbered ranked cards, Also new list, print CSS; keep all existing invariants/classes hooks asserted by tests (doctype, style, target=_blank, Keeper Daily, escaped text, safe URLs).
- [ ] `cargo test --test news_digest --test news_api` green.

### Task 6: Verification & polish
- [ ] `cd ui && npx tsc --noEmit && npm run build`.
- [ ] Start API (new binary) + production UI build on temp ports with fixture data; Playwright screenshots of Today/Sources/Items/Settings/Runs; inspect images; fix visual issues; check interactions + cache instant nav + optimistic toggles.
- [ ] `./scripts/ci.sh` → ALL CHECKS PASSED.
- [ ] Commit per task; ff-only merge to main; update README console blurb.
