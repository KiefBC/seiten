//! Direct Plex IDs and separately reviewed filename matches. These never supply an
//! anime-provider position, an absolute number or a classification.
use super::{store::sql, write_show, Item};
use chrono::NaiveDate;
use entity::plex_show;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbErr, EntityTrait, FromQueryResult};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

struct Evidence {
    tvdb: String,
    tmdb: Option<String>,
    season: i32,
    number: i32,
    title: String,
    date: Option<NaiveDate>,
}

#[derive(Default)]
pub(in crate::api) struct Snapshot {
    items: HashMap<(String, String), Evidence>,
    claims: HashMap<String, usize>,
}

#[derive(FromQueryResult)]
struct Source {
    show_key: String,
    source_key: String,
    source_id: String,
    entry_id: String,
    season: i32,
    number: i32,
    title: String,
    airdate: Option<NaiveDate>,
    tvdb: Option<String>,
    tmdb: Option<String>,
    active: Option<bool>,
    bound_season: Option<i32>,
    bound_number: Option<i32>,
    fresh: bool,
}

impl Snapshot {
    pub(in crate::api) fn observe(&mut self, show: &str, items: &[Item]) {
        for item in items {
            let mut tvdb = item.reviewed_tvdb.map(|id| id.to_string());
            if let Some(id) = &tvdb {
                *self.claims.entry(format!("tvdb://{id}")).or_default() += 1;
            }
            let mut tmdb = None;
            let mut valid = true;
            for guid in &item.guids {
                let Some((provider, id)) = guid.id.split_once("://") else {
                    continue;
                };
                let dest = match provider {
                    "tvdb" => &mut tvdb,
                    "tmdb" => &mut tmdb,
                    _ => continue,
                };
                if id.starts_with('0')
                    || id.is_empty()
                    || id.len() > 20
                    || !id.bytes().all(|c| c.is_ascii_digit())
                {
                    valid = false;
                    continue;
                }
                *self.claims.entry(guid.id.clone()).or_default() += 1;
                if dest.replace(id.to_owned()).is_some() {
                    valid = false;
                }
            }
            let (Some(tvdb), Some(season), Some(number), date) = (
                tvdb,
                item.parent_index,
                item.index,
                item.originally_available_at,
            ) else {
                continue;
            };
            if valid
                && (date.is_some() || item.reviewed_tvdb.is_some())
                && season >= 0
                && number > 0
                && !item.title.trim().is_empty()
                && !item.rating_key.is_empty()
            {
                self.items.insert(
                    (show.to_owned(), item.rating_key.clone()),
                    Evidence {
                        tvdb,
                        tmdb,
                        season,
                        number,
                        date,
                        title: item.title.clone(),
                    },
                );
            }
        }
    }

    /// Check an individual show's live export against the same uniqueness
    /// rules as sync, including a second episode claiming a previously unique ID.
    pub(super) fn matches(&self, key: &str, tvdb: &str, tmdb: Option<&str>) -> bool {
        self.items
            .get(&(String::new(), key.to_owned()))
            .is_some_and(|e| {
                e.tvdb == tvdb
                    && e.tmdb.as_deref() == tmdb
                    && self.claims.get(&format!("tvdb://{tvdb}")) == Some(&1)
                    && tmdb.is_none_or(|id| self.claims.get(&format!("tmdb://{id}")) == Some(&1))
            })
    }

