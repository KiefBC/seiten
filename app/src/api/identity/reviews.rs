//! Explicit, revocable matches for unresolved primary-guide positions.
//! A proposal never changes classification until the user approves its evidence.
use super::automatic::{self, shifts};
use super::{counts, kai, matching, normalize_title, one_piece, store::sql, Item};
use crate::{EpisodeReview, EpisodeType};
use entity::{episode, plex_show, series};
use sea_orm::{ColumnTrait, ConnectionTrait, DatabaseTransaction, DbErr, EntityTrait, QueryFilter};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub(super) mod local;

const HUNTER: &str = "hunter-x-hunter";

const SHIPPUDEN: &str = "naruto-shippuden";

#[derive(Clone, Copy)]
enum Edition {
    Hunter,
    Shippuden,
    OnePiece,
}

impl Edition {
    fn identify(show: &plex_show::Model) -> Option<Self> {
        if one_piece::edition(show) {
            return Some(Self::OnePiece);
        }
        let title = normalize_title(&show.title);
        match (show.slug.as_deref()?, show.year?, title.as_str()) {
            (HUNTER, 2011, "hunter x hunter" | "hunter x hunter 2011") => Some(Self::Hunter),
            (SHIPPUDEN, 2007, "naruto shippūden" | "naruto shippuden" | "naruto shippuuden") => {
                Some(Self::Shippuden)
            }
            _ => None,
        }
    }

    fn guide(self) -> (&'static str, i32) {
        match self {
            Self::Hunter => (HUNTER, 8550),
            Self::OnePiece => (one_piece::SLUG, one_piece::AID),
            Self::Shippuden => (SHIPPUDEN, 4880),
        }
    }

    // TVDB aired positions. Keep each exception within its own edition.
    fn position(self, season: i32, n: i32) -> Option<i32> {
        match (self, season, n) {
            (Self::OnePiece, s, n) => one_piece::review_position(s, n),
            (Self::Hunter, 1, 1..=58) => Some(n),
            (Self::Hunter, 2, 1..=78) => Some(58 + n),
            (Self::Hunter, 3, 1..=12) => Some(136 + n),
            (Self::Shippuden, 7, 6) => Some(149),
            (Self::Shippuden, 20, 19) => Some(450),
            _ => None,
        }
    }
}

// An alternate title is normally disqualifying when it matches another
// episode. These two titles are reused on known, distinct broadcast dates.
fn shippuden_collision(
    target: i32,
    title: &str,
    name: &str,
    date: chrono::NaiveDate,
) -> Option<(i32, &'static str)> {
    match (target, title, name, date.to_string().as_str()) {
        (149, "parting", "separation", "2010-02-25") => Some((260, "2012-04-26")),
        (450, "rivals", "rival", "2016-02-25") => Some((258, "2012-04-12")),
        _ => None,
    }
}

fn hunter_exception(
    target: i32,
    delta: i64,
    title: &str,
    name: &str,
    guide_date: chrono::NaiveDate,
) -> Option<bool> {
    // NTV's late-night slots use the previous broadcast day. The recap
    // has a separate date collision with episode 27 and needs its own review.
    Some(match (target, delta, title, name) {
        (26, 7, "then x and x after", "then x and x after")
            if guide_date.to_string() == "2012-04-08" =>
        {
            true
        }
        (108, -1, "komugi x and x gungi", "gungi x of x komugi")
        | (135, -1, "this person x and x this moment", "this day x and x this moment")
        | (136, -1, "homecoming x and x true name", "homecoming x and x real name")
        | (142, -1, "needles x and x debt", "needle x and x debt") => true,
        (137..=148, -1, _, _) if title == name => false,
        _ => return None,
    })
}

pub(super) fn is_local(review: &EpisodeReview) -> bool {
    review.approved && review.token.starts_with(local::PREFIX)
}

pub(super) struct Proposal {
    pub review: EpisodeReview,
    pub key: String,
    pub story: String,
    pub rule: Option<String>,
    source: String,
    current: Option<String>,
}

fn invalid() -> DbErr {
    DbErr::Custom("Episode review is no longer valid".into())
}

pub(super) async fn plan(
    db: &impl ConnectionTrait,
    show: &plex_show::Model,
    items: &[Item],
) -> Result<Vec<Proposal>, DbErr> {
    plan_with(db, show, items, automatic::active().as_deref()).await
}

async fn plan_with(
    db: &impl ConnectionTrait,
    show: &plex_show::Model,
    items: &[Item],
    catalog: Option<&automatic::Catalog>,
) -> Result<Vec<Proposal>, DbErr> {
    plan_for(db, show, items, catalog, false).await
}

