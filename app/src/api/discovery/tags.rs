//! Metadata saved with the Plex snapshot. Public IDs let us fetch tags in
//! batches, including when a Plex series spans several AniList entries.
use super::*;
use crate::api::{matching::Catalog, plex::Item};
use serde::Serialize;

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(in crate::api) struct Metadata {
    pub ids: Vec<u32>,
    pub tags: Vec<String>,
    refreshed: i64,
}

impl Metadata {
    // Compact cards have room for two labels. Pair a genre with a theme.
    pub(in crate::api) fn display_tags(mut self) -> Vec<String> {
        if let Some(theme) = self.tags.iter().position(|s| !GENRES.contains(&s.as_str())) {
            if theme > 1 {
                self.tags[1..=theme].rotate_right(1);
            }
        }
        self.tags
    }

    pub(in crate::api) fn read(raw: Option<&str>) -> Self {
        raw.and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default()
    }
}

const GENRES: &[&str] = &[
    "Action",
    "Adventure",
    "Comedy",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Horror",
    "Mahou Shoujo",
    "Mecha",
    "Music",
    "Mystery",
    "Psychological",
    "Romance",
    "Sci-Fi",
    "Slice of Life",
    "Sports",
    "Supernatural",
    "Thriller",
];

fn push(tags: &mut Vec<String>, tag: &str) {
    if !tag.is_empty() && !tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
        tags.push(tag.to_owned());
    }
}

fn plex_tags(show: &Item) -> Vec<String> {
    let mut tags = vec![];
    for genre in &show.genres {
        let name = match genre.tag.as_str() {
            "Anime" | "Animation" => continue,
            "Science Fiction" => "Sci-Fi",
            "History" => "Historical",
            "Action & Adventure" => {
                push(&mut tags, "Action");
                "Adventure"
            }
            "Sci-Fi & Fantasy" => {
                push(&mut tags, "Sci-Fi");
                "Fantasy"
            }
            name => name,
        };
        push(&mut tags, name);
    }
    tags
}

fn safe_tags(media: &Value, limit: usize) -> Vec<String> {
    let mut tags = Vec::new();
    for genre in rows(&media["genres"]).filter_map(Value::as_str) {
        if GENRES.contains(&genre) {
            push(&mut tags, genre);
        }
    }
    let mut themes = rows(&media["tags"])
        .filter(|item| {
            item["isAdult"] == false
                && item["isGeneralSpoiler"] == false
                && item["isMediaSpoiler"] == false
                && item["rank"].as_u64().unwrap_or(0) >= 60
        })
        .collect::<Vec<_>>();
    themes.sort_by_key(|v| std::cmp::Reverse(v["rank"].as_u64()));
    for tag in themes
        .into_iter()
        .filter_map(|v| v["name"].as_str())
        .take(limit)
    {
        push(&mut tags, tag);
    }
    tags
}

#[derive(Default)]
struct Index {
    anime: HashMap<i32, Ids>,
    tv: HashMap<u32, Vec<Ids>>,
}

impl Index {
    fn new(mappings: &[Ids]) -> Self {
        let mut index = Self::default();
        for &entry in mappings {
            if entry.anilist_id.is_none() {
                continue;
            }
            if let Some(id) = entry.anidb_id {
                index.anime.insert(id, entry);
            }
            if let Some(id) = entry.tvdb_id.filter(|id| *id > 0) {
                if matches!(entry.format, Some(Format::Tv | Format::Ona | Format::Ova)) {
                    index.tv.entry(id).or_default().push(entry);
                }
            }
        }
        index
    }

    fn seasons(&self, show: &Item, catalog: &Catalog) -> Vec<u32> {
        let tvdb = show
            .guids
            .iter()
            .find_map(|g| g.id.strip_prefix("tvdb://")?.parse::<u32>().ok());
        let anime = show
            .year
            .and_then(|year| catalog.aid(&format!("{} ({year})", show.title)))
            .or_else(|| catalog.aid(&show.title))
            .or_else(|| show.original_title.as_deref().and_then(|s| catalog.aid(s)))
            .and_then(|id| self.anime.get(&id));
        let series = tvdb.or_else(|| anime.and_then(|a| a.tvdb_id));
        let mut entries = series
            .and_then(|id| self.tv.get(&id))
            .cloned()
            .unwrap_or_default();
        // The Plex TVDB ID is authoritative when a remake shares an alias.
        if let Some(record) = anime.filter(|record| tvdb.is_none() || record.tvdb_id == tvdb) {
            entries.push(*record);
        }
        entries.sort_by_key(|e| {
            let season = e.season.and_then(|s| s.tvdb).unwrap_or(1);
            (
                season <= 0,
                season,
                matches!(e.format, Some(Format::Ova)),
                e.anilist_id,
            )
        });
        let mut ids = entries
            .into_iter()
            .filter_map(|e| e.anilist_id)
            .collect::<Vec<_>>();
        ids.dedup();
        ids
    }
}

