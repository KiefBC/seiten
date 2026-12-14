-- Complete, versioned editorial evidence. No new authoritative story decisions.
CREATE TABLE classification_scope (
    id TEXT PRIMARY KEY NOT NULL,
    snapshot_id TEXT NOT NULL REFERENCES provider_snapshot(id),
    family TEXT NOT NULL,
    slug TEXT NOT NULL,
    edition_year INTEGER NOT NULL,
    ordering TEXT NOT NULL,
    checked_date TEXT NOT NULL,
    first_number INTEGER NOT NULL,
    last_number INTEGER NOT NULL,
    sources TEXT NOT NULL,
    digest TEXT NOT NULL,
    observed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(snapshot_id,family,digest),
    UNIQUE(snapshot_id,family,id)
);
CREATE TABLE classification_head (
    snapshot_id TEXT NOT NULL REFERENCES provider_snapshot(id),
    family TEXT NOT NULL,
    scope_id TEXT,
    status TEXT NOT NULL,
    checked_at INTEGER NOT NULL,
    PRIMARY KEY(snapshot_id,family),
    FOREIGN KEY(snapshot_id,family,scope_id) REFERENCES classification_scope(snapshot_id,family,id)
);
CREATE TABLE classification_evidence (
    scope_id TEXT NOT NULL REFERENCES classification_scope(id),
    source_episode_id TEXT NOT NULL REFERENCES source_episode(id),
    decision_id TEXT NOT NULL,
    story_episode_id TEXT NOT NULL REFERENCES story_episode(id),
    absolute INTEGER NOT NULL,
    tvmaze_id TEXT NOT NULL,
    raw_label TEXT,
    aired_match INTEGER NOT NULL CHECK(aired_match IN (0,1)),
    PRIMARY KEY(scope_id,source_episode_id),
    UNIQUE(scope_id,absolute),
    FOREIGN KEY(source_episode_id,decision_id) REFERENCES identity_decision(source_episode_id,id)
);
CREATE INDEX episode_label_story ON episode_label(story_episode_id,id DESC);
CREATE TABLE label_notice (
    id INTEGER PRIMARY KEY,
    story_episode_id TEXT NOT NULL REFERENCES story_episode(id),
    issue TEXT NOT NULL,
    dismissed INTEGER NOT NULL CHECK(dismissed IN (0,1)),
    decided_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX label_notice_story ON label_notice(story_episode_id,issue,id DESC);

-- Scope only verified edits to their story. Legacy evidence remains immutable.
CREATE TABLE label_action (
    label_id INTEGER PRIMARY KEY REFERENCES episode_label(id),
    action TEXT NOT NULL CHECK(action IN ('verified','save','reset','undo'))
);
