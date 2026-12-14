// Leptos generates deeply nested view futures for the server release build.
#![recursion_limit = "256"]

use app::*;
use axum::{
    extract::Request,
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::Response,
    Router,
};
use leptos::{logging::log, prelude::*};
use leptos_axum::{generate_route_list, LeptosRoutes};
use sea_orm::{ConnectOptions, Database};
use std::time::Duration;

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

    if let Some(dir) = std::env::var_os("SEITEN_MAPPING_CACHE").filter(|p| !p.is_empty()) {
        if let Err(err) = api::identity::automatic::load_cached(std::path::Path::new(&dir)) {
            eprintln!("{err}. Mapping previews disabled.");
        }
    }
    let conf = get_configuration(None).unwrap();
    let addr = conf.leptos_options.site_addr;
    let leptos_options = conf.leptos_options;
    let app_state = AppState::new(leptos_options.clone(), db);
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
