use std::collections::{BTreeMap, HashMap};

use chrono::NaiveDate;
use entity::{episode, series};
use scraper::{Html, Selector};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set,
    TransactionTrait,
};
use uuid::Uuid;

use super::{Error, Result};
use crate::{AppState, EpisodeType};

const BASE: &str = "https://www.animefillerlist.com/shows";
const INVALID: Error = Error("Enter an AnimeFillerList show URL or slug, such as naruto.");
const NO_GUIDE: Error =
    Error("AnimeFillerList did not return a complete episode guide. Check the show URL.");

pub(super) fn slug(input: &str) -> Result<&str> {
    let value = input.trim().trim_end_matches('/');
    let slug = value
        .strip_prefix("https://www.animefillerlist.com/shows/")
        .or_else(|| value.strip_prefix("https://animefillerlist.com/shows/"))
        .unwrap_or(value);
    if slug.is_empty()
        || slug.len() > 250
        || !slug
            .chars()
            .all(|c| c.is_alphanumeric() || "-_%".contains(c))
        || slug.as_bytes().iter().enumerate().any(|(i, c)| {
            *c == b'%'
                && !matches!(
                    slug.as_bytes()
                        .get(i + 1..i + 3)
                        .and_then(|s| std::str::from_utf8(s).ok())
                        .and_then(|s| u8::from_str_radix(s, 16).ok()),
                    Some(128..=255)
                )
        })
    {
        return Err(INVALID);
    }
    Ok(slug)
}

async fn page(state: &AppState, url: &str) -> Result<String> {
    let response = state.http.get(url).send().await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let response =
        response.map_err(|_| Error("Could not reach AnimeFillerList. Try again later."))?;
    if !response.status().is_success() {
        return Err(NO_GUIDE);
    }
    response.text().await.map_err(|_| NO_GUIDE)
}

pub(super) async fn directory(state: &AppState) -> Result<Vec<(String, String)>> {
    let html = page(state, BASE).await?;
    let dom = Html::parse_document(&html);
    let links = Selector::parse("a[href^='/shows/']").unwrap();
    let items: Vec<_> = dom
        .select(&links)
        .filter_map(|a| {
            let key = slug(a.attr("href")?.strip_prefix("/shows/")?).ok()?;
            let title = a.text().collect::<String>().trim().to_owned();
            (!title.is_empty()).then(|| (title, key.to_owned()))
        })
        .collect();
    if items.is_empty() {
        return Err(NO_GUIDE);
    }
    Ok(items)
}

pub(super) struct Guide {
    pub poster: Option<String>,
    pub title: String,
    pub episodes: BTreeMap<i32, Entry>,
}

pub(super) struct Entry {
    pub raw_label: String,
    pub title: String,
    pub kind: EpisodeType,
    pub date: Option<NaiveDate>,
}

pub(super) async fn download(state: &AppState, key: &str) -> Result<Guide> {
    let key = slug(key)?;
    parse_guide(key, &page(state, &format!("{BASE}/{key}")).await?)
}

// The international Kai list prints two distinct episodes as 128.
// Only repair the verified source signatures. A changed or corrected
// listing must go through ordinary duplicate handling.
fn repair_kai(rows: &mut [(i32, Entry)]) {
    let indices = |rows: &[(i32, Entry)], n| {
        rows.iter()
            .enumerate()
            .filter_map(|(i, (num, _))| (*num == n).then_some(i))
            .collect::<Vec<_>>()
    };
    if let [i] = indices(rows, 119)[..] {
        let ep = &rows[i].1;
        if ep.title == "Enter the Headliner! The Looming Demon King!"
            && ep.date == NaiveDate::from_ymd_opt(2014, 6, 6)
            && !rows
                .iter()
                .any(|(_, ep)| ep.date == NaiveDate::from_ymd_opt(2014, 7, 6))
        {
            rows[i].1.date = NaiveDate::from_ymd_opt(2014, 7, 6);
        }
    }
    let [a, b] = indices(rows, 128)[..] else {
        return;
    };
    if !indices(rows, 139).is_empty() {
        return;
    }
    for (first, second) in [(a, b), (b, a)] {
        let early = &rows[first].1;
        let late = &rows[second].1;
        if early.title == "A Nightmare Revisited: The Immortal Monster Majin Buu!"
            && early.date == NaiveDate::from_ymd_opt(2014, 9, 14)
            && late.title == "Who Will Defeat Majin Buu? The Mightiest of Men Moves Out!"
            && late.date == NaiveDate::from_ymd_opt(2014, 11, 30)
        {
            rows[second].0 = 139;
            break;
        }
    }
}