async fn plan_for(
    db: &impl ConnectionTrait,
    show: &plex_show::Model,
    items: &[Item],
    catalog: Option<&automatic::Catalog>,
    inspecting: bool,
) -> Result<Vec<Proposal>, DbErr> {
    let Some(slug) = show.slug.as_deref() else {
        return Ok(vec![]);
    };
    let edition = Edition::identify(show);
    if edition.is_none() {
        if show.year.is_none()
            || [HUNTER, SHIPPUDEN, one_piece::SLUG, kai::SLUG].contains(&slug)
            || (slug == "jojos-bizarre-adventure-tv" && !shifts::jojo(show))
        {
            return Ok(vec![]);
        }
        // A saved approval still needs revalidation when the public cache is offline.
        if !inspecting && catalog.is_none() {
            let query="SELECT 1 FROM episode_review r JOIN source_entry e ON e.id=r.entry_id WHERE e.external_key=? LIMIT 1";
            if db
                .query_one_raw(sql(query, [show.rating_key.as_str().into()]))
                .await?
                .is_none()
            {
                return Ok(vec![]);
            }
        }
    }
    let Some(guide) = series::Entity::find()
        .filter(series::Column::Slug.eq(slug))
        .one(db)
        .await?
    else {
        return Ok(vec![]);
    };
    let aid = guide.anidb_id;
    if edition.is_some_and(|e| Some(e.guide().1) != aid) {
        return Ok(vec![]);
    }
    let episodes: Vec<_> = episode::Entity::find()
        .filter(episode::Column::ShowId.eq(guide.id))
        .all(db)
        .await?
        .iter()
        .map(matching::guide_episode)
        .collect();
    let provider = !inspecting && slug != "bleach" && (aid.is_some() || shifts::jojo(show));
    let mut sources = HashMap::new();
    let mut skipped = HashSet::new();
    let query="SELECT s.source_key,s.id,r.rule_id,r.evidence,d.rule_id,d.state,d.origin,g.season,s.available,d.reason
        FROM source_entry e JOIN source_episode s ON s.entry_id=e.id
        JOIN current_identity i ON i.source_episode_id=s.id JOIN identity_decision d ON d.id=i.decision_id
        LEFT JOIN episode_review r ON r.source_episode_id=s.id
        LEFT JOIN season_guide g ON g.entry_id=e.id AND g.primary_slug=?
        WHERE e.provider='plex' AND e.instance=? AND e.library=? AND e.external_key=?
          AND e.title=? AND e.edition_year=? AND s.key_kind='rating_key'";
    for row in db
        .query_all_raw(sql(
            query,
            [
                slug.into(),
                show.machine.as_str().into(),
                show.section.as_str().into(),
                show.rating_key.as_str().into(),
                show.title.as_str().into(),
                show.year.into(),
            ],
        ))
        .await?
    {
        if let Some(season) = row.try_get_by_index::<Option<i32>>(7)? {
            skipped.insert(season);
        }
        if row.try_get_by_index::<String>(5)? != "conflict"
            && row.try_get_by_index::<String>(6)? != "manual"
        {
            sources.insert(row.try_get_by_index::<String>(0)?, row);
        }
    }
    let mut stories = HashMap::new();
    let query="SELECT ep.number,p.story_episode_id FROM source_entry e JOIN source_episode s ON s.entry_id=e.id
        JOIN episode_position ep ON ep.source_episode_id=s.id
        JOIN current_identity i ON i.source_episode_id=s.id JOIN identity_decision d ON d.id=i.decision_id
        JOIN decision_part p ON p.decision_id=d.id
        WHERE e.provider='animefillerlist' AND e.external_key=? AND e.anidb_series_id IS ?
        AND s.available=1 AND d.state='confirmed' AND ep.ordering='absolute'";
    for r in db
        .query_all_raw(sql(query, [slug.into(), aid.into()]))
        .await?
    {
        stories.insert(
            r.try_get_by_index::<i32>(0)?,
            r.try_get_by_index::<String>(1)?,
        );
    }
    let mut baseline = matching::classify_except(items, &episodes, |s| skipped.contains(&s));
    if matches!(edition, Some(Edition::OnePiece)) {
        one_piece::guard(items, &episodes, &mut baseline);
    }
    let evidence = shifts::ShiftEvidence {
        show,
        items,
        guide: &episodes,
        aid,
        skipped: &skipped,
    };
    let shifted = if provider && edition.is_none() {
        evidence.targets(db, catalog).await?
    } else {
        HashMap::new()
    };
    let claimed = counts(baseline.iter().filter_map(|r| r.absolute));
    let keys = counts(items.iter().map(|i| &i.rating_key));
    let positions = counts(items.iter().map(|i| (i.parent_index, i.index)));
    let numbers = counts(episodes.iter().filter_map(|e| e.absolute));
    let primary = if provider {
        evidence
            .primary_targets(db, catalog, &baseline, |item, target| {
                !item.rating_key.is_empty()
                    && keys[&item.rating_key] == 1
                    && positions[&(item.parent_index, item.index)] == 1
                    && numbers.get(&target) == Some(&1)
                    && stories.contains_key(&target)
                    && sources.contains_key(&item.rating_key)
            })
            .await?
    } else {
        HashMap::new()
    };
    let mut plan = vec![];
    for (item, old) in items.iter().zip(baseline) {
        let (Some(season), Some(number), Some(date)) =
            (item.parent_index, item.index, item.originally_available_at)
        else {
            continue;
        };
        let Some(src) = sources.get(&item.rating_key) else {
            continue;
        };
        let current: Option<String> = src.try_get_by_index(2)?;
        let saved: Option<String> = src.try_get_by_index(3)?;
        // Local reviews can only attest to a match that the current guide
        // already classifies. Never offer these as new online proposals.
        let local = inspecting
            || saved
                .as_deref()
                .is_some_and(|s| s.starts_with(local::PREFIX));
        if local {
            if inspecting && current.is_some()
                || !src.try_get_by_index::<bool>(8)?
                || item.rating_key.is_empty()
                || season <= 0
                || number <= 0
                || old.kind == EpisodeType::Unknown
                || !old
                    .absolute
                    .is_some_and(|n| n > 0 && claimed.get(&n) == Some(&1))
            {
                continue;
            }
        } else if !provider {
            continue;
        }
        let classified = if local {
            old.absolute.map(|number| shifts::PrimaryTarget {
                number,
                individual: true,
            })
        } else {
            primary.get(&(season, number)).copied()
        };
        let Some(target) = classified
            .map(|p| p.number)
            .or_else(|| edition.and_then(|e| e.position(season, number)))
            .or_else(|| shifted.get(&(season, number)).copied())
        else {
            continue;
        };
        if skipped.contains(&season)
            || (classified.is_none() && (old.absolute.is_some() || claimed.contains_key(&target)))
            || keys[&item.rating_key] != 1
            || positions[&(Some(season), Some(number))] != 1
            || numbers.get(&target) != Some(&1)
        {
            continue;
        }
        let (Some(story), Some(ep)) = (
            stories.get(&target),
            episodes.iter().find(|e| e.absolute == Some(target)),
        ) else {
            continue;
        };
        let Some(guide_date) = ep.airdate else {
            continue;
        };
        let title = normalize_title(&item.title);
        let name = normalize_title(&ep.title);
        let delta = (date - guide_date).num_days();
        if title.is_empty() || name.is_empty() || ep.kind == EpisodeType::Unknown {
            continue;
        }
        if local && (old.kind != ep.kind || (delta != 0 && title != name)) {
            continue;
        }
        let mut same_title = episodes
            .iter()
            .filter(|e| e.absolute != Some(target) && normalize_title(&e.title) == title);
        let (exception, title_at) = match edition {
            _ if classified.is_some() => (classified.is_some_and(|p| p.individual), None),
            None => (false, None),
            Some(Edition::Hunter) => {
                if same_title.next().is_some() {
                    continue;
                }
                let exception = hunter_exception(target, delta, &title, &name, guide_date);
                let Some(exception) = exception else {
                    continue;
                };
                (exception, None)
            }
            Some(Edition::OnePiece) => {
                if !one_piece::evidence(target, &title, &name, date, guide_date, ep.kind)
                    || same_title.next().is_some()
                {
                    continue;
                }
                (true, None)
            }
            Some(Edition::Shippuden) => {
                if delta != 0
                    || ep.kind != EpisodeType::Filler
                    || episodes
                        .iter()
                        .any(|e| e.absolute != Some(target) && e.airdate == Some(date))
                {
                    continue;
                }
                let Some((other, other_date)) = shippuden_collision(target, &title, &name, date)
                else {
                    continue;
                };
                let Some(alias) = same_title.next() else {
                    continue;
                };
                if same_title.next().is_some()
                    || alias.absolute != Some(other)
                    || numbers.get(&other) != Some(&1)
                    || !alias.airdate.is_some_and(|d| d.to_string() == other_date)
                    || !stories.contains_key(&other)
                {
                    continue;
                }
                (true, Some(other))
            }
        };
        let source: String = src.try_get_by_index(1)?;
        let evidence = serde_json::to_vec(&(
            &source, story, season, number, target, title, date, name, guide_date, ep.kind,
        ))
        .map_err(|_| invalid())?;
        // Preserve legacy review digests. A primary guide approval also
        // belongs to the linked AniDB entry that corroborated the position.
        let mut digest = Sha256::new();
        if local {
            digest.update(
                serde_json::to_vec(&(
                    local::PREFIX,
                    slug,
                    aid,
                    &show.title,
                    show.year,
                    &item.title,
                    &ep.title,
                ))
                .map_err(|_| invalid())?,
            );
        } else if let (Some(proposal), Some(id)) = (classified, aid) {
            if proposal.individual {
                digest.update(b"edition-variant-v1");
            } else if delta == 0 {
                digest.update(b"numbered-part-v1");
            } else {
                digest.update(b"primary-date-v1");
            }
            digest.update(id.to_be_bytes());
        }
        let prefix = if local { local::PREFIX } else { "" };
        let token = format!("{prefix}{:x}", digest.chain_update(evidence).finalize());
        let rule = current.clone().filter(|_| saved.as_ref() == Some(&token));
        if classified.is_some()
            && rule.is_none()
            && src.try_get_by_index::<String>(5)? != "candidate"
            && src.try_get_by_index::<String>(9)? != "plex_episode_guid"
        {
            continue;
        }
        if !inspecting
            && rule.is_none()
            && (local || (classified.is_some() || edition.is_none()) && catalog.is_none())
        {
            continue;
        }
        let approved = rule.is_some()
            && rule == src.try_get_by_index::<Option<String>>(4)?
            && src.try_get_by_index::<String>(5)? == "confirmed";
        plan.push(Proposal {
            source,
            current,
            rule,
            story: story.clone(),
            key: item.rating_key.clone(),
            review: EpisodeReview {
                token,
                season,
                number,
                target,
                title: item.title.clone(),
                guide_title: ep.title.clone(),
                title_at,
                date,
                guide_date,
                kind: ep.kind,
                exception,
                approved,
            },
        });
    }
    // Isolated date differences are never eligible for group approval.
    let corroborated = plan.iter().filter(|p| !p.review.exception).count() >= 2;
    for p in &mut plan {
        if !corroborated && p.rule.is_none() {
            p.review.exception = true;
        }
    }
    plan.sort_by_key(|p| p.review.target);
    Ok(plan)
}

