use super::*;
use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, TimeDelta, Utc};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

type LibraryShows = StoredValue<HashMap<String, Summary>>;
type Schedule = RwSignal<Option<Result<Vec<Broadcast>, ServerFnError>>>;

impl Airtime {
    fn date(self) -> NaiveDate {
        match self {
            Self::Episode { at, .. } => at.with_timezone(&Local).date_naive(),
            Self::Premiere(date) => date,
        }
    }

    fn time(self) -> Option<DateTime<Utc>> {
        match self {
            Self::Episode { at, .. } => Some(at),
            Self::Premiere(_) => None,
        }
    }

    fn number(self) -> u32 {
        match self {
            Self::Episode { number, .. } => number,
            Self::Premiere(_) => 1,
        }
    }

    fn is_premiere(self) -> bool {
        self.number() == 1
    }
}

fn schedule(range: CalendarRange, shows: LibraryShows) -> Schedule {
    let data = RwSignal::new(None);
    let load = move || {
        spawn_local(async move {
            let mut result = get_calendar(range).await;
            if data.is_disposed() {
                return;
            }
            if let Ok(items) = &mut result {
                shows.with_value(|shows| items.retain(|item| shows.contains_key(&item.library_id)));
            }
            data.try_set(Some(result));
        })
    };
    Effect::new(move |_| {
        load();
        if let Ok(timer) = set_interval_with_handle(load, Duration::from_secs(900)) {
            on_cleanup(move || timer.clear());
        }
    });
    data
}

#[component]
pub(super) fn Calendar(shows: Vec<Summary>) -> impl IntoView {
    let empty = shows.is_empty();
    let shows = StoredValue::new(
        shows
            .into_iter()
            .map(|s| (s.id.clone(), s))
            .collect::<HashMap<_, _>>(),
    );
    // Server and browser may be on different days. Start the week in the browser.
    let today = RwSignal::new(None);
    Effect::new(move |_| {
        let tick = move || {
            let date = Local::now().date_naive();
            if today.get_untracked() != Some(date) {
                today.set(Some(date));
            }
        };
        tick();
        if let Ok(timer) = set_interval_with_handle(tick, Duration::from_secs(60)) {
            on_cleanup(move || timer.clear());
        }
    });
    view! {
        <div class="discover calendar">
            <div class="wrap">

                {if empty {
                    view! {
                        <h1>"Airing calendar"</h1>
                        <div class="no-feed calendar-sync">
                            <p>"Sync your Plex library to see episode airings and season premieres."</p>
                            <SyncButton />
                        </div>
                    }.into_any()
                } else {
                    view! {
                        {move || today.get().map(|today| view! { <ScheduleView today=today shows=shows /> })}
                    }.into_any()
                }}
                <footer>
                    "Schedule from "
                    <a href="https://anilist.co/" target="_blank" rel="noopener noreferrer">"AniList"</a>
                    " · Local airtimes · S?? means the season number is unconfirmed."
                </footer>
            </div>
        </div>
    }
}

