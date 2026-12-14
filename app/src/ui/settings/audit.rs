use super::*;

#[component]
pub(super) fn FileAudit() -> impl IntoView {
    let report = RwSignal::new(None::<MediaAudit>);
    let page = RwSignal::new(0u32);
    let filter = RwSignal::new(AuditFilter::All);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(false);
    let load = move |index: u32, category: AuditFilter, refresh: bool, input: Option<Review>| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(false);
        spawn_local(async move {
            if let Some(input) = input {
                if review_media(input).await.is_err() {
                    error.set(true);
                }
            }
            let mut result = get_media_audit(index, category, refresh).await;
            if refresh && result.is_err() {
                error.set(true);
                result = get_media_audit(index, category, false).await;
            }
            match result {
                Ok(data) => {
                    page.set(index);
                    filter.set(category);
                    report.set(Some(data));
                }
                Err(_) => {
                    report.set(None);
                    error.set(true);
                }
            }
            busy.set(false);
        });
    };
    let decide = move |input| {
        load(
            page.get_untracked(),
            filter.get_untracked(),
            false,
            Some(input),
        )
    };
    view! {
        <div class="file-audit">
            <button type="button" class="secondary" disabled=move||busy.get()
                on:click=move |_|load(0,AuditFilter::All,false,None)>
                {move||if report.with(Option::is_some){"Reload file audit"}else{"Open file audit"}}
            </button>
            {move||busy.get().then(||view!{<p role="status">"Checking file evidence…"</p>})}
            {move||error.get().then(||view!{<p role="alert">"Couldn’t complete the request. Check the saved evidence and try again."</p>})}
            {move||report.get().map(|r|{
                let n=page.get();
                let category=filter.get();
                view!{
                    <div class="stream-list">
                        <div class="local-root">
                            <div aria-live="polite">
                                <strong>"File evidence"</strong>
                                <p>{format!("{} settled video locations",r.locations)}</p>
                                {path_summary(&r)}
                                {(r.unique==0).then(||view!{
                                    <p>"No file contents verified yet. Episode links require content verification."</p>
                                })}
                            </div>
                            {r.configured.then(||view!{<button class="secondary" type="button" disabled=move||busy.get()
                                on:click=move |_|load(0,category,true,None)>"Compare with Plex"</button>})}
                        </div>
                        {(r.configured && r.checked_at.is_some() && !r.unavailable)
                            .then(||view!{<unlisted::Unlisted audit_busy=busy />})}
                        {(r.unique>0).then(||view!{
                            <div class="local-root">
                                <div>
                                    <strong>"Verified content and episode links"</strong>
                                    <p>{format!("{} unique verified files · {} unlinked",r.unique,r.unlinked)}</p>
                                    <p>{format!("{} reviewed {} with complete coverage",r.reviewed,if r.reviewed==1{"story"}else{"stories"})}</p>
                                    {(r.configured && r.checked_at.is_some() && !r.unavailable).then(||view!{
                                        <p>{format!("Plex reports {} of {} confirmed stories in mapped libraries. This measures agreement only.",r.reported,r.denominator)}</p>
                                        <p>{format!("Conflicts {} · Stale files {} · Incomplete split versions {}",r.conflicts,r.stale,r.incomplete)}</p>
                                        <p>{format!("Alternate versions {} · Edition labels {} · Repeated references {}",r.alternate_versions,r.editions,r.repeated)}</p>
                                    })}
                                    <p>"Episode link reviews apply to every verified copy. They leave episodes, classifications and Plex unchanged."</p>
                                </div>
                            </div>
                            <div class="local-root">
                                <label>"Show "
                                    <select disabled=move||busy.get() on:change=move|ev|{
                                        let choice=event_target_value(&ev);
                                        if let Some(&value)=FILTERS.iter().find(|v|format!("{v:?}")==choice){load(0,value,false,None);}
                                    }>
                                        {FILTERS.into_iter().map(|v|view!{<option selected=v==category>{format!("{v:?}")}</option>}).collect_view()}
                                    </select>
                                </label>
                                <span>{format!("{} {} · page {}",r.total,if r.total==1{"result"}else{"results"},n+1)}</span>
                                {(n>0).then(||view!{<button class="secondary" type="button" disabled=move||busy.get() on:click=move |_|load(n-1,category,false,None)>"Previous files"</button>})}
                                {(((n+1) as usize)*12<r.total).then(||view!{<button class="secondary" type="button" disabled=move||busy.get() on:click=move |_|load(n+1,category,false,None)>"Next files"</button>})}
                            </div>
                        })}
                        {r.rows.into_iter().map(|row|file(row,busy,decide)).collect_view()}
                    </div>
                }
            })}
        </div>
    }
}

