//! One hash worker across roots. The queue is per observation and independent
//! of probe outcomes. Only the current claimant can commit a resolution.
mod digest;
#[cfg(test)]
pub(super) use digest::measure;
pub(super) mod links;
mod publish;

use super::{
    store::{now, sql},
    walk::{self, Observation},
    AppState, Root,
};
use sea_orm::{ConnectionTrait, DbErr, FromQueryResult, TransactionTrait};
use std::{
    sync::atomic::Ordering::Relaxed,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use uuid::Uuid;

pub(super) struct Task {
    file: Observation,
    peers: Vec<Observation>,
    token: String,
    epoch: u64,
    ed2k: bool,
    attempts: i64,
}

// Return the time until a retry, zero for completed work, or None if idle.
pub(super) async fn step(
    state: &AppState,
    root: &Root,
    group: &Semaphore,
    global: &Semaphore,
) -> Result<Option<u64>, DbErr> {
    let next=state.db.query_one_raw(sql("SELECT h.due_at FROM hash_job h JOIN media_root r ON r.id=h.root_id
        JOIN media_job j ON j.root_id=r.id WHERE h.root_id=? AND r.config_digest=? AND j.state='idle'
        AND h.state='queued' ORDER BY h.due_at LIMIT 1",[root.id.as_str().into(),root.digest().into()])).await?;
    let Some(row) = next else { return Ok(None) };
    let wait = row.try_get_by_index::<i64>(0)?.saturating_sub(now());
    if wait > 0 {
        return Ok(Some(wait as u64));
    }
    // Avoid reserving an unrelated storage group behind a long hash.
    // Wake immediately for a manual scan or a change to this queue.
    let _permits = tokio::select! {
        _=root.wake.notified()=>return Ok(Some(0)),
        permits=async{
            let global=global.acquire().await.expect("hash coordinator");
            let group=group.acquire().await.expect("storage coordinator");
            (global,group)
        }=>permits,
    };
    if let Some(task) = claim(state, root).await? {
        // A blocking read can outlive cancellation. Keep the permits until it
        // actually returns, and never let a delayed worker publish stale bytes.
        process(state, root, task).await?;
    }
    Ok(Some(0))
}

pub(super) async fn claim(state: &AppState, root: &Root) -> Result<Option<Task>, DbErr> {
    if root.hash_mib_per_second.is_none() {
        return Ok(None);
    }
    let _guard = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let row=tx.query_one_raw(sql("SELECT h.location_id,h.generation,h.ed2k,h.attempts,
        r.volume,l.relative_path,f.file_key,f.size,f.modified_ns,f.changed_ns FROM hash_job h
        JOIN media_location l ON l.id=h.location_id AND l.generation=h.generation AND l.root_id=h.root_id
        JOIN file_observation f ON f.location_id=h.location_id AND f.generation=h.generation
        JOIN media_root r ON r.id=h.root_id JOIN media_job j ON j.root_id=r.id
        WHERE h.root_id=? AND h.state='queued' AND h.due_at<=? AND l.presence='present' AND l.kind='video'
        AND j.state='idle' AND r.config_digest=? ORDER BY h.due_at,h.location_id LIMIT 1",
        [root.id.as_str().into(),now().into(),root.digest().into()])).await?;
    let Some(row) = row else {
        tx.rollback().await?;
        return Ok(None);
    };
    let file = Observation::from_query_result(&row, "")?;
    let ed2k = root.ed2k && row.try_get("", "ed2k")?;
    let peers = links::peers(&tx, root, &file, ed2k).await?;
    let token = Uuid::new_v4().to_string();
    let changed = tx
        .execute_raw(sql(
            "UPDATE hash_job SET state='running',token=? WHERE location_id=?
        AND generation=? AND state='queued'",
            [
                token.as_str().into(),
                file.location_id.as_str().into(),
                file.generation.into(),
            ],
        ))
        .await?;
    if changed.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(None);
    }
    let task = Task {
        file,
        token,
        epoch: root.meter.epoch.load(Relaxed),
        ed2k,
        peers,
        attempts: row.try_get("", "attempts")?,
    };
    tx.commit().await?;
    Ok(Some(task))
}

fn read(
    root: &Root,
    file: &Observation,
    ed2k: bool,
    epoch: u64,
    mut peers: Vec<Observation>,
) -> Result<(std::fs::File, digest::Digests, Vec<Observation>), &'static str> {
    let limit = u64::from(root.hash_mib_per_second.ok_or("cancelled")?) * 1024 * 1024;
    let mut handle = walk::input(root, file)?;
    let started = Instant::now();
    let mut sample = started;
    let mut previous = 0;
    let result = digest::compute(&mut handle, file.size as u64, ed2k, |total| {
        root.meter.bytes.store(total as i64, Relaxed);
        let deadline = Duration::from_secs_f64(total as f64 / limit as f64);
        loop {
            if root.meter.epoch.load(Relaxed) != epoch {
                return Err("cancelled");
            }
            let wait = deadline.saturating_sub(started.elapsed());
            if wait.is_zero() {
                break;
            }
            std::thread::sleep(wait.min(Duration::from_millis(50)));
        }
        let elapsed = sample.elapsed();
        if elapsed >= Duration::from_millis(500) {
            let rate = ((total - previous) as f64 / elapsed.as_secs_f64()) as i64;
            let old = root.meter.rate.load(Relaxed);
            root.meter
                .rate
                .store(if old > 0 { (old * 3 + rate) / 4 } else { rate }, Relaxed);
            previous = total;
            sample = Instant::now();
        }
        Ok(())
    })?;
    links::validate(root, &handle, &mut peers);
    walk::validate(root, file, &handle)?;
    Ok((handle, result, peers))
}

pub(super) async fn process(state: &AppState, root: &Root, mut task: Task) -> Result<(), DbErr> {
    let worker = root.clone();
    let file = task.file.clone();
    let peers = std::mem::take(&mut task.peers);
    let result =
        tokio::task::spawn_blocking(move || read(&worker, &file, task.ed2k, task.epoch, peers))
            .await
            .unwrap_or(Err("read"));
    // A competing sync can keep the writer busy long after the last byte.
    // Wait without holding the lock over filesystem I/O, then re-check the
    // pinned descriptor and the path before attempting publication again.
    let mut result = result;
    let _guard = loop {
        if let Ok(guard) = state.writer.try_lock() {
            break guard;
        }
        if result.is_err() {
            break state.writer.lock().await;
        }
        drop(state.writer.lock().await);
        let worker = root.clone();
        let file = task.file.clone();
        result = tokio::task::spawn_blocking(move || {
            let (handle, digests, mut peers) = result?;
            links::validate(&worker, &handle, &mut peers);
            walk::validate(&worker, &file, &handle)?;
            Ok((handle, digests, peers))
        })
        .await
        .unwrap_or(Err("read"));
    };
    root.meter.bytes.store(0, Relaxed);
    root.meter.rate.store(0, Relaxed);
    let saved = publish::finish(
        state,
        root,
        &task,
        result.map(|(_, digests, peers)| (digests, peers)),
    )
    .await;
    if saved.is_err() {
        // Never lose work on a rolled-back insert. Back off before retrying.
        state.db.execute_raw(sql("UPDATE hash_job SET state=CASE WHEN state='pausing' THEN 'paused' ELSE 'queued' END,
            token=NULL,due_at=? WHERE location_id=? AND token=?",
            [(now()+30).into(),task.file.location_id.as_str().into(),task.token.into()])).await?;
    }
    saved
}