fn parse_guide(key: &str, body: &str) -> Result<Guide> {
    let dom = Html::parse_document(body);
    let selector = |s: &str| Selector::parse(s).unwrap();
    let heading = dom
        .select(&selector("h1"))
        .next()
        .ok_or(NO_GUIDE)?
        .text()
        .collect::<String>();
    let title = heading
        .trim()
        .trim_end_matches(" Filler List")
        .trim()
        .to_string();
    let mut rows = vec![];
    let mut episodes = BTreeMap::new();
    let mut ambiguous = std::collections::HashSet::new();
    let [number, name, kind, date] = ["td.Number", "td.Title", "td.Type", "td.Date"].map(selector);
    let cell = selector("td");
    for row in dom.select(&selector("table.EpisodeList tr")) {
        if row.select(&cell).next().is_none() {
            continue;
        }
        let field = |s: &Selector| {
            row.select(s)
                .next()
                .map(|el| el.text().collect::<String>().trim().to_owned())
                .unwrap_or_default()
        };
        let num = field(&number)
            .parse::<i32>()
            .ok()
            .filter(|n| *n >= 0)
            .ok_or(NO_GUIDE)?;
        // Some shows start with a prologue. Never shift the regular episode numbers.
        if num == 0 {
            continue;
        }
        let raw_label = field(&kind);
        let entry = Entry {
            title: field(&name),
            date: NaiveDate::parse_from_str(&field(&date), "%Y-%m-%d").ok(),
            kind: match raw_label.as_str() {
                "Manga Canon" => EpisodeType::Canon,
                "Anime Canon" => EpisodeType::AnimeCanon,
                "Filler" => EpisodeType::Filler,
                "Mixed Canon/Filler" => EpisodeType::Mixed,
                _ => EpisodeType::Unknown,
            },
            raw_label,
        };
        rows.push((num, entry));
    }
    if key == "dragon-ball-z-kai" && title == "Dragon Ball Z Kai" {
        repair_kai(&mut rows);
    }
    for (num, entry) in rows {
        if episodes.insert(num, entry).is_some() {
            ambiguous.insert(num);
        }
    }
    // Neither title nor date can be trusted for a duplicated number. Keep
    // the position Unknown instead of throwing away every other episode.
    if episodes.len() == ambiguous.len() {
        return Err(NO_GUIDE);
    }
    for number in ambiguous {
        episodes.insert(
            number,
            Entry {
                title: "Conflicting guide entries".into(),
                raw_label: String::new(),
                kind: EpisodeType::Unknown,
                date: None,
            },
        );
    }
    if title.is_empty() || episodes.is_empty() {
        return Err(NO_GUIDE);
    }
    let poster = dom
        .select(&selector(".field-name-field-image img"))
        .find_map(|img| img.attr("src"))
        .filter(|url| url.starts_with("https://www.animefillerlist.com/sites/default/files/"))
        .map(String::from);
    Ok(Guide {
        title,
        episodes,
        poster,
    })
}

