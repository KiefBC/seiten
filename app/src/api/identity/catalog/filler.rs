//! Opt-in editorial evidence. Explicit baselines require a separate policy.
use super::*;
use crate::EpisodeType;
use chrono::NaiveDate;
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

#[cfg(test)]
mod benchmark;
mod order;
#[cfg(test)]
mod tests;
pub(in crate::api) use order::current as order_current;

const LICENSE: &str = "https://creativecommons.org/licenses/by-sa/4.0/";
type Result<T> = std::result::Result<T, Failure>;

#[derive(Debug, PartialEq)]
enum Claim {
    Absent,
    Untagged,
    Negative,
    Unknown,
    Unsupported,
    Partial,
    Conflict,
    Explicit(EpisodeType),
}
impl Claim {
    fn read(raw: Option<&str>) -> Self {
        match raw {
            Some("canon") => Self::Explicit(EpisodeType::Canon),
            Some("anime-canon") => Self::Explicit(EpisodeType::AnimeCanon),
            Some("mixed") => Self::Explicit(EpisodeType::Mixed),
            Some("filler") => Self::Explicit(EpisodeType::Filler),
            Some("unknown") => Self::Unknown,
            Some("not-filler") => Self::Negative,
            None | Some("") => Self::Untagged,
            _ => Self::Unsupported,
        }
    }
    // No supported source documents an exhaustive negative flag. A complete
    // download alone cannot enable inference, even on a finished show.
    fn proposal(&self) -> Option<EpisodeType> {
        match self {
            Self::Explicit(k) => Some(*k),
            _ => None,
        }
    }
}

fn impact(old: EpisodeType, new: EpisodeType) -> &'static str {
    if old == new {
        "Agrees with current label"
    } else if old == EpisodeType::Unknown {
        "Explicit proposal"
    } else if old.collection_eligible(Some(1)) == new.collection_eligible(Some(1)) {
        "Same collection eligibility"
    } else {
        "Conflicting classification"
    }
}

fn signature(title: &str, date: Option<NaiveDate>) -> Option<(String, NaiveDate)> {
    let text: String = title
        .to_lowercase()
        .replace('×', "x")
        .nfkd()
        .filter(|c| c.is_alphanumeric())
        .collect();
    let day = date?;
    (!text.is_empty()).then_some((text, day))
}

fn positive(v: &Value) -> Result<u64> {
    v.as_u64().filter(|v| *v > 0).ok_or(Failure::Invalid)
}

struct Pages {
    show: Value,
    total: usize,
    rows: Vec<Value>,
    ids: BTreeSet<u64>,
    sources: Value,
}
impl Pages {
    fn new(show: &Value) -> Result<Self> {
        let slug = show["show"].as_str().ok_or(Failure::Invalid)?;
        if slug.is_empty()
            || slug.len() > 120
            || !slug
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return Err(Failure::Invalid);
        }
        for key in ["tvdb", "tmdb", "tvmaze"] {
            positive(&show["ids"][key])?;
        }
        let total = positive(&show["episodeCount"])?;
        if total > 25000
            || show["lastChecked"]
                .as_str()
                .and_then(|s| s.parse::<NaiveDate>().ok())
                .is_none()
        {
            return Err(Failure::Invalid);
        }
        Ok(Self {
            show: show.clone(),
            total: total as usize,
            rows: vec![],
            ids: BTreeSet::new(),
            sources: Value::Null,
        })
    }
    fn push(&mut self, page: &Value) -> Result<()> {
        if page["licence"]["url"] != LICENSE
            || page["matchedCount"] != self.total
            || [
                "show",
                "ids",
                "lastChecked",
                "status",
                "counts",
                "episodeCount",
            ]
            .iter()
            .any(|k| page[*k] != self.show[*k])
        {
            return Err(Failure::Partial);
        }
        let sources = page["sources"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or(Failure::Partial)?;
        if sources
            .iter()
            .any(|s| s["url"].as_str().is_none_or(|s| !s.starts_with("https://")))
            || (!self.sources.is_null() && self.sources != page["sources"])
        {
            return Err(Failure::Invalid);
        }
        self.sources = page["sources"].clone();
        let rows = page["episodes"]
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 500)
            .ok_or(Failure::Partial)?;
        for row in rows {
            if self.rows.len() >= self.total
                || positive(&row["n"])? != self.rows.len() as u64 + 1
                || !self.ids.insert(positive(&row["tvmazeId"])?)
            {
                return Err(Failure::Conflict);
            }
            if !row["type"].is_null() && !row["type"].is_string() {
                return Err(Failure::Invalid);
            }
            self.rows.push(row.clone());
        }
        if self.complete() {
            for key in ["canon", "anime-canon", "mixed", "filler", "unknown"] {
                if self.show["counts"][key] != self.rows.iter().filter(|r| r["type"] == key).count()
                {
                    return Err(Failure::Partial);
                }
            }
        }
        Ok(())
    }
    fn complete(&self) -> bool {
        self.total == self.rows.len()
    }
}

