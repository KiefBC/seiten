//! AniDB integration: fetch and parse anime XML from the AniDB HTTP API,
//! query the locally-synced titles dump, and enrich stored series/episodes
//! with AniDB metadata.

pub mod fuzzy;

use std::collections::HashMap;

use chrono::NaiveDate;
use leptos::logging::log;
use leptos::prelude::*;
use sea_orm::prelude::Expr;
use sea_orm::sea_query::ExprTrait;
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, DatabaseConnection, DbErr, EntityTrait, QueryFilter,
    QueryOrder,
};
use serde::Deserialize;
use uuid::Uuid;

use ::entity::{anidb_title, episode, prelude::*, series};

use crate::{AniDBEpisodeData, AniDBSeriesData, AppState};

/// Root anime element from AniDB HTTP API response
#[derive(Debug, Deserialize)]
struct AnimeXML {
    #[serde(rename = "@id")]
    id: i32,
    #[serde(rename = "@restricted")]
    restricted: Option<String>,
    #[serde(rename = "type")]
    anime_type: Option<String>,
    episodecount: Option<i32>,
    startdate: Option<String>,
    enddate: Option<String>,
    titles: Option<TitlesXML>,
    url: Option<String>,
    description: Option<String>,
    episodes: Option<EpisodesXML>,
}

/// Container for title elements
#[derive(Debug, Deserialize)]
struct TitlesXML {
    #[serde(rename = "title", default)]
    titles: Vec<TitleXML>,
}

/// Single title element with language and type attributes
#[derive(Debug, Deserialize)]
struct TitleXML {
    #[serde(rename = "@xml:lang")]
    lang: String,
    #[serde(rename = "@type")]
    title_type: String,
    #[serde(rename = "$text")]
    value: String,
}

/// Container for episode elements
#[derive(Debug, Deserialize)]
struct EpisodesXML {
    #[serde(rename = "episode", default)]
    episodes: Vec<EpisodeXML>,
}

/// Single episode element from AniDB
#[derive(Debug, Deserialize)]
struct EpisodeXML {
    #[serde(rename = "@id")]
    id: i32,
    #[serde(rename = "@update")]
    update: String,
    epno: EpisodeNumXML,
    length: Option<i32>,
    airdate: Option<String>,
    #[serde(rename = "title", default)]
    titles: Vec<EpisodeTitleXML>,
    summary: Option<String>,
    resources: Option<ResourcesXML>,
}

/// Episode number with type (1=regular, 2=special, etc.)
#[derive(Debug, Deserialize)]
struct EpisodeNumXML {
    #[serde(rename = "@type")]
    epno_type: i32,
    #[serde(rename = "$text")]
    value: String,
}

/// Episode title with language attribute
#[derive(Debug, Deserialize)]
struct EpisodeTitleXML {
    #[serde(rename = "@xml:lang")]
    lang: String,
    #[serde(rename = "$text")]
    value: String,
}

/// Container for resource elements (external links)
#[derive(Debug, Deserialize)]
struct ResourcesXML {
    #[serde(rename = "resource", default)]
    resources: Vec<ResourceXML>,
}

/// External resource (Crunchyroll, etc.)
#[derive(Debug, Deserialize)]
struct ResourceXML {
    #[serde(rename = "@type")]
    resource_type: i32,
    externalentity: Option<ExternalEntityXML>, // Do not rename/fix, serde will handle it
}

/// External entity containing identifier
#[derive(Debug, Deserialize)]
struct ExternalEntityXML {
    identifier: Option<String>,
}

/// AniDB error response
#[derive(Debug, Deserialize)]
struct AniDBErrorXML {
    #[serde(rename = "$text")]
    message: String,
}

/// A simple struct representing a title entry for fuzzy matching.
/// Contains only the fields needed for matching, avoiding ORM overhead.
#[derive(Debug, Clone)]
pub struct TitleEntry {
    pub anime_id: i32,
    pub title: String,
    pub title_type: anidb_title::TitleType,
    pub language: String,
}

impl From<anidb_title::Model> for TitleEntry {
    fn from(t: anidb_title::Model) -> Self {
        TitleEntry {
            anime_id: t.anime_id,
            title: t.title,
            title_type: t.title_type,
            language: t.language,
        }
    }
}

/// Fetches and parses a series from the AniDB HTTP API.
pub async fn fetch_series(anidb_id: &str) -> Result<AniDBSeriesData, ServerFnError> {
    if anidb_id.trim().is_empty() {
        log!("Cannot scrape AniDB: ID is empty");
        return Err(ServerFnError::ServerError(
            "AniDB ID cannot be empty".to_string(),
        ));
    }

    log!(
        "Sending a GET request to fetch AniDB series data for ID: {}",
        anidb_id
    );
    let body = fetch_anime_xml(anidb_id).await?;
    log!("AniDB response received, body length: {} bytes", body.len());

    let series_data = parse_anidb_xml(&body)?;
    log!(
        "Parsed AniDB series: '{}' with {} episodes",
        series_data.title_main,
        series_data.episodes.len()
    );

    Ok(series_data)
}