pub(super) async fn load(
    db: &impl ConnectionTrait,
    shows: &mut HashMap<String, super::seasons::Links>,
    catalog: Option<&automatic::Catalog>,
    only: Option<&str>,
) -> Result<(), DbErr> {
    // Read-only audits may target the pre-review schema.
    if db
        .query_one_raw(sql(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='episode_review'",
            [],
        ))
        .await?
        .is_none()
    {
        return Ok(());
    }
    let mut query = plex_show::Entity::find().filter(plex_show::Column::Slug.is_not_null());
    if let Some(id) = only {
        query = query.filter(plex_show::Column::RatingKey.eq(id));
    }
    let mut saved = HashSet::new();
    if catalog.is_none() {
        let select="SELECT DISTINCT e.external_key FROM episode_review r JOIN source_entry e ON e.id=r.entry_id";
        for row in db.query_all_raw(sql(select, [])).await? {
            saved.insert(row.try_get_by_index::<String>(0)?);
        }
    }
    for show in query.all(db).await? {
        if catalog.is_none()
            && !kai::edition(&show)
            && Edition::identify(&show).is_none()
            && !saved.contains(&show.rating_key)
        {
            continue;
        }
        let items: Vec<Item> = serde_json::from_str(&show.episodes).map_err(|_| invalid())?;
        if let Some(order) = kai::detect(db, &show, &items).await? {
            let links = shows.entry(show.rating_key.clone()).or_default();
            if !links.guides.iter().any(|g| g.season == 2) {
                links.kai = Some(order);
            }
        }
        if one_piece::edition(&show)
            && series::Entity::find()
                .filter(series::Column::Slug.eq(one_piece::SLUG))
                .filter(series::Column::AnidbId.eq(one_piece::AID))
                .one(db)
                .await?
                .is_some()
        {
            shows.entry(show.rating_key.clone()).or_default().one_piece = true;
        }
        for p in plan_with(db, &show, &items, catalog).await? {
            let links = shows.entry(show.rating_key.clone()).or_default();
            if p.review.approved {
                links
                    .confirmed
                    .insert(p.key, (p.review.target, p.review.kind));
            }
            links.reviews.push(p.review);
        }
    }
    Ok(())
}

