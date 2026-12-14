mod navigation;
use navigation::SiteHeader;
mod settings;
pub use settings::SettingsPage;
mod tags;
use tags::{TagPage, TagPicker, Tags};
mod labels;
use labels::{LabelEditor, LabelIndex, ReviewAlert};
mod details;
use details::{Detail, EpisodeRow};
mod calendar;
mod discover;
use crate::*;
use calendar::Calendar;
use discover::Discover;
use leptos::reactive::spawn_local;
use leptos_router::hooks::{use_navigate, use_query_map};

// Tiles in the bundled guides.webp sprite, in reading order.
const ART_SLUGS: [&str; 6] = [
    "naruto",
    "one-piece",
    "demon-slayer-kimetsu-no-yaiba",
    "attack-titan",
    "bleach",
    "death-note",
];

#[component]
fn Icon(name: &'static str) -> impl IntoView {
    let path = match name {
        "menu" => "M3 6h18M3 12h18M3 18h18",
        "settings" => "M4 6h3m4 0h9M4 12h9m4 0h3M4 18h3m4 0h9M11 6a2 2 0 1 1-4 0 2 2 0 0 1 4 0ZM17 12a2 2 0 1 1-4 0 2 2 0 0 1 4 0ZM11 18a2 2 0 1 1-4 0 2 2 0 0 1 4 0Z",
        "pulse" => "M2 12h5l3-8 4 16 3-8h5",
        "clock" => "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM12 7v5l3 2",
        "tag" => "M3 4v8l9 9 9-9-9-9H4a1 1 0 0 0-1 1ZM8 8h.01",
        "home" => "M3 10 12 3l9 7v10h-6v-7H9v7H3Z",
        "calendar" => "M5 5h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2ZM7 3v4m10-4v4M3 10h18M8 14h1m3 0h1m3 0h1m-9 3h1m3 0h1",
        "pause" => "M8 5v14m8-14v14",
        "play" => "M7 4v16l12-8Z",
        "external" => "M8 16 19 5M9 5h10v10",
        "star" => "m12 3 2.8 5.8 6.3.9-4.6 4.5 1.1 6.3-5.6-3-5.6 3 1.1-6.3L3 9.7l6.2-.9Z",
        "down" => "m6 9 6 6 6-6",
        "sync" => "M20 11a8 8 0 0 0-14-4L3 10m0-6v6h6m-5 3a8 8 0 0 0 14 4l3-3m0 6v-6h-6",
        "book" => "M12 6Q7 3 2 5v14q5-2 10 1 5-3 10-1V5q-5-2-10 1v14",
        "library" => "M4 4v16m4-16v16m4-15v15m3-16 5 15",
        "search" => "M16 16l5 5M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0",
        "collection" => "M3 4h7v7H3zM14 4h7v7h-7zM3 15h7v6H3zM17.5 14v8m-4-4h8",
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
    reopen_identity: RwSignal<Option<String>>,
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

    fn link_guide(self, input: String, show: String) {
        self.busy.set(true);
        spawn_local(async move {
            match link_saved_guide(input, show).await {
                Ok(text) => {
                    self.message(text, false);
                    self.reload().await;
                }
                Err(e) => self.fail(e),
            }
        });
    }

    fn link_anidb(self, id: String, slug: String, aid: i32) {
        self.busy.set(true);
        self.message("Checking the series match…".into(), false);
        spawn_local(async move {
            match link_anidb(id, slug, aid).await {
                Ok(text) => {
                    self.message(text, false);
                    self.reload().await;
                }
                Err(e) => self.fail(e),
            }
        });
    }

    fn approve(self, id: String, tokens: Vec<String>) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.message("Checking selected episodes…".into(), false);
        spawn_local(async move {
            match approve_episode_labels(id, tokens).await {
                Ok(text) => {
                    self.message(text, false);
                    self.reload().await;
                }
                Err(e) => self.fail(e),
            }
        });
    }

    fn label(self, id: String, token: String, choice: String) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.message("Checking episode evidence…".into(), false);
        spawn_local(async move {
            match set_episode_label(id, token, choice).await {
                Ok(text) => {
                    self.message(text, false);
                    self.reload().await;
                }
                Err(e) => self.fail(e),
            }
        });
    }

    fn review(self, id: String, tokens: Vec<String>, approve: bool) {
        self.busy.set(true);
        self.message("Checking episode matches…".into(), false);
        spawn_local(async move {
            match review_episodes(id, tokens, approve).await {
                Ok(text) => {
                    self.message(text, false);
                    self.reload().await;
                }
                Err(e) => self.fail(e),
            }
        });
    }

    fn season_guide(self, id: String, season: i32, input: Option<String>, first: i32) {
        self.busy.set(true);
        self.message("Checking the season guide…".into(), false);
        spawn_local(async move {
            match set_season_guide(id, season, input, first).await {
                Ok(text) => {
                    self.message(text, false);
                    self.reload().await;
                }
                Err(e) => self.fail(e),
            }
        });
    }

    fn collection(self, id: String) {
        self.busy.set(true);
        self.message("Checking episodes and collections in Plex…".into(), false);
        spawn_local(async move {
            match create_collection(id).await {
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
        job: RwSignal::new(if initial.job.running || initial.job.error {
            initial.job.clone()
        } else {
            Job::default()
        }),
        data: RwSignal::new(initial),
        setup: RwSignal::new(false),
        reopen_identity: RwSignal::new(None),
    };
    provide_context(ui);
    let query = use_query_map();
    let selected = Memo::new(move |_| query.with(|q| q.get("series")));
    let guides = Memo::new(move |_| {
        query.with(|q| q.get("tab").as_deref() == Some("guides"))
            || selected.get().is_some_and(|s| s.starts_with("guide:"))
    });
    let calendar = Memo::new(move |_| {
        selected.get().is_none() && query.with(|q| q.get("tab").as_deref() == Some("calendar"))
    });
    let home = Memo::new(move |_| {
        selected.get().is_none()
            && !guides.get()
            && !calendar.get()
            && query.with(|q| q.get("tab").as_deref() != Some("library"))
    });
    let configured = move || ui.data.with(|d| d.configured);
    let finished = move || {
        !ui.busy.get()
            && ui
                .job
                .with(|j| !j.running && !j.error && !j.message.is_empty())
    };
    Effect::new(move |_| {
        if finished() {
            if let Ok(timer) = set_timeout_with_handle(
                move || ui.job.update(|job| job.message.clear()),
                std::time::Duration::from_millis(4000),
            ) {
                on_cleanup(move || timer.clear());
            }
        }
    });
    Effect::new(move |_| {
        if ui.job.get_untracked().running {
            ui.poll();
        }
    });
    let active = Signal::derive(move || {
        if home.get() {
            "home"
        } else if guides.get() {
            "book"
        } else if calendar.get() {
            "calendar"
        } else {
            "library"
        }
    });
    view! {
        <SiteHeader active>
            <Show when=move || home.get()>
                <div class="quick-sync">
                    <SyncButton />
                </div>
            </Show>
            <button
                class="status"
                aria-label=move || if configured() { "Plex configured" } else { "Set up Plex" }
                class:ready=configured
                aria-expanded=move || ui.setup.get().to_string()
                on:click=move |_| ui.setup.update(|v| *v = !*v)
            >
                <i />
                <span>
                    {move || if configured() { "Plex configured" } else { "Set up Plex" }}
                </span>
                <Icon name="server" />
            </button>
        </SiteHeader>
        {move || (selected.get().is_none() && !guides.get() && !calendar.get()).then(|| {
            ui.data.with(|data|view!{ <ReviewAlert shows=&data.shows /> }.into_any())
        })}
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
                <a href="/settings">"View all settings"</a>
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
                                    <a href="/?tab=library">"Go to library"</a>
                                </div>
                            }
                                .into_any()
                        };
                    }
                    if home.get() {
                        return view! { <Discover shows=data.shows.clone() /> }.into_any();
                    }
                    let tab = guides.get();
                    let shows: Vec<_> = data
                        .shows
                        .iter()
                        .filter(|s| s.plex != tab)
                        .cloned()
                        .collect();
                    if calendar.get() {
                        return view! { <Calendar shows=shows /> }.into_any();
                    }
                    if !tab {
                        if let Some(tag) = query.with(|q| q.get("tag")) {
                            let from = query.with(|q| q.get("from"));
                            return view! { <TagPage tag=tag from=from shows=shows /> }.into_any();
                        }
                    }
                    view! { <Collection guides=tab shows=shows synced=data.synced.clone() /> }
                        .into_any()
                })
        }}
        <Show when=move || !ui.job.with(|j| j.message.is_empty())>
            <div
                class="notice"
                role="status"
                class:finished=finished
                class:error=move || ui.job.with(|j| j.error)
            >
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
    let total = shows.len();
    let count: usize = shows.iter().map(|s| s.total).sum();
    let eligible: usize = shows.iter().map(|s| s.eligible).sum();
    let search = RwSignal::new(String::new());
    let sort = RwSignal::new(String::from("Title"));
    let shows = StoredValue::new(shows);
    view! {
        <div class="hero">
            <div class="wrap intro">
                <h1>{if guides { "Episode guides" } else { "Anime library" }}</h1>
                {if guides {
                    view! {
                        <p>
                            "Saved guides are historical snapshots. Link one from your Plex library to use its episode labels."
                        </p>
                    }
                        .into_any()
                } else {
                    view! {
                        {if total == 0 {
                            view! {
                                <p>
                                    "Sync your anime and create filler-free collections in Plex."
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
                                        <b>{eligible}</b>
                                        " eligible"
                                    </span>
                                </div>
                            }
                                .into_any()
                        }}
                        <div class="actions">
                            <SyncButton />
                            {synced.map(|s| view! { <small>{format!("Last sync · {s}")}</small> })}
                        </div>
                    }
                        .into_any()
                }}
            </div>
        </div>
        <div class="wrap content">
            {(!guides).then(|| view!{ <section aria-label="Review center"><LabelIndex shows=shows /></section> })}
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
                                    {(!guides).then(|| view! { <TagPicker shows=shows /> })}
                                    <label class="search">
                                        <Icon name="search" />
                                        <input
                                            type="search"
                                            placeholder="Search series"
                                            aria-label="Search series"
                                            on:input=move |ev| search.set(event_target_value(&ev))
                                        />
                                    </label> <label class="sort">
                                        <Icon name="sort" />
                                        <select
                                            aria-label="Sort series"
                                            on:change=move |ev| sort.set(event_target_value(&ev))
                                        >
                                            <option value="Title">"A–Z"</option>
                                            <option value="Episodes">"Episodes"</option>
                                            <option value="Eligible">"Eligible"</option>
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
                                        "Eligible" => list.sort_by_key(|s| std::cmp::Reverse(s.eligible)),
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
        </div>
    }
}

