//! Public schedules and suggestions are fetched once for all browsers. Matching
//! and ranking happen here so the home feed sends no Plex inventory to AniList.
mod calendar;
pub use calendar::calendar;
mod tags;
pub use tags::suggestions;
pub(super) use tags::{sync_tags, Metadata};

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{Datelike, Utc};
use entity::{anidb_title, plex_show, prelude::TitleType, series};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QuerySelect};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use super::{anidb::normalize_title, Error, Result};
use crate::{AppState, Discovery, Pick, ShowInfo};

const SCHEDULE: &str = r#"query Schedule($now:Int!, $end:Int!, $page:Int!) {
  upcoming:Page(page:$page,perPage:50) {
    pageInfo {hasNextPage}
    airingSchedules(airingAt_greater:$now,airingAt_lesser:$end,sort:TIME) {
      episode airingAt media { id type format isAdult title {english romaji native} startDate {year} bannerImage coverImage {large} }
    }
  }
}"#;

const FEED: &str = r#"query Discovery($now:Int!, $end:Int!) {
  upcoming:Page(perPage:50) {
    pageInfo {hasNextPage}
    airingSchedules(airingAt_greater:$now,airingAt_lesser:$end,sort:TIME) {
      episode airingAt media { ...Show bannerImage }
    }
  }
  community:Page(perPage:50) {
    recommendations(sort:RATING_DESC) {
      media { id type startDate { year } title { english romaji native } }
      mediaRecommendation { ...Show }
    }
  }
  popular:Page(perPage:35) {
    media(type:ANIME,format:TV,isAdult:false,sort:TRENDING_DESC,status_in:[RELEASING,FINISHED]) { ...Show }
  }
}
fragment Show on Media {
  id type format isAdult title { english romaji native } startDate { year } coverImage { large } averageScore
}"#;

type ProfileKey = (String, Option<i32>, Option<i32>);
#[derive(Debug, Default)]
pub struct Cache {
    feed: Mutex<HomeFeed>,
    calendar: calendar::ScheduleCache,
    mappings: Mutex<Option<(Instant, Arc<Vec<Ids>>)>>,
    tags: Mutex<HashMap<String, (Instant, Vec<Value>)>>,
    profiles: Mutex<HashMap<ProfileKey, (Instant, ShowInfo)>>,
    retry: Mutex<Option<Instant>>,
}

async fn query(state: &AppState, query: &str, variables: Value) -> Option<Value> {
    if state
        .discovery
        .retry
        .lock()
        .await
        .is_some_and(|until| until > Instant::now())
    {
        return None;
    }
    let response = state
        .http
        .post("https://graphql.anilist.co")
        .timeout(Duration::from_secs(8))
        .json(&json!({"query":query,"variables":variables}))
        .send()
        .await
        .ok()?;
    if response.status().as_u16() == 429 {
        let wait = response
            .headers()
            .get("retry-after")
            .and_then(|h| h.to_str().ok())
            .and_then(|v| v.parse().ok())
            .unwrap_or(60u64)
            .clamp(1, 3600);
        *state.discovery.retry.lock().await = Some(Instant::now() + Duration::from_secs(wait));
        return None;
    }
    let mut body: Value = response.error_for_status().ok()?.json().await.ok()?;
    body.get_mut("data")
        .filter(|v| v.is_object())
        .map(Value::take)
}

fn title(media: &Value) -> Option<&str> {
    media["title"]["english"]
        .as_str()
        .or_else(|| media["title"]["romaji"].as_str())
}

// Some providers put the release year in the name as well as the metadata.
// Keep all other qualifiers (especially season and edition numbers) intact.
fn series_name(name: &str, year: Option<i64>) -> String {
    let stem = year
        .and_then(|y| name.strip_suffix(&format!(" ({y})")))
        .unwrap_or(name);
    normalize_title(stem)
}

fn names(media: &Value) -> impl Iterator<Item = String> + '_ {
    ["english", "romaji", "native"]
        .iter()
        .filter_map(|k| media["title"][k].as_str())
        .map(|title| series_name(title, media["startDate"]["year"].as_i64()))
}

fn image(value: &Value) -> Option<String> {
    let url = url::Url::parse(value.as_str()?).ok()?;
    (url.scheme() == "https" && url.host_str()?.ends_with(".anilist.co")).then(|| url.to_string())
}

