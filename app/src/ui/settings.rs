use super::*;
mod audit;
mod unlisted;

#[component]
pub fn SettingsPage() -> impl IntoView {
    let settings = Resource::new(|| (), |_| get_settings());
    view! {
        <Title text="Settings · Seiten" />
        <SiteHeader active=Signal::derive(|| "settings") />
        <div class="settings">
            <div class="wrap">
                <h1>"Settings"</h1>
                <p>"Edit the server’s "<code>".env"</code>" file and restart Seiten to apply changes."</p>
                <Suspense fallback=|| view! { <p class="loading">"Loading settings…"</p> }>
                    {move || settings.get().map(|result| match result {
                        Ok(config) => view! { <Connections config /> }.into_any(),
                        Err(_) => view! { <p role="alert">"Couldn’t load settings. Reload to try again."</p> }.into_any(),
                    })}
                </Suspense>
                <section aria-label="Provider credits">
                    <h2>"Credits"</h2>
                    <p>"Optional providers check episode identities and suggest labels. Automatic decisions are off by default. Review evidence in Library."</p>
                    <p><a href="https://thetvdb.com/" rel="noreferrer">"TheTVDB"</a>" · "
                        <a href="https://www.tvmaze.com/api" rel="noreferrer">"TVmaze"</a>" · "
                        <a href="https://fillerlists.com/data" rel="noreferrer">"FillerLists and its sources"</a>" · "
                        <a href="https://creativecommons.org/licenses/by-sa/4.0/" rel="noreferrer">"CC BY-SA 4.0"</a>
                    </p>
                    <a href="https://www.themoviedb.org/" rel="noreferrer"><img src="/tmdb.svg" width="84" height="61" alt="TMDB" /></a>
                    <p>"This product uses the TMDB API but is not endorsed or certified by TMDB."</p>
                </section>
            </div>
        </div>
    }
}

fn lifetime(seconds: u64) -> String {
    match seconds {
        60 => "1 minute".into(),
        3600 => "1 hour".into(),
        s if s.is_multiple_of(3600) => format!("{} hours", s / 3600),
        s if s.is_multiple_of(60) => format!("{} minutes", s / 60),
        s => format!("{s} seconds"),
    }
}

