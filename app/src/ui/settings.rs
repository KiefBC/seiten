use super::*;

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
                        "Configure Plex and set "<code>"TAUTULLI_WEBHOOK_TOKEN"</code>" to a new random secret. In Tautulli, select only the Recently Added trigger for your anime libraries."
                    </p>
                    <p>"Send a POST to your Seiten server at "<code>"/webhooks/tautulli/recently-added"</code>". In JSON Headers, replace YOUR_SECRET with the same secret."</p>
                    <code class="example">{r#"{"Authorization":"Bearer YOUR_SECRET"}"#}</code>
                    <p>"No media data is required. Seiten groups notifications, syncs Plex, then refreshes Home recommendations."</p>
                </details>
            </div>
        </section>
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
