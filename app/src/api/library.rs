use std::collections::{HashMap, HashSet};

use chrono::Local;
use entity::{episode, plex_show, series};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set, TransactionTrait,
};

use super::{
    anidb, animefillerlist as afl, discovery,
    identity::seasons,
    matching::{self, Catalog},
    plex::{Item, Plex},
    Error, Result,
};
use crate::{AppState, Episode, Job, Library, Summary};

const REMOVED: Error = Error("Series changed or no longer available. Refresh the library.");
const BUSY: Error = Error("Another library operation is in progress. Try again when it finishes.");

fn inventory(row: &plex_show::Model) -> Result<Vec<Item>> {
    serde_json::from_str(&row.episodes)
        .map_err(|_| Error("The saved Plex inventory is unreadable. Sync Plex again."))
}

fn eligible(episode: &Episode) -> bool {
    episode.kind.collection_eligible(episode.season)
}

fn eligible_count(episodes: &[Episode]) -> usize {
    episodes.iter().filter(|e| eligible(e)).count()
}

pub async fn library(state: &AppState) -> Result<Library> {
    let tx = state.db.begin().await?;
    let shows = plex_show::Entity::find().all(&tx).await?;
    let mut links = seasons::load(&tx).await?;
    let mut suggestions = match super::identity::automatic::active() {
        Some(catalog) => catalog.guide_links(&tx, &shows).await?,
        None => HashMap::new(),
    };
    let guides = series::Entity::find().all(&tx).await?;
    let rows = episode::Entity::find().all(&tx).await?;
    tx.commit().await?;
    let mut episodes = HashMap::<_, Vec<Episode>>::new();
    for row in rows {
        episodes
            .entry(row.show_id)
            .or_default()
            .push(matching::guide_episode(&row));
    }
    let mut saved = HashMap::new();
    let mut summaries = vec![];
    // Guide IDs are slugs. The Plex poster route only accepts a real show key.
    let mut posters = HashMap::new();
    for show in &shows {
        if let (Some(slug), Some(_)) = (&show.slug, &show.poster) {
            posters.insert(slug.clone(), format!("/posters/{}", show.rating_key));
        }
    }
    let mut aids = HashMap::new();
    for guide in guides {
        aids.insert(guide.slug.clone(), guide.anidb_id);
        let list = episodes.remove(&guide.id).unwrap_or_default();
        summaries.push(Summary {
            anidb_link: None,
            episode_order: None,
            reviews: vec![],
            season_guides: vec![],
            suggestion: None,
            id: format!("guide:{}", guide.slug),
            title: guide.title,
            year: guide.start_date.map(|d| chrono::Datelike::year(&d)),
            poster: posters.remove(&guide.slug),
            guide_art: guide.poster_url,
            slug: Some(guide.slug.clone()),
            total: list.len(),
            eligible: eligible_count(&list),
            pending_labels: 0,
            manual_labels: 0,
            unknown_labels: 0,
            plex: false,
            tags: Vec::new(),
        });
        saved.insert(guide.slug, list);
    }
    let synced = shows
        .first()
        .map(|s| s.synced_at.format("%b %-d, %H:%M").to_string());
    for row in shows {
        let items = inventory(&row)?;
        let routes = links.remove(&row.rating_key).unwrap_or_default();
        let primary = row
            .slug
            .as_ref()
            .and_then(|s| saved.get(s))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let classified = routes.classify(&items, primary);
        let count = eligible_count(&classified);
        let suggestion = seasons::suggestion(
            &row,
            &items,
            row.slug
                .as_ref()
                .and_then(|k| aids.get(k).copied().flatten()),
        )
        .filter(|(s, _)| !routes.guides.iter().any(|g| g.season == *s));
        summaries.push(Summary {
            anidb_link: suggestions.remove(&row.rating_key),
            episode_order: routes.episode_order(),
            reviews: routes.reviews,
            season_guides: routes.guides,
            suggestion,
            poster: row.poster.map(|_| format!("/posters/{}", row.rating_key)),
            id: row.rating_key,
            title: row.title,
            year: row.year,
            guide_art: None,
            slug: row.slug,
            total: items.len(),
            eligible: count,
            pending_labels: classified
                .iter()
                .filter_map(|e| e.label_review.as_ref())
                .filter(|r| r.pending())
                .count(),
            manual_labels: classified
                .iter()
                .filter_map(|e| e.label_review.as_ref())
                .filter(|r| r.manual.is_some() && !r.stale)
                .count(),
            unknown_labels: classified
                .iter()
                .filter(|e| {
                    e.season.is_some_and(|s| s > 0) && e.kind == crate::EpisodeType::Unknown
                })
                .count(),
            plex: true,
            tags: discovery::Metadata::read(row.discovery.as_deref()).display_tags(),
        });
    }
    summaries.sort_by_cached_key(|s| s.title.to_lowercase());
    Ok(Library {
        shows: summaries,
        configured: state.settings.plex_configured,
        synced,
        job: state.job.lock().await.clone(),
    })
}

