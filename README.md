<div align="center">

# Seiten (正典)

A self-hosted tool for managing anime canon/filler collections in Plex. Seiten scrapes episode data from AnimeFillerList, fuzzy-matches each series against AniDB, enriches episodes with AniDB metadata, and caches everything locally, with Plex collections of canon-only episodes as the end goal.

<img src="Example.png" alt="Seiten Screenshot" />

**Built with:** Rust, Leptos (SSR), Axum, SeaORM, Tailwind CSS v4, and DaisyUI 5

</div>

## How It Works

1. Paste an AnimeFillerList URL (e.g. `https://www.animefillerlist.com/shows/one-piece`) and hit Scrape
2. The episode list (canon / filler / mixed / anime canon) is parsed and stored in SQLite
3. The series title is fuzzy-matched against AniDB's daily titles dump (synced automatically on startup, ~97k titles)
4. On a match, series and episodes are enriched from the AniDB HTTP API (air dates, Japanese titles, summaries, episode lengths)
5. _(Planned)_ Canon-only collections are pushed to Plex

## Prerequisites

- Nightly Rust with the WASM target:
  ```bash
  rustup toolchain install nightly --allow-downgrade
  rustup default nightly
  rustup target add wasm32-unknown-unknown
  ```
- [cargo-leptos](https://github.com/leptos-rs/cargo-leptos) and the Tailwind v4 CLI on your PATH

No `npm install` needed as DaisyUI is vendored (`style/daisyui.mjs`) and cargo-leptos runs Tailwind itself.

## Running the Development Server

```bash
cargo leptos watch
```

The app will be available at `http://127.0.0.1:3000`. On first startup the server downloads the AniDB titles dump (~2MB, refreshed at most once per 24h per AniDB's rules).

## Configuration

Create a `.env` file in the project root (see `.env.example`):

```env
DATABASE_URL=sqlite://db.sqlite?mode=rwc

# Get these credentials at: https://anidb.net/perl-bin/animedb.pl?show=client
ANIDB_CLIENT_ID=seite
ANIDB_CLIENT_VERSION=1

PLEX_URL=ip:port
PLEX_TOKEN=your-plex-token
```

The database schema is created and synced automatically on startup — no migrations to run.

## Testing

```bash
# Unit tests
cargo test -p app --features ssr

# End-to-end tests (start the dev server first)
cd end2end && npm install
./node_modules/.bin/playwright test --project=chromium
```

## Areas where AI helped

- Generating a starting point for the README.md file.
- Helped integrate Tailwind CSS with Leptos.
- Assisted in general Cargo.toml dependency management.
- Playwright integration for end-to-end testing.
- Brainstorming UI/UX ideas and layout suggestions.
- XML parsing strategies for AniDB data.

## License

MIT