#[component]
fn GuidePicker(input: RwSignal<String>, label: &'static str) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let saved = ui.data.with_untracked(|d| {
        d.shows
            .iter()
            .filter(|s| !s.plex)
            .filter_map(|s| Some((s.slug.clone()?, s.title.clone())))
            .collect::<Vec<_>>()
    });
    let selected = input.get_untracked();
    view! {
        <select required aria-label=label on:change=move |ev| input.set(event_target_value(&ev))>
            <option value="">"Choose a saved guide"</option>
            {saved.into_iter().map(|(slug,title)| {
                let current=slug==selected;
                view!{<option selected=current value=slug>{title}</option>}
            }).collect_view()}
        </select>
    }
}

#[component]
fn SavedGuide(show: String) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let input = RwSignal::new(String::new());
    view! {
        <form class="saved-guide" on:submit=move |ev| {
            ev.prevent_default();
            if !ui.busy.get_untracked() {
                ui.link_guide(input.get_untracked(),show.clone());
            }
        }>
            <GuidePicker input=input label="Saved guide" />
            <button class="primary" disabled=move || ui.busy.get()>
                <Icon name="plus" />"Link guide"
            </button>
        </form>
    }
}

fn art(slug: Option<&str>) -> String {
    ART_SLUGS
        .iter()
        .position(|key| Some(*key) == slug)
        .map_or("cover fallback".into(), |i| format!("cover art art{i}"))
}

