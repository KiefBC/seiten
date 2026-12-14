-- Frozen v13 rule evidence. Only legacy_episode can attach a record to a story.
CREATE TABLE legacy_record (
    tvdb TEXT PRIMARY KEY NOT NULL,
    edition_year INTEGER NOT NULL,
    season INTEGER NOT NULL,
    number INTEGER NOT NULL,
    kind TEXT,
    citation TEXT,
    conflict TEXT,
    filename TEXT,
    rule_digest TEXT NOT NULL,
    CHECK ((kind IS NOT NULL AND citation IS NOT NULL AND conflict IS NULL)
        OR (kind IS NULL AND citation IS NULL AND conflict IS NOT NULL))
);

-- Snapshot of the pre-upgrade decision, including positions without a label.
-- Keep original claims, approvals, guide revisions and ordered parts in place.
CREATE TABLE legacy_episode (
    source_episode_id TEXT PRIMARY KEY NOT NULL REFERENCES source_episode(id),
    decision_id TEXT NOT NULL REFERENCES identity_decision(id),
    story_episode_id TEXT REFERENCES story_episode(id),
    revision_id TEXT NOT NULL REFERENCES source_revision(id),
    title TEXT NOT NULL,
    edition_year INTEGER,
    guide TEXT,
    tvdb TEXT REFERENCES legacy_record(tvdb),
    automatic TEXT,
    effective TEXT,
    absolute INTEGER,
    evidence TEXT,
    archived_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
