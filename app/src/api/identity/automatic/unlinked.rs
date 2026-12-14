//! An episode can have a plausible provider position without a filler guide.
//! These hints never assign an absolute number, label or story identity.
use super::{audit::Reviewed, Catalog, EpisodeRef};
use crate::api::{anidb::normalize_title, discovery::Metadata, plex::Item, resolver::counts};
use entity::{anidb_title, plex_show};
use sea_orm::{ColumnTrait, ConnectionTrait, DbErr, EntityTrait, QueryFilter};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(in crate::api) struct Hints {
    pub tv: i32,
    pub positions: HashMap<(i32, i32), EpisodeRef>,
}

impl Catalog {
    pub(super) fn discovery_tv(&self, show: &plex_show::Model) -> Option<i32> {
        let ids = Metadata::read(show.discovery.as_deref()).ids;
        let mut tvs = self.spans.iter().filter(|(_, ranges)| {
            ranges
                .iter()
                .any(|r| r.provider == "anilist" && ids.contains(&(r.entry as u32)))
        });
        let tv = *tvs.next()?.0;
        tvs.next().is_none().then_some(tv)
    }

    pub(in crate::api) async fn unlinked(
        &self,
        db: &impl ConnectionTrait,
        shows: &[plex_show::Model],
    ) -> Result<HashMap<String, Hints>, DbErr> {
        let mut hints = HashMap::new();
        let names: HashSet<_> = shows
            .iter()
            .filter(|s| s.slug.is_none() && !s.pinned)
            .map(|s| normalize_title(&s.title))
            .filter(|n| !n.is_empty())
            .collect();
        if names.is_empty() {
            return Ok(hints);
        }
        let reviewed = Reviewed::load(db).await?;
        let mut title_ids = HashMap::<String, HashSet<i32>>::new();
        for chunk in names.into_iter().collect::<Vec<_>>().chunks(500) {
            for t in anidb_title::Entity::find()
                .filter(anidb_title::Column::NormalizedTitle.is_in(chunk.iter().cloned()))
                .filter(anidb_title::Column::TitleType.ne(3))
                .all(db)
                .await?
            {
                title_ids
                    .entry(t.normalized_title)
                    .or_default()
                    .insert(t.anime_id);
            }
        }
        // An unlinked copy must not compete with a linked edition for
        // the same series. Its order cannot be verified independently.
        let mut linked = HashSet::new();
        let query = "SELECT DISTINCT g.anidb_id FROM series g JOIN plex_shows p ON p.slug=g.slug
                   WHERE g.anidb_id IS NOT NULL";
        for row in db
            .query_all_raw(super::super::store::sql(query, []))
            .await?
        {
            if let Some(tv) = self.series.get(&row.try_get_by_index::<i32>(0)?) {
                linked.insert(*tv);
            }
        }
        let mut claims = HashMap::new();
        for show in shows.iter().filter(|s| s.slug.is_none() && !s.pinned) {
            let Some(ids) = title_ids.get(&normalize_title(&show.title)) else {
                continue;
            };
            let Some(tv) = self.discovery_tv(show) else {
                continue;
            };
            if linked.contains(&tv)
                || ids.len() != 1
                || !ids.iter().any(|id| self.series.get(id) == Some(&tv))
            {
                continue;
            }
            let items: Vec<Item> = serde_json::from_str(&show.episodes)
                .map_err(|_| DbErr::Custom("Invalid saved inventory".into()))?;
            let keys = counts(items.iter().map(|i| &i.rating_key));
            let positions = counts(items.iter().map(|i| (i.parent_index, i.index)));
            let mut result = Hints {
                tv,
                ..Default::default()
            };
            for i in &items {
                let (Some(s), Some(n)) = (i.parent_index, i.index) else {
                    continue;
                };
                if s <= 0
                    || n <= 0
                    || keys[&i.rating_key] != 1
                    || i.rating_key.is_empty()
                    || positions[&(Some(s), Some(n))] != 1
                {
                    continue;
                }
                let Ok(Some((entry, number))) = self.lookup(tv, s, n, "anidb") else {
                    continue;
                };
                if self.series.get(&entry) != Some(&tv) || entry <= 0 || number <= 0 {
                    continue;
                }
                *claims.entry((entry, number)).or_insert(0usize) += 1;
                if reviewed.contains("tvdb", tv, format!("aired/{s}/{n}"))
                    || reviewed.contains("anidb", entry, format!("absolute/none/{number}"))
                {
                    continue;
                }
                result.positions.insert((s, n), (entry, number));
            }
            hints.insert(show.rating_key.clone(), result);
        }
        for h in hints.values_mut() {
            h.positions.retain(|_, p| claims[p] == 1);
        }
        Ok(hints)
    }
}