async fn episodes(db: &impl sea_orm::ConnectionTrait, slug: Option<&str>) -> Result<Vec<Episode>> {
    let Some(slug) = slug else { return Ok(vec![]) };
    let guide = series::Entity::find()
        .filter(series::Column::Slug.eq(slug))
        .one(db)
        .await?
        .ok_or(REMOVED)?;
    Ok(episode::Entity::find()
        .filter(episode::Column::ShowId.eq(guide.id))
        .order_by_asc(episode::Column::EpisodeNum)
        .all(db)
        .await?
        .iter()
        .map(matching::guide_episode)
        .collect())
}

pub async fn detail(state: &AppState, id: &str) -> Result<Vec<Episode>> {
    if let Some(key) = id.strip_prefix("guide:") {
        return episodes(&state.db, Some(key)).await;
    }
    let tx = state.db.begin().await?;
    let row = plex_show::Entity::find_by_id(id)
        .one(&tx)
        .await?
        .ok_or(REMOVED)?;
    let guide = episodes(&tx, row.slug.as_deref()).await?;
    let links = seasons::for_show(&tx, id).await?;
    let items = inventory(&row)?;
    let mut episodes = links.classify(&items, &guide);
    let identified = super::identity::external::active(&tx, &row, true).await?;
    for (ep, item) in episodes.iter_mut().zip(items) {
        if let (Some(s), Some(n)) = (ep.season, ep.number) {
            ep.plex_identified = identified.contains_key(&(item.rating_key, s, n));
        }
    }
    if row.slug.is_none() {
        if let Some(catalog) = super::identity::automatic::active() {
            let shows = plex_show::Entity::find()
                .filter(plex_show::Column::Slug.is_null())
                .all(&tx)
                .await?;
            if let Some(hints) = catalog.unlinked(&tx, &shows).await?.get(id) {
                for ep in &mut episodes {
                    ep.anidb_hint = ep
                        .season
                        .zip(ep.number)
                        .and_then(|k| hints.positions.get(&k).copied());
                }
            }
        }
    }
    tx.commit().await?;
    Ok(episodes)
}

async fn refresh(state: &AppState, catalog: &Catalog, key: &str) -> Result<series::Model> {
    let guide = afl::download(state, key).await?;
    let id = catalog.aid(&guide.title);
    let show = {
        let _writer = state.writer.lock().await;
        afl::save(&state.db, key, guide, id).await?
    };
    if anidb::enrich(state, &show).await.is_err() {
        eprintln!("Optional AniDB metadata unavailable for {}", show.slug);
    }
    Ok(show)
}

async fn titles(state: &AppState) -> Result<Catalog> {
    let _ready = state.refresh.lock().await;
    Ok(anidb::catalog(&state.db).await?)
}

pub async fn import(state: &AppState, input: &str, show: Option<String>) -> Result<String> {
    let _guard = state.library_gate.try_lock().map_err(|_| BUSY)?;
    let key = afl::slug(input)?;
    let existing = match show {
        Some(id) => Some(
            plex_show::Entity::find_by_id(id)
                .one(&state.db)
                .await?
                .ok_or(REMOVED)?,
        ),
        None => None,
    };
    let cached = if existing.is_some() {
        series::Entity::find()
            .filter(series::Column::Slug.eq(key))
            .one(&state.db)
            .await?
    } else {
        None
    };
    let guide = match cached {
        Some(guide) => guide,
        None => refresh(state, &titles(state).await?, key).await?,
    };
    if let Some(row) = existing {
        let mut active: plex_show::ActiveModel = row.into();
        active.slug = Set(Some(key.into()));
        active.pinned = Set(true);
        let _writer = state.writer.lock().await;
        let tx = state.db.begin().await?;
        seasons::ensure_published(&tx, &guide).await?;
        let saved = active.update(&tx).await?;
        super::identity::write_show(&tx, &saved).await?;
        tx.commit().await?;
    }
    Ok(format!(
        "Saved {} with {} episodes.",
        guide.title,
        guide.episode_count.unwrap_or_default()
    ))
}

