use super::*;
use UnlistedFilter as Filter;
use UnlistedKind as Kind;

const FILTERS: [(Filter, &str, &str); 7] = [
    (Filter::All, "all", "All videos"),
    (Filter::Pending, "pending", "To review"),
    (Filter::Reviewed, "reviewed", "Reviewed"),
    (Filter::Kind(Kind::Episode), "episode", "Episodes"),
    (Filter::Kind(Kind::Special), "special", "Specials"),
    (Filter::Kind(Kind::Extra), "extra", "Extras"),
    (Filter::Kind(Kind::Unknown), "unknown", "Unknown"),
];

#[component]
pub(super) fn Unlisted(audit_busy: RwSignal<bool>) -> impl IntoView {
    let data = RwSignal::new(None::<UnlistedPage>);
    let filter = RwSignal::new(Filter::All);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(false);
    let disabled = move || busy.get() || audit_busy.get();
    let load = move |index: u32, category: Filter, change: Option<UnlistedReview>| {
        if busy.get_untracked() || audit_busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(false);
        spawn_local(async move {
            let result = unlisted_media(index, category, change).await;
            if data.is_disposed() {
                return;
            }
            match result {
                Ok(result) => {
                    filter.set(category);
                    data.set(Some(result));
                }
                Err(_) => {
                    error.set(true);
                    data.set(None);
                }
            }
            busy.set(false);
        });
    };
    view! {
        <div class="unlisted" role="region" aria-label="Unlisted media">
            <div class="local-root">
                <div>
                    <strong>"Unlisted media"</strong>
                    <p>"Settled videos outside the compared Plex episode paths. No hashing required."</p>
                </div>
                <button class="secondary" type="button" disabled=disabled aria-expanded=move||data.with(Option::is_some).to_string()
                    on:click=move |_|if data.with_untracked(Option::is_some){data.set(None)}else{load(0,Filter::All,None)}>
                    {move||if data.with(Option::is_some){"Close unlisted"}else{"Review unlisted"}}
                </button>
            </div>
            {move||error.get().then(||view!{<p class="unlisted-message" role="alert">"Couldn’t apply this request. Reopen the list to check the latest review."</p>})}
            {move||busy.get().then(||view!{<p class="unlisted-message" role="status">"Updating local review…"</p>})}
            {move||data.get().map(|d|{
                if !d.current {
                    return view!{<p class="unlisted-message" role="status">"Comparison needs updating. Let the scan finish, then compare with Plex again."</p>}.into_any();
                }
                let current=filter.get();
                let n=d.page;
                let save=move|change|load(n,current,Some(change));
                view!{
                    <div class="unlisted-list">
                        <div class="local-root">
                            <div>
                                <strong role="status">{format!("{} {} · {} · {} reviewed",d.total,if d.total==1{"video"}else{"videos"},volume(d.bytes),d.reviewed)}</strong>
                                <p>"Categories apply to this file only. They leave episode links, collections and Plex unchanged."</p>
                                {(d.held>0 || d.unresolved>0).then(||view!{
                                    <p class="held">{format!("Partial comparison · {} local videos held back · {} unresolved Plex references. Check mappings before deciding.",d.held,d.unresolved)}</p>
                                })}
                            </div>
                            <label>"Filter unlisted"
                                <select disabled=disabled on:change=move|ev|{
                                    let code=event_target_value(&ev);
                                    if let Some(&(next,_,_))=FILTERS.iter().find(|(_,k,_)|*k==code){load(0,next,None);}
                                }>
                                    {FILTERS.into_iter().map(|(f,k,label)|view!{<option value=k selected=f==current>{label}</option>}).collect_view()}
                                </select>
                            </label>
                        </div>
                        {(d.matches==0).then(||view!{<p class="unlisted-message">{if d.total==0{"No unlisted videos in the compared folders."}else{"No videos match this filter."}}</p>})}
                        {d.rows.into_iter().map(|r|video(r,disabled,save)).collect_view()}
                        {(d.matches>8).then(||view!{
                            <div class="local-root">
                                <span>{format!("Page {} of {} · {} results",n+1,d.matches.div_ceil(8),d.matches)}</span>
                                <div class="unlisted-controls">
                                    <button type="button" class="secondary" disabled=move||disabled()||n==0
                                        on:click=move |_|load(n.saturating_sub(1),current,None)>"Previous unlisted"</button>
                                    <button type="button" class="secondary" disabled=move||{disabled() || ((n+1) as usize)*8 >= d.matches}
                                        on:click=move |_|load(n+1,current,None)>"Next unlisted"</button>
                                </div>
                            </div>
                        })}
                    </div>
                }.into_any()
            })}
        </div>
    }
}

fn video(
    row: UnlistedRow,
    disabled: impl Fn() -> bool + Copy + Send + Sync + 'static,
    save: impl Fn(UnlistedReview) + Copy + 'static,
) -> impl IntoView {
    let suggestion = match row.suggestion {
        Kind::Episode => "Possible episode",
        Kind::Special => "Possible special",
        Kind::Extra => "Likely extra",
        Kind::Unknown => "Unknown",
    };
    let selected = RwSignal::new(row.category.unwrap_or(row.suggestion));
    let key = StoredValue::new((row.location, row.token));
    let decide = move |category| {
        let (location, token) = key.get_value();
        save(UnlistedReview {
            location,
            token,
            category,
        });
    };
    view! {
        <div class="local-root unlisted-video">
            <div>
                <strong>{suggestion}</strong>
                {row.category.map(|k|view!{<span class="unlisted-saved">{format!("Reviewed as {}",k.code())}</span>})}
                <p>{row.reason}</p>
                {row.show_hint.map(|title|view!{<p>{format!("Shares a folder with {title}")}</p>})}
                <small>{row.label}" · "{volume(row.bytes)}
                    {(row.bytes >= 1024).then(||format!(" ({} bytes)",row.bytes))}
                </small>
            </div>
            <div class="unlisted-controls">
                <label>"Category"
                    <select disabled=disabled on:change=move|ev|{
                        if let Some(kind)=Kind::parse(&event_target_value(&ev)){selected.set(kind)}
                    }>
                        {Kind::ALL.into_iter().map(|k|view!{<option value=k.code() selected=k==selected.get_untracked()>{format!("{k:?}")}</option>}).collect_view()}
                    </select>
                </label>
                <button type="button" class="secondary" disabled=move||disabled()||row.category==Some(selected.get())
                    on:click=move |_|decide(Some(selected.get_untracked()))>"Save category"</button>
                {row.category.map(|_|view!{<button type="button" class="secondary" disabled=disabled on:click=move |_|decide(None)>"Clear review"</button>})}
            </div>
        </div>
    }
}
