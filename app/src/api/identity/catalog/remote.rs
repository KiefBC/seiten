//! Requests are built from validated public IDs only. Never follow a provider's
//! URL with authentication attached, including redirects and page cursors.
use super::*;
use serde_json::Value;
use std::time::Duration;
use tokio::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Provider {
    Maze,
    Tvdb,
    Tmdb,
    FillerLists,
}
impl Provider {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Maze => "tvmaze",
            Self::Tvdb => "tvdb",
            Self::Tmdb => "tmdb",
            Self::FillerLists => "fillerlists",
        }
    }
    pub(super) fn order(self) -> &'static str {
        match self {
            Self::Maze => "aired",
            Self::Tvdb => "official",
            Self::Tmdb => "season",
            Self::FillerLists => "Japanese broadcast",
        }
    }
    pub(super) fn enabled(self) -> bool {
        let key = match self {
            Self::Maze => "SEITEN_TVMAZE",
            Self::Tvdb => "SEITEN_TVDB",
            Self::Tmdb => "SEITEN_TMDB",
            Self::FillerLists => "SEITEN_FILLERLISTS",
        };
        std::env::var(key).as_deref() == Ok("1")
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(super) enum Failure {
    Missing,
    Unsupported,
    Partial,
    Conflict,
    Deleted,
    Auth,
    Offline,
    Throttled,
    Invalid,
}
impl Failure {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Missing => "No matching record",
            Self::Unsupported => "Order unavailable",
            Self::Partial => "Incomplete response",
            Self::Conflict => "Conflicting identifiers or positions",
            Self::Deleted => "Provider reported a deletion",
            Self::Auth => "Authorization unavailable",
            Self::Offline => "Provider unavailable",
            Self::Throttled => "Rate limited",
            Self::Invalid => "Invalid response",
        }
    }
}
type Result<T> = std::result::Result<T, Failure>;
pub(super) trait Transport {
    async fn get(&mut self, provider: Provider, path: &str) -> Result<Value>;
}

pub(super) struct Http<'a> {
    pub client: &'a reqwest::Client,
    pub tvdb_token: Option<String>,
    pub next: BTreeMap<&'static str, Instant>,
    pub paused: BTreeMap<Provider, Failure>,
}

