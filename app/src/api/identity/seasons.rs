//! A season number belongs to a single Plex show, section and server.
//! Keep the approved guide bounds separate from the replaceable snapshot.
use super::{
    normalize_title,
    store::{sql, Decision, Observation},
};
use crate::api::{matching, plex::Item};
use crate::{Episode, EpisodeType, SeasonGuide};
use chrono::NaiveDate;
use entity::plex_show;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr};
use std::collections::HashMap;
use uuid::Uuid;

fn invalid() -> DbErr {
    DbErr::Custom("Invalid season guide selection".into())
}

pub(in crate::api) async fn ensure_published(
    tx: &DatabaseTransaction,
    guide: &entity::series::Model,
) -> Result<(), DbErr> {
    let published = tx
        .query_one_raw(sql(
            "SELECT 1 FROM source_entry e JOIN source_episode s ON s.entry_id=e.id
         WHERE e.provider='animefillerlist' AND e.external_key=? AND s.available=1 LIMIT 1",
            [guide.slug.as_str().into()],
        ))
        .await?;
    if published.is_none() {
        super::sync_guide(tx, guide, HashMap::new()).await?;
    }
    Ok(())
}

pub(in crate::api) async fn set(
    tx: &DatabaseTransaction,
    show: &plex_show::Model,
    season: i32,
    link: Option<(&str, i32)>,
) -> Result<(), DbErr> {
    let primary = show.slug.as_deref().ok_or_else(invalid)?;
    if season <= 0 {
        return Err(invalid());
    }
    let scope=tx.query_one_raw(sql(
        "SELECT e.id,s.revision_id FROM source_entry e JOIN source_episode s ON s.entry_id=e.id
         WHERE e.provider='plex' AND e.instance=? AND e.library=? AND e.external_key=? AND s.available=1
         AND e.title=? AND e.edition_year IS ? LIMIT 1",
        [show.machine.as_str().into(),show.section.as_str().into(),show.rating_key.as_str().into(),
         show.title.as_str().into(),show.year.into()])).await?.ok_or_else(invalid)?;
    let entry: String = scope.try_get_by_index(0)?;
    let revision: String = scope.try_get_by_index(1)?;
    let old = tx
        .query_one_raw(sql(
            "SELECT rule_id FROM season_guide WHERE entry_id=? AND season=?",
            [entry.as_str().into(), season.into()],
        ))
        .await?
        .map(|r| r.try_get_by_index::<String>(0))
        .transpose()?;
    if let Some((slug, start)) = link {
        if start <= 0 || slug == primary {
            return Err(invalid());
        }
        let target=tx.query_one_raw(sql(
            "SELECT e.id,MAX(p.number) FROM source_entry e JOIN source_episode s ON s.entry_id=e.id
             JOIN episode_position p ON p.source_episode_id=s.id
             WHERE e.provider='animefillerlist' AND e.external_key=? AND s.available=1
             AND p.ordering='absolute' GROUP BY e.id",
            [slug.into()])).await?.ok_or_else(invalid)?;
        let dest: String = target.try_get_by_index(0)?;
        let last: i32 = target.try_get_by_index(1)?;
        if last < start {
            return Err(invalid());
        }
        let end = last - start + 1;
        let current = tx
            .query_one_raw(sql(
                "SELECT 1 FROM season_guide g JOIN mapping_rule r ON r.id=g.rule_id
             WHERE g.entry_id=? AND g.season=? AND g.primary_slug=? AND r.destination_entry_id=?
             AND r.destination_start=? AND r.source_end=?",
                [
                    entry.as_str().into(),
                    season.into(),
                    primary.into(),
                    dest.as_str().into(),
                    start.into(),
                    end.into(),
                ],
            ))
            .await?;
        if current.is_none() {
            let rule = Uuid::new_v4().to_string();
            tx.execute_raw(sql(
                "INSERT INTO mapping_rule(id,source_entry_id,destination_entry_id,action,origin,
                  source_order,source_kind,source_season,source_start,source_end,
                  destination_order,destination_kind,destination_season,destination_start,revision_id,predecessor)
                 VALUES(?,?,?,'map','manual','plex','regular',?,1,?,'absolute','regular','none',?,?,?)",
                [rule.as_str().into(),entry.as_str().into(),dest.into(),season.to_string().into(),end.into(),start.into(),revision.into(),old.into()])).await?;
            tx.execute_raw(sql(
                "INSERT INTO season_guide(entry_id,season,primary_slug,rule_id) VALUES(?,?,?,?)
                 ON CONFLICT(entry_id,season) DO UPDATE SET rule_id=excluded.rule_id,primary_slug=excluded.primary_slug",
                [entry.into(),season.into(),primary.into(),rule.into()])).await?;
        }
    } else {
        tx.execute_raw(sql(
            "DELETE FROM season_guide WHERE entry_id=? AND season=?",
            [entry.into(), season.into()],
        ))
        .await?;
    }
    super::write_show(tx, show).await
}

