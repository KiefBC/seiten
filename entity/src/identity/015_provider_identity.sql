-- A Plex GUID is an observation, never an assertion by the issuing provider.
-- Keep earlier revisions even if every GUID later disappears.
CREATE TABLE provider_snapshot (
    id TEXT PRIMARY KEY NOT NULL,
    entry_id TEXT NOT NULL REFERENCES source_entry(id),
    digest TEXT NOT NULL,
    previous_id TEXT,
    observed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(entry_id,id),
    FOREIGN KEY(entry_id,previous_id) REFERENCES provider_snapshot(entry_id,id)
);
CREATE TABLE provider_head (
    entry_id TEXT PRIMARY KEY NOT NULL,
    snapshot_id TEXT NOT NULL UNIQUE,
    FOREIGN KEY(entry_id,snapshot_id) REFERENCES provider_snapshot(entry_id,id)
);
CREATE TABLE plex_guid (
    snapshot_id TEXT NOT NULL,
    entry_id TEXT NOT NULL,
    source_episode_id TEXT,
    namespace TEXT NOT NULL,
    external_id TEXT NOT NULL,
    FOREIGN KEY(entry_id,snapshot_id) REFERENCES provider_snapshot(entry_id,id),
    FOREIGN KEY(entry_id,source_episode_id) REFERENCES source_episode(entry_id,id)
);
CREATE INDEX plex_guid_snapshot ON plex_guid(snapshot_id,source_episode_id);
CREATE INDEX plex_guid_lookup ON plex_guid(namespace,external_id);

-- Append only changed outcomes. A failed check never replaces good evidence.
CREATE TABLE provider_check (
    id TEXT PRIMARY KEY NOT NULL,
    snapshot_id TEXT NOT NULL REFERENCES provider_snapshot(id),
    provider TEXT NOT NULL,
    checked_at INTEGER NOT NULL,
    status TEXT NOT NULL,
    digest TEXT NOT NULL,
    series_id TEXT,
    ordering TEXT NOT NULL,
    note TEXT NOT NULL,
    UNIQUE(snapshot_id,provider,digest)
);
CREATE INDEX provider_check_latest ON provider_check(snapshot_id,provider,checked_at);
CREATE TABLE provider_reference (
    check_id TEXT NOT NULL REFERENCES provider_check(id),
    source_episode_id TEXT NOT NULL REFERENCES source_episode(id),
    decision_id TEXT NOT NULL,
    story_episode_id TEXT REFERENCES story_episode(id),
    external_id TEXT,
    season INTEGER,
    number INTEGER,
    basis TEXT NOT NULL,
    FOREIGN KEY(source_episode_id,decision_id) REFERENCES identity_decision(source_episode_id,id),
    PRIMARY KEY(check_id,source_episode_id)
);
CREATE TABLE provider_change (
    namespace TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('series','episodes')),
    external_id TEXT NOT NULL,
    changed_at INTEGER NOT NULL,
    replacement TEXT CHECK(replacement IS NULL OR replacement <> '')
);
-- Different targets can arrive in the same second. Retain the conflict while
-- deduplicating overlapping update pages, including deletions without a target.
CREATE UNIQUE INDEX provider_change_event
    ON provider_change(namespace,kind,external_id,changed_at,COALESCE(replacement,''));
CREATE TABLE provider_cursor (
    namespace TEXT PRIMARY KEY NOT NULL,
    checked_at INTEGER NOT NULL
);

-- Reserve an ID for a new proposal only. This is deliberately outside the
-- accepted story ledger until the user can review and promote it.
CREATE TABLE provider_candidate (
    candidate_id TEXT PRIMARY KEY NOT NULL,
    source_episode_id TEXT NOT NULL,
    decision_id TEXT NOT NULL,
    UNIQUE(source_episode_id, decision_id),
    FOREIGN KEY(source_episode_id,decision_id) REFERENCES identity_decision(source_episode_id,id)
);