pub async fn start(state: AppState) -> Result<Job> {
    let permit = state
        .library_gate
        .clone()
        .try_lock_owned()
        .map_err(|_| BUSY)?;
    let plex = Plex::configured(&state.http)?;
    let job = begin_sync(&state).await;
    tokio::spawn(async move {
        let _permit = permit;
        run_sync(state, plex).await;
    });
    Ok(job)
}

pub(super) async fn begin_sync(state: &AppState) -> Job {
    let job = Job {
        running: true,
        error: false,
        message: "Connecting to Plex…".into(),
    };
    *state.job.lock().await = job.clone();
    job
}

// Both manual and webhook callers hold the library gate through publication.
pub(super) async fn run_sync(state: AppState, plex: Plex) -> bool {
    let status = state.job.clone();
    let result = tokio::spawn(async move { sync(&state, plex).await }).await;
    let job = match result {
        Ok(Ok(message)) => Job {
            message,
            ..Default::default()
        },
        Ok(Err(e)) => Job {
            message: e.0.into(),
            error: true,
            running: false,
        },
        Err(_) => Job {
            message: "Sync stopped unexpectedly. Try again.".into(),
            error: true,
            running: false,
        },
    };
    let success = !job.error;
    *status.lock().await = job;
    success
}

async fn sync(state: &AppState, plex: Plex) -> Result<String> {
    let machine = plex.machine().await?;
    let selected: Vec<_> = std::env::var("PLEX_LIBRARIES")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    let sections = plex.sections(&selected).await?;
    state.job.lock().await.message = "Looking up anime titles…".into();
    let mut catalog = titles(state).await?;
    let existing = series::Entity::find().all(&state.db).await?;
    let mut cached = HashMap::new();
    for show in existing {
        catalog.add_guide(&show.title, show.slug.clone());
        cached.insert(show.slug.clone(), show);
    }
    let directory = afl::directory(state).await;
    let offline = directory.is_err();
    for (title, slug) in directory.unwrap_or_default() {
        catalog.add_guide(&title, slug);
    }
    let old: HashMap<_, _> = plex_show::Entity::find()
        .filter(plex_show::Column::Machine.eq(&machine))
        .all(&state.db)
        .await?
        .into_iter()
        .map(|row| (row.rating_key.clone(), row))
        .collect();
    let linked = seasons::load(&state.db).await?;
    let mut pending = Vec::new();
    for section in &sections {
        let dedicated = !selected.is_empty() || section.title.to_lowercase().contains("anime");
        for show in plex.shows(section).await? {
            if show.title.trim().is_empty() {
                return Err(Error("Plex returned a show without a title."));
            }
            let prior = old.get(&show.rating_key).filter(|p| {
                p.section == section.key && p.title == show.title && p.year == show.year
            });
            let pinned = prior.is_some_and(|p| p.pinned);
            let slug = if pinned {
                prior.and_then(|p| p.slug.clone())
            } else {
                catalog
                    .resolve(&show.title, show.year)
                    .or_else(|| {
                        show.original_title
                            .as_deref()
                            .and_then(|s| catalog.resolve(s, show.year))
                    })
                    .or_else(|| prior.and_then(|p| p.slug.clone()))
            };
            // Plex may return only a subset of genres for a show in the library listing.
            let animation_library = section.title.eq_ignore_ascii_case("animation");
            let animated = animation_library
                || show
                    .genres
                    .iter()
                    .any(|g| g.tag.eq_ignore_ascii_case("animation"));
            let japanese = show
                .countries
                .iter()
                .any(|c| c.tag.eq_ignore_ascii_case("Japan"));
            if dedicated
                || (animated && japanese)
                || slug.is_some()
                || show
                    .genres
                    .iter()
                    .any(|g| g.tag.eq_ignore_ascii_case("anime"))
                || ((animation_library || (animated && show.countries.is_empty()))
                    && catalog.aid(&show.title).is_some())
                || (offline && prior.is_some())
            {
                pending.push((section.key.clone(), show, slug, pinned));
            }
        }
    }
    let total = pending.len();
    if total == 0 && offline {
        return Err(Error(
            "No anime found while AnimeFillerList was offline. Check PLEX_LIBRARIES.",
        ));
    }
    state.job.lock().await.message = "Matching series and fetching tags…".into();
    let mut metadata = discovery::sync_tags(
        state,
        &catalog,
        &pending
            .iter()
            .map(|(_, show, _, _)| show)
            .collect::<Vec<_>>(),
        &old,
    )
    .await;
    let mut rows = vec![];
    let mut tried = HashSet::new();
    let mut failures = 0;
    let mut identifiers = super::identity::external::Snapshot::default();
    let mut matched = 0;
    let now = Local::now();
    for (i, (section, show, mut slug, pinned)) in pending.into_iter().enumerate() {
        state.job.lock().await.message = format!("Syncing {} of {total} · {}", i + 1, show.title);
        let items = plex.episodes(&show.rating_key, &section).await?;
        identifiers.observe(&show.rating_key, &items);
        if let Some(key) = &slug {
            let fresh = cached
                .get(key)
                .and_then(|s| s.last_fetched)
                .is_some_and(|date| (now - date).num_hours() < 24);
            if !fresh && tried.insert(key.clone()) {
                match refresh(state, &catalog, key).await {
                    Ok(guide) => {
                        cached.insert(key.clone(), guide);
                    }
                    Err(e) => {
                        failures += 1;
                        eprintln!("Guide {key}: {}", e.0);
                    }
                }
            }
            // A failed download must not discard a usable offline link.
            if !cached.contains_key(key) && !pinned {
                slug = old
                    .get(&show.rating_key)
                    .filter(|p| {
                        p.title == show.title && p.year == show.year && p.section == section
                    })
                    .and_then(|p| p.slug.clone());
            }
            if let Some(guide) = slug.as_ref().and_then(|k| cached.get(k)) {
                // AniDB enrichment is optional. Only the explicit first
                // guide episode can stand in for a missing premiere date.
                let premiere = if !pinned && show.year.is_some() && guide.start_date.is_none() {
                    episode::Entity::find()
                        .filter(episode::Column::ShowId.eq(guide.id))
                        .filter(episode::Column::EpisodeNum.eq(1))
                        .one(&state.db)
                        .await?
                        .and_then(|e| e.airdate)
                } else {
                    guide.start_date
                };
                if !pinned
                    && show.year.zip(premiere).is_some_and(|(year, start)| {
                        year.abs_diff(chrono::Datelike::year(&start)) > 1
                    })
                {
                    slug = None;
                } else {
                    matched += 1;
                }
            } else if !pinned {
                slug = None;
            }
        }
        if let Some(routes) = linked.get(&show.rating_key).filter(|_| {
            old.get(&show.rating_key).is_some_and(|prior| {
                prior.title == show.title
                    && prior.year == show.year
                    && prior.section == section
                    && prior.slug == slug
            })
        }) {
            for link in &routes.guides {
                let key = &link.slug;
                if cached
                    .get(key)
                    .and_then(|s| s.last_fetched)
                    .is_some_and(|d| (now - d).num_hours() < 24)
                    || !tried.insert(key.clone())
                {
                    continue;
                }
                match refresh(state, &catalog, key).await {
                    Ok(guide) => {
                        cached.insert(key.clone(), guide);
                    }
                    Err(_) => failures += 1,
                }
            }
        }
        let info = metadata
            .remove(&show.rating_key)
            .ok_or(Error("Missing series metadata."))?;
        rows.push(plex_show::ActiveModel {
            discovery: Set(Some(
                serde_json::to_string(&info).map_err(|_| Error("Could not save tags."))?,
            )),
            rating_key: Set(show.rating_key),
            section: Set(section),
            machine: Set(machine.clone()),
            title: Set(show.title),
            year: Set(show.year),
            poster: Set(show.thumb),
            slug: Set(slug),
            pinned: Set(pinned),
            episodes: Set(
                serde_json::to_string(&items).map_err(|_| Error("Could not save episodes."))?
            ),
            synced_at: Set(now),
        });
    }
    let _writer = state.writer.lock().await;
    let tx = state.db.begin().await?;
    plex_show::Entity::delete_many().exec(&tx).await?;
    for chunk in rows.chunks(100) {
        plex_show::Entity::insert_many(chunk.to_vec())
            .exec(&tx)
            .await?;
    }
    super::identity::sync_library(&tx, &machine, &sections).await?;
    identifiers.apply(&tx).await?;
    let supplemental = super::identity::seasons::supplemental_count(&tx).await?;
    tx.commit().await?;
    let mut message = format!("Synced {total} series · {matched} matched to AnimeFillerList.");
    if supplemental > 0 {
        message.push_str(&format!(" {supplemental} more with supplemental guides."));
    }
    if total == 0 {
        message.push_str(" Check your Plex library selection.");
    }
    if offline {
        message.push_str(" AnimeFillerList directory unavailable. Used saved matches.");
    }
    if failures > 0 {
        message.push_str(&format!(" {failures} guides could not refresh."));
    }
    Ok(message)
}