// Replace one validated guide as a unit, retaining IDs and complementary AniDB fields.
pub(super) async fn save(
    db: &DatabaseConnection,
    key: &str,
    guide: Guide,
    aid: Option<i32>,
) -> Result<series::Model> {
    let tx = db.begin().await?;
    let existing = series::Entity::find()
        .filter(series::Column::Slug.eq(key))
        .one(&tx)
        .await?;
    // A fresh title dump must not silently relink a saved edition.
    if existing
        .as_ref()
        .and_then(|s| s.anidb_id)
        .zip(aid)
        .is_some_and(|(old, new)| old != new)
    {
        return Err(Error(
            "The AniDB series changed. Kept the saved guide and its link.",
        ));
    }
    let new = existing.is_none();
    let mut show = existing
        .map(series::ActiveModel::from)
        .unwrap_or_else(|| series::ActiveModel {
            id: Set(Uuid::new_v4()),
            slug: Set(key.to_owned()),
            ..Default::default()
        });
    show.title = Set(guide.title);
    if guide.poster.is_some() {
        show.poster_url = Set(guide.poster);
    }
    show.last_fetched = Set(Some(chrono::Local::now()));
    show.episode_count = Set(Some(guide.episodes.len() as i32));
    if aid.is_some() {
        show.anidb_id = Set(aid);
    }
    let show = if new {
        show.insert(&tx).await?
    } else {
        show.update(&tx).await?
    };
    let filter = episode::Column::ShowId.eq(show.id);
    let mut old: HashMap<_, _> = episode::Entity::find()
        .filter(filter.clone())
        .all(&tx)
        .await?
        .into_iter()
        .map(|e| (e.episode_num, e))
        .collect();
    if old.keys().any(|n| !guide.episodes.contains_key(n)) {
        return Err(Error(
            "The new guide looks incomplete. Kept the saved version.",
        ));
    }
    let mut raw_labels = HashMap::new();
    let models: Vec<_> = guide
        .episodes
        .into_iter()
        .map(|(number, entry)| {
            raw_labels.insert(number, entry.raw_label);
            let prior = old.remove(&number);
            let mut row =
                prior
                    .map(episode::ActiveModel::from)
                    .unwrap_or_else(|| episode::ActiveModel {
                        id: Set(Uuid::new_v4()),
                        show_id: Set(show.id),
                        episode_num: Set(number),
                        ..Default::default()
                    });
            row.title = Set(Some(entry.title));
            row.episode_type = Set(entry.kind.into());
            if entry.date.is_some() {
                row.airdate = Set(entry.date);
            }
            row
        })
        .collect();
    episode::Entity::delete_many()
        .filter(filter)
        .exec(&tx)
        .await?;
    for chunk in models.chunks(100) {
        episode::Entity::insert_many(chunk.to_vec())
            .exec(&tx)
            .await?;
    }
    super::identity::sync_guide(&tx, &show, raw_labels).await?;
    tx.commit().await?;
    Ok(show)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str) -> Result<Guide> {
        parse_guide("test", body)
    }

    #[test]
    fn only_animefillerlist_show_pages() {
        for input in [
            "",
            "..",
            "https://evil.invalid/shows/a",
            "https://www.animefillerlist.com@evil.invalid/shows/a",
            "a/b",
            "%2f",
            "%2E%2e",
            "x?url=a",
            "x#y",
            "%",
        ] {
            assert!(slug(input).is_err(), "{input}");
        }
        assert_eq!(
            slug("https://www.animefillerlist.com/shows/naruto/").unwrap(),
            "naruto"
        );
        assert!(slug("pok%C3%A9mon-journeys").is_ok());
    }

    fn fixture(num: &str, kind: &str) -> String {
        format!("<h1>Test Filler List</h1><table class=EpisodeList><tr><td class=Number>{num}</td><td class=Title>Title</td><td class=Type>{kind}</td><td class=Date>2023-01-03</td></tr></table>")
    }

    #[test]
    fn kai_repairs_only_the_verified_guide_rows() {
        let parse = |body: &str| parse_guide("dragon-ball-z-kai", body);
        let row = |n, title: &str, date: &str| {
            fixture(n, "Mixed Canon/Filler")
                .replace("Test Filler List", "Dragon Ball Z Kai Filler List")
                .replace(">Title<", &format!(">{title}<"))
                .replace("2023-01-03", date)
        };
        let first = row(
            "128",
            "A Nightmare Revisited: The Immortal Monster Majin Buu!",
            "2014-09-14",
        );
        let second = row(
            "128",
            "Who Will Defeat Majin Buu? The Mightiest of Men Moves Out!",
            "2014-11-30",
        );
        let base = row(
            "119",
            "Enter the Headliner! The Looming Demon King!",
            "2014-06-06",
        );
        for html in [
            base.clone() + &first + &second,
            base.clone() + &second + &first,
        ] {
            let guide = parse(&html).unwrap();
            assert_eq!(
                guide.episodes[&119].date,
                NaiveDate::from_ymd_opt(2014, 7, 6)
            );
            assert!(guide.episodes[&128].title.starts_with("A Nightmare"));
            assert!(guide.episodes[&139].title.starts_with("Who Will"));
            assert_eq!(guide.episodes[&139].kind, EpisodeType::Mixed);
        }
        let html = base + &first + &second;
        assert_eq!(
            parse_guide("other", &html).unwrap().episodes[&128].kind,
            EpisodeType::Unknown
        );
        for other in [
            html.replace("Dragon Ball Z Kai", "Other"),
            html.replace("2014-11-30", "2014-11-29"),
            html.clone() + &first,
            html.clone() + &row("139", "Already here", "2014-11-30"),
        ] {
            assert_eq!(
                parse(&other).unwrap().episodes[&128].kind,
                EpisodeType::Unknown
            );
        }
    }

    #[test]
    fn posters_are_scoped_to_the_guide_and_trusted_host() {
        let url = "https://www.animefillerlist.com/sites/default/files/styles/anime_poster/public/show.jpg";
        let body = format!(
            "<div class='field-name-field-image'><img src='{url}'></div>{}",
            fixture("1", "Filler")
        );
        assert_eq!(parse(&body).unwrap().poster.as_deref(), Some(url));
        assert!(
            parse(&body.replace("www.animefillerlist.com", "example.org"))
                .unwrap()
                .poster
                .is_none()
        );
    }

    #[test]
    fn parse_validates_rows() {
        assert!(parse("<h1>Challenge</h1>").is_err());
        for num in ["0", "-1", "?", "1.5"] {
            assert!(parse(&fixture(num, "Filler")).is_err());
        }
        let html = fixture("1", "New type");
        assert!(parse(&html.repeat(2)).is_err());
        let guide = parse(&html.replace("2023-01-03", "TBA")).unwrap();
        assert_eq!(guide.episodes[&1].kind, EpisodeType::Unknown);
        assert_eq!(guide.episodes[&1].date, None);
    }

    #[test]
    fn prologue_and_conflicting_numbers_do_not_shift_other_episodes() {
        let html = fixture("0", "Anime Canon")
            + &fixture("127", "Filler")
            + &fixture("128", "Manga Canon")
            + &fixture("128", "Mixed Canon/Filler")
            + &fixture("129", "Manga Canon");
        let guide = parse(&html).unwrap();
        assert_eq!(guide.episodes.len(), 3);
        assert_eq!(guide.episodes[&127].kind, EpisodeType::Filler);
        assert_eq!(guide.episodes[&128].kind, EpisodeType::Unknown);
        assert_eq!(guide.episodes[&128].date, None);
        assert_eq!(guide.episodes[&129].kind, EpisodeType::Canon);
    }

    #[tokio::test]
    async fn repeated_import_repairs_classification_and_preserves_metadata() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        super::super::identity::initialize(&db).await.unwrap();
        let first = save(&db, "test", parse(&fixture("1", "Filler")).unwrap(), None)
            .await
            .unwrap();
        let old = episode::Entity::find().one(&db).await.unwrap().unwrap();
        let id = old.id;
        let mut row: episode::ActiveModel = old.into();
        row.length = Set(Some(24));
        row.update(&db).await.unwrap();
        let second = save(
            &db,
            "test",
            parse(&fixture("1", "Mixed Canon/Filler")).unwrap(),
            Some(7),
        )
        .await
        .unwrap();
        assert_eq!(first.id, second.id);
        use sea_orm::{ConnectionTrait, DbBackend, Statement};
        let claims = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT count(*),sum(raw_label='Mixed Canon/Filler') FROM classification_claim",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(claims.try_get_by_index::<i64>(0).unwrap(), 2);
        assert_eq!(claims.try_get_by_index::<i64>(1).unwrap(), 1);
        assert_eq!(second.anidb_id, Some(7));
        let list = episode::Entity::find().all(&db).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, id);
        assert_eq!(list[0].length, Some(24));
        assert_eq!(list[0].episode_type, episode::EpisodeType::MixedCanon);
        assert_eq!(list[0].airdate.unwrap().to_string(), "2023-01-03");
    }

    #[tokio::test]
    async fn guide_link_survives_an_ambiguous_or_conflicting_refresh() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        super::super::identity::initialize(&db).await.unwrap();
        let guide = || parse(&fixture("1", "Filler")).unwrap();
        save(&db, "test", guide(), Some(132)).await.unwrap();
        assert_eq!(
            save(&db, "test", guide(), None).await.unwrap().anidb_id,
            Some(132)
        );
        assert!(save(&db, "test", guide(), Some(8550)).await.is_err());
        assert_eq!(
            series::Entity::find()
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .anidb_id,
            Some(132)
        );
    }
}
