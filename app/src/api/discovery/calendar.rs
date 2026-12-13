//! Fetch public schedules by date. Match against the current Plex snapshot
//! after reading the cache so a sync takes effect immediately.
use super::*;
use crate::{Airtime, Broadcast, CalendarRange};
use chrono::{DateTime, Days, NaiveDate, Weekday};

// One request usually covers the public week. Fetch more pages for busy
// weeks, without multiplying the number of HTTP calls by every calendar row.
const WEEK: &str = r#"query Week($a:Int!, $b:Int!, $c:Int!, $d:Int!, $start:Int!, $end:Int!) {
  a:Page(page:$a,perPage:50) { ...Schedule }
  b:Page(page:$b,perPage:50) { ...Schedule }
  c:Page(page:$c,perPage:50) { ...Schedule }
  d:Page(page:$d,perPage:50) { ...Schedule }
}
fragment Schedule on Page {
    pageInfo { hasNextPage }
    items:airingSchedules(airingAt_greater:$start,airingAt_lesser:$end,sort:[TIME,ID]) {
      episode airingAt
      media {
        id type format isAdult status(version:2) episodes title {english romaji native}
        startDate {year}
        relations {edges {relationType node {id type title {english romaji native} startDate {year}}}}
      }
    }
}"#;

const PREMIERES: &str = r#"query Premieres($a:Int!, $start:FuzzyDateInt!, $end:FuzzyDateInt!) {
  a:Page(page:$a, perPage:50) {
    pageInfo { hasNextPage }
    items:media(type:ANIME,format_in:[TV,TV_SHORT,ONA],isAdult:false,status:NOT_YET_RELEASED,
                startDate_greater:$start,startDate_lesser:$end,sort:[START_DATE,ID]) {
      id type format isAdult status(version:2) title {english romaji native}
      startDate {year month day}
      nextAiringEpisode {episode airingAt}
      relations {edges {relationType node {id type title {english romaji native} startDate {year}}}}
    }
  }
}"#;

pub(super) type ScheduleCache = Mutex<HashMap<CalendarRange, (Instant, Option<Vec<Value>>)>>;

fn date_number(day: NaiveDate) -> i32 {
    day.year() * 10000 + day.month() as i32 * 100 + day.day() as i32
}

async fn fetch(state: &AppState, range: CalendarRange, today: NaiveDate) -> Option<Vec<Value>> {
    let (document, mut vars) = match range {
        CalendarRange::Week(monday) => {
            // Include all possible local Mondays through Sundays in one shared
            // window. The browser applies the precise boundaries, including DST.
            let start = monday.and_hms_opt(0, 0, 0)?.and_utc().timestamp();
            (
                WEEK,
                json!({"start":start-14*3600-1, "end":start+7*86400+12*3600}),
            )
        }
        CalendarRange::Premieres => (
            PREMIERES,
            json!({"start":date_number(today-Days::new(2)), "end":date_number(today+Days::new(93))}),
        ),
    };
    let mut items = vec![];
    let pages = if range == CalendarRange::Premieres {
        &["a"][..]
    } else {
        &["a", "b", "c", "d"][..]
    };
    for first in (1..=12).step_by(pages.len()) {
        for (index, name) in pages.iter().enumerate() {
            vars[*name] = json!(first + index);
        }
        let mut data = query(state, document, vars.clone()).await?;
        for &name in pages {
            items.append(data[name]["items"].as_array_mut()?);
            if !data[name]["pageInfo"]["hasNextPage"].as_bool()? {
                return Some(items);
            }
        }
    }
    // Don't report a partial week as a complete calendar.
    None
}

// A newly announced sequel can precede the next Plex metadata refresh.
// Only follow a direct anime prequel, and only to one unambiguous owner.
fn series<'a>(media: &Value, library: &'a Inventory) -> Option<&'a Owned> {
    match owners(media, library).as_slice() {
        [show] => return Some(show),
        [] => {}
        _ => return None,
    }
    let mut matches = rows(&media["relations"]["edges"])
        .filter(|edge| edge["relationType"] == "PREQUEL" && edge["node"]["type"] == "ANIME")
        .flat_map(|edge| owners(&edge["node"], library));
    let first = matches.next()?;
    matches.all(|show| show.key == first.key).then_some(first)
}

