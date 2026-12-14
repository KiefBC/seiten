use leptos::prelude::*;
use leptos_meta::{provide_meta_context, MetaTags, Stylesheet, Title};
use leptos_router::{
    components::{Route, Router, Routes},
    StaticSegment,
};

mod types;
pub use types::*;

#[cfg(feature = "ssr")]
pub mod api;
mod discovery;
mod ui;
pub use discovery::{Airtime, Broadcast, CalendarRange, Discovery, Pick, ShowInfo};
#[cfg(feature = "ssr")]
use std::sync::Arc;
#[cfg(feature = "ssr")]
use tokio::sync::Mutex;
use ui::HomePage;

#[cfg(feature = "ssr")]
use axum::extract::FromRef;

#[cfg(feature = "ssr")]
use reqwest::Client;
#[cfg(feature = "ssr")]
use sea_orm::DatabaseConnection;

/// Application state that holds shared resources
/// This is available in server functions via `expect_context::<AppState>()`
#[cfg(feature = "ssr")]
#[derive(Debug, Clone)]
pub struct AppState {
    pub leptos_options: LeptosOptions,
    /// This is a db pool conn not a single conn
    pub db: DatabaseConnection,
    pub http: Client,
    // Serialize library decisions through network waits. The database writer
    // is nested only around mutations, so scanner receipts can still commit.
    library_gate: Arc<Mutex<()>>,
    writer: Arc<Mutex<()>>,
    provider_gate: Arc<Mutex<std::collections::BTreeMap<&'static str, tokio::time::Instant>>>,
    auditing: Arc<Mutex<()>>,
    job: Arc<Mutex<Job>>,
    discovery: Arc<api::discovery::Cache>,
    settings: Settings,
    scanner: api::scanner::Scanner,
}

#[cfg(feature = "ssr")]
impl AppState {
    pub fn new(leptos_options: LeptosOptions, db: DatabaseConnection) -> Self {
        let http = Client::builder()
            .user_agent("Seiten/1.0")
            .timeout(std::time::Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("Failed to build HTTP client");

        let scanner = api::scanner::Scanner::from_env();
        Self {
            leptos_options,
            db,
            settings: Settings::from_env(&http, &scanner),
            scanner,
            http,
            job: Default::default(),
            discovery: Arc::new(api::discovery::Cache::from_env()),
            library_gate: Default::default(),
            writer: Default::default(),
            provider_gate: Default::default(),
            auditing: Default::default(),
        }
    }
}

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <link rel="icon" type="image/svg+xml" href="/seiten.svg" />
                <link
                    rel="preload"
                    href="/manrope.woff2"
                    r#as="font"
                    type="font/woff2"
                    crossorigin="anonymous"
                />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <script type="module" src="/rails.js"></script>
                <AutoReload options=options.clone() />
                <HydrationScripts options />
                <MetaTags />
            </head>
            <body>
                <App />
            </body>
        </html>
    }
}

#[component]
pub fn App() -> impl IntoView {
    // Provides context that manages stylesheets, titles, meta tags, etc.
    provide_meta_context();

    view! {
        <Stylesheet id="leptos" href="/pkg/seiten.css" />

        <Title text="Seiten · Anime library" />

        <Router>
            <main>
                <Routes fallback=|| "Page not found.".into_view()>
                    <Route path=StaticSegment("") view=HomePage />
                    <Route path=StaticSegment("settings") view=ui::SettingsPage />
                </Routes>
            </main>
        </Router>
    }
}

#[server]
async fn get_settings() -> Result<Settings, ServerFnError> {
    Ok(expect_context::<AppState>().settings)
}

#[server]
async fn get_library() -> Result<Library, ServerFnError> {
    Ok(api::library::library(&expect_context::<AppState>()).await?)
}

#[server]
async fn get_discovery() -> Result<Discovery, ServerFnError> {
    Ok(api::discovery::home(&expect_context::<AppState>()).await?)
}

#[server]
async fn get_calendar(range: CalendarRange) -> Result<Vec<Broadcast>, ServerFnError> {
    Ok(api::discovery::calendar(&expect_context::<AppState>(), range).await?)
}

#[server]
async fn get_suggestions(tag: String) -> Result<Vec<Pick>, ServerFnError> {
    Ok(api::discovery::suggestions(&expect_context::<AppState>(), &tag).await?)
}

#[server]
async fn get_show_info(id: String) -> Result<ShowInfo, ServerFnError> {
    Ok(api::discovery::info(&expect_context::<AppState>(), &id).await?)
}

#[server]
async fn review_provider_identity(
    id: String,
    token: String,
    action: String,
    choice: String,
) -> Result<String, ServerFnError> {
    Ok(api::identity::catalog::review_identity(
        &expect_context::<AppState>(),
        &id,
        &token,
        &action,
        &choice,
    )
    .await?)
}

#[server]
async fn get_provider_identity(id: String) -> Result<IdentityPreview, ServerFnError> {
    Ok(api::identity::catalog::preview(&expect_context::<AppState>(), &id).await?)
}

