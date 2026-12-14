//! The three numbers come from the feed. Never translate an offset, copy a
//! guide absolute or assign a TVmaze ID to a local story from this comparison.
use super::*;

#[derive(serde::Serialize)]
pub(super) struct Link {
    pub source: String,
    pub preceding: String,
    pub following: String,
    pub maze: (i32, i32),
    pub guard: String,
}

fn specific(title: &str) -> bool {
    !matches!(title, "" | "tba" | "tbd" | "untitled" | "unknown")
        && !["", "episode", "ep", "part", "chapter"]
            .iter()
            .any(|prefix| {
                title
                    .strip_prefix(prefix)
                    .is_some_and(|n| n.chars().all(char::is_numeric))
            })
}

fn guard(series: &Series, sources: [&str; 3]) -> String {
    fingerprint(&(
        series.standard,
        series.year,
        &series.ids,
        &series.selected,
        sources.map(|s| {
            series.items.get(s).map(|e| {
                (
                    s,
                    &e.decision,
                    &e.story,
                    e.position,
                    &e.title,
                    e.date,
                    e.blocked,
                    e.confirmed_regular,
                    &e.ids,
                    &e.selected,
                )
            })
        }),
    ))
}

pub(super) fn select(series: &Series, evidence: &[Evidence]) -> Vec<Link> {
    with_titles(series, evidence, specific)
}

pub(super) fn with_titles(
    series: &Series,
    evidence: &[Evidence],
    usable: fn(&str) -> bool,
) -> Vec<Link> {
    if !series.standard {
        return vec![];
    }
    // Count ambiguous slots and split stories even when just one counterpart
    // has a provider record. The signature itself was checked in all three lists.
    let slots = unique(
        series
            .items
            .values()
            .filter_map(|e| Some((e.position?, ()))),
    );
    let stories = unique(
        series
            .items
            .values()
            .filter_map(|e| Some((e.story.as_ref()?, ()))),
    );
    let anchors: BTreeMap<_, _> = evidence
        .iter()
        .filter_map(|x| {
            let ep = series.items.get(&x.source)?;
            let pos = ep.position?;
            let (title, _) = signature(&ep.title, ep.date)?;
            let maze = x.maze_position?;
            if ep.blocked
                || !ep.confirmed_regular
                || ep.decision != x.decision
                || ep.story.as_ref() != Some(&x.story)
                || pos.0 <= 0
                || pos.1 <= 0
                || !usable(&title)
                || slots[&pos].is_none()
                || stories[&x.story].is_none()
                || ep.selected.get("tvmaze").is_some_and(|id| id != &x.tvmaze)
                || ep
                    .ids
                    .iter()
                    .any(|(ns, id)| ns == "tvmaze" && id != &x.tvmaze)
            {
                return None;
            }
            Some((pos, (x, maze)))
        })
        .collect();
    anchors
        .iter()
        .filter_map(|(&(s, n), &(x, maze))| {
            if x.aired || Claim::read(x.raw.as_deref()).proposal().is_none() {
                return None;
            }
            let (prev, _) = anchors.get(&(s, n - 1))?;
            let (next, _) = anchors.get(&(s, n.checked_add(1)?))?;
            if prev.absolute.checked_add(1) != Some(x.absolute)
                || x.absolute.checked_add(1) != Some(next.absolute)
            {
                return None;
            }
            Some(Link {
                source: x.source.clone(),
                preceding: prev.source.clone(),
                following: next.source.clone(),
                maze,
                guard: guard(series, [&prev.source, &x.source, &next.source]),
            })
        })
        .collect()
}

