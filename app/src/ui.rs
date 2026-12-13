use crate::*;
use leptos::reactive::spawn_local;
use leptos_router::hooks::{use_navigate, use_query_map};

const GUIDES: [(&str, &str); 6] = [
    ("naruto", "Naruto"),
    ("one-piece", "One Piece"),
    ("demon-slayer-kimetsu-no-yaiba", "Demon Slayer"),
    ("attack-titan", "Attack on Titan"),
    ("bleach", "Bleach"),
    ("death-note", "Death Note"),
];

#[component]
fn Icon(name: &'static str) -> impl IntoView {
    let path = match name {
        "sync" => "M20 11a8 8 0 0 0-14-4L3 10m0-6v6h6m-5 3a8 8 0 0 0 14 4l3-3m0 6v-6h-6",
        "book" => "M12 6Q7 3 2 5v14q5-2 10 1 5-3 10-1V5q-5-2-10 1v14",
        "library" => "M4 4v16m4-16v16m4-15v15m3-16 5 15",
        "search" => "M16 16l5 5M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0",
        "playlist" => "M3 5h13M3 10h13M3 15h6m8-1v8m-4-4h8",
        "back" => "M20 12H4m7-7-7 7 7 7",
        "arrow" => "M4 12h16m-7-7 7 7-7 7",
        "close" => "M6 6l12 12M6 18 18 6",
        "check" => "M4 12l5 5L20 6",
        "server" => "M4 3h16a1 1 0 0 1 1 1v5H3V4a1 1 0 0 1 1-1Zm-1 11h18v6H3Zm4-8h.2M7 17h.2",
        "sort" => "M4 6h12M4 11h8M4 16h4m10-6v10m-3-3 3 3 3-3",
        _ => "M12 5v14M5 12h14",
    };
    view! {
        <svg
            aria-hidden="true"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="1.85"
            stroke-linecap="round"
            stroke-linejoin="round"
        >
            <path d=path />
        </svg>
    }
    .into_any()
}

#[derive(Clone, Copy)]
struct Controls {
    data: RwSignal<Library>,
    busy: RwSignal<bool>,
    job: RwSignal<Job>,
    setup: RwSignal<bool>,
}

impl Controls {
    fn message(self, message: String, error: bool) {
        self.job.set(Job {
            running: false,
            message,
            error,
        });
    }

    fn fail(self, err: ServerFnError) {
        self.busy.set(false);
        let message = match err {
            ServerFnError::ServerError(s) => s,
            _ => "Could not reach Seiten. Refresh and try again.".into(),
        };
        self.message(message, true);
    }

    async fn reload(self) {
        match get_library().await {
            Ok(data) => self.data.set(data),
            Err(err) => self.fail(err),
        }
        self.busy.set(false);
    }

    fn poll(self) {
        set_timeout(
            move || {
                spawn_local(async move {
                    if self.job.is_disposed() {
                        return;
                    }
                    match sync_status().await {
                        Ok(job) => {
                            let more = job.running;
                            self.job.set(job);
                            if more {
                                self.poll();
                            } else {
                                self.reload().await;
                            }
                        }
                        Err(e) => self.fail(e),
                    }
                })
            },
            std::time::Duration::from_millis(1000),
        );
    }

    fn sync(self) {
        if !self.data.with_untracked(|data| data.configured) {
            self.setup.set(true);
            return;
        }
        self.busy.set(true);
        spawn_local(async move {
            match sync_plex().await {
                Ok(job) => {
                    self.job.set(job);
                    self.poll();
                }
                Err(e) => self.fail(e),
            }
        });
    }

    fn import(self, input: String, show: Option<String>) {
        let navigate = use_navigate();
        self.busy.set(true);
        self.message("Loading the episode guide…".into(), false);
        spawn_local(async move {
            match import_guide(input.clone(), show.clone()).await {
                Ok(text) => {
                    self.message(text, false);
                    self.reload().await;
                    if show.is_none() {
                        let slug = input
                            .trim()
                            .trim_end_matches('/')
                            .rsplit('/')
                            .next()
                            .unwrap_or_default();
                        navigate(&link(&format!("guide:{slug}")), Default::default());
                    }
                }
                Err(e) => self.fail(e),
            }
        });
    }

    fn playlist(self, id: String) {
        self.busy.set(true);
        self.message("Checking episodes in Plex…".into(), false);
        spawn_local(async move {
            match create_playlist(id).await {
                Ok(text) => {
                    self.message(text, false);
                    self.busy.set(false);
                }
                Err(e) => self.fail(e),
            }
        });
    }
}