#[component]
fn Connections(config: Settings) -> impl IntoView {
    view! {
        <section>
            <h2>"API & connections"</h2>
            <div class="settings-panel">
                <details>
                    <summary>
                        <Icon name="server" />
                        <strong>"Plex"</strong>
                        <span class:connected=config.plex_configured>
                            <i />{if config.plex_configured { "Configured" } else { "Not configured" }}
                        </span>
                        <Icon name="down" />
                    </summary>
                    <p>
                        "Set "<code>"PLEX_URL"</code>" and "<code>"PLEX_TOKEN"</code>
                        " to import your shows and episodes. Limit sync to specific TV libraries with a comma-separated list of names or IDs in "<code>"PLEX_LIBRARIES"</code>"."
                    </p>
                </details>
                <details>
                    <summary>
                        <Icon name="pulse" />
                        <strong>"Tautulli"</strong>
                        <span class:connected=config.webhook_enabled>
                            <i />{if config.webhook_enabled { "Enabled" } else { "Disabled" }}
                        </span>
                        <Icon name="down" />
                    </summary>
                    <p>
                        "Set "<code>"TAUTULLI_WEBHOOK_TOKEN"</code>" to a new random secret. In Tautulli, select only the Recently Added trigger for your anime libraries."
                    </p>
                    <p>"Send a POST to your Seiten server at "<code>"/webhooks/tautulli/recently-added"</code>". In JSON Headers, replace YOUR_SECRET with the same secret."</p>
                    <code class="example">{r#"{"Authorization":"Bearer YOUR_SECRET"}"#}</code>
                    <p>"Seiten groups notifications and syncs Plex when configured. Set on_library_change to true for each media library root that should rescan. No file paths are needed."</p>
                </details>
                {config.sonarr_enabled.then(||view!{
                    <details>
                        <summary><Icon name="pulse"/><strong>"Sonarr"</strong><span class="connected"><i/>"Enabled"</span><Icon name="down"/></summary>
                        <p>"Send import and upgrade events by POST to "<code>"/webhooks/sonarr"</code>". Use a custom Authorization header with Bearer and your SONARR_WEBHOOK_TOKEN."</p>
                        <p>"Seiten checks the imported folder and its sidecars. Grabs and download locations are ignored."</p>
                    </details>
                })}
                {config.rescan_enabled.then(||view!{
                    <details>
                        <summary><Icon name="pulse"/><strong>"Rescan requests"</strong><span class="connected"><i/>"Enabled"</span><Icon name="down"/></summary>
                        <p>"POST to "<code>"/webhooks/rescan"</code>" with a bearer SEITEN_RESCAN_TOKEN. Choose one root with on_library_change enabled. Reuse the same request ID for retries."</p>
                        <code class="example">{r#"{"root":"anime","requestId":"event-1"}"#}</code>
                    </details>
                })}
            </div>
        </section>
        <LocalMedia />
        <section>
            <h2>"Recommendation cache"</h2>
            <div class="settings-panel">
                <div class="setting"><Icon name="home" />"Home feed"<strong>{lifetime(config.home_ttl_seconds)}</strong></div>
                <div class="setting"><Icon name="tag" />"Tag suggestions"<strong>{lifetime(config.tag_ttl_seconds)}</strong></div>
            </div>
            <p>"Seiten shares AniList results across browsers. Set "<code>"RECOMMENDATION_TTL_SECONDS"</code>" to 60–86400 seconds to change both intervals."</p>
        </section>
        <section>
            <h2>"Watch history"</h2>
            <p>"Syncing watched episodes from Plex to tracking sites (scrobbling) is planned. No watch history is shared."</p>
            <div class="settings-panel">
                {["AniList", "MyAnimeList"].into_iter().map(|name| view! {
                    <div class="setting"><Icon name="clock" />{name}<span>"Planned"</span></div>
                }).collect_view()}
            </div>
        </section>
    }
}

#[component]
fn LocalMedia() -> impl IntoView {
    let inventory = Resource::new(|| (), |_| media_inventory());
    view! {
        <section>
            <h2>"Local media"</h2>
            <p>"Scan video files and subtitle sidecars without changing media or Plex. Stream analysis is optional."</p>
            <Suspense fallback=||view!{<p>"Checking local inventory…"</p>}>
                {move ||inventory.get().map(|result|match result{
                    Ok(roots) if roots.is_empty()=>view!{<p>"Set "<code>"SEITEN_MEDIA_ROOTS"</code>" on the server to enable scanning."</p>}.into_any(),
                    Ok(roots)=>view!{<Inventory initial=roots />}.into_any(),
                    Err(_)=>view!{<p role="alert">"Check the server’s SEITEN_MEDIA_ROOTS configuration and database."</p>}.into_any(),
                })}
            </Suspense>
        </section>
    }
}

fn counts(row: &RootStatus) -> String {
    let videos = if row.videos == 1 { "video" } else { "videos" };
    let subs = if row.subtitles == 1 {
        "subtitle"
    } else {
        "subtitles"
    };
    let mut text = format!(
        "{} {videos} · {} {subs} · {:.2} GiB of video",
        row.videos,
        row.subtitles,
        row.bytes as f64 / 1073741824.
    );
    if row.pending > 0 {
        text.push_str(&format!(" · {} settling", row.pending))
    }
    if row.suspect + row.missing > 0 {
        text.push_str(&format!(
            " · {} unconfirmed · {} missing",
            row.suspect, row.missing
        ))
    }
    text
}

fn progress(row: &RootStatus) -> String {
    match row.state.as_str() {
        "running" => format!("Scanning · {} found", row.discovered),
        "queued" => "Queued".into(),
        "cancelled" => "Cancelled".into(),
        "held" => {
            "Scan held. Check for a changed mount, empty folder or large drop in files.".into()
        }
        "reconfigured" => {
            "Root settings changed. Restore the original folder and exclusions or use a new ID."
                .into()
        }
        "offline" => "Folder unavailable. Check the mount and permissions.".into(),
        "partial" => "Incomplete scan. Check folder access and retry.".into(),
        "failed" => "Scan failed. Check the database and retry.".into(),
        _ if row.last_folder_check.is_some() && row.last_success.is_none() => {
            "Folder inventory saved".into()
        }
        _ if row.last_success.is_some() => "Inventory saved".into(),
        _ => "Ready to scan".into(),
    }
}

fn utc(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_default()
}

enum InventoryAction {
    Scan(String, bool),
    RetryProbe(String),
    Verify(String, HashAction),
}

#[component]
fn Inventory(initial: Vec<RootStatus>) -> impl IntoView {
    let roots = RwSignal::new(initial);
    let selected = RwSignal::new(None::<(String, u32)>);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(false);
    let confirm = RwSignal::new(None::<(String, HashAction)>);
    let refresh = move |command: Option<InventoryAction>| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            let result = match command {
                Some(InventoryAction::RetryProbe(id)) => retry_probes(id).await,
                Some(InventoryAction::Verify(id, action)) => verify_media(id, action).await,
                Some(InventoryAction::Scan(id, cancel)) => scan_media(id, cancel).await,
                None => media_inventory().await,
            };
            if roots.is_disposed() {
                return;
            }
            error.set(result.is_err());
            if let Ok(data) = result {
                roots.set(data)
            }
            busy.set(false);
        });
    };
    Effect::new(move |_| {
        let active = roots.with(|rows| {
            rows.iter().any(|r| {
                matches!(r.state.as_str(), "queued" | "running")
                    || analyzing(r)
                    || (r.hashing && r.state == "idle" && r.hash_queue > r.hash_paused)
            })
        });
        let seconds = if active { 1 } else { 30 };
        if let Ok(timer) = set_interval_with_handle(
            move || refresh(None),
            std::time::Duration::from_secs(seconds),
        ) {
            on_cleanup(move || timer.clear());
        }
    });
    view! {
        <div class="settings-panel">
            {move ||roots.get().into_iter().map(|r|{
                let scanning=matches!(r.state.as_str(),"queued"|"running");
                let active=scanning||analyzing(&r);
                let detail_id=r.id.clone();
                let retry_id=r.id.clone();
                let id=r.id.clone();
                let changed=r.state=="reconfigured";
                let verification=(r.hashing && !changed && (r.last_success.is_some() || r.last_folder_check.is_some())).then(||{
                    verification_panel(&r,confirm,busy,refresh)
                });
                view!{
                    <div class="local-root">
                        <div aria-live="polite">
                            <strong>{r.id.clone()}</strong>
                            <p>{progress(&r)}</p>
                            {(r.last_success.is_some()||r.last_folder_check.is_some()).then(||view!{<p>{counts(&r)}</p>})}
                            {r.last_success.map(|at|view!{<p>"Last complete scan · "{utc(at)}</p>})}
                            {r.last_folder_check.map(|at|view!{<p>"Last folder check · "{utc(at)}</p>})}
                            {(r.change_queue>0||r.change_errors>0).then(||view!{<p>{format!("Pending checks {} · Folder errors {}",r.change_queue,r.change_errors)}</p>})}
                            {(r.probing && !changed).then(||view!{
                                <p>{format!("{} analyzed · {} queued · {} failed",r.analyzed,r.probe_queue,r.probe_errors)}</p>
                            })}
                            {r.due_at.filter(|_|!active && !changed).map(|at|view!{<p>"Next check · "{utc(at)}</p>})}
                        </div>
                        {(r.probing && !changed && r.analyzed+r.probe_errors>0).then(|| view!{
                            <button type="button" class="secondary" on:click=move |_|selected.set(Some((detail_id.clone(),0)))>"Stream details"</button>
                        })}
                        {(r.probing && r.probe_errors>0 && r.state=="idle").then(||view!{
                            <button type="button" class="secondary" disabled=move||busy.get()
                                on:click=move |_|refresh(Some(InventoryAction::RetryProbe(retry_id.clone())))>"Retry failed"</button>
                        })}
                        {(!changed).then(|| view!{
                            <button class="secondary" type="button" disabled=move||busy.get()
                                on:click=move |_|refresh(Some(InventoryAction::Scan(id.clone(),active)))>
                                {if scanning {"Cancel scan"}else if active {"Pause analysis"}else{"Scan now"}}
                            </button>
                        })}
                    </div>
                    {verification}
                }
            }).collect_view()}
        </div>
        {move||confirm.get().map(|(id,action)|{
            let prompt=roots.with_untracked(|rows|rows.iter().find(|row|row.id==id).map(|row|{
                let scope=if action==HashAction::Force{"every settled video again"}else{"settled videos missing a required hash"};
                let algorithm=if row.ed2k{"BLAKE3 + ED2K"}else{"BLAKE3"};
                format!("Read {scope} in {id} with {algorithm}? Up to {} of video. Hashes stay on this server.",volume(row.settled_bytes))
            }).unwrap_or_default());
            view!{
                <div class="local-root settings-panel" role="group" aria-label="Confirm verification">
                    <div><p>{prompt}</p></div>
                    <button class="secondary" type="button" on:click=move |_|confirm.set(None)>"Go back"</button>
                    <button class="secondary" type="button" disabled=move||busy.get() on:click=move |_|{
                        confirm.set(None);
                        refresh(Some(InventoryAction::Verify(id.clone(),action)));
                    }>"Start verification"</button>
                </div>
            }
        })}
        <StreamDetails selected roots />
        <audit::FileAudit />
        {move||error.get().then(||view!{<p role="alert">"Couldn’t update local inventory. Try again."</p>})}
    }
}

