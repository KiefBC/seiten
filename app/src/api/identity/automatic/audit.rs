use super::super::{one_piece, reviews, seasons};
use super::{Catalog, CompetingPosition, EpisodeRef, LookupError, Row, Show};
use crate::api::{matching, plex::Item, resolver::counts};
use crate::Episode;
use entity::{episode, plex_show, series};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait, Statement, TransactionTrait,
};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Reviewed {
    // Reviewed provider references (including explicit blocks) are never
    // candidates for automatic replacement, even if the guide is missing.
    positions: HashSet<(String, String, String)>,
    held_guides: HashSet<(String, i32)>,
}

impl Reviewed {
    pub(super) async fn load(db: &impl ConnectionTrait) -> Result<Self, DbErr> {
        let mut known = Self::default();
        let sql = |s: &str| Statement::from_string(DbBackend::Sqlite, s);
        if db
            .query_one_raw(sql(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='current_identity'",
            ))
            .await?
            .is_none()
        {
            return Ok(known);
        }
        let query="SELECT e.provider,e.external_key,s.source_key,s.key_kind,d.state,s.available
            FROM source_entry e JOIN source_episode s ON s.entry_id=e.id
            JOIN current_identity c ON c.source_episode_id=s.id JOIN identity_decision d ON d.id=c.decision_id
            WHERE s.key_kind IN ('guide_number','provider_position')";
        for row in db.query_all_raw(sql(query)).await? {
            let key: String = row.try_get_by_index(1)?;
            let pos: String = row.try_get_by_index(2)?;
            let active: bool = row.try_get_by_index(5)?;
            if row.try_get_by_index::<String>(3)? == "guide_number" {
                if !active || row.try_get_by_index::<String>(4)? != "confirmed" {
                    if let Ok(number) = pos.parse() {
                        known.held_guides.insert((key, number));
                    }
                }
            } else if active {
                known.positions.insert((row.try_get_by_index(0)?, key, pos));
            }
        }
        Ok(known)
    }

    pub(super) fn contains(&self, provider: &str, id: i32, key: String) -> bool {
        self.positions
            .contains(&(provider.to_owned(), id.to_string(), key))
    }
}

struct Destination<'a> {
    slug: String,
    first: i32,
    end: i32,
    rows: Option<&'a [Episode]>,
}

impl Destination<'_> {
    fn compare(
        &self,
        row: &mut Row,
        item: &Item,
        n: i32,
        approved: bool,
        reviewed: &Reviewed,
    ) -> &'static str {
        if n > self.end {
            return "outside_season_rule";
        }
        let expected = self.first + (n - 1);
        let Some(guide) = self.rows else {
            return "missing_guide";
        };
        let mut found = guide.iter().filter(|e| e.absolute == Some(expected));
        let Some(ep) = found.next() else {
            return "missing_target";
        };
        if found.next().is_some() {
            return "duplicate_target";
        }
        if reviewed
            .held_guides
            .contains(&(self.slug.clone(), expected))
        {
            return "held_guide";
        }
        row.date_delta_days = item
            .originally_available_at
            .zip(ep.airdate)
            .map(|(a, b)| (a - b).num_days());
        if let Err(reason) = seasons::check_metadata(&item.title, &ep.title, row.date_delta_days) {
            return reason;
        }
        if row.current.is_some() && (!approved || row.current != Some(expected)) {
            return "conflict";
        }
        if approved && row.current.is_none() {
            return "held_guide";
        }
        row.mapped_guide = Some(self.slug.clone());
        row.mapped = Some(expected);
        row.mapped_kind = Some(ep.kind);
        if approved {
            "agrees"
        } else {
            "candidate"
        }
    }
}

struct SeasonAudit<'a> {
    routes: seasons::Links,
    secondary: HashMap<i32, Destination<'a>>,
}

