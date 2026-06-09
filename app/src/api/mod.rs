// Each module owns one external system end-to-end (fetch → parse → persist).
// All of them touch the database and HTTP client, so they are server-only.
#[cfg(feature = "ssr")]
pub mod animefillerlist;
#[cfg(feature = "ssr")]
pub mod anidb;
