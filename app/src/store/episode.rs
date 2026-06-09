use ::entity::{prelude::*, episode};
use sea_orm::*;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::AniDBEpisodeData;

/// Encapsulates all database queries and mutations for the Episodes table.
#[derive(Debug, Clone)]
pub struct EpisodeStore {
    db: DatabaseConnection,
}

impl EpisodeStore {
    /// Create a new EpisodeStore with the given database connection.
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Find all episodes for a given series, ordered by episode number.
    pub async fn find_by_series(&self, show_id: Uuid) -> Result<Vec<episode::Model>, DbErr> {
        Episode::find()
            .filter(episode::Column::ShowId.eq(show_id))
            .order_by_asc(episode::Column::EpisodeNum)
            .all(&self.db)
            .await
    }

    /// Insert multiple episodes in one statement, skipping any (show_id, episode_num)
    /// that already exists. Returns (created, skipped) counts.
    pub async fn create_many(&self, models: Vec<episode::ActiveModel>) -> Result<(u64, u64), DbErr> {
        if models.is_empty() {
            return Ok((0, 0));
        }

        let show_ids: HashSet<Uuid> = models
            .iter()
            .filter_map(|m| match &m.show_id {
                Set(id) => Some(*id),
                _ => None,
            })
            .collect();

        let existing_keys: HashSet<(Uuid, i32)> = Episode::find()
            .filter(episode::Column::ShowId.is_in(show_ids))
            .all(&self.db)
            .await?
            .into_iter()
            .map(|ep| (ep.show_id, ep.episode_num))
            .collect();

        let total = models.len();
        let new_episodes: Vec<episode::ActiveModel> = models
            .into_iter()
            .filter(|m| match (&m.show_id, &m.episode_num) {
                (Set(id), Set(num)) => !existing_keys.contains(&(*id, *num)),
                _ => false,
            })
            .collect();

        let created = new_episodes.len() as u64;
        let skipped = (total - new_episodes.len()) as u64;

        if !new_episodes.is_empty() {
            Episode::insert_many(new_episodes).exec(&self.db).await?;
        }

        Ok((created, skipped))
    }

    /// Enrich episodes with metadata from AniDB, matching on episode number.
    /// Returns (updated, unmatched) counts.
    pub async fn enrich_with_anidb(
        &self,
        show_id: Uuid,
        anidb_episodes: &[AniDBEpisodeData],
    ) -> Result<(u64, u64), DbErr> {
        let anidb_map: HashMap<i32, &AniDBEpisodeData> =
            anidb_episodes.iter().map(|ep| (ep.epno, ep)).collect();

        let episodes = self.find_by_series(show_id).await?;

        let mut updated_count = 0u64;
        let mut unmatched_count = 0u64;

        for ep in episodes {
            if let Some(anidb_ep) = anidb_map.get(&ep.episode_num) {
                let mut active_model: episode::ActiveModel = ep.into();

                active_model.anidb_id = Set(Some(anidb_ep.id));
                active_model.title_ja = Set(anidb_ep.title_ja.clone());
                active_model.airdate = Set(anidb_ep.airdate);
                active_model.length = Set(anidb_ep.length);
                active_model.summary = Set(anidb_ep.summary.clone());
                active_model.crunchyroll_id = Set(anidb_ep.crunchyroll_id.clone());

                active_model.update(&self.db).await?;
                updated_count += 1;
            } else {
                unmatched_count += 1;
            }
        }

        Ok((updated_count, unmatched_count))
    }
}