pub(super) fn maze_redirect(url: &str) -> Result<u64> {
    let id = url
        .strip_prefix("https://api.tvmaze.com/shows/")
        .ok_or(Failure::Invalid)?;
    id.parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == id)
        .ok_or(Failure::Invalid)
}
// Exchange an optional key once per sync. Never persist a response or
// follow an authentication redirect. An explicit bearer takes precedence.
fn login_token(body: &Value) -> Result<String> {
    body["data"]["token"]
        .as_str()
        .filter(|v| {
            body["status"] == "success" && !v.is_empty() && v.bytes().all(|b| b.is_ascii_graphic())
        })
        .map(str::to_owned)
        .ok_or(Failure::Auth)
}
#[test]
fn login_requires_a_successful_token_response() {
    use serde_json::json;
    assert_eq!(
        login_token(&json!({"status":"success","data":{"token":"a.b.c"}})).unwrap(),
        "a.b.c"
    );
    for v in [
        json!({"status":"error","data":{"token":"a.b.c"}}),
        json!({"status":"success","data":{"token":""}}),
        json!({"status":"success","data":{"token":"x\ny"}}),
    ] {
        assert_eq!(login_token(&v), Err(Failure::Auth));
    }
}
async fn tvdb_login(client: &reqwest::Client) -> Result<String> {
    let key = std::env::var("SEITEN_TVDB_API_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Failure::Auth)?;
    let mut body = serde_json::json!({"apikey":key});
    if let Ok(pin) = std::env::var("SEITEN_TVDB_PIN") {
        if !pin.is_empty() {
            body["pin"] = Value::String(pin);
        }
    }
    let mut res = client
        .post("https://api4.thetvdb.com/v4/login")
        .json(&body)
        .send()
        .await
        .map_err(|_| Failure::Offline)?;
    if res.status().as_u16() == 429 {
        return Err(Failure::Throttled);
    }
    if res.status().is_server_error() {
        return Err(Failure::Offline);
    }
    if !res.status().is_success() || !crate::api::json_response(&res) {
        return Err(Failure::Auth);
    }
    let mut bytes = Vec::new();
    while let Some(part) = res.chunk().await.map_err(|_| Failure::Partial)? {
        if bytes.len() + part.len() > 65536 {
            return Err(Failure::Invalid);
        }
        bytes.extend_from_slice(&part);
    }
    login_token(&serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid)?)
}
impl Transport for Http<'_> {
    async fn get(&mut self, provider: Provider, path: &str) -> Result<Value> {
        if let Some(f) = self.paused.get(&provider) {
            return Err(*f);
        }
        let (base, credential) = match provider {
            Provider::Maze => ("https://api.tvmaze.com", None),
            Provider::FillerLists => ("https://fillerlists.com/api/v1", None),
            Provider::Tvdb => ("https://api4.thetvdb.com/v4", Some("SEITEN_TVDB_TOKEN")),
            Provider::Tmdb => ("https://api.themoviedb.org/3", Some("SEITEN_TMDB_TOKEN")),
        };
        let mut req = self
            .client
            .get(format!("{base}{path}"))
            .timeout(Duration::from_secs(12));
        if let Some(var) = credential {
            if let Some(token) = std::env::var(var).ok().filter(|s| !s.trim().is_empty()) {
                req = req.bearer_auth(token);
            } else if provider == Provider::Tvdb {
                if self.tvdb_token.is_none() {
                    self.tvdb_token = Some(tvdb_login(self.client).await.inspect_err(|e| {
                        self.paused.insert(provider, *e);
                    })?);
                }
                req = req.bearer_auth(self.tvdb_token.as_deref().ok_or(Failure::Auth)?);
            } else {
                return Err(Failure::Auth);
            }
        }
        if let Some(when) = self.next.get(provider.name()) {
            if when.saturating_duration_since(Instant::now()) > Duration::from_secs(2) {
                return Err(Failure::Throttled);
            }
            tokio::time::sleep_until(*when).await;
        }
        self.next
            .insert(provider.name(), Instant::now() + Duration::from_millis(600));
        let mut response = req.send().await.map_err(|_| {
            self.paused.insert(provider, Failure::Offline);
            Failure::Offline
        })?;
        match response.status().as_u16() {
            301 if provider == Provider::Maze && path.starts_with("/lookup/shows?") => {
                let dest = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or(Failure::Invalid)?;
                return Ok(serde_json::json!({"id":maze_redirect(dest)?}));
            }
            200 if crate::api::json_response(&response) => {}
            401 | 403 => {
                self.paused.insert(provider, Failure::Auth);
                return Err(Failure::Auth);
            }
            404 => return Err(Failure::Missing),
            429 => {
                let wait = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.parse::<u32>().ok())
                    .unwrap_or(3600);
                self.next.insert(
                    provider.name(),
                    Instant::now() + Duration::from_secs(u64::from(wait.max(60))),
                );
                self.paused.insert(provider, Failure::Throttled);
                return Err(Failure::Throttled);
            }
            500..=599 => {
                self.paused.insert(provider, Failure::Offline);
                return Err(Failure::Offline);
            }
            _ => return Err(Failure::Invalid),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Failure::Partial)? {
            if bytes.len() + chunk.len() > 16 * 1024 * 1024 {
                return Err(Failure::Partial);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| Failure::Invalid)
    }
}

fn id(v: &Value) -> Result<String> {
    v.as_u64()
        .filter(|n| *n > 0)
        .map(|n| n.to_string())
        .ok_or(Failure::Invalid)
}
fn list(v: &Value) -> Result<&Vec<Value>> {
    v.as_array().ok_or(Failure::Partial)
}
fn date(v: &Value) -> Option<chrono::NaiveDate> {
    v.as_str()?.parse().ok()
}
fn number(v: &Value) -> Result<i32> {
    v.as_i64()
        .and_then(|x| x.try_into().ok())
        .filter(|x| *x >= 0)
        .ok_or(Failure::Invalid)
}

