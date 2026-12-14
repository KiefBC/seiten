//! Apply historical editorial claims only to the original confirmed stories.
//! Provider identifiers are supporting evidence, never a source of new labels.
//! Never create an identity, infer an absolute position or change a saved guide.
use super::{seasons::Links, store::sql, Item};
use crate::{Episode, EpisodeType};
use sea_orm::{ConnectionTrait, DbErr};
use std::collections::HashMap;

struct Claim {
    season: i32,
    number: i32,
    tvdb: String,
    tmdb: Option<String>,
    kind: EpisodeType,
    source: String,
}

impl Claim {
    fn apply(&self, episode: &mut Episode) {
        if episode.kind == EpisodeType::Unknown
            && episode.absolute.is_none()
            && episode.season == Some(self.season)
            && episode.number == Some(self.number)
        {
            episode.kind = self.kind;
            episode.classification_source = Some(self.source.to_owned());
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
        .query_one_raw(sql(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='legacy_episode'",
            [],
        ))
        .await?
        .is_none()
    {
        return Ok(());
    }
    let query="SELECT h.rating_key,s.source_key,r.kind,b.season,b.number,b.tvdb,b.tmdb,r.citation
        FROM plex_shows h JOIN source_entry e ON e.provider='plex' AND e.instance=h.machine
            AND e.library=h.section AND e.external_key=h.rating_key
            AND e.title=h.title AND e.edition_year=h.year
        JOIN source_episode s ON s.entry_id=e.id AND s.available=1 AND s.key_kind='rating_key'
        JOIN episode_binding b ON b.source_episode_id=s.id AND b.active=1 AND b.season>0
        JOIN current_identity i ON i.source_episode_id=s.id
        JOIN identity_decision d ON d.id=i.decision_id AND d.source_episode_id=s.id
        JOIN decision_part p ON p.decision_id=d.id AND p.sequence=1 AND p.story_episode_id=b.story_episode_id
        JOIN legacy_episode a ON a.source_episode_id=s.id AND a.story_episode_id=b.story_episode_id
            AND a.title=h.title AND a.edition_year=h.year AND a.tvdb=b.tvdb
        JOIN legacy_record r ON r.tvdb=a.tvdb AND r.kind IS NOT NULL
            AND r.season=b.season AND r.number=b.number AND r.edition_year=h.year
        WHERE h.slug IS NULL AND h.pinned=0 AND d.state='confirmed' AND d.reason IN ('plex_episode_guid','reviewed_file_title')
          AND (? IS NULL OR h.rating_key=?)";
    for r in db
        .query_all_raw(sql(query, [only.into(), only.into()]))
        .await?
    {
        let label: String = r.try_get_by_index(2)?;
        let kind = super::labels::kind(&label)
            .ok_or_else(|| DbErr::Custom("Invalid archived label".into()))?;
        shows
            .entry(r.try_get_by_index(0)?)
            .or_default()
            .supplemental
            .0
            .insert(
                r.try_get_by_index(1)?,
                Claim {
                    season: r.try_get_by_index(3)?,
                    number: r.try_get_by_index(4)?,
                    tvdb: r.try_get_by_index(5)?,
                    tmdb: r.try_get_by_index(6)?,
                    kind,
                    source: r.try_get_by_index(7)?,
                },
            );
    }
    Ok(())
}
