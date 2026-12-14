//! Offline review of already classified primary-guide matches. No remote
//! provider links are asserted, and the browser cannot submit an import.
use super::{invalid, persist, plan_for, Item};
use crate::{AppState, EpisodeReview};
use entity::plex_show;
use sea_orm::{ColumnTrait, DbErr, EntityTrait, QueryFilter, TransactionTrait};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub(super) const PREFIX: &str = "local-v1:";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LocalReview {
    pub show: String,
    pub year: i32,
    pub guide: String,
    pub review: EpisodeReview,
}

/// Export a snapshot with None, or apply only a checked subset of that
/// snapshot. Validate every field before publishing any of the decisions.
pub async fn review_local(
    state: &AppState,
    checked: Option<&[LocalReview]>,
) -> Result<Vec<LocalReview>, DbErr> {
    let _guard = state
        .writer
        .try_lock()
        .map_err(|_| DbErr::Custom("Library is busy".into()))?;
    let tx = state.db.begin().await?;
    let mut requested = HashMap::new();
    if let Some(entries) = checked {
        if entries.is_empty() {
            return Err(invalid());
        }
        for entry in entries {
            if requested.insert(&entry.review.token, entry).is_some() {
                return Err(invalid());
            }
        }
    }
    let mut groups = vec![];
    let mut result = vec![];
    for show in plex_show::Entity::find()
        .filter(plex_show::Column::Slug.is_not_null())
        .all(&tx)
        .await?
    {
        let (Some(year), Some(guide)) = (show.year, &show.slug) else {
            continue;
        };
        if checked.is_some()
            && !requested
                .values()
                .any(|e| e.show == show.title && e.year == year && e.guide == *guide)
        {
            continue;
        }
        let items: Vec<Item> = serde_json::from_str(&show.episodes).map_err(|_| invalid())?;
        let mut chosen = vec![];
        for p in plan_for(&tx, &show, &items, None, true).await? {
            let mut row = LocalReview {
                show: show.title.clone(),
                year,
                guide: guide.clone(),
                review: p.review.clone(),
            };
            if checked.is_some() {
                let Some(expected) = requested.remove(&p.review.token) else {
                    continue;
                };
                // Replaying an untouched export must never grant approval.
                row.review.approved = true;
                if expected != &row {
                    return Err(invalid());
                }
                chosen.push(p);
            }
            result.push(row);
        }
        if !chosen.is_empty() {
            groups.push((show, chosen));
        }
    }
    if !requested.is_empty() {
        return Err(invalid());
    }
    for (show, chosen) in groups {
        persist(&tx, &show, chosen, true, None).await?;
    }
    tx.commit().await?;
    Ok(result)
}
