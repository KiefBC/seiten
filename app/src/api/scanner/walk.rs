//! The inventory walk only opens directories. Look up each child against its parent descriptor,
//! including when a path is swapped for a symlink while the scan runs.
use super::{Entry, Root};
use nix::{
    dir::Dir,
    fcntl::{AtFlags, OFlag},
    sys::stat::{fstat, fstatat, FileStat, Mode, SFlag},
};
use std::{
    ffi::OsStr,
    os::unix::{ffi::OsStrExt, io::AsRawFd},
    path::{Component, Path, PathBuf},
};
use tokio::sync::mpsc::Sender;

type Result<T> = std::result::Result<T, &'static str>;
const FLAGS: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_DIRECTORY)
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_CLOEXEC);

fn key(stat: &FileStat) -> String {
    format!("{}:{}", stat.st_dev, stat.st_ino)
}

fn open(path: &Path) -> Result<(Dir, String)> {
    let mut dir = Dir::open("/", FLAGS, Mode::empty()).map_err(|_| "offline")?;
    for component in path.components() {
        match component {
            Component::RootDir => continue,
            Component::Normal(name) => {
                dir = Dir::openat(Some(dir.as_raw_fd()), name, FLAGS, Mode::empty())
                    .map_err(|_| "offline")?;
            }
            _ => return Err("held"),
        }
    }
    let stat = fstat(dir.as_raw_fd()).map_err(|_| "offline")?;
    Ok((dir, key(&stat)))
}

fn kind(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "mkv" | "mp4" | "m4v" | "webm" | "avi" | "mov" | "ts" | "m2ts" => Some("video"),
        "ass" | "ssa" | "srt" | "vtt" | "sup" | "sub" | "idx" => Some("subtitle"),
        _ => None,
    }
}

fn ns(seconds: i64, nanos: i64) -> i64 {
    seconds.saturating_mul(1_000_000_000).saturating_add(nanos)
}

fn excluded(root: &Root, name: &OsStr) -> bool {
    name.as_bytes().starts_with(b".")
        || name == "@eaDir"
        || root.exclude.iter().any(|item| name == OsStr::new(item))
}

fn allowed(root: &Root, path: &str, depth: usize) -> bool {
    let parts = path.split('/');
    path.len() <= 4096
        && parts.clone().count() <= depth
        && parts
            .into_iter()
            .all(|s| !s.is_empty() && !s.contains(['\\', '\0']) && !excluded(root, OsStr::new(s)))
}
pub(super) fn allowed_video(root: &Root, path: &str) -> bool {
    allowed(root, path, 129) && kind(Path::new(path)) == Some("video")
}

struct Walker<'a> {
    targeted: bool,
    root: &'a Root,
    tx: Sender<Vec<Entry>>,
    batch: Vec<Entry>,
    relative: PathBuf,
}

impl Walker<'_> {
    fn flush(&mut self) -> Result<()> {
        if !self.batch.is_empty() {
            self.tx
                .blocking_send(std::mem::take(&mut self.batch))
                .map_err(|_| "cancelled")?;
        }
        Ok(())
    }

    fn visit(&mut self, mut dir: Dir, depth: usize) -> Result<()> {
        if depth > 128 {
            return Err("partial");
        }
        let fd = dir.as_raw_fd();
        let before = fstat(fd).map_err(|_| "partial")?;
        for (index, entry) in dir.iter().enumerate() {
            if self.targeted && index >= 4096 {
                return Err("partial");
            }
            if self.tx.is_closed() {
                return Err("cancelled");
            }
            let entry = entry.map_err(|_| "partial")?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if excluded(self.root, name) {
                continue;
            }
            let stat =
                fstatat(Some(fd), name, AtFlags::AT_SYMLINK_NOFOLLOW).map_err(|_| "partial")?;
            if stat.st_dev != before.st_dev {
                return Err("held");
            }
            let ty = SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT;
            self.relative.push(name);
            if ty == SFlag::S_IFDIR && !self.targeted {
                let child =
                    Dir::openat(Some(fd), name, FLAGS, Mode::empty()).map_err(|_| "partial")?;
                let opened = fstat(child.as_raw_fd()).map_err(|_| "partial")?;
                if key(&opened) != key(&stat) {
                    return Err("partial");
                }
                self.visit(child, depth + 1)?;
            } else if ty == SFlag::S_IFREG {
                if let Some(kind) = kind(&self.relative) {
                    self.batch.push(Entry {
                        path: self.relative.as_os_str().as_bytes().to_vec(),
                        kind,
                        size: stat.st_size,
                        file_key: key(&stat),
                        modified: ns(stat.st_mtime, stat.st_mtime_nsec),
                        changed: ns(stat.st_ctime, stat.st_ctime_nsec),
                    });
                    if self.batch.len() >= 100 {
                        self.flush()?;
                    }
                }
            }
            self.relative.pop();
        }
        let after = fstat(fd).map_err(|_| "partial")?;
        if (
            before.st_mtime,
            before.st_mtime_nsec,
            before.st_ctime,
            before.st_ctime_nsec,
        ) != (
            after.st_mtime,
            after.st_mtime_nsec,
            after.st_ctime,
            after.st_ctime_nsec,
        ) {
            return Err("partial");
        }
        Ok(())
    }
}