impl Catalog {
    /// Compare the production matcher with proposed positions in one consistent
    /// read transaction. This also works on the pre-identity schema.
    pub async fn audit(&self, db: &DatabaseConnection) -> Result<Vec<Show>, DbErr> {
        let tx = db.begin().await?;
        let reviewed = Reviewed::load(&tx).await?;
        let mut links = if tx
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='season_guide'",
            ))
            .await?
            .is_some()
        {
            seasons::load_with(&tx, Some(self)).await?
        } else {
            HashMap::new()
        };
        let mut guides = HashMap::new();
        let mut episodes = HashMap::new();
        for guide in series::Entity::find().all(&tx).await? {
            guides.insert(guide.slug, (guide.id, guide.anidb_id));
        }
        for ep in episode::Entity::find().all(&tx).await? {
            episodes
                .entry(ep.show_id)
                .or_insert_with(Vec::new)
                .push(matching::guide_episode(&ep));
        }
        let shows = plex_show::Entity::find().all(&tx).await?;
        let hints = self.unlinked(&tx, &shows).await?;
        let mut identified = HashSet::new();
        if tx
            .query_one_raw(super::super::store::sql(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='episode_binding'",
                [],
            ))
            .await?
            .is_some()
        {
            let query="SELECT e.external_key,s.source_key FROM episode_binding b
                 JOIN source_episode s ON s.id=b.source_episode_id
                 JOIN source_entry e ON e.id=s.entry_id
                 JOIN plex_shows h ON h.machine=e.instance AND h.section=e.library AND h.rating_key=e.external_key
                 JOIN current_identity i ON i.source_episode_id=s.id JOIN identity_decision d ON d.id=i.decision_id
                 WHERE s.available=1 AND b.active=1 AND d.state='confirmed' AND d.reason='plex_episode_guid'";
            for row in tx
                .query_all_raw(super::super::store::sql(query, []))
                .await?
            {
                identified.insert((
                    row.try_get_by_index::<String>(0)?,
                    row.try_get_by_index::<String>(1)?,
                ));
            }
        }
        tx.rollback().await?;
        let mut report = Vec::new();
        for show in shows {
            let items: Vec<Item> = serde_json::from_str(&show.episodes)
                .map_err(|_| DbErr::Custom("Unreadable saved inventory".into()))?;
            let linked = show.slug.as_ref().and_then(|slug| guides.get(slug));
            let guide = linked
                .and_then(|(id, _)| episodes.get(id))
                .map(Vec::as_slice)
                .unwrap_or_default();
            let aid = linked.and_then(|(_, id)| *id);
            let tvdb = if super::shifts::jojo(&show) && self.discovery_tv(&show) == Some(262954) {
                Some(262954)
            } else {
                aid.and_then(|id| self.series.get(&id).copied())
            };
            let mut routes = links.remove(&show.rating_key).unwrap_or_default();
            routes.one_piece = aid == Some(one_piece::AID) && one_piece::edition(&show);
            let mut destinations = HashMap::new();
            for link in &routes.guides {
                destinations.insert(link.season, (link.slug.clone(), link.first, link.last));
            }
            if let Some((season, slug)) =
                seasons::suggestion(&show, &items, aid).filter(|_| !show.pinned)
            {
                destinations.entry(season).or_insert((slug, 1, i32::MAX));
            }
            let secondary = destinations
                .into_iter()
                .map(|(s, (slug, first, end))| {
                    let rows = guides
                        .get(&slug)
                        .and_then(|(id, _)| episodes.get(id))
                        .map(Vec::as_slice);
                    (
                        s,
                        Destination {
                            slug,
                            first,
                            end,
                            rows,
                        },
                    )
                })
                .collect();
            let mut rows = self.compare(
                &items,
                guide,
                &show,
                (aid, tvdb),
                &reviewed,
                &SeasonAudit { routes, secondary },
            );
            for (r, item) in rows.iter_mut().zip(items) {
                r.plex_identified =
                    identified.contains(&(show.rating_key.clone(), item.rating_key));
            }
            let mut tvdb = tvdb;
            if let Some(hint) = hints.get(&show.rating_key) {
                tvdb = Some(hint.tv);
                for r in &mut rows {
                    if r.status == "unlinked" {
                        if let Some(&pos) = r
                            .season
                            .zip(r.number)
                            .and_then(|key| hint.positions.get(&key))
                        {
                            r.status = "identity_candidate";
                            r.anidb = Some(pos);
                        }
                    }
                }
            }
            report.push(Show {
                title: show.title,
                year: show.year,
                tvdb,
                guide: show.slug,
                items: rows,
            });
        }
        report.sort_by(|a, b| (&a.title, a.year).cmp(&(&b.title, b.year)));
        Ok(report)
    }

    fn compare(
        &self,
        items: &[Item],
        guide: &[Episode],
        show: &plex_show::Model,
        (aid, tvdb): (Option<i32>, Option<i32>),
        reviewed: &Reviewed,
        audit: &SeasonAudit<'_>,
    ) -> Vec<Row> {
        let mut index = matching::Index::default();
        let mut labels = HashMap::new();
        for episode in guide {
            if let Some(n) = episode.absolute {
                index.add_episode(n, episode);
                labels.insert(n, episode);
            }
        }
        let guide_counts = counts(guide.iter().filter_map(|e| e.absolute));
        let positions = counts(items.iter().map(|i| (i.parent_index, i.index)));
        let keys = counts(items.iter().map(|i| &i.rating_key));
        let mut rows = Vec::new();
        let slug = show.slug.as_deref();
        let local: HashSet<_> = audit
            .routes
            .reviews
            .iter()
            .filter(|r| reviews::is_local(r))
            .map(|r| (Some(r.season), Some(r.number), Some(r.target)))
            .collect();
        for (item, old) in items.iter().zip(audit.routes.classify(items, guide)) {
            let active = audit
                .routes
                .guides
                .iter()
                .find(|l| Some(l.season) == item.parent_index);
            let current_slug = active.map(|l| l.slug.as_str()).or(slug);
            let mut row = Row {
                plex_identified: false,
                local_reviewed: local.contains(&(item.parent_index, item.index, old.absolute)),
                season: item.parent_index,
                number: item.index,
                current: old.absolute,
                current_guide: old.absolute.and(current_slug).map(str::to_owned),
                mapped_guide: None,
                current_kind: old.kind,
                mapped: None,
                date_delta_days: None,
                mapped_kind: None,
                anidb: None,
                anidb_conflicts: vec![],
                anilist: None,
                mal: None,
                status: "no_rule",
            };
            row.status = (|| {
                let (Some(s), Some(n)) = (row.season, row.number) else {
                    return "invalid_position";
                };
                if s < 0
                    || n <= 0
                    || item.rating_key.is_empty()
                    || keys[&item.rating_key] != 1
                    || positions[&(Some(s), Some(n))] != 1
                {
                    return "invalid_position";
                }
                if s == 0 {
                    if let Some(review) = audit
                        .routes
                        .reviews
                        .iter()
                        .find(|r| r.season == 0 && r.number == n)
                    {
                        return if review.approved {
                            "reviewed"
                        } else {
                            "review_exception"
                        };
                    }
                    return "special";
                }
                let Some(slug) = slug else { return "unlinked" };
                let Some(tv) = tvdb else {
                    return "no_series_id";
                };
                if reviewed.contains("tvdb", tv, format!("aired/{s}/{n}")) {
                    return "reviewed";
                }
                let lookup = |provider: &str| -> Result<Option<EpisodeRef>, LookupError> {
                    Ok(self.lookup(tv, s, n, provider)?.filter(|(id, num)| {
                        !reviewed.contains(provider, *id, format!("absolute/none/{num}"))
                    }))
                };
                // Tracker references are independent hints, never guide numbers.
                row.anilist = lookup("anilist").ok().flatten();
                row.mal = lookup("mal").ok().flatten();
                row.anidb = match lookup("anidb") {
                    Ok(v) => v,
                    Err(LookupError::Overflow) => return "feed_conflict",
                    Err(LookupError::Conflict(targets)) => {
                        row.anidb_conflicts = targets
                            .into_iter()
                            .map(|(entry, episode)| CompetingPosition {
                                entry,
                                episode,
                                also_matched_at: None,
                            })
                            .collect();
                        return "feed_conflict";
                    }
                };
                let Some((entry, target)) = row.anidb else {
                    return "no_rule";
                };
                // The guide spans the whole season even where each tracker
                // restarts at one. Never substitute the tracker position.
                if let Some(dest) = audit.secondary.get(&s) {
                    if self.series.get(&entry) != Some(&tv) {
                        return "other_part";
                    }
                    return dest.compare(&mut row, item, n, active.is_some(), reviewed);
                }
                if let Some(review) =
                    audit.routes.reviews.iter().find(|r| {
                        r.season == s && r.number == n && !r.exception && Some(entry) != aid
                    })
                {
                    if review.approved {
                        return "reviewed";
                    }
                    if reviewed
                        .held_guides
                        .contains(&(slug.to_owned(), review.target))
                    {
                        return "held_guide";
                    }
                    row.mapped = Some(review.target);
                    row.mapped_guide = Some(slug.to_owned());
                    row.mapped_kind = Some(review.kind);
                    row.date_delta_days = Some((review.date - review.guide_date).num_days());
                    return "part_candidate";
                }
                if Some(entry) != aid {
                    return "other_part";
                }
                // Guide order crosses a special. Keep each feed's actual hints
                // intact and compare the guide using the bounded aired order.
                let feed_target = target;
                let target =
                    if audit.routes.one_piece && tv == one_piece::TVDB && matches!(s, 15 | 16) {
                        let Some(expected) = one_piece::position(s, n) else {
                            return "outside_guide_order";
                        };
                        expected
                    } else {
                        target
                    };
                if reviewed.held_guides.contains(&(slug.to_owned(), target)) {
                    return "held_guide";
                }
                if !labels.contains_key(&target) {
                    return "missing_target";
                }
                if guide_counts[&target] != 1 {
                    return "duplicate_target";
                }
                row.date_delta_days = item
                    .originally_available_at
                    .zip(labels[&target].airdate)
                    .map(|(item, guide)| (item - guide).num_days());
                if row.current.is_some_and(|old| old != target) {
                    return "conflict";
                }
                if let Some(review) = audit.routes.reviews.iter().find(|r| {
                    !reviews::is_local(r) && r.season == s && r.number == n && r.target == target
                }) {
                    if review.approved {
                        return "reviewed";
                    }
                    if review.exception {
                        return "review_exception";
                    }
                }
                match index.anchor(item) {
                    Err(()) => return "conflict",
                    Ok(Some(anchor)) if anchor != target => return "conflict",
                    Ok(None) => return "no_anchor",
                    _ => {}
                }
                row.mapped_guide = Some(slug.to_owned());
                row.mapped = Some(target);
                row.mapped_kind = Some(labels[&target].kind);
                if row.current.is_some() {
                    if target != feed_target {
                        "guide_agrees"
                    } else {
                        "agrees"
                    }
                } else {
                    "candidate"
                }
            })();
            rows.push(row);
        }
        // Check every claim together, including the first claimant. A duplicate
        // in one destination has no effect on unrelated provider references.
        let claims = counts(rows.iter().filter_map(|r| r.anidb));
        let al = counts(rows.iter().filter_map(|r| r.anilist));
        let mal = counts(rows.iter().filter_map(|r| r.mal));
        for row in &mut rows {
            row.anilist = row.anilist.filter(|p| al[p] == 1);
            row.mal = row.mal.filter(|p| mal[p] == 1);
            if row.anidb.is_some_and(|p| claims[&p] > 1) {
                row.mapped_guide = None;
                row.mapped = None;
                row.mapped_kind = None;
                row.status = "duplicate_target";
            }
        }
        // Only the primary matcher infers positions from other episodes.
        // A matching title with an isolated date discrepancy is weak evidence.
        // Only preview a changed date if another independently anchored title in
        // this season has the same one-day displacement. Never shift the order.
        let shifts = counts(
            rows.iter()
                .filter(|r| r.mapped.is_some())
                .map(|r| (r.season, r.date_delta_days)),
        );
        let existing: HashSet<_> = rows
            .iter()
            .filter_map(|r| r.current_guide.clone().zip(r.current))
            .collect();
        for row in &mut rows {
            if row.status != "candidate" {
                continue;
            }
            if row
                .mapped_guide
                .clone()
                .zip(row.mapped)
                .is_some_and(|k| existing.contains(&k))
            {
                row.status = "duplicate_target";
            } else if row.mapped_guide.as_deref() == slug
                && row.date_delta_days.is_some_and(|days| {
                    days != 0 && (days.abs() != 1 || shifts[&(row.season, row.date_delta_days)] < 2)
                })
            {
                row.status = "date_conflict";
            } else {
                continue;
            }
            row.mapped_guide = None;
            row.mapped = None;
            row.mapped_kind = None;
        }
        // A later season may already agree with a disputed destination.
        // Explain the overlap without giving either feed precedence or
        // letting disputed claims taint the later episode's own match.
        let agreed: HashMap<_, _> = rows
            .iter()
            .filter(|r| r.status == "agrees")
            .filter_map(|r| Some((r.anidb?, (r.season?, r.number?))))
            .collect();
        for row in &mut rows {
            for claim in &mut row.anidb_conflicts {
                claim.also_matched_at = agreed.get(&(claim.entry, claim.episode)).copied();
            }
        }
        rows
    }
}
