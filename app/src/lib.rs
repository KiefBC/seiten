use leptos::{prelude::*, reactive::spawn_local};
use leptos::prelude::set_timeout;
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

        // sets the document title
        <Title text="Seiten - Anime Canon Manager"/>

        // content for this welcome page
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

    let data = animefillerlist::scrape_series(&url).await?;

    let state = expect_context::<AppState>();
    // A failed match is not an error — store the series without an AniDB id.
    let anidb_id = match anidb::fuzzy::smart_fuzzy_match(&data.title, &state.db).await {
        Some(result) => {
            log!(
                "Found fuzzy match: '{}' -> '{}' (anime_id={}, score={:.3})",
                data.title,
                result.matched_title,
                result.anime_id,
                result.score
            );
            Some(result.anime_id)
        }
        None => {
            log!(
                "No fuzzy match found for '{}', proceeding without AniDB ID",
                data.title
            );
            None
        }
    };

    let (series_uuid, _created, _skipped) =
        animefillerlist::store_series(&data, anidb_id).await?;

    // Enrichment failure is non-fatal: the basic episode data is already saved.
    if anidb_id.is_some() {
        match anidb::enrich_series_with_anidb(series_uuid).await {
            Ok((updated, unmatched)) => {
                log!(
                    "Auto-enrichment complete for '{}': {} episodes updated, {} unmatched",
                    data.slug,
                    updated,
                    unmatched
                );
            }
            Err(e) => {
                log!(
                    "WARNING: Auto-enrichment failed for '{}': {:?}. Basic data was saved.",
                    data.slug,
                    e
                );
            }
        }
    } else {
        log!(
            "No AniDB ID found for '{}' - skipping auto-enrichment. Manual enrichment may be needed.",
            data.slug
        );
    }

    Ok(data)
}

/// Toast notification data
#[derive(Clone)]
struct Toast {
    message: String,
    is_error: bool,
}

/// Renders the home page of your application.
#[component]
fn HomePage() -> impl IntoView {
    let input_value =
        RwSignal::new("https://www.animefillerlist.com/shows/naruto-shippuden".to_string());
    let scraped_data = RwSignal::new(Option::<SeriesData>::None);
    let toast = RwSignal::new(Option::<Toast>::None);

    // Only used for our hydration test
    let count = RwSignal::new(0);

    let show_toast = move |message: String, is_error: bool| {
        toast.set(Some(Toast { message, is_error }));

        set_timeout(
            move || toast.set(None),
            std::time::Duration::from_secs(3),
        );
    };

    let on_scrape = move |_| {
        log!("Scrape clicked with value: {}", input_value.get());

        let url = input_value.get();
        spawn_local(async move {
            log!("Scraping: {}", url);

            match scrape_anime_series(url).await {
                Ok(data) => {
                    log!(
                        "Scraped successfully: {} Episodes!",
                        data.episodes.len()
                    );
                    scraped_data.set(Some(data));
                    show_toast("Scrape successful!".to_string(), false);
                }
                Err(e) => {
                    log!("Scrape failed: {:?}", e);
                    show_toast(format!("Scrape failed: {:?}", e), true);
                }
            }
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
                                <button class="btn btn-primary" on:click=on_scrape>
                                    "Scrape"
                                </button>
                            </div>
                        </div>
                    </div>

                    <div class="card bg-base-100 shadow-xl">
                        <div class="card-body">
                            <h2 class="card-title text-sm opacity-70">"Output"</h2>

                            <div role="tablist" class="tabs tabs-bordered">
                                <input type="radio" name="output_tabs" role="tab" class="tab" aria-label="JSON" checked=true/>
                                <div role="tabpanel" class="tab-content p-4 overflow-hidden">
                                    <pre class="bg-base-200 p-4 rounded-lg overflow-x-auto text-sm">
    {r#"{
  "series": {
    "title": "One Piece",
    "slug": "one-piece",
    "episodes": [
      {
        "number": 1,
        "type": "Canon",
        "title": "I'm Luffy! The Man Who's Gonna Be King of the Pirates!"
      },
      {
        "number": 2,
        "type": "Canon",
        "title": "Enter the Great Swordsman!"
      },
      {
        "number": 131,
        "type": "Filler",
        "title": "The First Patient! The Untold Story of the Rumble Ball!"
      }
    ]
  }
}"#}
                                    </pre>
                                </div>

                                <input type="radio" name="output_tabs" role="tab" class="tab" aria-label="RON"/>
                                <div role="tabpanel" class="tab-content p-4 overflow-hidden">
                                    <pre class="bg-base-200 p-4 rounded-lg overflow-x-auto text-sm">
    {r#"Series(
  title: "One Piece",
  slug: "one-piece",
  episodes: [
    Episode(
      number: 1,
      episode_type: Canon,
      title: Some("I'm Luffy! The Man Who's Gonna Be King of the Pirates!"),
    ),
    Episode(
      number: 2,
      episode_type: Canon,
      title: Some("Enter the Great Swordsman!"),
    ),
    Episode(
      number: 131,
      episode_type: Filler,
      title: Some("The First Patient! The Untold Story of the Rumble Ball!"),
    ),
  ],
)"#}
                                    </pre>
                                </div>
                            </div>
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
