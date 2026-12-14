-- A queued row is also the durable work item. The single local worker
-- commits the outcome and streams together, so interrupted work is retryable.
CREATE TABLE media_probe (
    location_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    profile INTEGER NOT NULL,
    root_id TEXT NOT NULL REFERENCES media_root(id),
    status TEXT NOT NULL CHECK(status IN ('queued','ready','failed')),
    error_code TEXT,
    tool_version TEXT,
    container TEXT,
    duration_ms INTEGER,
    elapsed_ms INTEGER,
    finished_at INTEGER,
    PRIMARY KEY(location_id,generation,profile),
    FOREIGN KEY(location_id,generation) REFERENCES file_observation(location_id,generation)
);
CREATE INDEX probe_queue ON media_probe(root_id,profile,status,location_id);

CREATE TABLE media_stream (
    location_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    profile INTEGER NOT NULL,
    stream_index INTEGER NOT NULL CHECK(stream_index>=0),
    kind TEXT NOT NULL,
    codec TEXT, codec_profile TEXT, width INTEGER, height INTEGER,
    pixel_format TEXT, bit_depth INTEGER, depth_inferred INTEGER,
    primaries TEXT, transfer TEXT, matrix TEXT, hdr_metadata TEXT,
    channels INTEGER, layout TEXT, language_tag TEXT, language TEXT,
    is_default INTEGER, forced INTEGER, commentary INTEGER, title_hint TEXT,
    PRIMARY KEY(location_id,generation,profile,stream_index),
    FOREIGN KEY(location_id,generation,profile)
        REFERENCES media_probe(location_id,generation,profile)
);

-- Current filename candidates only. A match is never an embedded stream.
CREATE TABLE sidecar_link (
    video_id TEXT NOT NULL, video_generation INTEGER NOT NULL,
    subtitle_id TEXT NOT NULL, subtitle_generation INTEGER NOT NULL,
    ambiguous INTEGER NOT NULL, language_hint TEXT, forced_hint INTEGER,
    PRIMARY KEY(video_id,subtitle_id),
    FOREIGN KEY(video_id,video_generation) REFERENCES file_observation(location_id,generation),
    FOREIGN KEY(subtitle_id,subtitle_generation) REFERENCES file_observation(location_id,generation)
);
