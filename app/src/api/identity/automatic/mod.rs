//! Unreviewed public episode mappings. This catalog never writes to the
//! identity ledger. Library and guide evidence is joined locally at read time.
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

type Result<T, E = &'static str> = std::result::Result<T, E>;
type EpisodeRef = (i32, i32);

#[derive(Debug, PartialEq)]
enum LookupError {
    Overflow,
    Conflict(Vec<EpisodeRef>),
}

#[derive(Deserialize)]
struct Fribb {
    anidb_id: Option<i32>,
    tvdb_id: Option<i32>,
}
#[derive(Deserialize)]
struct Lists {
    anime: Vec<Anime>,
}
#[derive(Deserialize)]
struct Anime {
    #[serde(rename = "@anidbid")]
    id: i32,
    #[serde(rename = "@tvdbid")]
    tv: Option<String>,
    #[serde(rename = "mapping-list")]
    maps: Option<Maps>,
}
#[derive(Deserialize)]
struct Maps {
    #[serde(default)]
    mapping: Vec<XmlMap>,
}
#[derive(Deserialize)]
struct XmlMap {
    #[serde(rename = "@anidbseason")]
    kind: Option<i32>,
    #[serde(rename = "@tvdbseason")]
    season: Option<i32>,
    #[serde(rename = "@start")]
    start: Option<i32>,
    #[serde(rename = "@end")]
    end: Option<i32>,
    #[serde(rename = "@offset", default)]
    offset: i32,
    #[serde(rename = "$text", default)]
    pairs: String,
}

#[derive(Serialize, Deserialize, Debug)]
struct Span {
    season: i32,
    first: i32,
    last: i32,
    provider: String,
    entry: i32,
    target: i32,
    exact: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Catalog {
    series: BTreeMap<i32, i32>,
    spans: BTreeMap<i32, Vec<Span>>,
    pub generated: String,
    pub digests: [String; 3],
}

fn positive(value: &str) -> Option<i32> {
    value.parse().ok().filter(|&n| n > 0)
}

fn bounds(text: &str) -> Option<(i32, i32)> {
    // An open end or a ratio is not a one-to-one bounded translation.
    let (a, b) = text.split_once('-').unwrap_or((text, text));
    let (a, b) = (positive(a)?, positive(b)?);
    (a <= b).then_some((a, b))
}

impl Catalog {
    pub(super) fn parse(fribb: &[u8], lists: &[u8], bridge: &[u8]) -> Result<Self> {
        let ids: Vec<Fribb> = serde_json::from_slice(fribb).map_err(|_| "Invalid Fribb JSON")?;
        let lists_xml: Lists =
            quick_xml::de::from_reader(lists).map_err(|_| "Invalid Anime-Lists XML")?;
        let mut sources = BTreeMap::<i32, BTreeSet<i32>>::new();
        for id in ids {
            if let (Some(a), Some(t)) = (id.anidb_id, id.tvdb_id) {
                if a > 0 && t > 0 {
                    sources.entry(a).or_default().insert(t);
                }
            }
        }
        // Require a unique, consistent edition in both lists. Neither supplies
        // a Plex show ID, so even agreeing rows remain candidate evidence.
        let mut xml_ids = BTreeMap::<i32, BTreeSet<i32>>::new();
        let mut spans = BTreeMap::<i32, Vec<Span>>::new();
        for anime in lists_xml.anime {
            let Some(tv) = anime.tv.as_deref().and_then(positive) else {
                continue;
            };
            xml_ids.entry(anime.id).or_default().insert(tv);
            for m in anime.maps.into_iter().flat_map(|ms| ms.mapping) {
                let (Some(1), Some(season)) = (m.kind, m.season) else {
                    continue;
                };
                if let (Some(start), Some(end)) = (m.start, m.end) {
                    if let (Some(first), Some(last)) =
                        (start.checked_add(m.offset), end.checked_add(m.offset))
                    {
                        if start > 0 && end >= start && first > 0 && season > 0 {
                            spans.entry(tv).or_default().push(Span {
                                season,
                                first,
                                last,
                                provider: "anidb".into(),
                                entry: anime.id,
                                target: start,
                                exact: false,
                            });
                        }
                    }
                }
                // XML explicit pairs are AniDB-TVDB. Never invert combined
                // releases, missing (zero) targets or special AniDB types.
                for pair in m.pairs.split(';') {
                    let Some((a, b)) = pair.trim().split_once('-') else {
                        continue;
                    };
                    if let (Some(target), Some(first)) = (positive(a), positive(b)) {
                        spans.entry(tv).or_default().push(Span {
                            season,
                            first,
                            last: first,
                            provider: "anidb".into(),
                            entry: anime.id,
                            target,
                            exact: true,
                        });
                    }
                }
            }
        }
        let series: BTreeMap<_, _> = sources
            .into_iter()
            .filter(|(aid, values)| values.len() == 1 && xml_ids.get(aid) == Some(values))
            .map(|(aid, values)| (aid, *values.first().unwrap()))
            .collect();

        // Only materialize the directed TVDB rows of the large all-provider graph.
        let graph: BTreeMap<&str, &RawValue> =
            serde_json::from_slice(bridge).map_err(|_| "Invalid AniBridge JSON")?;
        #[derive(Deserialize)]
        struct Meta {
            schema_version: String,
            generated_on: String,
        }
        let meta: Meta = serde_json::from_str(
            graph
                .get("$meta")
                .ok_or("Missing AniBridge metadata")?
                .get(),
        )
        .map_err(|_| "Invalid AniBridge metadata")?;
        if !meta.schema_version.starts_with("3.")
            || chrono::DateTime::parse_from_rfc3339(&meta.generated_on).is_err()
        {
            return Err("Unsupported AniBridge version");
        }
        let mut supported = 0;
        for (key, raw) in graph {
            let Some((tv, s)) = key
                .strip_prefix("tvdb_show:")
                .and_then(|v| v.split_once(":s"))
            else {
                continue;
            };
            let (Some(tv), Ok(season)) = (positive(tv), s.parse::<i32>()) else {
                continue;
            };
            let edges: BTreeMap<&str, BTreeMap<&str, &str>> =
                serde_json::from_str(raw.get()).map_err(|_| "Invalid AniBridge relationships")?;
            for (key, ranges) in edges {
                let Some((provider, id)) = key.split_once(':') else {
                    continue;
                };
                let entry = match provider {
                    "anidb" => id.strip_suffix(":R").and_then(positive),
                    "anilist" | "mal" => positive(id),
                    _ => None,
                };
                let Some(entry) = entry else { continue };
                for (from, to) in ranges {
                    let (Some((first, last)), Some((target, end))) = (bounds(from), bounds(to))
                    else {
                        continue;
                    };
                    let exact = !from.contains('-') && !to.contains('-');
                    if last - first != end - target || season < 0 || (season == 0 && !exact) {
                        continue;
                    }
                    spans.entry(tv).or_default().push(Span {
                        season,
                        first,
                        last,
                        provider: provider.to_string(),
                        entry,
                        target,
                        exact,
                    });
                    supported += 1;
                }
            }
        }
        if series.is_empty() || supported == 0 {
            return Err("Empty mapping feed");
        }
        Ok(Self {
            series,
            spans,
            generated: meta.generated_on,
            digests: [fribb, lists, bridge].map(|b| format!("{:x}", Sha256::digest(b))),
        })
    }

