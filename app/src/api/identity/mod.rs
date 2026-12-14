//! The default guide retains the original matcher. Explicit season links
//! read only confirmed, scoped decisions from the identity ledger.
use std::collections::HashMap;
use std::path::PathBuf;

use entity::{episode, identity as migration, plex_show, series};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbErr, EntityTrait,
    ExprTrait, QueryFilter, TransactionTrait,
};
use uuid::Uuid;

use super::{anidb::normalize_title, matching, plex::Item, resolver::counts};
use crate::EpisodeType;

pub(super) mod archive;
pub mod automatic;
pub mod catalog;
pub(super) mod external;
pub(super) mod file_titles;
mod kai;
pub(super) mod labels;
mod one_piece;
pub(crate) mod reviews;
pub use reviews::local::{review_local, LocalReview};
pub(crate) mod seasons;
mod store;
mod supplemental;
pub(super) use store::insert;
pub use store::providers;
use store::{Decision, Entry, Observation};

/// Called before webhooks or any other writer starts.
pub async fn initialize(db: &DatabaseConnection) -> Result<Option<PathBuf>, DbErr> {
    let version = migration::check_version(db).await?;
    if version == migration::LATEST {
        return Ok(None);
    }
    let backup = migration::backup(db).await?;
    let tx = db.begin().await?;
    if version == 0 {
        backfill(db, &tx).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(1)")
            .await?;
    }
    if version < 2 {
        tx.execute_unprepared(migration::PROVIDER_RULES).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(2)")
            .await?;
    }
    if version < 3 {
        tx.execute_unprepared(migration::SEASON_GUIDES).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(3)")
            .await?;
    }
    if version < 4 {
        tx.execute_unprepared(migration::EPISODE_REVIEWS).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(4)")
            .await?;
    }
    if version < 5 {
        tx.execute_unprepared(migration::EPISODE_BINDINGS).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(5)")
            .await?;
    }
    if version < 6 {
        tx.execute_unprepared(migration::SPECIAL_BINDINGS).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(6)")
            .await?;
    }
    if version < 7 {
        tx.execute_unprepared(migration::MEDIA).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(7)")
            .await?;
    }
    if version < 8 {
        tx.execute_unprepared(migration::PROBES).await?;
        if version == 7 {
            super::scanner::backfill(&tx).await?;
        }
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(8)")
            .await?;
    }
    if version < 9 {
        tx.execute_unprepared(migration::CONTENT).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(9)")
            .await?;
    }
    if version < 10 {
        tx.execute_unprepared(migration::EVIDENCE).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(10)")
            .await?;
    }
    if version < 11 {
        tx.execute_unprepared(migration::NOTIFICATIONS).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(11)")
            .await?;
    }
    if version < 12 {
        tx.execute_unprepared(migration::UNLISTED).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(12)")
            .await?;
    }
    if version < 13 {
        tx.execute_unprepared(migration::LABELS).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(13)")
            .await?;
    }
    if version < 14 {
        tx.execute_unprepared(migration::ARCHIVE).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(14)")
            .await?;
    }
    if version < 15 {
        tx.execute_unprepared(migration::CATALOG).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(15)")
            .await?;
    }
    if version < 16 {
        tx.execute_unprepared(migration::CLASSIFICATION).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(16)")
            .await?;
    }
    if version < 17 {
        tx.execute_unprepared(migration::REVIEWS).await?;
        tx.execute_unprepared("INSERT INTO identity_migration(version) VALUES(17)")
            .await?;
    }
    tx.execute_unprepared(migration::ALTERNATE_ORDER).await?;
    // Project the v13 archive using the original label fingerprints, then
    // authorize only verified active corrections to follow their story.
    if version == 13 {
        archive::freeze(&tx, version).await?;
    }
    if version < 16 {
        labels::bind_verified(&tx).await?;
    }
    migration::finish(&tx).await?;
    tx.commit().await?;
    Ok(backup)
}