fn score(media: &Value) -> Option<u8> {
    media["averageScore"]
        .as_u64()
        .filter(|v| *v <= 100)
        .map(|v| v as u8)
}

fn pick(media: &Value) -> Option<Pick> {
    if media["isAdult"] != false
        || media["type"] != "ANIME"
        || !matches!(media["format"].as_str(), Some("TV" | "ONA" | "TV_SHORT"))
    {
        return None;
    }
    Some(Pick {
        id: media["id"].as_u64()?.try_into().ok()?,
        title: title(media)?.to_string(),
        image: image(&media["coverImage"]["large"]),
        score: score(media),
        reason: String::new(),
        airing: None,
        library_id: None,
    })
}

fn rows(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

struct Owned {
    key: String,
    title: String,
    name: String,
    year: Option<i32>,
    meta: Metadata,
}

type Inventory = Vec<Owned>;

async fn inventory(state: &AppState) -> Result<Inventory> {
    use plex_show::Column;
    let shows = plex_show::Entity::find()
        .select_only()
        .columns([
            Column::RatingKey,
            Column::Title,
            Column::Year,
            Column::Discovery,
        ])
        .into_tuple::<(String, String, Option<i32>, Option<String>)>()
        .all(&state.db)
        .await?;
    Ok(shows
        .into_iter()
        .map(|(key, title, year, data)| Owned {
            key,
            name: series_name(&title, year.map(i64::from)),
            title,
            year,
            meta: Metadata::read(data.as_deref()),
        })
        .collect())
}

// A Plex series can own multiple AniList seasons. Only a unique match is
// navigable, but even duplicate copies must be excluded from suggestions.
fn owners<'a>(media: &Value, library: &'a Inventory) -> Vec<&'a Owned> {
    if let Some(id) = media["id"].as_u64().and_then(|id| u32::try_from(id).ok()) {
        let by_id = library
            .iter()
            .filter(|s| s.meta.ids.contains(&id))
            .collect::<Vec<_>>();
        if !by_id.is_empty() {
            return by_id;
        }
    }
    let year = media["startDate"]["year"].as_i64();
    let titles = names(media).collect::<Vec<_>>();
    library
        .iter()
        .filter(|s| {
            (year.is_none() || s.year.is_none() || year == s.year.map(i64::from))
                && !s.name.is_empty()
                && titles.contains(&s.name)
        })
        .collect()
}

fn matches<'a>(media: &Value, library: &'a Inventory) -> Option<&'a str> {
    match owners(media, library).as_slice() {
        [show] => Some(&show.key),
        _ => None,
    }
}

fn rank(data: &Value, library: &Inventory, now: i64) -> Discovery {
    let mut seen = HashSet::new();
    let mut scheduled = HashSet::new();
    let upcoming = rows(&data["upcoming"]["airingSchedules"])
        .filter_map(|entry| {
            let media = &entry["media"];
            let mut show = pick(media)?;
            let time = entry["airingAt"].as_i64()?;
            let number = u32::try_from(entry["episode"].as_u64()?).ok()?;
            let key = matches(media, library)?;
            if time <= now || number == 0 || !scheduled.insert(key) || !seen.insert(show.id) {
                return None;
            }
            show.airing = Some((number, time));
            show.library_id = Some(key.to_owned());
            show.image = image(&media["bannerImage"]).or(show.image);
            Some(show)
        })
        .collect();
    let mut candidates = vec![];
    for rec in rows(&data["community"]["recommendations"]) {
        let seed = &rec["media"];
        if seed["type"] != "ANIME" {
            continue;
        }
        let reason = matches(seed, library).and_then(|_| title(seed));
        candidates.push((reason.is_none() as u8, &rec["mediaRecommendation"], reason));
    }
    for media in rows(&data["popular"]["media"]) {
        candidates.push((2, media, None));
    }
    candidates.sort_by_key(|entry| entry.0);
    let recommendations = candidates
        .into_iter()
        .filter_map(|(priority, media, seed)| {
            let mut show = pick(media)?;
            if !owners(media, library).is_empty() || !seen.insert(show.id) {
                return None;
            }
            show.reason = match seed {
                Some(name) => format!("Similar to {name}"),
                None if priority == 2 => "Trending on AniList".into(),
                _ => "AniList community pick".into(),
            };
            Some(show)
        })
        .take(18)
        .collect();
    Discovery {
        upcoming,
        recommendations,
    }
}

