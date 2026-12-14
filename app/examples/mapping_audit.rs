//! Read-only mapping comparison for both legacy and upgraded SQLite libraries.
use app::api::identity::automatic::Catalog;
use sea_orm::Database;
use std::path::Path;
use url::Url;

#[tokio::main]
async fn main() -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [file, mode, directory] = args.as_slice() else {
        return Err("Usage: mapping_audit DATABASE --cache|--refresh|--sources DIRECTORY");
    };
    let path = std::fs::canonicalize(file).map_err(|_| "Missing database file")?;
    let url = Url::from_file_path(path).map_err(|_| "Invalid database file")?;
    let dir = Path::new(directory);
    let catalog = match mode.as_str() {
        "--cache" => Catalog::cached(dir)?,
        "--refresh" => Catalog::refresh(dir.to_owned()).await?,
        "--sources" => Catalog::from_files(dir)?,
        _ => return Err("Expected --cache, --refresh or --sources"),
    };
    let db = Database::connect(format!("sqlite://{}?mode=ro", url.path()))
        .await
        .map_err(|_| "Cannot open library read-only")?;
    let shows = catalog
        .audit(&db)
        .await
        .map_err(|_| "Cannot read library snapshot")?;
    let report =
        serde_json::json!({"generated":catalog.generated,"sources":catalog.digests,"shows":shows});
    serde_json::to_writer(std::io::stdout().lock(), &report).map_err(|_| "Cannot emit report")
}
