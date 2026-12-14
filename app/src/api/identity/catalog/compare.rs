use super::*;
use chrono::NaiveDate;
use serde::Serialize;

#[derive(Default)]
pub(super) struct Series {
    pub snapshot: String,
    pub standard: bool,
    pub title: String,
    pub year: Option<i32>,
    pub ids: Ids,
    pub aliases: BTreeSet<String>,
    pub selected: BTreeMap<String, String>,
    pub items: BTreeMap<String, Episode>,
}
#[derive(Default)]
pub(super) struct Episode {
    pub confirmed_regular: bool,
    pub decision: String,
    pub selected: BTreeMap<String, String>,
    pub story: Option<String>,
    pub position: Option<(i32, i32)>,
    pub title: String,
    pub date: Option<NaiveDate>,
    pub ids: Ids,
    pub blocked: bool,
    pub reviewed: Option<String>,
}

fn unique<'a>(ids: &'a Ids, ns: &str) -> Result<Option<&'a str>, Failure> {
    let mut keys = ids.iter().filter(|(n, _)| n == ns);
    let first = keys.next().map(|(_, v)| v.as_str());
    if keys.next().is_some() {
        Err(Failure::Conflict)
    } else {
        Ok(first)
    }
}

#[derive(Serialize, Debug)]
pub(super) struct Reference {
    pub source: String,
    pub decision: String,
    pub story: Option<String>,
    pub external: Option<String>,
    pub position: Option<(i32, i32)>,
    pub basis: String,
}
#[derive(Serialize, Debug)]
pub(super) struct Report {
    pub series: String,
    pub note: String,
    pub references: Vec<Reference>,
}

