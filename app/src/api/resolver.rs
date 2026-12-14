//! Directed translations between verified episode orders. No inventory inference.
use std::collections::HashMap;
use std::hash::Hash;

pub mod preview;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Provider {
    Tvdb,
    AnimeFillerList,
    AniList,
    MyAnimeList,
    AniDb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Entry<'a> {
    pub provider: Provider,
    pub key: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Order {
    Aired(i32),
    Scene(i32),
    Absolute,
    Special,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Position<'a> {
    pub entry: Entry<'a>,
    pub order: Order,
    pub number: i32,
}

impl Position<'_> {
    pub(super) fn valid(self) -> bool {
        !self.entry.key.trim().is_empty()
            && self.number > 0
            && match self.order {
                Order::Aired(n) | Order::Scene(n) => n >= 0,
                Order::Absolute | Order::Special => true,
            }
    }

    pub fn special(self) -> bool {
        matches!(
            self.order,
            Order::Special | Order::Aired(0) | Order::Scene(0)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    Range,
    Exception,
    VerifiedId,
    ManualRange,
    ManualEpisode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mapping<'a> {
    pub target: Position<'a>,
    pub evidence: Evidence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    NoRule,
    MissingTarget,
    DuplicateTarget,
    Conflict,
    DuplicateSource,
    Blocked,
}

#[derive(Clone, Copy, Debug)]
pub enum Destination<'a> {
    Any(Provider),
    Pinned(Entry<'a>),
}

impl From<Provider> for Destination<'_> {
    fn from(provider: Provider) -> Self {
        Self::Any(provider)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Rule<'a> {
    first: Position<'a>,
    last: i32,
    action: Action<'a>,
    evidence: Evidence,
}

#[derive(Clone, Copy, Debug)]
enum Action<'a> {
    Map(Position<'a>),
    Block(Provider),
}

impl<'a> Rule<'a> {
    pub fn range(first: Position<'a>, last: i32, target: Position<'a>) -> Option<Self> {
        if !first.valid()
            || !target.valid()
            || first.special()
            || target.special()
            || last < first.number
        {
            return None;
        }
        target.number.checked_add(last - first.number)?;
        Some(Self {
            first,
            last,
            action: Action::Map(target),
            evidence: Evidence::Range,
        })
    }

    pub fn manual_range(first: Position<'a>, last: i32, target: Position<'a>) -> Option<Self> {
        Some(Self {
            evidence: Evidence::ManualRange,
            ..Self::range(first, last, target)?
        })
    }

    pub fn exact(first: Position<'a>, target: Position<'a>, evidence: Evidence) -> Option<Self> {
        if !first.valid()
            || !target.valid()
            || matches!(evidence, Evidence::Range | Evidence::ManualRange)
        {
            return None;
        }
        Some(Self {
            first,
            last: first.number,
            action: Action::Map(target),
            evidence,
        })
    }

    pub fn block(first: Position<'a>, provider: Provider) -> Option<Self> {
        first.valid().then_some(Self {
            first,
            last: first.number,
            action: Action::Block(provider),
            evidence: Evidence::ManualEpisode,
        })
    }

    fn applies(&self, source: Position<'_>, destination: Destination<'_>) -> bool {
        if source.entry != self.first.entry
            || source.order != self.first.order
            || !(self.first.number..=self.last).contains(&source.number)
        {
            return false;
        }
        let provider = match destination {
            Destination::Any(p) => p,
            Destination::Pinned(entry) => entry.provider,
        };
        match self.action {
            Action::Block(p) => p == provider,
            Action::Map(target) => {
                let manual = matches!(
                    self.evidence,
                    Evidence::ManualEpisode | Evidence::ManualRange
                );
                target.entry.provider == provider
                    && (manual
                        || !matches!(destination, Destination::Pinned(pin) if target.entry != pin))
            }
        }
    }

    fn target_at(&self, number: i32) -> Option<Position<'a>> {
        let Action::Map(mut target) = self.action else {
            return None;
        };
        // The constructor checked both inclusive endpoints for overflow.
        target.number += number - self.first.number;
        Some(target)
    }
}

impl Evidence {
    fn priority(self) -> u8 {
        match self {
            Self::ManualEpisode => 3,
            Self::ManualRange => 2,
            Self::Exception | Self::VerifiedId => 1,
            Self::Range => 0,
        }
    }
}

pub struct Resolver<'rules, 'a> {
    rules: &'rules [Rule<'a>],
    targets: HashMap<Position<'a>, usize>,
}