async fn backfill(db: &DatabaseConnection, tx: &DatabaseTransaction) -> Result<(), DbErr> {
    db.get_schema_registry("entity::*").sync(tx).await?;
    // Older caches can have duplicate guide positions. Preserve every row
    // and hold the affected position until a clean refresh.
    if tx.execute_unprepared("CREATE UNIQUE INDEX IF NOT EXISTS episodes_show_number ON episodes(show_id, episode_num)").await.is_err() {
        eprintln!("Could not enforce unique legacy guide numbers");
    }
    tx.execute_unprepared(migration::SCHEMA).await?;
    let mut episodes = HashMap::<Uuid, Vec<_>>::new();
    for ep in episode::Entity::find().all(tx).await? {
        episodes.entry(ep.show_id).or_default().push(ep);
    }
    for show in series::Entity::find().all(tx).await? {
        write_guide(
            tx,
            &show,
            episodes.remove(&show.id).unwrap_or_default(),
            HashMap::new(),
        )
        .await?;
    }
    if !episodes.is_empty() {
        return Err(DbErr::Custom("Guide episodes without a parent".into()));
    }
    for show in plex_show::Entity::find().all(tx).await? {
        publish_show(tx, &show, false).await?;
    }
    Ok(())
}

async fn write_guide(
    tx: &DatabaseTransaction,
    show: &series::Model,
    rows: Vec<episode::Model>,
    mut raw_labels: HashMap<i32, String>,
) -> Result<(), DbErr> {
    let mut by_number = std::collections::BTreeMap::new();
    for row in rows {
        let n = row.episode_num;
        let ep = matching::guide_episode(&row);
        let item = Observation {
            key: n.to_string(),
            season: None,
            number: Some(n),
            title: ep.title,
            date: ep.airdate,
            anidb: row.anidb_id,
            raw_label: raw_labels.remove(&n),
            label: Some(match ep.kind {
                EpisodeType::Canon => "canon",
                EpisodeType::AnimeCanon => "anime_canon",
                EpisodeType::Mixed => "mixed",
                EpisodeType::Unknown => "unknown",
                EpisodeType::Filler => "filler",
            }),
        };
        if by_number.insert(n, item).is_some() {
            by_number.insert(
                n,
                Observation {
                    key: n.to_string(),
                    number: Some(n),
                    label: Some("unknown"),
                    ..Default::default()
                },
            );
        }
    }
    let items: Vec<_> = by_number.into_values().collect();
    let entry = Entry::guide(tx, show, &items).await?;
    let series_id = entry.story_series(tx, &show.title).await?;
    entry
        .publish(tx, &items, Some(&series_id), None, |item| {
            if item.number.is_some_and(|n| n > 0)
                && !item.title.is_empty()
                && item.title != "Conflicting guide entries"
            {
                Decision::Guide
            } else {
                Decision::Conflict("invalid_guide_position")
            }
        })
        .await
}