impl Series {
    pub fn unique(&self, ns: &str) -> Result<Option<&str>, Failure> {
        match self.selected.get(ns) {
            Some(id) => Ok(Some(id)),
            None => unique(&self.ids, ns),
        }
    }
    pub async fn read(db: &impl ConnectionTrait, snapshot: &str) -> Result<Option<Self>, DbErr> {
        let Some(row)=db.query_one_raw(sql(
            "SELECT p.year,p.title=e.title AND p.year IS e.edition_year,p.title,
             EXISTS(SELECT 1 FROM standard_edition WHERE snapshot_id=h.snapshot_id)
             FROM provider_head h JOIN source_entry e ON e.id=h.entry_id
             JOIN plex_shows p ON p.machine=e.instance AND p.section=e.library AND p.rating_key=e.external_key
             WHERE h.snapshot_id=?",
            [snapshot.into()],
        )).await? else{return Ok(None)};
        let mut series = Series {
            snapshot: snapshot.into(),
            year: row.try_get_by_index(0)?,
            title: row.try_get_by_index(2)?,
            standard: row.try_get_by_index(3)?,
            ..Default::default()
        };
        let edition: bool = row.try_get_by_index(1)?;
        let local_rows=db.query_all_raw(sql(
            "SELECT s.id,s.title,s.airdate,i.decision_id,d.state,p.story_episode_id,
             EXISTS(SELECT 1 FROM decision_part x WHERE x.decision_id=d.id AND x.sequence>1),
             CAST(pos.season_key AS INTEGER),pos.number,r.filename,i.last_confirmed_id IS NOT NULL,
             pos.kind='regular' AND (d.reason NOT IN ('plex_episode_guid','reviewed_file_title')
               OR EXISTS(SELECT 1 FROM episode_binding b WHERE b.source_episode_id=s.id
                 AND b.active=1 AND b.story_episode_id=p.story_episode_id AND b.season=CAST(pos.season_key AS INTEGER) AND b.number=pos.number))
             FROM provider_head h JOIN source_episode s ON s.entry_id=h.entry_id AND s.available=1
             JOIN current_identity i ON i.source_episode_id=s.id JOIN identity_decision d ON d.id=i.decision_id
             LEFT JOIN decision_part p ON p.decision_id=d.id AND p.sequence=1
             LEFT JOIN episode_position pos ON pos.source_episode_id=s.id AND pos.ordering='plex'
             LEFT JOIN legacy_episode a ON a.source_episode_id=s.id AND a.story_episode_id=p.story_episode_id
             LEFT JOIN legacy_record r ON r.tvdb=a.tvdb AND d.reason='reviewed_file_title'
             WHERE h.snapshot_id=?",
            [snapshot.into()],
        )).await?;
        for row in local_rows {
            let source: String = row.try_get_by_index(0)?;
            let state: String = row.try_get_by_index(4)?;
            let mut item = Episode {
                title: row.try_get_by_index(1)?,
                date: row.try_get_by_index(2)?,
                decision: row.try_get_by_index(3)?,
                story: row.try_get_by_index(5)?,
                confirmed_regular: state == "confirmed"
                    && row.try_get_by_index::<Option<bool>>(11)? == Some(true),
                blocked: !edition
                    || (state == "candidate" && row.try_get_by_index::<bool>(10)?)
                    || !matches!(state.as_str(), "confirmed" | "candidate")
                    || row.try_get_by_index::<bool>(6)?,
                position: row
                    .try_get_by_index::<Option<i32>>(7)?
                    .zip(row.try_get_by_index(8)?),
                ..Default::default()
            };
            if let Some(raw) = row.try_get_by_index::<Option<String>>(9)? {
                let proof: serde_json::Value = serde_json::from_str(&raw).map_err(|_| invalid())?;
                item.reviewed = proof["digest"].as_str().map(str::to_owned);
                series.aliases.extend(
                    proof["aliases"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_u64())
                        .map(|v| v.to_string()),
                );
            }
            if series.items.insert(source, item).is_some() {
                return Err(invalid());
            }
        }
        for row in db
            .query_all_raw(sql(
                "SELECT source_episode_id,namespace,external_id FROM plex_guid WHERE snapshot_id=?",
                [snapshot.into()],
            ))
            .await?
        {
            let pair = (row.try_get_by_index(1)?, row.try_get_by_index(2)?);
            if let Some(source) = row.try_get_by_index::<Option<String>>(0)? {
                series
                    .items
                    .get_mut(&source)
                    .ok_or_else(invalid)?
                    .ids
                    .insert(pair);
            } else {
                series.ids.insert(pair);
            }
        }
        // A public episode claimed by multiple active sources is never a unique match.
        let duplicates = db
            .query_all_raw(sql(
                "SELECT DISTINCT a.source_episode_id FROM plex_guid a
           JOIN plex_guid b ON a.namespace=b.namespace AND a.external_id=b.external_id
           JOIN provider_head h ON h.snapshot_id=b.snapshot_id
           JOIN source_entry e ON e.id=h.entry_id JOIN plex_shows s
             ON s.machine=e.instance AND s.section=e.library AND s.rating_key=e.external_key
           WHERE a.snapshot_id=? AND a.source_episode_id<>b.source_episode_id",
                [snapshot.into()],
            ))
            .await?;
        for row in duplicates {
            let source: String = row.try_get_by_index(0)?;
            if let Some(ep) = series.items.get_mut(&source) {
                ep.blocked = true
            }
        }
        review::select(db, &mut series).await?;
        Ok(Some(series))
    }
    pub fn compare(&self, provider: Provider, list: &remote::Listing, changes: &Changes) -> Report {
        let mut positions = BTreeMap::new();
        let mut claims = BTreeMap::new();
        for item in self.items.values() {
            *positions.entry(item.position).or_insert(0) += 1;
            for claim in &item.ids {
                *claims.entry(claim).or_insert(0) += 1;
            }
        }
        let mut note = String::new();
        if provider == Provider::Tvdb {
            if let Some(original) = self
                .unique("tvdb")
                .ok()
                .flatten()
                .or_else(|| self.aliases.first().map(String::as_str))
            {
                if list.id != original {
                    note = if changes.resolve("series", original) == Ok(Some(list.id.clone())) {
                        format!(
                            "Series merge {original} → {}. Review the replacement.",
                            list.id
                        )
                    } else {
                        format!(
                            "Historical series aliases {original} and {}. Merge unverified.",
                            list.id
                        )
                    };
                }
            }
        }
        let same_year = self.year.is_some() && self.year == list.year;
        if !same_year {
            note.push_str(" Edition year missing or different. Check the release.")
        }
        let mut references = vec![];
        let by_id: BTreeMap<_, _> = list.episodes.iter().map(|e| (e.id.as_str(), e)).collect();
        let by_pos: BTreeMap<_, _> = list
            .episodes
            .iter()
            .map(|e| ((e.season, e.number), e))
            .collect();
        // A unique non-generic title and date can reveal an alternate order.
        // A different slot remains a discrepancy, never an inferred offset.
        let mut by_signature = BTreeMap::new();
        for ep in &list.episodes {
            let title = super::super::normalize_title(&ep.title);
            if !title.is_empty() && !title.starts_with("episode ") {
                if let Some(date) = ep.date {
                    by_signature
                        .entry((title, date))
                        .and_modify(|v| *v = None)
                        .or_insert(Some(ep));
                }
            }
        }
        for (source, item) in &self.items {
            let mut r = Reference {
                source: source.clone(),
                decision: item.decision.clone(),
                story: item.story.clone(),
                external: None,
                position: item.position,
                basis: "uncovered".into(),
            };
            let current = match item.selected.get(provider.name()) {
                Some(id) => Ok(Some(id.as_str())),
                None => unique(&item.ids, provider.name()),
            };
            let claimed = current.as_ref().ok().copied().flatten();
            let replacement = if provider == Provider::Tvdb {
                claimed.map_or(Ok(None), |id| changes.resolve("episodes", id))
            } else {
                Ok(None)
            };
            let id = replacement
                .as_ref()
                .ok()
                .and_then(|v| v.as_deref())
                .or(claimed);
            let exact = id.and_then(|k| by_id.get(k).copied());
            let local = super::super::normalize_title(&item.title);
            let signature = item
                .date
                .and_then(|d| by_signature.get(&(local.clone(), d)).copied().flatten());
            let found = exact
                .or(signature)
                .or_else(|| item.position.and_then(|p| by_pos.get(&p).copied()));
            if item.blocked
                || !same_year
                || item.position.is_none()
                || positions[&item.position] != 1
                || current.is_err()
                || item.ids.iter().any(|c| claims[c] > 1)
            {
                r.basis = "ambiguous".into();
            } else if let Err(f) = replacement {
                r.basis = f.label().into();
            } else if let Some(e) = found {
                r.external = Some(e.id.clone());
                r.position = Some((e.season, e.number));
                let title = super::super::normalize_title(&e.title);
                let reviewed = format!(
                    "{:x}",
                    Sha256::digest(super::super::normalize_title(
                        &e.title.replace('&', " and ")
                    ))
                );
                let date = item.date.is_some() && item.date == e.date;
                let same_title =
                    (!title.is_empty() && title == local && !title.starts_with("episode "))
                        || item.reviewed.as_ref() == Some(&reviewed);
                r.basis = if r.position != item.position
                    || exact.zip(signature).is_some_and(|(a, b)| a.id != b.id)
                {
                    "order conflict".into()
                } else if let Ok(Some(new)) = &replacement {
                    format!("merge {} → {new}", claimed.unwrap_or_default())
                } else if id.is_some() && exact.is_none() {
                    "identifier conflict".into()
                } else if item.date.zip(e.date).is_some_and(|(a, b)| a != b) {
                    "date conflict".into()
                } else if exact.is_some()
                    && date
                    && same_title
                    && signature.is_some()
                    && item.reviewed.is_none()
                {
                    "identifier, title, date and position".into()
                } else if exact.is_some() && (same_title || date) {
                    "identifier and position".into()
                } else if same_title && (date || item.reviewed.is_some()) {
                    "title and position".into()
                } else {
                    "insufficient evidence".into()
                };
            }
            references.push(r);
        }
        Report {
            series: list.id.clone(),
            note,
            references,
        }
    }
}
