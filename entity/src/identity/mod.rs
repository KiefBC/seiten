//! SQLite migration and backup gate. These tables are deliberately outside
//! SeaORM schema sync, which only manages the existing cache models.
use sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, Statement,
};
use std::path::{Path, PathBuf};

pub const SCHEMA: &str = include_str!("001_identity.sql");

pub const PROVIDER_RULES: &str = include_str!("002_provider_rules.sql");
pub const SEASON_GUIDES: &str = include_str!("003_season_guides.sql");
pub const EPISODE_REVIEWS: &str = include_str!("004_episode_reviews.sql");
pub const EPISODE_BINDINGS: &str = include_str!("005_episode_binding.sql");
pub const SPECIAL_BINDINGS: &str = include_str!("006_special_bindings.sql");
pub const MEDIA: &str = include_str!("007_media.sql");
pub const PROBES: &str = include_str!("008_probes.sql");
pub const CONTENT: &str = include_str!("009_content.sql");
pub const EVIDENCE: &str = include_str!("010_evidence.sql");
pub const NOTIFICATIONS: &str = include_str!("011_notifications.sql");
pub const UNLISTED: &str = include_str!("012_unlisted.sql");
pub const LABELS: &str = include_str!("013_episode_labels.sql");
pub const ARCHIVE: &str = include_str!("014_legacy_archive.sql");
pub const CATALOG: &str = include_str!("015_provider_identity.sql");
pub const CLASSIFICATION: &str = include_str!("016_classification_evidence.sql");
pub const REVIEWS: &str = concat!(
    include_str!("017_identity_reviews.sql"),
    "\n",
    include_str!("017_classification_reviews.sql")
);
pub const ALTERNATE_ORDER: &str = include_str!("018_alternate_order.sql");
pub const LATEST: i64 = 18;

fn sql(text: &str) -> Statement {
    Statement::from_string(DbBackend::Sqlite, text)
}

pub async fn check_version(db: &DatabaseConnection) -> Result<i64, DbErr> {
    if db
        .query_one_raw(sql(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='identity_migration'",
        ))
        .await?
        .is_none()
    {
        return Ok(0);
    }
    let version: i64 = db
        .query_one_raw(sql("SELECT max(version) FROM identity_migration"))
        .await?
        .ok_or_else(|| DbErr::Custom("Missing identity version".into()))?
        .try_get_by_index(0)?;
    match version {
        1..=LATEST => Ok(version),
        _ => Err(DbErr::Custom(
            "Unsupported episode identity schema version".into(),
        )),
    }
}

pub async fn check_integrity(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    let status: String = db
        .query_one_raw(sql("PRAGMA integrity_check"))
        .await?
        .ok_or_else(|| DbErr::Custom("No integrity result".into()))?
        .try_get_by_index(0)?;
    if status != "ok"
        || db
            .query_one_raw(sql("PRAGMA foreign_key_check"))
            .await?
            .is_some()
    {
        return Err(DbErr::Custom("Database integrity check failed".into()));
    }
    Ok(())
}

async fn count(db: &impl ConnectionTrait, table: &str) -> Result<i64, DbErr> {
    db.query_one_raw(sql(&format!("SELECT count(*) FROM {table}")))
        .await?
        .ok_or_else(|| DbErr::Custom("Missing table count".into()))?
        .try_get_by_index(0)
}

async fn verify(db: &DatabaseConnection, path: &Path) -> Result<(), DbErr> {
    // Open a separate read-only connection to the standalone snapshot. Do not
    // share the source pool or its WAL when checking that it can be restored.
    let url =
        url::Url::from_file_path(path).map_err(|_| DbErr::Custom("Invalid backup path".into()))?;
    let copy = Database::connect(format!("sqlite://{}?mode=ro", url.path())).await?;
    check_integrity(&copy).await?;
    for table in [
        "series",
        "episodes",
        "plex_shows",
        "anidb_titles",
        "anidb_dump_meta",
        "identity_migration",
        "source_entry",
        "source_episode",
        "source_revision",
        "story_series",
        "story_episode",
        "current_identity",
        "current_guide",
        "decision_part",
        "identity_decision",
        "episode_position",
        "mapping_rule",
        "provider_rule",
        "season_guide",
        "episode_review",
        "episode_label",
        "legacy_episode",
        "legacy_record",
        "classification_head",
        "classification_order_link",
        "standard_edition",
        "classification_evidence",
        "classification_scope",
        "label_notice",
        "label_action",
        "classification_decision",
        "provider_review_event",
        "provider_candidate",
        "provider_reference",
        "provider_check",
        "plex_guid",
        "provider_head",
        "provider_snapshot",
        "provider_change",
        "provider_cursor",
        "episode_binding",
        "classification_claim",
        "media_root",
        "scan_run",
        "scan_stage",
        "media_location",
        "file_observation",
        "media_job",
        "media_probe",
        "media_stream",
        "sidecar_link",
        "media_content",
        "media_digest",
        "observation_content",
        "hash_job",
        "media_delivery",
        "media_change",
        "media_target_run",
        "media_signal",
        "media_audit",
        "media_source_ref",
        "media_source_anchor",
        "media_claim",
        "media_link_decision",
        "media_link_part",
        "current_media_link",
        "unlisted_comparison",
        "unlisted_candidate",
        "unlisted_review",
    ] {
        let exists = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?",
                [table.into()],
            ))
            .await?
            .is_some();
        if exists && count(db, table).await? != count(&copy, table).await? {
            return Err(DbErr::Custom("Backup row counts differ".into()));
        }
    }
    copy.close().await
}

pub async fn backup(db: &DatabaseConnection) -> Result<Option<PathBuf>, DbErr> {
    let file: String = db
        .query_one_raw(sql(
            "SELECT file FROM pragma_database_list WHERE name='main'",
        ))
        .await?
        .ok_or_else(|| DbErr::Custom("Cannot locate main database".into()))?
        .try_get_by_index(0)?;
    if file.is_empty()
        || db
            .query_one_raw(sql(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            ))
            .await?
            .is_none()
    {
        return Ok(None);
    }
    let path = PathBuf::from(format!(
        "{file}.pre-identity-v{LATEST}-{}.sqlite",
        uuid::Uuid::new_v4()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&path)
        .map_err(|_| DbErr::Custom("Could not create pre-migration backup".into()))?;
    let result = async {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "VACUUM main INTO ?",
            [path.to_string_lossy().as_ref().into()],
        ))
        .await?;
        verify(db, &path).await
    }
    .await;
    if let Err(err) = result {
        // Only remove the unverified file created by this invocation.
        let _ = std::fs::remove_file(&path);
        return Err(err);
    }
    Ok(Some(path))
}

pub async fn finish(tx: &DatabaseTransaction) -> Result<(), DbErr> {
    check_integrity(tx).await?;
    tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO identity_migration(version) VALUES(?)",
        [LATEST.into()],
    ))
    .await?;
    Ok(())
}