pub(super) fn counts<T: Eq + Hash>(positions: impl IntoIterator<Item = T>) -> HashMap<T, usize> {
    let mut counts = HashMap::new();
    for p in positions {
        *counts.entry(p).or_default() += 1;
    }
    counts
}

impl<'rules, 'a> Resolver<'rules, 'a> {
    pub fn new(rules: &'rules [Rule<'a>], targets: impl IntoIterator<Item = Position<'a>>) -> Self {
        Self {
            rules,
            targets: counts(targets),
        }
    }

    fn select(&self, source: Position<'a>, destination: Destination<'a>) -> Result<usize, Hold> {
        // Choose the strongest tier before testing for conflicts. A disagreement
        // between two imported ranges must not hide a manual correction.
        let candidates = self
            .rules
            .iter()
            .enumerate()
            .filter(|(_, r)| r.applies(source, destination));
        let (index, best) = candidates
            .clone()
            .max_by_key(|(_, r)| (r.evidence.priority(), r.evidence == Evidence::VerifiedId))
            .ok_or(Hold::NoRule)?;
        let selected = best.target_at(source.number);
        if candidates
            .filter(|(_, r)| r.evidence.priority() == best.evidence.priority())
            .any(|(_, r)| r.target_at(source.number) != selected)
        {
            return Err(Hold::Conflict);
        }
        Ok(index)
    }

    fn translate(&self, source: Position<'a>, index: usize) -> Result<Mapping<'a>, Hold> {
        let best = self.rules[index];
        let selected = best.target_at(source.number);
        let target = selected.ok_or(Hold::Blocked)?;
        match self.targets.get(&target) {
            None => Err(Hold::MissingTarget),
            Some(1) => Ok(Mapping {
                target,
                evidence: best.evidence,
            }),
            Some(_) => Err(Hold::DuplicateTarget),
        }
    }

    /// Resolve one inventory in input order. Duplicate claims invalidate every
    /// affected row, including the first one encountered.
    pub fn resolve(
        &self,
        sources: &[Position<'a>],
        destination: Destination<'a>,
    ) -> Vec<Result<Mapping<'a>, Hold>> {
        self.resolve_traced(sources, destination)
            .into_iter()
            .map(|(_, result)| result)
            .collect()
    }

    /// Retain the winning rule index even for a blocked or unavailable destination.
    pub(super) fn resolve_traced(
        &self,
        sources: &[Position<'a>],
        destination: Destination<'a>,
    ) -> Vec<(Option<usize>, Result<Mapping<'a>, Hold>)> {
        let occurrences = counts(sources.iter().copied());
        let mut results: Vec<_> = sources
            .iter()
            .map(|&s| {
                let index = self.select(s, destination);
                (index.ok(), index.and_then(|i| self.translate(s, i)))
            })
            .collect();
        let claims = counts(
            results
                .iter()
                .filter_map(|(_, r)| r.as_ref().ok())
                .map(|m| m.target),
        );
        for (source, (_, result)) in sources.iter().zip(&mut results) {
            if occurrences[source] > 1 {
                *result = Err(Hold::DuplicateSource);
            } else if result.is_ok_and(|m| claims[&m.target] > 1) {
                *result = Err(Hold::DuplicateTarget);
            }
        }
        results
    }
}

#[cfg(test)]
mod tests;
