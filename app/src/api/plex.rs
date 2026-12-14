use std::collections::HashSet;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use chrono::NaiveDate;
use entity::plex_show;
use reqwest::{Client, Method, RequestBuilder};
use sea_orm::EntityTrait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use super::{Error, Result};
use crate::{AppState, MediaFile};

const UNAVAILABLE: Error =
    Error("Could not reach Plex. Check PLEX_URL and your server connection.");
const INVALID: Error = Error("Plex returned incomplete or unexpected data. Your library was kept.");
const CONFIG: Error =
    Error("Set PLEX_URL and PLEX_TOKEN in the server’s .env file, then restart Seiten.");

#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "MediaContainer")]
    container: Container,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Container {
    machine_identifier: Option<String>,
    #[serde(default, rename = "librarySectionID")]
    section_id: Value,
    #[serde(default, rename = "Directory")]
    sections: Vec<Section>,
    #[serde(rename = "Metadata")]
    items: Option<Vec<Item>>,
    size: Option<usize>,
    total_size: Option<usize>,
    offset: Option<usize>,
}

#[derive(Deserialize)]
pub(super) struct Section {
    pub key: String,
    pub title: String,
    // The root also lists service directories, which don't carry library types.
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Deserialize, Default)]
pub(super) struct Guid {
    #[serde(default)]
    pub id: String,
}

#[derive(Deserialize, Serialize, Default)]
pub(super) struct Tag {
    pub tag: String,
}

#[derive(Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct Item {
    pub rating_key: String,
    #[serde(default, rename = "librarySectionID", skip_serializing)]
    pub section_id: Value,
    #[serde(default, skip_serializing)]
    pub grandparent_rating_key: Value,
    #[serde(skip_serializing)]
    pub guid: Option<String>,
    #[serde(rename = "type", skip_serializing)]
    pub media_type: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(skip_serializing)]
    pub subtype: Option<String>,
    #[serde(default, skip_serializing)]
    pub smart: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_title: Option<String>,
    #[serde(skip_serializing)]
    pub thumb: Option<String>,
    pub parent_index: Option<i32>,
    pub index: Option<i32>,
    pub originally_available_at: Option<NaiveDate>,
    pub duration: Option<i64>,
    #[serde(rename = "Genre", default, skip_serializing_if = "Vec::is_empty")]
    pub genres: Vec<Tag>,
    #[serde(rename = "Guid", default, skip_serializing)]
    pub guids: Vec<Guid>,
    // Never persist Plex's full file paths, resource keys or stream URLs.
    #[serde(rename = "Media", default, skip_serializing)]
    pub media: Value,
    #[serde(skip)]
    pub reviewed_tvdb: Option<u32>,
    #[serde(default, skip_serializing)]
    pub edition_title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<MediaFile>,
}

impl Item {
    pub(super) fn prepare_media(&mut self) {
        self.files = media_files(&self.media.take());
    }

    fn is_episode_collection(&self) -> bool {
        self.media_type.as_deref().is_none_or(|t| t == "collection")
            && self.subtype.as_deref().is_none_or(|t| t == "episode")
            && (self.smart.is_null() || self.smart == false || self.smart == 0 || self.smart == "0")
    }
}

// Plex varies the type of optional fields between server versions and
// scanners. A bad tag should drop that detail, not abort the library sync.
fn text(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn number(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| text(value)?.parse().ok())
        .filter(|n| *n > 0)
}

fn file_size(bytes: u64) -> String {
    for (unit, scale) in [
        ("TiB", 1u64 << 40),
        ("GiB", 1 << 30),
        ("MiB", 1 << 20),
        ("KiB", 1 << 10),
    ] {
        if bytes >= scale {
            let rounded = (bytes as f64 * 100.0 / scale as f64).round() / 100.0;
            return format!("{rounded} {unit}");
        }
    }
    format!("{bytes} B")
}