pub async fn create_collection(state: &AppState, id: &str) -> Result<String> {
    let _guard = state.library_gate.try_lock().map_err(|_| BUSY)?;
    let row = plex_show::Entity::find_by_id(id)
        .one(&state.db)
        .await?
        .ok_or(REMOVED)?;
    let plex = Plex::configured(&state.http)?;
    if plex.machine().await? != row.machine {
        return Err(Error(
            "The Plex server has changed. Sync your library first.",
        ));
    }
    let items = inventory(&row)?;
    let live = plex.episodes(id, &row.section).await?;
    let identity = |e: &Item| {
        (
            e.rating_key.clone(),
            e.parent_index,
            e.index,
            e.originally_available_at,
            e.title.clone(),
        )
    };
    if !live.iter().map(identity).eq(items.iter().map(identity)) {
        return Err(Error(
            "The Plex episode list has changed. Sync your library first.",
        ));
    }
    let tx = state.db.begin().await?;
    let guide = episodes(&tx, row.slug.as_deref()).await?;
    let routes = seasons::for_show(&tx, id).await?;
    tx.commit().await?;
    if !routes.evidence_current(&live) {
        return Err(Error(
            "Plex episode identifiers changed. Sync your library first.",
        ));
    }
    let classified = routes.classify(&items, &guide);
    let keys: Vec<_> = items
        .iter()
        .zip(classified)
        .filter(|(_, e)| eligible(e))
        .map(|(i, _)| i.rating_key.as_str())
        .collect();
    plex.create_collection(&row.machine, &row.section, &row.title, &keys)
        .await
}

