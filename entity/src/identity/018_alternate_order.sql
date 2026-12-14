-- Older inventory snapshots can't prove whether an edition tag was present.
-- Record only the absence of a tag on a fresh observation, never its contents.
CREATE TABLE standard_edition (
    snapshot_id TEXT PRIMARY KEY NOT NULL REFERENCES provider_snapshot(id)
);

-- Each member has its own explicit broadcast number in classification_evidence.
-- A link is a review hint, never a position, mapping rule or story decision.
CREATE TABLE classification_order_link (
    scope_id TEXT NOT NULL,
    source_episode_id TEXT NOT NULL,
    preceding TEXT NOT NULL,
    following TEXT NOT NULL,
    maze_season INTEGER NOT NULL CHECK(maze_season > 0),
    maze_number INTEGER NOT NULL CHECK(maze_number > 0),
    tvdb TEXT NOT NULL,
    tmdb TEXT NOT NULL,
    guard TEXT NOT NULL,
    PRIMARY KEY(scope_id, source_episode_id),
    FOREIGN KEY(scope_id,source_episode_id) REFERENCES classification_evidence(scope_id,source_episode_id),
    FOREIGN KEY(scope_id,preceding) REFERENCES classification_evidence(scope_id,source_episode_id),
    FOREIGN KEY(scope_id,following) REFERENCES classification_evidence(scope_id,source_episode_id)
);