/// Enriches a series and its episodes with metadata from AniDB.
/// Fetches data from AniDB API and updates the database records.
pub async fn enrich_series_with_anidb(series_id: Uuid) -> Result<(u64, u64), ServerFnError> {
    let state = expect_context::<AppState>();

    let series = match Series::find_by_id(series_id).one(&state.db).await? {
        Some(s) => s,
        None => {
            return Err(ServerFnError::ServerError(format!(
                "Series not found: {}",
                series_id
            )))
        }
    };

    let anidb_id = match series.anidb_id {
        Some(id) => id,
        None => {
            return Err(ServerFnError::ServerError(format!(
                "Series '{}' has no AniDB ID - cannot enrich",
                series.slug
            )))
        }
    };

    log!(
        "Enriching series '{}' (id={}) with AniDB data (anidb_id={})",
        series.slug,
        series_id,
        anidb_id
    );

    let anidb_data = fetch_series(&anidb_id.to_string()).await?;

    let updated_series = update_series_from_anidb(&state.db, series_id, &anidb_data).await?;
    log!(
        "Series '{}' enriched: type={:?}, episode_count={:?}",
        updated_series.slug,
        updated_series.anime_type,
        updated_series.episode_count
    );

    let (updated, unmatched) =
        update_episodes_from_anidb(&state.db, series_id, &anidb_data.episodes).await?;

    log!(
        "Episode enrichment complete for '{}': {} updated, {} unmatched",
        series.slug,
        updated,
        unmatched
    );

    Ok((updated, unmatched))
}

/// Fetches raw anime XML from the AniDB HTTP API.
async fn fetch_anime_xml(aid: &str) -> Result<String, ServerFnError> {
    let client_id = std::env::var("ANIDB_CLIENT_ID")?;
    let client_version = std::env::var("ANIDB_CLIENT_VERSION")?;

    let url = format!(
        "http://api.anidb.net:9001/httpapi?client={}&clientver={}&protover=1&request=anime&aid={}",
        client_id, client_version, aid
    );
    log!("Fetching AniDB data from: {}...", url);

    let state = expect_context::<AppState>();
    let xml = state.http.get(&url).send().await?.text().await?;

    log!("Received AniDB XML: {} bytes", xml.len());
    Ok(xml)
}

/// Parses AniDB XML response into AniDBSeriesData
fn parse_anidb_xml(xml: &str) -> Result<AniDBSeriesData, ServerFnError> {
    if xml.contains("<error>") {
        if let Ok(e) = quick_xml::de::from_str::<AniDBErrorXML>(xml) {
            return Err(ServerFnError::ServerError(format!(
                "AniDB API error: {}",
                e.message
            )));
        }
    }

    let anime: AnimeXML = quick_xml::de::from_str(xml)?;

    let (title_main, title_ja, title_en) = extract_titles(&anime.titles);

    let start_date = anime
        .startdate
        .as_ref()
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());

    let end_date = anime
        .enddate
        .as_ref()
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());

    // Filter to regular episodes only (type=1)
    let episodes: Vec<AniDBEpisodeData> = anime
        .episodes
        .map(|eps| {
            eps.episodes
                .into_iter()
                .filter(|ep| ep.epno.epno_type == 1) // Only regular episodes
                .filter_map(|ep| parse_episode_xml(ep).ok())
                .collect()
        })
        .unwrap_or_default();

    Ok(AniDBSeriesData::new(
        anime.id,
        anime.restricted.as_deref() == Some("true"),
        anime.anime_type.as_deref().unwrap_or("Unknown"),
        anime.episodecount,
        &episodes,
        start_date,
        end_date,
        &title_main,
        title_ja.as_deref(),
        title_en.as_deref(),
        anime.description.as_deref(),
        anime.url.as_deref(),
    ))
}

/// Extracts prioritized titles from AniDB title list.
fn extract_titles(titles_opt: &Option<TitlesXML>) -> (String, Option<String>, Option<String>) {
    let titles = match titles_opt {
        Some(t) => &t.titles,
        None => return ("Unknown".to_string(), None, None),
    };

    let main_title = titles
        .iter()
        .find(|t| t.title_type == "main")
        .map(|t| t.value.clone())
        .unwrap_or_else(|| "Unknown".to_string());

    let title_ja = titles
        .iter()
        .find(|t| t.lang == "ja")
        .or_else(|| titles.iter().find(|t| t.lang == "x-jat"))
        .map(|t| t.value.clone());

    let title_en = titles
        .iter()
        .find(|t| t.lang == "en")
        .map(|t| t.value.clone());

    (main_title, title_ja, title_en)
}