use crate::AppState;
use chrono::{Datelike, Utc};
use sea_orm::TransactionTrait;

fn day(v: &Value) -> Option<NaiveDate> {
    v["airdate"].as_str()?.parse().ok()
}
fn key(v: &Value, field: &str) -> Option<(String, NaiveDate)> {
    signature(v[field].as_str()?, day(v))
}
fn unique<K: Ord, T>(items: impl Iterator<Item = (K, T)>) -> BTreeMap<K, Option<T>> {
    let mut out = BTreeMap::new();
    for (k, v) in items {
        out.entry(k).and_modify(|s| *s = None).or_insert(Some(v));
    }
    out
}

fn index(body: &Value) -> Result<BTreeMap<(String, String), Value>> {
    let rows = body["shows"]
        .as_array()
        .filter(|s| !s.is_empty() && s.len() <= 5000)
        .ok_or(Failure::Partial)?;
    if body["licence"]["url"] != LICENSE || body["count"] != rows.len() {
        return Err(Failure::Partial);
    }
    let mut out = BTreeMap::new();
    let mut slugs = BTreeSet::new();
    for row in rows {
        Pages::new(row)?;
        let pair = (
            row["ids"]["tvdb"].to_string(),
            row["ids"]["tmdb"].to_string(),
        );
        if !slugs.insert(row["show"].as_str()) || out.insert(pair, row.clone()).is_some() {
            return Err(Failure::Conflict);
        }
    }
    Ok(out)
}

#[derive(serde::Serialize)]
struct Evidence {
    source: String,
    decision: String,
    story: String,
    absolute: i32,
    tvmaze: String,
    raw: Option<String>,
    aired: bool,
    maze_position: Option<(i32, i32)>,
}
struct ReportData {
    pages: Pages,
    evidence: Vec<Evidence>,
    links: Vec<order::Link>,
    missing_fields: bool,
    with_maze: bool,
}

async fn fetch(
    api: &mut impl Transport,
    series: &Series,
    show: &Value,
    with_maze: bool,
) -> Result<ReportData> {
    let mut pages = Pages::new(show)?;
    // A reviewed series selection takes precedence over an observed ID.
    // The two catalogue keys are required. A known TVmaze ID can veto the link.
    for namespace in ["tvdb", "tmdb", "tvmaze"] {
        match series.unique(namespace)? {
            None if namespace == "tvmaze" => {}
            Some(id) if id.parse::<u64>().ok() == show["ids"][namespace].as_u64() => {}
            _ => return Err(Failure::Conflict),
        }
    }
    let slug = show["show"].as_str().ok_or(Failure::Invalid)?;
    for _ in 0..50 {
        let path = format!("/shows/{slug}?limit=500&offset={}", pages.rows.len());
        pages.push(&api.get(Provider::FillerLists, &path).await?)?;
        if pages.complete() {
            break;
        }
    }
    if !pages.complete() {
        return Err(Failure::Partial);
    }
    if day(&pages.rows[0]).ok_or(Failure::Invalid)?.year()
        != series.year.ok_or(Failure::Conflict)?
    {
        return Err(Failure::Conflict);
    }
    let mut positions = BTreeMap::new();
    let mut missing_fields = pages
        .rows
        .iter()
        .any(|r| key(r, "title").is_none() || r["type"].is_null());
    if with_maze {
        let path = format!("/shows/{}/episodes", positive(&show["ids"]["tvmaze"])?);
        let body = api.get(Provider::Maze, &path).await?;
        let rows = body
            .as_array()
            .filter(|s| !s.is_empty())
            .ok_or(Failure::Partial)?;
        let unique_keys = unique(rows.iter().filter_map(|r| Some((key(r, "name")?, ()))));
        let mut slots = BTreeSet::new();
        let mut seen = BTreeSet::new();
        for r in rows {
            if r["type"] != "regular" {
                continue;
            }
            let id = positive(&r["id"])?;
            let slot = (positive(&r["season"])?, positive(&r["number"])?);
            if !slots.insert(slot) || !seen.insert(id) {
                return Err(Failure::Conflict);
            }
            if let Some(k) = key(r, "name") {
                if unique_keys[&k].is_some() {
                    positions.insert(id, (slot, k));
                }
            } else if pages.ids.contains(&id) {
                missing_fields = true;
            }
        }
        if !pages.ids.is_subset(&seen) {
            return Err(Failure::Partial);
        }
    }
    let local = unique(
        series
            .items
            .iter()
            .filter_map(|(source, e)| Some((signature(&e.title, e.date)?, (source, e)))),
    );
    let remote = unique(
        pages
            .rows
            .iter()
            .filter_map(|r| Some((key(r, "title")?, r))),
    );
    let mut evidence = vec![];
    for (k, item) in local {
        let Some((source, ep)) = item else { continue };
        let Some(Some(r)) = remote.get(&k) else {
            continue;
        };
        let (Some(story), Some((s, n))) = (&ep.story, ep.position) else {
            continue;
        };
        if ep.blocked || s <= 0 || n <= 0 || k.1 > Utc::now().date_naive() {
            continue;
        }
        let maze = positive(&r["tvmazeId"])?;
        let maze_position = positions
            .get(&maze)
            .filter(|(_, other)| other == &k)
            .and_then(|((season, number), _)| {
                Some((i32::try_from(*season).ok()?, i32::try_from(*number).ok()?))
            });
        let aired = maze_position == Some((s, n));
        evidence.push(Evidence {
            source: source.clone(),
            decision: ep.decision.clone(),
            story: story.clone(),
            absolute: positive(&r["n"])? as i32,
            tvmaze: maze.to_string(),
            raw: r["type"].as_str().map(str::to_owned),
            aired,
            maze_position,
        });
    }
    let links = order::select(series, &evidence);
    Ok(ReportData {
        missing_fields,
        links,
        pages,
        evidence,
        with_maze,
    })
}