pub(super) async fn write_show(
    tx: &DatabaseTransaction,
    show: &plex_show::Model,
) -> Result<(), DbErr> {
    publish_show(tx, show, true).await
}
async fn publish_show(
    tx: &DatabaseTransaction,
    show: &plex_show::Model,
    with_seasons: bool,
) -> Result<(), DbErr> {
    let inventory: Vec<Item> = serde_json::from_str(&show.episodes)
        .map_err(|_| DbErr::Custom("Invalid saved Plex inventory".into()))?;
    let kai_order = kai::detect(tx, show, &inventory).await?;
    let mut reviewed = HashMap::new();
    if with_seasons {
        for p in reviews::plan(tx, show, &inventory).await? {
            if let Some(rule) = p.rule {
                reviewed.insert(p.key, (p.story, rule));
            }
        }
    }
    let mut items: Vec<_> = inventory
        .into_iter()
        .map(|item| Observation {
            key: item.rating_key,
            season: item.parent_index,
            number: item.index,
            title: item.title,
            date: item.originally_available_at,
            ..Default::default()
        })
        .collect();
    items.sort_by(|a, b| a.key.cmp(&b.key));
    let entry = Entry::plex(tx, show, &items).await?;
    let link = entry.guide_link(tx, show).await?;
    let routes = if with_seasons {
        seasons::targets(tx, show).await?
    } else {
        Default::default()
    };
    let seasonal = |item: &Observation| {
        let route = routes.get(&item.season?)?;
        Some(route.resolve(item, item.number?))
    };
    let claims = counts(items.iter().filter_map(|item| match seasonal(item)? {
        Decision::Season { story, .. } => Some(story),
        _ => None,
    }));
    let positions = counts(items.iter().map(|item| (item.season, item.number)));
    let signatures = counts(
        items
            .iter()
            .filter(|item| !item.season.is_some_and(|s| routes.contains_key(&s)))
            .filter_map(|item| item.date.map(|date| (normalize_title(&item.title), date))),
    );
    let external = if with_seasons {
        external::active(tx, show, false).await?
    } else {
        HashMap::new()
    };
    let anchors = entry.anchors(tx).await?;
    let kai = kai::edition(show);
    let one_piece = one_piece::edition(show);
    entry
        .publish(tx, &items, None, link.as_deref(), |item| {
            let (Some(season), Some(number)) = (item.season, item.number) else {
                return Decision::Candidate("missing_position");
            };
            if season < 0 || number <= 0 || positions[&(item.season, item.number)] != 1 {
                return Decision::Conflict("invalid_plex_position");
            }
            if let Some((story, rule)) = reviewed.get(&item.key) {
                return Decision::Reviewed {
                    story: story.clone(),
                    rule: rule.clone(),
                };
            }
            let external_or_candidate =
                |reason| match external.get(&(item.key.clone(), season, number)) {
                    Some(story) => Decision::Confirmed {
                        story: story.clone(),
                        reason: "plex_episode_guid",
                    },
                    None => Decision::Candidate(reason),
                };
            // Season zero can have an identity, but never inherits an aired
            // position through the regular title, date or season matchers.
            if season == 0 {
                return external_or_candidate("special");
            }
            if let Some(decision) = seasonal(item) {
                if matches!(&decision,Decision::Season{story,..} if claims[story]>1) {
                    return Decision::Candidate("duplicate_season_target");
                }
                return decision;
            }
            let Some(date) = item.date else {
                if show.slug.is_none() && !show.pinned {
                    if let Some(story) = external.get(&(item.key.clone(), season, number)) {
                        return Decision::Confirmed {
                            story: story.clone(),
                            reason: "reviewed_file_title",
                        };
                    }
                }
                return Decision::Candidate("missing_date");
            };
            let key = (normalize_title(&item.title), date);
            match anchors.get(&key) {
                Some(Some(anchor)) if !key.0.is_empty() && signatures[&key] == 1 => {
                    if kai_order.is_some_and(|order| !order.allows(season, number, anchor.number)) {
                        return Decision::Candidate("outside_guide_order");
                    }
                    if one_piece
                        && anchor.aid == Some(one_piece::AID)
                        && !one_piece::allows(season, number, anchor.number)
                    {
                        return Decision::Candidate("outside_guide_order");
                    }
                    Decision::Confirmed {
                        story: anchor.story.clone(),
                        reason: "unique_title_and_date",
                    }
                }
                Some(_) => Decision::Conflict("ambiguous_title_and_date"),
                None if kai => {
                    let alias = kai::title_alias(kai_order, season, number, &key.0, date, &anchors);
                    match alias {
                        Some(anchor)
                            if items.iter().filter(|i| i.date == Some(date)).count() == 1 =>
                        {
                            Decision::Confirmed {
                                story: anchor.story.clone(),
                                reason: "kai_title_alias",
                            }
                        }
                        _ => Decision::Candidate("insufficient_evidence"),
                    }
                }
                None => external_or_candidate("insufficient_evidence"),
            }
        })
        .await
}

// A complete scan can retire missing items in the sections actually scanned.
// Failed or partial scans never reach publication.
pub(super) async fn sync_library(
    tx: &DatabaseTransaction,
    machine: &str,
    sections: &[super::plex::Section],
) -> Result<(), DbErr> {
    use sea_orm::{DbBackend, Statement};
    for section in sections {
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "UPDATE source_episode SET available=0 WHERE available=1 AND entry_id IN (
            SELECT id FROM source_entry e WHERE provider='plex' AND instance=? AND library=?
            AND NOT EXISTS (SELECT 1 FROM plex_shows p WHERE p.machine=e.instance AND p.section=e.library
            AND p.rating_key=e.external_key))",
            [machine.into(),section.key.as_str().into()])).await?;
    }
    for show in plex_show::Entity::find().all(tx).await? {
        write_show(tx, &show).await?;
    }
    Ok(())
}

pub(in crate::api) async fn confirm_guide_link(
    tx: &DatabaseTransaction,
    catalog: &automatic::Catalog,
    id: &str,
    slug: &str,
    aid: i32,
) -> Result<(), DbErr> {
    use sea_orm::{ActiveModelTrait, Set};
    let stale = || DbErr::Custom("Series link is no longer supported".into());
    let shows = plex_show::Entity::find().all(tx).await?;
    if !shows
        .iter()
        .any(|s| s.rating_key == id && s.slug.as_deref() == Some(slug))
        || catalog.guide_links(tx, &shows).await?.get(id).map(|v| v.0) != Some(aid)
    {
        return Err(stale());
    }
    let guide = series::Entity::find()
        .filter(series::Column::Slug.eq(slug))
        .filter(series::Column::AnidbId.is_null())
        .one(tx)
        .await?
        .ok_or_else(stale)?;
    let mut link: series::ActiveModel = guide.into();
    link.anidb_id = Set(Some(aid));
    let saved = link.update(tx).await?;
    sync_guide(tx, &saved, HashMap::new()).await
}

