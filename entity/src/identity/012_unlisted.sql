-- Replaceable results of the last successful, explicitly requested comparison.
-- The existing audit stores positive evidence, including unverified locations.
CREATE TABLE unlisted_comparison (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    revision TEXT NOT NULL REFERENCES media_audit(revision),
    fingerprint TEXT NOT NULL,
    held INTEGER NOT NULL,
    unresolved INTEGER NOT NULL
);
CREATE TABLE unlisted_candidate (
    location_id TEXT PRIMARY KEY NOT NULL,
    generation INTEGER NOT NULL,
    show_hint TEXT,
    FOREIGN KEY(location_id,generation) REFERENCES file_observation(location_id,generation)
);

-- Local triage is independent of episode and verified-content decisions.
-- A null category clears a review without erasing its history.
CREATE TABLE unlisted_review (
    location_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    sequence INTEGER NOT NULL CHECK(sequence>0),
    revision TEXT NOT NULL REFERENCES media_audit(revision),
    category TEXT CHECK(category IN ('episode','special','extra','unknown')),
    reviewed_at INTEGER NOT NULL,
    PRIMARY KEY(location_id,generation,sequence),
    FOREIGN KEY(location_id,generation) REFERENCES file_observation(location_id,generation)
);