fn with_auto_policy(status: &str) -> bool {
    status == "complete" && std::env::var("SEITEN_AUTO_CLASSIFY").as_deref() == Ok("1")
}

// Only a new, unedited story with independent aired-order support can get
// a first baseline. No refresh may replace a decision, including a withdrawal.
async fn auto_classify(
    tx: &sea_orm::DatabaseTransaction,
    snapshot: &str,
) -> std::result::Result<(), DbErr> {
    tx.execute_raw(sql(
        "INSERT INTO classification_decision(story_episode_id,scope_id,source_episode_id,action,kind)
         SELECT x.story_episode_id,x.scope_id,x.source_episode_id,'automatic',
             CASE x.raw_label WHEN 'canon' THEN 'Canon' WHEN 'anime-canon' THEN 'AnimeCanon'
             WHEN 'mixed' THEN 'Mixed' WHEN 'filler' THEN 'Filler' END
         FROM classification_head h JOIN classification_evidence x ON h.scope_id=x.scope_id
         JOIN provider_head ph ON ph.snapshot_id=h.snapshot_id JOIN source_entry e ON e.id=ph.entry_id
         JOIN plex_shows p ON p.machine=e.instance AND p.section=e.library AND p.rating_key=e.external_key
              AND p.title=e.title AND p.year=e.edition_year
         JOIN source_episode s ON s.entry_id=e.id AND s.id=x.source_episode_id AND s.available=1
         JOIN current_identity i ON i.source_episode_id=s.id AND i.decision_id=x.decision_id
         JOIN identity_decision d ON d.id=i.decision_id AND d.state='confirmed' AND d.reason='plex_episode_guid'
         JOIN episode_binding b ON b.active=1 AND b.source_episode_id=s.id AND b.story_episode_id=x.story_episode_id AND b.season>0
         WHERE h.snapshot_id=? AND h.family='fillerlists' AND h.status='complete' AND x.aired_match=1
           AND x.raw_label IN ('canon','anime-canon','mixed','filler') AND p.slug IS NULL AND p.pinned=0
           AND NOT EXISTS(SELECT 1 FROM season_guide WHERE entry_id=e.id)
           AND NOT EXISTS(SELECT 1 FROM legacy_episode WHERE source_episode_id=s.id OR story_episode_id=x.story_episode_id)
           AND NOT EXISTS(SELECT 1 FROM episode_label WHERE source_episode_id=s.id OR story_episode_id=x.story_episode_id)
           AND NOT EXISTS(SELECT 1 FROM classification_decision WHERE story_episode_id=x.story_episode_id)
           AND NOT EXISTS(SELECT 1 FROM label_notice WHERE story_episode_id=x.story_episode_id)",
        [snapshot.into()])).await?;
    Ok(())
}

