mod delta;
use super::{AppState, Entry, Root, RootStatus, PROFILE};
use sea_orm::{
    ConnectionTrait, DatabaseTransaction, DbBackend, DbErr, FromQueryResult, Statement,
    TransactionTrait, Value,
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, DbErr>;
pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
pub(super) fn sql<const N: usize>(query: &str, args: [Value; N]) -> Statement {
    Statement::from_sql_and_values(DbBackend::Sqlite, query, args)
}

async fn row(db: &impl ConnectionTrait, stmt: Statement) -> Result<sea_orm::QueryResult> {
    db.query_one_raw(stmt)
        .await?
        .ok_or_else(|| DbErr::Custom("Missing scanner state".into()))
}

pub(super) async fn register(state: &AppState, root: &Root) -> Result<()> {
    let _guard = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let id = root.id.as_str();
    tx.execute_raw(sql(
        "INSERT INTO media_root(id,config_digest) VALUES(?,?) ON CONFLICT(id) DO NOTHING",
        [id.into(), root.digest().into()],
    ))
    .await?;
    tx.execute_raw(sql(
        "INSERT INTO media_job(root_id,state) VALUES(?,'idle') ON CONFLICT(root_id) DO NOTHING",
        [id.into()],
    ))
    .await?;
    #[cfg(unix)]
    root.links.reset().await;
    // Old probe profiles are a configuration change, not a per-scan check.
    if root.probe {
        tx.execute_raw(sql(
            "DELETE FROM media_probe WHERE root_id=? AND status='queued' AND profile<>?",
            [id.into(), PROFILE.into()],
        ))
        .await?;
    }
    // A previous process cannot publish a stale token. Never expand a
    // queued request to include an algorithm that was not requested.
    tx.execute_raw(sql(
        "UPDATE hash_job SET token=NULL,state=CASE
        WHEN state='pausing' OR ?=0 THEN 'paused' ELSE 'queued' END
        WHERE root_id=? AND state IN ('running','pausing','queued')",
        [root.hash_mib_per_second.is_some().into(), id.into()],
    ))
    .await?;
    if !root.ed2k {
        tx.execute_raw(sql(
            "UPDATE hash_job SET ed2k=0 WHERE root_id=? AND ed2k=1 AND state!='conflict'",
            [id.into()],
        ))
        .await?;
    }
    // A crashed folder check must resume as a folder check.
    end_run(&tx, id, "interrupted").await?;
    tx.execute_raw(sql(
        "UPDATE media_job SET state='idle',run_id=NULL WHERE root_id=?
        AND run_id IN (SELECT run_id FROM media_target_run)",
        [id.into()],
    ))
    .await?;
    tx.execute_raw(sql("UPDATE media_change SET run_id=NULL,again=0,due_at=? WHERE root_id=? AND run_id IS NOT NULL",
        [now().into(),id.into()])).await?;
    if root.sonarr.is_empty() {
        tx.execute_raw(sql(
            "DELETE FROM media_change WHERE root_id=? AND scope='folder'",
            [id.into()],
        ))
        .await?;
    }
    if !root.on_library_change {
        tx.execute_raw(sql(
            "DELETE FROM media_change WHERE root_id=? AND scope='full'",
            [id.into()],
        ))
        .await?;
    }
    // Recompute only idle schedules. Preserve manual requests and retry backoff.
    let last: Option<i64> = row(
        &tx,
        sql(
            "SELECT last_success FROM media_root WHERE id=?",
            [id.into()],
        ),
    )
    .await?
    .try_get_by_index(0)?;
    let due = next_check(&tx, root, last, true).await?;
    tx.execute_raw(sql(
        "UPDATE media_job SET due_at=? WHERE root_id=? AND state='idle'
        AND NOT (? AND due_at IS NOT NULL AND due_at<=?)",
        [
            due.into(),
            id.into(),
            root.on_library_change.into(),
            now().into(),
        ],
    ))
    .await?;

    tx.execute_raw(sql("UPDATE media_job SET state='queued',run_id=NULL,due_at=? WHERE root_id=? AND state='running'",
        [now().into(),id.into()])).await?;
    tx.commit().await
}

async fn end_run(tx: &DatabaseTransaction, id: &str, outcome: &str) -> Result<()> {
    tx.execute_raw(sql(
        "DELETE FROM scan_stage WHERE run_id=(SELECT run_id FROM media_job WHERE root_id=?)",
        [id.into()],
    ))
    .await?;
    tx.execute_raw(sql("UPDATE scan_run SET outcome=?,finished_at=? WHERE id=(SELECT run_id FROM media_job WHERE root_id=?)",
        [outcome.into(),now().into(),id.into()])).await?;
    Ok(())
}

pub(super) async fn request(state: &AppState, root: &Root, cancel: bool) -> Result<()> {
    let _guard = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let id = root.id.as_str();
    if cancel {
        end_run(&tx, id, "cancelled").await?;
        tx.execute_raw(sql("UPDATE media_job SET state='cancelled',run_id=NULL,due_at=NULL WHERE root_id=? AND (state IN ('queued','running') OR due_at IS NOT NULL OR EXISTS(SELECT 1 FROM media_change c WHERE c.root_id=media_job.root_id) OR EXISTS(SELECT 1 FROM media_probe p WHERE p.root_id=media_job.root_id AND p.status='queued'))",[id.into()])).await?;
        tx.execute_raw(sql("DELETE FROM media_change WHERE root_id=?", [id.into()]))
            .await?;
    } else {
        tx.execute_raw(sql(
            "UPDATE media_job SET state='queued',attempts=0,due_at=?
            WHERE root_id=? AND state NOT IN ('running','queued')
            AND EXISTS(SELECT 1 FROM media_root WHERE id=? AND config_digest=?)",
            [now().into(), id.into(), id.into(), root.digest().into()],
        ))
        .await?;
    }
    tx.commit().await?;
    root.meter
        .epoch
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(())
}

pub(super) async fn delay(state: &AppState, root: &Root) -> Result<Option<u64>> {
    let due: Option<i64> = row(
        &state.db,
        sql(
            "SELECT CASE WHEN config_digest=? THEN
            (SELECT min(deadline) FROM (SELECT j.due_at AS deadline UNION ALL
              SELECT c.due_at FROM media_change c WHERE c.root_id=j.root_id AND j.state='idle')) END
            FROM media_job j JOIN media_root ON id=j.root_id WHERE j.root_id=?",
            [root.digest().into(), root.id.as_str().into()],
        ),
    )
    .await?
    .try_get_by_index(0)?;
    Ok(due.map(|t| t.saturating_sub(now()).clamp(0, 3600) as u64))
}

pub(super) async fn volume(state: &AppState, root: &Root) -> Result<Option<String>> {
    row(
        &state.db,
        sql(
            "SELECT volume FROM media_root WHERE id=?",
            [root.id.as_str().into()],
        ),
    )
    .await?
    .try_get_by_index(0)
}

pub(super) async fn claim(state: &AppState, root: &Root) -> Result<Option<String>> {
    let _guard = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let run = Uuid::new_v4().to_string();
    let id = root.id.as_str();
    let started = now();
    let Some(job) = tx
        .query_one_raw(sql(
            "SELECT j.state,j.due_at FROM media_job j JOIN media_root r ON r.id=j.root_id
        WHERE root_id=? AND config_digest=? AND state NOT IN ('running','held','cancelled')",
            [id.into(), root.digest().into()],
        ))
        .await?
    else {
        return Ok(None);
    };
    let full = job
        .try_get::<Option<i64>>("", "due_at")?
        .is_some_and(|t| t <= started);
    let mut folder = None;
    if !full {
        if job.try_get::<String>("", "state")? != "idle" {
            return Ok(None);
        }
        let Some(change) = tx
            .query_one_raw(sql(
                "SELECT scope,directory FROM media_change
            WHERE root_id=? AND due_at<=? ORDER BY scope DESC,due_at,directory LIMIT 1",
                [id.into(), started.into()],
            ))
            .await?
        else {
            return Ok(None);
        };
        if change.try_get::<String>("", "scope")? == "folder" {
            folder = Some(change.try_get::<String>("", "directory")?);
        }
    }
    tx.execute_raw(sql(
        "INSERT INTO scan_run(id,root_id,started_at,outcome) VALUES(?,?,?,'running')",
        [run.as_str().into(), id.into(), started.into()],
    ))
    .await?;
    tx.execute_raw(sql("UPDATE media_job SET state='running',run_id=?,due_at=CASE WHEN ? THEN due_at END WHERE root_id=?",
        [run.as_str().into(),folder.is_some().into(),id.into()])).await?;
    if let Some(directory) = folder {
        tx.execute_raw(sql(
            "INSERT INTO media_target_run VALUES(?)",
            [run.as_str().into()],
        ))
        .await?;
        tx.execute_raw(sql(
            "UPDATE media_change SET run_id=? WHERE root_id=? AND scope='folder' AND directory=?",
            [run.as_str().into(), id.into(), directory.into()],
        ))
        .await?;
    } else {
        // The running root job is itself persistent. New hints during this walk
        // create one durable follow-up instead of being consumed at publication.
        tx.execute_raw(sql(
            "DELETE FROM media_change WHERE root_id=? AND scope='full'",
            [id.into()],
        ))
        .await?;
    }
    tx.commit().await?;
    Ok(Some(run))
}

pub(super) enum Scope {
    Full,
    Folder(String),
}

pub(super) async fn target(state: &AppState, run: &str) -> Result<Option<Scope>> {
    let row=row(&state.db,sql("SELECT c.directory,t.run_id AS targeted,s.outcome FROM scan_run s
        LEFT JOIN media_target_run t ON t.run_id=s.id LEFT JOIN media_change c ON c.run_id=t.run_id WHERE s.id=?",
        [run.into()])).await?;
    if row.try_get::<String>("", "outcome")? != "running" {
        return Ok(None);
    }
    if row.try_get::<Option<String>>("", "targeted")?.is_some() {
        // A cancelled folder claim can never fall back to a full walk.
        Ok(Some(Scope::Folder(row.try_get("", "directory")?)))
    } else {
        Ok(Some(Scope::Full))
    }
}

pub(super) async fn stage(state: &AppState, run: &str, batch: Vec<Entry>) -> Result<bool> {
    let _guard = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let active = tx
        .execute_raw(sql(
            "UPDATE scan_run SET discovered=discovered+? WHERE id=? AND outcome='running'",
            [(batch.len() as i64).into(), run.into()],
        ))
        .await?;
    if active.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(false);
    }
    // The walker caps batches at 100 entries (800 bound parameters).
    let placeholders = vec!["(?,?,?,?,?,?,?,?)"; batch.len()].join(",");
    let values = batch.into_iter().flat_map(|e| -> [Value; 8] {
        [
            run.into(),
            e.path.into(),
            Uuid::new_v4().to_string().into(),
            e.kind.into(),
            e.size.into(),
            e.file_key.into(),
            e.modified.into(),
            e.changed.into(),
        ]
    });
    tx.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
        format!("INSERT INTO scan_stage(run_id,relative_path,location_id,kind,size,file_key,modified_ns,changed_ns) VALUES {placeholders}"),values)).await?;
    tx.commit().await?;
    Ok(true)
}