fn link(id: &str) -> String {
    format!("/?series={}", id.replace('%', "%25"))
}

#[component]
pub fn HomePage() -> impl IntoView {
    let library = Resource::new(|| (), |_| get_library());
    view! {
        <Suspense fallback=|| {
            view! { <p class="loading">"Loading library…"</p> }
        }>
            {move || {
                library
                    .get()
                    .map(|result| match result {
                        Ok(data) => view! { <Dashboard initial=data /> }.into_any(),
                        Err(_) => {
                            view! {
                                <p role="alert" class="loading">
                                    "Couldn’t open the library. Check the database and reload."
                                </p>
                            }
                                .into_any()
                        }
                    })
            }}
        </Suspense>
    }
}

#[component]
fn Dashboard(initial: Library) -> impl IntoView {
    let ui = Controls {
        busy: RwSignal::new(initial.job.running),
        job: RwSignal::new(initial.job.clone()),
        data: RwSignal::new(initial),
        setup: RwSignal::new(false),
    };
    provide_context(ui);
    let query = use_query_map();
    let selected = Memo::new(move |_| query.with(|q| q.get("series")));
    let guides = Memo::new(move |_| {
        query.with(|q| q.get("tab").as_deref() == Some("guides"))
            || selected.get().is_some_and(|s| s.starts_with("guide:"))
    });
    let configured = move || ui.data.with(|d| d.configured);
    Effect::new(move |_| {
        if ui.job.get_untracked().running {
            ui.poll();
        }
    });
    view! {
        <header>
            <div class="wrap bar">
                <a class="brand" href="/">
                    <img alt="" src="/seiten.svg" />
                    "Seiten"
                </a>
                <nav aria-label="Main">
                    <a class:active=move || !guides.get() href="/">
                        <Icon name="library" />
                        "Library"
                    </a>
                    <a class:active=move || guides.get() href="/?tab=guides">
                        <Icon name="book" />
                        "Guides"
                    </a>
                </nav>
                <button
                    class="status"
                    class:ready=configured
                    aria-expanded=move || ui.setup.get().to_string()
                    on:click=move |_| ui.setup.update(|v| *v = !*v)
                >
                    <i />
                    {move || if configured() { "Plex configured" } else { "Set up Plex" }}
                    <Icon name="server" />
                </button>
            </div>
        </header>
        <Show when=move || ui.setup.get()>
            <div class="setup wrap">
                <button
                    class="plain dismiss"
                    aria-label="Close setup"
                    on:click=move |_| ui.setup.set(false)
                >
                    <Icon name="close" />
                </button>
                <h2>"Connect Plex"</h2>
                <p>
                    "Set these values in the server’s .env file and restart Seiten. Use your server address and a token with library access."
                </p>
                <pre>
                    "PLEX_URL=http://your-server:32400\nPLEX_TOKEN=your-token\nPLEX_LIBRARIES=Anime"
                </pre>
                <p>
                    "The library setting is optional. Enter TV library names or IDs separated by commas to import every show in those libraries."
                </p>
            </div>
        </Show>
        {move || {
            let id = selected.get();
            ui.data
                .with(|data| {
                    if let Some(id) = id {
                        return if let Some(show) = data.shows.iter().find(|s| s.id == id) {
                            view! { <Detail show=show.clone() /> }.into_any()
                        } else {
                            view! {
                                <div class="wrap section">
                                    <h2>"Series unavailable"</h2>
                                    <a href="/">"Go to library"</a>
                                </div>
                            }
                                .into_any()
                        };
                    }
                    let tab = guides.get();
                    let shows: Vec<_> = data
                        .shows
                        .iter()
                        .filter(|s| s.plex != tab)
                        .cloned()
                        .collect();
                    view! { <Collection guides=tab shows=shows synced=data.synced.clone() /> }
                        .into_any()
                })
        }}
        <Show when=move || !ui.job.with(|j| j.message.is_empty())>
            <div class="notice" role="status" class:error=move || ui.job.with(|j| j.error)>
                <span class:spinning=move || {
                    ui.busy.get()
                }>
                    {move || {
                        if ui.busy.get() {
                            view! { <Icon name="sync" /> }.into_any()
                        } else if ui.job.with(|j| j.error) {
                            "!".into_any()
                        } else {
                            view! { <Icon name="check" /> }.into_any()
                        }
                    }}
                </span>
                {move || ui.job.with(|j| j.message.clone())}
                <button
                    class="plain"
                    aria-label="Dismiss"
                    on:click=move |_| ui.job.update(|j| j.message.clear())
                >
                    <Icon name="close" />
                </button>
            </div>
        </Show>
    }
}

