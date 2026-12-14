use super::*;

#[derive(FromQueryResult)]
struct Head {
    revision: String,
    scope: String,
    unavailable: bool,
    checked_at: i64,
}

#[derive(FromQueryResult)]
struct Reference {
    ordinal: i64,
    source_episode_id: Option<String>,
    source_revision_id: Option<String>,
    decision_id: Option<String>,
    location_id: Option<String>,
    generation: Option<i64>,
    expected_bytes: Option<i64>,
    version_key: Option<String>,
    part_key: Option<String>,
    part_number: i64,
    part_count: i64,
    issue: String,
    origin: String,
    edition: Option<String>,
    manifest: String,
    content: Option<String>,
    anchor: Option<String>,
    instance: String,
    library: String,
    show_key: String,
    item_key: String,
}
impl Reference {
    fn key(&self) -> [String; 4] {
        [
            self.instance.clone(),
            self.library.clone(),
            self.show_key.clone(),
            self.item_key.clone(),
        ]
    }
}
#[derive(Default)]
struct Group {
    expected: i64,
    parts: HashSet<i64>,
    files: HashSet<String>,
    ids: HashSet<String>,
    invalid: bool,
}
impl Group {
    fn add(&mut self, r: &Reference, eligible: bool) {
        self.invalid |= !eligible
            || (self.expected != 0 && r.part_count != self.expected)
            || !self.parts.insert(r.part_number)
            || !self.files.insert(r.content.clone().unwrap_or_default())
            || !self.ids.insert(r.part_key.clone().unwrap_or_default());
        self.expected = r.part_count;
    }
    fn complete(&self) -> bool {
        !self.invalid && self.parts.len() as i64 == self.expected
    }
}

#[derive(Default)]
struct File {
    row: AuditRow,
    ready: bool,
    pointer: Option<String>,
    conflict: bool,
    ambiguous: bool,
    stale: bool,

    groups: Vec<String>,
    accepted_group: Option<String>,
    rejected: Option<(String, i64)>,
}

pub(super) struct Snapshot {
    pub(super) report: MediaAudit,
    pub(super) revision: Option<String>,
}

pub(crate) async fn report(state: &AppState, page: u32, filter: AuditFilter) -> Result<MediaAudit> {
    let tx = state.db.begin().await?;
    let mut report = snapshot(&tx, state.scanner.roots().map_err(|_| invalid())?)
        .await?
        .report;
    tx.commit().await?;
    report.rows.retain(|r| {
        filter == AuditFilter::All
            || r.status == filter
            || (filter == AuditFilter::Reviewed && r.decision == "accepted")
    });
    report.total = report.rows.len();
    report.rows = report
        .rows
        .into_iter()
        .skip((page as usize).saturating_mul(12))
        .take(12)
        .collect();
    Ok(report)
}