pub(super) async fn linked_shows(
    tx: &DatabaseTransaction,
    slug: &str,
) -> Result<Vec<String>, DbErr> {
    let query="SELECT DISTINCT e.external_key FROM season_guide g JOIN source_entry e ON e.id=g.entry_id
        JOIN mapping_rule r ON r.id=g.rule_id JOIN source_entry d ON d.id=r.destination_entry_id
        JOIN plex_shows p ON p.machine=e.instance AND p.section=e.library AND p.rating_key=e.external_key
        WHERE d.external_key=? AND p.slug=g.primary_slug";
    tx.query_all_raw(sql(query, [slug.into()]))
        .await?
        .iter()
        .map(|r| r.try_get_by_index(0))
        .collect()
}

struct Target {
    story: String,
    title: String,
    date: Option<NaiveDate>,
}
pub(super) struct Route {
    rule: String,
    start: i32,
    end: i32,
    targets: HashMap<i32, Target>,
}

// A season link supplies the order. A title outside the selected
// position can never shift that order or claim a UUID.
pub(super) fn check_metadata(
    title: &str,
    guide: &str,
    delta: Option<i64>,
) -> Result<(), &'static str> {
    let title = normalize_title(title);
    if title.is_empty() || title != normalize_title(guide) {
        return Err("no_anchor");
    }
    if delta.is_some_and(|days| days.abs() > 1) {
        return Err("date_conflict");
    }
    Ok(())
}

impl Route {
    pub(super) fn resolve(&self, item: &Observation, number: i32) -> Decision {
        if !(1..=self.end).contains(&number) {
            return Decision::Candidate("outside_season_rule");
        }
        let Some(target) = self.targets.get(&(self.start + (number - 1))) else {
            return Decision::Candidate("missing_season_target");
        };
        let delta = item.date.zip(target.date).map(|(a, b)| (a - b).num_days());
        if check_metadata(&item.title, &target.title, delta).is_err() {
            return Decision::Candidate("season_metadata_mismatch");
        }
        Decision::Season {
            story: target.story.clone(),
            rule: self.rule.clone(),
        }
    }
}

