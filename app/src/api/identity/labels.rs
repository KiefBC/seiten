//! User classifications are local to the reviewed source and story. A label
//! cannot establish an identity or modify the guide that suggested a label.
use super::{external::Snapshot, seasons::Links, store::sql, Item};
use crate::api::{Error, Result};
use crate::{Episode, EpisodeType, LabelConflict, LabelReview};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, FromQueryResult};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

struct Dispute {
    tvdb: &'static str,
    year: i32,
    season: i32,
    number: i32,
    explanation: &'static str,
    guide: &'static str,
    dissent: &'static str,
}

// Register only competing, independently checked claims. Lack of a guide
// alone belongs in the Unknown list and never generates an alert.
const BASILISK: Dispute = Dispute {
    tvdb: "298175",
    year: 2005,
    season: 1,
    number: 10,
    explanation: "The guide lists this episode as Canon. A second source describes it as a recap.",
    guide: "https://www.animeguias.com/anime/basilisk-kouga-ninpou-chou",
    dissent: "https://iridiumeye.wordpress.com/2025/12/06/basilisk-2005-anime-series-review/",
};
const PHANTOM: Dispute = Dispute {
    tvdb:"764151",year:2009,season:1,number:11,
    explanation:"The chart marks a recap. The episode summary also describes a time jump and new story material.",
    guide:"https://fillercharts.com/anime/phantom-requiem/",
    dissent:"https://en.wikipedia.org/wiki/List_of_Phantom%3A_Requiem_for_the_Phantom_episodes",
};
const DISPUTES: &[Dispute]=&[BASILISK,Dispute{
    tvdb:"303383",number:16,
    explanation:"The guide lists this episode as Canon. A second source describes it as a filler flashback.",
    ..BASILISK
},Dispute {
    tvdb:"310041",year:2005,season:2,number:16,
    explanation:"One guide lists Appa’s Lost Days as filler. Another treats it as essential to the story.",
    guide:"https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/",
    dissent:"https://arcline.watch/paths/avatar-complete?depth=optional",
}, PHANTOM, Dispute {
    tvdb:"1012931", number:19,
    explanation:"The chart marks a recap. The episode summary also describes new scenes.",
    ..PHANTOM
}];

#[derive(Default)]
pub(super) struct Labels(HashMap<String, Evidence>);

#[derive(FromQueryResult)]
struct Evidence {
    show_key: String,
    item_key: String,
    source: String,
    story: Option<String>,
    reason: String,
    year: Option<i32>,
    title: String,
    slug: Option<String>,
    season: i32,
    number: i32,
    tvdb: Option<String>,
    tmdb: Option<String>,
    saved: Option<String>,
    kind: Option<String>,
    generation: i64,
}

fn kind(value: &str) -> Option<EpisodeType> {
    use EpisodeType::*;
    Some(match value {
        "Canon" => Canon,
        "AnimeCanon" => AnimeCanon,
        "Mixed" => Mixed,
        "Filler" => Filler,
        "Unknown" => Unknown,
        _ => return None,
    })
}

fn digest(value: impl serde::Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&value).expect("serializable episode evidence"))
    )
}

impl Evidence {
    fn conflict(&self) -> Option<LabelConflict> {
        let tvdb = self.tvdb.as_deref()?;
        let dispute = DISPUTES.iter().find(|d| {
            self.year == Some(d.year)
                && self.season == d.season
                && self.number == d.number
                && tvdb == d.tvdb
        })?;
        Some(LabelConflict {
            explanation: dispute.explanation.into(),
            guide: dispute.guide.into(),
            dissent: dispute.dissent.into(),
        })
    }

    fn fingerprint(&self, ep: &Episode, review: &LabelReview) -> String {
        // Exclude unrelated additions to the season and file replacements.
        digest((
            &self.source,
            &self.story,
            &self.title,
            self.year,
            &self.slug,
            self.season,
            self.number,
            &self.tvdb,
            &self.tmdb,
            &ep.title,
            ep.airdate,
            ep.absolute,
            review.automatic,
            &ep.classification_source,
            &review.conflict,
        ))
    }

    fn apply(&self, ep: &mut Episode, unique: bool) {
        let valid = unique
            && self.story.is_some()
            && ep.season == Some(self.season)
            && ep.number == Some(self.number);
        let mut review = LabelReview {
            file_title_identified: valid && self.reason == "reviewed_file_title",
            automatic: ep.kind,
            manual: self.kind.as_deref().and_then(kind),
            conflict: self.conflict(),
            stale: false,
            token: None,
        };
        let fingerprint = self.fingerprint(ep, &review);
        if valid {
            review.token = Some(digest((&fingerprint, self.generation)));
        }
        if let Some(label) = review.manual {
            review.stale = !valid || self.saved.as_ref() != Some(&fingerprint);
            ep.kind = if review.stale {
                EpisodeType::Unknown
            } else {
                label
            };
        } else if review.conflict.is_some() {
            ep.kind = EpisodeType::Unknown;
        }
        if valid || review.pending() {
            ep.label_review = Some(review);
        }
    }
}

