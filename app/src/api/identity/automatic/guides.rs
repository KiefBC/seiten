//! Identify the primary AniDB entry for a saved guide with an ambiguous title.
//! A candidate only supplies evidence for an explicit series-level decision.
use super::{audit::Reviewed, Catalog};
use crate::api::{anidb::normalize_title, discovery::Metadata, plex::Item, resolver::counts};
use chrono::Datelike;
use entity::{anidb_title, episode, plex_show, series};
use sea_orm::{ColumnTrait, ConnectionTrait, DbErr, EntityTrait, QueryFilter};
use std::collections::HashMap;

impl Catalog {
    pub(in crate::api) async fn guide_links(
        &self,
        db: &impl ConnectionTrait,
        shows: &[plex_show::Model],
    ) -> Result<HashMap<String, (i32, i32)>, DbErr> {
        let mut links = HashMap::new();
        let uses = counts(shows.iter().filter_map(|p| p.slug.as_deref()));
        let guides = series::Entity::find().all(db).await?;
        let taken: std::collections::HashSet<_> =
            guides.iter().filter_map(|s| s.anidb_id).collect();
        let missing: HashMap<_, _> = guides
            .iter()
            .filter(|s| s.anidb_id.is_none())
            .map(|s| (s.slug.as_str(), s))
            .collect();
        let mut reviewed = None;
        for p in shows.iter().filter(|p| !p.pinned) {
            let (Some(slug), Some(year)) = (p.slug.as_deref(), p.year) else {
                continue;
            };
            let Some(guide) = missing.get(slug) else {
                continue;
            };
            let title = normalize_title(&p.title);
            if uses[slug] != 1
                || title.is_empty()
                || normalize_title(&guide.title) != title
                || guide.start_date.is_some_and(|d| d.year() != year)
            {
                continue;
            }
            let Some(tv) = self.discovery_tv(p) else {
                continue;
            };
            // A special or a later season can have the same name and TVDB ID.
            // Require a unique regular premiere in both numbered feeds.
            let (Ok(Some((aid, 1))), Ok(Some((list, 1)))) = (
                self.lookup(tv, 1, 1, "anidb"),
                self.lookup(tv, 1, 1, "anilist"),
            ) else {
                continue;
            };
            if aid <= 0
                || list <= 0
                || self.series.get(&aid) != Some(&tv)
                || taken.contains(&aid)
                || !Metadata::read(p.discovery.as_deref())
                    .ids
                    .contains(&(list as u32))
            {
                continue;
            }
            let named = anidb_title::Entity::find()
                .filter(anidb_title::Column::AnimeId.eq(aid))
                .filter(anidb_title::Column::NormalizedTitle.eq(title))
                .filter(anidb_title::Column::TitleType.ne(3))
                .one(db)
                .await?;
            if named.is_none() {
                continue;
            }
            let query = "SELECT 1 FROM source_entry WHERE provider='animefillerlist'
                AND external_key=? AND anidb_series_id IS NULL AND (title='' OR title=?)";
            if db
                .query_one_raw(super::super::store::sql(
                    query,
                    [slug.into(), guide.title.as_str().into()],
                ))
                .await?
                .is_none()
            {
                continue;
            }
            let held = match &reviewed {
                Some(held) => held,
                None => reviewed.insert(Reviewed::load(db).await?),
            };
            if held.contains("tvdb", tv, "aired/1/1".into())
                || held.contains("anidb", aid, "absolute/none/1".into())
            {
                continue;
            }
            let rows = episode::Entity::find()
                .filter(episode::Column::ShowId.eq(guide.id))
                .all(db)
                .await?;
            let items: Vec<Item> = serde_json::from_str(&p.episodes)
                .map_err(|_| DbErr::Custom("Unreadable saved inventory".into()))?;
            if self.corroborates(&items, &rows, year, tv, aid, held) {
                links.insert(p.rating_key.clone(), (aid, tv));
            }
        }
        let claims = counts(links.values().map(|v| v.0));
        links.retain(|_, v| claims[&v.0] == 1);
        Ok(links)
    }

    fn corroborates(
        &self,
        items: &[Item],
        rows: &[episode::Model],
        year: i32,
        tv: i32,
        aid: i32,
        held: &Reviewed,
    ) -> bool {
        let guide: HashMap<_, _> = rows.iter().map(|e| (e.episode_num, e)).collect();
        if guide.len() != rows.len() {
            return false;
        }
        let dates = counts(items.iter().filter_map(|i| i.originally_available_at));
        let guide_dates = counts(rows.iter().filter_map(|e| e.airdate));
        let keys = counts(items.iter().map(|i| &i.rating_key));
        let positions = counts(
            items
                .iter()
                .filter(|i| i.parent_index == Some(1))
                .filter_map(|i| i.index),
        );
        let mut premiere = false;
        let mut matches = 0;
        for i in items.iter().filter(|i| i.parent_index == Some(1)) {
            let (Some(n), Some(day)) = (i.index, i.originally_available_at) else {
                continue;
            };
            if n <= 0 || positions[&n] != 1 || i.rating_key.is_empty() || keys[&i.rating_key] != 1 {
                continue;
            }
            let Some(ep) = guide.get(&n) else { continue };
            let Some(date) = ep.airdate else { continue };
            if (day - date).num_days().abs() > 1
                || dates[&day] != 1
                || guide_dates[&date] != 1
                || (day != date && guide_dates.contains_key(&day))
            {
                continue;
            }
            if n == 1 && day.year() == year && date.year() == year {
                premiere = true;
            }
            let name = normalize_title(&i.title);
            if name.is_empty() || name != normalize_title(ep.title.as_deref().unwrap_or_default()) {
                continue;
            }
            if self.lookup(tv, 1, n, "anidb") != Ok(Some((aid, n)))
                || held.contains("tvdb", tv, format!("aired/1/{n}"))
                || held.contains("anidb", aid, format!("absolute/none/{n}"))
            {
                return false;
            }
            matches += 1;
        }
        premiere && matches >= 3
    }
}