pub(super) async fn targets(
    tx: &DatabaseTransaction,
    show: &plex_show::Model,
) -> Result<HashMap<i32, Route>, DbErr> {
    let mut routes = HashMap::new();
    let query="SELECT g.season,r.id,r.destination_start,r.source_end,r.destination_entry_id
        FROM season_guide g JOIN source_entry e ON e.id=g.entry_id JOIN mapping_rule r ON r.id=g.rule_id
        WHERE e.provider='plex' AND e.instance=? AND e.library=? AND e.external_key=? AND g.primary_slug=?
        AND e.title=? AND e.edition_year IS ?";
    for row in tx
        .query_all_raw(sql(
            query,
            [
                show.machine.as_str().into(),
                show.section.as_str().into(),
                show.rating_key.as_str().into(),
                show.slug.as_deref().into(),
                show.title.as_str().into(),
                show.year.into(),
            ],
        ))
        .await?
    {
        let mut route = Route {
            rule: row.try_get_by_index(1)?,
            start: row.try_get_by_index(2)?,
            end: row.try_get_by_index(3)?,
            targets: HashMap::new(),
        };
        let dest: String = row.try_get_by_index(4)?;
        let query="SELECT ep.number,s.title,s.airdate,p.story_episode_id FROM source_episode s
            JOIN episode_position ep ON ep.source_episode_id=s.id
            JOIN current_identity i ON i.source_episode_id=s.id JOIN identity_decision d ON d.id=i.decision_id
            JOIN decision_part p ON p.decision_id=d.id
            WHERE s.entry_id=? AND s.available=1 AND d.state='confirmed' AND ep.ordering='absolute'";
        for target in tx.query_all_raw(sql(query, [dest.into()])).await? {
            route.targets.insert(
                target.try_get_by_index(0)?,
                Target {
                    title: target.try_get_by_index(1)?,
                    date: target.try_get_by_index(2)?,
                    story: target.try_get_by_index(3)?,
                },
            );
        }
        routes.insert(row.try_get_by_index(0)?, route);
    }
    Ok(routes)
}

#[derive(Default)]
pub(in crate::api) struct Links {
    pub(super) labels: super::labels::Labels,
    pub(super) supplemental: super::supplemental::Coverage,
    pub guides: Vec<SeasonGuide>,
    pub reviews: Vec<crate::EpisodeReview>,
    pub(super) one_piece: bool,
    pub(super) kai: Option<super::kai::Order>,
    pub(super) confirmed: HashMap<String, (i32, EpisodeType)>,
}

impl Links {
    pub fn evidence_current(&self, live: &[Item]) -> bool {
        self.supplemental.current(live) && self.labels.current(live)
    }

    pub fn episode_order(&self) -> Option<String> {
        self.kai.map(|order| order.label().to_owned())
    }

    pub fn classify(&self, items: &[Item], primary: &[Episode]) -> Vec<Episode> {
        let mut episodes = self.automatic(items, primary);
        self.labels.apply(items, &mut episodes);
        episodes
    }

    fn automatic(&self, items: &[Item], primary: &[Episode]) -> Vec<Episode> {
        if self.kai.is_none()
            && !self.one_piece
            && self.guides.is_empty()
            && self.confirmed.is_empty()
        {
            let mut episodes = matching::classify(items, primary);
            if primary.is_empty() && self.reviews.is_empty() {
                self.supplemental.classify(items, &mut episodes);
            }
            return episodes;
        }
        let mut rows = matching::classify_except(items, primary, |s| {
            self.guides.iter().any(|g| g.season == s)
        });
        if let Some(order) = self.kai {
            order.guard(items, primary, &mut rows);
        }
        if self.one_piece {
            super::one_piece::guard(items, primary, &mut rows);
        }
        for (row, item) in rows.iter_mut().zip(items) {
            if let Some(&(n, kind)) = self.confirmed.get(&item.rating_key) {
                row.absolute = Some(n);
                row.kind = kind;
            }
        }
        rows
    }
}

// Load the same accepted assignments for cards, details, and export. The
// snapshot's show key is unique; the persistent join additionally requires
// the original machine, library, edition, primary guide, and active rule.
pub(in crate::api) async fn load(
    db: &impl ConnectionTrait,
) -> Result<HashMap<String, Links>, DbErr> {
    load_with(db, super::automatic::active().as_deref()).await
}

pub(super) async fn load_with(
    db: &impl ConnectionTrait,
    catalog: Option<&super::automatic::Catalog>,
) -> Result<HashMap<String, Links>, DbErr> {
    scoped(db, catalog, None).await
}

pub(in crate::api) async fn supplemental_count(db: &impl ConnectionTrait) -> Result<usize, DbErr> {
    let mut shows = HashMap::new();
    super::supplemental::load(db, &mut shows, None).await?;
    Ok(shows.len())
}

pub(in crate::api) async fn for_show(db: &impl ConnectionTrait, id: &str) -> Result<Links, DbErr> {
    Ok(scoped(db, super::automatic::active().as_deref(), Some(id))
        .await?
        .remove(id)
        .unwrap_or_default())
}