#[derive(Debug)]
pub(super) struct Listing {
    pub id: String,
    pub year: Option<i32>,
    pub episodes: Vec<RemoteEpisode>,
}
#[derive(Debug)]
pub(super) struct RemoteEpisode {
    pub id: String,
    pub season: i32,
    pub number: i32,
    pub title: String,
    pub date: Option<chrono::NaiveDate>,
}
fn episode(row: &Value, provider: Provider) -> Result<Option<RemoteEpisode>> {
    let (season, num, air) = match provider {
        Provider::Maze => {
            if row["type"].as_str() != Some("regular") {
                return Ok(None);
            }
            ("season", "number", "airdate")
        }
        Provider::Tvdb => {
            if row["isMovie"].as_i64().is_some_and(|n| n != 0) {
                return Ok(None);
            }
            ("seasonNumber", "number", "aired")
        }
        Provider::Tmdb => ("season_number", "episode_number", "air_date"),
        Provider::FillerLists => return Err(Failure::Unsupported),
    };
    let number = number(&row[num])?;
    if number == 0 {
        return Ok(None);
    }
    Ok(Some(RemoteEpisode {
        id: id(&row["id"])?,
        season: self::number(&row[season])?,
        number,
        title: row["name"].as_str().unwrap_or_default().to_owned(),
        date: date(&row[air]),
    }))
}

// Rebuild each request locally. Missing pagination metadata is not proof of completion.
fn more(body: &Value, page: usize, count: usize) -> Result<bool> {
    if body["status"] != "success" {
        return Err(Failure::Invalid);
    }
    let links = &body["links"];
    let total = links["total_items"].as_u64();
    match links.get("next") {
        Some(Value::String(next)) if !next.is_empty() => {
            let url = url::Url::parse(next).map_err(|_| Failure::Partial)?;
            if url.scheme() != "https"
                || url.host_str() != Some("api4.thetvdb.com")
                || !url
                    .query_pairs()
                    .any(|(k, v)| k == "page" && v == (page + 1).to_string())
                || total.is_some_and(|t| count as u64 >= t)
            {
                return Err(Failure::Partial);
            }
            Ok(true)
        }
        None if total.is_none() => Err(Failure::Partial),
        Some(Value::Null | Value::String(_)) | None if total.is_none_or(|t| t == count as u64) => {
            Ok(false)
        }
        _ => Err(Failure::Partial),
    }
}

