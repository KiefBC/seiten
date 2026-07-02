use leptos::prelude::set_timeout;
use leptos::{prelude::*, reactive::spawn_local};
use leptos_meta::{provide_meta_context, MetaTags, Stylesheet, Title};
use leptos_router::{
    components::{Route, Router, Routes},
    StaticSegment,
};

mod types;
pub use types::*;

pub mod api;

#[cfg(feature = "ssr")]
use axum::extract::FromRef;
use leptos::logging::log;
#[cfg(feature = "ssr")]
use reqwest::Client;
#[cfg(feature = "ssr")]
use sea_orm::DatabaseConnection;

/// Application state that holds shared resources
/// This is available in server functions via `expect_context::<AppState>()`
#[cfg(feature = "ssr")]
#[derive(FromRef, Debug, Clone)]
pub struct AppState {
    pub leptos_options: LeptosOptions,
    /// This is a db pool conn not a single conn
    pub db: DatabaseConnection,
    pub http: Client,
}

#[cfg(feature = "ssr")]
impl AppState {
    pub fn new(leptos_options: LeptosOptions, db: DatabaseConnection) -> Self {
        let http = Client::builder()
            .user_agent("Seiten/1.0")
            .build()
            .expect("Failed to build HTTP client");

        Self {
            leptos_options,
            db,
            http,
        }
    }
}

pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en" data-theme="mytheme">
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                <AutoReload options=options.clone()/>
                <HydrationScripts options/>
                <MetaTags/>
            </head>
            <body>
                <App/>
            </body>
        </html>
    }
}

#[component]
pub fn App() -> impl IntoView {
    // Provides context that manages stylesheets, titles, meta tags, etc.
    provide_meta_context();

    view! {
        <Stylesheet id="leptos" href="/pkg/seiten.css"/>

        <Title text="Seiten - Anime Canon Manager"/>

        <Router>
            <main>
                <Routes fallback=|| "Page not found.".into_view()>
                    <Route path=StaticSegment("") view=HomePage/>
                </Routes>
            </main>
        </Router>
    }
}

/// Scrapes anime series data from the given URL.
/// Specifically designed to work with animefillerlist.com series pages.
#[server]
pub async fn scrape_anime_series(url: String) -> Result<SeriesData, ServerFnError> {
    use crate::api::{anidb, animefillerlist};

    log!("");
    log!("=== Scrape: {} ===", url);
    let data = animefillerlist::scrape_series(&url).await?;

    let state = expect_context::<AppState>();
    // A failed match is not an error — store the series without an AniDB id.
    let anidb_id = anidb::fuzzy::smart_fuzzy_match(&data.title, &state.db)
        .await
        .map(|result| result.anime_id);

    let (series_uuid, _created, _skipped) = animefillerlist::store_series(&data, anidb_id).await?;

    // Enrichment failure is non-fatal: the basic episode data is already saved.
    if anidb_id.is_some() {
        if let Err(e) = anidb::enrich_series_with_anidb(series_uuid).await {
            log!(
                "[anidb] WARNING: enrichment failed: {:?}. Basic data was saved.",
                e
            );
        }
    } else {
        log!("[anidb] no match found - skipping enrichment");
    }

    log!(
        "=== Scrape complete: {} ({} episodes) ===",
        data.slug,
        data.episodes.len()
    );
    Ok(data)
}

/// Toast notification data
#[derive(Clone)]
struct Toast {
    message: String,
    is_error: bool,
}

/// Episode types in the order we want them summarized, paired with display labels.
const EPISODE_TYPE_SUMMARY: [(EpisodeType, &str); 5] = [
    (EpisodeType::Canon, "Canon"),
    (EpisodeType::AnimeCanon, "Anime Canon"),
    (EpisodeType::Mixed, "Mixed"),
    (EpisodeType::Filler, "Filler"),
    (EpisodeType::Unknown, "Unknown"),
];

/// Counts how many episodes in `episodes` have the given `target` type.
fn count_of(episodes: &[EpisodeData], target: EpisodeType) -> usize {
    episodes
        .iter()
        .filter(|ep| ep.episode_type == target)
        .count()
}

/// Decides the next filter state when a summary badge is clicked.
///
/// `current` is the active filter (`None` means "show all"); `clicked` is the
/// episode type the user just clicked. Returns the filter to apply next.
fn next_filter(current: Option<EpisodeType>, clicked: EpisodeType) -> Option<EpisodeType> {
    if current == Some(clicked) {
        return None;
    }

    Some(clicked)
}

