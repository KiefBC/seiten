use super::*;

#[component]
pub(super) fn ReviewAlert<'a>(shows: &'a [Summary]) -> impl IntoView {
    let pending = shows
        .iter()
        .filter(|s| s.plex && s.pending_labels > 0)
        .collect::<Vec<_>>();
    let count: usize = pending.iter().map(|s| s.pending_labels).sum();
    (count>0).then(||{
        let heading=if count==1 {"1 episode needs review".to_owned()}else{format!("{count} episodes need review")};
        let links=pending.into_iter().map(|s|{
            let href=format!("{}&labels=review",link(&s.id));
            let title=format!("{} · {}",s.title,s.pending_labels);
            view!{ <a href=href>{title}<span aria-hidden="true">" →"</span></a> }
        }).collect_view();
        view!{
            <aside class="wrap review-alert" aria-label="Episode review" aria-live="polite">
                <div><strong>{heading}</strong>
                <p>"Historical sources disagree or a saved label needs checking. These episodes are excluded from collections."</p></div>
                <div class="review-links">{links}</div>
            </aside>
        }.into_any()
    })
}

#[component]
pub(super) fn LabelIndex(shows: StoredValue<Vec<Summary>>) -> impl IntoView {
    shows.with_value(|all| {
        [("identities","Identity reviews"),("accepted","Accepted evidence"),("dismissed","Dismissed reviews"),("proposals","Explicit additions"),("alternate","Alternate orders"),("differences","Provider differences"), ("unknown", "Unknown episodes"), ("manual", "Your labels")]
            .into_iter()
            .filter_map(|(mode, label)| {
                let mut count = 0;
                let rows = all
                    .iter()
                    .filter_map(|s| {
                        let n = match mode {
                            "identities"=>s.identity_reviews,
                            "accepted"=>s.accepted_labels,
                            "dismissed"=>s.dismissed_labels,
                            "proposals"=>s.preview_additions,
                            "alternate"=>s.alternate_orders,
                            "differences"=>s.preview_discrepancies,
                            "unknown"=>s.unknown_labels,
                            _=>s.manual_labels,
                        };
                        if n == 0 {
                            return None;
                        }
                        count += n;
                        let href = format!("{}&labels={mode}", link(&s.id));
                        let title = s.title.clone();
                        Some(view! {<a href=href><span>{title}</span><b>{n}</b></a>})
                    })
                    .collect_view();
                (count > 0).then(|| {
                    view! {
                        <details class="label-index">
                            <summary>{format!("{label} · {count}")}</summary>
                            {(mode=="proposals").then(||{
                                let eligible:usize=all.iter().filter(|s|s.plex).map(|s|s.eligible).sum();
                                let unknown:usize=all.iter().filter(|s|s.plex).map(|s|s.unknown_labels).sum();
                                view!{<p>{format!("Preview only · Eligible {eligible} → {} · Unknown {unknown} → {}. No inferred Canon additions. Review each episode before saving a label.",eligible+count,unknown.saturating_sub(count))}</p>}
                            })}
                            {(mode=="alternate").then(||view!{<p>"The same story may have different episode numbers. Check each proposed label individually. Previewing leaves collections unchanged."</p>})}
                            {(mode=="differences").then(||view!{<p>"These labels or episode numbers differ from the saved guide. Current labels and collection membership stay unchanged."</p>})}
                            <div>{rows}</div>
                        </details>
                    }
                })
            })
            .collect_view()
    })
}