pub(super) async fn lookup(
    api: &mut impl Transport,
    provider: Provider,
    series: &Series,
    changes: &Changes,
) -> Result<Listing> {
    use chrono::Datelike;
    let tv = series.unique("tvdb")?;
    let imdb = series.unique("imdb")?;
    let mut result = Listing {
        id: String::new(),
        year: None,
        episodes: vec![],
    };
    match provider {
        Provider::FillerLists => return Err(Failure::Unsupported),
        Provider::Maze => {
            let mut chosen = series.unique("tvmaze")?.map(str::to_owned);
            if chosen.is_none() {
                let mut keys = vec![];
                if let Some(key) = tv {
                    keys.push(format!("thetvdb={key}"))
                }
                if let Some(key) = imdb {
                    keys.push(format!("imdb={key}"))
                }
                if keys.is_empty() {
                    keys.extend(series.aliases.iter().map(|v| format!("thetvdb={v}")))
                }
                for key in keys {
                    match api.get(provider, &format!("/lookup/shows?{key}")).await {
                        Err(Failure::Missing) => continue,
                        other => {
                            chosen = Some(id(&other?["id"])?);
                            break;
                        }
                    }
                }
            }
            let key = chosen.ok_or(Failure::Missing)?;
            let show = api.get(provider, &format!("/shows/{key}")).await?;
            if id(&show["id"])? != key
                || tv
                    .zip(show["externals"]["thetvdb"].as_u64())
                    .is_some_and(|(a, b)| a != b.to_string())
                || imdb
                    .zip(show["externals"]["imdb"].as_str())
                    .is_some_and(|(a, b)| a != b)
            {
                return Err(Failure::Conflict);
            }
            result.id = key.clone();
            result.year = date(&show["premiered"]).map(|d| d.year());
            let rows = api
                .get(provider, &format!("/shows/{key}/episodes?specials=1"))
                .await?;
            for row in list(&rows)? {
                if let Some(ep) = episode(row, provider)? {
                    result.episodes.push(ep)
                }
            }
        }
        Provider::Tvdb => {
            let original = tv
                .or_else(|| series.aliases.first().map(String::as_str))
                .ok_or(Failure::Missing)?;
            let mut key = changes
                .resolve("series", original)?
                .unwrap_or_else(|| original.to_owned());
            let mut count = 0;
            for page in 0..50 {
                let mut body = api
                    .get(
                        provider,
                        &format!("/series/{key}/episodes/official?page={page}"),
                    )
                    .await;
                if page == 0 && tv.is_none() && matches!(body, Err(Failure::Missing)) {
                    for alias in &series.aliases {
                        if alias == &key {
                            continue;
                        }
                        key = changes
                            .resolve("series", alias)?
                            .unwrap_or_else(|| alias.clone());
                        body = api
                            .get(provider, &format!("/series/{key}/episodes/official?page=0"))
                            .await;
                        if !matches!(body, Err(Failure::Missing)) {
                            break;
                        }
                    }
                }
                let body = body?;
                let show = &body["data"]["series"];
                if id(&show["id"])? != key {
                    return Err(Failure::Conflict);
                }
                let year = date(&show["firstAired"])
                    .map(|d| d.year())
                    .or_else(|| show["year"].as_str()?.parse().ok());
                if page != 0 && year != result.year {
                    return Err(Failure::Partial);
                }
                result.year = year;
                result.id = key.clone();
                let rows = list(&body["data"]["episodes"])?;
                if rows.is_empty() {
                    return Err(if page == 0 {
                        Failure::Unsupported
                    } else {
                        Failure::Partial
                    });
                }
                count += rows.len();
                for row in rows {
                    if id(&row["seriesId"])? != key {
                        return Err(Failure::Conflict);
                    }
                    if let Some(ep) = episode(row, provider)? {
                        result.episodes.push(ep)
                    }
                }
                if !more(&body, page, count)? {
                    break;
                }
                if page == 49 {
                    return Err(Failure::Partial);
                }
            }
        }
        Provider::Tmdb => {
            let direct = series.unique("tmdb")?;
            let key = if let Some((source, external)) = tv
                .map(|v| ("tvdb_id", v))
                .or_else(|| imdb.map(|v| ("imdb_id", v)))
            {
                let found = api
                    .get(
                        provider,
                        &format!("/find/{external}?external_source={source}"),
                    )
                    .await?;
                let records = list(&found["tv_results"])?;
                if records.is_empty() {
                    return Err(Failure::Missing);
                }
                let [record] = records.as_slice() else {
                    return Err(Failure::Conflict);
                };
                let key = id(&record["id"])?;
                if direct.is_some_and(|d| d != key) {
                    return Err(Failure::Conflict);
                }
                key
            } else {
                direct.ok_or(Failure::Missing)?.to_owned()
            };
            let show = api.get(provider, &format!("/tv/{key}")).await?;
            if id(&show["id"])? != key {
                return Err(Failure::Conflict);
            }
            result.year = date(&show["first_air_date"]).map(|d| d.year());
            result.id = key.clone();
            let seasons: BTreeSet<_> = series
                .items
                .values()
                .filter_map(|i| i.position.map(|p| p.0))
                .collect();
            if seasons.len() > 100 {
                return Err(Failure::Partial);
            }
            for season in seasons {
                let body = api
                    .get(provider, &format!("/tv/{key}/season/{season}"))
                    .await?;
                if number(&body["season_number"])? != season {
                    return Err(Failure::Conflict);
                }
                let rows = list(&body["episodes"])?;
                if rows.is_empty() {
                    return Err(Failure::Partial);
                }
                for row in rows {
                    if let Some(ep) = episode(row, provider)? {
                        if ep.season != season || id(&row["show_id"])? != key {
                            return Err(Failure::Conflict);
                        }
                        result.episodes.push(ep)
                    }
                }
            }
        }
    }
    if result.episodes.is_empty() {
        return Err(Failure::Unsupported);
    }
    let mut ids = BTreeSet::new();
    let mut positions = BTreeSet::new();
    if result
        .episodes
        .iter()
        .any(|e| !ids.insert(&e.id) || !positions.insert((e.season, e.number)))
    {
        return Err(Failure::Conflict);
    }
    Ok(result)
}