#[component]
fn Card(show: Summary) -> impl IntoView {
    let initial = show.title.chars().next().unwrap_or('?');
    let fallback = art(show.slug.as_deref());
    let poster = show.poster;
    view! {
        <div class="series-card">
            <a class="card" href=link(&show.id)>
                <div class=fallback
                    .clone()>
                    {fallback
                        .ends_with("fallback")
                        .then(|| view! { <span class="letter">{initial}</span> })}
                    <Poster poster=poster alternate=None />
                    {show.year.map(|year| view! { <span class="corner">{year}</span> })}
                </div>
                <strong>{show.title}</strong>
                <small>
                    {format!("{} eps", show.total)}" · "
                    <span class:canon=(show.eligible
                        > 0)>
                        {if show.pending_labels>0 {
                            format!("{} to review",show.pending_labels)
                        } else if show.slug.is_none() && show.eligible == 0 {
                            "No eligible episodes".into()
                        } else {
                            format!("{} eligible", show.eligible)
                        }}
                    </span>
                </small>
            </a>
            {(!show.tags.is_empty())
                .then(|| view! { <Tags tags=show.tags source=show.id compact=true /> })}
        </div>
    }
    .into_any()
}

#[component]
fn Poster(poster: Option<String>, alternate: Option<String>) -> impl IntoView {
    let mut images = poster
        .into_iter()
        .chain(alternate)
        .collect::<Vec<_>>()
        .into_iter();
    let src = RwSignal::new(images.next());
    let fallback = StoredValue::new(images.next());
    view! {
        {move || {
            src.get()
                .map(|url| {
                    view! {
                        <img
                            loading="lazy"
                            referrerpolicy="no-referrer"
                            src=url
                            alt=""
                            on:error=move |_| {
                                src.set(fallback.try_update_value(Option::take).flatten())
                            }
                        />
                    }
                })
        }}
    }
}

