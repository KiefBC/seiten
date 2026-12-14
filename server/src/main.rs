// Leptos generates deeply nested view futures for the server release build.
#![recursion_limit = "256"]

use app::{api::anidb::normalize_title, *};
use axum::{
    extract::Request,
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::Response,
    Router,
};
use chrono::Local;
use entity::{
    anidb_dump_meta, anidb_title,
    prelude::{AnidbDumpMeta, AnidbTitle, TitleType},
};
use flate2::read::GzDecoder;
use leptos::{logging::log, prelude::*};
use leptos_axum::{generate_route_list, LeptosRoutes};
use sea_orm::{prelude::*, ConnectOptions, Database, Set, TransactionTrait};
use std::io::Read;
use std::time::Duration;

const ANIDB_DUMP_URL: &str = "https://anidb.net/api/anime-titles.dat.gz";
const DUMP_NAME: &str = "anime-titles";

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    log!("=== Seiten startup ===");
    let db_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite://db.sqlite?mode=rwc".to_string());
    let mut db_opt = ConnectOptions::new(&db_url);
    db_opt
        .max_connections(10)
        .min_connections(1)
        .connect_timeout(Duration::from_secs(8))
        .idle_timeout(Duration::from_secs(300))
        .sqlx_logging(true);
    let db = match Database::connect(db_opt).await {
        Ok(conn) => conn,
        Err(e) => {
            panic!("Failed to connect to database: {}", e);
        }
    };
    log!("  database connected");

    match api::identity::initialize(&db).await {
        Ok(Some(_)) => log!("  identity schema ready, verified pre-upgrade backup beside database"),
        Ok(None) => log!("  identity schema ready"),
        Err(e) => panic!("Database startup stopped before serving requests: {e}"),
    }

    // No other writers have started. A failed file import leaves the last
    // reviewed snapshot in place and the existing library available.
    if let Some(path) = std::env::var_os("SEITEN_EPISODE_MAPPINGS").filter(|p| !p.is_empty()) {
        match std::fs::read_to_string(path) {
            Ok(json) => match api::identity::providers::replace(&db, &json).await {
                Ok(()) => log!("  episode mapping rules loaded"),
                Err(_) => eprintln!("Episode mapping import failed. Kept the saved rules."),
            },
            Err(_) => eprintln!("Could not read SEITEN_EPISODE_MAPPINGS. Kept the saved rules."),
        }
    }

    // The saved library remains usable while the title cache refreshes.
    if let Some(dir) = std::env::var_os("SEITEN_MAPPING_CACHE").filter(|p| !p.is_empty()) {
        tokio::spawn(api::identity::automatic::run(db.clone(), dir.into()));
    }
    let catalog = db.clone();
    let refresh = std::sync::Arc::new(tokio::sync::Mutex::new(()));
    let guard = refresh.clone().lock_owned().await;
    tokio::spawn(async move {
        let _guard = guard;
        if let Err(e) = sync_anidb_titles(&catalog).await {
            eprintln!("AniDB unavailable, using cached titles: {e}");
        }
    });

    let conf = get_configuration(None).unwrap();
    let addr = conf.leptos_options.site_addr;
    let leptos_options = conf.leptos_options;
    let app_state = AppState::new(leptos_options.clone(), db, refresh);
    api::scanner::start(&app_state).await;
    let routes = generate_route_list(App);

    use api::scanner::changes::{route, Source};
    let app = Router::new()
        .route("/webhooks/sonarr", route(app_state.clone(), Source::Sonarr))
        .route("/webhooks/rescan", route(app_state.clone(), Source::Rescan))
        .route("/posters/{key}", axum::routing::get(api::plex::poster))
        .route(
            "/webhooks/tautulli/recently-added",
            api::tautulli::route(app_state.clone()),
        )
        .leptos_routes_with_context(
            &app_state,
            routes,
            {
                let app_state = app_state.clone();
                move || provide_context(app_state.clone())
            },
            {
                let app_state = app_state.clone();
                move || shell(app_state.leptos_options.clone())
            },
        )
        .fallback(leptos_axum::file_and_error_handler::<AppState, _>(|opts| {
            shell(opts)
        }))
        .layer(middleware::from_fn(same_origin))
        .with_state(app_state);

    log!("=== Ready - listening on http://{} ===", &addr);
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    axum::serve(listener, app.into_make_service())
        .await
        .unwrap();
}

