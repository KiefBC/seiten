pub mod anidb;
pub mod animefillerlist;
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