pub(super) fn scan(
    root: &Root,
    expected: Option<String>,
    scope: super::store::Scope,
    tx: Sender<Vec<Entry>>,
) -> Result<String> {
    let (mut dir, volume) = open(&root.path)?;
    if expected.is_some_and(|id| id != volume) {
        return Err("held");
    }
    let directory = match scope {
        super::store::Scope::Full => None,
        super::store::Scope::Folder(s) => Some(s),
    };
    let mut relative = PathBuf::new();
    if let Some(folder) = directory.as_deref().filter(|p| !p.is_empty()) {
        let device = fstat(dir.as_raw_fd()).map_err(|_| "offline")?.st_dev;
        if !allowed(root, folder, 128) {
            return Err("partial");
        }
        for component in folder.split('/') {
            let name = OsStr::new(component);
            dir = Dir::openat(Some(dir.as_raw_fd()), name, FLAGS, Mode::empty())
                .map_err(|_| "partial")?;
            if fstat(dir.as_raw_fd()).map_err(|_| "partial")?.st_dev != device {
                return Err("held");
            }
            relative.push(name);
        }
    }
    let mut walker = Walker {
        targeted: directory.is_some(),
        root,
        tx,
        batch: vec![],
        relative,
    };
    walker.visit(dir, 0)?;
    walker.flush()?;
    Ok(volume)
}

pub(super) fn verify(root: &Root, volume: &str) -> Result<()> {
    if open(&root.path)?.1 != volume {
        return Err("held");
    }
    Ok(())
}

#[derive(sea_orm::FromQueryResult, Clone)]
pub(super) struct Observation {
    pub location_id: String,
    pub generation: i64,
    pub volume: String,
    pub relative_path: Vec<u8>,
    pub file_key: String,
    pub size: i64,
    pub modified_ns: i64,
    pub changed_ns: i64,
}

use std::{fs::File, os::unix::io::FromRawFd};

fn matches(stat: &FileStat, job: &Observation) -> bool {
    SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT == SFlag::S_IFREG
        && key(stat) == job.file_key
        && stat.st_size == job.size
        && ns(stat.st_mtime, stat.st_mtime_nsec) == job.modified_ns
        && ns(stat.st_ctime, stat.st_ctime_nsec) == job.changed_ns
}

pub(super) fn input(root: &Root, job: &Observation) -> Result<File> {
    let (mut dir, volume) = open(&root.path)?;
    if volume != job.volume {
        return Err("held");
    }
    let device = fstat(dir.as_raw_fd()).map_err(|_| "offline")?.st_dev;
    let path = Path::new(OsStr::from_bytes(&job.relative_path));
    if kind(path) != Some("video") {
        return Err("changed");
    }
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err("changed");
        };
        if excluded(root, name) {
            return Err("changed");
        }
        let parent = Some(dir.as_raw_fd());
        if components.peek().is_some() {
            dir = Dir::openat(parent, name, FLAGS, Mode::empty()).map_err(|_| "changed")?;
            if fstat(dir.as_raw_fd()).map_err(|_| "changed")?.st_dev != device {
                return Err("held");
            }
            continue;
        }
        let before = fstatat(parent, name, AtFlags::AT_SYMLINK_NOFOLLOW).map_err(|_| "changed")?;
        if before.st_dev != device || !matches(&before, job) {
            return Err("changed");
        }
        let fd = nix::fcntl::openat(
            parent,
            name,
            OFlag::O_RDONLY
                | OFlag::O_NOFOLLOW
                | OFlag::O_NONBLOCK
                | OFlag::O_NOCTTY
                | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| "unreadable")?;
        // SAFETY: openat just returned a new, uniquely owned descriptor.
        let file = unsafe { File::from_raw_fd(fd) };
        if !matches(&fstat(fd).map_err(|_| "changed")?, job) {
            return Err("changed");
        }
        return Ok(file);
    }
    Err("changed")
}

pub(super) fn validate(root: &Root, job: &Observation, file: &File) -> Result<()> {
    if !matches(&fstat(file.as_raw_fd()).map_err(|_| "changed")?, job) {
        return Err("changed");
    }
    input(root, job).map(drop)
}
