//! Observations are distinct from accepted stories. Only the reviewed
//! decision path can promote a candidate, without modifying a guide or label.
use super::{store::sql, Item};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[cfg(test)]
mod tests;

fn invalid() -> DbErr {
    DbErr::Custom("Invalid provider observation".into())
}
fn fingerprint(value: &impl serde::Serialize) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).expect("serializable identity inputs"))
    )
}

type Ids = BTreeSet<(String, String)>;

fn ids(item: &Item, kind: &str) -> Ids {
    let mut result = Ids::new();
    for raw in item
        .guids
        .iter()
        .map(|g| g.id.as_str())
        .chain(item.guid.as_deref())
    {
        let Some((ns, id)) = raw.split_once("://") else {
            continue;
        };
        let valid = match ns {
            "tvdb" | "tmdb" | "tvmaze" => {
                !id.starts_with('0')
                    && id
                        .parse::<u64>()
                        .is_ok_and(|n| n > 0 && n.to_string() == id)
            }
            "imdb" => id.strip_prefix("tt").is_some_and(|s| {
                (7..=12).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
            }),
            "plex" => id.split_once('/').is_some_and(|(k, v)| {
                k == kind && v.len() == 24 && v.bytes().all(|b| b.is_ascii_hexdigit())
            }),
            _ => false,
        };
        if valid {
            result.insert((ns.to_owned(), id.to_owned()));
        }
    }
    result
}

pub(in crate::api) struct Capture {
    section: String,
    key: String,
    pub(in crate::api) digest: String,
    standard: bool,
    claims: Vec<(Option<String>, String, String)>,
}
impl Capture {
    pub(in crate::api) fn new(section: &str, show: &Item, items: &[Item]) -> Self {
        let mut claims = Vec::new();
        for (ns, id) in ids(show, "show") {
            claims.push((None, ns, id));
        }
        let mut positions = BTreeMap::new();
        let mut editions = BTreeMap::new();
        for item in items {
            if let Some(edition) = item
                .edition_title
                .as_deref()
                .filter(|v| !v.trim().is_empty())
            {
                editions.insert(&item.rating_key, edition);
            }
            positions.insert(
                &item.rating_key,
                (
                    &item.title,
                    item.parent_index,
                    item.index,
                    item.originally_available_at,
                ),
            );
            for (ns, id) in ids(item, "episode") {
                claims.push((Some(item.rating_key.clone()), ns, id));
            }
        }
        claims.sort();
        // Older captures omitted editionTitle. Preserve them for untagged
        // inventory. Explicit edition changes must invalidate an export.
        let edition = show
            .edition_title
            .as_deref()
            .filter(|v| !v.trim().is_empty());
        let identity = (&show.title, show.year, &positions, &claims);
        let digest = if edition.is_none() && editions.is_empty() {
            fingerprint(&identity)
        } else {
            fingerprint(&(identity, edition, &editions))
        };
        Self {
            section: section.into(),
            key: show.rating_key.clone(),
            digest,
            standard: edition.is_none() && editions.is_empty(),
            claims,
        }
    }
    pub(in crate::api) async fn save(
        &self,
        tx: &DatabaseTransaction,
        machine: &str,
    ) -> Result<(), DbErr> {
        let row=tx.query_one_raw(sql(
            "SELECT e.id,p.id,p.digest FROM source_entry e
             LEFT JOIN provider_head h ON h.entry_id=e.id LEFT JOIN provider_snapshot p ON p.id=h.snapshot_id
             WHERE e.provider='plex' AND e.instance=? AND e.library=? AND e.external_key=?",
            [machine.into(),self.section.as_str().into(),self.key.as_str().into()],
        )).await?.ok_or_else(invalid)?;
        let entry: String = row.try_get_by_index(0)?;
        let previous: Option<String> = row.try_get_by_index(1)?;
        if row.try_get_by_index::<Option<String>>(2)?.as_ref() == Some(&self.digest) {
            if let Some(snapshot) = previous {
                self.record_edition(tx, &snapshot).await?;
            }
            return Ok(());
        }
        let snapshot = Uuid::new_v4().to_string();
        tx.execute_raw(sql(
            "INSERT INTO provider_snapshot(id,entry_id,digest,previous_id) VALUES(?,?,?,?)",
            [
                snapshot.as_str().into(),
                entry.as_str().into(),
                self.digest.as_str().into(),
                previous.into(),
            ],
        ))
        .await?;
        let rows = serde_json::to_string(&self.claims).map_err(|_| invalid())?;
        let count=tx.execute_raw(sql(
            "INSERT INTO plex_guid(snapshot_id,entry_id,source_episode_id,namespace,external_id)
             SELECT ?,?,s.id,j.value->>1,j.value->>2 FROM json_each(?) j
             LEFT JOIN source_episode s ON s.entry_id=? AND s.key_kind='rating_key' AND s.available=1 AND s.source_key=(j.value->>0)
             WHERE (j.value->>0) IS NULL OR s.id IS NOT NULL",
            [snapshot.as_str().into(),
               entry.as_str().into(),
               rows.into(),
               entry.as_str().into(),],
        )).await?;
        if count.rows_affected() != self.claims.len() as u64 {
            return Err(invalid());
        }
        tx.execute_raw(sql(
            "INSERT INTO provider_head(entry_id,snapshot_id) VALUES(?,?)
            ON CONFLICT(entry_id) DO UPDATE SET snapshot_id=excluded.snapshot_id",
            [entry.as_str().into(), snapshot.as_str().into()],
        ))
        .await?;
        self.record_edition(tx, &snapshot).await?;
        review::revalidate(tx, &entry, &snapshot).await
    }

    async fn record_edition(&self, tx: &DatabaseTransaction, snapshot: &str) -> Result<(), DbErr> {
        if self.standard {
            tx.execute_raw(sql(
                "INSERT INTO standard_edition VALUES(?) ON CONFLICT DO NOTHING",
                [snapshot.into()],
            ))
            .await?;
        }
        Ok(())
    }
}

mod compare;
mod preview;
mod remote;
mod review;
mod worker;
use compare::{Report, Series};
pub use preview::preview;
use remote::{Changes, Failure, Provider, Transport};
pub use review::{review_counts, review_identity};
pub(in crate::api) use worker::schedule;
pub(in crate::api) mod filler;