pub(super) async fn summary(state: &AppState, root: &Root) -> Result<RootStatus> {
    use std::sync::atomic::Ordering::Relaxed;
    RootStatus::find_by_statement(sql("SELECT r.id,
        CASE WHEN r.config_digest<>? THEN 'reconfigured' ELSE j.state END AS state,
        r.last_success,
        (SELECT max(x.finished_at) FROM scan_run x JOIN media_target_run t ON t.run_id=x.id
            WHERE x.root_id=r.id AND x.outcome='complete') AS last_folder_check,
        (SELECT count(*) FROM media_change c WHERE c.root_id=r.id AND c.due_at IS NOT NULL) AS change_queue,
        (SELECT count(*) FROM media_change c WHERE c.root_id=r.id AND c.error IS NOT NULL) AS change_errors,
        (SELECT min(deadline) FROM (SELECT j.due_at AS deadline UNION ALL
              SELECT c.due_at FROM media_change c WHERE c.root_id=j.root_id AND j.state='idle')) AS due_at,
        coalesce(s.discovered,0) AS discovered,
        count(CASE WHEN l.kind='video' AND l.presence IN ('pending','present') THEN 1 END) AS videos,
        count(CASE WHEN l.kind='subtitle' AND l.presence IN ('pending','present') THEN 1 END) AS subtitles,
        coalesce(sum(CASE WHEN l.kind='video' AND l.presence IN ('pending','present') THEN f.size END),0) AS bytes,
        count(CASE WHEN l.presence='pending' THEN 1 END) AS pending,
        count(CASE WHEN l.presence='suspect' THEN 1 END) AS suspect,
        count(CASE WHEN l.presence='missing' THEN 1 END) AS missing,
        ? AS probing,
        count(CASE WHEN p.status='ready' THEN 1 END) AS analyzed,
        count(CASE WHEN p.status='queued' THEN 1 END) AS probe_queue,
        count(CASE WHEN p.status='failed' THEN 1 END) AS probe_errors,
        ? AS hashing, ? AS ed2k,
        count(CASE WHEN l.kind='video' AND l.presence='present' THEN 1 END) AS settled,
        coalesce(sum(CASE WHEN l.kind='video' AND l.presence='present' THEN f.size END),0) AS settled_bytes,
        count(c.content_id) AS verified,
        coalesce(sum(CASE WHEN c.content_id IS NOT NULL THEN f.size END),0) AS verified_bytes,
        count(DISTINCT c.content_id) AS distinct_content,
        count(d.content_id) AS compatible,
        count(CASE WHEN h.state IN ('queued','running','pausing','paused') THEN 1 END) AS hash_queue,
        coalesce(sum(CASE WHEN h.state IN ('queued','running','pausing','paused') THEN f.size END),0) AS hash_bytes,
        count(CASE WHEN h.state IN ('paused','pausing') THEN 1 END) AS hash_paused,
        count(CASE WHEN h.state='failed' THEN 1 END) AS hash_errors,
        count(CASE WHEN h.state='conflict' THEN 1 END) AS hash_conflicts,
        count(CASE WHEN h.state='queued' AND h.attempts>0 THEN 1 END) AS hash_retries,
        ? AS reading_bytes, ? AS bytes_per_second
        FROM media_root r JOIN media_job j ON j.root_id=r.id
        LEFT JOIN scan_run s ON s.id=j.run_id
        LEFT JOIN media_location l ON l.root_id=r.id
        LEFT JOIN file_observation f ON f.location_id=l.id AND f.generation=l.generation
        LEFT JOIN media_probe p ON p.location_id=l.id AND p.generation=l.generation AND p.profile=? AND l.presence='present'
        LEFT JOIN hash_job h ON h.location_id=l.id AND h.generation=l.generation AND l.presence='present'
        LEFT JOIN observation_content c ON c.location_id=l.id AND c.generation=l.generation AND l.presence='present'
            AND coalesce(h.state,'')<>'conflict'
        LEFT JOIN media_digest d ON d.content_id=c.content_id AND d.algorithm='ed2k' AND d.variant='red'
        WHERE r.id=? GROUP BY r.id,j.state,r.last_success,j.due_at,s.discovered,r.config_digest",
        [root.digest().into(),root.probe.into(),root.hash_mib_per_second.is_some().into(),root.ed2k.into(),
            root.meter.bytes.load(Relaxed).into(),root.meter.rate.load(Relaxed).into(),PROFILE.into(),root.id.as_str().into()])).one(&state.db).await?
        .ok_or_else(||DbErr::Custom("Missing scanner root".into()))
}

