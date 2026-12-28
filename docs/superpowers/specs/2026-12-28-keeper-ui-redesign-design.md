# Keeper Console UI Redesign — Design (Apple News-style editorial, light)

Date: 2026-12-28
Status: approved by user ("A with a light background like apple news")

## Intent

Replace the basic stacked dark-panel console with a professional, lean, eye-catching
newsroom console inspired by Apple News:
- **Light editorial canvas**: Apple-like `#f5f5f7` background, white cards/sidebar, ink
  `#1d1d1f` typography, hairline `#d2d2d7`/`#e5e5ea` separators, single news-red accent
  (`#e0362c`) for kickers, unread dots, live markers; black pill primary buttons.
- **Persistent left sidebar** (white, hairline border): brand mark + "Daily Brief", icon nav
  (Today, Sources, Items, Runs, Settings) with rounded active pill; bottom live-status + clock.
  Mobile: compact top bar with horizontal nav.
- **Apple News-style cards/rows**: kicker (source/category uppercase red), bold tight headlines,
  muted meta, generous whitespace, subtle hover lift; typographic monogram avatars for sources.
- **Today**: page header with date + edition badge + black "Run digest now" pill + secondary
  Open/Download; hero Daily Brief embedded seamlessly (iframe) with refreshed standalone HTML
  template matching the app; "Latest stories" feed (top 8) with kicker/title/meta; right rail
  with coverage stats and source health list.
- **Sources**: crisp form card (advanced collapsed) + source rows with monogram, status dot pill,
  metrics and clean actions (Poll now, Edit, Pause, Delete).
- **Items**: reader-style feed with sticky filter bar (pill source filter, search, unread
  segmented toggle), grouped clean rows, optimistic mark read/unread + mark all read.
- **Settings**: two-column layout (Daily Brief form + Audit log, right rail System + How it works).
- **Runs / Runs[id]**, AuthGate, KillBanner, ClockChip, Badge/Time/Json/Markdown restyled to the
  same tokens.
- **Lean + cachey**: no new dependencies; lightweight in-memory SWR cache in `useResource`
  (instant painted stale data on route changes, background revalidate, invalidated by SSE),
  skeleton loaders (no blank flashes), prefetch/caching of digests, optimistic read-state.
- **Digest HTML** (`crates/keeper-news/src/render.rs`): light editorial styling (white paper,
  serif display headline, red kickers, ranked list, Also new) while keeping all tests'
  invariants (doctype, inline style, escaped text, target=_blank, Keeper Daily, no unsafe URLs).

## Approaches considered

1. Polish dark panels in place — cheap but stays "ops terminal", not the Apple News look.
2. **Apple News-style light editorial shell + shared primitives + SWR cache (chosen)**.
3. Minimal monochrome — rejected (less distinctive).
4. Add a component library / icon dependency — rejected to keep the bundle lean.

## Files

- `ui/app/globals.css` — new light theme tokens, base typography, shadows, motion, skeletons.
- `ui/components/ui.tsx`, `Badge.tsx`, `Time.tsx`, `Json.tsx`, `Markdown.tsx`, `KillBanner.tsx`,
  `ClockChip.tsx`, `AuthGate.tsx` — restyled primitives; new `Icons.tsx`.
- `ui/components/Nav.tsx`, `ui/app/layout.tsx` — sidebar shell + mobile bar.
- `ui/lib/useResource.ts` — SWR cache + skeletons/refresh state; `ui/lib/api.ts` helpers.
- `ui/app/page.tsx` (Today), `sources/page.tsx`, `items/page.tsx`, `settings/page.tsx`,
  `runs/page.tsx`, `runs/[id]/page.tsx` — redesigned.
- `crates/keeper-news/src/render.rs` — refreshed light digest HTML/CSS template.

## Verification

- `cd ui && npx tsc --noEmit && npm run build`.
- Cargo tests (news digest/render assertions) + full `scripts/ci.sh`.
- Playwright visual QA + interaction checks on Today/Sources/Items/Settings/Runs with a live
  server + fixture data; screenshots reviewed; verify cache/instant nav and optimistic toggles.
