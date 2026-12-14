//! A local category describes one observed file. It cannot establish a story
//! link, identify another copy, or authorize any operation on the filesystem.
use super::*;
use crate::api::identity::insert;

pub(super) struct Comparison {
    fingerprint: String,
    held: i64,
    unresolved: i64,
    candidates: Vec<[sea_orm::Value; 3]>,
}

fn fingerprint(files: &Inventory) -> String {
    // Hash/probe completion does not change membership. Replacements, new
    // locations, settling, and loss of storage do invalidate an absence claim.
    digest(
        files
            .values()
            .map(|f| (&f.id, f.generation, f.present, f.ready))
            .collect::<Vec<_>>(),
    )
}

impl Comparison {
    pub(super) async fn save(self, tx: &DatabaseTransaction, revision: &str) -> Result<()> {
        tx.execute_unprepared("DELETE FROM unlisted_candidate")
            .await?;
        tx.execute_raw(sql(
            "INSERT INTO unlisted_comparison VALUES(1,?,?,?,?)
            ON CONFLICT(singleton) DO UPDATE SET revision=excluded.revision,
            fingerprint=excluded.fingerprint, held=excluded.held, unresolved=excluded.unresolved",
            [
                revision.into(),
                self.fingerprint.into(),
                self.held.into(),
                self.unresolved.into(),
            ],
        ))
        .await?;
        insert(tx, "unlisted_candidate", self.candidates, "").await
    }
}

// Require positive, same-size evidence in the same configured local subtree
// before inferring that any file there is absent from the provider listing.
fn subtree<'a>(roots: &'a [Root], root: &str, path: &str) -> Option<&'a str> {
    roots
        .iter()
        .find(|r| r.id == root)?
        .plex
        .iter()
        .map(|m| m.relative.as_str())
        .filter(|dir| dir.is_empty() || path.strip_prefix(dir).is_some_and(|s| s.starts_with('/')))
        .max_by_key(|dir| dir.len())
}

fn folder<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    let tail = path.strip_prefix(base)?.trim_start_matches('/');
    tail.split_once('/').map(|(first, _)| first)
}

pub(super) fn compare(
    roots: &[Root],
    files: &Inventory,
    parts: &[provider::Part],
    matcher: &paths::Matcher<'_>,
) -> Comparison {
    let mut result = Comparison {
        fingerprint: fingerprint(files),
        held: 0,
        unresolved: 0,
        candidates: vec![],
    };
    let mut claims = HashSet::new();
    let mut linked = HashSet::new();
    let mut covered = HashSet::new();
    let mut titles = HashMap::new();
    for part in parts {
        let Ok(key) = &part.location else {
            result.unresolved += 1;
            continue;
        };
        // Even an ambiguous or size-conflicting reference prevents an
        // "unlisted" suggestion for every canonically equivalent spelling.
        let Some(nfc) = paths::canonical(key) else {
            result.unresolved += 1;
            continue;
        };
        claims.insert(nfc);
        let Ok(m) = matcher.resolve(part) else {
            result.unresolved += 1;
            continue;
        };
        if !m.file.ready || part.size != Some(m.file.size) {
            result.unresolved += 1;
            continue;
        }
        linked.insert(m.file.id.as_str());
        let Ok(path) = std::str::from_utf8(&key.1) else {
            continue;
        };
        let Some(base) = subtree(roots, &key.0, path) else {
            continue;
        };
        let scope = (key.0.as_str(), base);
        covered.insert(scope);
        if let Some(dir) = folder(path, base) {
            let title = part.series.trim();
            let hint = (!title.is_empty()
                && title.len() <= 160
                && !title.contains(['/', '\\'])
                && !title.chars().any(char::is_control))
            .then_some(title);
            let entry = titles.entry((scope, dir)).or_insert(hint);
            if *entry != hint {
                *entry = None;
            }
        }
    }
    for (key, f) in files {
        if !f.present || linked.contains(f.id.as_str()) {
            continue;
        }
        let Ok(path) = std::str::from_utf8(&key.1) else {
            result.held += 1;
            continue;
        };
        let Some(base) = subtree(roots, &key.0, path) else {
            continue;
        };
        let scope = (key.0.as_str(), base);
        if !f.ready
            || !covered.contains(&scope)
            || !matcher.local.unique(key)
            || paths::canonical(key).is_none_or(|k| claims.contains(&k))
        {
            result.held += 1;
            continue;
        }
        let hint = folder(path, base).and_then(|d| titles.get(&(scope, d)).copied().flatten());
        result
            .candidates
            .push([f.id.clone().into(), f.generation.into(), hint.into()]);
    }
    result
}

use crate::{UnlistedFilter, UnlistedKind, UnlistedPage, UnlistedReview, UnlistedRow};

fn position(token: &str) -> Option<(u16, u16)> {
    let (s, e) = token.strip_prefix('s')?.split_once('e')?;
    if s.len() > 3 || e.len() > 4 {
        return None;
    }
    Some((s.parse().ok()?, e.parse().ok()?))
}

