-- Independent of the replaceable Plex and guide snapshots. Runtime paths
-- stay in private configuration. A root ID cannot be silently repointed.
CREATE TABLE media_root (
    id TEXT PRIMARY KEY NOT NULL,
    config_digest TEXT NOT NULL,
    volume TEXT,
    last_success INTEGER
);

CREATE TABLE scan_run (
    id TEXT PRIMARY KEY NOT NULL,
    root_id TEXT NOT NULL REFERENCES media_root(id),
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    outcome TEXT NOT NULL CHECK(outcome IN ('running','complete','offline','partial','held','cancelled','interrupted','failed')),
    discovered INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX scan_history ON scan_run(root_id, started_at);

-- Bounded batches land here. Only a complete walk publishes observations.
CREATE TABLE scan_stage (
    run_id TEXT NOT NULL REFERENCES scan_run(id),
    relative_path BLOB NOT NULL,
    location_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('video','subtitle')),
    size INTEGER NOT NULL CHECK(size>=0),
    file_key TEXT NOT NULL,
    modified_ns INTEGER NOT NULL,
    changed_ns INTEGER NOT NULL,
    PRIMARY KEY(run_id, relative_path)
);

CREATE TABLE media_location (
    id TEXT PRIMARY KEY NOT NULL,
    root_id TEXT NOT NULL REFERENCES media_root(id),
    relative_path BLOB NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('video','subtitle')),
    generation INTEGER NOT NULL CHECK(generation>0),
    presence TEXT NOT NULL CHECK(presence IN ('pending','present','suspect','missing')),
    absent_since INTEGER,
    UNIQUE(root_id, relative_path)
);
CREATE INDEX media_presence ON media_location(root_id, presence);

CREATE TABLE file_observation (
    location_id TEXT NOT NULL REFERENCES media_location(id),
    generation INTEGER NOT NULL CHECK(generation>0),
    run_id TEXT NOT NULL REFERENCES scan_run(id),
    observed_at INTEGER NOT NULL,
    size INTEGER NOT NULL CHECK(size>=0),
    file_key TEXT NOT NULL,
    modified_ns INTEGER NOT NULL,
    changed_ns INTEGER NOT NULL,
    PRIMARY KEY(location_id, generation)
);

-- A single persistent slot per root. The active run ID fences stale workers.
CREATE TABLE media_job (
    root_id TEXT PRIMARY KEY NOT NULL REFERENCES media_root(id),
    state TEXT NOT NULL CHECK(state IN ('idle','queued','running','offline','partial','held','cancelled','failed')),
    run_id TEXT REFERENCES scan_run(id),
    due_at INTEGER,
    attempts INTEGER NOT NULL DEFAULT 0,
    CHECK((state='running')=(run_id IS NOT NULL))
);
