//! The queue index is only a hint. It contains no paths outside the current
//! request and cannot authorize reuse of a digest from an earlier read.
use super::{now, sql, walk, Observation, Root};
use nix::sys::stat::fstat;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, FromQueryResult};
use std::{collections::HashMap, fs::File, os::fd::AsRawFd};
use tokio::sync::Mutex;

const MAX_PEERS: usize = 15;

#[derive(Default)]
pub(in crate::api::scanner) struct Index(Mutex<Option<HashMap<String, Vec<String>>>>);

impl Index {
    pub(in crate::api::scanner) async fn reset(&self) {
        *self.0.lock().await = None;
    }

    // Build once per request, never scan the entire queue for each video.
    // The ID lookup below rechecks eligibility even if this hint is stale.
    async fn candidates(
        &self,
        tx: &DatabaseTransaction,
        root: &Root,
        file: &Observation,
    ) -> Result<Vec<String>, DbErr> {
        let mut cache = self.0.lock().await;
        if cache.is_none() {
            let mut map = HashMap::<String, Vec<String>>::new();
            for row in tx
                .query_all_raw(sql(
                    "WITH queued AS (
                    SELECT f.file_key,h.location_id FROM hash_job h
                    JOIN file_observation f ON f.location_id=h.location_id AND f.generation=h.generation
                    WHERE h.root_id=? AND h.state='queued'
                ) SELECT file_key,location_id FROM queued
                    WHERE file_key IN (SELECT file_key FROM queued GROUP BY file_key HAVING count(*)>1)",
                    [root.id.as_str().into()],
                ))
                .await?
            {
                map.entry(row.try_get("", "file_key")?)
                    .or_default()
                    .push(row.try_get("", "location_id")?);
            }
            *cache = Some(map);
        }
        let Some(ids) = cache.as_mut().and_then(|m| m.get_mut(&file.file_key)) else {
            return Ok(vec![]);
        };
        let mut result = Vec::new();
        while result.len() < MAX_PEERS {
            let Some(id) = ids.pop() else { break };
            if id != file.location_id {
                result.push(id);
            }
        }
        Ok(result)
    }
}

pub(super) async fn peers(
    tx: &DatabaseTransaction,
    root: &Root,
    file: &Observation,
    ed2k: bool,
) -> Result<Vec<Observation>, DbErr> {
    let mut result = Vec::new();
    for id in root.links.candidates(tx, root, file).await? {
        let candidate=Observation::find_by_statement(sql("SELECT h.location_id,h.generation,r.volume,
            l.relative_path,f.file_key,f.size,f.modified_ns,f.changed_ns FROM hash_job h
            JOIN media_location l ON l.id=h.location_id AND l.generation=h.generation AND l.root_id=h.root_id
            JOIN file_observation f ON f.location_id=h.location_id AND f.generation=h.generation
            JOIN media_root r ON r.id=h.root_id
            WHERE h.location_id=? AND h.root_id=? AND h.state='queued' AND h.ed2k=? AND h.due_at<=?
            AND l.kind='video' AND l.presence='present' AND f.file_key=? AND f.size=? AND f.modified_ns=? AND f.changed_ns=?",
            [id.into(),root.id.as_str().into(),ed2k.into(),now().into(),file.file_key.as_str().into(),
            file.size.into(),file.modified_ns.into(),file.changed_ns.into()])).one(tx).await?;
        if let Some(peer) = candidate {
            result.push(peer);
        }
    }
    Ok(result)
}

// Filesystem type comes from the open handle. In particular, do not trust
// device/inode pairs on SMB, NFS, FUSE, overlay or unidentified filesystems.
#[cfg(target_os = "macos")]
pub(in crate::api::scanner) fn local(file: &File) -> bool {
    use nix::{mount::MntFlags, sys::statfs::fstatfs};
    fstatfs(file).is_ok_and(|fs| {
        fs.flags().contains(MntFlags::MNT_LOCAL)
            && matches!(fs.filesystem_type_name(), "apfs" | "hfs")
    })
}
#[cfg(target_os = "linux")]
pub(in crate::api::scanner) fn local(file: &File) -> bool {
    use nix::sys::statfs::{
        fstatfs, BTRFS_SUPER_MAGIC, EXT4_SUPER_MAGIC, TMPFS_MAGIC, XFS_SUPER_MAGIC,
    };
    fstatfs(file).is_ok_and(|fs| {
        matches!(
            fs.filesystem_type(),
            EXT4_SUPER_MAGIC | XFS_SUPER_MAGIC | BTRFS_SUPER_MAGIC | TMPFS_MAGIC
        )
    })
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(in crate::api::scanner) fn local(_: &File) -> bool {
    false
}

fn same_file(source: &File, alias: &File) -> bool {
    let (Ok(a), Ok(b)) = (fstat(source.as_raw_fd()), fstat(alias.as_raw_fd())) else {
        return false;
    };
    a.st_ino != 0
        && a.st_nlink > 1
        && a.st_nlink == b.st_nlink
        && a.st_dev == b.st_dev
        && a.st_ino == b.st_ino
        && local(alias)
}

// Both descriptors must be live together. Opening a sibling uses the same
// no-follow walk and exact observation checks as a full read. Uncertain
// siblings simply stay queued for their own independent verification.
pub(super) fn validate(root: &Root, source: &File, peers: &mut Vec<Observation>) {
    if peers.is_empty() {
        return;
    }
    if !local(source) {
        peers.clear();
        return;
    }
    peers.retain(|peer| walk::input(root, peer).is_ok_and(|alias| same_file(source, &alias)));
}
