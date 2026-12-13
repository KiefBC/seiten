use super::*;
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, TimeDelta, Utc};
use std::{collections::HashMap, time::Duration};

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

    fn is_premiere(self) -> bool {
        matches!(self, Self::Premiere(_) | Self::Episode { number: 1, .. })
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
                <h1>"Airing calendar"</h1>
                <p class="calendar-intro">"Currently airing in your Plex library · Local time"</p>
                {if empty {
                    view! {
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
                    ". Premieres without a time use the announced date."
                </footer>
            </div>
        </div>
    }
}

fn week_label(monday: NaiveDate) -> String {
    let sunday = monday + Days::new(6);
    let start = if monday.year() == sunday.year() {
        "%b %-d"
    } else {
        "%b %-d, %Y"
    };
    format!("{} – {}", monday.format(start), sunday.format("%b %-d, %Y"))
}

#[component]
fn ScheduleView(today: NaiveDate, shows: LibraryShows) -> impl IntoView {
    let premieres = schedule(CalendarRange::Premieres, shows);
    let current = today - Days::new(today.weekday().num_days_from_monday().into());
    let offset = RwSignal::new(0);
    let monday = move || current + TimeDelta::weeks(offset.get());
    view! {
        <div class="toolbar week-toolbar">
            <h2 aria-live="polite">{move || week_label(monday())}</h2>
            <div class="rail-controls">
                <button aria-label="Previous week" disabled=move || { offset.get() <= -1 }
                    on:click=move |_| offset.update(|n| *n -= 1)>
                    <Icon name="back" />
                </button>
                <button class="this-week" on:click=move |_| offset.set(0)>"Today"</button>
                <button aria-label="Next week" disabled=move || { offset.get() >= 13 }
                    on:click=move |_| offset.update(|n| *n += 1)>
                    <Icon name="arrow" />
                </button>
            </div>
        </div>
        {move || view! { <Week start=monday() today=today shows=shows premieres=premieres /> }}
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
                            {items.into_iter().map(|item| view! { <Event item=item shows=shows overview=true /> }).collect_view()}
                        </div>
                    }.into_any()
                }
            }}
        </section>
    }
}

#[component]
fn Week(
    start: NaiveDate,
    today: NaiveDate,
    shows: LibraryShows,
    premieres: Schedule,
) -> impl IntoView {
    let week = schedule(CalendarRange::Week(start), shows);
    move || {
        let Some(result) = week.get() else {
            return view! { <p class="no-feed">"Loading this week’s schedule…"</p> }.into_any();
        };
        let Ok(mut items) = result else {
            return view! { <p class="no-feed">"AniList’s weekly schedule is temporarily unavailable."</p> }.into_any();
        };
        // A confirmed first broadcast supersedes a date-only announcement,
        // even if local time moves it to the previous day.
        if let Some(Ok(starts)) = premieres.get() {
            for item in starts {
                if !items
                    .iter()
                    .any(|b| b.id == item.id && b.when.is_premiere())
                {
                    items.push(item);
                }
            }
        }
        items.sort_by_key(|b| b.when.time());
        let mut days = [const { Vec::new() }; 7];
        for item in items {
            let index = (item.when.date() - start).num_days();
            if (0..7).contains(&index) {
                days[index as usize].push(item);
            }
        }
        let empty = days.iter().all(Vec::is_empty);
        view! {
            <div class="week">
                {days.into_iter().enumerate().map(|(i, items)| {
                    let date = start + Days::new(i as u64);
                    let quiet = items.is_empty();
                    view! {
                        <section class="day" class:today=date==today class:quiet=quiet>
                            <h3>
                                {date.format("%A").to_string()}
                                <time datetime=date.to_string() aria-current=(date==today).then_some("date")>
                                    {date.day()}
                                </time>
                            </h3>
                            {items.into_iter().map(|item| view! { <Event item=item shows=shows overview=false /> }).collect_view()}
                        </section>
                    }
                }).collect_view()}
            </div>
            {empty.then(|| view! { <p class="empty">"No episodes scheduled for your library this week."</p> })}
        }.into_any()
    }
}

#[component]
fn Event(item: Broadcast, shows: LibraryShows, overview: bool) -> impl IntoView {
    let poster =
        shows.with_value(|shows| shows.get(&item.library_id).and_then(|s| s.poster.clone()));
    let date = item.when.date();
    let time = item.when.time();
    let clock = time.map(|t| t.with_timezone(&Local).format("%-I:%M %p").to_string());
    let stamp = if overview {
        let day = date.format("%a, %b %-d");
        clock.map_or_else(|| day.to_string(), |clock| format!("{day} · {clock}"))
    } else {
        clock.unwrap_or_else(|| "Time TBA".into())
    };
    let episode = match item.when {
        Airtime::Episode { number, .. } if number > 1 => format!("Episode {number}"),
        _ => "Season premiere".to_owned(),
    };
    view! {
        <a class="broadcast" href=link(&item.library_id)>
            <div class="cover fallback">
                <Poster poster=item.image alternate=poster />
            </div>
            <time datetime=time.map(|t| t.to_rfc3339()).unwrap_or_else(|| date.to_string())>
                {stamp}
            </time>
            <strong>{item.title}</strong>
            {(!overview).then(|| view! { <small class:premiere=item.when.is_premiere()>{episode}</small> })}
        </a>
    }
}
