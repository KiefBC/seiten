use chrono::NaiveDate;
use scraper::{Html, Selector};

use crate::{EpisodeData, EpisodeType};

/// Parse episode data from HTML content of an anime episode list page.
pub fn parse_episodes_from_html(body: &str) -> Vec<EpisodeData> {
    let dom = Html::parse_document(body);

    let table_episode_list_selector =
        Selector::parse("table.EpisodeList tbody tr").expect("Valid CSS selector");

    let ep_num_selector = Selector::parse("td.Number").expect("Valid CSS selector");
    let ep_title_selector = Selector::parse("td.Title").expect("Valid CSS selector");
    let ep_type_selector = Selector::parse("td.Type").expect("Valid CSS selector");
    let ep_date_selector = Selector::parse("td.Date").expect("Valid CSS selector");

    let mut ep_series_data: Vec<EpisodeData> = Vec::new();

    let mut absolute_count = 0;
    for row in dom.select(&table_episode_list_selector) {
        absolute_count += 1;

        let num = row
            .select(&ep_num_selector)
            .next()
            .map(|element| element.text().collect::<String>().trim().to_string());
        let title = row
            .select(&ep_title_selector)
            .next()
            .map(|element| element.text().collect::<String>().trim().to_string());
        let ep_type = row
            .select(&ep_type_selector)
            .next()
            .map(|element| element.text().collect::<String>().trim().to_string());
        // This is assuming the date is always in YYYY-MM-DD format on AnimeFillerList
        let date = row
            .select(&ep_date_selector)
            .next()
            .map(|element| element.text().collect::<String>().trim().to_string());

        let ep_data = EpisodeData::new(
            num.as_ref()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0),
            absolute_count,
            None, // No AniDB scrape yet
            date.as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                .unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap()),
            match ep_type.as_deref() {
                Some("Canon") => EpisodeType::Canon,
                Some("Filler") => EpisodeType::Filler,
                Some("Mixed") => EpisodeType::Mixed,
                Some("Anime Canon") => EpisodeType::AnimeCanon,
                _ => EpisodeType::Canon,
            },
            title.as_deref().unwrap_or("Untitled"),
            None,
            None,
            None,
        );

        ep_series_data.push(ep_data);
    }

    ep_series_data
}