#[component]
fn Collection(guides: bool, shows: Vec<Summary>, synced: Option<String>) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let total = shows.len();
    let count: usize = shows.iter().map(|s| s.total).sum();
    let canon: usize = shows.iter().map(|s| s.canon).sum();
    let search = RwSignal::new(String::new());
    let sort = RwSignal::new(String::from("Title"));
    let shows = StoredValue::new(shows);
    view! {
        <div class="hero">
            <div class="wrap intro">
                <h1>{if guides { "Episode guides" } else { "Anime library" }}</h1>
                {if guides {
                    view! {
                        <p>"Save a guide from AnimeFillerList to browse episodes without Plex."</p>
                        <Import />
                    }
                        .into_any()
                } else {
                    view! {
                        {if total == 0 {
                            view! {
                                <p>
                                    "Sync your anime from Plex and turn canon episodes into filler-free playlists."
                                </p>
                            }
                                .into_any()
                        } else {
                            view! {
                                <div class="stats">
                                    <span>
                                        <b>{total}</b>
                                        " series"
                                    </span>
                                    <span>
                                        <b>{count}</b>
                                        " episodes"
                                    </span>
                                    <span>
                                        <b>{canon}</b>
                                        " canon"
                                    </span>
                                </div>
                            }
                                .into_any()
                        }}
                        <div class="actions">
                            <button
                                class="primary"
                                disabled=move || ui.busy.get()
                                on:click=move |_| ui.sync()
                            >
                                <span class:spinning=move || ui.job.with(|j| j.running)>
                                    <Icon name="sync" />
                                </span>
                                {move || {
                                    if ui.job.with(|j| j.running) {
                                        "Syncing…"
                                    } else {
                                        "Sync Plex"
                                    }
                                }}
                            </button>
                            {synced.map(|s| view! { <small>{format!("Last sync · {s}")}</small> })}
                        </div>
                    }
                        .into_any()
                }}
            </div>
        </div>
        <div class="wrap content">
            {(total > 0)
                .then(move || {
                    view! {
                        <section>
                            <div class="toolbar">
                                <h2>
                                    {if guides { "Saved guides" } else { "Your series" }}
                                    <span class="total">{total}</span>
                                </h2>
                                <div class="tools">
                                    <label class="search">
                                        <Icon name="search" />
                                        <input
                                            type="search"
                                            placeholder="Search series"
                                            aria-label="Search series"
                                            on:input=move |ev| search.set(event_target_value(&ev))
                                        />
                                    </label>
                                    <label class="sort">
                                        <Icon name="sort" />
                                        <select
                                            aria-label="Sort series"
                                            on:change=move |ev| sort.set(event_target_value(&ev))
                                        >
                                            <option value="Title">"A–Z"</option>
                                            <option value="Episodes">"Episodes"</option>
                                            <option value="Canon">"Canon"</option>
                                            <option value="Year">"Year"</option>
                                        </select>
                                    </label>
                                </div>
                            </div>
                            <div class="grid">
                                {move || {
                                    let q = search.get().trim().to_lowercase();
                                    let mut list: Vec<_> = shows
                                        .with_value(|shows| {
                                            shows
                                                .iter()
                                                .filter(|s| s.title.to_lowercase().contains(&q))
                                                .cloned()
                                                .collect()
                                        });
                                    match sort.get().as_str() {
                                        "Episodes" => {
                                            list.sort_by_key(|s| std::cmp::Reverse(s.total))
                                        }
                                        "Canon" => list.sort_by_key(|s| std::cmp::Reverse(s.canon)),
                                        "Year" => list.sort_by_key(|s| std::cmp::Reverse(s.year)),
                                        _ => {}
                                    }
                                    if list.is_empty() {
                                        return view! {
                                            <p class="empty">"No series match your search."</p>
                                        }
                                            .into_any();
                                    }
                                    list.into_iter()
                                        .map(|s| view! { <Card show=s /> })
                                        .collect_view()
                                        .into_any()
                                }}
                            </div>
                        </section>
                    }
                        .into_any()
                })}
            {(guides || total == 0).then(move || view! { <Featured guides=guides /> }.into_any())}
        </div>
    }
}