pub(super) async fn finish(
    state: &AppState,
    root: &Root,
    run: &str,
    result: std::result::Result<String, &'static str>,
) -> Result<()> {
    let plan = if result.is_ok() {
        let Some(scope) = target(state, run).await? else {
            return Ok(());
        };
        delta::Delta::prepare(state, root, run, matches!(scope, Scope::Folder(_))).await?
    } else {
        None
    };
    #[cfg(unix)]
    let result = if let Ok(volume) = result {
        // Check the mount after comparison and before the atomic publication.
        let worker = root.clone();
        tokio::task::spawn_blocking(move || super::walk::verify(&worker, &volume).map(|_| volume))
            .await
            .unwrap_or(Err("failed"))
    } else {
        result
    };
    let _guard = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let id = root.id.as_str();
    let Some(job) = tx
        .query_one_raw(sql(
            "SELECT j.attempts,s.discovered,j.due_at FROM media_job j
        JOIN scan_run s ON s.id=j.run_id WHERE j.root_id=? AND j.run_id=?",
            [id.into(), run.into()],
        ))
        .await?
    else {
        tx.rollback().await?;
        return Ok(());
    };
    let at = now();
    let mut attempts: i64 = job.try_get_by_index(0)?;
    let target = tx
        .query_one_raw(sql(
            "SELECT attempts,again FROM media_change WHERE run_id=?",
            [run.into()],
        ))
        .await?;
    let scoped = target.is_some();
    // An empty folder can be a temporarily unmounted share or an import
    // arriving before the filesystem reflects the notification.
    let result = if scoped && result.is_ok() && job.try_get_by_index::<i64>(1)? == 0 {
        Err("partial")
    } else {
        result
    };
    let (outcome, due) = match (result, plan) {
        (Ok(volume), Some(plan)) if job.try_get_by_index::<i64>(1)? > 0 => {
            plan.publish(&tx, root, run, at).await?;
            tx.execute_raw(sql(
                "UPDATE media_root SET volume=?,last_success=CASE WHEN ? THEN last_success ELSE ? END WHERE id=?",
                [volume.into(),scoped.into(), at.into(), id.into()],
            ))
            .await?;
            attempts = 0;
            let followup: Option<i64> = job.try_get_by_index(2)?;
            let next = if scoped {
                followup
            } else if followup.is_some() {
                Some(at)
            } else {
                next_check(&tx, root, Some(at), false).await?
            };
            ("complete", next)
        }
        (Ok(_) | Err("held"), _) => ("held", None),
        (Err(reason), _) => {
            attempts += 1;
            let retry = (attempts <= 8).then(|| at + (30_i64 << (attempts - 1)).min(3600));
            (reason, retry)
        }
    };
    if let Some(target) = target {
        let tries: i64 = target.try_get("", "attempts")?;
        let again: bool = target.try_get("", "again")?;
        let (retry, tries, error) = if outcome == "complete" {
            let pending=tx.query_one_raw(sql("SELECT 1 FROM scan_stage s JOIN media_location l ON l.root_id=?
                AND l.relative_path=s.relative_path WHERE s.run_id=? AND l.presence='pending' AND s.size>0 AND s.modified_ns<=? LIMIT 1",
                [id.into(),run.into(),((at+1)*1_000_000_000).into()])).await?.is_some();
            (
                if again {
                    Some(at)
                } else {
                    pending.then_some(at + 61)
                },
                0,
                None,
            )
        } else {
            let retry = (tries < 8 && outcome != "held").then(|| at + (30_i64 << tries).min(3600));
            (retry, tries + 1, Some(outcome))
        };
        if retry.is_none() && error.is_none() {
            tx.execute_raw(sql("DELETE FROM media_change WHERE run_id=?", [run.into()]))
                .await?;
        } else {
            tx.execute_raw(sql("UPDATE media_change SET due_at=?,attempts=?,error=?,again=0,run_id=NULL WHERE run_id=?",
                [retry.into(),tries.into(),error.into(),run.into()])).await?;
        }
        end_run(&tx, id, outcome).await?;
        tx.execute_raw(sql(
            "UPDATE media_job SET state=CASE WHEN ? THEN 'held' ELSE 'idle' END,
            run_id=NULL,due_at=CASE WHEN ? THEN NULL ELSE due_at END WHERE root_id=?",
            [
                (outcome == "held").into(),
                (outcome == "held").into(),
                id.into(),
            ],
        ))
        .await?;
        return tx.commit().await;
    }
    if outcome == "complete" {
        tx.execute_raw(sql(
            "DELETE FROM media_change WHERE root_id=? AND due_at IS NULL",
            [id.into()],
        ))
        .await?;
    }
    end_run(&tx, id, outcome).await?;
    let state = if outcome == "complete" {
        "idle"
    } else {
        outcome
    };
    tx.execute_raw(sql(
        "UPDATE media_job SET state=?,due_at=?,run_id=NULL,attempts=? WHERE root_id=?",
        [state.into(), due.into(), attempts.into(), id.into()],
    ))
    .await?;
    tx.commit().await
}

