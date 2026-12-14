-- A baseline accepted from a particular revision is separate from a user edit.
-- Withdrawal appends a compensating record. Old evidence stays inspectable.
CREATE TABLE classification_decision (
    id INTEGER PRIMARY KEY,
    story_episode_id TEXT NOT NULL REFERENCES story_episode(id),
    scope_id TEXT NOT NULL,
    source_episode_id TEXT NOT NULL,
    action TEXT NOT NULL CHECK(action IN ('accept','automatic','withdraw')),
    kind TEXT CHECK(kind IN ('Canon','AnimeCanon','Mixed','Filler')),
    decided_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CHECK((kind IS NULL) = (action='withdraw')),
    FOREIGN KEY(scope_id,source_episode_id) REFERENCES classification_evidence(scope_id,source_episode_id)
);
CREATE INDEX classification_story ON classification_decision(story_episode_id,id DESC);
