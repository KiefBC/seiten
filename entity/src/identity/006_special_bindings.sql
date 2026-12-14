-- Keep a single set of ID reservations across regular episodes and specials.
-- SQLite requires rebuilding the table to widen the season constraint.
CREATE TABLE episode_binding_v6 (
    source_episode_id TEXT PRIMARY KEY NOT NULL REFERENCES source_episode(id),
    story_episode_id TEXT NOT NULL UNIQUE REFERENCES story_episode(id),
    tvdb TEXT NOT NULL UNIQUE,
    tmdb TEXT UNIQUE,
    season INTEGER NOT NULL CHECK(season>=0),
    number INTEGER NOT NULL CHECK(number>0),
    active INTEGER NOT NULL CHECK(active IN (0,1))
);
INSERT INTO episode_binding_v6(source_episode_id,story_episode_id,tvdb,tmdb,season,number,active)
    SELECT source_episode_id,story_episode_id,tvdb,tmdb,season,number,active FROM episode_binding;
DROP TABLE episode_binding;
ALTER TABLE episode_binding_v6 RENAME TO episode_binding;
