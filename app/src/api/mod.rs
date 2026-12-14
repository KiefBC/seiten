pub mod anidb;
pub mod discovery;
pub mod identity;
pub mod library;
mod matching;
pub mod plex;
pub mod resolver;
pub mod scanner;
mod settings;
pub mod tautulli;

use leptos::prelude::ServerFnError;
use sea_orm::DbErr;

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub struct Error(&'static str);

impl From<DbErr> for Error {
    fn from(err: DbErr) -> Self {
        eprintln!("SQLite error: {err}");
        Self("Could not read or save the library. Check the server log.")
    }
}

impl From<Error> for ServerFnError {
    fn from(err: Error) -> Self {
        Self::ServerError(err.0.into())
    }
}

fn json_response(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .is_some_and(|value| {
            let mime = value.split(';').next().unwrap_or_default().trim();
            mime.eq_ignore_ascii_case("application/json")
                || mime.eq_ignore_ascii_case("application/graphql-response+json")
        })
}

#[cfg(test)]
mod boundary_tests {
    #[test]
    fn acquisition_has_no_website_clients_or_remote_feed_refresh() {
        for source in [
            include_str!("../../../server/src/main.rs"),
            include_str!("library.rs"),
            include_str!("identity/automatic/cache.rs"),
            include_str!("discovery.rs"),
            include_str!("anidb.rs"),
            include_str!("../../Cargo.toml"),
        ] {
            for forbidden in [
                "afl::",
                "scraper",
                "raw.githubusercontent.com",
                "anime-titles.dat.gz",
                "api.anidb.net:",
                "releases/latest/download",
            ] {
                assert!(
                    !source.contains(forbidden),
                    "unexpected acquisition path {forbidden}"
                );
            }
        }
    }
}