pub async fn season_guide(
    state: &AppState,
    id: &str,
    season: i32,
    input: Option<String>,
    first: i32,
) -> Result<String> {
    let _guard = state.library_gate.try_lock().map_err(|_| BUSY)?;
    let row = plex_show::Entity::find_by_id(id)
        .one(&state.db)
        .await?
        .ok_or(REMOVED)?;
    let Some(primary) = row.slug.as_deref() else {
        return Err(Error("Link the main guide first."));
    };
    if season <= 0 || first <= 0 {
        return Err(Error("Choose a regular season and positive guide number."));
    }
    let guide = if let Some(input) = input.as_deref() {
        let slug = afl::slug(input)?;
        if slug == primary {
            return Err(Error("Choose a different guide or remove the season link."));
        }
        if !inventory(&row)?
            .iter()
            .any(|item| item.parent_index == Some(season))
        {
            return Err(Error("This season is missing from the saved library."));
        }
        Some(
            match series::Entity::find()
                .filter(series::Column::Slug.eq(slug))
                .one(&state.db)
                .await?
            {
                Some(saved) => saved,
                None => refresh(state, &titles(state).await?, slug).await?,
            },
        )
    } else {
        None
    };
    let _writer = state.writer.lock().await;
    let tx = state.db.begin().await?;
    if let Some(g) = &guide {
        // A previously saved guide can predate its first identity publication.
        seasons::ensure_published(&tx, g).await?;
    }
    seasons::set(
        &tx,
        &row,
        season,
        guide.as_ref().map(|g| (g.slug.as_str(), first)),
    )
    .await
    .map_err(|_| Error("Could not link this season. Check the guide and its starting number."))?;
    let message = if guide.is_some() {
        let routes = seasons::load(&tx).await?.remove(id).unwrap_or_default();
        let confirmed = routes
            .classify(&inventory(&row)?, &[])
            .iter()
            .filter(|ep| ep.season == Some(season) && ep.absolute.is_some())
            .count();
        if confirmed == 0 {
            return Err(Error(
                "No episodes matched this guide and starting number. Kept the previous link.",
            ));
        }
        format!("Linked season {season} · {confirmed} confirmed episodes.")
    } else {
        format!("Removed season {season} link. The main guide applies again.")
    };
    tx.commit().await?;
    Ok(message)
}

