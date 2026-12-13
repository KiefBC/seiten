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
use url::Url;

use super::{Error, Result};
use crate::AppState;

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

#[derive(Deserialize, Serialize, Default)]
pub(super) struct Tag {
    pub tag: String,
}

#[derive(Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct Item {
    pub rating_key: String,
    #[serde(default)]
    pub title: String,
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
    #[serde(rename = "Country", default, skip_serializing)]
    pub countries: Vec<Tag>,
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
        Ok(Self::send(request.header("Accept", "application/json"))
            .await?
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

    async fn items(&self, path: &str) -> Result<Vec<Item>> {
        const LIMIT: usize = 200;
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
        self.items(&format!("/library/sections/{}/all", section.key))
            .await
    }

    pub async fn episodes(&self, id: &str) -> Result<Vec<Item>> {
        if !numeric(id) {
            return Err(INVALID);
        }
        let mut items = self
            .items(&format!("/library/metadata/{id}/allLeaves"))
            .await?;
        items.sort_by_key(|e| (e.parent_index, e.index));
        Ok(items)
    }

    pub async fn playlist(&self, machine: &str, name: &str, keys: &[&str]) -> Result<String> {
        if keys.is_empty() || keys.iter().any(|id| !numeric(id)) {
            return Err(Error(
                "There are no confirmed canon episodes in Plex for this series.",
            ));
        }
        let playlists = self.items("/playlists").await?;
        let base = format!("{name} · Canon (Seiten)");
        let mut title = base.clone();
        // Keep unrelated and user-edited playlists intact. An unchanged export
        // is a no-op. A changed selection gets its own numbered copy.
        for n in 2.. {
            let mut found = false;
            for list in playlists.iter().filter(|p| p.title == title) {
                found = true;
                let current = self
                    .items(&format!("/playlists/{}/items", list.rating_key))
                    .await?;
                if current
                    .iter()
                    .map(|i| i.rating_key.as_str())
                    .eq(keys.iter().copied())
                {
                    return Ok(format!("“{title}” is already up to date in Plex."));
                }
            }
            if !found {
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
        let mut chunks = keys.chunks(100);
        let seed = uri(chunks.next().ok_or(INVALID)?);
        let result = Self::json(self.request(Method::POST, "/playlists").query(&[
            ("type", "video"),
            ("smart", "0"),
            ("title", &title),
            ("uri", &seed),
        ]))
        .await?;
        let id = result
            .items
            .and_then(|mut items| items.pop())
            .map(|item| item.rating_key)
            .filter(|id| numeric(id))
            .ok_or(INVALID)?;
        for group in chunks {
            Self::send(
                self.request(Method::PUT, &format!("/playlists/{id}/items"))
                    .query(&[("uri", uri(group))]),
            )
            .await
            .map_err(|_| {
                Error("Plex saved a partial playlist. Check it in Plex before retrying.")
            })?;
        }
        Ok(format!(
            "Created “{title}” in Plex with {} episodes.",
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
    fn root_includes_service_directories_without_library_types() {
        let data: Envelope = serde_json::from_str(r#"{"MediaContainer":{"machineIdentifier":"abc123","Directory":[{"key":"library","title":"Library"},{"key":"playlists","title":"Playlists"}]}}"#).unwrap();
        assert_eq!(data.container.machine_identifier.as_deref(), Some("abc123"));
        assert!(data.container.sections.iter().all(|s| s.kind != "show"));
    }
}