async fn publish(
    state: &AppState,
    series: &Series,
    result: Result<ReportData>,
) -> std::result::Result<(), DbErr> {
    let _gate = state.library_gate.lock().await;
    let _guard = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let snapshot = series.snapshot.as_str();
    let Some(current) = Series::read(&tx, snapshot).await? else {
        return Ok(());
    };
    if current.standard != series.standard
        || current.selected != series.selected
        || current.year != series.year
        || current.items.len() != series.items.len()
        || series.items.iter().any(|(id, e)| {
            current.items.get(id).is_none_or(|x| {
                x.decision != e.decision
                    || x.blocked != e.blocked
                    || x.selected != e.selected
                    || x.confirmed_regular != e.confirmed_regular
                    || x.story != e.story
                    || x.position != e.position
                    || x.title != e.title
                    || x.date != e.date
            })
        })
    {
        return Ok(());
    }
    // A stale revision, a shortened response or losing the ordering source
    // must not move the head away from the last complete comparison.
    let result = match result {
        Ok(data) if tx.query_one_raw(sql(
            "SELECT 1 FROM classification_head h JOIN classification_scope c ON c.id=h.scope_id
             WHERE h.snapshot_id=? AND h.family='fillerlists'
               AND (c.checked_date>? OR c.last_number>? OR
                 (? AND EXISTS(SELECT 1 FROM classification_order_link l WHERE l.scope_id=c.id)))",
            [
                snapshot.into(),
                data.pages.show["lastChecked"].as_str().into(),
                (data.pages.total as i32).into(),
                (data.missing_fields || !data.with_maze).into(),
            ],
        )).await?.is_some() => Err(Failure::Partial),
        other => other,
    };
    let mut scope = None;
    let status = match result {
        Err(f) => f.label(),
        Ok(ReportData {
            pages,
            missing_fields: _,
            links,
            evidence,
            with_maze,
        }) => {
            let digest = fingerprint(&(
                &pages.show,
                &pages.sources,
                &pages.rows,
                &evidence,
                &links,
                with_maze,
            ));
            let id = Uuid::new_v4().to_string();
            let row=tx.query_one_raw(sql(
                "INSERT INTO classification_scope(id,snapshot_id,family,slug,edition_year,ordering,checked_date,first_number,last_number,sources,digest)
                 VALUES(?,?,'fillerlists',?,?,'Japanese broadcast',?,1,?,?,?)
                 ON CONFLICT(snapshot_id,family,digest) DO UPDATE SET digest=excluded.digest RETURNING id",
                [id.as_str().into(),snapshot.into(),pages.show["show"].as_str().into(),series.year.into(),
                 pages.show["lastChecked"].as_str().into(),(pages.total as i32).into(),pages.sources.to_string().into(),digest.into()]
            )).await?.ok_or_else(invalid)?;
            let saved: String = row.try_get_by_index(0)?;
            if saved == id {
                let rows = evidence
                    .into_iter()
                    .map(|e| {
                        [
                            id.as_str().into(),
                            e.source.into(),
                            e.decision.into(),
                            e.story.into(),
                            e.absolute.into(),
                            e.tvmaze.into(),
                            e.raw.into(),
                            e.aired.into(),
                        ]
                    })
                    .collect();
                super::super::insert(&tx, "classification_evidence", rows, "").await?;
                let rows = links
                    .into_iter()
                    .map(|l| {
                        [
                            id.as_str().into(),
                            l.source.into(),
                            l.preceding.into(),
                            l.following.into(),
                            l.maze.0.into(),
                            l.maze.1.into(),
                            pages.show["ids"]["tvdb"].to_string().into(),
                            pages.show["ids"]["tmdb"].to_string().into(),
                            l.guard.into(),
                        ]
                    })
                    .collect();
                super::super::insert(&tx, "classification_order_link", rows, "").await?;
            }
            scope = Some(saved);
            if with_maze {
                "complete"
            } else {
                "absolute only"
            }
        }
    };
    tx.execute_raw(sql(
        "INSERT INTO classification_head(snapshot_id,family,scope_id,status,checked_at)
         VALUES(?,'fillerlists',?,?,?) ON CONFLICT(snapshot_id,family) DO UPDATE SET
         scope_id=coalesce(excluded.scope_id,classification_head.scope_id),status=excluded.status,checked_at=excluded.checked_at",
        [snapshot.into(),scope.into(),status.into(),Utc::now().timestamp().into()]
    )).await?;
    if with_auto_policy(status) {
        auto_classify(&tx, snapshot).await?;
    }
    tx.commit().await
}