fn episode(entry: &Value) -> Option<Airtime> {
    let number = u32::try_from(entry["episode"].as_u64()?).ok()?;
    let at = DateTime::from_timestamp(entry["airingAt"].as_i64()?, 0)?;
    (number > 0).then_some(Airtime::Episode { number, at })
}

fn premiere(media: &Value) -> Option<Airtime> {
    if let Some(first @ Airtime::Episode { number: 1, .. }) = episode(&media["nextAiringEpisode"]) {
        return Some(first);
    }
    let date = &media["startDate"];
    NaiveDate::from_ymd_opt(
        date["year"].as_i64()?.try_into().ok()?,
        date["month"].as_u64()?.try_into().ok()?,
        date["day"].as_u64()?.try_into().ok()?,
    )
    .map(Airtime::Premiere)
}

// AniList can split a TVDB season into parts, each numbered from one.
// Keep the provider's episode count separate from the displayed TVDB number.
fn numbering(id: u32, mappings: &[Ids]) -> (Option<u32>, u32, bool) {
    let mut records = mappings.iter().filter(|row| row.anilist_id == Some(id));
    let Some(record) = records.next() else {
        return (None, 0, false);
    };
    let season = record.season.and_then(|s| s.tvdb);
    if records.any(|row| {
        row.tvdb_id != record.tvdb_id
            || row.season.and_then(|s| s.tvdb) != season
            || row.episode_offset.and_then(|o| o.tvdb) != record.episode_offset.and_then(|o| o.tvdb)
    }) {
        return (None, 0, false);
    }
    let Some(season) = season.filter(|s| *s >= 0) else {
        return (None, 0, false);
    };
    let offset = record
        .episode_offset
        .and_then(|o| o.tvdb)
        .unwrap_or(0)
        .max(0);
    let continues = record.tvdb_id.is_some()
        && mappings.iter().any(|row| {
            row.tvdb_id == record.tvdb_id
                && row.season.and_then(|s| s.tvdb) == Some(season)
                && row
                    .episode_offset
                    .and_then(|o| o.tvdb)
                    .is_some_and(|n| n > offset)
        });
    (Some(season as u32), offset as u32, continues)
}

// Newly announced seasons may be named before TVDB mappings are published.
// Never derive a season from the position in the Plex library or a sequel count.
fn named_season(name: &str) -> Option<u32> {
    let name = name.to_ascii_lowercase();
    let words = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    words.windows(2).find_map(|pair| {
        let n = match pair {
            ["season", n] => n.parse().ok(),
            [n, "season"] => ["st", "nd", "rd", "th"]
                .iter()
                .find_map(|suffix| n.strip_suffix(suffix)?.parse().ok()),
            _ => None,
        };
        n.filter(|n| *n > 0)
    })
}

fn later_part(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let mut words = lower.split_whitespace();
    while let Some(word) = words.next() {
        if matches!(word, "part" | "cour") {
            let n = words
                .next()
                .unwrap_or_default()
                .trim_matches(|c: char| !c.is_ascii_alphanumeric());
            return matches!(n, "ii" | "iii" | "iv") || n.parse::<u32>().is_ok_and(|n| n > 1);
        }
    }
    false
}