// Called inside the same writer transaction as the individual approval.
// The revision token covers the provider claims. Re-read the identity and
// edition of all three anchors, including changes since the last refresh.
pub(in crate::api) async fn current(
    db: &impl ConnectionTrait,
    scope: &str,
    source: &str,
) -> std::result::Result<bool, DbErr> {
    let Some(row) = db
        .query_one_raw(sql(
            "SELECT h.snapshot_id,l.preceding,l.following,l.guard
         FROM classification_order_link l JOIN classification_head h ON h.scope_id=l.scope_id
         WHERE l.scope_id=? AND l.source_episode_id=? AND h.status='complete'
         AND h.checked_at BETWEEN ? AND ?",
            [
                scope.into(),
                source.into(),
                (Utc::now().timestamp() - 86400).into(),
                Utc::now().timestamp().into(),
            ],
        ))
        .await?
    else {
        return Ok(false);
    };
    let snapshot: String = row.try_get_by_index(0)?;
    let Some(series) = Series::read(db, &snapshot).await? else {
        return Ok(false);
    };
    let prev: String = row.try_get_by_index(1)?;
    let next: String = row.try_get_by_index(2)?;
    let sources = [prev.as_str(), source, next.as_str()];
    if guard(&series, sources) != row.try_get_by_index::<String>(3)? {
        return Ok(false);
    }
    for id in sources {
        let Some(anchor) = series.items.get(id) else {
            return Ok(false);
        };
        let key = signature(&anchor.title, anchor.date);
        if series.items.iter().any(|(other_id, other)| {
            other_id != id
                && (other.story == anchor.story
                    || other.position == anchor.position
                    || signature(&other.title, other.date) == key)
        }) {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::super::compare::Episode as Local;
    use super::*;

    fn window() -> (Series, Vec<Evidence>) {
        let mut series = Series {
            standard: true,
            year: Some(2000),
            ..Default::default()
        };
        let mut rows = vec![];
        for n in 1..=3 {
            let source = n.to_string();
            let story = format!("story{n}");
            series.items.insert(
                source.clone(),
                Local {
                    confirmed_regular: true,
                    decision: source.clone(),
                    story: Some(story.clone()),
                    position: Some((2, n)),
                    title: format!("Voyage {n}"),
                    date: NaiveDate::from_ymd_opt(2000, 1, n as u32),
                    ..Default::default()
                },
            );
            rows.push(Evidence {
                decision: source.clone(),
                source,
                story,
                absolute: n + 36,
                tvmaze: n.to_string(),
                raw: Some("mixed".into()),
                aired: false,
                maze_position: Some((2000, n + 5)),
            });
        }
        (series, rows)
    }
    #[test]
    fn alternate_order_requires_three_distinct_current_regular_stories() {
        let (s, e) = window();
        assert_eq!(select(&s, &e).len(), 1);
        for change in [
            |a: &mut Local| a.blocked = true,
            |a: &mut Local| a.story = Some("story2".into()),
            |a: &mut Local| a.decision = "revised".into(),
            |a: &mut Local| a.confirmed_regular = false,
            |a: &mut Local| a.position = Some((0, 1)),
            |a: &mut Local| a.position = Some((1, 1)),
            |a: &mut Local| a.position = None,
            |a: &mut Local| a.title = "Episode 1".into(),
            |a: &mut Local| a.title = "Untitled".into(),
            |a: &mut Local| a.date = None,
        ] {
            let (mut s, e) = window();
            change(s.items.get_mut("1").unwrap());
            assert!(select(&s, &e).is_empty());
        }
    }

    #[test]
    fn alternate_order_rejects_offsets_cuts_collisions_and_unlinked_neighbours() {
        let (mut s, mut e) = window();
        assert!(select(&s, &e[1..]).is_empty());
        s.standard = false;
        assert!(select(&s, &e).is_empty());
        s.standard = true;
        e[2].absolute += 1;
        assert!(select(&s, &e).is_empty());
        e[2].absolute -= 1;
        e[2].maze_position = None;
        assert!(select(&s, &e).is_empty());
        e[2].maze_position = Some((1, 40));
        s.items.insert(
            "4".into(),
            Local {
                position: Some((2, 1)),
                ..Default::default()
            },
        );
        assert!(select(&s, &e).is_empty());
    }
}