pub(super) async fn run(
    state: &AppState,
    api: &mut impl Transport,
    with_maze: bool,
) -> std::result::Result<(), DbErr> {
    let now = Utc::now().timestamp();
    let snapshots=state.db.query_all_raw(sql(
        "SELECT h.snapshot_id FROM provider_head h JOIN source_entry e ON e.id=h.entry_id
         JOIN plex_shows s ON s.machine=e.instance AND s.section=e.library AND s.rating_key=e.external_key
         LEFT JOIN classification_head c ON c.snapshot_id=h.snapshot_id AND c.family='fillerlists'
         WHERE c.checked_at IS NULL OR c.checked_at < ? - CASE WHEN c.status IN ('complete','absolute only') THEN 86400 ELSE 3600 END
         OR (c.status='absolute only' AND ?)",[now.into(),with_maze.into()]
    )).await?;
    if snapshots.is_empty() {
        return Ok(());
    }
    let catalog = api
        .get(Provider::FillerLists, "/shows")
        .await
        .and_then(|v| index(&v));
    for row in snapshots {
        let id: String = row.try_get_by_index(0)?;
        let tx = state.db.begin().await?;
        let series = Series::read(&tx, &id).await?;
        tx.commit().await?;
        let Some(series) = series else { continue };
        let result = async {
            let tv = series.unique("tvdb")?.ok_or(Failure::Missing)?;
            let tm = series.unique("tmdb")?.ok_or(Failure::Missing)?;
            let show = catalog
                .as_ref()
                .map_err(|e| *e)?
                .get(&(tv.to_owned(), tm.to_owned()))
                .ok_or(Failure::Missing)?;
            fetch(api, &series, show, with_maze).await
        }
        .await;
        publish(state, &series, result).await?;
    }
    Ok(())
}

use crate::{ClassificationPreview, Episode, LabelReview};
use sea_orm::FromQueryResult;

#[derive(FromQueryResult, serde::Serialize)]
pub(in crate::api) struct Proof {
    pub source: String,
    pub scope: Option<String>,
    slug: Option<String>,
    checked: Option<String>,
    status: String,
    number: Option<i32>,
    last: Option<i32>,
    maze: Option<String>,
    raw: Option<String>,
    aired: Option<bool>,
    year: Option<i32>,
    tvdb: Option<String>,
    tmdb: Option<String>,
    maze_season: Option<i32>,
    maze_number: Option<i32>,
    previous_number: Option<i32>,
    next_number: Option<i32>,
    fresh: bool,
}
impl Proof {
    fn alternate(&self, ep: &Episode) -> Option<crate::AlternateOrder> {
        let n = self.number?;
        let (previous, next) = (self.previous_number?, self.next_number?);
        if previous.checked_add(1)? != n || n.checked_add(1)? != next {
            return None;
        }
        Some(crate::AlternateOrder {
            year: self.year?,
            tvdb: self.tvdb.clone()?,
            tmdb: self.tmdb.clone()?,
            local: (ep.season?, ep.number?),
            maze: (self.maze_season?, self.maze_number?),
            previous,
            next,
        })
    }

