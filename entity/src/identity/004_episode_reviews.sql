-- One active decision per Plex episode. The evidence digest binds approval to
-- the exact positions, titles, dates and story UUID the user reviewed.
CREATE TABLE episode_review (
    entry_id TEXT NOT NULL,
    source_episode_id TEXT PRIMARY KEY NOT NULL,
    rule_id TEXT UNIQUE NOT NULL,
    evidence TEXT NOT NULL,
    FOREIGN KEY(entry_id,source_episode_id) REFERENCES source_episode(entry_id,id),
    FOREIGN KEY(entry_id,rule_id) REFERENCES mapping_rule(source_entry_id,id)
);