// Validate the complete request before changing any pointers. The caller
// owns the writer lock and commits only after the ledger confirms the result.
pub(in crate::api) async fn apply(
    tx: &DatabaseTransaction,
    show: &plex_show::Model,
    tokens: &[String],
    approve: bool,
) -> Result<(), DbErr> {
    apply_with(tx, show, tokens, approve, automatic::active().as_deref()).await
}

pub(super) async fn apply_with(
    tx: &DatabaseTransaction,
    show: &plex_show::Model,
    tokens: &[String],
    approve: bool,
    catalog: Option<&automatic::Catalog>,
) -> Result<(), DbErr> {
    if tokens.is_empty() || tokens.len() > 148 {
        return Err(invalid());
    }
    let items: Vec<Item> = serde_json::from_str(&show.episodes).map_err(|_| invalid())?;
    let chosen: Vec<_> = plan_with(tx, show, &items, catalog)
        .await?
        .into_iter()
        .filter(|p| tokens.contains(&p.review.token))
        .collect();
    if chosen.len() != tokens.len()
        || chosen
            .iter()
            .any(|p| p.review.approved == approve || (tokens.len() > 1 && p.review.exception))
    {
        return Err(invalid());
    }
    persist(tx, show, chosen, approve, catalog).await
}

async fn persist(
    tx: &DatabaseTransaction,
    show: &plex_show::Model,
    chosen: Vec<Proposal>,
    approve: bool,
    catalog: Option<&automatic::Catalog>,
) -> Result<(), DbErr> {
    let slug = show.slug.as_deref().ok_or_else(invalid)?;
    let tokens: HashSet<_> = chosen.iter().map(|p| p.review.token.clone()).collect();
    let mut removed = vec![];
    for p in chosen {
        let r = p.review;
        if !approve {
            let deletion = tx
                .execute_raw(sql(
                    "DELETE FROM episode_review WHERE source_episode_id=? AND evidence=?",
                    [p.source.as_str().into(), r.token.into()],
                ))
                .await?;
            if deletion.rows_affected() != 1 {
                return Err(invalid());
            }
            removed.push((p.source, p.rule.ok_or_else(invalid)?));
            continue;
        }
        let rule = Uuid::new_v4().to_string();
        tx.execute_raw(sql(
            "INSERT INTO mapping_rule(id,source_entry_id,destination_entry_id,action,origin,
             source_order,source_kind,source_season,source_start,source_end,
             destination_order,destination_kind,destination_season,destination_start,revision_id,predecessor)
             SELECT ?,s.entry_id,g.id,'map','manual','plex',?,?,?,?,'absolute','regular','none',?,s.revision_id,?
             FROM source_episode s JOIN source_entry g ON g.provider='animefillerlist' AND g.external_key=?
             WHERE s.id=? AND s.available=1",
            [rule.as_str().into(),(if r.season==0 {"special"} else {"regular"}).into(),r.season.to_string().into(),r.number.into(),r.number.into(),r.target.into(),p.current.into(),slug.into(),p.source.as_str().into()])).await?;
        tx.execute_raw(sql(
            "INSERT INTO episode_review(entry_id,source_episode_id,rule_id,evidence)
             SELECT entry_id,id,?,? FROM source_episode WHERE id=?
             ON CONFLICT(source_episode_id) DO UPDATE SET rule_id=excluded.rule_id,evidence=excluded.evidence",
            [rule.into(),r.token.into(),p.source.into()])).await?;
    }
    super::write_show(tx, show).await?;
    // The proposal itself may be unavailable offline after removal.
    // Check the persisted decision directly instead of requiring a new offer.
    if !approve {
        for (source, rule) in removed {
            let query =
                "SELECT 1 FROM current_identity i JOIN identity_decision d ON d.id=i.decision_id
                       WHERE i.source_episode_id=? AND d.rule_id IS NOT ?";
            if tx
                .query_one_raw(sql(query, [source.into(), rule.into()]))
                .await?
                .is_none()
            {
                return Err(invalid());
            }
        }
        return Ok(());
    }
    let items: Vec<Item> = serde_json::from_str(&show.episodes).map_err(|_| invalid())?;
    let verified = plan_with(tx, show, &items, catalog)
        .await?
        .into_iter()
        .filter(|p| p.review.approved == approve && tokens.contains(&p.review.token))
        .count();
    if verified != tokens.len() {
        return Err(invalid());
    }
    Ok(())
}
