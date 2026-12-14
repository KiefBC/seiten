//! Walks collect filesystem metadata only. Separate opt-in workers probe
//! streams and verify content. The separate, explicit audit only reads Plex.
use crate::{AppState, RootStatus};
use sea_orm::DbErr;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    path::{Component, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{mpsc, Notify, Semaphore};

pub(crate) mod audit;
pub mod changes;
#[cfg(unix)]
mod hashing;
mod paths;
#[cfg(unix)]
mod probe;
// Bump when changing the extraction or normalization contract.
const PROFILE: i64 = 1;
mod sidecar;
pub(super) use sidecar::backfill;
mod store;
#[cfg(all(test, unix))]
mod tests;
#[cfg(unix)]
mod walk;

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Root {
    id: String,
    path: PathBuf,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    group: String,
    #[serde(default)]
    plex: Vec<audit::provider::Mapping>,
    #[serde(default)]
    sonarr: Vec<changes::Mapping>,
    #[serde(default)]
    interval_minutes: Option<u32>,
    #[serde(default)]
    probe: bool,
    #[serde(default)]
    on_library_change: bool,
    #[serde(default)]
    hash_mib_per_second: Option<u32>,
    #[serde(default)]
    ed2k: bool,
    #[serde(skip)]
    meter: Arc<Meter>,
    #[cfg(unix)]
    #[serde(skip)]
    links: Arc<hashing::links::Index>,
    #[serde(skip)]
    wake: Arc<Notify>,
    #[cfg(unix)]
    #[serde(skip)]
    probe_ready: Arc<tokio::sync::OnceCell<()>>,
}

#[derive(Default)]
struct Meter {
    epoch: std::sync::atomic::AtomicU64,
    bytes: std::sync::atomic::AtomicI64,
    rate: std::sync::atomic::AtomicI64,
}

impl Root {
    fn digest(&self) -> String {
        // Scheduling and I/O grouping do not affect inventory membership.
        let data =
            serde_json::to_vec(&(&self.path, &self.exclude)).expect("parsed UTF-8 configuration");
        format!("{:x}", Sha256::digest(data))
    }
}

#[derive(Clone)]
pub(crate) struct Scanner(Option<Arc<Vec<Root>>>);

impl std::fmt::Debug for Scanner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Scanner (private configuration)")
    }
}

const INVALID: &str = "Check SEITEN_MEDIA_ROOTS. Use unique IDs and separate absolute directories.";
const UNAVAILABLE: &str =
    "Local inventory is unavailable. Retry after checking storage and the database.";
impl Scanner {
    pub(crate) fn from_env() -> Self {
        match std::env::var("SEITEN_MEDIA_ROOTS") {
            Ok(value) => Self::parse(&value),
            Err(std::env::VarError::NotPresent) => Self::parse(""),
            Err(_) => Self(None),
        }
    }

    fn parse(value: &str) -> Self {
        if value.trim().is_empty() {
            return Self(Some(Arc::default()));
        }
        let Ok(roots) = serde_json::from_str::<Vec<Root>>(value) else {
            return Self(None);
        };
        if roots.len() > 32 || (!cfg!(unix) && !roots.is_empty()) {
            return Self(None);
        }
        for (index, r) in roots.iter().enumerate() {
            if !r.sonarr.iter().all(changes::Mapping::valid)
                || !r.plex.iter().all(audit::provider::Mapping::valid)
                || r.id.is_empty()
                || r.id.len() > 32
                || !r
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                || !r.path.is_absolute()
                || r.path.parent().is_none()
                || r.path
                    .components()
                    .any(|c| matches!(c, Component::ParentDir))
                || r.path.to_string_lossy().contains('\0')
                || r.exclude
                    .iter()
                    .any(|s| s.is_empty() || s.contains(['/', '\0']))
                || r.hash_mib_per_second
                    .is_some_and(|n| !(1..=1024).contains(&n))
                || (r.ed2k && r.hash_mib_per_second.is_none())
                || r.interval_minutes
                    .is_some_and(|m| !(5..=43200).contains(&m))
                || roots[..index].iter().any(|other| {
                    other.id == r.id
                        || r.path.starts_with(&other.path)
                        || other.path.starts_with(&r.path)
                })
            {
                return Self(None);
            }
        }
        Self(Some(Arc::new(roots)))
    }
    pub(crate) fn receives_notifications(&self) -> bool {
        self.roots()
            .is_ok_and(|roots| roots.iter().any(|r| r.on_library_change))
    }
    fn roots(&self) -> Result<&[Root], &'static str> {
        self.0.as_deref().map(Vec::as_slice).ok_or(INVALID)
    }
}

struct Entry {
    path: Vec<u8>,
    kind: &'static str,
    size: i64,
    file_key: String,
    modified: i64,
    changed: i64,
}

pub(crate) async fn status(state: &AppState) -> Result<Vec<RootStatus>, &'static str> {
    let mut rows = vec![];
    for root in state.scanner.roots()? {
        rows.push(store::summary(state, root).await.map_err(|_| UNAVAILABLE)?);
    }
    Ok(rows)
}

pub(crate) async fn request(state: &AppState, id: &str, cancel: bool) -> Result<(), &'static str> {
    let root = state
        .scanner
        .roots()?
        .iter()
        .find(|r| r.id == id)
        .ok_or(INVALID)?;
    store::request(state, root, cancel)
        .await
        .map_err(|_| UNAVAILABLE)?;
    root.wake.notify_one();
    Ok(())
}

