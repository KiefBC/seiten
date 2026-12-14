use super::*;
use crate::{AppState, IdentityPreview};
use sea_orm::TransactionTrait;

fn link(ns: &str, id: &str) -> Option<(String, String)> {
    let (name, url) = match ns {
        "tvmaze" => ("TVmaze", "https://www.tvmaze.com/shows/"),
        "tvdb" => ("TheTVDB", "https://thetvdb.com/dereferrer/series/"),
        "tmdb" => ("TMDB", "https://www.themoviedb.org/tv/"),
        "imdb" => ("IMDb", "https://www.imdb.com/title/"),
        _ => return None,
    };
    Some((format!("{name} {id}"), format!("{url}{id}")))
}

fn change(out: &mut IdentityPreview, changes: &Changes, kind: &str, id: &str, label: &str) {
    match changes.resolve(kind, id) {
        Ok(Some(next)) => {
            out.messages.push(format!("{label} · TheTVDB reports a merge {id} → {next}. Check the replacement before changing the match."));
            if kind == "series" {
                if let Some(l) = link("tvdb", &next) {
                    if !out.series.contains(&l) {
                        out.series.push(l)
                    }
                }
            }
        }
        Err(Failure::Deleted) => out.messages.push(format!(
            "{label} · TheTVDB reported deletion of {id}. Check for a new record."
        )),
        Err(Failure::Conflict) => out.messages.push(format!(
            "{label} · Inconsistent TheTVDB merge history for {id}. Keep the existing match."
        )),
        _ => {}
    }
}