#[component]
fn Import(#[prop(optional)] show: Option<String>) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let input = RwSignal::new(String::new());
    let linking = show.is_some();
    let saved = ui.data.with_untracked(|d| {
        d.shows
            .iter()
            .filter(|s| !s.plex)
            .cloned()
            .collect::<Vec<_>>()
    });
    view! {
        <form on:submit=move |ev| {
            ev.prevent_default();
            if !ui.busy.get_untracked() {
                ui.import(input.get_untracked(), show.clone());
            }
        }>
            <input
                required
                maxlength="300"
                aria-label="AnimeFillerList show URL or slug"
                placeholder=if linking {
                    "Saved guide or show URL"
                } else {
                    "AnimeFillerList URL or slug"
                }
                list=linking.then_some("saved-guides")
                on:input=move |ev| input.set(event_target_value(&ev))
            />
            {linking
                .then(|| {
                    view! {
                        <datalist id="saved-guides">
                            {saved
                                .into_iter()
                                .map(|s| view! { <option value=s.slug>{s.title}</option> })
                                .collect_view()}
                        </datalist>
                    }
                })}
            <button class="primary" disabled=move || ui.busy.get()>
                <Icon name="plus" />
                {if linking { "Link guide" } else { "Save guide" }}
            </button>
        </form>
    }
}

fn art(slug: Option<&str>) -> String {
    GUIDES
        .iter()
        .position(|(key, _)| Some(*key) == slug)
        .map_or("cover fallback".into(), |i| format!("cover art art{i}"))
}

#[component]
fn Featured(guides: bool) -> impl IntoView {
    let ui = expect_context::<Controls>();
    view! {
        <section>
            <div class="toolbar">
                <h2>"Popular guides"</h2>
                {(!guides)
                    .then(|| {
                        view! { <a href="/?tab=guides">"Add a guide"<Icon name="arrow" /></a> }
                    })}
            </div>
            <div class="grid featured">
                {GUIDES
                    .into_iter()
                    .map(|(slug, name)| {
                        let id = format!("guide:{slug}");
                        let saved = ui.data.with_untracked(|d| d.shows.iter().any(|s| s.id == id));
                        let cover = view! {
                            <div class=art(Some(slug))>
                                <span class="corner">
                                    <Icon name=if saved { "book" } else { "plus" } />
                                </span>
                            </div>
                            <strong>{name}</strong>
                        };
                        if saved {
                            view! {
                                <a class="card" href=link(&id)>
                                    {cover}
                                </a>
                            }
                                .into_any()
                        } else {
                            view! {
                                <button
                                    class="card"
                                    disabled=move || ui.busy.get()
                                    aria-label=format!("Save {name} guide")
                                    on:click=move |_| ui.import(slug.into(), None)
                                >
                                    {cover}
                                </button>
                            }
                                .into_any()
                        }
                    })
                    .collect_view()}
            </div>
        </section>
    }
}

#[component]
fn Card(show: Summary) -> impl IntoView {
    let initial = show.title.chars().next().unwrap_or('?');
    let fallback = art(show.slug.as_deref());
    let poster = show.poster.then(|| format!("/posters/{}", show.id));
    let failed = RwSignal::new(false);
    view! {
        <a class="card" href=link(&show.id)>
            <div class=fallback
                .clone()>
                {fallback
                    .ends_with("fallback")
                    .then(|| view! { <span class="letter">{initial}</span> })}
                {poster
                    .map(|src| {
                        view! {
                            <img
                                loading="lazy"
                                hidden=move || failed.get()
                                on:error=move |_| failed.set(true)
                                src=src
                                alt=""
                            />
                        }
                    })} {show.year.map(|year| view! { <span class="corner">{year}</span> })}
            </div>
            <strong>{show.title}</strong>
            <small>
                {format!("{} eps", show.total)}" · "
                <span class:canon=(show.canon
                    > 0)>
                    {if show.slug.is_none() {
                        "Unmatched".into()
                    } else {
                        format!("{} canon", show.canon)
                    }}
                </span>
            </small>
        </a>
    }
}

