//! One-way bridge from the final v13 release. Never consulted to classify new IDs.
use super::{seasons, store::sql, Item};
use crate::api::matching;
use entity::{episode, plex_show, series};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, EntityTrait};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const V13: &str = include_str!("v13.json");

fn invalid() -> DbErr {
    DbErr::Custom("Could not verify the historical episode archive".into())
}

async fn freeze_records(tx: &DatabaseTransaction) -> Result<(), DbErr> {
    if format!("{:x}", Sha256::digest(V13))
        != "380a6d22c34e5145716e77f310f5af82798438c40175d3ffbe0f67576f0e1285"
    {
        return Err(invalid());
    }
    // Preserve the original range fingerprint, even for an unowned position.
    let rules: Vec<Value> = serde_json::from_str(V13).map_err(|_| invalid())?;
    let mut rows = Vec::new();
    for rule in rules {
        let digest = format!("{:x}", Sha256::digest(rule.to_string()));
        for (index, id) in rule["tvdb"]
            .as_array()
            .ok_or_else(invalid)?
            .iter()
            .enumerate()
        {
            let file = &rule["filename"];
            let filename = (!file.is_null()).then(|| {
                json!({
                    "series":file["series"], "aliases":file["aliases"],
                    "digest":file["digests"][index],"url":file["url"]
                })
            });
            rows.push(json!([
                id,
                rule["year"],
                rule["season"],
                rule["first"].as_i64().ok_or_else(invalid)? + index as i64,
                rule["kind"],
                rule["source"],
                rule["conflict"],
                filename,
                digest
            ]));
        }
    }
    tx.execute_raw(sql("INSERT INTO legacy_record
        SELECT value->>0,value->>1,value->>2,value->>3,value->>4,value->>5,value->>6,value->>7,value->>8
        FROM json_each(?)",[Value::Array(rows).to_string().into()])).await?;
    Ok(())
}

pub(super) async fn freeze(tx: &DatabaseTransaction, version: i64) -> Result<(), DbErr> {
    if version != 13 {
        return Ok(());
    }
    let shows = plex_show::Entity::find().all(tx).await?;
    if shows.is_empty() {
        return Ok(());
    }
    freeze_records(tx).await?;
    // Match only the exact pre-existing source, edition, single confirmed story
    // and provider binding. Never join future Plex inventory to the rule file.
    tx.execute_unprepared("INSERT INTO legacy_episode
        (source_episode_id, decision_id, story_episode_id, revision_id, title, edition_year, guide, tvdb)
        SELECT s.id,d.id,p.story_episode_id,s.revision_id,h.title,h.year,h.slug,r.tvdb
        FROM plex_shows h JOIN source_entry e ON e.provider='plex' AND e.instance=h.machine
          AND e.library=h.section AND e.external_key=h.rating_key
        JOIN source_episode s ON s.entry_id=e.id AND s.available=1 AND s.key_kind='rating_key'
        JOIN current_identity i ON i.source_episode_id=s.id
        JOIN identity_decision d ON d.id=i.decision_id AND d.source_episode_id=s.id
        LEFT JOIN decision_part p ON p.decision_id=d.id AND p.sequence=1
        LEFT JOIN episode_binding b ON b.source_episode_id=s.id AND b.active=1
          AND b.story_episode_id=p.story_episode_id AND d.state='confirmed'
          AND NOT EXISTS(SELECT 1 FROM decision_part x WHERE x.decision_id=d.id AND x.sequence>1)
        LEFT JOIN legacy_record r ON r.tvdb=b.tvdb AND r.edition_year=h.year AND e.edition_year=h.year
          AND e.title=h.title AND r.season=b.season AND r.number=b.number
          AND (r.conflict IS NOT NULL OR (h.slug IS NULL AND h.pinned=0
            AND d.reason IN ('plex_episode_guid','reviewed_file_title')))").await?;

    let mut links = seasons::load_with(tx, None).await?;
    let mut by_id = HashMap::new();
    for row in episode::Entity::find().all(tx).await? {
        by_id
            .entry(row.show_id)
            .or_insert_with(Vec::new)
            .push(matching::guide_episode(&row));
    }
    let mut guides = HashMap::new();
    for guide in series::Entity::find().all(tx).await? {
        guides.insert(guide.slug, by_id.remove(&guide.id).unwrap_or_default());
    }
    for show in shows {
        let items: Vec<Item> = serde_json::from_str(&show.episodes).map_err(|_| invalid())?;
        let primary = show
            .slug
            .as_ref()
            .and_then(|slug| guides.get(slug))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let routes = links.remove(&show.rating_key).unwrap_or_default();
        let episodes = routes.classify_historical(&items, primary);
        let mut saved = HashMap::new();
        for (item, ep) in items.iter().zip(&episodes) {
            let review = ep.label_review.as_ref();
            let automatic = review.map_or(ep.kind, |r| r.automatic);
            let evidence = json!({"source":ep.classification_source,"conflict":review.and_then(|r|r.conflict.as_ref()),
                "manual":review.and_then(|r|r.manual),"file_title":review.is_some_and(|r|r.file_title_identified)});
            if saved
                .insert(
                    &item.rating_key,
                    json!([automatic, ep.kind, ep.absolute, evidence]),
                )
                .is_some()
            {
                return Err(invalid());
            }
        }
        let n=tx.execute_raw(sql("UPDATE legacy_episode AS a SET automatic=j.value->>0,
            effective=j.value->>1,absolute=j.value->>2,evidence=j.value->>3
            FROM source_episode s JOIN source_entry e ON e.id=s.entry_id JOIN json_each(?) j ON j.key=s.source_key
            WHERE s.id=a.source_episode_id AND e.provider='plex' AND e.instance=? AND e.library=? AND e.external_key=?",
            [json!(saved).to_string().into(),show.machine.into(),show.section.into(),show.rating_key.into()])).await?;
        if n.rows_affected() != items.len() as u64 || episodes.len() != items.len() {
            return Err(invalid());
        }
    }
    if tx
        .query_one_raw(sql(
            "SELECT 1 FROM legacy_episode WHERE effective IS NULL LIMIT 1",
            [],
        ))
        .await?
        .is_some()
    {
        return Err(invalid());
    }
    Ok(())
}

// A title match must not silently replace a migrated series' local labels.
// An explicit saved guide selection remains available.
pub(in crate::api) async fn unlinked(
    db: &impl ConnectionTrait,
    machine: &str,
) -> Result<std::collections::HashSet<String>, DbErr> {
    db.query_all_raw(sql("SELECT DISTINCT h.rating_key FROM plex_shows h JOIN source_entry e
        ON e.provider='plex' AND e.instance=h.machine AND e.library=h.section AND e.external_key=h.rating_key
        JOIN source_episode s ON s.entry_id=e.id
        JOIN legacy_episode a ON a.source_episode_id=s.id AND a.title=h.title AND a.edition_year IS h.year
        WHERE h.machine=? AND h.slug IS NULL AND a.guide IS NULL
          AND (a.tvdb IS NOT NULL OR EXISTS(SELECT 1 FROM episode_label l WHERE l.source_episode_id=s.id))",[machine.into()])).await?
        .into_iter().map(|row|row.try_get_by_index(0)).collect()
}