fn suggest(path: &[u8]) -> (UnlistedKind, String) {
    use UnlistedKind::*;
    let Ok(text) = std::str::from_utf8(path) else {
        return (Unknown, "Unrecognized text encoding.".into());
    };
    let name = text.to_ascii_lowercase();
    let (dirs, base) = name.rsplit_once('/').unwrap_or(("", &name));
    let stem = base.rsplit_once('.').map_or(base, |(s, _)| s);
    let words = stem
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let mut special = None;
    let mut bonus = None;
    for dir in dirs.split('/') {
        match dir {
            "specials" | "season 00" | "season 0" | "season00" | "season0" => {
                special = Some("Season zero or specials folder")
            }
            "extra" | "extras" | "bonus" | "featurettes" | "trailers" | "behind the scenes"
            | "interviews" | "deleted scenes" => bonus = Some("Bonus material folder"),
            _ => {}
        }
    }
    let mut episode = None;
    let mut code = None;
    for (i, &word) in words.iter().enumerate() {
        if let Some((season, number)) = position(word) {
            if code
                .replace((season, number))
                .is_some_and(|v| v != (season, number))
            {
                return (Unknown, "Multiple episode codes".into());
            }
            if season == 0 {
                special = Some("Season zero episode code")
            } else {
                episode = Some(format!("Episode code S{season:02}E{number:02}"))
            }
        }
        let tag = word.trim_end_matches(|c: char| c.is_ascii_digit());
        match tag {
            "ova" => special = Some("OVA label"),
            "oad" => special = Some("OAD label"),
            "special" if words.get(i + 1) != Some(&"edition") => special = Some("Special label"),
            "menu" | "menus" => bonus = Some("Disc menu label"),
            "pv" | "pvs" | "promo" | "trailer" | "teaser" => {
                bonus = Some("Promotional video label")
            }
            "ncop" | "nced" | "opening" | "ending" => bonus = Some("Opening or ending theme label"),
            "op" | "ed" if tag != word && bonus.is_some() => {
                bonus = Some("Theme clip label in a bonus folder")
            }
            _ => {}
        }
    }
    let hints = [
        (Special, special.map(String::from)),
        (Extra, bonus.map(String::from)),
        (Episode, episode),
    ];
    let mut found = hints.into_iter().filter_map(|(k, v)| v.map(|s| (k, s)));
    match (found.next(), found.next()) {
        (Some(one), None) => one,
        (Some((_, a)), Some((_, b))) => (Unknown, format!("Conflicting clues · {a} · {b}")),
        _ => (Unknown, "No clear episode, special or bonus clues".into()),
    }
}

#[derive(FromQueryResult)]
struct Batch {
    revision: String,
    fingerprint: String,
    held: i64,
    unresolved: i64,
    scope: String,
}
#[derive(FromQueryResult)]
struct Candidate {
    location_id: String,
    generation: i64,
    root_id: String,
    relative_path: Vec<u8>,
    size: i64,
    show_hint: Option<String>,
    sequence: i64,
    category: Option<String>,
}

impl Candidate {
    fn token(&self, batch: &Batch) -> String {
        digest((
            &batch.revision,
            &batch.fingerprint,
            &self.location_id,
            self.generation,
            self.sequence,
            &self.show_hint,
        ))
    }

    async fn decide(
        &mut self,
        tx: &DatabaseTransaction,
        batch: &Batch,
        review: UnlistedReview,
    ) -> Result<()> {
        if self.token(batch) != review.token
            || (self.category.is_none() && review.category.is_none())
        {
            return Err(invalid());
        }
        self.sequence += 1;
        self.category = review.category.map(|v| v.code().to_owned());
        tx.execute_raw(sql("INSERT INTO unlisted_review(location_id,generation,sequence,revision,category,reviewed_at) VALUES(?,?,?,?,?,?)",
            [self.location_id.as_str().into(),self.generation.into(),self.sequence.into(),batch.revision.as_str().into(),self.category.clone().into(),now().into()])).await?;
        Ok(())
    }

    fn row(self, batch: &Batch) -> Result<UnlistedRow> {
        let (suggestion, reason) = suggest(&self.relative_path);
        let category = self
            .category
            .as_deref()
            .map(|s| UnlistedKind::parse(s).ok_or_else(invalid))
            .transpose()?;
        Ok(UnlistedRow {
            label: format!(
                "{} · {}",
                self.root_id,
                self.location_id.chars().take(8).collect::<String>()
            ),
            token: self.token(batch),
            location: self.location_id,
            bytes: self.size,
            show_hint: self.show_hint,
            suggestion,
            reason,
            category,
        })
    }
}