fn analyzing(r: &RootStatus) -> bool {
    r.state == "idle" && r.probing && r.probe_queue > 0
}

fn track_info(track: MediaTrack) -> String {
    let mut parts = vec![
        format!("#{} {}", track.stream_index, track.kind),
        track.codec.unwrap_or_else(|| "unknown codec".into()),
    ];
    if let (Some(w), Some(h)) = (track.width, track.height) {
        parts.push(format!("{w}×{h}"));
    }
    if let Some(bits) = track.bit_depth {
        parts.push(format!(
            "{bits}-bit{}",
            if track.depth_inferred == Some(true) {
                " (estimated)"
            } else {
                ""
            }
        ));
    }
    if let Some(layout) = track.layout {
        parts.push(layout);
    } else if let Some(n) = track.channels {
        parts.push(format!("{n} channels"));
    }
    if track.kind != "video" {
        parts.push(
            track
                .language
                .or(track.language_tag)
                .unwrap_or_else(|| "language unknown".into()),
        );
    }
    if let Some(transfer) = track.transfer {
        parts.push(match transfer.as_str() {
            "smpte2084" => "PQ".into(),
            "arib-std-b67" => "HLG".into(),
            _ => transfer,
        });
    }
    parts.extend(track.hdr_metadata);
    for (flag, label) in [
        (track.is_default, "default"),
        (track.forced, "forced"),
        (track.commentary, "commentary"),
    ] {
        if flag == Some(true) {
            parts.push(label.into());
        }
    }
    if let Some(hint) = track.title_hint {
        parts.push(format!("title suggests {hint}"));
    }
    parts.join(" · ")
}