const TAGS: &str = r#"query Tags($ids:[Int]) {
  Page(perPage:50){ media(id_in:$ids,type:ANIME,isAdult:false){
    id genres tags { name rank isAdult isMediaSpoiler isGeneralSpoiler }
  }}
}"#;

pub(in crate::api) async fn sync_tags(
    state: &AppState,
    catalog: &Catalog,
    shows: &[&Item],
    old: &HashMap<String, plex_show::Model>,
) -> HashMap<String, Metadata> {
    let index = Index::new(&mappings(state).await);
    let now = Utc::now().timestamp();
    let mut result = HashMap::new();
    let mut missing = HashSet::new();
    for show in shows {
        let mut meta = old
            .get(&show.rating_key)
            .filter(|r| r.title == show.title && r.year == show.year)
            .map(|r| Metadata::read(r.discovery.as_deref()))
            .unwrap_or_default();
        let ids = index.seasons(show, catalog);
        if !ids.is_empty() {
            if ids.first() != meta.ids.first() {
                meta = Metadata::default();
            }
            meta.ids = ids;
        }
        if let Some(id) = meta.ids.first().filter(|_| now - meta.refreshed >= 86400) {
            missing.insert(*id);
        }
        result.insert(show.rating_key.clone(), meta);
    }
    let mut fresh = HashMap::new();
    for batch in missing.into_iter().collect::<Vec<_>>().chunks(50) {
        let Some(data) = query(state, TAGS, json!({"ids":batch})).await else {
            break;
        };
        for media in rows(&data["Page"]["media"]) {
            if let Some(id) = media["id"].as_u64() {
                fresh.insert(id as u32, safe_tags(media, 4));
            }
        }
    }
    for show in shows {
        let Some(meta) = result.get_mut(&show.rating_key) else {
            continue;
        };
        if let Some(tags) = meta
            .ids
            .first()
            .and_then(|id| fresh.get(id))
            .filter(|tags| !tags.is_empty())
        {
            meta.tags = tags.clone();
            meta.refreshed = now;
        }
        if meta.refreshed == 0 {
            meta.tags.clear();
        }
        for tag in plex_tags(show) {
            push(&mut meta.tags, &tag);
        }
        if meta.tags.is_empty() {
            meta.tags.push("Anime".into());
        }
    }
    result
}

const RECOMMENDATIONS: &str = r#"query Tagged($genre:String,$tag:String,$page:Int!) {
 Page(page:$page,perPage:50) {
  pageInfo {hasNextPage}
  media(type:ANIME,isAdult:false,genre:$genre,tag:$tag,format_in:[TV,ONA,TV_SHORT],status_in:[FINISHED,RELEASING],sort:[SCORE_DESC,POPULARITY_DESC]) {
   id type format isAdult title { english romaji native } startDate { year } coverImage {large} averageScore
   genres tags { name rank isAdult isMediaSpoiler isGeneralSpoiler }
   relations {edges {relationType node{type}}}
  }
 }
}"#;

fn rank_tag(tag: &str, items: &[Value], library: &Inventory) -> Vec<Pick> {
    let seeds = library
        .iter()
        .filter(|s| s.meta.tags.iter().any(|name| name == tag))
        .collect::<Vec<_>>();
    let mut seen = HashSet::new();
    let mut ranked = vec![];
    for item in items {
        let Some(mut show) = pick(item) else { continue };
        let tags = safe_tags(item, usize::MAX);
        if !tags.iter().any(|t| t == tag)
            || !owners(item, library).is_empty()
            || !seen.insert(show.id)
        {
            continue;
        }
        // Suggest a starting point instead of the middle of a series.
        if rows(&item["relations"]["edges"]).any(|r| {
            matches!(r["relationType"].as_str(), Some("PREQUEL" | "PARENT"))
                && r["node"]["type"] == "ANIME"
        }) {
            continue;
        }
        let Some((overlap, seed)) = seeds
            .iter()
            .map(|s| {
                let shared = s
                    .meta
                    .tags
                    .iter()
                    .filter(|t| t.as_str() != tag && tags.contains(t))
                    .count();
                (shared, *s)
            })
            .max_by_key(|(shared, s)| (*shared, &s.title))
        else {
            continue;
        };
        show.reason = if overlap > 0 {
            format!("Similar to {}", seed.title)
        } else {
            format!("More {tag} on AniList")
        };
        ranked.push((overlap, show));
    }
    ranked.sort_by_key(|(n, s)| std::cmp::Reverse((*n, s.score)));
    ranked.into_iter().map(|(_, pick)| pick).take(6).collect()
}

