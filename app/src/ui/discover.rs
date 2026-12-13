use super::*;
use std::time::Duration;

#[component]
pub(super) fn Discover(shows: Vec<Summary>) -> impl IntoView {
    let (library, guides): (Vec<_>, Vec<_>) = shows.into_iter().partition(|s| s.plex);
    let keys = StoredValue::new(
        library
            .iter()
            .map(|s| s.id.clone())
            .collect::<std::collections::HashSet<_>>(),
    );
    let feed = RwSignal::new(None::<Discovery>);
    let load = move || {
        spawn_local(async move {
            let mut data = get_discovery().await.unwrap_or_default();
            if feed.is_disposed() {
                return;
            }
            keys.with_value(|owned| {
                data.upcoming
                    .retain(|s| s.library_id.as_ref().is_some_and(|id| owned.contains(id)))
            });
            feed.try_set(Some(data));
        })
    };
    // Start after hydration. An unavailable feed must never hold up local navigation.
    Effect::new(move |_| {
        load();
        if let Ok(timer) = set_interval_with_handle(load, Duration::from_secs(300)) {
            on_cleanup(move || timer.clear());
        }
    });
    view! {
        <div class="discover">
            <div class="wrap">
                {move || {
                    let data = feed.get();
                    let loading = data.is_none();
                    let data = data.unwrap_or_default();
                    view! {
                        <Shelf upcoming=true loading=loading shows=data.upcoming />
                        <Shelf upcoming=false loading=loading shows=data.recommendations />
                    }
                }} <Preview library=true shows=library />
                {if guides.is_empty() {
                    view! { <Featured guides=false /> }.into_any()
                } else {
                    view! { <Preview library=false shows=guides /> }.into_any()
                }}
                <footer>
                    "Schedule, ratings and recommendations from "
                    <a href="https://anilist.co/" target="_blank" rel="noopener noreferrer">
                        "AniList"
                    </a>" · Airtimes are local."
                </footer>
            </div>
        </div>
    }
}

#[component]
fn Preview(library: bool, shows: Vec<Summary>) -> impl IntoView {
    let (name, href, action) = if library {
        ("Your library", "/?tab=library", "View library")
    } else {
        ("Saved guides", "/?tab=guides", "View guides")
    };
    view! {
        <section class="preview">
            <div class="toolbar">
                <h2>{name}<span class="total">{shows.len()}</span></h2>
                <a href=href>{action}<Icon name="arrow" /></a>
            </div>
            {if shows.is_empty() {
                view! {
                    <p class="muted">
                        "Sync Plex to see your anime and build collections from the episodes you own."
                    </p>
                }
                    .into_any()
            } else {
                view! {
                    <div class="grid">
                        {shows
                            .into_iter()
                            .take(6)
                            .map(|show| view! { <Card show=show /> }.into_any())
                            .collect_view()}
                    </div>
                }
                    .into_any()
            }}
        </section>
    }
    .into_any()
}

#[component]
fn Shelf(upcoming: bool, loading: bool, shows: Vec<Pick>) -> impl IntoView {
    let heading = if upcoming {
        "Upcoming episodes"
    } else {
        "Recommended for you"
    };
    let size = shows.len();
    let label = if upcoming {
        "episodes"
    } else {
        "recommendations"
    };
    view! {
        <seiten-rail
            class=if upcoming { "on-air" } else { "for-you" }
            role="region"
            aria-label=heading
        >
            <div class="toolbar">
                {if upcoming {
                    view! { <h1>{heading}</h1> }.into_any()
                } else {
                    view! { <h2>"Recommended"<span class="extra">" for you"</span></h2> }.into_any()
                }}
                {(size > 1)
                    .then(|| {
                        view! {
                            <div class="rail-controls">
                                <button data-step="-1" aria-label=format!("Previous {label}")>
                                    <Icon name="back" />
                                </button>
                                <button data-pause="" aria-label=format!("Pause {label}")>
                                    <Icon name="pause" />
                                    <Icon name="play" />
                                </button>
                                <button data-step="1" aria-label=format!("Next {label}")>
                                    <Icon name="arrow" />
                                </button>
                            </div>
                        }
                    })}
            </div>
            {if loading {
                view! {
                    <div class="rail skeleton" aria-label="Loading AniList">
                        {(0..6).map(|_| view! { <div class="placeholder"></div> }).collect_view()}
                    </div>
                }
                    .into_any()
            } else if size == 0 {
                view! {
                    <div class="no-feed">
                        {if upcoming {
                            "No episodes are scheduled for your library in the next seven days."
                        } else {
                            "No new suggestions available."
                        }} " Check back soon."
                    </div>
                }
                    .into_any()
            } else {
                view! {
                    <div class="rail" data-count=size>
                        {shows
                            .into_iter()
                            .map(|show| view! { <Feature show=show /> })
                            .collect_view()}
                    </div>
                }
                    .into_any()
            }}
        </seiten-rail>
    }
    .into_any()
}

#[component]
pub(super) fn Feature(show: Pick) -> impl IntoView {
    let local = show.library_id.is_some();
    let href = show
        .library_id
        .as_deref()
        .map(link)
        .unwrap_or_else(|| format!("https://anilist.co/anime/{}", show.id));
    let title = show.title;
    let photo = show.image.map(|src| {
        view! {
            <img
                src=src
                referrerpolicy="no-referrer"
                alt=""
                on:error=|ev| { event_target::<leptos::web_sys::HtmlElement>(&ev).set_hidden(true) }
            />
        }
    });
    view! {
        <a class="pick" href=href target=(!local).then_some("_blank") rel="noopener noreferrer">
            {if let Some((episode, at)) = show.airing {
                let time = chrono::DateTime::from_timestamp(at, 0);
                view! {
                    {photo}
                    <div class="air-meta">
                        <span class="ep">{format!("EP {episode}")}</span>
                        <time data-at=at datetime=time.map(|t| t.to_rfc3339())>
                            {time.map(|t| t.format("%a %H:%M UTC").to_string())}
                        </time>
                    </div>
                    <strong title=title.clone()>{title.clone()}</strong>
                    {local
                        .then(|| {
                            view! {
                                <span class="owned">
                                    <Icon name="library" />
                                    "In Plex"
                                </span>
                            }
                        })}
                }
                    .into_any()
            } else {
                view! {
                    <div class="cover">
                        {photo}
                        {show
                            .score
                            .map(|n| {
                                view! {
                                    <span class="rating">
                                        <Icon name="star" />
                                        {format!("{n}%")}
                                    </span>
                                }
                            })}
                    </div>
                    <strong title=title.clone()>{title.clone()}</strong>
                    <small title=show.reason.clone()>{show.reason.clone()}</small>
                }
                    .into_any()
            }}
        </a>
    }
}
