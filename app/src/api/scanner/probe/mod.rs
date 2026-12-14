mod metadata;
mod runner;

use super::{
    store::{now, sql},
    walk, AppState, Root, PROFILE,
};
use sea_orm::{ConnectionTrait, DbErr, FromQueryResult, TransactionTrait};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

use super::walk::Observation as Job;

pub(super) async fn next(state: &AppState, root: &Root) -> Result<Option<Job>, DbErr> {
    if !root.probe {
        return Ok(None);
    }
    Job::find_by_statement(sql("SELECT p.location_id,p.generation,r.volume,l.relative_path,
        f.file_key,f.size,f.modified_ns,f.changed_ns FROM media_probe p
        JOIN media_location l ON l.id=p.location_id AND l.generation=p.generation AND l.root_id=p.root_id
        JOIN file_observation f ON f.location_id=p.location_id AND f.generation=p.generation
        JOIN media_root r ON r.id=p.root_id JOIN media_job j ON j.root_id=r.id
        WHERE p.root_id=? AND p.profile=? AND p.status='queued' AND l.presence='present'
        AND l.kind='video' AND j.state='idle' AND r.config_digest=?
        ORDER BY p.location_id LIMIT 1",[root.id.as_str().into(),PROFILE.into(),root.digest().into()])).one(&state.db).await
}

// One bounded subprocess across roots. Release both permits between files.
// A scan/cancel request interrupts work and the durable slot remains queued.
pub(super) async fn step(
    state: &AppState,
    root: &Root,
    group: &Arc<Semaphore>,
    probes: &Arc<Semaphore>,
) -> Result<bool, DbErr> {
    if next(state, root).await?.is_none() {
        return Ok(false);
    }
    tokio::select! {
        _=root.wake.notified()=>{},
        result=async{
            let _permit=probes.acquire().await.expect("local probe semaphore");
            let _group=group.acquire().await.expect("local storage semaphore");
            if let Some(job)=next(state,root).await? {
                process(state,root,job).await?;
            }
            Ok::<_,DbErr>(())
        }=>result?,
    }
    Ok(true)
}

async fn inspect(root: Root, job: Job) -> Result<metadata::Report, &'static str> {
    root.probe_ready.get_or_try_init(runner::check).await?;
    let (root, job, file, cmd) = tokio::task::spawn_blocking(move || {
        let file = walk::input(&root, &job)?;
        let cmd = runner::command()?;
        Ok::<_, &'static str>((root, job, file, cmd))
    })
    .await
    .map_err(|_| "failed")??;
    let input = file.try_clone().map_err(|_| "unreadable")?;
    let result = runner::run(cmd, input, Duration::from_secs(15)).await;
    tokio::task::spawn_blocking(move || {
        walk::validate(&root, &job, &file)?;
        metadata::parse(&result?).ok_or("unsupported")
    })
    .await
    .map_err(|_| "failed")?
}

pub(super) async fn process(state: &AppState, root: &Root, job: Job) -> Result<(), DbErr> {
    let start = Instant::now();
    let result = inspect(root.clone(), job.clone()).await;
    let elapsed = start.elapsed().as_millis() as i64;
    let error = result.as_ref().err().copied();
    let report = result.ok();
    let _guard = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let saved=tx.execute_raw(sql("UPDATE media_probe SET status=?,error_code=?,tool_version=?,container=?,duration_ms=?,elapsed_ms=?,finished_at=?
        WHERE location_id=? AND generation=? AND profile=? AND status='queued' AND EXISTS (
            SELECT 1 FROM media_location l JOIN media_job j ON l.root_id=j.root_id JOIN media_root r ON r.id=l.root_id
            WHERE l.id=media_probe.location_id AND l.generation=media_probe.generation AND l.presence='present'
            AND j.state='idle' AND r.id=? AND r.volume=? AND r.config_digest=?)",
        [if error.is_some(){"failed"}else{"ready"}.into(),error.into(),
        report.as_ref().map(|r|r.version.as_str()).into(),report.as_ref().map(|r|r.container.as_str()).into(),
        report.as_ref().and_then(|r|r.duration).into(),elapsed.into(),now().into(),
        job.location_id.as_str().into(),job.generation.into(),PROFILE.into(),root.id.as_str().into(),job.volume.into(),root.digest().into()])).await?;
    if saved.rows_affected() == 0 {
        return tx.rollback().await;
    }
    if let Some(report) = report {
        for t in report.tracks {
            tx.execute_raw(sql("INSERT INTO media_stream(location_id,generation,profile,stream_index,kind,codec,codec_profile,
                width,height,pixel_format,bit_depth,depth_inferred,primaries,transfer,matrix,hdr_metadata,
                channels,layout,language_tag,language,is_default,forced,commentary,title_hint)
                VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",[
                job.location_id.as_str().into(),job.generation.into(),PROFILE.into(),t.stream_index.into(),t.kind.into(),
                t.codec.into(),t.codec_profile.into(),t.width.into(),t.height.into(),t.pixel_format.into(),
                t.bit_depth.into(),t.depth_inferred.into(),t.primaries.into(),t.transfer.into(),t.matrix.into(),t.hdr_metadata.into(),
                t.channels.into(),t.layout.into(),t.language_tag.into(),t.language.into(),t.is_default.into(),t.forced.into(),t.commentary.into(),t.title_hint.into(),
            ])).await?;
        }
    } else if matches!(error, Some("offline" | "held" | "changed")) {
        // Reconcile the root before opening another file on a suspect mount.
        tx.execute_raw(sql(
            "UPDATE media_job SET due_at=? WHERE root_id=? AND state='idle'",
            [now().into(), root.id.as_str().into()],
        ))
        .await?;
    } else if error == Some("unavailable") {
        tx.execute_raw(sql(
            "UPDATE media_probe SET status='failed',error_code='unavailable',finished_at=?
            WHERE root_id=? AND profile=? AND status='queued'",
            [now().into(), root.id.as_str().into(), PROFILE.into()],
        ))
        .await?;
    }
    tx.commit().await
}

#[cfg(test)]
pub(super) async fn measure(input: std::fs::File) -> Vec<crate::MediaTrack> {
    let output = runner::run(runner::command().unwrap(), input, Duration::from_secs(15))
        .await
        .unwrap();
    metadata::parse(&output).unwrap().tracks
}

// Separate diagnostic replay. Keep verbose output private, even on failure.
#[cfg(test)]
pub(super) async fn io_stats(input: std::fs::File) -> Option<(u64, u64)> {
    use std::process::Stdio;
    let mut cmd = runner::command().unwrap();
    cmd.args(["-v", "debug"])
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::from(input))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(15), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let log = String::from_utf8_lossy(&output.stderr);
    let stats = log
        .lines()
        .rev()
        .find_map(|line| line.split_once("Statistics: ").map(|(_, s)| s))?;
    let (bytes, seeks) = stats.split_once(" bytes read, ")?;
    Some((
        bytes.parse().ok()?,
        seeks.split_whitespace().next()?.parse().ok()?,
    ))
}