#[derive(Default)]
pub(super) struct Changes(BTreeMap<(String, String), BTreeSet<Option<String>>>);
impl Changes {
    pub fn add(&mut self, kind: &str, from: &str, to: Option<&str>) -> Result<()> {
        let targets = self
            .0
            .entry((kind.to_owned(), from.to_owned()))
            .or_default();
        targets.insert(to.map(str::to_owned));
        if targets.len() > 1 {
            return Err(Failure::Conflict);
        }
        Ok(())
    }
    pub fn resolve(&self, kind: &str, from: &str) -> Result<Option<String>> {
        let mut visited = BTreeSet::new();
        let mut key = from;
        while let Some(value) = self.0.get(&(kind.into(), key.into())) {
            if !visited.insert(key) {
                return Err(Failure::Conflict);
            }
            if value.len() != 1 {
                return Err(Failure::Conflict);
            }
            key = value
                .first()
                .and_then(Option::as_deref)
                .ok_or(Failure::Deleted)?;
        }
        Ok((key != from).then(|| key.to_owned()))
    }
}
pub(super) struct Event {
    pub kind: String,
    pub from: String,
    pub to: Option<String>,
    pub time: i64,
}
pub(super) async fn updates(api: &mut impl Transport, since: i64) -> Result<Vec<Event>> {
    let mut events = Vec::new();
    for kind in ["series", "episodes"] {
        let mut count = 0;
        for page in 0..50 {
            let body = api
                .get(
                    Provider::Tvdb,
                    &format!("/updates?since={since}&type={kind}&action=delete&page={page}"),
                )
                .await?;
            let rows = list(&body["data"])?;
            count += rows.len();
            for row in rows {
                if row["methodInt"] != 3 || row["entityType"] != kind {
                    return Err(Failure::Invalid);
                }
                let time = row["timeStamp"]
                    .as_i64()
                    .filter(|t| *t >= since)
                    .ok_or(Failure::Invalid)?;
                let to = match row["mergeToId"].as_u64() {
                    None | Some(0) if row["mergeToId"].is_null() || row["mergeToId"] == 0 => None,
                    // V4 uses plural entityType but singular mergeToType for episodes.
                    Some(n)
                        if n > 0
                            && (row["mergeToType"] == kind
                                || (kind == "episodes" && row["mergeToType"] == "episode")) =>
                    {
                        Some(n.to_string())
                    }
                    // A movie or a season cannot replace a series. Retain the
                    // typed delete and never follow a foreign namespace.
                    Some(n)
                        if n > 0 && row["mergeToType"].as_str().is_some_and(|s| !s.is_empty()) =>
                    {
                        None
                    }
                    _ => return Err(Failure::Conflict),
                };
                events.push(Event {
                    kind: kind.into(),
                    from: id(&row["recordId"])?,
                    to,
                    time,
                })
            }
            if !more(&body, page, count)? {
                break;
            }
            if page == 49 || rows.is_empty() {
                return Err(Failure::Partial);
            }
        }
    }
    Ok(events)
}