pub async fn suggestions(state: &AppState, tag: &str) -> Result<Vec<Pick>> {
    let library = inventory(state).await?;
    if tag == "Anime"
        || !library
            .iter()
            .any(|show| show.meta.tags.iter().any(|name| name == tag))
    {
        return Ok(vec![]);
    }
    // Cache only the provider's results. Always recheck ownership after sync.
    let mut cache = state.discovery.tags.lock().await;
    if let Some((_, items)) = cache.get(tag).filter(|(until, _)| *until > Instant::now()) {
        return Ok(rank_tag(tag, items, &library));
    }
    let filter = if GENRES.contains(&tag) {
        "genre"
    } else {
        "tag"
    };
    let mut items = vec![];
    let mut complete = true;
    for page in 1..=2 {
        let Some(data) = query(state, RECOMMENDATIONS, json!({(filter):tag,"page":page})).await
        else {
            complete = false;
            break;
        };
        let Some(media) = data["Page"]["media"].as_array() else {
            complete = false;
            break;
        };
        items.extend(media.iter().cloned());
        if data["Page"]["pageInfo"]["hasNextPage"] != true
            || rank_tag(tag, &items, &library).len() == 6
        {
            break;
        }
    }
    // Cache genuinely empty pages. Keep prior picks on a provider failure.
    let ttl = if complete {
        Duration::from_secs(state.settings.tag_ttl_seconds)
    } else {
        if let Some((until, previous)) = cache.get_mut(tag) {
            *until = Instant::now() + RETRY_DELAY;
            return Ok(rank_tag(tag, previous, &library));
        }
        RETRY_DELAY
    };
    let result = rank_tag(tag, &items, &library);
    if cache.len() >= 24 && !cache.contains_key(tag) {
        if let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, (until, _))| until)
            .map(|(key, _)| key.clone())
        {
            cache.remove(&oldest);
        }
    }
    cache.insert(tag.to_owned(), (Instant::now() + ttl, items));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_real_series_ids_before_ambiguous_titles() {
        let show: Item =
            serde_json::from_value(json!({"ratingKey":"1","title":"Remake","year":2020,
            "Guid":[{"id":"tvdb://99"}],"Genre":[{"tag":"Animation"},{"tag":"Science Fiction"}]}))
            .unwrap();
        let mut catalog = Catalog::default();
        catalog.add_title("Remake", 1);
        let records = serde_json::from_value::<Vec<Ids>>(json!([
            {"anidb_id":1,"type":"TV","tvdb_id":8,"anilist_id":1},
            {"anidb_id":2,"type":"TV","tvdb_id":99,"anilist_id":2,"season":{"tvdb":2}},
            {"anidb_id":3,"type":"TV","tvdb_id":99,"anilist_id":3,"season":{"tvdb":1}},
            {"anidb_id":4,"type":"MOVIE","tvdb_id":99,"anilist_id":4}
        ]))
        .unwrap();
        assert_eq!(Index::new(&records).seasons(&show, &catalog), [3, 2]);
        assert_eq!(plex_tags(&show), ["Sci-Fi"]);
        assert!(Metadata::read(None).tags.is_empty());
    }

    #[test]
    fn only_relevant_non_spoiler_themes() {
        let base = json!({"name":"Ninja","rank":90,"isAdult":false,"isMediaSpoiler":false,"isGeneralSpoiler":false});
        let mut tags = vec![base.clone()];
        for key in ["isAdult", "isGeneralSpoiler", "isMediaSpoiler"] {
            let mut unsafe_tag = base.clone();
            unsafe_tag[key] = json!(true);
            unsafe_tag["name"] = json!("Hidden");
            tags.push(unsafe_tag);
        }
        let mut low = base;
        low["rank"] = json!(5);
        low["name"] = json!("Incidental");
        tags.push(low);
        assert_eq!(
            safe_tags(&json!({"genres":["Adventure","Adventure"],"tags":tags}), 4),
            ["Adventure", "Ninja"]
        );
    }

    #[test]
    fn same_tag_only_and_more_shared_tags_rank_first() {
        let library = vec![Owned {
            key: "42".into(),
            title: "My show".into(),
            name: "my show".into(),
            year: Some(2020),
            meta: Metadata {
                ids: vec![1, 2],
                tags: vec!["Adventure".into(), "Comedy".into()],
                refreshed: 1,
            },
        }];
        let candidate = |id: i32, name: &str, genres: &[&str]| {
            json!({"id":id,"type":"ANIME","isAdult":false,
            "format":"TV","title":{"english":name},"genres":genres})
        };
        let mut sequel = candidate(8, "Show 2", &["Adventure"]);
        sequel["relations"] = json!({"edges":[{"relationType":"PREQUEL","node":{"type":"ANIME"}}]});
        let data = vec![
            candidate(1, "Owned", &["Adventure"]),
            candidate(2, "Owned again", &["Adventure"]),
            candidate(3, "My show", &["Adventure"]),
            candidate(4, "Wrong tag", &["Thriller"]),
            candidate(5, "Generic", &["Adventure"]),
            candidate(6, "Similar", &["Comedy", "Adventure"]),
            candidate(6, "Repeated", &["Comedy", "Adventure"]),
            sequel,
        ];
        let items = rank_tag("Adventure", &data, &library);
        assert_eq!(items.iter().map(|s| s.id).collect::<Vec<_>>(), [6, 5]);
        assert_eq!(items[0].reason, "Similar to My show");
        assert!(rank_tag("Thriller", &data, &library).is_empty());
    }
}
