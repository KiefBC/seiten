<h1 align="center"><img src="public/seiten.svg" width="36" alt=""> Seiten (正典)</h1>

<p align="center">A self-hosted companion that builds canon-only Plex collections from the anime you already own.</p>

![Seiten homepage showing upcoming episodes from the Plex library and recommendations with AniList ratings](Example.png)

Seiten matches your Plex library to [AnimeFillerList](https://www.animefillerlist.com/) guides using titles and aliases from [AniDB](https://anidb.net/). You can review each match before creating a collection. Your media files stay where they are.

## Quick start

With [Nix](https://nixos.org/) and flakes enabled, run this command from the repository root. The [development shell](flake.nix) includes Rust, the WebAssembly build tools, Just, Node.js, and SQLite.

```sh
nix develop --command just dev
```

Open [localhost:3000](http://localhost:3000). To try Seiten without Plex, open **Guides**, enter `naruto`, and select **Save guide**. You can then filter the episodes by **Canon**, **Mixed**, **Filler**, or **Unknown**.

## Connect Plex

If you don't already have a `.env` file, copy [`.env.example`](.env.example) to `.env` in the repository root. Set the following values and restart Seiten.

| Variable | What to set |
| --- | --- |
| `PLEX_URL` | The address Seiten uses to reach Plex Media Server, such as `http://127.0.0.1:32400` when both run on the same machine. |
| `PLEX_TOKEN` | A private Plex token with access to the library and permission to create collections. |
| `PLEX_LIBRARIES` | Optional comma-separated TV library names or IDs. Set `Anime` to import every show in a library named Anime. Leave blank to import anime libraries and recognized anime from other TV libraries. |

Keep the token on the server and out of version control. Seiten has no sign-in screen, so keep access private.

### Create a canon collection

1. Select **Sync Plex** on the homepage, then open a series in **Library**.
2. Check the matched guide. If it’s missing or incorrect, choose a saved guide or paste an AnimeFillerList show URL and select **Link guide**. Seiten remembers your choice on future syncs.
3. Review the **Canon** count and select **Create Plex collection**. You can also do this from a linked guide.

For example, **Naruto · Canon (Seiten)** includes only episodes in your Plex library that the guide classifies as **Manga Canon** or **Anime Canon**. Seiten excludes mixed episodes, filler, specials, and unknown matches regardless of the active filter.

Seiten checks your Plex library before writing and verifies the collection afterward. If the episodes are the same, Seiten reuses the collection. If they differ, Seiten creates a numbered copy to preserve your edits in Plex.

## Explore your library

- **Home** shows the next seven days of airings for series in your library, in your local time. [AniList](https://anilist.co/) also supplies ratings and recommendations for shows you don't own.
- **Library** lists episodes newest first. For example, `S02 E01 (33)` is the first episode of season two and episode 33 overall. Seiten omits the absolute number when it can’t confirm the match. Expand an episode for video, audio, and subtitle details.
- **Tags** link to other series in your library with the same tag and recommendations for shows you don’t own.
- **Guides** list episodes in ascending order. Use **Refresh guide** to fetch the latest classifications.

## Local data

Seiten creates its SQLite schema at startup. The default `DATABASE_URL` is `sqlite://db.sqlite?mode=rwc`. Saved guides and the last successful library sync remain available if a provider goes offline.

The AniDB title cache refreshes at most once a day. Set `ANIDB_CLIENT_ID` and `ANIDB_CLIENT_VERSION` only if you have a [registered AniDB client](https://anidb.net/perl-bin/animedb.pl?show=client) and want extra episode metadata.

## Development

Seiten uses Rust, Leptos, Axum, and SeaORM. Enter the development shell with `nix develop`, then run `just` to list the [available recipes](justfile).

| Command | Purpose |
| --- | --- |
| `just dev` | Start the development server with hot reload. |
| `just check` | Check formatting, run Clippy and Rust tests, and build the server and browser app. |
| `just setup` | Install browser test dependencies and Chromium on first use or after dependency changes. |
| `just e2e` | Build Seiten, check TypeScript, and run the Chromium library test. |
| `just ci` | Run setup, Rust checks, and browser tests together. |
| `just release` | Build the optimized server and site assets. |

The [browser test](end2end/tests/library.spec.ts) starts its own server with a temporary database and mock Plex library. It never writes to your Plex server.

Seiten is under active development. [Report a bug](https://github.com/KiefBC/seiten/issues) with steps to reproduce it. Remove credentials and private paths from logs and screenshots first.

## Acknowledgments

AI assistance contributed to the interface, episode matching, metadata parsing, dependency setup, tests, and documentation.

## License

Seiten is open source under the [MIT License](LICENSE). Fork it, change it, and make it your own. Keep the copyright and permission notices with any copies or substantial portions of the code.
