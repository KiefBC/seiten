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

struct Story {
    season: i32,
    number: i32,
    primary: Option<i32>,
    reviewed: bool,
}

#[derive(Default)]
pub(in crate::api) struct Links {
    stories: HashMap<String, Story>,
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
        // A guide position can suggest a label but cannot identify the story.
        // An independent provider confirmation alone grants no guide position.
        for (item, ep) in items.iter().zip(&mut episodes) {
            let valid = self.stories.get(&item.rating_key).is_some_and(|story| {
                item.parent_index == Some(story.season)
                    && item.index == Some(story.number)
                    && (ep.absolute.is_none()
                        || if story.reviewed {
                            self.confirmed
                                .get(&item.rating_key)
                                .is_some_and(|(n, _)| ep.absolute == Some(*n))
                        } else {
                            ep.absolute == story.primary
                        })
            });
            if !valid {
                ep.kind = EpisodeType::Unknown;
                ep.absolute = None;
                ep.classification_source = None;
                ep.airdate = item.originally_available_at;
                ep.minutes = item.duration.map(|ms| (ms / 60000) as i32);
                ep.title.clone_from(&item.title);
            }
        }
        self.labels.apply(items, &mut episodes);
        episodes
    }

    // v13 history must reflect the pre-migration display, including labels
    // that would no longer be safe to export.
    pub(super) fn classify_historical(&self, items: &[Item], primary: &[Episode]) -> Vec<Episode> {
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

async fn load_stories(
    db: &impl ConnectionTrait,
    shows: &mut HashMap<String, Links>,
    only: Option<&str>,
) -> Result<(), DbErr> {
    // Read-only audits can inspect pre-binding databases before migration.
    if db
        .query_one_raw(sql(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='episode_binding'",
            [],
        ))
        .await?
        .is_none()
    {
        return Ok(());
    }
    let query = "WITH guide AS (
             SELECT other.story_episode_id, ge.external_key, MAX(gp.number) absolute
             FROM decision_part other JOIN current_identity target ON target.decision_id=other.decision_id
             JOIN identity_decision gd ON gd.id=target.decision_id AND gd.state='confirmed'
             JOIN source_episode g ON g.id=target.source_episode_id AND g.available=1
             JOIN source_entry ge ON ge.id=g.entry_id AND ge.provider='animefillerlist'
             JOIN episode_position gp ON gp.source_episode_id=g.id AND gp.ordering='absolute'
             WHERE (? IS NULL OR ge.external_key=(SELECT slug FROM plex_shows WHERE rating_key=?))
             GROUP BY other.story_episode_id, ge.external_key HAVING COUNT(*)=1)
        SELECT h.rating_key, s.source_key, CAST(pos.season_key AS INTEGER), pos.number,
            d.reason IN ('season_guide','episode_review'), guide.absolute
        FROM plex_shows h JOIN source_entry e ON e.provider='plex' AND e.instance=h.machine
            AND e.library=h.section AND e.external_key=h.rating_key AND h.title=e.title AND h.year IS e.edition_year
        JOIN source_episode s ON s.entry_id=e.id AND s.available=1 AND s.key_kind='rating_key'
        JOIN episode_position pos ON pos.source_episode_id=s.id AND pos.ordering='plex'
        JOIN current_identity i ON i.source_episode_id=s.id
        JOIN identity_decision d ON d.id=i.decision_id AND d.source_episode_id=s.id AND d.state='confirmed'
        JOIN decision_part p ON p.decision_id=d.id AND p.sequence=1
        LEFT JOIN guide ON guide.story_episode_id=p.story_episode_id AND guide.external_key=h.slug
        LEFT JOIN episode_binding b ON b.source_episode_id=s.id AND b.active=1
            AND b.season=CAST(pos.season_key AS INTEGER) AND b.number=pos.number AND b.story_episode_id=p.story_episode_id
        WHERE (? IS NULL OR h.rating_key=?) AND (d.reason NOT IN ('plex_episode_guid','reviewed_file_title') OR b.active=1)
            AND NOT EXISTS(SELECT 1 FROM decision_part x WHERE x.decision_id=d.id AND x.sequence>1)";
    for row in db
        .query_all_raw(sql(
            query,
            [only.into(), only.into(), only.into(), only.into()],
        ))
        .await?
    {
        shows
            .entry(row.try_get_by_index(0)?)
            .or_default()
            .stories
            .insert(
                row.try_get_by_index(1)?,
                Story {
                    season: row.try_get_by_index(2)?,
                    number: row.try_get_by_index(3)?,
                    reviewed: row.try_get_by_index(4)?,
                    primary: row.try_get_by_index(5)?,
                },
            );
    }
    Ok(())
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
    load_stories(db, &mut shows, only).await?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn export_guard_preserves_v13_history_and_only_exports_confirmed_stories() {
        use crate::api::{identity::initialize, library};
        use sea_orm::{Database, EntityTrait};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.get_schema_registry("entity::*").sync(&db).await.unwrap();
        db.execute_unprepared(r#"
            INSERT INTO series(id,slug,title) VALUES(randomblob(16),'example','Example');
            INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
              SELECT randomblob(16),id,1,'mixed','First','2000-01-01' FROM series;
            INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
              SELECT randomblob(16),id,2,'canon','Second',NULL FROM series;
            INSERT INTO plex_shows(rating_key,machine,section,title,year,slug,pinned,episodes,synced_at)
            VALUES ('11','server','2','Example',2000,'example',false,
              '[{"ratingKey":"101","parentIndex":1,"index":1,"title":"First","originallyAvailableAt":"2000-01-01"},
                {"ratingKey":"102","parentIndex":1,"index":2,"title":"Second"}]',
              '2024-02-01T00:00:00Z');
        "#).await.unwrap();
        initialize(&db).await.unwrap();
        db.execute_unprepared(concat!(include_str!("tests/drop_catalog.sql"),
            "DROP TABLE legacy_episode; DROP TABLE legacy_record; DELETE FROM identity_migration WHERE version>=14"))
            .await.unwrap();
        initialize(&db).await.unwrap();
        let rows = db.query_all_raw(sql(
            "SELECT a.effective FROM legacy_episode a JOIN source_episode s ON s.id=a.source_episode_id
             ORDER BY s.source_key", [])).await.unwrap();
        let history = rows
            .iter()
            .map(|r| r.try_get_by_index::<String>(0).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(history, ["Mixed", "Canon"]);
        let show = plex_show::Entity::find_by_id("11")
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let items: Vec<Item> = serde_json::from_str(&show.episodes).unwrap();
        let guide = library::episodes(&db, show.slug.as_deref()).await.unwrap();
        for routes in [
            load(&db).await.unwrap().remove("11").unwrap(),
            for_show(&db, "11").await.unwrap(),
        ] {
            let rows = routes.classify(&items, &guide);
            assert_eq!(rows[0].kind, EpisodeType::Mixed);
            assert!(rows[0].kind.collection_eligible(rows[0].season));
            assert_eq!(rows[1].kind, EpisodeType::Unknown);
            assert_eq!(rows[1].absolute, None);
        }
    }

    #[test]
    fn export_guard_withholds_unconfirmed_positional_matches() {
        let items = [Item {
            rating_key: "101".into(),
            parent_index: Some(1),
            index: Some(1),
            title: "Pilot".into(),
            ..Default::default()
        }];
        let mut guide = matching::classify(&items, &[]);
        guide[0].absolute = Some(1);
        guide[0].kind = EpisodeType::Mixed;
        let mut links = Links::default();
        assert_eq!(
            links.classify_historical(&items, &guide)[0].kind,
            EpisodeType::Mixed
        );
        let episode = &links.classify(&items, &guide)[0];
        assert_eq!(episode.kind, EpisodeType::Unknown);
        assert_eq!(episode.absolute, None);
        links.stories.insert(
            "101".into(),
            Story {
                season: 1,
                number: 1,
                primary: None,
                reviewed: false,
            },
        );
        assert_eq!(links.classify(&items, &guide)[0].kind, EpisodeType::Unknown);
        links.stories.get_mut("101").unwrap().primary = Some(1);
        assert_eq!(links.classify(&items, &guide)[0].kind, EpisodeType::Mixed);
        links.stories.get_mut("101").unwrap().number = 2;
        assert_eq!(links.classify(&items, &guide)[0].kind, EpisodeType::Unknown);
    }
}