fn broadcasts(
    items: &[Value],
    range: CalendarRange,
    library: &Inventory,
    mappings: &[Ids],
) -> Vec<Broadcast> {
    let mut seen = HashSet::new();
    items
        .iter()
        .filter_map(|item| {
            let (media, when) = match range {
                CalendarRange::Week(_) => {
                    let media = &item["media"];
                    let when = episode(item)?;
                    if media["status"] != "RELEASING"
                        && !(media["status"] == "NOT_YET_RELEASED"
                            && matches!(when, Airtime::Episode { number: 1, .. }))
                    {
                        return None;
                    }
                    (media, when)
                }
                CalendarRange::Premieres => {
                    if item["status"] != "NOT_YET_RELEASED" {
                        return None;
                    }
                    (item, premiere(item)?)
                }
            };
            let show = pick(media)?;
            let owner = series(media, library)?;
            let (season, offset, continues) = numbering(show.id, mappings);
            let split = offset > 0 || later_part(&show.title);
            if season == Some(0) || (split && media["status"] != "RELEASING") {
                return None;
            }
            let season = if split && offset == 0 {
                None
            } else {
                season.or_else(|| named_season(&show.title))
            };
            let (when, finale, key) = match when {
                Airtime::Episode { number, at } => {
                    let finale = !continues && number > 1 && media["episodes"] == number;
                    (
                        Airtime::Episode {
                            number: number.checked_add(offset)?,
                            at,
                        },
                        finale,
                        number,
                    )
                }
                Airtime::Premiere(_) => (when, false, 1),
            };
            seen.insert((show.id, key)).then(|| Broadcast {
                id: show.id,
                library_id: owner.key.clone(),
                season,
                premiere: key == 1 && !split,
                finale,
                when,
            })
        })
        .collect()
}