#[component]
pub(super) fn LabelEditor(review: LabelReview, id: StoredValue<String>) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let manual = review.manual;
    let pending = review.pending();
    let stale = review.stale;
    let token = StoredValue::new(review.token.clone().unwrap_or_default());
    let choice = RwSignal::new(String::new());
    let automatic = review.automatic.label();
    let can_dismiss = review.conflict.is_some()
        || review
            .preview
            .as_ref()
            .is_some_and(|p| p.proposed.is_some());
    let dismissed = review.dismissed;
    let undo = review.undo;
    let accept = review
        .can_accept()
        .then(|| review.preview.as_ref()?.proposed)
        .flatten();
    let approved = review.accepted.is_some();
    let automatic_approval = review.accepted.as_deref() == Some("automatic");
    let heading = if stale {
        "Evidence changed"
    } else if review.pending() {
        "Historical sources disagree"
    } else if manual.is_some() {
        "Your label"
    } else {
        "Episode classification"
    };
    view! {
        <div class="label-editor" class:attention=pending>
            <strong>{heading}</strong>
            {approved.then(||view!{<p>{format!("{} · {automatic} · FillerLists",if automatic_approval{"Automatically accepted"}else{"Your approval"})}</p>})}
            {review.accepted_evidence.map(|saved|view!{<small>{format!("Saved revision · {saved}")}</small>})}
            {review.preview.map(|proof|view!{<EditorialEvidence proof=proof current=manual.unwrap_or(review.automatic) />})}
            {review.conflict.map(|c|view!{
                <p>{c.explanation}</p>
                <div class="review-links">
                    <a href=c.guide target="_blank" rel="noopener noreferrer">"Episode guide ↗"</a>
                    <a href=c.dissent target="_blank" rel="noopener noreferrer">"Conflicting review ↗"</a>
                </div>
            })}
            {manual.map(|label|view!{<p>{if stale {
                format!("Previous label · {}. Check the new evidence before applying it again.",label.label())
            } else {format!("{} · Automatic label was {automatic}",label.label())}}</p>})}
            {if review.token.is_some() {
                view!{
                    <div class="label-actions">
                        {accept.map(|k|view!{
                            <button class="secondary" disabled=move||ui.busy.get()
                                on:click=move |_|ui.label(id.get_value(),token.get_value(),"Accept".into())>{format!("Accept {}",k.label())}</button>
                            <small>{if k.collection_eligible(Some(1)){"Included in future collections."}else{"Excluded from future collections."}}</small>
                        })}
                        {(approved && manual.is_none()).then(||view!{
                            <button class="secondary" disabled=move||ui.busy.get()
                                on:click=move |_|ui.label(id.get_value(),token.get_value(),"Withdraw".into())>"Undo approval"</button>
                        })}
                        <select aria-label="Episode classification" disabled=move||ui.busy.get() on:change=move|ev|choice.set(event_target_value(&ev))>
                            <option value="">"Choose a label…"</option>
                            <option value="Canon">"Canon"</option>
                            <option value="AnimeCanon">"Anime canon"</option>
                            <option value="Mixed">"Mixed"</option>
                            <option value="Filler">"Filler"</option>
                            <option value="Unknown">"Unknown"</option>
                        </select>
                        <button class="primary" disabled=move||ui.busy.get() || choice.is_disposed() || choice.get().is_empty()
                            on:click=move |_|ui.label(id.get_value(),token.get_value(),choice.get_untracked())>"Save label"</button>
                        {undo.then(||view!{
                            <button class="secondary" disabled=move||ui.busy.get()
                                on:click=move |_|ui.label(id.get_value(),token.get_value(),"Undo".into())>"Undo label"</button>
                        })}
                        {can_dismiss.then(||view!{
                            <button class="secondary" disabled=move||ui.busy.get()
                                on:click=move |_|ui.label(id.get_value(),token.get_value(),if dismissed{"Restore"}else{"Dismiss"}.into())>
                                {if dismissed{"Restore review"}else{"Dismiss review"}}
                            </button>
                        })}
                        {manual.is_some().then(||view!{
                            <button class="secondary" disabled=move||ui.busy.get()
                                on:click=move |_|ui.label(id.get_value(),token.get_value(),"Reset".into())>"Reset label"</button>
                        })}
                    </div>
                    <small aria-live="polite">{move ||match choice.get().as_str(){
                        "Canon"|"AnimeCanon"|"Mixed"=>"Included in future collections. Existing collections stay unchanged.",
                        "Filler"|"Unknown"=>"Excluded from future collections. Existing collections stay unchanged.",
                        _=>"Applies to this episode only. Reset restores the automatic label.",
                    }}</small>
                }.into_any()
            }else{view!{<p>"Reconfirm this episode’s identity before editing its label."</p>}.into_any()}}
        </div>
    }
}

