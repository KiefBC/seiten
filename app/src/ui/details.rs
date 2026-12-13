use super::*;

#[component]
pub(super) fn Detail(show: Summary) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let id = StoredValue::new(show.id.clone());
    let episodes = Resource::new(move || id.get_value(), get_episodes);
    let back = if show.plex {
        "/?tab=library"
    } else {
        "/?tab=guides"
    };
    let label = if show.plex { "Library" } else { "Guides" };
    let info = RwSignal::new(ShowInfo::default());
    Effect::new(move |_| {
        let key = id.get_value();
        spawn_local(async move {
            if let Ok(result) = get_show_info(key).await {
                info.try_set(result);
            }
        });
    });
    let matched = if show.plex {
        vec![show.clone()]
    } else {
        ui.data.with_untracked(|data| {
            data.shows
                .iter()
                .filter(|s| s.plex && s.slug.is_some() && s.slug == show.slug)
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    let standalone = !show.plex && matched.is_empty();
    let multiple = matched.len() > 1;
    let collection = (!matched.is_empty()).then(|| {
        view! {
            <div class="exports">
                {matched
                    .into_iter()
                    .map(|series| {
                        let key = StoredValue::new(series.id);
                        let label = if multiple {
                            format!("Create Plex collection · {}", series.title)
                        } else {
                            "Create Plex collection".to_owned()
                        };
                        view! {
                            <div class="actions">
                                <button
                                    class="primary"
                                    disabled=move || ui.busy.get() || series.canon == 0
                                    on:click=move |_| ui.collection(key.get_value())
                                >
                                    <Icon name="collection" />
                                    {label}
                                </button>
                                <small>{format!("{} canon episodes", series.canon)}</small>
                            </div>
                        }
                    })
                    .collect_view()}
            </div>
        }
        .into_any()
    });
    let guide_link = show
        .slug
        .as_ref()
        .map(|key| format!("https://www.animefillerlist.com/shows/{key}"));
    let public_art = show.guide_art;
    let poster = show.poster;
    let has_guide = show.slug.is_some();
    let hero = view! {
        <div class="hero detail">
            <div class="wrap intro">
                <a href=back>
                    <Icon name="back" />
                    {label}
                </a>
                <div class="identity">
                    <div class=art(
                        show.slug.as_deref(),
                    )>
                        {move || {
                            view! {
                                <Poster
                                    poster=poster.clone()
                                    alternate=public_art
                                        .clone()
                                        .or_else(|| info.with(|i| i.image.clone()))
                                />
                            }
                        }}
                    </div>
                    <div class="identity-copy">
                        <h1>{show.title}</h1>
                        <div class="stats">
                            {show.year.map(|year| view! { <span>{year}</span> })}
                            <span>{format!("{} episodes", show.total)}</span>
                            <span>{if show.plex { "Plex" } else { "AnimeFillerList" }}</span>
                            {move || {
                                info.with(|i| i.score)
                                    .map(|score| {
                                        view! {
                                            <span class="score">
                                                <Icon name="star" />
                                                {format!("{score}% on AniList")}
                                            </span>
                                        }
                                    })
                            }}
                        </div>
                        {collection}
                        {(!show.plex)
                            .then(move || {
                                view! {
                                    <button
                                        class="secondary refresh-guide"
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
                            })}
                    </div>
                </div>
            </div>
        </div>
    }.into_any();
    view! {
        {hero}
        <div class="wrap content">
            {standalone
                .then(|| {
                    view! {
                        <p class="guide-hint">
                            "To create a collection, open the show in your "
                            <a href="/?tab=library">"Plex library"</a>" and link this guide."
                        </p>
                    }
                })}
            {(!show.tags.is_empty())
                .then(|| view! { <Tags tags=show.tags source=id.get_value() compact=false /> })}
            <div class="show-info">
                <div class="source-links">
                    {move || {
                        info.with(|i| i.links.clone())
                            .into_iter()
                            .map(|(label, url)| {
                                view! {
                                    <a href=url target="_blank" rel="noopener noreferrer">
                                        {label}
                                        <Icon name="external" />
                                    </a>
                                }
                            })
                            .collect_view()
                    }}
                    {guide_link
                        .map(|url| {
                            view! {
                                <a href=url target="_blank" rel="noopener noreferrer">
                                    "AnimeFillerList"
                                    <Icon name="external" />
                                </a>
                            }
                        })}
                </div>
                {move || {
                    let info = info.get();
                    let meta = info
                        .studio
                        .into_iter()
                        .chain(info.genres.into_iter().filter(|_| !show.plex))
                        .collect::<Vec<_>>()
                        .join(" · ");
                    (!meta.is_empty() || info.description.is_some())
                        .then(|| {
                            view! {
                                <details class="about">
                                    <summary>
                                        {if meta.is_empty() {
                                            "About this series".to_owned()
                                        } else {
                                            meta
                                        }}
                                    </summary>
                                    {info.description.map(|text| view! { <p>{text}</p> })}
                                </details>
                            }
                        })
                }}
            </div>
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
                        .into_any()
                })}
            <Suspense fallback=|| {
                view! { <p>"Loading episodes…"</p> }
            }>
                {move || {
                    episodes
                        .get()
                        .map(|r| match r {
                            Ok(items) => {
                                view! { <EpisodeList items=items plex=show.plex /> }.into_any()
                            }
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
pub(super) fn EpisodeRow(ep: Episode, plex: bool) -> impl IntoView {
    let num = match (ep.season, ep.number, ep.absolute) {
        (Some(s), Some(n), Some(absolute)) => format!("S{s:02} E{n:02} ({absolute})"),
        (Some(s), Some(n), None) => format!("S{s:02} E{n:02}"),
        (_, Some(n), _) => format!("EP {n:02}"),
        _ => "—".to_owned(),
    };
    let row = view! {
        <span class="number">{num}</span>
        <strong>{if ep.title.is_empty() { "Untitled".into() } else { ep.title }}</strong>
        <time>{ep.airdate.map(|d| d.format("%b %-d, %Y").to_string())}</time>
        <span class="minutes">{ep.minutes.map(|n| format!("{n} min"))}</span>
        <span class=format!("kind {}", ep.kind.group().label())>
            <i />
            {ep.kind.label()}
        </span>
    };
    if !plex {
        return view! {
            <li>
                <div class="episode-row">{row}</div>
            </li>
        }
        .into_any();
    }
    let expanded = RwSignal::new(false);
    let files = StoredValue::new(ep.files);
    view! {
        <li class:expanded=move || expanded.get()>
            <button
                class="episode-row"
                aria-expanded=move || expanded.get().to_string()
                on:click=move |_| expanded.update(|v| *v = !*v)
            >
                {row}
                <Icon name="down" />
            </button>
            <Show when=move || expanded.get()>
                <div class="media-files">
                    {move || {
                        files
                            .with_value(|files| {
                                if files.is_empty() {
                                    return view! {
                                        <p>
                                            "No file details available. Sync Plex to refresh this episode."
                                        </p>
                                    }
                                        .into_any();
                                }
                                files
                                    .iter()
                                    .enumerate()
                                    .map(|(n, file)| {
                                        view! {
                                            <div class="file">
                                                <b>
                                                    {file
                                                        .name
                                                        .clone()
                                                        .unwrap_or_else(|| format!("File {}", n + 1))}
                                                </b>
                                                <dl>
                                                    {file
                                                        .details
                                                        .iter()
                                                        .cloned()
                                                        .map(|(k, v)| {
                                                            view! {
                                                                <div>
                                                                    <dt>{k}</dt>
                                                                    <dd>{v}</dd>
                                                                </div>
                                                            }
                                                        })
                                                        .collect_view()}
                                                </dl>
                                            </div>
                                        }
                                    })
                                    .collect_view()
                                    .into_any()
                            })
                    }}
                </div>
            </Show>
        </li>
    }.into_any()
}