#[component]
fn StreamDetails(
    selected: RwSignal<Option<(String, u32)>>,
    roots: RwSignal<Vec<RootStatus>>,
) -> impl IntoView {
    let reports = Resource::new(
        move || selected.get(),
        |selection| async move {
            match selection {
                Some((id, page)) => stream_page(id, page).await,
                None => Ok(vec![]),
            }
        },
    );
    view! {
        <Suspense fallback=||view!{<p>"Loading stream details…"</p>}>
            {move ||selected.get().map(|(id,page)|{
                let total=roots.with_untracked(|rows|rows.iter().find(|r|r.id==id).map_or(0,|r|r.analyzed+r.probe_errors));
                let previous=id.clone();
                let next=id.clone();
                view!{
                    <div class="stream-list">
                        <div class="local-root">
                            <strong>{format!("{id} · Page {}",page+1)}</strong>
                            <button class="secondary" type="button" on:click=move |_|selected.set(None)>"Close details"</button>
                        </div>
                        {move||reports.get().map(|result|match result{
                            Err(_)=>view!{<p role="alert">"Couldn’t load stream details."</p>}.into_any(),
                            Ok(items)=>items.into_iter().map(|item|{
                                let duration=item.duration_ms.map(|n|format!(" · {}:{:02}",n/60000,n/1000%60)).unwrap_or_default();
                                let container=item.container.as_deref().and_then(|c|c.split(',').next()).unwrap_or("unknown format");
                                let label=format!("{} · {container} · {:.2} MiB{duration}",item.label,item.size as f64/1048576.);
                                view!{
                                    <div class="local-root"><div>
                                        <strong>{label}</strong>
                                        {item.issue.map(|issue|view!{<p>{issue}</p>})}
                                        {item.tracks.into_iter().map(|t|view!{<p>{track_info(t)}</p>}).collect_view()}
                                        {(item.sidecars+item.ambiguous>0).then(||view!{<p>{format!("Sidecar candidates · {} matched by name · {} ambiguous",item.sidecars,item.ambiguous)}</p>})}
                                    </div></div>
                                }
                            }).collect_view().into_any()
                        })}
                        <div class="local-root">
                            <button class="secondary" type="button" disabled={page==0} on:click=move |_|selected.set(Some((previous.clone(),page.saturating_sub(1))))>"Previous"</button>
                            <button class="secondary" type="button" disabled={i64::from((page+1)*MEDIA_PAGE)>=total} on:click=move |_|selected.set(Some((next.clone(),page+1)))>"Next"</button>
                        </div>
                    </div>
                }
            })}
        </Suspense>
    }
}