#[component]
fn EditorialEvidence(proof: ClassificationPreview, current: EpisodeType) -> impl IntoView {
    let provider = proof.slug.zip(proof.number);
    let order = match (proof.strict, proof.aired) {
        (true, true) => "Absolute and aired order agree",
        (true, false) => "Confirmed absolute number",
        (false, true) => "TVmaze aired position",
        (false, false) if proof.alternate.is_some() => "Alternate order",
        (false, false) => "Unverified order",
    };
    view! {
        <div class="editorial-evidence">
            <p>{format!("FillerLists · {}",proof.reason)}</p>
            {proof.cached.then(||view!{<small>"Last successful check · refresh incomplete. No additions proposed."</small>})}
            {proof.alternate.zip(proof.proposed).map(|(alt,proposal)|{
                let impact=match (current.collection_eligible(Some(alt.local.0)),proposal.collection_eligible(Some(alt.local.0))) {
                    (false,true)=>"Would add to future collections",
                    (true,false)=>"Would exclude from future collections",
                    (true,true)=>"Would stay eligible",
                    (false,false)=>"Would stay excluded",
                };
                view!{
                    <p>{format!("{} edition · TVDB {} · TMDB {}",alt.year,alt.tvdb,alt.tmdb)}</p>
                    <p>{format!("Plex S{:02} E{:02} · TVmaze S{:02} E{:02}",alt.local.0,alt.local.1,alt.maze.0,alt.maze.1)}</p>
                    <small>{format!("Each title and air date pair matches once, including the neighbouring broadcasts #{} and #{}. FillerLists uses TVmaze. These matches cannot confirm the label or rule out a different cut.",alt.previous,alt.next)}</small>
                    <p>{format!("{} → {} · {impact}",current.label(),proposal.label())}</p>
                }
            })}
            {provider.map(|(slug,n)|{
                let record=format!("https://fillerlists.com/api/v1/shows/{slug}/episodes/{n}");
                let source=format!("https://fillerlists.com/{slug}");
                let checked=proof.checked.unwrap_or_default();
                let raw=proof.raw.unwrap_or_else(||"untagged".into());
                let last=proof.last.unwrap_or_default();
                view!{
                    <p>{format!("Japanese broadcast #{n} of {last} · {raw} · {order} · checked {checked}")}</p>
                    <div class="review-links">
                        <a href=record target="_blank" rel="noopener noreferrer">"Episode record ↗"</a>
                        <a href=source target="_blank" rel="noopener noreferrer">"Sources ↗"</a>
                        {proof.maze.map(|id|view!{<a href=format!("https://www.tvmaze.com/episodes/{id}") target="_blank" rel="noopener noreferrer">"TVmaze ↗"</a>})}
                    </div>
                    <small>"Evidence matched to your local order using data from "
                        <a href="https://fillerlists.com/data" target="_blank" rel="noopener noreferrer">"FillerLists and its sources"</a>
                        " under " <a href="https://creativecommons.org/licenses/by-sa/4.0/" target="_blank" rel="noopener noreferrer">"CC BY-SA 4.0"</a>"."
                    </small>
                }
            })}
        </div>
    }
}

#[component]
pub(super) fn BatchApproval(
    options: Vec<(String, String)>,
    id: StoredValue<String>,
) -> impl IntoView {
    let ui = expect_context::<Controls>();
    let selected = RwSignal::new(Vec::<String>::new());
    let count = move || selected.with(Vec::len);
    view! {
        <fieldset class="batch-approval" disabled=move||ui.busy.get()>
            <legend>"Approve explicit additions"</legend>
            <p>"Select up to 500 episodes. Each selection adds one eligible episode to future collections. Existing Plex collections stay unchanged."</p>
            {options.into_iter().map(|(token,title)|{
                view!{<label><input type="checkbox" on:change=move|event|{
                    let checked=event_target_checked(&event);
                    selected.update(|v|{
                        v.retain(|s|s!=&token);
                        if checked{v.push(token.clone())}
                    });
                } />{title}</label>}
            }).collect_view()}
            <button class="primary" disabled=move||!(1..=500).contains(&count())
                on:click=move|_|ui.approve(id.get_value(),selected.get_untracked())>
                {move||format!("Accept selected ({})",count())}
            </button>
        </fieldset>
    }
}