// A manual rescan before the quiet interval expires must not lose the
// follow-up. Ignore future-dated files after one attempt to avoid a hot loop.
async fn next_check(
    tx: &DatabaseTransaction,
    root: &Root,
    last: Option<i64>,
    startup: bool,
) -> Result<Option<i64>> {
    let periodic = root
        .interval_minutes
        .map(|m| last.map_or_else(now, |at| at + i64::from(m) * 60));
    // On restart a targeted observation has its own durable settling job.
    // Only a full scan can schedule a full follow-up for those observations.
    let settle: Option<i64> = row(
        tx,
        sql(
            "SELECT min(deadline) FROM (
           SELECT f.observed_at + CASE
             WHEN f.modified_ns / 1000000000 = f.observed_at THEN 61 ELSE 60 END AS deadline
           FROM media_location l JOIN file_observation f
           ON f.location_id=l.id AND f.generation=l.generation
           WHERE l.root_id=? AND l.presence='pending' AND f.size>0
           AND (NOT ? OR NOT EXISTS(SELECT 1 FROM media_target_run t WHERE t.run_id=f.run_id))
         ) AS waiting WHERE deadline>?",
            [
                root.id.as_str().into(),
                startup.into(),
                last.unwrap_or(0).into(),
            ],
        ),
    )
    .await?
    .try_get_by_index(0)?;
    Ok(periodic.into_iter().chain(settle).min())
}