impl Labels {
    pub(super) fn apply(&self, items: &[Item], episodes: &mut [Episode]) {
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
            if let Some(e) = self.0.get(&item.rating_key) {
                e.apply(ep, positions[&(item.parent_index, item.index)] == 1);
            }
        }
    }

    pub(super) fn current(&self, items: &[Item]) -> bool {
        let mut claims = self
            .0
            .values()
            .filter(|e| e.kind.is_some() && e.tvdb.is_some())
            .peekable();
        if claims.peek().is_none() {
            return true;
        }
        let mut snapshot = Snapshot::default();
        snapshot.observe("", items);
        claims.all(|e| snapshot.matches(&e.item_key, e.tvdb.as_deref().unwrap(), e.tmdb.as_deref()))
    }
}

pub(super) async fn load(
    db: &impl ConnectionTrait,
    shows: &mut HashMap<String, Links>,
    only: Option<&str>,
) -> std::result::Result<(), DbErr> {
    if db
        .query_one_raw(sql("SELECT 1 FROM identity_migration WHERE version=13", []))
        .await?
        .is_none()
    {
        return Ok(());
    }
    // Whole-library views need only conflicts and saved decisions. Detail
    // loads also prepare one-use review tokens for other confirmed episodes.
    let placeholders = vec!["?"; DISPUTES.len()].join(",");
    let query=format!("SELECT h.rating_key show_key,s.source_key item_key,s.id source,h.title,h.year,h.slug,d.reason,
        CAST(pos.season_key AS INTEGER) season,pos.number,b.tvdb,b.tmdb,
        CASE WHEN d.state='confirmed' AND (d.reason NOT IN ('plex_episode_guid','reviewed_file_title') OR b.active=1)
            AND NOT EXISTS(SELECT 1 FROM decision_part x WHERE x.decision_id=d.id AND x.sequence>1)
            THEN p.story_episode_id END story,
        l.evidence saved,l.kind,coalesce(l.id,0) generation
        FROM plex_shows h JOIN source_entry e ON e.provider='plex' AND e.instance=h.machine
            AND e.library=h.section AND e.external_key=h.rating_key AND h.title=e.title AND h.year IS e.edition_year
        JOIN source_episode s ON s.entry_id=e.id AND s.available=1 AND s.key_kind='rating_key'
        JOIN episode_position pos ON pos.source_episode_id=s.id AND pos.ordering='plex'
            AND pos.kind='regular' AND CAST(pos.season_key AS INTEGER)>0 AND pos.number>0
        JOIN current_identity i ON i.source_episode_id=s.id
        JOIN identity_decision d ON d.id=i.decision_id AND d.source_episode_id=s.id
        LEFT JOIN decision_part p ON p.decision_id=d.id AND p.sequence=1
        LEFT JOIN episode_binding b ON b.source_episode_id=s.id AND b.active=1
            AND b.season=CAST(pos.season_key AS INTEGER) AND b.number=pos.number AND b.story_episode_id=p.story_episode_id
        LEFT JOIN episode_label l ON l.id=(SELECT max(id) FROM episode_label WHERE source_episode_id=s.id)
        WHERE h.rating_key=? OR (? IS NULL AND (l.kind IS NOT NULL OR b.tvdb IN ({placeholders})))");
    let values = [only.into(), only.into()]
        .into_iter()
        .chain(DISPUTES.iter().map(|d| sea_orm::Value::from(d.tvdb)));
    for row in db
        .query_all_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            query,
            values,
        ))
        .await?
    {
        let e = Evidence::from_query_result(&row, "")?;
        shows
            .entry(e.show_key.clone())
            .or_default()
            .labels
            .0
            .insert(e.item_key.clone(), e);
    }
    Ok(())
}

pub(in crate::api) async fn save(
    tx: &DatabaseTransaction,
    routes: &Links,
    items: &[Item],
    episodes: &[Episode],
    token: &str,
    choice: &str,
) -> Result<()> {
    let stale = Error("This episode or label changed. Refresh the series and review it again.");
    let mut matching = items.iter().zip(episodes).filter_map(|(item, ep)| {
        let review = ep.label_review.as_ref()?;
        (review.token.as_deref() == Some(token)).then_some((item, ep, review))
    });
    let Some((item, ep, review)) = matching.next() else {
        return Err(stale);
    };
    if matching.next().is_some() {
        return Err(stale);
    }
    let label = match choice {
        "Reset" if review.manual.is_some() => None,
        value if kind(value).is_some() => Some(value),
        _ => return Err(Error("Select an episode classification.")),
    };
    let e = routes
        .labels
        .0
        .get(&item.rating_key)
        .ok_or(Error("No current episode."))?;
    let story = e.story.as_deref().ok_or(stale)?;
    tx.execute_raw(sql("INSERT INTO episode_label(source_episode_id,story_episode_id,evidence,kind) VALUES(?,?,?,?)",
        [e.source.as_str().into(),story.into(),e.fingerprint(ep,review).into(),label.into()])).await?;
    Ok(())
}
