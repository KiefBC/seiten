-- Stable, source-scoped public episode identifiers reported by Plex.
-- Keep reservations when evidence disappears so a later match cannot
-- silently move an existing story to a different source or edition.
CREATE TABLE episode_binding (
    source_episode_id TEXT PRIMARY KEY NOT NULL REFERENCES source_episode(id),
    story_episode_id TEXT NOT NULL UNIQUE REFERENCES story_episode(id),
    tvdb TEXT NOT NULL UNIQUE,
    tmdb TEXT UNIQUE,
    season INTEGER NOT NULL CHECK(season>0),
    number INTEGER NOT NULL CHECK(number>0),
    active INTEGER NOT NULL CHECK(active IN (0,1))
);