#[component]
fn SyncButton() -> impl IntoView {
    let ui = expect_context::<Controls>();
    view! {
        <button
            class="primary"
            aria-label=move || if ui.job.with(|j| j.running) { "Syncing…" } else { "Sync Plex" }
            disabled=move || ui.busy.get()
            on:click=move |_| ui.sync()
        >
            <span class:spinning=move || ui.job.with(|j| j.running)>
                <Icon name="sync" />
            </span>
            <span class="sync-label">
                {move || if ui.job.with(|j| j.running) { "Syncing…" } else { "Sync Plex" }}
            </span>
        </button>
    }
}

#[component]
fn EpisodeList(items: Vec<Episode>, plex: bool, id: StoredValue<String>) -> impl IntoView {
    use EpisodeType::*;
    let unknown = items
        .iter()
        .filter(|e| e.season.is_some_and(|s| s > 0) && e.kind == Unknown)
        .count();
    let identified = items
        .iter()
        .filter(|e| e.season.is_some_and(|s| s > 0) && e.plex_identified && e.kind == Unknown)
        .count();
    let hints = items.iter().filter(|e| e.anidb_hint.is_some()).count();
    #[derive(Clone, Copy, PartialEq)]
    enum Filter {
        All,
        Collection,
        Pending,
        Accepted,
        Dismissed,
        Proposals,
        Alternate,
        Differences,
        Manual,
        Kind(EpisodeType),
    }
    impl Filter {
        fn includes(self, e: &Episode) -> bool {
            match self {
                Self::All => true,
                Self::Alternate => e
                    .label_review
                    .as_ref()
                    .is_some_and(LabelReview::alternate_pending),
                Self::Differences => e.label_review.as_ref().is_some_and(|r| {
                    !r.dismissed && r.preview.as_ref().is_some_and(|p| p.discrepancy)
                }),
                Self::Accepted => e
                    .label_review
                    .as_ref()
                    .is_some_and(|r| r.accepted.is_some()),
                Self::Dismissed => e.label_review.as_ref().is_some_and(|r| r.dismissed),
                Self::Proposals => e.label_review.as_ref().is_some_and(|r| {
                    !r.dismissed && r.preview.as_ref().is_some_and(|p| p.addition)
                }),
                Self::Pending => e.label_review.as_ref().is_some_and(LabelReview::pending),
                Self::Manual => e
                    .label_review
                    .as_ref()
                    .is_some_and(|r| r.manual.is_some() && !r.stale),
                Self::Collection => e.kind.collection_eligible(e.season),
                Self::Kind(kind) => kind == e.kind.group(),
            }
        }
    }
    use Filter::*;
    let pending = items.iter().filter(|e| Pending.includes(e)).count();
    let edited = items.iter().any(|e| Manual.includes(e));
    let query = use_query_map();
    let mode = query.with_untracked(|q| q.get("labels"));
    let proposals = items.iter().any(|e| Proposals.includes(e));
    let alternate = items.iter().any(|e| Alternate.includes(e));
    let differences = items.iter().any(|e| Differences.includes(e));
    let accepted = items.iter().any(|e| Accepted.includes(e));
    let dismissed = items.iter().any(|e| Dismissed.includes(e));
    let initial = if mode.as_deref() == Some("accepted") && accepted {
        Accepted
    } else if mode.as_deref() == Some("dismissed") && dismissed {
        Dismissed
    } else if mode.as_deref() == Some("alternate") && alternate {
        Alternate
    } else if mode.as_deref() == Some("differences") && differences {
        Differences
    } else if mode.as_deref() == Some("proposals") && proposals {
        Proposals
    } else if mode.as_deref() == Some("manual") && edited {
        Manual
    } else if mode.as_deref() == Some("unknown") && unknown > 0 {
        Kind(Unknown)
    } else if pending > 0 {
        Pending
    } else if items.iter().any(|e| Collection.includes(e)) {
        Collection
    } else {
        All
    };
    let filter = RwSignal::new(initial);
    let mut filters = vec![
        All,
        Collection,
        Kind(Canon),
        Kind(Mixed),
        Kind(Filler),
        Kind(Unknown),
    ];
    if pending > 0 {
        filters.push(Pending);
    }
    if alternate {
        filters.push(Alternate);
    }
    if differences {
        filters.push(Differences);
    }
    if accepted {
        filters.push(Accepted);
    }
    if dismissed {
        filters.push(Dismissed);
    }
    if proposals {
        filters.push(Proposals);
    }
    if edited {
        filters.push(Manual);
    }
    let counts = filters
        .iter()
        .map(|kind| items.iter().filter(|e| kind.includes(e)).count())
        .collect::<Vec<_>>();
    // Plex supplies season and episode order. Reverse only this view's copy.
    let mut items = items;
    if plex {
        items.reverse();
    }
    let options: Vec<_> = items
        .iter()
        .filter_map(|e| {
            let r = e.label_review.as_ref()?;
            let proposal = r.preview.as_ref()?;
            if !proposal.addition || !r.can_accept() {
                return None;
            }
            Some((
                r.token.clone()?,
                format!(
                    "S{:02} E{:02} · {} → {}",
                    e.season?,
                    e.number?,
                    e.title,
                    proposal.proposed?.label()
                ),
            ))
        })
        .collect();
    let items = StoredValue::new(items);
    view! {
        {(pending>0).then(||view!{
            <p class="review-heading">"Review requested · Check the sources and choose a label below. Unresolved episodes stay out of collections."</p>
        })}
        {(plex && unknown>0).then(||{
            let label=if unknown==1 {"1 regular episode has".to_string()}else{format!("{unknown} regular episodes have")};
            view!{<p class="guide-hint classification-note">
                {format!("{label} unknown filler status. These episodes are excluded from collections.")}
                {(identified>0).then(||format!(" Identified through Plex ({identified})."))}
                {(hints>0).then(||format!(" Expand an episode to check possible AniDB matches ({hints})."))}
            </p>}
        })}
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
                                {if let Kind(k) = kind { Some(view! { <i class=k.label() /> }) } else { None }}
                                {match kind { All => "All", Collection => "Collection", Pending => "Needs review", Accepted => "Accepted evidence", Dismissed => "Dismissed reviews", Proposals => "Explicit additions", Alternate => "Alternate orders", Differences => "Provider differences", Manual => "Your labels", Kind(k) => k.label() }}
                                <span>{count}</span>
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
        </div>
        {(!options.is_empty()).then(||view!{
            <div hidden=move ||filter.get()!=Proposals><labels::BatchApproval options=options id=id /></div>
        })}
        <ol>
            {move || {
                let selected = filter.get();
                items
                    .with_value(|all| {
                        let rows = all
                            .iter()
                            .filter(|e| selected.includes(e))
                            .map(|ep| view! { <EpisodeRow ep=ep.clone() plex=plex id=id /> })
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