// A webhook may already have queued a replacement while the last published
// inventory still looks unchanged. Wait for its folder check to finish.
async fn change_pending(tx: &DatabaseTransaction, roots: &[Root]) -> Result<bool> {
    for root in roots.iter().filter(|r| !r.plex.is_empty()) {
        if tx
            .query_one_raw(sql(
                "SELECT 1 FROM media_change WHERE root_id=? LIMIT 1",
                [root.id.as_str().into()],
            ))
            .await?
            .is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) async fn page(
    state: &AppState,
    page: u32,
    filter: UnlistedFilter,
    review: Option<UnlistedReview>,
) -> Result<UnlistedPage> {
    let _writer = if review.is_some() {
        Some(state.writer.lock().await)
    } else {
        None
    };
    let tx = state.db.begin().await?;
    let roots = state.scanner.roots().map_err(|_| invalid())?;
    let batch = Batch::find_by_statement(sql(
        "SELECT b.*,a.scope FROM unlisted_comparison b
        JOIN media_audit a ON a.revision=b.revision WHERE a.current_slot=1 AND a.unavailable=0",
        [],
    ))
    .one(&tx)
    .await?;
    let batch = match batch {
        Some(b)
            if b.scope == scope(roots)
                && !change_pending(&tx, roots).await?
                && b.fingerprint == fingerprint(&inventory(&tx, roots).await?) =>
        {
            b
        }
        _ if review.is_some() => return Err(invalid()),
        _ => {
            tx.commit().await?;
            return Ok(UnlistedPage::default());
        }
    };
    let mut candidates = Candidate::find_by_statement(sql(
        "SELECT c.*,l.root_id,l.relative_path,f.size,
        coalesce(r.sequence,0) AS sequence,r.category FROM unlisted_candidate c
        JOIN media_location l ON l.id=c.location_id AND l.generation=c.generation
        JOIN file_observation f ON f.location_id=c.location_id AND f.generation=c.generation
        LEFT JOIN unlisted_review r ON r.location_id=c.location_id AND r.generation=c.generation
        AND r.sequence=(SELECT max(sequence) FROM unlisted_review u
          WHERE u.location_id=c.location_id AND u.generation=c.generation)
        WHERE l.presence='present' AND l.kind='video'
        ORDER BY c.show_hint,l.root_id,l.relative_path",
        [],
    ))
    .all(&tx)
    .await?;
    if let Some(review) = review {
        let file = candidates
            .iter_mut()
            .find(|f| f.location_id == review.location)
            .ok_or_else(invalid)?;
        file.decide(&tx, &batch, review).await?;
    }
    tx.commit().await?;
    drop(_writer);
    let mut result = UnlistedPage {
        current: true,
        total: candidates.len(),
        held: batch.held,
        unresolved: batch.unresolved,
        ..Default::default()
    };
    for file in candidates {
        let row = file.row(&batch)?;
        result.bytes += row.bytes;
        result.reviewed += usize::from(row.category.is_some());
        if match filter {
            UnlistedFilter::All => true,
            UnlistedFilter::Pending => row.category.is_none(),
            UnlistedFilter::Reviewed => row.category.is_some(),
            UnlistedFilter::Kind(k) => row.category.unwrap_or(row.suggestion) == k,
        } {
            result.rows.push(row)
        }
    }
    result.matches = result.rows.len();
    result.page = page.min((result.matches.saturating_sub(1) / 8) as u32);
    result.rows = result
        .rows
        .into_iter()
        .skip(result.page as usize * 8)
        .take(8)
        .collect();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::UnlistedKind::*;
    #[test]
    fn unlisted_suggestions_explain_clues_and_preserve_uncertainty() {
        for (name, kind) in [
            ("Private/Season 00/Special adventure.mkv", Special),
            ("Private/OVA 01.mkv", Special),
            ("Private/Regular ONA.mkv", Unknown),
            ("Private/Regular ONA S01E02.mkv", Episode),
            ("Private/S01E02 S01E03.mkv", Unknown),
            ("Private/Season 00/S01E01.mkv", Unknown),
            ("Private/S00E03.mkv", Special),
            ("Private/Show.S02E11.1080p.mkv", Episode),
            ("Private/Season 01/Extras/[BD Menu 01].mkv", Extra),
            ("Private/Extras/[PVs].mkv", Extra),
            ("Private/Extras/NCED1.mkv", Extra),
            ("Private/Extras/OP1.mkv", Extra),
            ("Private/Extras/Show OVA.mkv", Unknown),
            ("Private/Season 00/Trailer.mkv", Unknown),
            ("Private/Season 2/1080p 2022.mkv", Unknown),
            ("Private/Someone special edition.mkv", Unknown),
            ("Private/Topaz.mkv", Unknown),
        ] {
            let (suggestion, why) = suggest(name.as_bytes());
            assert_eq!(suggestion, kind, "{name}");
            assert!(!why.is_empty() && !why.contains("Private") && !why.contains(".mkv"));
        }
        assert_eq!(suggest(b"bad\xff.mkv").0, Unknown);
    }
}