pub(super) async fn snapshot(tx: &DatabaseTransaction, roots: &[Root]) -> Result<Snapshot> {
    let head = Head::find_by_statement(sql("SELECT * FROM media_audit WHERE current_slot=1", []))
        .one(tx)
        .await?;
    let current = inventory(tx, roots).await?;
    // Pending and suspect paths can block a fallback but cannot supply evidence.
    let spellings = paths::LocalPaths::new(&current);
    let mut locations = 0;
    let mut files = BTreeMap::<String, File>::new();
    let mut live = HashMap::new();
    for (key @ (root, _), loc) in current.iter().filter(|(_, l)| l.present) {
        locations += 1;
        if loc.ready {
            live.insert(loc.id.as_str(), (loc, spellings.unique(key)));
        }
        if let Some(id) = &loc.content {
            let f = files.entry(id.clone()).or_default();
            f.row.id = id.clone();
            f.row.copies += 1;
            if f.row.locations.len() < 6 {
                f.row.locations.push(format!(
                    "{} · {}",
                    root,
                    loc.id.chars().take(8).collect::<String>()
                ));
            }
            f.row.bytes = loc.size;
            f.ready |= loc.ready;
        }
    }
    let mut result = MediaAudit {
        locations,
        unique: files.len(),
        configured: roots.iter().any(|r| !r.plex.is_empty()),
        ..Default::default()
    };
    let episodes = if result.configured {
        ledger(tx, roots).await?
    } else {
        Ledger::new()
    };
    let denominator = episodes
        .values()
        .filter(|e| e.source.state.as_deref() == Some("confirmed"))
        .flat_map(|e| &e.stories)
        .collect::<HashSet<_>>();
    result.denominator = denominator.len();
    let mut accepted_groups = HashMap::<String, Group>::new();
    reviews(tx, &mut files, &mut accepted_groups).await?;
    let mut groups = HashMap::new();
    if let Some(h) = &head {
        result.checked_at = Some(h.checked_at);
        result.unavailable = h.unavailable || h.scope != scope(roots);
        references(
            tx,
            &h.revision,
            &mut files,
            &mut groups,
            &live,
            &episodes,
            &mut result,
        )
        .await?;
    }
    let revision = head.map(|h| h.revision);
    let mut reported = HashSet::new();
    let mut reviewed = HashSet::new();
    // A conflict on any member suspends the whole ordered version.
    for f in files.values_mut() {
        let row = &f.row;
        let accepted = row.decision == "accepted";
        if let Some(first) = row.options.iter().find(|o| o.eligible) {
            f.conflict |= row.options.iter().any(|o| {
                o.eligible
                    && (o.stories != first.stories
                        || o.parts != first.parts
                        || o.part != first.part)
            }) || (accepted
                && (row.reviewed_stories != first.stories
                    || f.accepted_group.is_some() != (first.parts > 1)));
        }
        if f.conflict || f.ambiguous || f.stale {
            for key in &f.groups {
                if let Some(group) = groups.get_mut(key) {
                    group.invalid = true;
                }
            }
        }
    }
    result.incomplete = groups
        .values()
        .filter(|g| g.expected > 1 && !g.complete())
        .count();
    for mut f in files.into_values() {
        let row = &mut f.row;
        let accepted = row.decision == "accepted";
        let complete = f.groups.iter().any(|key| groups[key].complete());
        let incomplete = !complete && f.groups.iter().any(|key| groups[key].expected > 1);
        if f.accepted_group
            .as_ref()
            .is_some_and(|key| !accepted_groups[key].complete())
        {
            row.notes
                .push("Only part of this release has been reviewed or is still present.".into());
        }
        if accepted
            && f.ready
            && f.accepted_group
                .as_ref()
                .is_none_or(|key| accepted_groups[key].complete())
        {
            reviewed.extend(row.reviewed_stories.iter().cloned());
        }
        if complete && !f.conflict && !f.ambiguous && !f.stale {
            for o in row.options.iter().filter(|o| o.eligible) {
                reported.extend(o.stories.iter().cloned());
            }
        }
        result.conflicts += usize::from(f.conflict);
        result.stale += usize::from(f.stale || !f.ready);

        row.status = if f.conflict {
            AuditFilter::Conflict
        } else if f.stale || !f.ready {
            AuditFilter::Stale
        } else if f.ambiguous {
            AuditFilter::Ambiguous
        } else if incomplete {
            AuditFilter::Incomplete
        } else if accepted {
            AuditFilter::Reviewed
        } else if complete {
            AuditFilter::Reported
        } else {
            AuditFilter::Unlinked
        };
        result.unlinked += usize::from(row.status == AuditFilter::Unlinked);
        row.token = digest((&revision, &f.pointer, &row));
        result.rows.push(f.row);
    }
    result.reported = reported.len();
    result.reviewed = reviewed.len();
    Ok(Snapshot {
        report: result,
        revision,
    })
}