pub(crate) async fn verify(
    state: &AppState,
    id: &str,
    action: crate::HashAction,
) -> Result<(), &'static str> {
    let root = state
        .scanner
        .roots()?
        .iter()
        .find(|r| r.id == id && r.hash_mib_per_second.is_some())
        .ok_or(INVALID)?;
    store::verification(state, root, action)
        .await
        .map_err(|_| UNAVAILABLE)?;
    root.wake.notify_one();
    Ok(())
}

// Alternate probe and verification work between files. A due scan wins
// on the next iteration and a delayed retry never blocks the other queue.
#[cfg(unix)]
async fn background_step(
    state: &AppState,
    root: &Root,
    group: &Arc<Semaphore>,
    probes: &Arc<Semaphore>,
    hashes: &Semaphore,
    prefer_hash: &mut bool,
) -> Result<Option<u64>, DbErr> {
    let mut retry = None;
    for hash in [*prefer_hash, !*prefer_hash] {
        if hash && root.hash_mib_per_second.is_some() {
            retry = hashing::step(state, root, group, hashes).await?;
            if retry == Some(0) {
                *prefer_hash = false;
                return Ok(Some(0));
            }
        } else if !hash && root.probe && probe::step(state, root, group, probes).await? {
            *prefer_hash = true;
            return Ok(Some(0));
        }
    }
    Ok(retry)
}

/// One local coordinator. A committed running slot from a previous process
/// means the walk was interrupted and must restart before reconciling.
pub async fn start(state: &AppState) {
    let Ok(roots) = state.scanner.roots() else {
        eprintln!("{INVALID}");
        return;
    };
    let mut groups = std::collections::HashMap::new();
    let global = Arc::new(Semaphore::new(2));
    #[cfg(unix)]
    let probes = Arc::new(Semaphore::new(1));
    #[cfg(unix)]
    let hashes = Arc::new(Semaphore::new(1));
    for root in roots {
        if store::register(state, root).await.is_err() {
            eprintln!("{UNAVAILABLE}");
            continue;
        }
        let group = groups
            .entry(&root.group)
            .or_insert_with(|| Arc::new(Semaphore::new(1)))
            .clone();
        let global = global.clone();
        #[cfg(unix)]
        let probes = probes.clone();
        #[cfg(unix)]
        let hashes = hashes.clone();
        let state = state.clone();
        let root = root.clone();
        tokio::spawn(async move {
            let root = &root;
            #[cfg(unix)]
            let mut prefer_hash = true;
            loop {
                let delay = store::delay(&state, root).await;
                #[cfg(unix)]
                let delay = if matches!(delay, Ok(None | Some(1..))) {
                    let work =
                        background_step(&state, root, &group, &probes, &hashes, &mut prefer_hash)
                            .await;
                    match work {
                        Ok(Some(0)) => continue,
                        Ok(Some(wait)) => Ok(Some(delay.ok().flatten().unwrap_or(wait).min(wait))),
                        Ok(None) => delay,
                        Err(e) => Err(e),
                    }
                } else {
                    delay
                };
                match delay {
                    Ok(None) => root.wake.notified().await,
                    Ok(Some(0)) => {
                        let Ok(_group) = group.acquire().await else {
                            return;
                        };
                        let Ok(_global) = global.acquire().await else {
                            return;
                        };
                        match store::claim(&state, root).await {
                            Ok(Some(run)) => {
                                if execute(&state, root, &run).await.is_err() {
                                    eprintln!("{UNAVAILABLE}");
                                    while store::finish(&state, root, &run, Err("failed"))
                                        .await
                                        .is_err()
                                    {
                                        tokio::time::sleep(Duration::from_secs(30)).await;
                                    }
                                }
                            }
                            Ok(None) => continue,
                            Err(_) => tokio::time::sleep(Duration::from_secs(30)).await,
                        }
                    }
                    delay => tokio::select! {
                        _=root.wake.notified()=>{},
                        _=tokio::time::sleep(Duration::from_secs(delay.ok().flatten().unwrap_or(30)))=>{}
                    },
                }
            }
        });
    }
}

#[cfg(unix)]
async fn execute(state: &AppState, root: &Root, run: &str) -> Result<(), DbErr> {
    let Some(directory) = store::target(state, run).await? else {
        return Ok(());
    };
    let expected = store::volume(state, root).await?;
    let (tx, mut rx) = mpsc::channel(2);
    let worker = root.clone();
    let task = tokio::task::spawn_blocking(move || walk::scan(&worker, expected, directory, tx));
    while let Some(batch) = rx.recv().await {
        if !store::stage(state, run, batch).await? {
            return Ok(());
        }
    }
    let result = task.await.unwrap_or(Err("failed"));
    store::finish(state, root, run, result).await
}

#[cfg(not(unix))]
async fn execute(_: &AppState, _: &Root, _: &str) -> Result<(), DbErr> {
    Ok(())
}

fn enabled_root<'a>(state: &'a AppState, id: &str) -> Result<&'a Root, &'static str> {
    state
        .scanner
        .roots()?
        .iter()
        .find(|r| r.id == id && r.probe)
        .ok_or(INVALID)
}

pub(crate) async fn details(
    state: &AppState,
    id: &str,
    page: u32,
) -> Result<Vec<crate::MediaDetails>, &'static str> {
    store::details(state, enabled_root(state, id)?, page)
        .await
        .map_err(|_| UNAVAILABLE)
}

pub(crate) async fn retry(state: &AppState, id: &str) -> Result<(), &'static str> {
    let root = enabled_root(state, id)?;
    store::retry(state, root).await.map_err(|_| UNAVAILABLE)?;
    root.wake.notify_one();
    Ok(())
}
