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
        [("unknown", "Unknown episodes"), ("manual", "Your labels")]
            .into_iter()
            .filter_map(|(mode, label)| {
                let mut count = 0;
                let rows = all
                    .iter()
                    .filter_map(|s| {
                        let n = if mode == "unknown" {
                            s.unknown_labels
                        } else {
                            s.manual_labels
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