pub async fn calendar(state: &AppState, range: CalendarRange) -> Result<Vec<Broadcast>> {
    let today = Utc::now().date_naive();
    if let CalendarRange::Week(day) = range {
        if day.weekday() != Weekday::Mon || !(-70..=134).contains(&(day - today).num_days()) {
            return Err(Error("Week outside the calendar range"));
        }
    }
    let library = inventory(state).await?;
    if library.is_empty() {
        return Ok(vec![]);
    }
    let mappings = mappings(state).await;
    let mut cache = state.discovery.calendar.lock().await;
    cache.retain(|_, (until, _)| *until > Instant::now());
    if let std::collections::hash_map::Entry::Vacant(slot) = cache.entry(range) {
        let data = fetch(state, range, today).await;
        let ttl = if data.is_some() { 900 } else { 60 };
        slot.insert((Instant::now() + Duration::from_secs(ttl), data));
    }
    let items = cache[&range]
        .1
        .as_deref()
        .ok_or(Error("AniList schedule unavailable"))?;
    Ok(broadcasts(items, range, &library, &mappings))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(key: &str, id: u32) -> Owned {
        let mut meta = Metadata::default();
        meta.ids.push(id);
        Owned {
            key: key.into(),
            name: "example".into(),
            title: "Example".into(),
            year: Some(2020),
            meta,
        }
    }

    fn anime(id: u32, status: &str) -> Value {
        json!({
            "id":id, "type":"ANIME", "format":"TV", "status":status, "isAdult":false,
            "title":{"english":"New chapter"}, "startDate":{"year":2027,"month":1,"day":2}
        })
    }

    #[test]
    fn week_preserves_each_owned_broadcast_and_only_allows_upcoming_premieres() {
        let mut show = owned("11", 1);
        show.meta.ids.push(2);
        let week = CalendarRange::Week(NaiveDate::from_ymd_opt(2026, 12, 28).unwrap());
        let entry = |id: u32, status: &str, n: u32| json!({"episode":n,"airingAt":1798876800,"media":anime(id,status)});
        let items = [
            entry(1, "RELEASING", 4),
            entry(1, "RELEASING", 4),
            entry(1, "RELEASING", 5),
            entry(1, "FINISHED", 6),
            entry(1, "HIATUS", 7),
            entry(1, "CANCELLED", 8),
            entry(2, "NOT_YET_RELEASED", 1),
            entry(2, "NOT_YET_RELEASED", 2),
            entry(3, "RELEASING", 4),
            entry(1, "RELEASING", 0),
        ];
        let events = broadcasts(&items, week, &vec![show], &[]);
        assert_eq!(events.len(), 3);
        assert!(events.iter().all(|b| b.library_id == "11"));
        assert!(matches!(events[0].when, Airtime::Episode { number: 4, .. }));
        assert!(matches!(events[1].when, Airtime::Episode { number: 5, .. }));
        assert!(matches!(events[2].when, Airtime::Episode { number: 1, .. }));
    }

    #[test]
    fn season_labels_use_tvdb_offsets_and_only_mark_known_finales() {
        let mappings = serde_json::from_value::<Vec<Ids>>(json!([
            {"anilist_id":1,"tvdb_id":42,"season":{"tvdb":3}},
            {"anilist_id":2,"tvdb_id":42,"season":{"tvdb":3},"episode_offset":{"tvdb":12}},
            {"anilist_id":3,"tvdb_id":42,"season":{"tvdb":0}}
        ]))
        .unwrap();
        let mut show = owned("11", 1);
        show.meta.ids.extend([2, 3, 4]);
        let entry = |id, n| {
            let mut media = anime(id, "RELEASING");
            media["episodes"] = json!(12);
            json!({"airingAt":1798876800,"episode":n,"media":media})
        };
        let mut unknown = entry(4, 12);
        unknown["media"]["episodes"] = Value::Null;
        let week = CalendarRange::Week(NaiveDate::from_ymd_opt(2026, 12, 28).unwrap());
        let items = [
            entry(1, 12),
            entry(2, 1),
            entry(2, 12),
            entry(3, 1),
            unknown,
        ];
        let events = broadcasts(&items, week, &vec![show], &mappings);
        assert_eq!(events.len(), 4);
        assert!(!events[0].finale);
        assert_eq!(events[1].season, Some(3));
        assert!(matches!(
            events[1].when,
            Airtime::Episode { number: 13, .. }
        ));
        assert!(matches!(
            events[2].when,
            Airtime::Episode { number: 24, .. }
        ));
        assert!(events[2].finale);
        assert!(!events[3].finale);
        assert_eq!(events[3].season, None);
    }

    #[test]
    fn announcements_use_explicit_season_names_and_skip_continuations() {
        assert_eq!(named_season("Example 3rd Season"), Some(3));
        assert_eq!(named_season("Example 2026"), None);
        let mut start = anime(1, "NOT_YET_RELEASED");
        start["title"]["english"] = json!("Example Season 2");
        let mut continuation = start.clone();
        continuation["title"]["english"] = json!("Example Season 2 Part 2");
        let items = broadcasts(
            &[continuation, start],
            CalendarRange::Premieres,
            &vec![owned("11", 1)],
            &[],
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].season, Some(2));
        assert!(items[0].premiere);
    }

    #[test]
    fn premiere_requires_a_real_date_and_prefers_a_timed_first_episode() {
        let mut show = anime(2, "NOT_YET_RELEASED");
        let expected = Airtime::Premiere(NaiveDate::from_ymd_opt(2027, 1, 2).unwrap());
        assert_eq!(premiere(&show), Some(expected));
        show["nextAiringEpisode"] = json!({"episode":2,"airingAt":1798876800});
        assert_eq!(premiere(&show), Some(expected));
        show["startDate"]["day"] = Value::Null;
        assert_eq!(premiere(&show), None);
        show["startDate"]["day"] = json!(32);
        assert_eq!(premiere(&show), None);
        show["nextAiringEpisode"]["episode"] = json!(1);
        assert_eq!(
            premiere(&show),
            Some(Airtime::Episode {
                number: 1,
                at: DateTime::from_timestamp(1798876800, 0).unwrap()
            })
        );
    }

    #[test]
    fn sequel_needs_a_unique_library_match_and_cannot_follow_spinoffs() {
        let mut show = anime(2, "NOT_YET_RELEASED");
        let starts = |show: &Value, library: &Inventory| {
            broadcasts(
                std::slice::from_ref(show),
                CalendarRange::Premieres,
                library,
                &[],
            )
        };
        let library = vec![owned("11", 1)];
        show["relations"] =
            json!({"edges":[{"relationType":"SPIN_OFF","node":anime(1,"FINISHED")}]});
        assert!(starts(&show, &library).is_empty());
        show["relations"]["edges"][0]["relationType"] = json!("PREQUEL");
        assert_eq!(starts(&show, &library)[0].library_id, "11");
        assert!(starts(&show, &vec![owned("11", 1), owned("12", 1)]).is_empty());
        assert_eq!(
            starts(&show, &vec![owned("11", 1), owned("12", 2)])[0].library_id,
            "12"
        );
        assert!(starts(&show, &vec![owned("11", 1), owned("12", 2), owned("13", 2)]).is_empty());
        show["status"] = json!("FINISHED");
        assert!(starts(&show, &library).is_empty());
    }
}
