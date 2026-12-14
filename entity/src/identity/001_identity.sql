-- Owned by the numbered migration, outside the registry of replaceable caches.
CREATE TABLE identity_migration (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE source_entry (
    id TEXT PRIMARY KEY NOT NULL,
    provider TEXT NOT NULL,
    instance TEXT NOT NULL,
    library TEXT NOT NULL,
    external_key TEXT NOT NULL,
    title TEXT NOT NULL,
    edition_year INTEGER,
    anidb_series_id INTEGER,
    UNIQUE(provider, instance, library, external_key)
);

CREATE TABLE source_revision (
    id TEXT PRIMARY KEY NOT NULL,
    entry_id TEXT NOT NULL REFERENCES source_entry(id),
    digest TEXT NOT NULL,
    observed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(entry_id, digest),
    UNIQUE(entry_id, id)
);

CREATE TABLE story_series (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    edition_year INTEGER,
    origin_entry_id TEXT NOT NULL UNIQUE REFERENCES source_entry(id)
);

CREATE TABLE story_episode (
    id TEXT PRIMARY KEY NOT NULL,
    story_series_id TEXT NOT NULL REFERENCES story_series(id)
);

CREATE TABLE source_episode (
    id TEXT PRIMARY KEY NOT NULL,
    entry_id TEXT NOT NULL REFERENCES source_entry(id),
    key_kind TEXT NOT NULL,
    source_key TEXT NOT NULL,
    revision_id TEXT NOT NULL,
    available INTEGER NOT NULL DEFAULT 1 CHECK(available IN (0,1)),
    title TEXT NOT NULL,
    airdate TEXT,
    anidb_episode_id INTEGER,
    UNIQUE(entry_id, key_kind, source_key),
    UNIQUE(entry_id, id),
    FOREIGN KEY(entry_id, revision_id) REFERENCES source_revision(entry_id, id)
);

CREATE TABLE episode_position (
    source_episode_id TEXT NOT NULL REFERENCES source_episode(id),
    ordering TEXT NOT NULL,
    kind TEXT NOT NULL,
    season_key TEXT NOT NULL,
    number INTEGER NOT NULL CHECK(number > 0),
    PRIMARY KEY(source_episode_id, ordering, kind, season_key, number)
);

CREATE TABLE mapping_rule (
    id TEXT PRIMARY KEY NOT NULL,
    source_entry_id TEXT NOT NULL REFERENCES source_entry(id),
    destination_entry_id TEXT REFERENCES source_entry(id),
    action TEXT NOT NULL CHECK(action IN ('guide','map','block')),
    origin TEXT NOT NULL CHECK(origin IN ('manual','candidate','provider')),
    source_order TEXT, source_kind TEXT, source_season TEXT,
    destination_order TEXT, destination_kind TEXT, destination_season TEXT,
    source_start INTEGER, source_end INTEGER, destination_start INTEGER,
    revision_id TEXT NOT NULL,
    predecessor TEXT REFERENCES mapping_rule(id),
    FOREIGN KEY(source_entry_id, revision_id) REFERENCES source_revision(entry_id,id),
    CHECK((action='block') = (destination_entry_id IS NULL)),
    CHECK(action='guide' OR (source_start IS NOT NULL AND source_start > 0
        AND source_end IS NOT NULL AND source_end >= source_start)),
    CHECK(action!='map' OR (destination_start IS NOT NULL AND destination_start > 0)),
    UNIQUE(source_entry_id,id)
);

CREATE TABLE current_guide (
    entry_id TEXT PRIMARY KEY NOT NULL REFERENCES source_entry(id),
    rule_id TEXT NOT NULL,
    FOREIGN KEY(entry_id, rule_id) REFERENCES mapping_rule(source_entry_id, id)
);

CREATE TABLE identity_decision (
    id TEXT PRIMARY KEY NOT NULL,
    source_episode_id TEXT NOT NULL REFERENCES source_episode(id),
    state TEXT NOT NULL CHECK(state IN ('confirmed','candidate','conflict','blocked')),
    origin TEXT NOT NULL DEFAULT 'import' CHECK(origin IN ('manual','import')),
    reason TEXT NOT NULL,
    revision_id TEXT NOT NULL REFERENCES source_revision(id),
    rule_id TEXT REFERENCES mapping_rule(id),
    predecessor TEXT,
    decided_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(source_episode_id,id),
    FOREIGN KEY(source_episode_id, predecessor) REFERENCES identity_decision(source_episode_id,id)
);

CREATE TABLE decision_part (
    decision_id TEXT NOT NULL REFERENCES identity_decision(id),
    sequence INTEGER NOT NULL CHECK(sequence > 0),
    story_episode_id TEXT NOT NULL REFERENCES story_episode(id),
    PRIMARY KEY(decision_id, sequence),
    UNIQUE(decision_id, story_episode_id)
);

CREATE TABLE current_identity (
    source_episode_id TEXT PRIMARY KEY NOT NULL REFERENCES source_episode(id),
    decision_id TEXT NOT NULL,
    last_confirmed_id TEXT,
    FOREIGN KEY(source_episode_id, last_confirmed_id) REFERENCES identity_decision(source_episode_id,id),
    FOREIGN KEY(source_episode_id, decision_id) REFERENCES identity_decision(source_episode_id,id)
);

CREATE TABLE classification_claim (
    entry_id TEXT NOT NULL,
    source_episode_id TEXT NOT NULL,
    revision_id TEXT NOT NULL,
    raw_label TEXT NOT NULL,
    normalized_label TEXT NOT NULL CHECK(normalized_label IN ('canon','anime_canon','mixed','filler','unknown')),
    PRIMARY KEY(source_episode_id, revision_id),
    FOREIGN KEY(entry_id, source_episode_id) REFERENCES source_episode(entry_id,id),
    FOREIGN KEY(entry_id, revision_id) REFERENCES source_revision(entry_id,id)
);