pub(super) async fn retry(state: &AppState, root: &Root) -> Result<()> {
    let _guard = state.writer.lock().await;
    state.db.execute_raw(sql("UPDATE media_probe SET status='queued',error_code=NULL,finished_at=NULL,elapsed_ms=NULL
        WHERE root_id=? AND profile=? AND status='failed' AND EXISTS (
            SELECT 1 FROM media_location l JOIN media_root r ON r.id=l.root_id JOIN media_job j ON j.root_id=r.id
            WHERE l.id=media_probe.location_id AND l.generation=media_probe.generation AND l.presence='present'
            AND r.config_digest=? AND j.state='idle')",[root.id.as_str().into(),PROFILE.into(),root.digest().into()])).await?;
    Ok(())
}

pub(super) async fn details(
    state: &AppState,
    root: &Root,
    page: u32,
) -> Result<Vec<crate::MediaDetails>> {
    use crate::{MediaDetails, MediaTrack, MEDIA_PAGE};
    let tx = state.db.begin().await?;
    let rows=tx.query_all_raw(sql("SELECT p.location_id,p.generation,p.container,p.duration_ms,p.error_code,f.size,
        (SELECT count(*) FROM sidecar_link WHERE video_id=l.id AND ambiguous=0) AS sidecars,
        (SELECT count(*) FROM sidecar_link WHERE video_id=l.id AND ambiguous=1) AS ambiguous
        FROM media_probe p JOIN media_location l ON l.id=p.location_id AND l.generation=p.generation
        JOIN media_root r ON l.root_id=r.id JOIN file_observation f ON f.location_id=l.id AND f.generation=l.generation
        WHERE r.id=? AND r.config_digest=? AND p.profile=? AND l.presence='present' AND p.status IN ('ready','failed')
        ORDER BY p.location_id LIMIT ? OFFSET ?",[root.id.as_str().into(),root.digest().into(),PROFILE.into(),MEDIA_PAGE.into(),
        (i64::from(page)*i64::from(MEDIA_PAGE)).into()])).await?;
    let mut result = vec![];
    for row in rows {
        let id: String = row.try_get("", "location_id")?;
        let generation: i64 = row.try_get("", "generation")?;
        let tracks=MediaTrack::find_by_statement(sql("SELECT * FROM media_stream WHERE location_id=? AND generation=? AND profile=? ORDER BY stream_index",
            [id.as_str().into(),generation.into(),PROFILE.into()])).all(&tx).await?;
        let issue: Option<String> = row.try_get("", "error_code")?;
        result.push(MediaDetails {
            label: id.chars().take(8).collect(),
            container: row.try_get("", "container")?,
            duration_ms: row.try_get("", "duration_ms")?,
            size: row.try_get("", "size")?,
            issue: issue.map(|code| {
                match code.as_str() {
                    "unavailable" => "Check ffprobe and sandbox availability",
                    "timeout" => "Probe timed out",
                    "oversized" => "Metadata too large",
                    "changed" | "held" | "offline" | "unreadable" => "Check storage and rescan",
                    _ => "Unsupported media or probe failure",
                }
                .to_owned()
            }),
            tracks,
            sidecars: row.try_get("", "sidecars")?,
            ambiguous: row.try_get("", "ambiguous")?,
        });
    }
    tx.commit().await?;
    Ok(result)
}

// Only explicit requests enqueue reads. Scans never silently extend the
// snapshot to new or replaced files. The server chooses paths and algorithms.
pub(super) async fn verification(
    state: &AppState,
    root: &Root,
    action: crate::HashAction,
) -> Result<()> {
    use crate::HashAction::*;
    let _guard = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let id = root.id.as_str();
    let health: String = row(
        &tx,
        sql(
            "SELECT j.state FROM media_root r JOIN media_job j ON j.root_id=r.id
        WHERE r.id=? AND r.config_digest=?",
            [id.into(), root.digest().into()],
        ),
    )
    .await?
    .try_get_by_index(0)?;
    if health != "idle" && !matches!(action, Cancel | Pause) {
        return Err(DbErr::Custom("Inventory not ready".into()));
    }
    let statement=match action{
        Start|Force=>sql("INSERT INTO hash_job(location_id,generation,root_id,ed2k,state,due_at)
            SELECT l.id,l.generation,l.root_id,?,'queued',? FROM media_location l
            LEFT JOIN observation_content c ON c.location_id=l.id AND c.generation=l.generation
            WHERE l.root_id=? AND l.kind='video' AND l.presence='present'
            AND (? OR c.content_id IS NULL OR (? AND NOT EXISTS(SELECT 1 FROM media_digest d
                WHERE d.content_id=c.content_id AND d.algorithm='ed2k' AND d.variant='red')))
            AND NOT EXISTS(SELECT 1 FROM hash_job h WHERE h.root_id=l.root_id AND h.state IN ('paused','pausing'))
            ON CONFLICT(location_id,generation) DO NOTHING",
            [root.ed2k.into(),now().into(),id.into(),(action==Force).into(),root.ed2k.into()]),
        Pause=>sql("UPDATE hash_job SET state=CASE WHEN state='running' THEN 'pausing' ELSE 'paused' END
            WHERE root_id=? AND state IN ('running','queued')",[id.into()]),
        Resume=>sql("UPDATE hash_job SET state=CASE WHEN state='pausing' THEN 'running' ELSE 'queued' END
            WHERE root_id=? AND state IN ('pausing','paused')",[id.into()]),
        Retry=>sql("UPDATE hash_job SET state='queued',attempts=0,error_code=NULL,due_at=?
            WHERE root_id=? AND state='failed' AND NOT EXISTS(SELECT 1 FROM hash_job h WHERE h.root_id=?
            AND h.state IN ('paused','pausing'))",[now().into(),id.into(),id.into()]),
        Cancel=>sql("DELETE FROM hash_job WHERE root_id=? AND state!='conflict'",[id.into()]),
    };
    tx.execute_raw(statement).await?;
    tx.commit().await?;
    #[cfg(unix)]
    root.links.reset().await;
    if action == Cancel {
        root.meter
            .epoch
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    Ok(())
}
