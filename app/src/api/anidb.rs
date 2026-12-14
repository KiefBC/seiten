use chrono::NaiveDate;
use leptos::prelude::*;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, DbErr, EntityTrait, QueryFilter, Set,
    TransactionTrait,
};
use serde::Deserialize;
use std::collections::HashMap;

use ::entity::{episode, prelude::*, series};

use crate::AppState;

/// Root anime element from AniDB HTTP API response
#[derive(Debug, Deserialize)]
struct AnimeXML {
    #[serde(rename = "@id")]
    id: i32,
    #[serde(rename = "type")]
    anime_type: Option<String>,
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
    #[serde(rename = "@lang", alias = "@xml:lang")]
    lang: String,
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
    epno: EpisodeNumXML,
    length: Option<i32>,
    airdate: Option<String>,
    #[serde(rename = "title", default)]
    titles: Vec<TitleXML>,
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

pub fn normalize_title(title: &str) -> String {
    title
        .to_lowercase()
        .replace('×', "x")
        .replace(['’', '\''], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) async fn catalog(db: &DatabaseConnection) -> Result<super::matching::Catalog, DbErr> {
    use ::entity::anidb_title::Column;
    use sea_orm::QuerySelect;
    let mut catalog = super::matching::Catalog::default();
    let titles = AnidbTitle::find()
        .select_only()
        .columns([Column::AnimeId, Column::Title, Column::TitleType])
        .into_tuple::<(i32, String, TitleType)>()
        .all(db)
        .await?;
    for (id, name, kind) in titles {
        if kind == TitleType::Short {
            catalog.add_short(&name, id);
        } else {
            catalog.add_title(&name, id);
        }
    }
    Ok(catalog)
}

pub(super) async fn enrich(state: &AppState, show: &series::Model) -> Result<(), ServerFnError> {
    let Some(aid) = show.anidb_id else {
        return Ok(());
    };
    let client = std::env::var("ANIDB_CLIENT_ID").unwrap_or_default();
    if client.trim().is_empty() || show.anime_type.is_some() {
        return Ok(());
    }
    let version = std::env::var("ANIDB_CLIENT_VERSION").unwrap_or_else(|_| "1".into());
    let mut gate = state.anidb_requests.lock().await;
    tokio::time::sleep_until(*gate).await;
    let response = state
        .http
        .get("http://api.anidb.net:9001/httpapi")
        .query(&[
            ("client", client.as_str()),
            ("clientver", &version),
            ("protover", "1"),
            ("request", "anime"),
            ("aid", &aid.to_string()),
        ])
        .send()
        .await;
    *gate = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    drop(gate);
    let xml = response?.error_for_status()?.text().await?;
    let data = parse_anidb_xml(&xml)?;
    if data.id != aid {
        return Err(ServerFnError::ServerError("Unexpected AniDB ID".into()));
    }
    let _writer = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let mut series: series::ActiveModel = show.clone().into();
    series.anime_type = Set(data.anime_type);
    series.start_date = Set(date(data.startdate));
    series.end_date = Set(date(data.enddate));
    series.title_ja = Set(data.titles.and_then(|titles| japanese(&titles.titles)));
    series.description = Set(data.description);
    series.official_url = Set(data.url);
    series.update(&tx).await?;

    let mut by_number = regular_episodes(data.episodes);
    let rows = Episode::find()
        .filter(episode::Column::ShowId.eq(show.id))
        .all(&tx)
        .await?;
    for ep in rows {
        let Some(metadata) = by_number.remove(&ep.episode_num) else {
            continue;
        };
        let airdate = date(metadata.airdate);
        if matches!((ep.airdate,airdate), (Some(a),Some(b)) if a!=b) {
            continue;
        }
        let mut row: episode::ActiveModel = ep.into();
        row.anidb_id = Set(Some(metadata.id));
        row.title_ja = Set(japanese(&metadata.titles));
        if airdate.is_some() {
            row.airdate = Set(airdate);
        }
        row.length = Set(metadata.length);
        row.summary = Set(metadata.summary);
        row.crunchyroll_id = Set(metadata.resources.and_then(|r| {
            r.resources
                .into_iter()
                .find(|r| r.resource_type == 28)?
                .externalentity?
                .identifier
        }));
        row.update(&tx).await?;
    }
    super::identity::sync_guide(&tx, show, HashMap::new()).await?;
    tx.commit().await?;
    Ok(())
}

fn date(value: Option<String>) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(&value?, "%Y-%m-%d").ok()
}

fn japanese(titles: &[TitleXML]) -> Option<String> {
    titles
        .iter()
        .find(|t| t.lang == "ja")
        .or_else(|| titles.iter().find(|t| t.lang == "x-jat"))
        .map(|t| t.value.clone())
}

fn regular_episodes(data: Option<EpisodesXML>) -> HashMap<i32, EpisodeXML> {
    data.into_iter()
        .flat_map(|d| d.episodes)
        .filter(|ep| ep.epno.epno_type == 1)
        .filter_map(|ep| {
            Some((
                ep.epno
                    .value
                    .trim()
                    .parse::<i32>()
                    .ok()
                    .filter(|n| *n > 0)?,
                ep,
            ))
        })
        .collect()
}

fn parse_anidb_xml(xml: &str) -> Result<AnimeXML, ServerFnError> {
    Ok(quick_xml::de::from_str(xml)?)
}

#[test]
fn parses_metadata_and_excludes_specials() {
    let anime = parse_anidb_xml(
        r#"<anime id="42"><titles><title xml:lang="ja" type="official">正典</title></titles>
        <episodes><episode id="101"><epno type="1">1</epno><length>24</length></episode>
        <episode id="102"><epno type="2">S1</epno></episode></episodes></anime>"#,
    )
    .unwrap();
    assert_eq!(
        japanese(&anime.titles.unwrap().titles).as_deref(),
        Some("正典")
    );
    let episodes = regular_episodes(anime.episodes);
    assert_eq!(episodes.len(), 1);
    assert_eq!(episodes[&1].length, Some(24));
    assert!(parse_anidb_xml("<error>Rate limited</error>").is_err());
}