fn track_list(streams: &[Value], kind: u64, version: &Value) -> String {
    let tracks: Vec<_> = streams
        .iter()
        .filter(|s| number(&s["streamType"]) == Some(kind))
        .collect();
    // Collections often omit stream details. The version describes the
    // default audio track only, so don't apply it to alternate dubs.
    let fallback = if kind == 2 && tracks.len() <= 1 {
        version
    } else {
        &Value::Null
    };
    let tracks = if tracks.is_empty() {
        vec![&Value::Null]
    } else {
        tracks
    };
    tracks
        .into_iter()
        .filter_map(|stream| {
            let language = text(&stream["language"]).or_else(|| text(&stream["languageCode"]));
            let codec = text(&stream["codec"]).or_else(|| text(&fallback["audioCodec"]));
            let channels =
                number(&stream["channels"]).or_else(|| number(&fallback["audioChannels"]));
            let parts = [
                language.map(str::to_owned),
                codec.map(str::to_uppercase),
                channels.map(|n| format!("{n} ch")),
            ];
            let description = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
            (!description.is_empty()).then_some(description)
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

fn media_files(media: &Value) -> Vec<MediaFile> {
    let mut files = vec![];
    for version in media.as_array().into_iter().flatten() {
        // Some Plex users can see media properties but not file paths.
        let parts = version["Part"]
            .as_array()
            .map(Vec::as_slice)
            .filter(|p| !p.is_empty())
            .unwrap_or(&[Value::Null]);
        for part in parts {
            let name = text(&part["file"])
                .filter(|s| !s.contains("://"))
                .and_then(|s| s.rsplit(['/', '\\']).next())
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let mut details = vec![];
            let mut add = |label: &str, value: String| {
                if !value.is_empty() {
                    details.push((label.to_owned(), value));
                }
            };
            if let (Some(w), Some(h)) = (number(&version["width"]), number(&version["height"])) {
                add("Resolution", format!("{w} × {h}"));
            } else if let Some(resolution) = text(&version["videoResolution"]) {
                add("Resolution", resolution.to_uppercase());
            }
            let streams = part["Stream"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let video = streams.iter().find(|s| number(&s["streamType"]) == Some(1));
            if let Some(codec) = text(&version["videoCodec"]).or_else(|| text(&video?["codec"])) {
                add("Video", codec.to_uppercase());
            }
            if let Some(depth) = video.and_then(|s| number(&s["bitDepth"])) {
                add("Bit depth", format!("{depth}-bit"));
            }
            if let Some(fps) = video
                .and_then(|s| s["frameRate"].as_f64())
                .filter(|n| *n > 0.0)
            {
                add("Frame rate", format!("{fps} fps"));
            } else if let Some(rate) = text(&version["videoFrameRate"]) {
                add("Frame rate", rate.to_owned());
            }
            add("Audio", track_list(streams, 2, version));
            add("Subtitles", track_list(streams, 3, version));
            if let Some(container) =
                text(&part["container"]).or_else(|| text(&version["container"]))
            {
                add("Container", container.to_uppercase());
            }
            if let Some(rate) = number(&version["bitrate"]) {
                add("Bitrate", format!("{rate} kbps"));
            }
            if let Some(bytes) = number(&part["size"]) {
                add("Size", file_size(bytes));
            }
            let ms = number(&part["duration"]).or_else(|| {
                if parts.len() == 1 {
                    number(&version["duration"])
                } else {
                    None
                }
            });
            if let Some(ms) = ms {
                let seconds = ms / 1000;
                add(
                    "Duration",
                    format!(
                        "{}:{:02}:{:02}",
                        seconds / 3600,
                        seconds / 60 % 60,
                        seconds % 60
                    ),
                );
            }
            if name.is_some() || !details.is_empty() {
                files.push(MediaFile { name, details });
            }
        }
    }
    files
}

pub(super) struct Plex {
    client: Client,
    base: String,
    token: String,
}

fn numeric(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|c| c.is_ascii_digit())
}

impl Plex {
    pub fn configured(client: &Client) -> Result<Self> {
        Self::new(
            client,
            &std::env::var("PLEX_URL").unwrap_or_default(),
            &std::env::var("PLEX_TOKEN").unwrap_or_default(),
        )
    }

    fn new(client: &Client, url: &str, token: &str) -> Result<Self> {
        let url = url.trim().trim_end_matches('/');
        if url.is_empty() || token.trim().is_empty() {
            return Err(CONFIG);
        }
        let base = if url.contains("://") {
            url.to_string()
        } else {
            format!("http://{url}")
        };
        let parsed = Url::parse(&base).map_err(|_| CONFIG)?;
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(CONFIG);
        }
        Ok(Self {
            client: client.clone(),
            base,
            token: token.trim().to_string(),
        })
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base))
            .header("X-Plex-Product", "Seiten")
            .header("X-Plex-Client-Identifier", "seiten-server")
            .header("X-Plex-Token", &self.token)
    }

    async fn send(request: RequestBuilder) -> Result<reqwest::Response> {
        let r = request.send().await.map_err(|error| {
            // Do not log request headers, URLs or the token.
            let mut cause = std::error::Error::source(&error);
            while let Some(e) = cause {
                if let Some(io) = e.downcast_ref::<std::io::Error>() {
                    #[cfg(target_os = "macos")]
                    if io.kind()==std::io::ErrorKind::HostUnreachable {
                        return Error("Plex is unreachable. Check the server address and Local Network access for the app that launched Seiten in macOS Privacy & Security.");
                    }
                    eprintln!("Plex connection failed: {} ({:?})", io.kind(), io.raw_os_error());
                    break;
                }
                cause = e.source();
            }
            UNAVAILABLE
        })?;
        if r.status().is_success()
            && r.headers()
                .get("content-type")
                .and_then(|h| h.to_str().ok())
                .is_some_and(|h| {
                    let mime = h.split(';').next().unwrap_or_default().trim();
                    mime.eq_ignore_ascii_case("text/html")
                        || mime.eq_ignore_ascii_case("application/xhtml+xml")
                })
        {
            return Err(INVALID);
        }
        match r.status().as_u16() {
            200..=299 => Ok(r),
            401 | 403 => Err(Error(
                "Plex denied access. Check PLEX_TOKEN and its library permissions.",
            )),
            300..=399 => Err(Error(
                "Plex redirected the request. Set PLEX_URL to the final server URL.",
            )),
            _ => Err(Error(
                "Plex rejected the request. Check the server and try again.",
            )),
        }
    }

    async fn json(request: RequestBuilder) -> Result<Container> {
        let response = Self::send(request.header("Accept", "application/json")).await?;
        if !super::json_response(&response) {
            return Err(INVALID);
        }
        Ok(response
            .json::<Envelope>()
            .await
            .map_err(|_| INVALID)?
            .container)
    }

    pub async fn machine(&self) -> Result<String> {
        Self::json(self.request(Method::GET, "/"))
            .await?
            .machine_identifier
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            .ok_or(INVALID)
    }

    pub async fn sections(&self, selected: &[String]) -> Result<Vec<Section>> {
        let sections: Vec<_> = Self::json(self.request(Method::GET, "/library/sections"))
            .await?
            .sections
            .into_iter()
            .filter(|s| s.kind == "show" && numeric(&s.key))
            .collect();
        let matches =
            |name: &String, s: &Section| *name == s.key || name.eq_ignore_ascii_case(&s.title);
        if sections.is_empty()
            || selected
                .iter()
                .any(|name| !sections.iter().any(|s| matches(name, s)))
        {
            return Err(Error(
                "No matching TV library in Plex. Check PLEX_LIBRARIES and access permissions.",
            ));
        }
        Ok(sections
            .into_iter()
            .filter(|s| selected.is_empty() || selected.iter().any(|name| matches(name, s)))
            .collect())
    }

    async fn items(&self, path: &str, section: &str) -> Result<Vec<Item>> {
        const LIMIT: usize = 200;
        let section_id: u64 = section.parse().map_err(|_| INVALID)?;
        let mut all = vec![];
        let mut seen = HashSet::new();
        let mut expected = None;
        loop {
            let start = all.len();
            let page = Self::json(
                self.request(Method::GET, path)
                    .header("X-Plex-Container-Start", start)
                    .header("X-Plex-Container-Size", LIMIT)
                    .query(&[
                        ("X-Plex-Container-Start", start),
                        ("X-Plex-Container-Size", LIMIT),
                    ]),
            )
            .await?;
            // A series can move between Plex libraries after the last sync.
            if (!page.section_id.is_null() && number(&page.section_id) != Some(section_id))
                || page
                    .items
                    .iter()
                    .flatten()
                    .any(|i| !i.section_id.is_null() && number(&i.section_id) != Some(section_id))
            {
                return Err(Error(
                    "The Plex library has changed. Sync your library first.",
                ));
            }
            if page.offset.is_some_and(|offset| offset != start)
                || (expected.is_some() && expected != page.total_size)
            {
                return Err(INVALID);
            }
            expected = page.total_size;
            let items = match page.items {
                Some(v) => v,
                None if page.size == Some(0) => vec![],
                _ => return Err(INVALID),
            };
            if page.size.is_some_and(|n| n != items.len())
                || items
                    .iter()
                    .any(|i| !numeric(&i.rating_key) || !seen.insert(i.rating_key.clone()))
            {
                return Err(INVALID);
            }
            let count = items.len();
            all.extend(items);
            if let Some(total) = expected {
                if all.len() == total {
                    break;
                }
                if count == 0 || all.len() > total {
                    return Err(INVALID);
                }
            } else if count < LIMIT {
                break;
            }
        }
        Ok(all)
    }

    pub async fn shows(&self, section: &Section) -> Result<Vec<Item>> {
        let items = self
            .items(
                &format!("/library/sections/{}/all?includeGuids=1", section.key),
                &section.key,
            )
            .await?;
        if items
            .iter()
            .any(|item| item.media_type.as_deref().is_some_and(|k| k != "show"))
        {
            return Err(INVALID);
        }
        Ok(items)
    }

    pub async fn episode_parts(&self, id: &str, section: &str) -> Result<Vec<Item>> {
        if !numeric(id) {
            return Err(INVALID);
        }
        let items = self
            .items(
                &format!("/library/metadata/{id}/allLeaves?includeGuids=1"),
                section,
            )
            .await?;
        if items.iter().any(|item| {
            item.media_type.as_deref().is_some_and(|k| k != "episode")
                || (!item.grandparent_rating_key.is_null()
                    && number(&item.grandparent_rating_key) != id.parse().ok())
        }) {
            return Err(INVALID);
        }
        Ok(items)
    }

    pub async fn episodes(
        &self,
        db: &sea_orm::DatabaseConnection,
        machine: &str,
        id: &str,
        section: &str,
        title: &str,
        year: Option<i32>,
    ) -> Result<Vec<Item>> {
        let mut items = self.episode_parts(id, section).await?;
        super::identity::file_titles::verify(db, [machine, section, id], title, year, &mut items)
            .await?;
        for episode in &mut items {
            episode.prepare_media();
        }
        items.sort_by_key(|e| (e.parent_index, e.index));
        Ok(items)
    }

    async fn collection_matches(
        &self,
        section: &str,
        id: &str,
        expected: &HashSet<&str>,
    ) -> Result<bool> {
        let members = self
            .items(&format!("/library/collections/{id}/items"), section)
            .await?;
        // Plex may sort a collection differently from the order it was sent.
        // items() has already rejected repeated keys across all pages.
        Ok(members.len() == expected.len()
            && members.iter().all(|i| {
                i.media_type.as_deref().is_none_or(|t| t == "episode")
                    && expected.contains(i.rating_key.as_str())
            }))
    }

    pub async fn create_collection(
        &self,
        machine: &str,
        section: &str,
        name: &str,
        keys: &[&str],
    ) -> Result<String> {
        if keys.is_empty() {
            return Err(Error(
                "There are no eligible episodes in Plex for this series.",
            ));
        }
        let expected: HashSet<_> = keys.iter().copied().collect();
        if expected.len() != keys.len() || keys.iter().any(|id| !numeric(id)) {
            return Err(INVALID);
        }
        let collections = self
            .items(&format!("/library/sections/{section}/collections"), section)
            .await?;
        let base = format!("{name} · Canon (Seiten)");
        // Reuse an exact match even if a previous numbered copy was renamed.
        // Never add episodes to an existing, possibly hand-curated collection.
        for entry in &collections {
            let numbered = entry
                .title
                .strip_prefix(&base)
                .and_then(|suffix| suffix.strip_prefix(' '))
                .is_some_and(numeric);
            if (entry.title == base || numbered)
                && entry.is_episode_collection()
                && self
                    .collection_matches(section, &entry.rating_key, &expected)
                    .await?
            {
                return Ok(format!(
                    "Plex collection “{}” is already up to date.",
                    entry.title
                ));
            }
        }
        let mut title = base.clone();
        for n in 2.. {
            if !collections
                .iter()
                .any(|c| c.title.eq_ignore_ascii_case(&title))
            {
                break;
            }
            title = format!("{base} {n}");
        }
        let uri = |chunk: &[&str]| {
            format!(
                "server://{machine}/com.plexapp.plugins.library/library/metadata/{}",
                chunk.join(",")
            )
        };
        const PARTIAL: Error = Error(
            "Plex may have saved an incomplete collection. Check its episodes in Plex before retrying.",
        );
        let section_id: u64 = section.parse().map_err(|_| INVALID)?;
        if self.machine().await? != machine {
            return Err(Error(
                "The Plex server has changed. Sync your library first.",
            ));
        }
        let mut chunks = keys.chunks(100);
        let first = chunks.next().ok_or(INVALID)?;
        let seed = uri(first);
        let result = Self::json(self.request(Method::POST, "/library/collections").query(&[
            ("sectionId", section),
            ("type", "4"), // Plex episode, not the entire series.
            ("smart", "0"),
            ("title", &title),
            ("uri", &seed),
        ]))
        .await
        .map_err(|_| PARTIAL)?;
        let Some([created]) = result.items.as_deref() else {
            return Err(PARTIAL);
        };
        let id = &created.rating_key;
        if !numeric(id)
            || expected.contains(id.as_str())
            || !created.is_episode_collection()
            || (!created.title.is_empty() && created.title != title)
            || result.offset.is_some_and(|n| n != 0)
            || result.size.is_some_and(|n| n != 1)
            || result.total_size.is_some_and(|n| n != 1)
            || [&result.section_id, &created.section_id]
                .iter()
                .any(|v| !v.is_null() && number(v) != Some(section_id))
            || collections.iter().any(|c| c.rating_key == *id)
        {
            return Err(PARTIAL);
        }
        // Plex does not provide a transaction. Never append to an unverified
        // collection or continue after a missing batch or concurrent user edit.
        let mut written: HashSet<_> = first.iter().copied().collect();
        for group in chunks {
            if !self
                .collection_matches(section, id, &written)
                .await
                .map_err(|_| PARTIAL)?
                || self.machine().await.map_err(|_| PARTIAL)? != machine
            {
                return Err(PARTIAL);
            }
            Self::send(
                self.request(Method::PUT, &format!("/library/collections/{id}/items"))
                    .query(&[("uri", uri(group))]),
            )
            .await
            .map_err(|_| PARTIAL)?;
            written.extend(group.iter().copied());
        }
        if !self
            .collection_matches(section, id, &expected)
            .await
            .map_err(|_| PARTIAL)?
        {
            return Err(PARTIAL);
        }
        Ok(format!(
            "Created Plex collection “{title}” with {} episodes.",
            keys.len()
        ))
    }
}

