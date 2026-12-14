use super::{Catalog, Result};
use sea_orm::DatabaseConnection;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use std::sync::{Arc, RwLock};

// Shared public inputs only. Private evidence is joined inside each read transaction.
static ACTIVE: RwLock<Option<Arc<Catalog>>> = RwLock::new(None);
pub(in crate::api) fn active() -> Option<Arc<Catalog>> {
    ACTIVE.read().ok()?.clone()
}

const FILE: &str = "public-mappings-v1.json";
const DAY: Duration = Duration::from_secs(86400);
const LIMIT: usize = 32 * 1024 * 1024;
const URLS: [&str; 3] = [
    "https://raw.githubusercontent.com/Fribb/anime-lists/master/anime-list-full.json",
    "https://raw.githubusercontent.com/Anime-Lists/anime-lists/master/anime-list.xml",
    "https://github.com/anibridge/anibridge-mappings/releases/latest/download/mappings.min.json",
];

async fn download(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|_| "Mapping download failed")?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Interrupted mapping download")?
    {
        if chunk.len() > LIMIT - bytes.len() {
            return Err("Mapping feed too large");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

impl Catalog {
    pub fn cached(dir: &Path) -> Result<Self> {
        let data = fs::read(dir.join(FILE)).map_err(|_| "Mapping cache unavailable")?;
        let catalog: Self = serde_json::from_slice(&data).map_err(|_| "Invalid mapping cache")?;
        if catalog.series.is_empty()
            || catalog.spans.is_empty()
            || chrono::DateTime::parse_from_rfc3339(&catalog.generated).is_err()
        {
            return Err("Incomplete mapping cache");
        }
        Ok(catalog)
    }

    // Only public data goes to disk. Never truncate the last valid snapshot.
    pub(super) fn publish(&self, dir: &Path) -> Result<()> {
        if let Ok(prior) = Self::cached(dir) {
            if chrono::DateTime::parse_from_rfc3339(&self.generated).ok()
                < chrono::DateTime::parse_from_rfc3339(&prior.generated).ok()
                || self.series.len() * 2 < prior.series.len()
                || self.spans.len() * 2 < prior.spans.len()
            {
                return Err("Stale or incomplete public mappings");
            }
        }
        fs::create_dir_all(dir).map_err(|_| "Cannot create mapping cache")?;
        let path = dir.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
        let file = fs::File::create_new(&path).map_err(|_| "Cannot stage mapping cache")?;
        let save = || -> std::io::Result<()> {
            let mut writer = std::io::BufWriter::new(file);
            serde_json::to_writer(&mut writer, self)?;
            writer.flush()?;
            writer.get_ref().sync_all()?;
            drop(writer);
            fs::rename(&path, dir.join(FILE))
        };
        if save().is_err() {
            let _ = fs::remove_file(path);
            return Err("Cannot publish mapping cache");
        }
        Ok(())
    }

    pub fn from_files(dir: &Path) -> Result<Self> {
        let read = |name: &str| fs::read(dir.join(name)).map_err(|_| "Missing mapping input");
        Self::parse(
            &read("fribb.json")?,
            &read("anime-list.xml")?,
            &read("bridge.json")?,
        )
    }

    pub async fn refresh(dir: PathBuf) -> Result<Self> {
        // The release URL redirects to a GitHub asset. Never use a Plex
        // session or any request parameter derived from the library here.
        let client = reqwest::Client::builder()
            .https_only(true)
            .timeout(Duration::from_secs(60))
            .user_agent("Seiten/1.0")
            .build()
            .map_err(|_| "Mapping HTTP client failed")?;
        let (a, b, c) = tokio::try_join!(
            download(&client, URLS[0]),
            download(&client, URLS[1]),
            download(&client, URLS[2])
        )?;
        tokio::task::spawn_blocking(move || {
            let data = Self::parse(&a, &b, &c)?;
            data.publish(&dir)?;
            Ok(data)
        })
        .await
        .map_err(|_| "Mapping worker failed")?
    }
}

/// Run only when a public cache directory was configured. Refresh on expiry
/// and retry failed downloads in one hour, preserving the last good catalog.
pub async fn run(db: DatabaseConnection, dir: PathBuf) {
    loop {
        let age = fs::metadata(dir.join(FILE))
            .and_then(|s| s.modified())
            .ok()
            .and_then(|d| d.elapsed().ok())
            .unwrap_or(DAY);
        let mut delay = DAY;
        let cached = Catalog::cached(&dir);
        let catalog = if age < DAY && cached.is_ok() {
            delay = DAY - age;
            cached
        } else {
            match Catalog::refresh(dir.clone()).await {
                Ok(data) => Ok(data),
                Err(err) => {
                    eprintln!("{err}. Retaining last public mappings.");
                    delay = Duration::from_secs(3600);
                    cached
                }
            }
        };
        if let Ok(catalog) = catalog {
            let catalog = Arc::new(catalog);
            if let Ok(mut active) = ACTIVE.write() {
                *active = Some(catalog.clone());
            }
            match catalog.audit(&db).await {
                Ok(report) => {
                    let candidates = report
                        .iter()
                        .flat_map(|s| &s.items)
                        .filter(|item| {
                            matches!(
                                item.status,
                                "candidate" | "part_candidate" | "identity_candidate"
                            )
                        })
                        .count();
                    eprintln!(
                        "Mapping preview found {candidates} new candidates in {} shows checked.",
                        report.len()
                    );
                }
                Err(_) => eprintln!("Mapping preview unavailable. Saved library unchanged."),
            }
        }
        tokio::time::sleep(delay).await;
    }
}
