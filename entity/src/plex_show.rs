use sea_orm::entity::prelude::*;

// A complete Plex scan replaces these snapshots atomically. Episode numbering
// belongs to the Plex show, independent of the shared, absolute-numbered guide.
#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "plex_shows")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub rating_key: String,
    pub machine: String,
    pub section: String,
    pub title: String,
    pub year: Option<i32>,
    pub poster: Option<String>,
    pub slug: Option<String>,
    pub pinned: bool,
    pub episodes: String,
    // Nullable for snapshots imported before library tags were introduced.
    pub discovery: Option<String>,
    pub synced_at: DateTimeLocal,
}

impl ActiveModelBehavior for ActiveModel {}
