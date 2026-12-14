//! Translate provider paths to lookup keys only. Never open a provider path.
use super::super::Root;
use crate::{
    api::plex::{Item, Plex},
    AppState,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::api::scanner) struct Mapping {
    pub(super) instance: String,
    pub(super) library: String,
    prefix: String,
    #[serde(default)]
    pub(super) relative: String,
}

use super::super::paths::{absolute, segments, translate_parts};

impl Mapping {
    pub(in crate::api::scanner) fn valid(&self) -> bool {
        !self.instance.is_empty()
            && self
                .instance
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !self.library.is_empty()
            && self.library.bytes().all(|b| b.is_ascii_digit())
            && absolute(&self.prefix).is_some()
            && (self.relative.is_empty() || segments(&self.relative, '/').is_some())
    }
}

// A colon may be literal in a Unix filename. Only allow it in this
// comparison key, never in a directory, drive/UNC path or event target.
fn part_path(path: &str) -> Option<Vec<&str>> {
    let Some((dir, name)) = path
        .rsplit_once('/')
        .filter(|(_, name)| path.starts_with('/') && name.contains(':'))
    else {
        return absolute(path);
    };
    if name.contains(['\\', '\0'])
        || (name.as_bytes()[0].is_ascii_alphabetic() && name.as_bytes().get(1) == Some(&b':'))
    {
        return None;
    }
    let mut parts = absolute(dir)?;
    parts.push(name);
    Some(parts)
}

type Key = (String, Vec<u8>);
pub(in crate::api::scanner) fn map(
    roots: &[Root],
    machine: &str,
    library: &str,
    path: &str,
) -> Result<Key, &'static str> {
    translate_parts(
        part_path(path).ok_or("unsupported")?,
        roots.iter().flat_map(|root| {
            root.plex
                .iter()
                .filter(|m| m.instance == machine && m.library == library)
                .map(|m| (root.id.as_str(), m.prefix.as_str(), m.relative.as_str()))
        }),
    )
}

pub(in crate::api::scanner) struct Part {
    pub(super) scope: [String; 4],
    pub(super) title: String,
    pub(super) series: String,
    pub(super) year: Option<i32>,
    pub(super) position: (Option<i32>, Option<i32>),
    pub(super) version: Option<String>,
    pub(super) key: Option<String>,
    pub(super) number: i64,
    pub(super) count: i64,
    pub(super) size: Option<i64>,
    pub(super) location: Result<Key, &'static str>,
    pub(super) edition: Option<String>,
    pub(super) group: Option<String>,
    pub(super) guids: Vec<String>,
    pub(super) reviewed_tvdb: Option<u32>,
}

fn numeric(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|&n| n > 0)
}
fn tag(v: Option<&str>) -> Option<String> {
    v.filter(|s| {
        !s.is_empty()
            && s.len() <= 96
            && s.chars()
                .all(|c| c.is_alphanumeric() || " ._()-".contains(c))
    })
    .map(String::from)
}
fn array(v: &Value) -> &[Value] {
    v.as_array()
        .filter(|v| !v.is_empty())
        .map_or(&[Value::Null], Vec::as_slice)
}

pub(in crate::api::scanner) fn extract(
    roots: &[Root],
    machine: &str,
    library: &str,
    show: &Item,
    item: &Item,
) -> Vec<Part> {
    let mut out = vec![];
    let reviewed_tvdb = item.reviewed_tvdb;
    for v in array(&item.media) {
        let parts = array(&v["Part"]);
        for (i, p) in parts.iter().enumerate() {
            out.push(Part {
                scope: [
                    machine.into(),
                    library.into(),
                    show.rating_key.clone(),
                    item.rating_key.clone(),
                ],
                title: item.title.clone(),
                series: show.title.clone(),
                year: show.year,
                position: (item.parent_index, item.index),
                version: numeric(&v["id"]).map(|v| v.to_string()),
                key: numeric(&p["id"]).map(|v| v.to_string()),
                number: i as i64 + 1,
                count: parts.len() as i64,
                size: numeric(&p["size"]),
                location: p["file"]
                    .as_str()
                    .ok_or("unsupported")
                    .and_then(|s| map(roots, machine, library, s)),
                edition: tag(v["editionTitle"].as_str().or(item.edition_title.as_deref())),
                group: tag(v["releaseGroup"].as_str()),
                reviewed_tvdb,
                guids: item.guids.iter().map(|g| g.id.clone()).collect(),
            });
        }
    }
    out
}

pub(super) async fn fetch(state: &AppState, roots: &[Root]) -> Result<Vec<Part>, ()> {
    let plex = Plex::configured(&state.http).map_err(|_| ())?;
    let machine = plex.machine().await.map_err(|_| ())?;
    let maps = roots.iter().flat_map(|r| &r.plex);
    let mut libraries = HashSet::new();
    for m in maps {
        if m.instance != machine {
            return Err(());
        }
        libraries.insert(m.library.as_str());
    }
    let selected = std::env::var("PLEX_LIBRARIES")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect::<Vec<_>>();
    let mut parts = vec![];
    for section in plex.sections(&selected).await.map_err(|_| ())? {
        if !libraries.remove(section.key.as_str()) {
            continue;
        }
        for show in plex.shows(&section).await.map_err(|_| ())? {
            let mut items = plex
                .episode_parts(&show.rating_key, &section.key)
                .await
                .map_err(|_| ())?;
            crate::api::identity::file_titles::verify(
                &state.db,
                [&machine, &section.key, &show.rating_key],
                &show.title,
                show.year,
                &mut items,
            )
            .await
            .map_err(|_| ())?;
            for item in items {
                parts.extend(extract(roots, &machine, &section.key, &show, &item));
            }
        }
    }
    if !libraries.is_empty() || parts.is_empty() {
        return Err(());
    }
    Ok(parts)
}
