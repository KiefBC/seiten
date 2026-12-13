# Working on Seiten

Seiten is a self-hosted anime library companion. It matches Plex episodes to AnimeFillerList guides and creates Plex **collections** of confirmed canon episodes.

## Start in the right checkout

Check `git status --short --branch` and `git worktree list`. Run edits, builds and tests in the same checkout.

- For Plex Collections, look for `app/src/api/plex.rs` and `create_collection` in `app/src/lib.rs`. A checkout with only `create_playlist` predates the collections work.
- On scraper-only revisions, start at `scrape_anime_series` in `app/src/lib.rs`. Matching tests live in `app/src/api/anidb/fuzzy.rs`. The starter `example.spec.ts` checks the Leptos demo and provides no coverage for Seiten.

## Code layout in the Plex app

- `app/src/lib.rs` defines the Leptos shell, shared state and server functions. Keep database access, credentials and HTTP clients behind the `ssr` feature. Keep shared types in `app/src/types.rs` usable by the browser.
- `app/src/api/` contains server logic. Follow `library.rs` for sync and exports, `plex.rs` for Plex requests, and `matching.rs` for classification. Keep provider-specific parsing in `animefillerlist.rs`, `anidb.rs` and `discovery.rs`.
- `server/src/main.rs` starts Axum, syncs the SeaORM schema and refreshes the AniDB title cache. Change models in `entity/src/`. Preserve existing SQLite data when adding fields.
- `frontend/src/lib.rs` hydrates the app. Edit components in `app/src/ui.rs` and `app/src/ui/`, styles in `style/input.css`, and static assets in `public/`. Cargo Leptos regenerates `target/site/`.

## Preserve these behaviors

- Plex supplies the inventory. AnimeFillerList supplies episode classifications. Respect manual guide links. Keep ambiguous matches **Unknown** and never infer absolute numbers by counting files. Missing episodes would shift every later match.
- Use `EpisodeType::group()` for counts, filters and exports. Include Canon and Anime Canon. Exclude Mixed, Filler, Unknown and specials from collections.
- Show library episodes newest first, with a confirmed absolute number inline, such as `S02 E01 (33)`. Keep guides and collection requests in ascending episode order. Filtering the UI must not change export membership.
- Scope collections to the show's Plex server and library section. Recheck the live inventory before writing. Compare membership by episode rating key regardless of Plex sort order. Reuse identical collections, preserve user edits and verify the full membership after the final batch.
- Keep the last successful library on sync failure. Serialize writes through `AppState.writer`. Respect the 24-hour AniDB title cache and keep saved guides usable when providers are offline.
- Limit upcoming episodes to library titles. Exclude owned titles from recommendations. Tag pages should separate matching library items from new suggestions.
- Preserve the dark seaside theme. Check narrow screens, keyboard controls, reduced motion for the scrolling rows, and expandable episode details.

## Run and verify

Work from the workspace root. See `.env.example` for `DATABASE_URL`, `PLEX_URL`, `PLEX_TOKEN` and optional `PLEX_LIBRARIES`. Keep an existing `.env` intact. Use a disposable SQLite database for tests that change data.

Run `just` to list this checkout's recipes. The Plex app's Nix shell includes Just and the build tools. Enter it with `nix develop` or run a single recipe with `nix develop --command just check`.

- Use `just dev` for hot reload at `http://127.0.0.1:3000`. Check for an existing server first.
- Use `just check` for formatting checks, Clippy, Rust tests and a debug build of the server and browser. Run `just fmt-check`, `just lint`, `just test` or `just build` individually for focused changes. Browser builds need the `wasm32-unknown-unknown` target.
- `just fmt` rewrites Rust source files. `just release` produces an optimized build.
- When `end2end/tests/library.spec.ts` is present, run `just setup` once and after browser dependency changes. `just e2e` builds the app, checks TypeScript and runs Chromium. The test launches its own server with temporary SQLite data and mock Plex. It needs the `sqlite3` CLI.
- Use `just ci` for a clean run of setup, Rust checks and browser tests. If the compiler wrapper fails, retry the affected recipe with `env RUSTC_WRAPPER=` as a prefix.

Add regression cases near the affected Rust module or in the library test. For collection changes, cover repeat exports, missing episodes, pagination and partial writes. Distinguish simulated writes from live verification when reporting results.

## Local data and project notes

- Keep Plex tokens, full media paths and private server settings out of browser responses, logs, fixtures and commits. Test writes with the mock. Use read-only checks on live Plex unless the user requests a live change.
- Use `command curl` for plain curl output in this shell. Delete only specific paths.
- For library or API documentation, resolve the library in Context7 and query one concept at a time. Skip this for ordinary refactoring and business logic debugging.
- Store plans, guides, research and reviews in the Context Vault under `Personal Projects/Seiten/` through the Obsidian MCP. Read the vault's `CLAUDE.md` before writing and follow its note conventions. Keep those documents out of the repository.