#[component]
fn Detail(show: Summary) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let id = StoredValue::new(show.id.clone());
    let episodes = Resource::new(move || id.get_value(), get_episodes);
    let back = if show.plex { "/" } else { "/?tab=guides" };
    let has_guide = show.slug.is_some();
    let label = if show.plex { "Library" } else { "Guides" };
    view! {
        <div class="hero detail">
            <div class="wrap intro">
                <a href=back>
                    <Icon name="back" />
                    {label}
                </a>
                <h1>{show.title}</h1>
                <div class="stats">
                    {show.year.map(|year| view! { <span>{year}</span> })}
                    <span>{format!("{} episodes", show.total)}</span>
                    <span>{if show.plex { "Plex" } else { "AnimeFillerList" }}</span>
                </div>
                {if show.plex {
                    view! {
                        <div class="actions">
                            <button
                                class="primary"
                                disabled=move || ui.busy.get() || show.canon == 0
                                on:click=move |_| ui.playlist(id.get_value())
                            >
                                <Icon name="playlist" />
                                "Create Plex playlist"
                            </button>
                            <small>{format!("{} canon episodes", show.canon)}</small>
                        </div>
                    }
                        .into_any()
                } else {
                    view! {
                        <button
                            class="secondary"
                            disabled=move || ui.busy.get()
                            on:click=move |_| {
                                ui.import(
                                    id.get_value().trim_start_matches("guide:").to_owned(),
                                    None,
                                )
                            }
                        >
                            <Icon name="sync" />
                            "Refresh guide"
                        </button>
                    }
                        .into_any()
                }}
            </div>
        </div>
        <div class="wrap content">
            {show
                .plex
                .then(move || {
                    view! {
                        <details open=!has_guide>
                            <summary>
                                {if let Some(key) = show.slug {
                                    format!("Matched guide · {key}")
                                } else {
                                    "No matching guide · Link one manually".to_owned()
                                }}
                            </summary>
                            <p>
                                "Choose a saved guide or enter an AnimeFillerList URL. Seiten will keep this match on future syncs."
                            </p>
                            <Import show=show.id />
                        </details>
                    }
                })}
            <Suspense fallback=|| {
                view! { <p>"Loading episodes…"</p> }
            }>
                {move || {
                    episodes
                        .get()
                        .map(|r| match r {
                            Ok(items) => view! { <EpisodeList items=items /> }.into_any(),
                            Err(_) => {
                                view! {
                                    <p role="alert">
                                        "Couldn’t load episodes. Refresh to try again."
                                    </p>
                                }
                                    .into_any()
                            }
                        })
                }}
            </Suspense>
        </div>
    }
}

#[component]
fn EpisodeList(items: Vec<Episode>) -> impl IntoView {
    use EpisodeType::*;
    let initial = items
        .iter()
        .any(|e| e.kind.group() == Canon)
        .then_some(Canon);
    let filter = RwSignal::new(initial);
    let filters = [None, Some(Canon), Some(Mixed), Some(Filler), Some(Unknown)];
    let counts = filters.map(|kind| {
        items
            .iter()
            .filter(|e| kind.is_none_or(|k| k == e.kind.group()))
            .count()
    });
    let items = StoredValue::new(items);
    view! {
        <div class="toolbar episodes">
            <h2>"Episodes"</h2>
            <div class="filters" role="group" aria-label="Episode type">
                {filters
                    .into_iter()
                    .zip(counts)
                    .map(|(kind, count)| {
                        view! {
                            <button
                                aria-pressed=move || (filter.get() == kind).to_string()
                                on:click=move |_| filter.set(kind)
                            >
                                {kind.map(|k| view! { <i class=k.label() /> })}
                                {kind.map_or("All", EpisodeType::label)}
                                <span>{count}</span>
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
        </div>
        <ol>
            {move || {
                let selected = filter.get();
                items
                    .with_value(|all| {
                        let rows = all
                            .iter()
                            .filter(|e| selected.is_none_or(|k| e.kind.group() == k))
                            .map(|ep| {
                                let num = match (ep.season, ep.number) {
                                    (Some(s), Some(n)) => format!("S{s:02} E{n:02}"),
                                    (_, Some(n)) => format!("EP {n:02}"),
                                    _ => "—".to_owned(),
                                };
                                view! {
                                    <li>
                                        <span class="number">{num}</span>
                                        <strong>
                                            {if ep.title.is_empty() {
                                                "Untitled".into()
                                            } else {
                                                ep.title.clone()
                                            }}
                                        </strong>
                                        <time>
                                            {ep.airdate.map(|d| d.format("%b %-d, %Y").to_string())}
                                        </time>
                                        <span class="minutes">
                                            {ep.minutes.map(|n| format!("{n} min"))}
                                        </span>
                                        <span class=format!("kind {}", ep.kind.group().label())>
                                            <i />
                                            {ep.kind.label()}
                                        </span>
                                    </li>
                                }
                            })
                            .collect::<Vec<_>>();
                        if rows.is_empty() {
                            view! { <li class="empty">"No episodes in this view."</li> }.into_any()
                        } else {
                            rows.into_any()
                        }
                    })
            }}
        </ol>
    }
}
