//! AnimeFillerList integration: fetch a series page, parse the episode
//! table, and persist the resulting series and episodes.

use std::collections::HashSet;

use chrono::NaiveDate;
use leptos::logging::log;
use leptos::prelude::*;
use scraper::{Html, Selector};
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, DbErr, EntityTrait, QueryFilter,
};
use uuid::Uuid;

use ::entity::{episode, prelude::*, series};

use crate::{AppState, EpisodeData, EpisodeType, SeriesData};

/// Scrapes an AnimeFillerList series page into `SeriesData` (no persistence).
pub async fn scrape_series(url: &str) -> Result<SeriesData, ServerFnError> {
    if url.trim().is_empty() {
        log!("Cannot scrape: URL is empty");
        return Err(ServerFnError::ServerError(
            "URL cannot be empty".to_string(),
        ));
    }

    log!("Parsing URL: {}...", url);
    let slug = parse_url(url)?;
    let series_title = slug.replace("-", " ").to_uppercase();
    log!("Parsed URL successfully: {:?}", slug);

    log!("Sending a GET request to fetch the page content...");
    let body = fetch_page(url).await?;
    log!("Response received, body length: {} bytes", body.len());

    let episodes = parse_episodes_from_html(&body);
    log!("Total episodes found: {}", episodes.len());

    Ok(SeriesData::new(&slug, &series_title, &episodes))
}

/// Persists scraped series data: find-or-create the series row, then bulk
/// insert its episodes. Returns (series UUID, created, skipped).
pub async fn store_series(
    data: &SeriesData,
    anidb_id: Option<i32>,
) -> Result<(Uuid, u64, u64), ServerFnError> {
    let state = expect_context::<AppState>();

    log!(
        "Finding or creating series '{}' with anidb_id={:?}...",
        data.slug,
        anidb_id
    );
    let series = find_or_create_series(&state.db, &data.slug, &data.title, anidb_id).await?;
    let series_uuid = series.id;
    log!("Series ready: {} (id={})", data.slug, series_uuid);

    let models = data
        .episodes
        .iter()
        .map(|ep| episode::ActiveModel {
            id: Set(Uuid::new_v4()),
            show_id: Set(series_uuid),
            episode_num: Set(ep.ep_number),
            episode_type: Set(ep.episode_type.into()),
            title: Set(Some(ep.eng_title.clone())),
            anidb_id: Set(None),
            title_ja: Set(None),
            airdate: Set(None),
            length: Set(None),
            summary: Set(None),
            crunchyroll_id: Set(None),
        })
        .collect();
    let (created, skipped) = create_episodes(&state.db, models).await?;
    log!(
        "Episode bulk creation complete for series '{}': {} created, {} skipped (duplicates)",
        data.slug,
        created,
        skipped
    );

    Ok((series_uuid, created, skipped))
}

/// Sends an HTTP GET request to the given URL and returns the response body as a string.
async fn fetch_page(url: &str) -> Result<String, ServerFnError> {
    if url.trim().is_empty() {
        return Err(ServerFnError::ServerError(
            "URL cannot be empty".to_string(),
        ));
    }

    let app_state = expect_context::<AppState>();

    let response = app_state.http.get(url).send().await?;

    if !response.status().is_success() {
        return Err(ServerFnError::ServerError(format!(
            "HTTP request returned status: {}",
            response.status()
        )));
    }

    log!("HTTP request successful, reading response body...");
    Ok(response.text().await?)
}

/// Parses the given URL to extract the series slug.
fn parse_url(url: &str) -> Result<String, ServerFnError> {
    use url::Url;

    let parsed_url = Url::parse(url)?;

    let slug = parsed_url
        .path_segments()
        .and_then(|mut segments| segments.next_back()) // Get the last segment of the path e.g. "naruto-shippuden"
        .unwrap_or("unknown-series") // This should help avoid panics, but ideally we should handle this case better.
        .to_string();

    Ok(slug)
}

