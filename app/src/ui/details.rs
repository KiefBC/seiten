use super::*;

#[component]
pub(super) fn Detail(show: Summary) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let id = StoredValue::new(show.id.clone());
    let provider_link = show.anidb_link.zip(show.slug.clone());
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
                .filter(|s| {
                    s.plex
                        && s.slug.is_some()
                        && (s.slug == show.slug
                            || s.season_guides
                                .iter()
                                .any(|g| Some(&g.slug) == show.slug.as_ref()))
                })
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
                                    disabled=move || ui.busy.get() || series.eligible == 0
                                    on:click=move |_| ui.collection(key.get_value())
                                >
                                    <Icon name="collection" />
                                    {label}
                                </button>
                                <small>{if series.season_guides.is_empty(){
                                    format!("{} eligible episodes", series.eligible)
                                }else{format!("{} eligible episodes across all guides",series.eligible)}}<br/>"Canon, Anime canon and Mixed · no specials"</small>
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
    let saved_guides = ui.data.with_untracked(|d| d.shows.iter().any(|s| !s.plex));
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
                                    alternate=info.with(|i| i.image.clone())
                                />
                            }
                        }}
                    </div>
                    <div class="identity-copy">
                        <h1>{show.title}</h1>
                        <div class="stats">
                            {show.year.map(|year| view! { <span>{year}</span> })}
                            <span>{format!("{} episodes", show.total)}</span>
                            <span>{if show.plex { "Plex" } else { "Historical guide" }}</span>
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
                    </div>
                </div>
            </div>
        </div>
    }
    .into_any();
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
                                    "Historical source · AnimeFillerList"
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
            {show.plex.then(||view!{ <ProviderIdentity id=id /> })}
            {(show.plex && saved_guides)
                .then(move || {
                    view! {
                        <details open=!has_guide && show.eligible == 0 && show.pending_labels == 0 && show.manual_labels == 0>
                            <summary>
                                {if let Some(key) = show.slug {
                                    format!("Matched guide · {key}")
                                } else {
                                    if show.manual_labels > 0 {
                                        "Using local labels · Link a saved guide".to_owned()
                                    } else if show.eligible > 0 {
                                        "Historical episode labels · Change guide".to_owned()
                                    } else {
                                        "Link a saved guide".to_owned()
                                    }
                                }}
                            </summary>
                            <p>
                                "Saved guides retain their historical labels. Seiten will keep your selection on future syncs."
                            </p>
                            <SavedGuide show=show.id />
                        </details>
                    }
                        .into_any()
                })}
            {provider_link.map(|((aid,tv),slug)|view!{
                <details class="guide-hint" open>
                    <summary>"Suggested AniDB series"</summary>
                    <p>
                        "TVDB "{tv}" maps the premiere to this series. Check the "
                        <a href=format!("https://anidb.net/anime/{aid}") target="_blank" rel="noopener noreferrer">"AniDB entry"</a>
                        " before linking this guide. Episode reviews stay separate."
                    </p>
                    <button class="secondary" disabled=move || ui.busy.get()
                        on:click=move |_|ui.link_anidb(id.get_value(),slug.clone(),aid)>
                        {format!("Link AniDB {aid}")}
                    </button>
                </details>
            })}
            {(!show.reviews.is_empty()).then(move || view! {
                <EpisodeReviews id=id reviews=show.reviews />
            })}
            {(show.plex && has_guide).then(move || view!{
                {show.episode_order.map(|order|view!{
                    <p class="guide-hint">{order}" · Based on episode metadata. The video cut is unverified."</p>
                })}
                <SeasonGuides id=id guides=show.season_guides suggestion=show.suggestion />
            })}
            <Suspense fallback=|| {
                view! { <p>"Loading episodes…"</p> }
            }>
                {move || {
                    episodes
                        .get()
                        .map(|r| match r {
                            Ok(items) => {
                                view! { <EpisodeList items=items plex=show.plex id=id /> }.into_any()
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
pub(super) fn EpisodeRow(ep: Episode, plex: bool, id: StoredValue<String>) -> impl IntoView {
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
    let expanded = RwSignal::new(ep.label_review.as_ref().is_some_and(LabelReview::pending));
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
                    {ep.label_review.clone().map(|review|view!{ <LabelEditor review=review id=id /> }.into_any())}
                    {(ep.season.is_some_and(|s|s>0) && ep.label_review.is_none() && ep.kind==EpisodeType::Unknown).then(||view!{
                        <p>"Confirm the episode identity before assigning a label. Check the Plex match or link an episode guide, then sync."</p>
                    })}
                    {(ep.season==Some(0)).then(|| view!{
                        <p>"Special · excluded from collections"</p>
                    })}
                    {(ep.season!=Some(0) && ep.kind==EpisodeType::Unknown).then(|| view!{
                        <p>"Filler status unknown · excluded from collections"</p>
                    })}
                    {ep.classification_source.clone().map(|url|view!{
                        <p>"Historical label · "<a href=url target="_blank" rel="noreferrer noopener">"Classification source ↗"</a></p>
                    })}
                    {ep.label_review.as_ref().is_some_and(|r|r.file_title_identified).then(||view!{
                        <p>"Historical filename review matched the series, season, episode and title. File contents unverified."</p>
                    })}
                    {ep.plex_identified.then(||view!{
                        <p>"Plex supplied a unique TVDB episode ID."</p>
                    })}
                    {ep.anidb_hint.map(|(aid,n)|view!{
                        <p>{format!("Possible AniDB match · series {aid}, episode {n} · unconfirmed")}</p>
                    })}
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

#[component]
fn SeasonGuides(
    id: StoredValue<String>,
    guides: Vec<SeasonGuide>,
    suggestion: Option<(i32, String)>,
) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let season = RwSignal::new(
        suggestion
            .as_ref()
            .map(|(n, _)| n.to_string())
            .unwrap_or_default(),
    );
    let input = RwSignal::new(suggestion.map(|(_, s)| s).unwrap_or_default());
    let first = RwSignal::new("1".to_string());
    view! {
        <details class="season-guides">
            <summary>"Season guides"{guides.iter().map(|g|format!(" · S{:02} {}",g.season,g.title)).collect::<String>()}</summary>
            <p>"Numbers in parentheses follow each season’s guide. Enter the guide number for E01, even if that episode is missing. Other seasons keep the main guide."</p>
            {guides.into_iter().map(|guide|{
                let s=guide.season;
                let href=link(&format!("guide:{}",guide.slug));
                view!{
                    <div class="season-link">
                        <div>
                            <a href=href>{format!("Season {s} · {}",guide.title)}</a>
                            <small>{format!("E01–E{:02} · Guide {}–{}",guide.last,guide.first,guide.first+(guide.last-1))}</small>
                        </div>
                        <button class="secondary" aria-label=format!("Remove season {s}") disabled=move||ui.busy.get()
                            on:click=move |_|ui.season_guide(id.get_value(),s,None,1)>"Remove"</button>
                    </div>
                }
            }).collect_view()}
            <form on:submit=move |ev|{
                ev.prevent_default();
                if !ui.busy.get_untracked(){
                    ui.season_guide(id.get_value(),season.get_untracked().parse().unwrap_or_default(),Some(input.get_untracked()),first.get_untracked().parse().unwrap_or_default());
                }
            }>
                <label>"Plex season"<input required type="number" min="1" value=season.get_untracked() on:input=move|ev|season.set(event_target_value(&ev)) /></label>
                <label>"Guide starts at"<input required type="number" min="1" value=first.get_untracked() on:input=move|ev|first.set(event_target_value(&ev)) /></label>
                <label class="season-source">"Season guide"<GuidePicker input=input label="Season guide" /></label>
                <button class="primary" disabled=move||ui.busy.get()>"Link season"</button>
            </form>
        </details>
    }
}

#[component]
fn EpisodeReviews(id: StoredValue<String>, mut reviews: Vec<EpisodeReview>) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let confirmed = reviews.iter().filter(|r| r.approved).count();
    let pending = reviews.len() - confirmed;
    let group: Vec<_> = reviews
        .iter()
        .filter(|r| !r.approved && !r.exception)
        .map(|r| r.token.clone())
        .collect();
    let numbered = reviews
        .iter()
        .filter(|r| !r.approved && !r.exception && r.date == r.guide_date)
        .count();
    reviews.sort_by_key(|r| (r.approved, r.exception, r.target));
    view! {
        <details class="episode-reviews">
            <summary>{format!("Episode review · {pending} pending · {confirmed} confirmed")}</summary>
            <p>"Check the Plex and guide entries before confirming. Confirmed episodes use the guide’s classification in collections."</p>
            {(group.len()>1).then(move || {
                let kind = if numbered == 0 { "matching titles" } else if numbered == group.len() { "numbered titles" } else { "episodes" };
                let label=format!("Confirm {} {kind}",group.len());
                view!{
                    <button class="primary" disabled=move || ui.busy.get()
                        on:click=move |_| ui.review(id.get_value(),group.clone(),true)>{label}</button>
                }
            })}
            {reviews.into_iter().map(|r|{
                let pos=format!("S{:02} E{:02}",r.season,r.number);
                let action=if r.approved{"Undo"}else{"Confirm"};
                let description = if r.approved {
                    "Confirmed"
                } else if r.exception && r.date == r.guide_date && r.title != r.guide_title && r.title_at.is_none() {
                    "Different titles · same airdate · review individually"
                } else if r.exception {
                    "Review individually"
                } else if r.date == r.guide_date {
                    "Matching part number · same airdate"
                } else {
                    "Matching title · one day apart"
                };
                view!{
                    <div class="episode-review">
                        <div>
                            <small>{description}</small>
                            {(r.season==0).then(||view!{
                                <div>"Special · excluded from collections"</div>
                            })}
                            {r.title_at.map(|other|view!{
                                <div>{format!("The Plex title also appears at guide {other}. The airdate matches guide {}.",r.target)}</div>
                            })}
                            <div><b>{format!("Plex {pos}")}</b>{format!(" · {} · {}",r.title,r.date)}</div>
                            <div><b>{format!("Guide {}",r.target)}</b>{format!(" · {} · {} · {}",r.guide_title,r.guide_date,r.kind.label())}</div>
                        </div>
                        <button class="secondary" disabled=move || ui.busy.get()
                            on:click=move |_|ui.review(id.get_value(),vec![r.token.clone()],!r.approved)>
                            {format!("{action} {pos}")}
                        </button>
                    </div>
                }
            }).collect_view()}
        </details>
    }
}

#[component]
fn ProviderIdentity(id: StoredValue<String>) -> impl IntoView {
    let data = RwSignal::new(None::<IdentityPreview>);
    let loading = RwSignal::new(false);
    let failed = RwSignal::new(false);
    let ui = expect_context::<Controls>();
    let initial = ui.reopen_identity.get_untracked().as_ref() == Some(&id.get_value())
        || use_query_map().with_untracked(|q| q.get("labels").as_deref() == Some("identities"));
    let read = move || {
        if loading.get_untracked() {
            return;
        }
        loading.set(true);
        spawn_local(async move {
            match get_provider_identity(id.get_value()).await {
                Ok(preview) => {
                    data.try_set(Some(preview));
                    failed.try_set(false);
                }
                Err(_) => {
                    failed.try_set(true);
                }
            }
            loading.try_set(false);
        });
    };
    if initial {
        Effect::new(move |_| {
            ui.reopen_identity.set(None);
            read();
        });
    }
    view! {
        <details class="provider-identity" id="episode-identifiers" open=initial on:toggle=move |_|read()>
            <summary>"Episode identifiers"</summary>
            <p>"These decisions stay in Seiten. Confirming a new episode allows label editing. No Plex record or collection is changed."</p>
            {move ||failed.get().then(||view!{<p>"Could not read saved evidence. Reopen to retry."</p>})}
            {move ||data.get().map(|report|{
                let count=report.observed;
                view!{
                    <p>{format!("Plex supplied public IDs for {count} episodes.")}</p>
                    <div class="review-links">{report.series.into_iter().map(|(name,url)|view!{<a href=url rel="noreferrer noopener" target="_blank">{name}" ↗"</a>}).collect_view()}</div>
                    <div class="review-links">{report.providers.into_iter().map(|(name,url)|view!{<a href=url rel="noreferrer noopener" target="_blank">"Data from "{name}" ↗"</a>}).collect_view()}</div>
                    {report.reviews.into_iter().map(|review|view!{<ProviderDecision id=id review=review />}).collect_view()}
                    {report.messages.into_iter().map(|text|view!{<p>{text}</p>}).collect_view()}
                    {(!report.episodes.is_empty()).then(||view!{
                        <details><summary>"Compare episode order"</summary>
                        {report.episodes.into_iter().map(|text|view!{<p>{text}</p>}).collect_view()}</details>
                    })}
                }
            })}
        </details>
    }
}

#[component]
fn ProviderDecision(id: StoredValue<String>, review: IdentityReview) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let token = StoredValue::new(review.token);
    let chosen = RwSignal::new(String::new());
    let save = move |action: &'static str, value: String| {
        if ui.busy.get_untracked() {
            return;
        }
        ui.busy.set(true);
        let key = id.get_value();
        let expected = token.get_value();
        spawn_local(async move {
            match review_provider_identity(key.clone(), expected, action.into(), value).await {
                Ok(text) => {
                    ui.message(text, false);
                    ui.reopen_identity.set(Some(key));
                    ui.reload().await;
                }
                Err(err) => ui.fail(err),
            }
        })
    };
    let title = review.title;
    let selected = review.accepted;
    let condition = if review.stale {
        "Changed evidence · verify before reuse"
    } else if selected.is_some() {
        "Saved match"
    } else if review.dismissed {
        "Dismissed"
    } else {
        "Check identity"
    };
    view! {
        <details class="label-editor" open=review.stale>
            <summary>{format!("{title} · {condition}")}</summary>
            <p>{review.explanation}</p>
            <div class="review-links">{review.records.into_iter().map(|(value,href)|view!{
                <a href=href target="_blank" rel="noopener noreferrer">{format!("View record {value} ↗")}</a>
            }).collect_view()}</div>
            <div class="label-actions">
                {if let Some(value)=selected{
                    view!{
                        <strong>{format!("Local selection · {value}")}</strong>
                        <button class="secondary" disabled=move||ui.busy.get() on:click=move |_|save("undo",String::new())>"Undo match"</button>
                    }.into_any()
                }else if review.dismissed{
                    view!{<button class="secondary" disabled=move||ui.busy.get() on:click=move |_|save("restore",String::new())>"Restore identity review"</button>}.into_any()
                }else{
                    view!{
                        {review.choices.into_iter().map(|value|{
                            let label=format!("Confirm {value}");
                            view!{
                                <button class="primary" disabled=move||ui.busy.get() on:click=move |_|save("accept",value.clone())>{label}</button>
                            }
                        }).collect_view()}
                        {review.manual_episode.then(||view!{
                            <p>"Only the episode position agrees. Inspect the linked episode and enter its ID if you independently verified this story."</p>
                            <input aria-label="Verified episode identifier" placeholder="Verified episode ID" inputmode="numeric" maxlength="20"
                                on:input=move |ev|chosen.set(event_target_value(&ev))/>
                            <button class="secondary" disabled=move||ui.busy.get()||chosen.get().is_empty()
                                on:click=move |_|save("accept",chosen.get_untracked())>"Confirm verified episode"</button>
                        })}
                        {review.manual_series.then(||view!{
                            <input aria-label="Alternative series identifier" placeholder="Alternative series ID" inputmode="numeric" maxlength="20"
                                on:input=move |ev|chosen.set(event_target_value(&ev))/>
                            <button class="secondary" disabled=move||ui.busy.get()||chosen.get().is_empty()
                                on:click=move |_|save("accept",chosen.get_untracked())>"Use series ID"</button>
                        })}
                        <button class="secondary" disabled=move||ui.busy.get() on:click=move |_|save("dismiss",String::new())>"Dismiss identity review"</button>
                    }.into_any()
                }}
            </div>
        </details>
    }
}
