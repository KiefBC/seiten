//! An edit follows its confirmed story across Plex keys. A label
//! cannot establish an identity or modify the guide that suggested a label.
use super::{external::Snapshot, seasons::Links, store::sql, Item};
use crate::api::{Error, Result};
use crate::{Episode, EpisodeType, LabelConflict, LabelReview};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, FromQueryResult};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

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
    identity_id: String,
    baseline: Option<String>,
    accepted_id: Option<i64>,
    accepted_source: Option<String>,
    accepted_scope: Option<String>,
    accepted_origin: Option<String>,
    accepted_evidence: Option<String>,
    saved: Option<String>,
    saved_story: Option<String>,
    scoped: bool,
    #[sea_orm(skip)]
    proof: Option<super::catalog::filler::Proof>,
    #[sea_orm(skip)]
    notice: Option<(i64, String, bool)>,
    kind: Option<String>,
    generation: i64,
    dispute: Option<String>,
    #[sea_orm(skip)]
    conflict: Option<LabelConflict>,
}

pub(super) fn kind(value: &str) -> Option<EpisodeType> {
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

    fn issue(&self, review: &LabelReview) -> String {
        let issue = digest((
            &self.story,
            &review.conflict,
            review.automatic,
            review.manual,
            review
                .preview
                .as_ref()
                .map(|p| (&p.slug, &p.raw, p.number, &p.maze, p.strict, p.aired)),
        ));
        match review.preview.as_ref().and_then(|p| p.alternate.as_ref()) {
            Some(order) => digest((issue, order)),
            None => issue,
        }
    }

    fn apply(&self, ep: &mut Episode, unique: bool) {
        let valid = unique
            && self.story.is_some()
            && ep.season == Some(self.season)
            && ep.number == Some(self.number);
        let accepted = if valid {
            self.baseline.as_deref().and_then(kind).map(|label| {
                ep.kind = label;
                self.accepted_origin.clone().unwrap_or_default()
            })
        } else {
            None
        };
        let mut review = LabelReview {
            accepted_evidence: accepted.as_ref().and(self.accepted_evidence.clone()),
            accepted,
            preview: None,
            dismissed: false,
            undo: self.scoped && self.saved_story == self.story,
            file_title_identified: valid && self.reason == "reviewed_file_title",
            automatic: ep.kind,
            manual: self.kind.as_deref().and_then(kind),
            conflict: self.conflict.clone(),
            stale: false,
            token: None,
        };
        let fingerprint = self.fingerprint(ep, &review);
        if let Some(label) = review.manual {
            review.stale = !valid
                || self.saved_story != self.story
                || (!self.scoped && self.saved.as_ref() != Some(&fingerprint));
            ep.kind = if review.stale {
                EpisodeType::Unknown
            } else {
                label
            };
        } else if review.conflict.is_some() {
            ep.kind = EpisodeType::Unknown;
        }
        if valid {
            review.preview = self.proof.as_ref().map(|p| p.preview(ep, &review));
            review.dismissed = self
                .notice
                .as_ref()
                .is_some_and(|(_, issue, hidden)| *hidden && *issue == self.issue(&review));
            review.token = Some(digest((
                &fingerprint,
                &self.identity_id,
                self.accepted_id,
                self.generation,
                &self.proof,
                &self.notice,
            )));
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
            .filter(|e| (e.kind.is_some() || e.baseline.is_some()) && e.tvdb.is_some())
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
        .query_one_raw(sql(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='label_action'",
            [],
        ))
        .await?
        .is_none()
    {
        return Ok(());
    }
    let mut proofs = super::catalog::filler::proofs(db, only).await?;
    let mut notices = HashMap::new();
    for row in db
        .query_all_raw(sql(
            "SELECT story_episode_id,id,issue,dismissed FROM label_notice
          WHERE id IN (SELECT MAX(id) FROM label_notice GROUP BY story_episode_id)",
            [],
        ))
        .await?
    {
        notices.insert(
            row.try_get_by_index::<String>(0)?,
            (
                row.try_get_by_index(1)?,
                row.try_get_by_index(2)?,
                row.try_get_by_index(3)?,
            ),
        );
    }
    // Whole-library views need conflicts, filename reviews and saved decisions. Detail
    // loads also prepare one-use review tokens for other confirmed episodes.
    let query="SELECT h.rating_key show_key,s.source_key item_key,s.id source,h.title,h.year,h.slug,d.reason,
        CAST(pos.season_key AS INTEGER) season,pos.number,b.tvdb,b.tmdb,
        CASE WHEN d.state='confirmed' AND (d.reason NOT IN ('plex_episode_guid','reviewed_file_title') OR b.active=1)
            AND NOT EXISTS(SELECT 1 FROM decision_part x WHERE x.decision_id=d.id AND x.sequence>1)
            THEN p.story_episode_id END story,
        d.id identity_id,cd.kind baseline,cd.id accepted_id,cd.scope_id accepted_scope,
        cd.source_episode_id accepted_source,cd.action accepted_origin,
        ac.slug || ' · #' || ax.absolute || ' · ' || ax.raw_label || ' · checked ' || ac.checked_date accepted_evidence,
        l.evidence saved,l.story_episode_id saved_story,la.label_id IS NOT NULL scoped,l.kind,coalesce(l.id,0) generation,r.conflict dispute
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
        LEFT JOIN classification_decision cd ON cd.id=(SELECT max(c.id) FROM classification_decision c WHERE c.story_episode_id=p.story_episode_id)
        LEFT JOIN classification_scope ac ON ac.id=cd.scope_id
        LEFT JOIN classification_evidence ax ON ax.scope_id=ac.id AND ax.source_episode_id=cd.source_episode_id
        LEFT JOIN episode_label l ON l.id=coalesce(
            (SELECT max(el.id) FROM episode_label el JOIN label_action a ON a.label_id=el.id
              WHERE el.story_episode_id=p.story_episode_id),
            (SELECT max(id) FROM episode_label WHERE source_episode_id=s.id))
        LEFT JOIN label_action la ON la.label_id=l.id
        LEFT JOIN legacy_episode a ON a.source_episode_id=s.id AND a.story_episode_id=b.story_episode_id
            AND a.title=h.title AND a.edition_year=h.year AND a.tvdb=b.tvdb
        LEFT JOIN legacy_record r ON r.tvdb=a.tvdb AND r.season=b.season AND r.number=b.number
            AND r.edition_year=h.year
        WHERE h.rating_key=? OR (? IS NULL AND (cd.kind IS NOT NULL OR l.kind IS NOT NULL OR r.conflict IS NOT NULL OR d.reason='reviewed_file_title' OR ?))";
    for row in db
        .query_all_raw(sql(
            query,
            [only.into(), only.into(), (!proofs.is_empty()).into()],
        ))
        .await?
    {
        let mut e = Evidence::from_query_result(&row, "")?;
        e.proof = proofs.remove(&e.source);
        e.notice = e.story.as_ref().and_then(|k| notices.get(k)).cloned();
        if only.is_none()
            && e.proof.is_none()
            && e.baseline.is_none()
            && e.kind.is_none()
            && e.dispute.is_none()
            && e.reason != "reviewed_file_title"
        {
            continue;
        }
        e.conflict = e
            .dispute
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| DbErr::Custom("Invalid archived dispute".into()))?;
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
    let e = routes
        .labels
        .0
        .get(&item.rating_key)
        .ok_or(Error("No current episode."))?;
    let Some(story) = e.story.as_deref() else {
        return Err(stale);
    };
    if matches!(choice, "Accept" | "Withdraw") {
        let (scope, source, action, label) = match choice {
            "Accept" if review.can_accept() => {
                let scope = e
                    .proof
                    .as_ref()
                    .and_then(|p| p.scope.as_deref())
                    .ok_or(Error("Missing provider revision."))?;
                if review.alternate_pending()
                    && !super::catalog::filler::order_current(tx, scope, &e.source).await?
                {
                    return Err(stale);
                }
                let proposed = review
                    .preview
                    .as_ref()
                    .and_then(|p| p.proposed)
                    .ok_or(Error("Missing provider label."))?;
                (
                    scope,
                    e.source.as_str(),
                    "accept",
                    Some(format!("{proposed:?}")),
                )
            }
            "Withdraw" if review.accepted.is_some() && review.manual.is_none() => (
                e.accepted_scope
                    .as_deref()
                    .ok_or(Error("Missing accepted evidence."))?,
                e.accepted_source
                    .as_deref()
                    .ok_or(Error("Missing accepted episode."))?,
                "withdraw",
                None,
            ),
            _ => return Err(stale),
        };
        let inserted=tx.execute_raw(sql(
            "INSERT INTO classification_decision(story_episode_id,scope_id,source_episode_id,action,kind)
             SELECT story_episode_id,scope_id,source_episode_id,?,? FROM classification_evidence
             WHERE scope_id=? AND source_episode_id=? AND story_episode_id=?",
            [action.into(),label.into(),scope.into(),source.into(),story.into()]
        )).await?;
        if inserted.rows_affected() != 1 {
            return Err(stale);
        }
        return Ok(());
    }
    if matches!(choice, "Dismiss" | "Restore") {
        if review.dismissed != (choice == "Restore")
            || (review.conflict.is_none()
                && review.preview.as_ref().is_none_or(|p| p.proposed.is_none()))
        {
            return Err(stale);
        }
        tx.execute_raw(sql(
            "INSERT INTO label_notice(story_episode_id,issue,dismissed) VALUES(?,?,?)",
            [
                story.into(),
                e.issue(review).into(),
                (choice == "Dismiss").into(),
            ],
        ))
        .await?;
        return Ok(());
    }
    let label = match choice {
        "Reset" if review.manual.is_some() => None,
        "Undo" if review.undo => {
            let prior=tx.query_one_raw(sql("SELECT kind FROM episode_label l JOIN label_action a ON a.label_id=l.id WHERE story_episode_id=? AND id<? ORDER BY id DESC LIMIT 1",
                [story.into(),e.generation.into()])).await?;
            prior
                .map(|r| r.try_get_by_index::<Option<String>>(0))
                .transpose()?
                .flatten()
        }
        name if kind(name).is_some() => Some(name.to_owned()),
        _ => return Err(Error("Select an episode classification.")),
    };
    let row=tx.query_one_raw(sql(
        "INSERT INTO episode_label(source_episode_id,story_episode_id,evidence,kind) VALUES(?,?,?,?) RETURNING id",
        [e.source.as_str().into(),story.into(),e.fingerprint(ep,review).into(),label.into()]
    )).await?.ok_or(stale)?;
    let action = match choice {
        "Reset" => "reset",
        "Undo" => "undo",
        _ => "save",
    };
    tx.execute_raw(sql(
        "INSERT INTO label_action(label_id,action) VALUES(?,?)",
        [row.try_get_by_index::<i64>(0)?.into(), action.into()],
    ))
    .await?;
    Ok(())
}

// Existing labels from older releases were keyed by source and a fingerprint.
// Leave stale, unavailable or multiply bound stories in their original scope.
pub(super) async fn bind_verified(tx: &DatabaseTransaction) -> std::result::Result<(), DbErr> {
    use sea_orm::EntityTrait;
    if tx
        .query_one_raw(sql(
            "SELECT 1 FROM episode_label WHERE kind IS NOT NULL LIMIT 1",
            [],
        ))
        .await?
        .is_none()
    {
        return Ok(());
    }
    let invalid = || DbErr::Custom("Could not verify saved labels".into());
    let mut shows = super::seasons::load_with(tx, None).await?;
    for show in entity::plex_show::Entity::find().all(tx).await? {
        let Some(routes) = shows.remove(&show.rating_key) else {
            continue;
        };
        if !routes.labels.0.values().any(|e| e.kind.is_some()) {
            continue;
        }
        let items: Vec<Item> = serde_json::from_str(&show.episodes).map_err(|_| invalid())?;
        let guide = crate::api::library::episodes(tx, show.slug.as_deref())
            .await
            .map_err(|_| invalid())?;
        for (item, ep) in items.iter().zip(routes.classify(&items, &guide)) {
            let Some(review) = ep.label_review else {
                continue;
            };
            if review.manual.is_none() || review.stale || review.token.is_none() {
                continue;
            }
            let e = &routes.labels.0[&item.rating_key];
            tx.execute_raw(sql(
                "INSERT INTO label_action(label_id,action)
                 SELECT ?,'verified' WHERE 1=(SELECT count(*) FROM current_identity i
                    JOIN decision_part p ON p.decision_id=i.decision_id
                    JOIN source_episode s ON s.id=i.source_episode_id AND s.available=1
                    JOIN source_entry se ON se.id=s.entry_id AND se.provider='plex'
                    WHERE p.story_episode_id=?)",
                [e.generation.into(), e.story.as_deref().into()],
            ))
            .await?;
        }
    }
    Ok(())
}
