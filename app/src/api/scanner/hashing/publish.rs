use super::{digest::Digests, now, sql, AppState, Observation, Root, Task};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, TransactionTrait};
use uuid::Uuid;

pub(super) async fn finish(
    state: &AppState,
    root: &Root,
    task: &Task,
    outcome: Result<(Digests, Vec<Observation>), &'static str>,
) -> Result<(), DbErr> {
    let tx = state.db.begin().await?;
    let id = task.file.location_id.as_str();
    let row=tx.query_one_raw(sql("SELECT h.state,j.state AS health FROM hash_job h
        JOIN media_location l ON l.id=h.location_id AND l.generation=h.generation AND l.root_id=h.root_id
        JOIN media_root r ON r.id=h.root_id JOIN media_job j ON j.root_id=r.id
        WHERE h.location_id=? AND h.generation=? AND h.token=? AND l.presence='present'
        AND r.id=? AND r.volume=? AND r.config_digest=?",
        [id.into(),task.file.generation.into(),task.token.as_str().into(),root.id.as_str().into(),
        task.file.volume.as_str().into(),root.digest().into()])).await?;
    let Some(row) = row else {
        return tx.rollback().await;
    };
    let paused = row.try_get::<String>("", "state")? == "pausing";
    let outcome = if row.try_get::<String>("", "health")? == "idle" {
        outcome
    } else {
        Err("cancelled")
    };
    match outcome {
        Ok((result, peers)) => {
            if resolve(&tx, &task.file, &result, "full-read").await? {
                for peer in peers {
                    let peer_id = peer.location_id.as_str();
                    let eligible=tx.query_one_raw(sql("SELECT 1 FROM hash_job h JOIN media_location l
                        ON l.id=h.location_id AND l.generation=h.generation AND l.root_id=h.root_id
                        WHERE h.root_id=? AND h.location_id=? AND h.generation=? AND h.state='queued'
                        AND h.ed2k=? AND l.kind='video' AND l.presence='present'",
                        [root.id.as_str().into(),peer_id.into(),peer.generation.into(),task.ed2k.into()])).await?;
                    if eligible.is_some() && resolve(&tx, &peer, &result, "hardlink").await? {
                        tx.execute_raw(sql("DELETE FROM hash_job WHERE location_id=? AND generation=? AND state='queued'",
                            [peer_id.into(),peer.generation.into()])).await?;
                    }
                }
                tx.execute_raw(sql(
                    "DELETE FROM hash_job WHERE location_id=? AND token=?",
                    [id.into(), task.token.as_str().into()],
                ))
                .await?;
            } else {
                tx.execute_raw(sql("UPDATE hash_job SET state='conflict',error_code='conflict',token=NULL,
                    candidate_digest=?,candidate_red=?,candidate_blue=? WHERE location_id=? AND token=?",
                    [result.strong.into(),result.red.into(),result.blue.into(),id.into(),task.token.as_str().into()])).await?;
            }
        }
        Err(reason) => {
            let attempts = task.attempts + i64::from(reason != "cancelled");
            let retry = matches!(reason, "read" | "offline" | "held" | "changed") && attempts <= 8;
            let due = if retry {
                now() + (30_i64 << (attempts - 1)).min(3600)
            } else {
                now()
            };
            let status = if paused {
                "paused"
            } else if retry || reason == "cancelled" {
                "queued"
            } else {
                "failed"
            };
            tx.execute_raw(sql(
                "UPDATE hash_job SET state=?,token=NULL,attempts=?,due_at=?,error_code=?
                WHERE location_id=? AND token=?",
                [
                    status.into(),
                    attempts.into(),
                    due.into(),
                    reason.into(),
                    id.into(),
                    task.token.as_str().into(),
                ],
            ))
            .await?;
            if matches!(reason, "offline" | "held" | "changed") {
                tx.execute_raw(sql(
                    "UPDATE media_job SET due_at=? WHERE root_id=? AND state='idle'",
                    [now().into(), root.id.as_str().into()],
                ))
                .await?;
            }
        }
    }
    tx.commit().await
}

// Resolve only by size plus BLAKE3. Before writing anything, compare the
// previous immutable resolution and every available alternate for this content.
async fn resolve(
    tx: &DatabaseTransaction,
    file: &Observation,
    result: &Digests,
    method: &str,
) -> Result<bool, DbErr> {
    let existing = tx
        .query_one_raw(sql(
            "SELECT id FROM media_content WHERE size=?
        AND algorithm='blake3' AND digest=?",
            [file.size.into(), result.strong.as_str().into()],
        ))
        .await?;
    let content = match &existing {
        Some(row) => row.try_get::<String>("", "id")?,
        None => Uuid::new_v4().to_string(),
    };
    let id = file.location_id.as_str();
    if tx
        .query_one_raw(sql(
            "SELECT 1 FROM observation_content WHERE location_id=?
        AND generation=? AND content_id<>?",
            [id.into(), file.generation.into(), content.as_str().into()],
        ))
        .await?
        .is_some()
    {
        return Ok(false);
    }
    let variants = [
        ("red", result.red.as_deref()),
        ("blue", result.blue.as_deref()),
    ];
    if existing.is_some() && result.red.is_some() {
        for row in tx
            .query_all_raw(sql(
                "SELECT variant,digest FROM media_digest WHERE content_id=? AND algorithm='ed2k'",
                [content.as_str().into()],
            ))
            .await?
        {
            let variant: String = row.try_get("", "variant")?;
            let digest: String = row.try_get("", "digest")?;
            if !variants.contains(&(variant.as_str(), Some(digest.as_str()))) {
                return Ok(false);
            }
        }
    }
    if existing.is_none() {
        tx.execute_raw(sql(
            "INSERT INTO media_content(id,size,algorithm,digest) VALUES(?,?,'blake3',?)",
            [
                content.as_str().into(),
                file.size.into(),
                result.strong.as_str().into(),
            ],
        ))
        .await?;
    }
    for (variant, digest) in variants {
        if let Some(value) = digest {
            tx.execute_raw(sql(
                "INSERT INTO media_digest(content_id,algorithm,variant,digest) VALUES(?,'ed2k',?,?)
                ON CONFLICT(content_id,algorithm,variant) DO NOTHING",
                [content.as_str().into(), variant.into(), value.into()],
            ))
            .await?;
        }
    }
    let at = now();
    tx.execute_raw(sql("INSERT INTO observation_content(location_id,generation,content_id,method,profile,verified_at,checked_at)
        VALUES(?,?,?,?,1,?,?) ON CONFLICT(location_id,generation) DO UPDATE SET checked_at=excluded.checked_at",
        [id.into(),file.generation.into(),content.into(),method.into(),at.into(),at.into()])).await?;
    Ok(true)
}
