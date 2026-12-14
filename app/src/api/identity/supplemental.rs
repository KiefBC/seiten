//! Reviewed classifications for shows outside the primary guide directory.
//! Public IDs locate claims. Labels come from reviewed filler and story guides.
//! Never create an identity, infer an absolute position or change a saved guide.
use super::{seasons::Links, store::sql, Item};
use crate::{Episode, EpisodeType};
use sea_orm::{ConnectionTrait, DbErr};
use std::collections::HashMap;

mod catalog;

struct Range {
    year: i32,
    season: i32,
    first: i32,
    tvdb: &'static [u32],
    kind: EpisodeType,
    source: &'static str,
}

impl Range {
    fn matches(&self, year: i32, season: i32, number: i32, tvdb: u32) -> bool {
        self.year == year
            && self.season == season
            && number >= self.first
            && self.tvdb.get((number - self.first) as usize) == Some(&tvdb)
    }
}

struct Claim {
    season: i32,
    number: i32,
    tvdb: String,
    tmdb: Option<String>,
    guide: &'static Range,
}

impl Claim {
    fn apply(&self, episode: &mut Episode) {
        if episode.kind == EpisodeType::Unknown
            && episode.absolute.is_none()
            && episode.season == Some(self.season)
            && episode.number == Some(self.number)
        {
            episode.kind = self.guide.kind;
            episode.classification_source = Some(self.guide.source.to_owned());
        }
    }
}

#[derive(Default)]
pub(super) struct Coverage(HashMap<String, Claim>);

impl Coverage {
    pub(super) fn classify(&self, items: &[Item], episodes: &mut [Episode]) {
        if self.0.is_empty() {
            return;
        }
        let mut positions = HashMap::new();
        for item in items {
            *positions
                .entry((item.parent_index, item.index))
                .or_insert(0) += 1;
        }
        for (item, ep) in items.iter().zip(episodes) {
            if positions[&(item.parent_index, item.index)] == 1 {
                if let Some(claim) = self.0.get(&item.rating_key) {
                    claim.apply(ep);
                }
            }
        }
    }

    pub(super) fn current(&self, items: &[Item]) -> bool {
        if self.0.is_empty() {
            return true;
        }
        let mut live = super::external::Snapshot::default();
        live.observe("", items);
        self.0
            .iter()
            .all(|(key, claim)| live.matches(key, &claim.tvdb, claim.tmdb.as_deref()))
    }
}

pub(super) async fn load(
    db: &impl ConnectionTrait,
    shows: &mut HashMap<String, Links>,
    only: Option<&str>,
) -> Result<(), DbErr> {
    // Read-only audits also open older databases before migration.
    if db
        .query_one_raw(sql("SELECT 1 FROM identity_migration WHERE version=5", []))
        .await?
        .is_none()
    {
        return Ok(());
    }
    let query="SELECT h.rating_key,s.source_key,h.year,b.season,b.number,b.tvdb,b.tmdb
        FROM plex_shows h JOIN source_entry e ON e.provider='plex' AND e.instance=h.machine
            AND e.library=h.section AND e.external_key=h.rating_key
            AND e.title=h.title AND e.edition_year=h.year
        JOIN source_episode s ON s.entry_id=e.id AND s.available=1 AND s.key_kind='rating_key'
        JOIN episode_binding b ON b.source_episode_id=s.id AND b.active=1 AND b.season>0
        JOIN current_identity i ON i.source_episode_id=s.id
        JOIN identity_decision d ON d.id=i.decision_id AND d.source_episode_id=s.id
        JOIN decision_part p ON p.decision_id=d.id AND p.sequence=1 AND p.story_episode_id=b.story_episode_id
        WHERE h.slug IS NULL AND h.pinned=0 AND d.state='confirmed' AND d.reason IN ('plex_episode_guid','reviewed_file_title')
          AND (? IS NULL OR h.rating_key=?)";
    for r in db
        .query_all_raw(sql(query, [only.into(), only.into()]))
        .await?
    {
        let year = r.try_get_by_index(2)?;
        let season = r.try_get_by_index(3)?;
        let number = r.try_get_by_index(4)?;
        let tvdb: String = r.try_get_by_index(5)?;
        let Ok(id) = tvdb.parse() else { continue };
        let mut matches = catalog::RANGES
            .iter()
            .filter(|g| g.matches(year, season, number, id));
        let Some(guide) = matches.next() else {
            continue;
        };
        if matches.next().is_some() {
            continue;
        }
        shows
            .entry(r.try_get_by_index(0)?)
            .or_default()
            .supplemental
            .0
            .insert(
                r.try_get_by_index(1)?,
                Claim {
                    season,
                    number,
                    tvdb,
                    tmdb: r.try_get_by_index(6)?,
                    guide,
                },
            );
    }
    Ok(())
}

#[test]
fn catalog_is_unambiguous_and_excludes_unreviewed_positions() {
    let mut ids = std::collections::HashSet::new();
    for range in catalog::RANGES {
        assert!(range.season > 0 && range.first > 0 && !range.tvdb.is_empty());
        assert!(range.source.starts_with("https://"));
        for &id in range.tvdb {
            assert!(id > 0 && ids.insert(id));
        }
        assert!(!range.matches(range.year, 0, range.first, range.tvdb[0]));
        assert!(!range.matches(range.year, range.season, range.first + 1, range.tvdb[0]));
    }
}

#[test]
fn reviewed_ranges_preserve_holes_disputes_and_edition_boundaries() {
    use EpisodeType::*;
    let lookup = |year, season, n, tvdb| {
        catalog::RANGES
            .iter()
            .find(|r| r.matches(year, season, n, tvdb))
            .map(|r| r.kind)
    };
    assert_eq!(lookup(2005, 1, 11, 155945), Some(Filler));
    assert_eq!(lookup(2005, 2, 2, 306982), Some(Mixed));
    assert_eq!(lookup(2005, 2, 16, 310041), None);
    assert_eq!(lookup(2026, 1, 8, 12091797), None);
    assert_eq!(lookup(2026, 1, 9, 12091797), Some(AnimeCanon));
    assert_eq!(lookup(2025, 2, 9, 12003752), None);
    assert_eq!(lookup(2026, 1, 10, 12015286), None);
    assert_eq!(lookup(2025, 2, 12, 12003755), None);
    assert_eq!(lookup(2026, 1, 12, 12015288), None);
    assert_eq!(lookup(2009, 1, 11, 764151), None);
    assert_eq!(lookup(2009, 1, 19, 1012931), None);
    assert_eq!(lookup(2021, 1, 1, 8144884), Some(Canon));
    assert_eq!(lookup(2022, 1, 1, 8144884), None);
}
