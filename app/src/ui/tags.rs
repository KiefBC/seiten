use super::discover::Feature;
use super::*;
use leptos_router::location::Url;
use std::collections::BTreeMap;

fn path(tag: &str) -> String {
    format!("/?tab=library&tag={}", Url::escape(tag))
}

#[component]
pub(super) fn Tags(tags: Vec<String>, source: String, compact: bool) -> impl IntoView {
    let count = tags.len();
    let expanded = RwSignal::new(!compact);
    view! {
        <div class="tags" class:compact=compact>
            {tags
                .into_iter()
                .enumerate()
                .map(|(i, tag)| {
                    let href = format!("{}&from={}", path(&tag), source);
                    let extra = i >= 2;
                    view! {
                        <a href=href hidden=move || extra && !expanded.get()>
                            {tag}
                        </a>
                    }
                })
                .collect_view()}
            {(count > 2 && compact)
                .then(|| {
                    view! {
                        <button
                            aria-expanded=move || expanded.get().to_string()
                            aria-label=move || {
                                if expanded.get() { "Show fewer tags" } else { "Show all tags" }
                            }
                            on:click=move |_| expanded.update(|v| *v = !*v)
                        >
                            {move || {
                                if expanded.get() {
                                    "Less".into()
                                } else {
                                    format!("+{}", count - 2)
                                }
                            }}
                        </button>
                    }
                })}
        </div>
    }
    .into_any()
}

#[component]
pub(super) fn TagPicker(shows: StoredValue<Vec<Summary>>) -> impl IntoView {
    let navigate = use_navigate();
    let mut totals = BTreeMap::new();
    shows.with_value(|shows| {
        for show in shows {
            for tag in &show.tags {
                *totals.entry(tag.clone()).or_insert(0) += 1;
            }
        }
    });
    if totals.is_empty() {
        return ().into_any();
    }
    view! {
        <label class="sort tag-picker">
            <Icon name="tag" />
            <select
                aria-label="Browse tags"
                on:change=move |ev| {
                    let value = event_target_value(&ev);
                    if !value.is_empty() {
                        navigate(&path(&value), Default::default());
                    }
                }
            >
                <option value="">"All tags"</option>
                {totals
                    .into_iter()
                    .map(|(tag, count)| {
                        view! { <option value=tag.clone()>{format!("{tag} ({count})")}</option> }
                    })
                    .collect_view()}
            </select>
        </label>
    }
    .into_any()
}

#[component]
pub(super) fn TagPage(tag: String, from: Option<String>, mut shows: Vec<Summary>) -> impl IntoView {
    shows.retain(|s| s.plex && s.tags.contains(&tag));
    let total = shows.len();
    let source = shows
        .iter()
        .position(|s| Some(&s.id) == from.as_ref())
        .map(|i| shows.remove(i));
    let heading = if source.is_some() {
        "Also in your library"
    } else {
        "In your library"
    };
    let suggestions = RwSignal::new(None::<Vec<Pick>>);
    let selected = StoredValue::new(tag.clone());
    Effect::new(move |_| {
        let tag = selected.get_value();
        spawn_local(async move {
            let items = get_suggestions(tag).await.unwrap_or_default();
            suggestions.try_set(Some(items));
        });
    });
    view! {
        <div class="hero tag-hero">
            <div class="wrap intro">
                <a href="/?tab=library">
                    <Icon name="back" />
                    "Library"
                </a>
                <h1>{tag.clone()}</h1>
                <div class="tag-context">
                    {source
                        .map(|s| {
                            view! {
                                <a href=link(&s.id)>
                                    <Icon name="tag" />
                                    {s.title}
                                </a>
                                <span>"·"</span>
                            }
                        })} <a href=path(&tag)>{format!("{total} series in your library")}</a>
                </div>
            </div>
        </div>
        <div class="wrap content topic">
            <section class="for-you tagged-picks">
                <div class="toolbar">
                    <h2>"Check these out"</h2>
                    <small>"From AniList · Outside your library"</small>
                </div>
                {move || match suggestions.get() {
                    None => {
                        view! { <p class="muted">"Looking for series with this tag…"</p> }
                            .into_any()
                    }
                    Some(items) if items.is_empty() => {
                        view! { <p class="muted">"No new suggestions available for this tag."</p> }
                            .into_any()
                    }
                    Some(items) => {
                        view! {
                            <div class="grid">
                                {items
                                    .into_iter()
                                    .map(|show| view! { <Feature show=show /> }.into_any())
                                    .collect_view()}
                            </div>
                        }
                            .into_any()
                    }
                }}
            </section>
            <section class="tag-results">
                <div class="toolbar">
                    <h2>{heading}<span class="total">{shows.len()}</span></h2>
                    <a href="/?tab=library">"View library"<Icon name="arrow" /></a>
                </div>
                {if shows.is_empty() {
                    view! {
                        <p class="muted">"No other shows in your library have this tag yet."</p>
                    }
                        .into_any()
                } else {
                    view! {
                        <div class="grid">
                            {shows
                                .into_iter()
                                .map(|show| view! { <Card show=show /> }.into_any())
                                .collect_view()}
                        </div>
                    }
                        .into_any()
                }}
            </section>
        </div>
    }
    .into_any()
}