pub async fn preview(state: &AppState, key: &str) -> crate::api::Result<IdentityPreview> {
    let tx = state.db.begin().await?;
    let mut out = IdentityPreview::default();
    let query="SELECT h.snapshot_id,p.previous_id FROM plex_shows s JOIN source_entry e
       ON e.provider='plex' AND e.instance=s.machine AND e.library=s.section AND e.external_key=s.rating_key
       JOIN provider_head h ON h.entry_id=e.id JOIN provider_snapshot p ON p.id=h.snapshot_id WHERE s.rating_key=?";
    let Some(row) = tx.query_one_raw(sql(query, [key.into()])).await? else {
        out.messages
            .push("Sync Plex to capture identifiers.".into());
        return Ok(out);
    };
    let snapshot: String = row.try_get_by_index(0)?;
    let prior: Option<String> = row.try_get_by_index(1)?;
    let Some(series) = Series::read(&tx, &snapshot).await? else {
        return Ok(out);
    };
    let mut observed = BTreeMap::<(Option<String>, String), BTreeSet<String>>::new();
    let previous=tx.query_all_raw(sql(
        "SELECT source_episode_id,namespace,external_id FROM plex_guid WHERE snapshot_id=? AND namespace!='plex'",
        [prior.into()],
    )).await?;
    for r in previous {
        observed
            .entry((r.try_get_by_index(0)?, r.try_get_by_index(1)?))
            .or_default()
            .insert(r.try_get_by_index(2)?);
    }
    for ((source, ns), before) in &observed {
        let (label, ids) = match source {
            None => ("Series".to_owned(), &series.ids),
            Some(source) => {
                let Some(ep) = series.items.get(source) else {
                    continue;
                };
                let label = ep
                    .position
                    .map(|(s, n)| format!("S{s:02} E{n:02}"))
                    .unwrap_or_else(|| "Unnumbered".into());
                (label, &ep.ids)
            }
        };
        if !ids.iter().any(|(namespace, _)| namespace == ns) {
            let old = before.iter().cloned().collect::<Vec<_>>().join(", ");
            out.messages.push(format!(
                "{label} · Plex no longer supplies {ns} {old}. Previous evidence retained."
            ));
        }
    }
    let changes = worker::saved_changes(&tx).await?;
    out.reviews = review::list(&tx, &series, &changes)
        .await?
        .into_iter()
        .map(|item| item.view)
        .collect();
    let mut positions = vec![];
    for (source, ids) in std::iter::once((None, &series.ids)).chain(
        series
            .items
            .iter()
            .map(|(id, ep)| (Some(id.clone()), &ep.ids)),
    ) {
        let label = source
            .as_ref()
            .and_then(|s| series.items[s].position)
            .map(|(s, n)| format!("S{s:02} E{n:02}"))
            .unwrap_or_else(|| "Series".into());
        let mut seen = BTreeSet::new();
        for (ns, id) in ids {
            if ns == "plex" {
                continue;
            }
            if ns == "tvdb" {
                change(
                    &mut out,
                    &changes,
                    if source.is_some() {
                        "episodes"
                    } else {
                        "series"
                    },
                    id,
                    &label,
                );
            }
            if source.is_none() {
                if let Some(l) = link(ns, id) {
                    out.series.push(l)
                }
            }
            if !seen.insert(ns) {
                out.messages.push(format!(
                    "{label} · conflicting {ns} identifiers. Check the Plex match."
                ))
            }
            if let Some(old) = observed
                .get(&(source.clone(), ns.clone()))
                .filter(|set| !set.contains(id))
            {
                out.messages.push(format!(
                    "{label} · Plex changed {ns} {} → {id}. Verify the edition.",
                    old.iter().cloned().collect::<Vec<_>>().join(", ")
                ));
            }
        }
        if let Some(source) = source.filter(|_| !seen.is_empty()) {
            out.observed += 1;
            let keys = ids
                .iter()
                .filter(|(ns, _)| ns != "plex")
                .map(|(ns, id)| format!("{ns} {id}"))
                .collect::<Vec<_>>();
            positions.push((
                series.items[&source].position,
                format!("{label} · Plex · {}", keys.join(" · ")),
            ));
        }
    }
    positions.sort();
    out.episodes
        .extend(positions.into_iter().map(|(_, line)| line));
    if !series.aliases.is_empty() {
        out.messages.push(format!(
            "Reviewed TVDB series aliases · {}. A filename match alone cannot verify a merge.",
            series
                .aliases
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
        for alias in &series.aliases {
            change(&mut out, &changes, "series", alias, "Reviewed series");
            if let Some(l) = link("tvdb", alias) {
                if !out.series.contains(&l) {
                    out.series.push(l)
                }
            }
        }
    }
    let mut latest = BTreeSet::new();
    let mut good = BTreeSet::new();
    let checks=tx.query_all_raw(sql(
        "SELECT id,provider,status,series_id,note,ordering FROM provider_check WHERE snapshot_id=? ORDER BY checked_at DESC,id",
        [snapshot.into()],
    )).await?;
    for row in checks {
        let check: String = row.try_get_by_index(0)?;
        let ns: String = row.try_get_by_index(1)?;
        let status: String = row.try_get_by_index(2)?;
        let note: String = row.try_get_by_index(4)?;
        let order: String = row.try_get_by_index(5)?;
        let recent = latest.insert(ns.clone());
        if status != "complete" {
            if recent {
                out.messages
                    .push(format!("{ns} · {note}. Previous evidence retained."))
            }
            continue;
        }
        if !good.insert(ns.clone()) {
            continue;
        }
        if let Some(l) = link(&ns, &row.try_get_by_index::<String>(3)?) {
            out.providers.push(l)
        }
        if !note.is_empty() && !note.starts_with("Series merge") {
            out.messages.push(note)
        }
        let mut matched = 0;
        let mut total = 0;
        let refs = tx
            .query_all_raw(sql(
                "SELECT r.source_episode_id,r.external_id,r.season,r.number,r.basis,r.decision_id
        FROM provider_reference r WHERE r.check_id=? ORDER BY r.season,r.number",
                [check.into()],
            ))
            .await?;
        for r in refs {
            let source: String = r.try_get_by_index(0)?;
            let Some(ep) = series.items.get(&source) else {
                continue;
            };
            total += 1;
            let basis: String = r.try_get_by_index(4)?;
            let same = !ep.blocked && ep.decision == r.try_get_by_index::<String>(5)?;
            if same
                && matches!(
                    basis.as_str(),
                    "identifier and position"
                        | "title and position"
                        | "identifier, title, date and position"
                )
            {
                matched += 1;
            }
            let position = ep
                .position
                .map(|(s, n)| format!("S{s:02} E{n:02}"))
                .unwrap_or_else(|| "Unnumbered".into());
            let id = r.try_get_by_index::<Option<String>>(1)?.unwrap_or_default();
            let order_change = r
                .try_get_by_index::<Option<i32>>(2)?
                .zip(r.try_get_by_index::<Option<i32>>(3)?)
                .filter(|p| Some(*p) != ep.position)
                .map(|(s, n)| format!(" → S{s:02} E{n:02}"))
                .unwrap_or_default();
            let reason = if same {
                basis.as_str()
            } else {
                "check local identity"
            };
            let line = format!("{position}{order_change} · {ns} {id} · {reason}");
            if !same
                || reason == "identifier conflict"
                || reason.starts_with("merge")
                || reason.contains("deletion")
            {
                out.messages.push(line.clone())
            }
            out.episodes.push(line);
        }
        let cached = if recent {
            ""
        } else {
            " · last successful check"
        };
        out.messages.push(format!(
            "{ns} · {order} order · {matched} of {total} corroborated{cached}"
        ));
    }
    let mut seen = BTreeSet::new();
    out.messages.retain(|m| seen.insert(m.clone()));
    tx.commit().await?;
    Ok(out)
}