// Page through the public week before filtering. The next 50 global
// broadcasts alone can miss a user's entire library.
async fn fetch_feed(state: &AppState, now: i64) -> Option<Value> {
    let mut data = query(state, FEED, json!({"now":now,"end":now+7*86400})).await?;
    let mut more = data["upcoming"]["pageInfo"]["hasNextPage"] == true;
    for page in 2..=10 {
        if !more {
            break;
        }
        let Some(next) = query(
            state,
            SCHEDULE,
            json!({"now":now,"end":now+7*86400,"page":page}),
        )
        .await
        else {
            break;
        };
        more = next["upcoming"]["pageInfo"]["hasNextPage"] == true;
        if let Some(entries) = data["upcoming"]["airingSchedules"].as_array_mut() {
            entries.extend(rows(&next["upcoming"]["airingSchedules"]).cloned());
        }
    }
    Some(data)
}

const RETRY_DELAY: Duration = Duration::from_secs(60);

#[derive(Debug, Default)]
struct HomeFeed {
    data: Arc<Value>,
    expires: Option<Instant>,
    webhook_after: Option<Instant>,
}

impl HomeFeed {
    // The caller holds the shared feed lock across the fetch. A second browser
    // or a burst of notifications can reuse the result, even on failure.
    async fn update(
        &mut self,
        ttl: Duration,
        webhook: bool,
        fetch: impl std::future::Future<Output = Option<Value>>,
    ) {
        let deadline = if webhook {
            self.webhook_after
        } else {
            self.expires
        };
        if deadline.is_some_and(|until| until > Instant::now()) {
            return;
        }
        let next = fetch.await;
        let now = Instant::now();
        let complete = next.as_ref().is_some_and(|v| {
            v["upcoming"]["airingSchedules"].is_array()
                && v["community"]["recommendations"].is_array()
                && v["popular"]["media"].is_array()
        });
        // A partial GraphQL response is usable on a cold start, but should
        // never displace a complete feed.
        if complete || self.data.is_null() {
            self.data = Arc::new(next.unwrap_or_default());
        }
        self.expires = Some(now + if complete { ttl } else { RETRY_DELAY });
        if webhook || !complete {
            self.webhook_after = Some(now + RETRY_DELAY);
        }
    }
}

async fn feed(state: &AppState, webhook: bool) -> Arc<Value> {
    let mut feed = state.discovery.feed.lock().await;
    feed.update(
        Duration::from_secs(state.settings.home_ttl_seconds),
        webhook,
        fetch_feed(state, Utc::now().timestamp()),
    )
    .await;
    feed.data.clone()
}

pub(super) async fn refresh_home(state: &AppState) {
    feed(state, true).await;
}

pub async fn home(state: &AppState) -> Result<Discovery> {
    let data = feed(state, false).await;
    // A Plex sync may have finished while waiting for AniList.
    let library = inventory(state).await?;
    Ok(rank(&data, &library, Utc::now().timestamp()))
}

#[derive(Default, Copy, Clone, Debug, Deserialize)]
struct TvdbNumber {
    tvdb: Option<i32>,
}

#[derive(Default, Copy, Clone, Debug, Deserialize)]
enum Format {
    #[serde(rename = "TV")]
    Tv,
    #[serde(rename = "ONA")]
    Ona,
    #[serde(rename = "OVA")]
    Ova,
    #[default]
    #[serde(other)]
    Other,
}

#[derive(Default, Copy, Clone, Debug, Deserialize)]
struct Ids {
    anidb_id: Option<i32>,
    anilist_id: Option<u32>,
    kitsu_id: Option<u32>,
    mal_id: Option<u32>,
    livechart_id: Option<u32>,
    tvdb_id: Option<u32>,
    season: Option<TvdbNumber>,
    episode_offset: Option<TvdbNumber>,
    #[serde(rename = "type", default)]
    format: Option<Format>,
}

