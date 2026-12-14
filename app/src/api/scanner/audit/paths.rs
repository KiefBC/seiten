//! Only for comparing scoped audit keys. Never rewrite paths or open them here.
use super::{provider::Part, Inventory, Location};
use std::collections::{HashMap, HashSet};
use unicode_normalization::UnicodeNormalization;

type Key = (String, Vec<u8>);
pub(super) const NFC: &str = "plex-nfc";

pub(super) fn canonical((root, path): &Key) -> Option<Key> {
    let text = std::str::from_utf8(path).ok()?;
    Some((root.clone(), text.nfc().collect::<String>().into_bytes()))
}

// Keep one value per root and canonical path. Repeating the same claim is
// harmless. Once a distinct value appears, the bucket stays ambiguous.
fn index<'a, T: Eq>(entries: impl Iterator<Item = (&'a Key, T)>) -> HashMap<Key, Option<T>> {
    let mut buckets = HashMap::new();
    for (key, value) in entries {
        if let Some(nfc) = canonical(key) {
            buckets
                .entry(nfc)
                .and_modify(|slot: &mut Option<T>| {
                    if slot.as_ref() != Some(&value) {
                        *slot = None;
                    }
                })
                .or_insert(Some(value));
        }
    }
    buckets
}

pub(super) struct LocalPaths<'a>(HashMap<Key, Option<&'a Key>>);

impl<'a> LocalPaths<'a> {
    pub(super) fn new(files: &'a Inventory) -> Self {
        Self(index(files.keys().map(|key| (key, key))))
    }

    pub(super) fn unique(&self, key: &Key) -> bool {
        canonical(key).is_some_and(|k| self.0.get(&k).is_some_and(Option::is_some))
    }
}

pub(super) struct Matcher<'a> {
    files: &'a Inventory,
    pub(super) local: LocalPaths<'a>,
    conflicts: HashSet<Key>,
}

pub(super) struct Match<'a> {
    pub(super) file: &'a Location,
    pub(super) origin: Option<&'static str>,
}

impl<'a> Matcher<'a> {
    pub(super) fn new(files: &'a Inventory, parts: &[Part]) -> Self {
        let claims = parts.iter().filter_map(|p| {
            let key = p.location.as_ref().ok()?;
            Some((key, (key, p.size)))
        });
        let conflicts = index(claims)
            .into_iter()
            .filter_map(|(key, claim)| claim.is_none().then_some(key))
            .collect();
        Self {
            files,
            local: LocalPaths::new(files),
            conflicts,
        }
    }

    pub(super) fn resolve(&self, part: &Part) -> Result<Match<'a>, &'static str> {
        let key = part.location.as_ref().map_err(|e| *e)?;
        if let Some(file) = self.files.get(key) {
            // Exact evidence retains its existing size/conflict checks. Never
            // redirect an unsettled or mismatched exact path to another file.
            return file
                .present
                .then_some(Match { file, origin: None })
                .ok_or("unmatched");
        }
        let size = part.size.ok_or("unsupported")?;
        let nfc = canonical(key).ok_or("unsupported")?;
        if self.conflicts.contains(&nfc) {
            return Err("ambiguous");
        }
        let raw = self
            .local
            .0
            .get(&nfc)
            .ok_or("unmatched")?
            .ok_or("ambiguous")?;
        let file = &self.files[raw];
        if !file.present {
            return Err("unmatched");
        }
        if size != file.size {
            return Err("mismatch");
        }
        Ok(Match {
            file,
            origin: Some(NFC),
        })
    }
}
