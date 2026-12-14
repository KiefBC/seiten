-- Append one decision for each local correction. NULL restores automatic classification.
CREATE TABLE episode_label (
    id INTEGER PRIMARY KEY,
    source_episode_id TEXT NOT NULL REFERENCES source_episode(id),
    story_episode_id TEXT NOT NULL REFERENCES story_episode(id),
    evidence TEXT NOT NULL,
    kind TEXT CHECK (kind IN ('Canon','AnimeCanon','Mixed','Filler','Unknown')),
    decided_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX episode_label_latest ON episode_label(source_episode_id, id DESC);
