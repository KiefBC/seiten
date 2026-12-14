-- Only the head's freshness changes. Evidence and review history are append-only.
CREATE TABLE media_audit (
    revision TEXT PRIMARY KEY NOT NULL,
    scope TEXT NOT NULL,
    checked_at INTEGER NOT NULL,
    unavailable INTEGER NOT NULL CHECK(unavailable IN (0,1)),
    current_slot INTEGER UNIQUE CHECK(current_slot=1)
);
CREATE TABLE media_source_ref (
    revision TEXT NOT NULL REFERENCES media_audit(revision),
    ordinal INTEGER NOT NULL,
    provider TEXT NOT NULL,
    instance TEXT NOT NULL,
    library TEXT NOT NULL,
    show_key TEXT NOT NULL,
    item_key TEXT NOT NULL,
    version_key TEXT,
    part_key TEXT,
    part_number INTEGER NOT NULL CHECK(part_number>0),
    part_count INTEGER NOT NULL CHECK(part_count>=part_number),
    expected_bytes INTEGER,
    location_id TEXT,
    generation INTEGER,
    source_episode_id TEXT REFERENCES source_episode(id),
    source_revision_id TEXT REFERENCES source_revision(id),
    decision_id TEXT,
    issue TEXT NOT NULL,
    manifest TEXT NOT NULL,
    PRIMARY KEY(revision,ordinal),
    CHECK((location_id IS NULL)=(generation IS NULL)),
    FOREIGN KEY(location_id,generation) REFERENCES file_observation(location_id,generation),
    FOREIGN KEY(source_episode_id,decision_id) REFERENCES identity_decision(source_episode_id,id)
);
CREATE INDEX media_ref_observation ON media_source_ref(location_id,generation);
CREATE INDEX media_ref_source ON media_source_ref(source_episode_id,decision_id);

CREATE TABLE media_claim (
    revision TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    sequence INTEGER NOT NULL,
    story_episode_id TEXT REFERENCES story_episode(id),
    role TEXT NOT NULL CHECK(role IN ('whole','partial','unknown')),
    edition TEXT,
    release_group TEXT,
    origin TEXT NOT NULL,
    confidence TEXT NOT NULL,
    PRIMARY KEY(revision,ordinal,sequence),
    FOREIGN KEY(revision,ordinal) REFERENCES media_source_ref(revision,ordinal)
);

CREATE TABLE media_link_decision (
    id TEXT PRIMARY KEY NOT NULL,
    content_id TEXT NOT NULL REFERENCES media_content(id),
    state TEXT NOT NULL CHECK(state IN ('accepted','rejected','cleared')),
    origin TEXT NOT NULL CHECK(origin='manual'),
    evidence_revision TEXT REFERENCES media_audit(revision),
    evidence_ordinal INTEGER,
    predecessor TEXT,
    reason TEXT NOT NULL,
    decided_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(content_id,id),
    FOREIGN KEY(content_id,predecessor) REFERENCES media_link_decision(content_id,id),
    FOREIGN KEY(evidence_revision,evidence_ordinal) REFERENCES media_source_ref(revision,ordinal)
);
CREATE TABLE media_link_part (
    decision_id TEXT NOT NULL REFERENCES media_link_decision(id),
    sequence INTEGER NOT NULL CHECK(sequence>0),
    story_episode_id TEXT NOT NULL REFERENCES story_episode(id),
    role TEXT NOT NULL CHECK(role IN ('whole','partial','unknown')),
    start_ms INTEGER,
    end_ms INTEGER,
    CHECK((start_ms IS NULL AND end_ms IS NULL) OR
      (start_ms IS NOT NULL AND end_ms IS NOT NULL AND start_ms>=0 AND end_ms>start_ms)),
    PRIMARY KEY(decision_id,sequence),
    UNIQUE(decision_id,story_episode_id)
);
CREATE INDEX media_story_lookup ON media_link_part(story_episode_id,decision_id);
CREATE TABLE current_media_link (
    content_id TEXT PRIMARY KEY NOT NULL,
    decision_id TEXT NOT NULL,
    FOREIGN KEY(content_id,decision_id) REFERENCES media_link_decision(content_id,id)
);

-- Remember the first supported story translation even across gaps in Plex.
CREATE TABLE media_source_anchor (
    content_id TEXT NOT NULL REFERENCES media_content(id),
    source_episode_id TEXT NOT NULL,
    decision_id TEXT NOT NULL,
    PRIMARY KEY(content_id,source_episode_id),
    FOREIGN KEY(source_episode_id,decision_id) REFERENCES identity_decision(source_episode_id,id)
);