// Only proxy the stored poster for a known show. Never expose a Plex token or
// accept arbitrary paths from the browser or the remote metadata.
pub async fn poster(
    State(state): State<AppState>,
    Path(key): Path<String>,
) -> std::result::Result<Response, StatusCode> {
    let missing = StatusCode::NOT_FOUND;
    let row = plex_show::Entity::find_by_id(&key)
        .one(&state.db)
        .await
        .map_err(|_| missing)?
        .ok_or(missing)?;
    let path = row.poster.ok_or(missing)?;
    let base = format!("/library/metadata/{key}/thumb");
    if !numeric(&key)
        || !(path == base || path.strip_prefix(&format!("{base}/")).is_some_and(numeric))
    {
        return Err(missing);
    }
    let plex = Plex::configured(&state.http).map_err(|_| missing)?;
    let image = Plex::send(plex.request(Method::GET, &path))
        .await
        .map_err(|_| missing)?;
    let mime = image
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    if !matches!(mime.as_str(), "image/jpeg" | "image/png" | "image/webp") {
        return Err(missing);
    }
    Ok((
        [
            ("Content-Type", mime.as_str()),
            ("Cache-Control", "private, max-age=3600"),
        ],
        image.bytes().await.map_err(|_| missing)?,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_guard_refuses_the_wrong_resource_type() {
        let movie = Item {
            media_type: Some("movie".into()),
            ..Default::default()
        };
        assert!(!movie.is_episode_collection());
    }

    #[test]
    fn media_retains_versions_parts_and_streams_but_not_paths_or_keys() {
        let mut item: Item = serde_json::from_str(
            r#"{
            "ratingKey":"42","parentIndex":1,"index":1,
            "Media":[
                {"width":1920,"height":1080,"bitrate":4210,"container":"mkv","duration":4000000,
                 "Part":[
                    {"file":"/private/show/a.mkv","size":"536870912","key":"/private/resource",
                     "duration":1301000,"Stream":[
                        {"streamType":1,"codec":"hevc","bitDepth":10,"frameRate":23.976},
                        {"streamType":2,"language":"Japanese","codec":"aac","channels":2},
                        {"streamType":"2","language":"English","codec":"ac3","channels":6},
                        {"streamType":3,"language":"English","codec":"srt","key":"/private/text"}
                     ]},
                    {"file":"C:\\private\\b.mkv","size":4294967296}
                 ]},
                {"videoResolution":"4k","videoCodec":"av1","audioCodec":"aac","audioChannels":2,
                 "Part":[{"file":"c.mp4","container":"mp4"}]}
            ]
        }"#,
        )
        .unwrap();
        item.files = media_files(&item.media);
        let saved = serde_json::to_string(&item).unwrap();
        assert!(!saved.contains("private"));
        assert!(!saved.contains("Media"));
        let row: Item = serde_json::from_str(&saved).unwrap();
        let episodes = crate::api::matching::classify(&[row], &[]);
        let files = &episodes[0].files;
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].name.as_deref(), Some("a.mkv"));
        assert_eq!(files[1].name.as_deref(), Some("b.mkv"));
        assert_eq!(files[2].name.as_deref(), Some("c.mp4"));
        let field = |part: usize, label: &str| {
            files[part]
                .details
                .iter()
                .find(|(k, _)| k == label)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(field(0, "Resolution"), Some("1920 × 1080"));
        assert_eq!(field(0, "Video"), Some("HEVC"));
        assert_eq!(field(0, "Frame rate"), Some("23.976 fps"));
        assert_eq!(field(0, "Bit depth"), Some("10-bit"));
        assert_eq!(
            field(0, "Audio"),
            Some("Japanese · AAC · 2 ch / English · AC3 · 6 ch")
        );
        assert_eq!(field(0, "Subtitles"), Some("English · SRT"));
        assert_eq!(field(0, "Size"), Some("512 MiB"));
        assert_eq!(field(0, "Duration"), Some("0:21:41"));
        assert_eq!(field(1, "Size"), Some("4 GiB"));
        assert_eq!(field(1, "Duration"), None);
        assert_eq!(field(2, "Resolution"), Some("4K"));
        assert_eq!(field(2, "Audio"), Some("AAC · 2 ch"));
    }

    #[test]
    fn optional_media_does_not_break_legacy_or_partial_inventories() {
        for data in [
            r#"{"ratingKey":"1"}"#,
            r#"{"ratingKey":"2","Media":null}"#,
            r#"{"ratingKey":"3","Media":[{"Part":[{"size":-1,"Stream":{}}]}]}"#,
            r#"{"ratingKey":"4","Media":[{"Part":[{"file":"https://example.com/x?token=private"}]}]}"#,
        ] {
            let row: Item = serde_json::from_str(data).unwrap();
            assert!(row.files.is_empty());
            assert!(media_files(&row.media).is_empty());
        }
        let partial: Value =
            serde_json::from_str(r#"[{"videoCodec":"h264","videoFrameRate":"24p"}]"#).unwrap();
        let files = media_files(&partial);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, None);
        assert_eq!(files[0].details[0].1, "H264");
    }

    #[test]
    fn root_includes_service_directories_without_library_types() {
        let data: Envelope = serde_json::from_str(r#"{"MediaContainer":{"machineIdentifier":"abc123","Directory":[{"key":"library","title":"Library"},{"key":"playlists","title":"Playlists"}]}}"#).unwrap();
        assert_eq!(data.container.machine_identifier.as_deref(), Some("abc123"));
        assert!(data.container.sections.iter().all(|s| s.kind != "show"));
    }
}