fn volume(bytes: i64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    if bytes < 1024 * 1024 {
        return format!("{:.1} KiB", bytes as f64 / 1024.);
    }
    if bytes < 1024 * 1024 * 1024 {
        return format!("{:.1} MiB", bytes as f64 / 1048576.);
    }
    format!("{:.2} GiB", bytes as f64 / 1073741824.)
}

fn verification_panel(
    r: &RootStatus,
    confirm: RwSignal<Option<(String, HashAction)>>,
    busy: RwSignal<bool>,
    refresh: impl Fn(Option<InventoryAction>) + Copy + 'static,
) -> impl IntoView {
    use HashAction::*;
    let mut buttons = vec![];
    let mut status = format!(
        "{} verified · {} · {} distinct by content",
        r.verified,
        volume(r.verified_bytes),
        r.distinct_content
    );
    if r.ed2k {
        status.push_str(&format!(" · {} with ED2K", r.compatible));
    }
    if r.hash_conflicts > 0 {
        status.push_str(&format!(" · {} conflicting results held", r.hash_conflicts));
    }
    if r.hash_errors > 0 {
        status.push_str(&format!(" · {} failed", r.hash_errors));
    }
    let mut queue = String::new();
    if r.hash_queue > 0 {
        let remaining = (r.hash_bytes - r.reading_bytes).max(0);
        let label = if r.hash_paused > 0 {
            "Paused after current file"
        } else if r.state != "idle" {
            "Waiting for scan"
        } else {
            "Queued"
        };
        queue = format!(
            "{label} · {} files · {} remaining",
            r.hash_queue,
            volume(remaining)
        );
        if r.hash_retries > 0 {
            queue.push_str(&format!(" · {} awaiting retry", r.hash_retries));
        }
        if r.bytes_per_second > 0 {
            queue.push_str(&format!(" · {}/s", volume(r.bytes_per_second)));
            if r.hash_paused == 0 && r.hash_retries == 0 {
                let seconds = remaining / r.bytes_per_second;
                queue.push_str(&format!(
                    " · about {} min of reading",
                    1.max((seconds + 30) / 60)
                ));
            }
        }
        if r.hash_paused == 0 {
            buttons.push(("Pause verification", Pause));
        } else if r.state == "idle" {
            buttons.push(("Resume verification", Resume));
        }
        buttons.push(("Cancel verification", Cancel));
    } else if r.state == "idle" {
        let eligible = r.settled - r.hash_conflicts - r.hash_errors;
        let complete = if r.ed2k { r.compatible } else { r.verified };
        if eligible > complete {
            buttons.push(("Verify new", Start));
        }
        if r.verified > 0 && eligible > 0 {
            buttons.push(("Verify again", Force));
        }
        if r.hash_errors > 0 {
            buttons.push(("Retry verification", Retry));
        }
    }
    let id = r.id.clone();
    view! {
        <div class="local-root verification">
            <div aria-live="polite"><strong>"Content verification"</strong>
                <p>{status}</p>
                {(!queue.is_empty()).then(||view!{<p>{queue}</p>})}
            </div>
            {buttons.into_iter().map(|(label,action)|{
                let id=id.clone();
                view!{
                    <button class="secondary" type="button" disabled=move||busy.get() on:click=move |_|{
                        if matches!(action,Start|Force){confirm.set(Some((id.clone(),action)));}
                        else{refresh(Some(InventoryAction::Verify(id.clone(),action)));}
                    }>{label}</button>
                }
            }).collect_view()}
        </div>
    }
}