/// Parse episode data from HTML content of an anime episode list page.
fn parse_episodes_from_html(body: &str) -> Vec<EpisodeData> {
    let dom = Html::parse_document(body);

    let table_episode_list_selector =
        Selector::parse("table.EpisodeList tbody tr").expect("Valid CSS selector");

    let ep_num_selector = Selector::parse("td.Number").expect("Valid CSS selector");
    let ep_title_selector = Selector::parse("td.Title").expect("Valid CSS selector");
    let ep_type_selector = Selector::parse("td.Type").expect("Valid CSS selector");
    let ep_date_selector = Selector::parse("td.Date").expect("Valid CSS selector");

    let mut ep_series_data: Vec<EpisodeData> = Vec::new();

    let mut absolute_count = 0;
    for row in dom.select(&table_episode_list_selector) {
        absolute_count += 1;

        let num = row
            .select(&ep_num_selector)
            .next()
            .map(|element| element.text().collect::<String>().trim().to_string());
        let title = row
            .select(&ep_title_selector)
            .next()
            .map(|element| element.text().collect::<String>().trim().to_string());
        let ep_type = row
            .select(&ep_type_selector)
            .next()
            .map(|element| element.text().collect::<String>().trim().to_string());
        // This is assuming the date is always in YYYY-MM-DD format on AnimeFillerList
        let date = row
            .select(&ep_date_selector)
            .next()
            .map(|element| element.text().collect::<String>().trim().to_string());

        let ep_data = EpisodeData::new(
            num.as_ref()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0),
            absolute_count,
            None, // No AniDB scrape yet
            date.as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                .unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap()),
            match ep_type.as_deref() {
                Some("Canon") => EpisodeType::Canon,
                Some("Filler") => EpisodeType::Filler,
                Some("Mixed") => EpisodeType::Mixed,
                Some("Anime Canon") => EpisodeType::AnimeCanon,
                _ => EpisodeType::Canon,
            },
            title.as_deref().unwrap_or("Untitled"),
            None,
            None,
            None,
        );

        ep_series_data.push(ep_data);
    }

    ep_series_data
}

/// Find a series by its slug.
async fn find_by_slug(db: &DatabaseConnection, slug: &str) -> Result<Option<series::Model>, DbErr> {
    Series::find()
        .filter(series::Column::Slug.eq(slug))
        .one(db)
        .await
}

/// Find an existing series by slug, or create a new one if it doesn't exist.
async fn find_or_create_series(
    db: &DatabaseConnection,
    slug: &str,
    title: &str,
    anidb_id: Option<i32>,
) -> Result<series::Model, DbErr> {
    if slug.trim().is_empty() || title.trim().is_empty() {
        return Err(DbErr::Custom("slug and title cannot be empty".to_string()));
    }

    if let Some(existing) = find_by_slug(db, slug).await? {
        return Ok(existing);
    }

    series::ActiveModel {
        id: Set(Uuid::new_v4()),
        title: Set(title.to_string()),
        slug: Set(slug.to_string()),
        last_fetched: Set(Some(chrono::Local::now())),
        anidb_id: Set(anidb_id),
        anime_type: Set(None),
        episode_count: Set(None),
        start_date: Set(None),
        end_date: Set(None),
        title_ja: Set(None),
        description: Set(None),
        official_url: Set(None),
    }
    .insert(db)
    .await
}

/// Insert multiple episodes in one statement, skipping any (show_id, episode_num)
/// that already exists. Returns (created, skipped) counts.
async fn create_episodes(
    db: &DatabaseConnection,
    models: Vec<episode::ActiveModel>,
) -> Result<(u64, u64), DbErr> {
    if models.is_empty() {
        return Ok((0, 0));
    }

    let show_ids: HashSet<Uuid> = models
        .iter()
        .filter_map(|m| match &m.show_id {
            Set(id) => Some(*id),
            _ => None,
        })
        .collect();

    let existing_keys: HashSet<(Uuid, i32)> = Episode::find()
        .filter(episode::Column::ShowId.is_in(show_ids))
        .all(db)
        .await?
        .into_iter()
        .map(|ep| (ep.show_id, ep.episode_num))
        .collect();

    let total = models.len();
    let new_episodes: Vec<episode::ActiveModel> = models
        .into_iter()
        .filter(|m| match (&m.show_id, &m.episode_num) {
            (Set(id), Set(num)) => !existing_keys.contains(&(*id, *num)),
            _ => false,
        })
        .collect();

    let created = new_episodes.len() as u64;
    let skipped = (total - new_episodes.len()) as u64;

    if !new_episodes.is_empty() {
        Episode::insert_many(new_episodes).exec(db).await?;
    }

    Ok((created, skipped))
}