pub(super) async fn sync_guide(
    tx: &DatabaseTransaction,
    show: &series::Model,
    raw_labels: HashMap<i32, String>,
) -> Result<(), DbErr> {
    let rows = episode::Entity::find()
        .filter(episode::Column::ShowId.eq(show.id))
        .all(tx)
        .await?;
    write_guide(tx, show, rows, raw_labels).await?;
    providers::refresh(tx, Some(&show.slug)).await?;
    let also = seasons::linked_shows(tx, &show.slug).await?;
    for linked in plex_show::Entity::find()
        .filter(
            plex_show::Column::Slug
                .eq(&show.slug)
                .or(plex_show::Column::RatingKey.is_in(also)),
        )
        .all(tx)
        .await?
    {
        write_show(tx, &linked).await?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub enum Reference<'a> {
    Provider(super::resolver::Position<'a>),
    Guide {
        slug: &'a str,
        number: i32,
    },
    Plex {
        machine: &'a str,
        section: &'a str,
        show: &'a str,
        key: &'a str,
    },
}

/// Return the ordered story UUIDs for this exact, currently available
/// reference. Unresolved, retired and blocked references yield no IDs.
pub async fn confirmed(
    db: &impl ConnectionTrait,
    reference: Reference<'_>,
) -> Result<Vec<Uuid>, DbErr> {
    use sea_orm::{DbBackend, Statement};
    let (provider, instance, library, entry, kind, key) = match reference {
        Reference::Provider(position) => {
            use super::resolver::{Order, Provider};
            if !position.valid() {
                return Ok(vec![]);
            }
            let name = match position.entry.provider {
                Provider::Tvdb => "tvdb",
                Provider::AniList => "anilist",
                Provider::MyAnimeList => "mal",
                Provider::AniDb => "anidb",
                Provider::AnimeFillerList if position.order == Order::Absolute => "animefillerlist",
                Provider::AnimeFillerList => return Ok(vec![]),
            };
            if position.entry.provider == Provider::AnimeFillerList {
                (
                    name,
                    "",
                    "",
                    position.entry.key,
                    "guide_number",
                    position.number.to_string(),
                )
            } else {
                (
                    name,
                    "",
                    "",
                    position.entry.key,
                    "provider_position",
                    providers::position_key(position),
                )
            }
        }
        Reference::Guide { slug, number } => (
            "animefillerlist",
            "",
            "",
            slug,
            "guide_number",
            number.to_string(),
        ),
        Reference::Plex {
            machine,
            section,
            show,
            key,
        } => ("plex", machine, section, show, "rating_key", key.to_owned()),
    };
    db.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "SELECT p.story_episode_id FROM source_entry e
         JOIN source_episode s ON s.entry_id=e.id
         JOIN current_identity c ON c.source_episode_id=s.id
         JOIN identity_decision d ON d.id=c.decision_id
         JOIN decision_part p ON p.decision_id=d.id
         WHERE e.provider=? AND e.instance=? AND e.library=? AND e.external_key=?
         AND s.key_kind=? AND s.source_key=? AND s.available=1 AND d.state='confirmed'
         ORDER BY p.sequence",
        [
            provider.into(),
            instance.into(),
            library.into(),
            entry.into(),
            kind.into(),
            key.into(),
        ],
    ))
    .await?
    .into_iter()
    .map(|row| {
        let text: String = row.try_get_by_index(0)?;
        Uuid::parse_str(&text).map_err(|_| DbErr::Custom("Invalid stored story UUID".into()))
    })
    .collect()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) async fn drop_evidence(db: &DatabaseConnection) {
    db.execute_unprepared(
        "DROP TABLE episode_label; DROP TABLE unlisted_review; DROP TABLE unlisted_candidate; DROP TABLE unlisted_comparison;
        DROP TABLE media_change; DROP TABLE media_target_run; DROP TABLE media_delivery; DROP TABLE media_signal;
        DROP TABLE current_media_link; DROP TABLE media_link_part;
        DROP TABLE media_link_decision; DROP TABLE media_claim;
        DROP TABLE media_source_anchor; DROP TABLE media_source_ref; DROP TABLE media_audit;",
    )
    .await
    .unwrap();
}