async fn mappings(state: &AppState) -> Arc<Vec<Ids>> {
    let mut cache = state.discovery.mappings.lock().await;
    if cache
        .as_ref()
        .is_none_or(|(until, _)| *until <= Instant::now())
    {
        let download = async {
            state.http.get("https://raw.githubusercontent.com/Fribb/anime-lists/master/anime-list-full.json")
                .timeout(Duration::from_secs(8)).send().await?.error_for_status()?.json::<Vec<Ids>>().await
        }.await;
        let (ttl, map) = match download {
            Ok(records) if !records.is_empty() => (86400, Arc::new(records)),
            _ => (300, cache.take().map(|(_, map)| map).unwrap_or_default()),
        };
        *cache = Some((Instant::now() + Duration::from_secs(ttl), map));
    }
    cache.as_ref().unwrap().1.clone()
}

async fn ids(state: &AppState, aid: Option<i32>) -> Ids {
    let Some(_) = aid else { return Ids::default() };
    mappings(state)
        .await
        .iter()
        .find(|record| record.anidb_id == aid)
        .copied()
        .unwrap_or(Ids {
            anidb_id: aid,
            ..Default::default()
        })
}

fn choose<'a>(data: &'a Value, ids: Ids, name: &str, year: Option<i32>) -> Option<&'a Value> {
    let mut candidates = rows(&data["Page"]["media"]).filter(|m| {
        if let Some(id) = ids.anilist_id {
            return m["id"] == id;
        }
        if let Some(id) = ids.mal_id {
            return m["idMal"] == id;
        }
        matches!(
            m["format"].as_str(),
            Some("TV" | "TV_SHORT" | "ONA" | "OVA")
        ) && year.is_none_or(|y| m["startDate"]["year"] == y)
            && names(m).any(|n| n == name)
    });
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

async fn lookup(state: &AppState, title: &str, year: Option<i32>, aid: Option<i32>) -> ShowInfo {
    let mut ids = ids(state, aid).await;
    let fields = r#"query Show($id:Int,$mal:Int,$name:String) {
      Page(perPage:10) { media(id:$id,idMal:$mal,search:$name,type:ANIME, isAdult:false) {
        id idMal title { english romaji native } format startDate { year }
        coverImage { large } averageScore genres studios(isMain:true) {nodes {name}} description(asHtml:false)
      } }
    }"#;
    let vars = if let Some(id) = ids.anilist_id {
        json!({"id":id})
    } else if let Some(mal) = ids.mal_id {
        json!({"mal":mal})
    } else {
        json!({"name":title})
    };
    let mut info = ShowInfo::default();
    let data = query(state, fields, vars).await.unwrap_or_default();
    if let Some(media) = choose(&data, ids, &series_name(title, year.map(i64::from)), year) {
        ids.anilist_id = media["id"].as_u64().and_then(|id| id.try_into().ok());
        ids.mal_id = media["idMal"]
            .as_u64()
            .and_then(|id| id.try_into().ok())
            .or(ids.mal_id);
        info.score = score(media);
        info.image = image(&media["coverImage"]["large"]);
        info.genres = rows(&media["genres"])
            .filter_map(|v| v.as_str().map(String::from))
            .take(4)
            .collect();
        info.studio = media["studios"]["nodes"][0]["name"]
            .as_str()
            .map(String::from);
        if let Some(text) = media["description"].as_str() {
            let plain = scraper::Html::parse_fragment(text)
                .root_element()
                .text()
                .collect::<Vec<_>>()
                .join(" ");
            let summary = plain
                .split("(Source:")
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !summary.is_empty() {
                info.description = Some(summary);
            }
        }
    }
    for (label, base, id) in [
        (
            "AniDB",
            "https://anidb.net/anime/",
            ids.anidb_id.and_then(|v| v.try_into().ok()),
        ),
        ("AniList", "https://anilist.co/anime/", ids.anilist_id),
        ("MyAnimeList", "https://myanimelist.net/anime/", ids.mal_id),
        ("Kitsu", "https://kitsu.app/anime/", ids.kitsu_id),
        (
            "LiveChart",
            "https://www.livechart.me/anime/",
            ids.livechart_id,
        ),
    ] {
        if let Some(id) = id.filter(|id| *id > 0) {
            info.links.push((label.to_owned(), format!("{base}{id}")));
        }
    }
    if ids.anilist_id.is_none() && ids.mal_id.is_none() {
        let search: String = url::form_urlencoded::byte_serialize(title.as_bytes()).collect();
        info.links.push((
            "Search AniList".into(),
            format!("https://anilist.co/search/anime?search={search}"),
        ));
        info.links.push((
            "Search MyAnimeList".into(),
            format!("https://myanimelist.net/anime.php?q={search}"),
        ));
    }
    info
}