    // Resolve a destination independently. An exact exception outranks a
    // range, but disagreeing claims at the same priority require review.
    fn lookup(
        &self,
        tv: i32,
        season: i32,
        n: i32,
        provider: &str,
    ) -> Result<Option<EpisodeRef>, LookupError> {
        let mut exact = BTreeSet::new();
        let mut ranges = BTreeSet::new();
        for r in self.spans.get(&tv).into_iter().flatten() {
            if r.provider == provider && season == r.season && (r.first..=r.last).contains(&n) {
                let target = r
                    .target
                    .checked_add(n - r.first)
                    .ok_or(LookupError::Overflow)?;
                let tier = if r.exact { &mut exact } else { &mut ranges };
                tier.insert((r.entry, target));
            }
        }
        let selected = if exact.is_empty() { ranges } else { exact };
        if selected.len() > 1 {
            Err(LookupError::Conflict(selected.into_iter().collect()))
        } else {
            Ok(selected.first().copied())
        }
    }
}
mod audit;
mod guides;
pub(super) mod shifts;
mod unlinked;
mod variants;
pub(in crate::api) use cache::active;
mod cache;
pub use cache::load_cached;
#[cfg(test)]
mod tests;

#[derive(Serialize)]
pub struct Show {
    pub title: String,
    pub year: Option<i32>,
    pub tvdb: Option<i32>,
    pub guide: Option<String>,
    pub items: Vec<Row>,
}

#[derive(Serialize)]
pub struct CompetingPosition {
    pub entry: i32,
    pub episode: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub also_matched_at: Option<(i32, i32)>,
}

#[derive(Serialize)]
pub struct Row {
    /// Independent of the provider's comparison status, even on conflicts.
    pub local_reviewed: bool,
    pub plex_identified: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub anidb_conflicts: Vec<CompetingPosition>,
    pub season: Option<i32>,
    pub number: Option<i32>,
    pub current_guide: Option<String>,
    pub current: Option<i32>,
    pub mapped_guide: Option<String>,
    pub mapped: Option<i32>,
    pub date_delta_days: Option<i64>,
    pub current_kind: crate::EpisodeType,
    pub mapped_kind: Option<crate::EpisodeType>,
    pub status: &'static str,
    pub anidb: Option<EpisodeRef>,
    pub anilist: Option<EpisodeRef>,
    pub mal: Option<EpisodeRef>,
}
