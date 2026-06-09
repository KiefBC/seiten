use ::entity::{prelude::*, series};
use sea_orm::*;
use uuid::Uuid;

use crate::AniDBSeriesData;

/// Encapsulates all database queries and mutations for the Series table.
#[derive(Debug, Clone)]
pub struct SeriesStore {
    db: DatabaseConnection,
}

impl SeriesStore {
    /// Create a new SeriesStore with the given database connection.
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Find a series by its slug.
    pub async fn find_by_slug(&self, slug: &str) -> Result<Option<series::Model>, DbErr> {
        Series::find()
            .filter(series::Column::Slug.eq(slug))
            .one(&self.db)
            .await
    }

    /// Find a series by its UUID.
    pub async fn find_by_id(&self, id: Uuid) -> Result<Option<series::Model>, DbErr> {
        Series::find_by_id(id).one(&self.db).await
    }

    /// Find an existing series by slug, or create a new one if it doesn't exist.
    pub async fn find_or_create(
        &self,
        slug: &str,
        title: &str,
        anidb_id: Option<i32>,
    ) -> Result<series::Model, DbErr> {
        if slug.trim().is_empty() || title.trim().is_empty() {
            return Err(DbErr::Custom("slug and title cannot be empty".to_string()));
        }

        if let Some(existing) = self.find_by_slug(slug).await? {
            return Ok(existing);
        }

        series::ActiveModel {
            id: Set(Uuid::new_v4()),
            title: Set(title.to_string()),
            slug: Set(slug.to_string()),
            last_fetched: Set(Some(chrono::Local::now())),
            anidb_id: Set(anidb_id),
            anime_type: Set(None),
            episode_count: Set(None),
            start_date: Set(None),
            end_date: Set(None),
            title_ja: Set(None),
            description: Set(None),
            official_url: Set(None),
        }
        .insert(&self.db)
        .await
    }

    /// Enrich a series with metadata from AniDB.
    /// Updates anime_type, episode_count, dates, Japanese title, description, and URL.
    pub async fn enrich_with_anidb(
        &self,
        id: Uuid,
        data: &AniDBSeriesData,
    ) -> Result<series::Model, DbErr> {
        let existing = Series::find_by_id(id)
            .one(&self.db)
            .await?
            .ok_or_else(|| DbErr::RecordNotFound(format!("Series not found: {}", id)))?;

        let mut active_model: series::ActiveModel = existing.into();

        active_model.anidb_id = Set(Some(data.id));
        active_model.anime_type = Set(Some(data.anime_type.clone()));
        active_model.episode_count = Set(data.episode_count);
        active_model.start_date = Set(data.start_date);
        active_model.end_date = Set(data.end_date);
        active_model.title_ja = Set(data.title_ja.clone());
        active_model.description = Set(data.description.clone());
        active_model.official_url = Set(data.url.clone());
        active_model.last_fetched = Set(Some(chrono::Local::now()));

        active_model.update(&self.db).await
    }
}