    pub(in crate::api) fn preview(
        &self,
        ep: &Episode,
        review: &LabelReview,
    ) -> ClassificationPreview {
        let cached =
            self.slug.is_some() && !matches!(self.status.as_str(), "complete" | "absolute only");
        let strict = self.number.is_some() && ep.absolute == self.number;
        let aired = self.aired == Some(true);
        let claim = if self.slug.is_none() {
            match self.status.as_str() {
                "No matching record" => Claim::Absent,
                "Conflicting identifiers or positions" => Claim::Conflict,
                _ => Claim::Partial,
            }
        } else if self.number.is_none() {
            Claim::Absent
        } else {
            Claim::read(self.raw.as_deref())
        };
        let proposed = claim.proposal();
        let alternate = if !aired && ep.absolute.is_none() && proposed.is_some() {
            self.alternate(ep)
        } else {
            None
        };
        let supported = strict
            || (aired && ep.absolute.is_none())
            || (alternate.is_some() && self.fresh && review.automatic == EpisodeType::Unknown);
        let cached = cached || (alternate.is_some() && !self.fresh);
        let eligible = proposed.is_some_and(|k| k.collection_eligible(ep.season));
        let addition = alternate.is_none()
            && !cached
            && supported
            && eligible
            && ep.kind == EpisodeType::Unknown
            && review.manual.is_none()
            && review.conflict.is_none();
        let discrepancy = alternate.is_none()
            && !cached
            && review.manual.is_none()
            && review.conflict.is_none()
            && proposed.is_some()
            && ((supported
                && ep.kind != EpisodeType::Unknown
                && ep.kind.collection_eligible(ep.season) != eligible)
                || (aired && ep.absolute.is_some() && !strict));
        let reason = match claim {
            Claim::Absent if self.slug.is_none() => "No matching edition",
            Claim::Absent => "No unique episode match",
            Claim::Partial => "Incomplete or unavailable coverage",
            Claim::Conflict => "Conflicting series IDs",
            Claim::Unknown => "Provider marked this episode unknown",
            Claim::Untagged => "No label supplied",
            Claim::Negative => "Negative flag only",
            Claim::Unsupported => "Unsupported classification",
            Claim::Explicit(_) if alternate.is_some() => "Alternate order · individual review",
            Claim::Explicit(_) if !supported && ep.absolute.is_some() => {
                "Different broadcast number · check order"
            }
            Claim::Explicit(_) if !supported => "Aired order unverified",
            Claim::Explicit(_) if review.manual.is_some() => "Your label takes priority",
            Claim::Explicit(_) if review.conflict.is_some() => "Historical dispute retained",
            Claim::Explicit(label) => impact(ep.kind, label),
        };
        ClassificationPreview {
            alternate,
            slug: self.slug.clone(),
            checked: self.checked.clone(),
            number: self.number,
            last: self.last,
            maze: self.maze.clone(),
            raw: self.raw.clone(),
            proposed,
            strict,
            supported,
            aired,
            addition,
            discrepancy,
            cached,
            reason: reason.to_owned(),
        }
    }
}

pub(in crate::api) async fn proofs(
    db: &impl ConnectionTrait,
    only: Option<&str>,
) -> std::result::Result<std::collections::HashMap<String, Proof>, DbErr> {
    let mut result = std::collections::HashMap::new();
    let records=db.query_all_raw(sql(
        "SELECT s.id source,c.id scope,c.slug,c.checked_date checked,h.status,x.absolute number,
                c.last_number last,x.tvmaze_id maze,x.raw_label raw,x.aired_match aired,
                c.edition_year year,l.tvdb,l.tmdb,l.maze_season,l.maze_number,
                a.absolute previous_number,b.absolute next_number,
                h.status='complete' AND h.checked_at BETWEEN ? AND ? AS fresh
         FROM classification_head h JOIN provider_head ph ON ph.snapshot_id=h.snapshot_id
         JOIN source_entry e ON e.id=ph.entry_id
         JOIN source_episode s ON s.entry_id=e.id AND s.available=1
         JOIN current_identity i ON i.source_episode_id=s.id
         LEFT JOIN classification_scope c ON c.id=h.scope_id
         LEFT JOIN classification_evidence x ON x.scope_id=c.id AND x.source_episode_id=s.id
             AND x.decision_id=i.decision_id
         LEFT JOIN classification_order_link l ON l.scope_id=c.id AND l.source_episode_id=x.source_episode_id
         LEFT JOIN classification_evidence a ON a.scope_id=c.id AND a.source_episode_id=l.preceding
             AND EXISTS(SELECT 1 FROM current_identity ci JOIN source_episode se ON se.id=ci.source_episode_id
                        WHERE ci.source_episode_id=l.preceding AND ci.decision_id=a.decision_id AND se.available=1)
         LEFT JOIN classification_evidence b ON b.scope_id=c.id AND b.source_episode_id=l.following
             AND EXISTS(SELECT 1 FROM current_identity ci JOIN source_episode se ON se.id=ci.source_episode_id
                        WHERE ci.source_episode_id=l.following AND ci.decision_id=b.decision_id AND se.available=1)
         WHERE h.family='fillerlists' AND (e.external_key=? OR (? IS NULL AND x.absolute IS NOT NULL))",
        [(Utc::now().timestamp()-86400).into(),Utc::now().timestamp().into(),only.into(),only.into()])).await?;
    for row in records {
        let p = Proof::from_query_result(&row, "")?;
        result.insert(p.source.clone(), p);
    }
    Ok(result)
}