fn monday(day: NaiveDate) -> NaiveDate {
    day - Days::new(day.weekday().num_days_from_monday().into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Period {
    start: NaiveDate,
    month: Option<NaiveDate>,
    weeks: usize,
}

impl Period {
    fn new(date: NaiveDate, monthly: bool) -> Self {
        if !monthly {
            return Self {
                start: monday(date),
                month: None,
                weeks: 1,
            };
        }
        let first = date.with_day(1).unwrap();
        let start = monday(first);
        let next = first + Months::new(1);
        let weeks = ((next - start).num_days() as usize).div_ceil(7);
        Self {
            start,
            month: Some(first),
            weeks,
        }
    }

    fn label(self) -> String {
        if let Some(first) = self.month {
            return first.format("%B %Y").to_string();
        }
        let sunday = self.start + Days::new(6);
        let format = if self.start.year() == sunday.year() {
            "%b %-d"
        } else {
            "%b %-d, %Y"
        };
        format!(
            "{} – {}",
            self.start.format(format),
            sunday.format("%b %-d, %Y")
        )
    }
}

#[component]
fn ScheduleView(today: NaiveDate, shows: LibraryShows) -> impl IntoView {
    let premieres = schedule(CalendarRange::Premieres, shows);
    let selected = RwSignal::new(today);
    let monthly = RwSignal::new(true);
    let period = Memo::new(move |_| Period::new(selected.get(), monthly.get()));
    let first = today.with_day(1).unwrap() - Months::new(1);
    let end = first + Months::new(5);
    let shift = move |forward| {
        let date = selected.get();
        match (monthly.get(), forward) {
            (true, true) => date + Months::new(1),
            (true, false) => date - Months::new(1),
            (false, true) => date + TimeDelta::weeks(1),
            (false, false) => date - TimeDelta::weeks(1),
        }
    };
    view! {
        <div class="calendar-bar">
            <h1 aria-live="polite">{move || period.get().label()}</h1>
            <div class="calendar-controls">
                <button aria-label=move || if monthly.get() { "Previous month" } else { "Previous week" }
                    disabled=move || { shift(false) < first }
                    on:click=move |_| selected.set(shift(false))>
                    <Icon name="back" />
                </button>
                <button on:click=move |_| selected.set(today)>"Today"</button>
                <button aria-label=move || if monthly.get() { "Next month" } else { "Next week" }
                    disabled=move || { shift(true) >= end }
                    on:click=move |_| selected.set(shift(true))>
                    <Icon name="arrow" />
                </button>
            </div>
            <div class="calendar-controls modes">
                <button aria-pressed=move || monthly.get().to_string() on:click=move |_| monthly.set(true)>"Month"</button>
                <button aria-pressed=move || (!monthly.get()).to_string() on:click=move |_| monthly.set(false)>"Week"</button>
            </div>
        </div>
        <div class="calendar-key">
            <span><i/>"Episode"</span>
            <span class="premiere"><i/>"Season premiere"</span>
            <span class="finale"><i/>"Season finale"</span>
        </div>
        {move || view! {
            <CalendarGrid period=period.get() today=today selected=selected shows=shows premieres=premieres />
        }}
        <section class="premieres">
            <div class="toolbar">
                <h2>"New seasons"</h2>
                <small>"Next 90 days"</small>
            </div>
            {move || match premieres.get() {
                None => view! { <p class="muted">"Checking season premieres…"</p> }.into_any(),
                Some(Err(_)) => view! { <p class="muted">"Season dates are temporarily unavailable."</p> }.into_any(),
                Some(Ok(mut items)) => {
                    let now = Utc::now();
                    items.retain(|b| {
                        let date = b.when.date();
                        date >= today && date < today + Days::new(90) && b.when.time().is_none_or(|at| at > now)
                    });
                    items.sort_by_key(|b| (b.when.date(), b.when.time()));
                    if items.is_empty() {
                        return view! { <p class="muted">"No new season dates announced for your library in the next 90 days."</p> }.into_any();
                    }
                    view! {
                        <div class="season-list">
                            {items.into_iter().map(|item| {
                                let date = item.when.date();
                                view! {
                                    <div>
                                        <time datetime=date.to_string()>{date.format("%a, %b %-d").to_string()}</time>
                                        <Event item=item shows=shows />
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any()
                }
            }}
        </section>
    }
}

#[component]
fn CalendarGrid(
    period: Period,
    today: NaiveDate,
    selected: RwSignal<NaiveDate>,
    shows: LibraryShows,
    premieres: Schedule,
) -> impl IntoView {
    let weeks = (0..period.weeks)
        .map(|i| {
            let start = period.start + Days::new(7 * i as u64);
            schedule(CalendarRange::Week(start), shows)
        })
        .collect::<Vec<_>>();
    let monthly = period.month.is_some();
    view! {
        <div class="calendar-grid" class:monthly=monthly role="region" aria-label="Airing calendar">
            <div class="weekdays">
                {["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].into_iter()
                    .map(|name| view! { <span>{name}</span> }).collect_view()}
            </div>
            {move || {
                let mut days = vec![Vec::new(); period.weeks * 7];
                let mut loading = premieres.with(Option::is_none);
                let mut offline = false;
                let mut seen = HashSet::new();
                // Each week has a timezone buffer. Deduplicate before placing
                // broadcasts, preferring a timed first episode over its announcement.
                for week in &weeks {
                    match week.get() {
                        None => loading = true,
                        Some(Err(_)) => offline = true,
                        Some(Ok(items)) => place(items, period.start, &mut seen, &mut days),
                    }
                }
                if let Some(Ok(starts)) = premieres.get() {
                    place(starts, period.start, &mut seen, &mut days);
                }
                for day in &mut days {
                    day.sort_by_key(|b| b.when.time());
                }
                let agenda = days.clone();
                let message = if offline {
                    Some("Some airings are temporarily unavailable.")
                } else if loading {
                    Some("Loading airings…")
                } else if days.iter().all(Vec::is_empty) {
                    Some("No airings scheduled for your library in this period.")
                } else {
                    None
                };
                view! {
                    <div class="dates">
                        {days.into_iter().enumerate().map(|(i, items)| {
                            let date = period.start + Days::new(i as u64);
                            let outside = period.month.is_some_and(|first| first.month() != date.month());
                            let label = date.format("%A, %B %-d").to_string();
                            let count = items.len();
                            view! {
                                <div class="day" class:today=date==today class:outside=outside
                                    class:chosen=move || selected.get()==date data-date=date.to_string()>
                                    <time datetime=date.to_string() aria-current=(date==today).then_some("date")>
                                        <span>{date.format("%a").to_string()}</span>
                                        {date.day()}
                                    </time>
                                    {monthly.then(|| view! {
                                        <button class="choose-date"
                                            aria-label=format!("{label}, {count} scheduled")
                                            aria-pressed=move || (selected.get()==date).to_string()
                                            disabled=outside
                                            on:click=move |_| selected.set(date)>
                                        </button>
                                    })}
                                    <div class="markers" aria-hidden="true">
                                        {items.iter().take(4).map(|item| view! {
                                            <i class:premiere=item.when.is_premiere() class:finale=item.finale />
                                        }).collect_view()}
                                    </div>
                                    <div class="entries">
                                        {items.into_iter().map(|item| view! { <Event item=item shows=shows /> }).collect_view()}
                                    </div>
                                </div>
                            }
                        }).collect_view()}
                    </div>
                    <div class="day-agenda">
                        {move || {
                            let date = selected.get();
                            let items = agenda.get((date - period.start).num_days() as usize).cloned().unwrap_or_default();
                            view! {
                                <h2>{date.format("%A, %B %-d").to_string()}</h2>
                                {(items.is_empty() && !loading && !offline).then(|| view! { <small>"No episodes scheduled"</small> })}
                                {items.into_iter().map(|item| view! { <Event item=item shows=shows /> }).collect_view()}
                            }
                        }}
                    </div>
                    {message.map(|text| view! { <p class="calendar-message" role="status">{text}</p> })}
                }
            }}
        </div>
    }
}

fn place(
    items: Vec<Broadcast>,
    start: NaiveDate,
    seen: &mut HashSet<(u32, u32)>,
    days: &mut [Vec<Broadcast>],
) {
    for item in items {
        if seen.insert((item.id, item.when.number())) {
            let index = (item.when.date() - start).num_days();
            if let Some(day) = days.get_mut(index as usize) {
                day.push(item);
            }
        }
    }
}

#[component]
fn Event(item: Broadcast, shows: LibraryShows) -> impl IntoView {
    let name = shows.with_value(|shows| shows[&item.library_id].title.clone());
    let season = item
        .season
        .map_or_else(|| "??".to_string(), |n| format!("{n:02}"));
    let code = format!("S{season}E{:02}", item.when.number());
    let kind = if item.when.is_premiere() {
        "Season premiere"
    } else if item.finale {
        "Season finale"
    } else {
        "Episode"
    };
    let date = item.when.date().format("%a, %b %-d").to_string();
    let clock = item.when.time().map_or_else(
        || "Time TBA".into(),
        |t| t.with_timezone(&Local).format("%-I:%M %p").to_string(),
    );
    let label = format!("{name} {code} · {kind} · {date} · {clock}");
    view! {
        <a class="broadcast" class:premiere=item.when.is_premiere() class:finale=item.finale
            href=link(&item.library_id) title=label.clone() aria-label=label>
            <span>{name}</span>" "<b>{code}</b>
        </a>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_include_complete_weeks_across_leap_days_and_year_boundaries() {
        for (day, start, weeks) in [
            ("2021-02-01", "2021-02-01", 4),
            ("2024-02-29", "2024-01-29", 5),
            ("2024-12-31", "2024-11-25", 6),
            ("2025-01-01", "2024-12-30", 5),
        ] {
            let range = Period::new(day.parse().unwrap(), true);
            assert_eq!(range.start.to_string(), start);
            assert_eq!(range.weeks, weeks);
        }
    }
}
