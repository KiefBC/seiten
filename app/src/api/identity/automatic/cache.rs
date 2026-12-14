use super::{Catalog, Result};
use std::sync::{Arc, RwLock};
use std::{fs, path::Path};

// Shared public inputs only. Private evidence is joined inside each read transaction.
static ACTIVE: RwLock<Option<Arc<Catalog>>> = RwLock::new(None);
pub(in crate::api) fn active() -> Option<Arc<Catalog>> {
    ACTIVE.read().ok()?.clone()
}

const FILE: &str = "public-mappings-v1.json";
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

    pub fn from_files(dir: &Path) -> Result<Self> {
        let read = |name: &str| fs::read(dir.join(name)).map_err(|_| "Missing mapping input");
        Self::parse(
            &read("fribb.json")?,
            &read("anime-list.xml")?,
            &read("bridge.json")?,
        )
    }
}

pub fn load_cached(dir: &Path) -> Result<()> {
    let catalog = Catalog::cached(dir)?;
    *ACTIVE.write().map_err(|_| "Mapping cache locked")? = Some(Arc::new(catalog));
    Ok(())
}