/// Parses a single episode from XML into AniDBEpisodeData
fn parse_episode_xml(ep: EpisodeXML) -> Result<AniDBEpisodeData, ServerFnError> {
    let update_date = NaiveDate::parse_from_str(&ep.update, "%Y-%m-%d")?;

    let episode_num: i32 = ep.epno.value.trim().parse().unwrap_or(0);

    let airdate = ep
        .airdate
        .as_ref()
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());

    let title_ja = ep
        .titles
        .iter()
        .find(|t| t.lang == "ja" || t.lang == "x-jat")
        .map(|t| t.value.clone());
    let title_en = ep
        .titles
        .iter()
        .find(|t| t.lang == "en")
        .map(|t| t.value.clone());

    let crunchyroll_id = ep.resources.and_then(|res| {
        res.resources
            .into_iter()
            .find(|r| r.resource_type == 28)
            .and_then(|r| r.externalentity)
            .and_then(|e| e.identifier)
    });

    Ok(AniDBEpisodeData::new(
        ep.id,
        update_date,
        episode_num,
        ep.epno.epno_type,
        ep.length,
        airdate,
        title_ja.as_deref(),
        title_en.as_deref(),
        ep.summary.as_deref(),
        crunchyroll_id.as_deref(),
    ))
}

/// Fetch all titles from the anidb_titles table.
async fn get_all_titles(db: &DatabaseConnection) -> Result<Vec<TitleEntry>, DbErr> {
    Ok(anidb_title::Entity::find()
        .all(db)
        .await?
        .into_iter()
        .map(TitleEntry::from)
        .collect())
}

/// Fetch English and romanized Japanese titles (lang: "en", "x-jat").
async fn get_english_titles(db: &DatabaseConnection) -> Result<Vec<TitleEntry>, DbErr> {
    Ok(anidb_title::Entity::find()
        .filter(
            Condition::any()
                .add(anidb_title::Column::Language.eq("en"))
                .add(anidb_title::Column::Language.eq("x-jat")),
        )
        .all(db)
        .await?
        .into_iter()
        .map(TitleEntry::from)
        .collect())
}

/// Find an anime_id by exact title match (case-insensitive).
/// Returns the first matching anime_id, or None if not found.
async fn find_anime_id_by_exact_title(
    db: &DatabaseConnection,
    title: &str,
) -> Result<Option<i32>, DbErr> {
    let normalized_title = title.to_lowercase();

    // Use raw SQL with LOWER() for SQLite compatibility
    let result = anidb_title::Entity::find()
        .filter(Expr::cust("LOWER(title)").eq(&normalized_title))
        .one(db)
        .await?;

    Ok(result.map(|t| t.anime_id))
}

/// Update a series row with metadata from AniDB.
/// Updates anime_type, episode_count, dates, Japanese title, description, and URL.
async fn update_series_from_anidb(
    db: &DatabaseConnection,
    id: Uuid,
    data: &AniDBSeriesData,
) -> Result<series::Model, DbErr> {
    let existing = Series::find_by_id(id)
        .one(db)
        .await?
        .ok_or_else(|| DbErr::RecordNotFound(format!("Series not found: {}", id)))?;

    let mut active_model: series::ActiveModel = existing.into();

    active_model.anidb_id = Set(Some(data.id));
    active_model.anime_type = Set(Some(data.anime_type.clone()));
    active_model.episode_count = Set(data.episode_count);
    active_model.start_date = Set(data.start_date);
    active_model.end_date = Set(data.end_date);
    active_model.title_ja = Set(data.title_ja.clone());
    active_model.description = Set(data.description.clone());
    active_model.official_url = Set(data.url.clone());
    active_model.last_fetched = Set(Some(chrono::Local::now()));

    active_model.update(db).await
}

/// Update episode rows with metadata from AniDB, matching on episode number.
/// Returns (updated, unmatched) counts.
async fn update_episodes_from_anidb(
    db: &DatabaseConnection,
    show_id: Uuid,
    anidb_episodes: &[AniDBEpisodeData],
) -> Result<(u64, u64), DbErr> {
    let anidb_map: HashMap<i32, &AniDBEpisodeData> =
        anidb_episodes.iter().map(|ep| (ep.epno, ep)).collect();

    let episodes = find_episodes_by_series(db, show_id).await?;

    let mut updated_count = 0u64;
    let mut unmatched_count = 0u64;

    for ep in episodes {
        if let Some(anidb_ep) = anidb_map.get(&ep.episode_num) {
            let mut active_model: episode::ActiveModel = ep.into();

            active_model.anidb_id = Set(Some(anidb_ep.id));
            active_model.title_ja = Set(anidb_ep.title_ja.clone());
            active_model.airdate = Set(anidb_ep.airdate);
            active_model.length = Set(anidb_ep.length);
            active_model.summary = Set(anidb_ep.summary.clone());
            active_model.crunchyroll_id = Set(anidb_ep.crunchyroll_id.clone());

            active_model.update(db).await?;
            updated_count += 1;
        } else {
            unmatched_count += 1;
        }
    }

    Ok((updated_count, unmatched_count))
}

/// Find all episodes for a given series, ordered by episode number.
async fn find_episodes_by_series(
    db: &DatabaseConnection,
    show_id: Uuid,
) -> Result<Vec<episode::Model>, DbErr> {
    Episode::find()
        .filter(episode::Column::ShowId.eq(show_id))
        .order_by_asc(episode::Column::EpisodeNum)
        .all(db)
        .await
}
