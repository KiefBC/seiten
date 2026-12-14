//! Stop the server and back up the database before applying a reviewed subset.
//! Remove unchecked rows and set review.approved to true on each verified row.
use app::{
    api::identity::{review_local, LocalReview},
    AppState,
};
use sea_orm::Database;
use url::Url;

#[tokio::main]
async fn main() -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (file, checked) = match args.as_slice() {
        [file, mode] if mode == "--list" => (file, None),
        [file, mode, path] if mode == "--apply" => {
            let input = std::fs::File::open(path).map_err(|_| "Missing review file")?;
            (
                file,
                Some(
                    serde_json::from_reader::<_, Vec<LocalReview>>(input)
                        .map_err(|_| "Invalid reviews")?,
                ),
            )
        }
        _ => return Err("Usage: review_classified DATABASE --list | --apply CHECKED.json"),
    };
    let path = std::fs::canonicalize(file).map_err(|_| "Missing database file")?;
    let url = Url::from_file_path(path).map_err(|_| "Invalid database path")?;
    let mode = if checked.is_some() { "rw" } else { "ro" };
    let db = Database::connect(format!("sqlite://{}?mode={mode}", url.path()))
        .await
        .map_err(|_| "Cannot open database")?;
    let state = AppState::new(
        leptos::prelude::get_configuration(None)
            .map_err(|_| "Invalid server configuration")?
            .leptos_options,
        db,
        Default::default(),
    );
    let rows = review_local(&state, checked.as_deref())
        .await
        .map_err(|_| "Review failed. Check the schema and refresh stale or duplicate reviews.")?;
    if checked.is_some() {
        println!("Verified {} local reviews", rows.len());
    } else {
        serde_json::to_writer(std::io::stdout().lock(), &rows)
            .map_err(|_| "Cannot emit reviews")?;
    }
    Ok(())
}