fn path_summary(r: &MediaAudit) -> impl IntoView {
    if !r.configured {
        return view! {<p>"No Plex mapping. Only saved local evidence is shown."</p>}.into_any();
    }
    let Some(at) = r.checked_at else {
        return view! {<p>"Compare settled video paths with Plex to find unlisted media."</p>}
            .into_any();
    };
    let reference = if r.matched == 1 {
        "reference"
    } else {
        "references"
    };
    let path = if r.matched_paths == 1 {
        "path"
    } else {
        "paths"
    };
    view! {
        <p>"Last comparison · "{utc(at)}</p>
        {if r.unavailable {
            view! {<p>"Saved Plex evidence is stale. Compare again before accepting a link."</p>}.into_any()
        } else {
            view! {
                <p><strong>{format!("{} Plex {reference} matched by path and size",r.matched)}</strong></p>
                <p>{format!("{} distinct {path} · {} awaiting content verification",r.matched_paths,r.unverified_paths)}</p>
                <p>{format!("Plex references · {} unmatched · {} ambiguous · {} unsupported · {} stale",r.unmatched,r.ambiguous,r.unsupported,r.stale_references)}</p>
            }.into_any()
        }}
    }.into_any()
}

const FILTERS: [AuditFilter; 8] = [
    AuditFilter::All,
    AuditFilter::Reported,
    AuditFilter::Reviewed,
    AuditFilter::Conflict,
    AuditFilter::Ambiguous,
    AuditFilter::Incomplete,
    AuditFilter::Unlinked,
    AuditFilter::Stale,
];

fn file(
    row: AuditRow,
    busy: RwSignal<bool>,
    decide: impl Fn(Review) + Copy + 'static,
) -> impl IntoView {
    let label = format!(
        "{:?} · {} · {} {} · {}",
        row.status,
        volume(row.bytes),
        row.copies,
        if row.copies == 1 {
            "location"
        } else {
            "locations"
        },
        row.id.chars().take(8).collect::<String>()
    );
    let ids = RwSignal::new(String::new());
    let content = StoredValue::new((row.id, row.token));
    let choose = move |action| {
        let (content, token) = content.get_value();
        decide(Review {
            content,
            token,
            action,
        });
    };
    view! {
        <div class="local-root">
            <div>
                <strong>{label}</strong>
                <p>"Stream detail IDs · "{row.locations.join(", ")}{(row.copies>6).then(||format!(" +{} more",row.copies-6))}</p>
                {row.notes.into_iter().map(|note|view!{<p>{note}</p>}).collect_view()}
                {(!row.decision.is_empty()).then(||view!{
                    <p>{format!("Review {} · {}",row.decision,row.reviewed_stories.join(" → "))}</p>
                    <button type="button" class="secondary" disabled=move||busy.get() on:click=move |_|choose(LinkAction::Undo)>"Undo review"</button>
                })}
                {row.options.into_iter().map(|o|{
                    let ordinal=o.ordinal;
                    view!{
                        <p>{o.label} {format!(" · part {} of {}",o.part,o.parts)}</p>
                        <p>{o.stories.join(" → ")}</p>
                        {o.eligible.then(||view!{
                            <button type="button" class="secondary" disabled=move||busy.get() on:click=move |_|choose(LinkAction::Accept(ordinal))>"Accept link"</button>
                            <button type="button" class="secondary" disabled=move||busy.get() on:click=move |_|choose(LinkAction::Reject(ordinal))>"Reject link"</button>
                        })}
                    }
                }).collect_view()}
                {(row.status!=AuditFilter::Stale).then(||view!{
                    <details>
                        <summary>"Link complete stories manually"</summary>
                        <label>"Existing story UUIDs in playback order, separated by commas"
                            <input type="text" autocomplete="off" on:input=move|ev|ids.set(event_target_value(&ev))/>
                        </label>
                        <button type="button" class="secondary" disabled=move||busy.get()||ids.with(|s|s.trim().is_empty())
                            on:click=move |_|choose(LinkAction::Assign(ids.get_untracked().split(',').map(|s|s.trim().to_owned()).collect()))>"Save manual link"</button>
                    </details>
                })}
            </div>
        </div>
    }
}