async fn reviews(
    tx: &DatabaseTransaction,
    files: &mut BTreeMap<String, File>,
    accepted: &mut HashMap<String, Group>,
) -> Result<()> {
    let rows=tx.query_all_raw(sql("SELECT d.id,d.content_id,d.state,r.manifest,r.part_number,p.story_episode_id
        FROM current_media_link c JOIN media_link_decision d ON c.decision_id=d.id
        LEFT JOIN media_source_ref r ON r.revision=d.evidence_revision AND r.ordinal=d.evidence_ordinal
        LEFT JOIN media_link_part p ON p.decision_id=d.id ORDER BY d.id,p.sequence",[])).await?;
    for r in rows {
        let Some(f) = files.get_mut(&r.try_get::<String>("", "content_id")?) else {
            continue;
        };
        f.pointer = Some(r.try_get("", "id")?);
        f.row.decision = r.try_get("", "state")?;
        if let Some(id) = r.try_get::<Option<String>>("", "story_episode_id")? {
            f.row.reviewed_stories.push(id);
        }
        if f.row.decision == "rejected" {
            f.rejected = Some((r.try_get("", "manifest")?, r.try_get("", "part_number")?));
        }
    }
    let parts = Reference::find_by_statement(sql(
        "SELECT r.*,d.content_id AS content,NULL AS anchor,NULL AS edition,'plex' AS origin
        FROM current_media_link c JOIN media_link_decision d ON c.decision_id=d.id
        JOIN media_source_ref r ON r.revision=d.evidence_revision AND r.ordinal=d.evidence_ordinal
        WHERE d.state='accepted' AND r.part_count>1",
        [],
    ))
    .all(tx)
    .await?;
    for r in parts {
        let Some(f) = r.content.as_ref().and_then(|id| files.get_mut(id)) else {
            continue;
        };
        let key = digest((&r.source_episode_id, &r.manifest, &f.row.reviewed_stories));
        accepted.entry(key.clone()).or_default().add(&r, f.ready);
        f.accepted_group = Some(key);
    }
    Ok(())
}

async fn references(
    tx: &DatabaseTransaction,
    revision: &str,
    files: &mut BTreeMap<String, File>,
    groups: &mut HashMap<String, Group>,
    live: &HashMap<&str, (&Location, bool)>,
    episodes: &Ledger,
    result: &mut MediaAudit,
) -> Result<()> {
    let refs=Reference::find_by_statement(sql("SELECT r.*,o.content_id AS content,a.decision_id AS anchor,c.edition,c.origin
        FROM media_source_ref r JOIN media_claim c ON c.revision=r.revision AND c.ordinal=r.ordinal AND c.sequence=1
        LEFT JOIN observation_content o ON o.location_id=r.location_id AND o.generation=r.generation
        LEFT JOIN media_source_anchor a ON a.content_id=o.content_id AND a.source_episode_id=r.source_episode_id
        WHERE r.revision=? ORDER BY r.ordinal",[revision.into()])).all(tx).await?;
    let mut claims = HashMap::<i64, Vec<String>>::new();
    for row in tx.query_all_raw(sql("SELECT ordinal,story_episode_id FROM media_claim WHERE revision=? AND story_episode_id IS NOT NULL ORDER BY ordinal,sequence",[revision.into()])).await?{
        claims.entry(row.try_get("","ordinal")?).or_default().push(row.try_get("","story_episode_id")?);
    }
    let mut anchors = HashMap::<String, Vec<String>>::new();
    for row in tx
        .query_all_raw(sql(
            "SELECT DISTINCT d.decision_id,d.sequence,d.story_episode_id FROM media_source_anchor a
        JOIN decision_part d ON d.decision_id=a.decision_id ORDER BY d.decision_id,d.sequence",
            [],
        ))
        .await?
    {
        anchors
            .entry(row.try_get("", "decision_id")?)
            .or_default()
            .push(row.try_get("", "story_episode_id")?);
    }
    let mut versions = HashMap::<_, HashSet<_>>::new();
    let mut editions = HashSet::new();
    let mut seen = HashSet::new();
    let mut matched_paths = HashSet::new();
    for r in refs {
        let key = r.key();
        let ep = episodes.get(&key);
        let stories = claims.remove(&r.ordinal).unwrap_or_default();
        let group = r.manifest.clone();
        if let Some(v) = &r.version_key {
            versions.entry(key.clone()).or_default().insert(v.clone());
        }
        if let Some(e) = &r.edition {
            editions.insert((key.clone(), e.clone()));
        }
        if let Some(content) = &r.content {
            if !seen.insert((key, content.clone())) {
                result.repeated += 1;
            }
        }
        // Path evidence survives without a hash or an episode decision. Recheck
        // the saved generation and any Unicode fallback against the live index.
        let location = r
            .location_id
            .as_deref()
            .and_then(|id| live.get(id))
            .and_then(|&(loc, unique)| {
                (Some(loc.generation) == r.generation
                    && Some(loc.size) == r.expected_bytes
                    && (r.origin != paths::NFC || unique))
                    .then_some(loc)
            });
        match r.issue.as_str() {
            "unsupported" => result.unsupported += 1,
            "ambiguous" => result.ambiguous += 1,
            "unmatched" | "unmapped" | "mismatch" => result.unmatched += 1,
            _ => {}
        }
        if let Some(loc) = location.filter(|_| !result.unavailable) {
            result.matched += 1;
            if matched_paths.insert(loc.id.as_str()) && loc.content.is_none() {
                result.unverified_paths += 1;
            }
        } else if r.location_id.is_some() && !matches!(r.issue.as_str(), "mismatch" | "unsupported")
        {
            result.stale_references += 1;
        }
        let observed = location.is_some_and(|loc| loc.content.is_some());
        let stale = result.unavailable
            || !observed
            || ep.is_none_or(|ep| {
                r.source_episode_id.as_ref() != Some(&ep.source.id)
                    || r.source_revision_id.as_ref() != Some(&ep.source.revision)
                    || r.decision_id != ep.source.decision
                    || ep.stories != stories
            });
        let eligible = r.issue.is_empty() && !stale && !stories.is_empty();
        groups.entry(group.clone()).or_default().add(&r, eligible);
        let Some(f) = r.content.as_ref().and_then(|id| files.get_mut(id)) else {
            continue;
        };
        f.groups.push(group);
        f.stale |= (stale && r.issue.is_empty()) || r.issue == "unverified";
        f.ambiguous |= r.issue == "ambiguous";
        f.conflict |= matches!(r.issue.as_str(), "conflict" | "mismatch");
        if !r.issue.is_empty() {
            let reason = match r.issue.as_str() {
                "mismatch" => "Plex and the local observation disagree on file size.",
                "conflict" => "Plex metadata disagrees with the saved episode evidence.",
                "ambiguous" => "Episode or part order is ambiguous.",
                "unverified" => "Compare again after verification.",
                _ => "Plex did not supply a usable file reference.",
            };
            if !f.row.notes.iter().any(|s| s == reason) {
                f.row.notes.push(reason.into());
            }
            continue;
        }
        let changed = r
            .anchor
            .as_ref()
            .and_then(|a| anchors.get(a))
            .is_some_and(|prior| *prior != stories);
        if changed {
            f.row.notes.push(
                "The original episode identity has changed. Review before transferring the link."
                    .into(),
            );
        }
        f.conflict |= eligible
            && (changed && !(f.row.decision == "accepted" && f.row.reviewed_stories == stories)
                || f.rejected
                    .as_ref()
                    .is_some_and(|(rev, n)| rev == &r.manifest && *n == r.part_number));
        let mut label = ep.filter(|_| !stale).map_or_else(
            || "Last known Plex claim".into(),
            |e| {
                let s = &e.source;
                let title =
                    if s.series.contains(['/', '\\']) || s.series.chars().any(char::is_control) {
                        "Series"
                    } else {
                        &s.series
                    };
                format!(
                    "{} · S{:02}E{:02}",
                    title,
                    s.season.unwrap_or_default(),
                    s.number.unwrap_or_default()
                )
            },
        );
        if r.origin == paths::NFC {
            label.push_str(" · Unicode path match");
        }
        if let Some(edition) = r.edition {
            label.push_str(" · ");
            label.push_str(&edition);
        }
        f.row.options.push(AuditOption {
            ordinal: r.ordinal,
            label,
            stories,
            part: r.part_number,
            parts: r.part_count,
            eligible,
        });
    }
    result.matched_paths = matched_paths.len();
    result.alternate_versions = versions.values().map(|v| v.len().saturating_sub(1)).sum();
    result.editions = editions.len();
    Ok(())
}