// A page on another origin must not submit changes through the local Plex session.
async fn same_origin(req: Request, next: Next) -> Result<Response, StatusCode> {
    if req.method() == Method::POST {
        let headers = req.headers();
        let foreign = match headers.get("sec-fetch-site") {
            Some(site) => site != "same-origin" && site != "none",
            None => headers.get(header::ORIGIN).is_some_and(|origin| {
                let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
                let source = origin.to_str().ok().and_then(|s| {
                    s.strip_prefix("https://")
                        .or_else(|| s.strip_prefix("http://"))
                });
                source.is_none() || source != host
            }),
        };
        if foreign {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    Ok(next.run(req).await)
}

/// Check if we should fetch a fresh AniDB dump based on the last fetch time.
/// Returns true if we should fetch, false if we should skip.
fn should_fetch_dump(meta: Option<&anidb_dump_meta::Model>) -> bool {
    match meta.and_then(|m| m.last_fetched) {
        Some(last_fetched) => (Local::now().naive_local() - last_fetched).num_hours() >= 24,
        None => true,
    }
}

/// Sync AniDB anime titles from the daily dump.
/// Downloads and parses the gzipped dump file if more than 24 hours have passed.
/// This will be called at server startup.
/// We are using Box<dyn Error> for simplicity in error handling since the function can fail in multiple ways.
async fn sync_anidb_titles(
    db: &DatabaseConnection,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    log!("AniDB titles dump:");
    let existing_meta = AnidbDumpMeta::find()
        .filter(anidb_dump_meta::Column::DumpName.eq(DUMP_NAME))
        .one(db)
        .await?;

    if !should_fetch_dump(existing_meta.as_ref()) {
        if let Some(ref meta) = existing_meta {
            log!(
                "  fresh (last fetched {}), skipping download",
                meta.last_fetched
                    .map_or("never".to_string(), |t| t.to_string())
            );
        }
        return Ok(());
    }

    log!("  downloading from {}", ANIDB_DUMP_URL);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("Seiten/1.0")
        .build()?;

    let response = client.get(ANIDB_DUMP_URL).send().await?;
    let status = response.status();
    match status.is_success() {
        true => (),
        false => return Err(format!("Failed to download dump: HTTP {}", status).into()),
    }
    let compressed_bytes = response.bytes().await?;
    let mut decoder = GzDecoder::new(&compressed_bytes[..]);
    let mut content = String::new();
    decoder.read_to_string(&mut content)?;
    log!(
        "  downloaded {} bytes ({} bytes decompressed)",
        compressed_bytes.len(),
        content.len()
    );
    let mut dump_created: Option<String> = None;
    let mut titles: Vec<anidb_title::ActiveModel> = Vec::new();

    for line in content.lines() {
        // Skip comments, but capture the "created" timestamp
        if line.starts_with('#') {
            if line.starts_with("# created:") {
                dump_created = Some(line.trim_start_matches("# created:").trim().to_string());
            }
            continue;
        }

        // Parse: <aid>|<type>|<language>|<title>
        let parts: Vec<&str> = line.splitn(4, '|').collect();
        if parts.len() != 4 {
            continue;
        }

        let anime_id: i32 = match parts[0].parse() {
            Ok(id) => id,
            Err(_) => continue,
        };
        let title_type: i32 = match parts[1].parse() {
            Ok(t) => t,
            Err(_) => continue,
        };

        let language = parts[2].to_string();
        let title = parts[3].to_string();
        let normalized_title = normalize_title(&title);

        let title_type_enum = match title_type {
            1 => TitleType::Primary,
            2 => TitleType::Synonym,
            3 => TitleType::Short,
            4 => TitleType::Official,
            _ => continue,
        };

        let new_title = anidb_title::ActiveModel {
            id: Set(Uuid::new_v4()),
            anime_id: Set(anime_id),
            title_type: Set(title_type_enum),
            language: Set(language),
            title: Set(title),
            normalized_title: Set(normalized_title),
        };

        titles.push(new_title);
    }
    log!("  parsed {} titles", titles.len());

    let previous = existing_meta
        .as_ref()
        .and_then(|m| m.entry_count)
        .unwrap_or(0);
    if titles.len() < 1000 || (titles.len() as i32) < previous * 9 / 10 {
        return Err("Empty or truncated AniDB title dump".into());
    }
    let tx = db.begin().await?;
    let db = &tx;
    AnidbTitle::delete_many().exec(db).await?;

    const INSERT_CHUNK: usize = 1000;
    let entry_count = titles.len() as i32;
    for chunk in titles.chunks(INSERT_CHUNK) {
        AnidbTitle::insert_many(chunk.to_vec()).exec(db).await?;
    }

    log!("  imported {} titles", entry_count);

    let now = Local::now().naive_local();
    match existing_meta {
        Some(existing) => {
            let mut updated: anidb_dump_meta::ActiveModel = existing.into();
            updated.last_fetched = Set(Some(now));
            updated.dump_created = Set(dump_created.clone());
            updated.entry_count = Set(Some(entry_count));
            updated.update(db).await?;
            log!("  dump meta updated (dump created: {:?})", dump_created);
        }
        None => {
            let new_meta = anidb_dump_meta::ActiveModel {
                id: Set(Uuid::new_v4()),
                dump_name: Set(DUMP_NAME.to_string()),
                last_fetched: Set(Some(now)),
                dump_created: Set(dump_created.clone()),
                entry_count: Set(Some(entry_count)),
            };
            AnidbDumpMeta::insert(new_meta).exec(db).await?;
            log!("  dump meta created (dump created: {:?})", dump_created);
        }
    }

    tx.commit().await?;
    Ok(())
}