/// Renders the home page of your application.
#[component]
fn HomePage() -> impl IntoView {
    let input_value =
        RwSignal::new("https://www.animefillerlist.com/shows/naruto-shippuden".to_string());
    let scraped_data = RwSignal::new(Option::<SeriesData>::None);
    let toast = RwSignal::new(Option::<Toast>::None);
    let is_scraping = RwSignal::new(false);
    // None = show all episodes; Some(ty) = show only that episode type.
    let active_filter = RwSignal::new(Option::<EpisodeType>::None);

    // Only used for our hydration test
    let count = RwSignal::new(0);

    let show_toast = move |message: String, is_error: bool| {
        toast.set(Some(Toast { message, is_error }));

        set_timeout(move || toast.set(None), std::time::Duration::from_secs(3));
    };

    let on_scrape = move |_| {
        log!("Scrape clicked with value: {}", input_value.get());

        let url = input_value.get();
        is_scraping.set(true);
        spawn_local(async move {
            log!("Scraping: {}", url);

            match scrape_anime_series(url).await {
                Ok(data) => {
                    log!("Scraped successfully: {} Episodes!", data.episodes.len());
                    active_filter.set(None);
                    scraped_data.set(Some(data));
                    show_toast("Scrape successful!".to_string(), false);
                }
                Err(e) => {
                    log!("Scrape failed: {:?}", e);
                    show_toast(format!("Scrape failed: {:?}", e), true);
                }
            }
            is_scraping.set(false);
        });
    };

    let on_count_click = move |_| *count.write() += 1;

    view! {
        <div class="min-h-screen flex items-center justify-center p-4">
            <div class="w-full max-w-2xl space-y-4">
                <div class="card bg-base-100 shadow-xl">
                    <div class="card-body">
                        <h1 class="card-title text-5xl font-bold justify-center mb-8">"(正典) Seiten"</h1>

                        <div class="form-control w-full">
                            <label class="label">
                                <span class="label-text">"Anime Series URL"</span>
                            </label>
                            <input
                                type="text"
                                placeholder="https://www.animefillerlist.com/shows/one-piece"
                                class="input input-bordered input-primary w-full"
                                on:input=move |ev| {
                                    input_value.set(event_target_value(&ev));
                                }
                                prop:value=move || input_value.get()
                            />
                        </div>

                        <div class="card-actions justify-end mt-6 gap-3">
                            <button
                                class="btn btn-primary"
                                on:click=on_scrape
                                prop:disabled=move || is_scraping.get()
                            >
                                {move || if is_scraping.get() {
                                    view! {
                                        <span class="loading loading-spinner loading-sm"></span>
                                        "Scraping..."
                                    }.into_any()
                                } else {
                                    view! { "Scrape" }.into_any()
                                }}
                            </button>
                        </div>
                    </div>
                </div>

                <div class="card bg-base-100 shadow-xl">
                    <div class="card-body">
                        <h2 class="card-title text-sm opacity-70">"Output"</h2>

                        {move || match scraped_data.get() {
                            None => view! {
                                <p class="text-sm opacity-50">
                                    "Scrape a series to see its episodes here."
                                </p>
                            }.into_any(),
                            Some(data) => view! {
                                <div>
                                    <div class="flex items-center flex-wrap gap-2 mb-2">
                                        <h3 class="text-lg font-bold mr-1">{data.title.clone()}</h3>
                                        <span class="badge badge-neutral whitespace-nowrap">
                                            {format!("{} episodes", data.episodes.len())}
                                        </span>
                                        {
                                            let current = active_filter.get();
                                            EPISODE_TYPE_SUMMARY.iter().map(|(ty, label)| {
                                                let ty = *ty;
                                                let n = count_of(&data.episodes, ty);
                                                let class = if current == Some(ty) {
                                                    "badge badge-primary cursor-pointer whitespace-nowrap"
                                                } else {
                                                    "badge badge-ghost cursor-pointer whitespace-nowrap"
                                                };
                                                view! {
                                                    <span
                                                        class=class
                                                        on:click=move |_| active_filter.set(next_filter(active_filter.get(), ty))
                                                    >
                                                        {format!("{} {}", n, label)}
                                                    </span>
                                                }
                                            }).collect_view()
                                        }
                                    </div>
                                    <div class="overflow-x-auto max-h-96 overflow-y-auto">
                                        <table class="table table-zebra table-pin-rows table-sm">
                                            <thead>
                                                <tr>
                                                    <th>"#"</th>
                                                    <th>"Title"</th>
                                                    <th>"Type"</th>
                                                </tr>
                                            </thead>
                                            <tbody>
                                                {
                                                let current = active_filter.get();
                                                data.episodes.iter()
                                                    .filter(move |ep| current.map_or(true, |f| ep.episode_type == f))
                                                    .map(|ep| {
                                                    let (badge_class, label) = match ep.episode_type {
                                                        EpisodeType::Canon => ("badge badge-success whitespace-nowrap", "Canon"),
                                                        EpisodeType::Filler => ("badge badge-error whitespace-nowrap", "Filler"),
                                                        EpisodeType::Mixed => ("badge badge-warning whitespace-nowrap", "Mixed"),
                                                        EpisodeType::AnimeCanon => ("badge badge-info whitespace-nowrap", "Anime Canon"),
                                                        _ => ("badge badge-error whitespace-nowrap", "Unknown")
                                                    };
                                                    view! {
                                                        <tr>
                                                            <td>{ep.ep_number}</td>
                                                            <td>{ep.eng_title.clone()}</td>
                                                            <td><span class=badge_class>{label}</span></td>
                                                        </tr>
                                                    }
                                                }).collect_view()
                                                }
                                            </tbody>
                                        </table>
                                    </div>
                                </div>
                            }.into_any(),
                        }}
                    </div>
                </div>

                <div class="card bg-base-200 shadow-xl">
                    <div class="card-body">
                        <h2 class="card-title text-sm opacity-70">"Hydration Test"</h2>
                        <button class="btn btn-secondary" on:click=on_count_click>
                            "Click Me: " {count}
                        </button>
                    </div>
                </div>
            </div>
        </div>

        {move || toast.get().map(|t| view! {
            <div class="toast toast-top toast-end">
                <div class={if t.is_error { "alert alert-error" } else { "alert alert-success" }}>
                    <span>{t.message}</span>
                </div>
            </div>
        })}
    }
}