    // Called only after the full inventory has been validated and published,
    // inside the same writer transaction. Count collisions across all shows.
    pub(in crate::api) async fn apply(&self, tx: &DatabaseTransaction) -> Result<(), DbErr> {
        let query =
            "SELECT e.external_key AS show_key,s.source_key,s.id AS source_id,e.id AS entry_id,
            CAST(p.season_key AS INTEGER) AS season,p.number,s.title,s.airdate,
            b.tvdb,b.tmdb,b.active,b.season AS bound_season,b.number AS bound_number,
            (b.tvdb IS NULL AND i.last_confirmed_id IS NULL) AS fresh
            FROM plex_shows h JOIN source_entry e ON e.provider='plex' AND e.instance=h.machine
              AND e.library=h.section AND e.external_key=h.rating_key
            JOIN source_episode s ON s.entry_id=e.id AND s.available=1
            JOIN episode_position p ON p.source_episode_id=s.id AND p.ordering='plex'
            JOIN current_identity i ON i.source_episode_id=s.id
            JOIN identity_decision d ON d.id=i.decision_id
            LEFT JOIN episode_binding b ON b.source_episode_id=s.id
            WHERE d.origin='import' AND (b.tvdb IS NOT NULL OR (d.state='candidate' AND (
                (p.kind='regular' AND d.reason IN ('insufficient_evidence','missing_date')) OR
                (p.kind='special' AND p.season_key='0' AND d.reason='special'))))";
        let shows: HashMap<_, _> = plex_show::Entity::find()
            .all(tx)
            .await?
            .into_iter()
            .map(|s| (s.rating_key.clone(), s))
            .collect();
        let mut changed = HashSet::new();
        let mut series = HashMap::<String, String>::new();
        for row in tx.query_all_raw(sql(query, [])).await? {
            let s = Source::from_query_result(&row, "")?;
            let show = &shows[&s.show_key];
            let observed = self.items.get(&(s.show_key, s.source_key)).filter(|e| {
                e.season == s.season
                    && e.number == s.number
                    && e.title == s.title
                    && e.date == s.airdate
                    && (e.date.is_some()
                        || (super::file_titles::edition(&show.title, show.year)
                            && show.slug.is_none()
                            && !show.pinned))
                    && self.claims.get(&format!("tvdb://{}", e.tvdb)) == Some(&1)
                    && e.tmdb
                        .as_ref()
                        .is_none_or(|id| self.claims.get(&format!("tmdb://{id}")) == Some(&1))
            });
            if let Some(active) = s.active {
                let matches = observed.filter(|e| {
                    s.tvdb.as_ref() == Some(&e.tvdb)
                        && s.bound_season == Some(e.season)
                        && s.bound_number == Some(e.number)
                        && s.tmdb
                            .as_ref()
                            .zip(e.tmdb.as_ref())
                            .is_none_or(|(a, b)| a == b)
                });
                let additional = matches
                    .and_then(|e| e.tmdb.clone())
                    .filter(|_| s.tmdb.is_none());
                if active != matches.is_some() || additional.is_some() {
                    let n=tx.execute_raw(sql("UPDATE episode_binding SET active=?,tmdb=coalesce(tmdb,?)
                        WHERE source_episode_id=? AND NOT EXISTS (SELECT 1 FROM episode_binding WHERE tmdb=?)",
                        [matches.is_some().into(),additional.clone().into(),s.source_id.as_str().into(),additional.into()])).await?;
                    if n.rows_affected() == 0 {
                        tx.execute_raw(sql(
                            "UPDATE episode_binding SET active=0 WHERE source_episode_id=?",
                            [s.source_id.into()],
                        ))
                        .await?;
                    }
                    changed.insert(&show.rating_key);
                }
                continue;
            }
            let Some(e) = observed.filter(|_| s.fresh) else {
                continue;
            };
            if tx
                .query_one_raw(sql(
                    "SELECT 1 FROM episode_binding WHERE tvdb=? OR tmdb=?",
                    [e.tvdb.as_str().into(), e.tmdb.clone().into()],
                ))
                .await?
                .is_some()
            {
                continue;
            }
            let series_id = if let Some(id) = series.get(&s.entry_id) {
                id.clone()
            } else {
                let row=tx.query_one_raw(sql("INSERT INTO story_series(id,title,edition_year,origin_entry_id)
                    VALUES(?,?,?,?) ON CONFLICT(origin_entry_id) DO UPDATE SET title=excluded.title RETURNING id",
                    [Uuid::new_v4().to_string().into(),show.title.as_str().into(),show.year.into(),s.entry_id.as_str().into()])).await?.ok_or_else(||DbErr::Custom("Missing story series".into()))?;
                let id: String = row.try_get_by_index(0)?;
                series.insert(s.entry_id, id.clone());
                id
            };
            let story = Uuid::new_v4().to_string();
            tx.execute_raw(sql(
                "INSERT INTO story_episode(id,story_series_id) VALUES(?,?)",
                [story.as_str().into(), series_id.into()],
            ))
            .await?;
            tx.execute_raw(sql("INSERT INTO episode_binding(source_episode_id,story_episode_id,tvdb,tmdb,season,number,active)
                VALUES(?,?,?,?,?,?,1)",[s.source_id.into(),story.into(),e.tvdb.as_str().into(),e.tmdb.clone().into(),e.season.into(),e.number.into()])).await?;
            changed.insert(&show.rating_key);
        }
        for key in changed {
            write_show(tx, &shows[key]).await?;
        }
        Ok(())
    }
}

pub(in crate::api) async fn active(
    db: &impl ConnectionTrait,
    show: &plex_show::Model,
    confirmed_only: bool,
) -> Result<HashMap<(String, i32, i32), String>, DbErr> {
    let mut result = HashMap::new();
    let query="SELECT s.source_key,b.season,b.number,b.story_episode_id FROM source_entry e
        JOIN source_episode s ON s.entry_id=e.id JOIN episode_binding b ON b.source_episode_id=s.id
        JOIN current_identity i ON i.source_episode_id=s.id JOIN identity_decision d ON d.id=i.decision_id
        LEFT JOIN identity_decision last ON last.id=i.last_confirmed_id
        LEFT JOIN decision_part p ON p.decision_id=i.last_confirmed_id AND p.sequence=1
        WHERE e.provider='plex' AND e.instance=? AND e.library=? AND e.external_key=? AND b.active=1
        AND (p.story_episode_id IS NULL OR p.story_episode_id=b.story_episode_id
            OR last.reason IN ('episode_review','season_guide'))
        AND (?=0 OR (s.available=1 AND d.state='confirmed' AND d.reason='plex_episode_guid'))";
    for row in db
        .query_all_raw(sql(
            query,
            [
                show.machine.as_str().into(),
                show.section.as_str().into(),
                show.rating_key.as_str().into(),
                confirmed_only.into(),
            ],
        ))
        .await?
    {
        result.insert(
            (
                row.try_get_by_index(0)?,
                row.try_get_by_index(1)?,
                row.try_get_by_index(2)?,
            ),
            row.try_get_by_index(3)?,
        );
    }
    Ok(result)
}
