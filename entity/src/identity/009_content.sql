-- Local byte identity. No relation to story identity or collection eligibility.
CREATE TABLE media_content (
    id TEXT PRIMARY KEY NOT NULL,
    size INTEGER NOT NULL CHECK(size>0),
    algorithm TEXT NOT NULL,
    digest TEXT NOT NULL,
    UNIQUE(size,algorithm,digest)
);
CREATE TABLE media_digest (
    content_id TEXT NOT NULL REFERENCES media_content(id),
    algorithm TEXT NOT NULL,
    variant TEXT NOT NULL,
    digest TEXT NOT NULL,
    PRIMARY KEY(content_id,algorithm,variant)
);
-- Compatibility hashes can collide. Never use them to merge content.
CREATE INDEX digest_lookup ON media_digest(algorithm,variant,digest);
CREATE TABLE observation_content (
    location_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    content_id TEXT NOT NULL REFERENCES media_content(id),
    method TEXT NOT NULL,
    profile INTEGER NOT NULL,
    verified_at INTEGER NOT NULL,
    checked_at INTEGER NOT NULL,
    PRIMARY KEY(location_id,generation),
    FOREIGN KEY(location_id,generation) REFERENCES file_observation(location_id,generation)
);
CREATE INDEX content_copies ON observation_content(content_id);

-- Each manual request covers a snapshot of settled observations. A successful
-- publication consumes its job in the same transaction. Conflicts stay held.
CREATE TABLE hash_job (
    location_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    root_id TEXT NOT NULL REFERENCES media_root(id),
    ed2k INTEGER NOT NULL CHECK(ed2k IN (0,1)),
    state TEXT NOT NULL CHECK(state IN ('queued','running','pausing','paused','failed','conflict')),
    token TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    due_at INTEGER NOT NULL,
    error_code TEXT,
    candidate_digest TEXT,
    candidate_red TEXT,
    candidate_blue TEXT,
    PRIMARY KEY(location_id,generation),
    FOREIGN KEY(location_id,generation) REFERENCES file_observation(location_id,generation),
    CHECK((state IN ('running','pausing'))=(token IS NOT NULL))
);
CREATE INDEX hash_queue ON hash_job(root_id,state,due_at,location_id);