pub async fn link_anidb(state: &AppState, id: &str, slug: &str, aid: i32) -> Result<String> {
    let _guard = state.library_gate.try_lock().map_err(|_| BUSY)?;
    const UNAVAILABLE: Error =
        Error("The series match is no longer available. Refresh the library to check again.");
    let catalog = super::identity::automatic::active().ok_or(UNAVAILABLE)?;
    let _writer = state.writer.lock().await;
    let tx = state.db.begin().await?;
    super::identity::confirm_guide_link(&tx, &catalog, id, slug, aid)
        .await
        .map_err(|_| UNAVAILABLE)?;
    tx.commit().await?;
    Ok(format!("Linked the guide to AniDB {aid}."))
}

pub async fn set_label(state: &AppState, id: &str, token: &str, choice: &str) -> Result<String> {
    let _guard = state.library_gate.try_lock().map_err(|_| BUSY)?;
    let _writer = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let show = plex_show::Entity::find_by_id(id)
        .one(&tx)
        .await?
        .ok_or(REMOVED)?;
    let items = inventory(&show)?;
    let guide = episodes(&tx, show.slug.as_deref()).await?;
    let routes = seasons::for_show(&tx, id).await?;
    let classified = routes.classify(&items, &guide);
    super::identity::labels::save(&tx, &routes, &items, &classified, token, choice).await?;
    tx.commit().await?;
    Ok(if choice == "Reset" {
        "Label reset. Automatic classification restored."
    } else {
        "Label saved. Existing Plex collections are unchanged."
    }
    .into())
}

pub async fn review_episodes(
    state: &AppState,
    id: &str,
    tokens: Vec<String>,
    approve: bool,
) -> Result<String> {
    let _guard = state.library_gate.try_lock().map_err(|_| BUSY)?;
    let _writer = state.writer.lock().await;
    let tx = state.db.begin().await?;
    let show = plex_show::Entity::find_by_id(id)
        .one(&tx)
        .await?
        .ok_or(REMOVED)?;
    super::identity::reviews::apply(&tx, &show, &tokens, approve)
        .await
        .map_err(|_| {
            Error("Could not save this review. Refresh the show to check the current matches.")
        })?;
    tx.commit().await?;
    Ok(match (approve, tokens.len()) {
        (false, _) => "Episode confirmation removed.".into(),
        (true, 1) => "Episode confirmed.".into(),
        (true, n) => format!("Confirmed {n} episodes."),
    })
}

#[test]
fn collection_includes_mixed_and_excludes_specials_regardless_of_label() {
    use crate::EpisodeType;
    let mut episode = Episode {
        season: Some(0),
        number: Some(39),
        plex_identified: false,
        classification_source: None,
        label_review: None,
        anidb_hint: None,
        absolute: Some(590),
        title: "Crossover".into(),
        kind: EpisodeType::Canon,
        airdate: None,
        minutes: None,
        files: vec![],
    };
    for kind in [
        EpisodeType::Canon,
        EpisodeType::AnimeCanon,
        EpisodeType::Mixed,
    ] {
        episode.kind = kind;
        episode.season = Some(0);
        assert!(!eligible(&episode));
        episode.season = Some(16);
        assert!(eligible(&episode));
    }
    for kind in [EpisodeType::Filler, EpisodeType::Unknown] {
        episode.kind = kind;
        assert!(!eligible(&episode));
    }
}