pub async fn info(state: &AppState, id: &str) -> Result<ShowInfo> {
    let mut title = None;
    let mut year = None;
    let mut aid = None;
    let slug = if let Some(key) = id.strip_prefix("guide:") {
        Some(key.to_owned())
    } else {
        let show = plex_show::Entity::find_by_id(id)
            .one(&state.db)
            .await?
            .ok_or(Error("Unknown series"))?;
        title = Some(show.title);
        year = show.year;
        show.slug
    };
    let guide = match slug {
        Some(key) => {
            series::Entity::find()
                .filter(series::Column::Slug.eq(key))
                .one(&state.db)
                .await?
        }
        None => None,
    };
    if let Some(guide) = guide {
        if title.is_none()
            || title
                .as_ref()
                .is_some_and(|n| normalize_title(n) == normalize_title(&guide.title))
        {
            aid = guide.anidb_id;
        }
        title.get_or_insert(guide.title);
        year = year.or_else(|| guide.start_date.map(|d| d.year()));
    }
    let title = title.ok_or(Error("Unknown guide"))?;
    let name = series_name(&title, year.map(i64::from));
    if aid.is_none() {
        let mut candidates = anidb_title::Entity::find()
            .select_only()
            .column(anidb_title::Column::AnimeId)
            .filter(anidb_title::Column::NormalizedTitle.eq(&name))
            .filter(anidb_title::Column::TitleType.ne(TitleType::Short))
            .distinct()
            .into_tuple::<i32>()
            .all(&state.db)
            .await?;
        if candidates.len() == 1 {
            aid = candidates.pop();
        }
    }
    let key = (name, year, aid);
    let mut profiles = state.discovery.profiles.lock().await;
    profiles.retain(|_, (until, _)| *until > Instant::now());
    if let Some((_, info)) = profiles.get(&key) {
        return Ok(info.clone());
    }
    drop(profiles);
    let info = lookup(state, &title, year, aid).await;
    let mut profiles = state.discovery.profiles.lock().await;
    let ttl = if info.image.is_some() { 21600 } else { 120 };
    profiles.insert(
        key,
        (Instant::now() + Duration::from_secs(ttl), info.clone()),
    );
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(key: &str, name: &str, year: i32) -> Owned {
        Owned {
            key: key.into(),
            name: normalize_title(name),
            title: name.into(),
            year: Some(year),
            meta: Metadata::default(),
        }
    }

    fn anime(id: u32, name: &str) -> Value {
        json!({"id":id,"format":"TV","type":"ANIME","title":{"english":name},
               "isAdult":false,"startDate":{"year":2011},"averageScore":88})
    }

    #[tokio::test]
    async fn home_cache_reuses_raw_results_and_throttles_early_refreshes() {
        let mut feed = HomeFeed::default();
        let ttl = Duration::from_secs(1800);
        let data = |id| {
            json!({
                "upcoming":{"airingSchedules":[]}, "community":{"recommendations":[]},
                "popular":{"media":[anime(id, "Example")]}
            })
        };
        feed.update(ttl, false, async { Some(data(1)) }).await;
        feed.update(ttl, false, async { panic!("cache hit") }).await;
        assert_eq!(rank(&feed.data, &vec![], 0).recommendations[0].id, 1);
        let library = vec![owned("42", "Example", 2011)];
        assert!(rank(&feed.data, &library, 0).recommendations.is_empty());

        feed.update(ttl, true, async { Some(data(2)) }).await;
        feed.update(ttl, true, async { panic!("duplicate webhook") })
            .await;
        assert_eq!(*feed.data, data(2));
        feed.expires = Some(Instant::now());
        feed.update(ttl, false, async { None }).await;
        feed.update(ttl, false, async { panic!("retry too soon") })
            .await;
        assert_eq!(*feed.data, data(2));
        feed.expires = Some(Instant::now());
        feed.update(ttl, false, async { Some(data(3)) }).await;
        assert_eq!(*feed.data, data(3));
        let partial = json!({"upcoming":{"airingSchedules":[]}});
        feed.expires = Some(Instant::now());
        feed.update(ttl, false, async { Some(partial.clone()) })
            .await;
        assert_eq!(*feed.data, data(3));
        let mut cold = HomeFeed::default();
        cold.update(ttl, false, async { Some(partial.clone()) })
            .await;
        assert_eq!(*cold.data, partial);
    }

    #[test]
    fn schedule_excludes_expired_and_duplicate_broadcasts() {
        let mut media = anime(11, "Example");
        media["coverImage"] = json!({"large":"https://s4.anilist.co/cover"});
        media["bannerImage"] = json!("https://s4.anilist.co.example.org/image");
        let data = json!({"upcoming":{"airingSchedules":[
            {"airingAt":10,"episode":1,"media":media},
            {"airingAt":12,"episode":2,"media":media},
            {"airingAt":15,"episode":3,"media":media},
            {"airingAt":18,"episode":4,"media":null}
        ]}});
        let library = vec![owned("12", "Example", 2011)];
        let feed = rank(&data, &library, 10);
        assert_eq!(feed.upcoming.len(), 1);
        assert_eq!(feed.upcoming[0].airing, Some((2, 12)));
        assert_eq!(feed.upcoming[0].library_id.as_deref(), Some("12"));
        assert_eq!(
            feed.upcoming[0].image.as_deref(),
            Some("https://s4.anilist.co/cover")
        );
    }

    #[test]
    fn upcoming_requires_one_owned_series_and_groups_split_seasons() {
        let mut show = owned("12", "Local Title", 2011);
        show.meta.ids = vec![10, 19, 25];
        let library = vec![show];
        let data = json!({"upcoming":{"airingSchedules":[
            {"airingAt":11,"episode":5,"media":anime(88,"Not owned")},
            {"airingAt":12,"episode":2,"media":anime(19,"Season Two")},
            {"airingAt":15,"episode":1,"media":anime(25,"Season Three")}
        ]}});
        assert!(rank(&data, &vec![], 1).upcoming.is_empty());
        let upcoming = rank(&data, &library, 1).upcoming;
        assert_eq!(upcoming.len(), 1);
        assert_eq!(upcoming[0].library_id.as_deref(), Some("12"));
        assert_eq!(upcoming[0].airing, Some((2, 12)));
        let duplicate = vec![owned("7", "Example", 2011), owned("9", "Example", 2011)];
        assert!(matches(&anime(11, "Example"), &duplicate).is_none());
    }

    #[test]
    fn prioritize_library_neighbors_and_exclude_owned_editions() {
        let library = vec![owned("11", "Hunter × Hunter", 2011)];
        let seed = anime(1, "Hunter × Hunter (2011)");
        let other = anime(2, "Other");
        let mut original = anime(5, "Hunter x Hunter");
        original["startDate"]["year"] = json!(1999);
        let data = json!({"community":{"recommendations":[
            {"media":other,"mediaRecommendation":seed},
            {"media":other,"mediaRecommendation":anime(4,"Community")},
            {"media":seed,"mediaRecommendation":anime(3,"Related")},
            {"media":seed,"mediaRecommendation":anime(3,"Related")}
        ]},"popular":{"media":[original,{"type":"MANGA"},null]}});
        let results = rank(&data, &library, 1).recommendations;
        assert_eq!(results.iter().map(|m| m.id).collect::<Vec<_>>(), [3, 4, 5]);
        assert!(results[0].reason.contains("Hunter"));
    }

    #[test]
    fn ambiguous_title_search_requires_a_year_or_id() {
        let mut remake = anime(9, "Example");
        remake["startDate"]["year"] = json!(2024);
        let body = json!({"Page":{"media":[anime(8,"Example"),remake]}});
        assert!(choose(&body, Ids::default(), "example", None).is_none());
        assert_eq!(
            choose(&body, Ids::default(), "example", Some(2011)).unwrap()["id"],
            8
        );
        assert_eq!(
            choose(
                &body,
                Ids {
                    anilist_id: Some(9),
                    ..Default::default()
                },
                "alias",
                None
            )
            .unwrap()["id"],
            9
        );
        assert!(choose(&body, Ids::default(), "other", Some(2011)).is_none());
    }
}