async fn scoped(
    db: &impl ConnectionTrait,
    catalog: Option<&super::automatic::Catalog>,
    only: Option<&str>,
) -> Result<HashMap<String, Links>, DbErr> {
    let query="SELECT p.rating_key,g.season,d.external_key,d.title,r.destination_start,r.source_end
        FROM season_guide g JOIN source_entry e ON e.id=g.entry_id
        JOIN mapping_rule r ON r.id=g.rule_id JOIN source_entry d ON d.id=r.destination_entry_id
        JOIN plex_shows p ON p.machine=e.instance AND p.section=e.library AND p.rating_key=e.external_key
        WHERE e.provider='plex' AND p.slug=g.primary_slug AND p.title=e.title AND p.year IS e.edition_year
        ORDER BY g.season";
    let mut shows: HashMap<String, Links> = HashMap::new();
    for r in db.query_all_raw(sql(query, [])).await? {
        shows
            .entry(r.try_get_by_index(0)?)
            .or_default()
            .guides
            .push(SeasonGuide {
                season: r.try_get_by_index(1)?,
                slug: r.try_get_by_index(2)?,
                title: r.try_get_by_index(3)?,
                first: r.try_get_by_index(4)?,
                last: r.try_get_by_index(5)?,
            });
    }
    super::reviews::load(db, &mut shows, catalog, only).await?;
    super::supplemental::load(db, &mut shows, only).await?;
    super::labels::load(db, &mut shows, only).await?;
    if shows.is_empty() {
        return Ok(shows);
    }
    let query="SELECT p.rating_key,s.source_key,ep.number,c.normalized_label
        FROM season_guide g JOIN source_entry e ON e.id=g.entry_id
        JOIN plex_shows p ON p.machine=e.instance AND p.section=e.library AND p.rating_key=e.external_key
        JOIN mapping_rule r ON r.id=g.rule_id
        JOIN identity_decision d ON d.rule_id=g.rule_id AND d.state='confirmed'
        JOIN current_identity i ON i.decision_id=d.id
        JOIN source_episode s ON s.id=i.source_episode_id AND s.entry_id=g.entry_id AND s.available=1
        JOIN decision_part part ON part.decision_id=d.id
        JOIN decision_part other ON other.story_episode_id=part.story_episode_id
        JOIN current_identity target ON target.decision_id=other.decision_id
        JOIN source_episode t ON t.id=target.source_episode_id AND t.entry_id=r.destination_entry_id AND t.available=1
        JOIN episode_position ep ON ep.source_episode_id=t.id AND ep.ordering='absolute'
        JOIN classification_claim c ON c.source_episode_id=t.id AND c.revision_id=t.revision_id
        WHERE p.slug=g.primary_slug AND e.provider='plex' AND p.title=e.title AND p.year IS e.edition_year";
    for r in db.query_all_raw(sql(query, [])).await? {
        let kind = match r.try_get_by_index::<String>(3)?.as_str() {
            "canon" => EpisodeType::Canon,
            "anime_canon" => EpisodeType::AnimeCanon,
            "mixed" => EpisodeType::Mixed,
            "filler" => EpisodeType::Filler,
            _ => EpisodeType::Unknown,
        };
        if let Some(links) = shows.get_mut(&r.try_get_by_index::<String>(0)?) {
            links
                .confirmed
                .insert(r.try_get_by_index(1)?, (r.try_get_by_index(2)?, kind));
        }
    }
    Ok(shows)
}

pub(in crate::api) const TYBW: &str = "bleach-thousand-year-blood-war";

pub(in crate::api) fn suggestion(
    show: &plex_show::Model,
    items: &[Item],
    aid: Option<i32>,
) -> Option<(i32, String)> {
    (show.slug.as_deref() == Some("bleach")
        && aid == Some(2369)
        && show.year == Some(2004)
        && normalize_title(&show.title) == "bleach"
        && items.iter().any(|i| i.parent_index == Some(17)))
    .then(|| (17, TYBW.to_string()))
}