#[server]
async fn get_episodes(id: String) -> Result<Vec<Episode>, ServerFnError> {
    Ok(api::library::detail(&expect_context::<AppState>(), &id).await?)
}

#[server]
async fn sync_plex() -> Result<Job, ServerFnError> {
    Ok(api::library::start(expect_context::<AppState>()).await?)
}

#[server]
async fn sync_status() -> Result<Job, ServerFnError> {
    let state = expect_context::<AppState>();
    let job = state.job.lock().await.clone();
    Ok(job)
}

#[server]
async fn link_saved_guide(input: String, show: String) -> Result<String, ServerFnError> {
    Ok(api::library::link_guide(&expect_context::<AppState>(), &input, &show).await?)
}

#[server]
async fn link_anidb(id: String, slug: String, aid: i32) -> Result<String, ServerFnError> {
    Ok(api::library::link_anidb(&expect_context::<AppState>(), &id, &slug, aid).await?)
}

#[server]
async fn approve_episode_labels(id: String, tokens: Vec<String>) -> Result<String, ServerFnError> {
    Ok(api::library::approve_labels(&expect_context::<AppState>(), &id, tokens).await?)
}

#[server]
async fn set_episode_label(
    id: String,
    token: String,
    choice: String,
) -> Result<String, ServerFnError> {
    Ok(api::library::set_label(&expect_context::<AppState>(), &id, &token, &choice).await?)
}

#[server]
async fn review_episodes(
    id: String,
    tokens: Vec<String>,
    approve: bool,
) -> Result<String, ServerFnError> {
    Ok(api::library::review_episodes(&expect_context::<AppState>(), &id, tokens, approve).await?)
}

#[server]
async fn set_season_guide(
    id: String,
    season: i32,
    input: Option<String>,
    first: i32,
) -> Result<String, ServerFnError> {
    Ok(
        api::library::season_guide(&expect_context::<AppState>(), &id, season, input, first)
            .await?,
    )
}

#[server]
async fn create_collection(id: String) -> Result<String, ServerFnError> {
    Ok(api::library::create_collection(&expect_context::<AppState>(), &id).await?)
}

#[cfg(feature = "ssr")]
impl FromRef<AppState> for LeptosOptions {
    fn from_ref(state: &AppState) -> Self {
        state.leptos_options.clone()
    }
}

#[server]
async fn media_inventory() -> Result<Vec<RootStatus>, ServerFnError> {
    api::scanner::status(&expect_context::<AppState>())
        .await
        .map_err(ServerFnError::new)
}

#[server]
async fn stream_page(id: String, page: u32) -> Result<Vec<MediaDetails>, ServerFnError> {
    api::scanner::details(&expect_context::<AppState>(), &id, page)
        .await
        .map_err(ServerFnError::new)
}

#[server]
async fn retry_probes(id: String) -> Result<Vec<RootStatus>, ServerFnError> {
    let state = expect_context::<AppState>();
    api::scanner::retry(&state, &id)
        .await
        .map_err(ServerFnError::new)?;
    api::scanner::status(&state)
        .await
        .map_err(ServerFnError::new)
}

#[server]
async fn verify_media(id: String, action: HashAction) -> Result<Vec<RootStatus>, ServerFnError> {
    let state = expect_context::<AppState>();
    api::scanner::verify(&state, &id, action)
        .await
        .map_err(ServerFnError::new)?;
    api::scanner::status(&state)
        .await
        .map_err(ServerFnError::new)
}

#[server]
async fn scan_media(id: String, cancel: bool) -> Result<Vec<RootStatus>, ServerFnError> {
    let state = expect_context::<AppState>();
    api::scanner::request(&state, &id, cancel)
        .await
        .map_err(ServerFnError::new)?;
    api::scanner::status(&state)
        .await
        .map_err(ServerFnError::new)
}

#[server]
async fn get_media_audit(
    page: u32,
    filter: AuditFilter,
    refresh: bool,
) -> Result<MediaAudit, ServerFnError> {
    let state = expect_context::<AppState>();
    if refresh {
        api::scanner::audit::refresh(&state)
            .await
            .map_err(|_| ServerFnError::new("Could not refresh the evidence snapshot."))?;
    }
    api::scanner::audit::report(&state, page, filter)
        .await
        .map_err(|_| ServerFnError::new("Could not read media evidence."))
}

#[server(input=leptos::server_fn::codec::Json)]
async fn review_media(input: Review) -> Result<(), ServerFnError> {
    api::scanner::audit::review(&expect_context::<AppState>(), input)
        .await
        .map_err(|_| ServerFnError::new("Check the current evidence and try again."))
}

#[server(input=leptos::server_fn::codec::Json)]
async fn unlisted_media(
    page: u32,
    filter: UnlistedFilter,
    review: Option<UnlistedReview>,
) -> Result<UnlistedPage, ServerFnError> {
    api::scanner::audit::unlisted::page(&expect_context::<AppState>(), page, filter, review)
        .await
        .map_err(|_| ServerFnError::new("Reload the unlisted media comparison and try again."))
}
