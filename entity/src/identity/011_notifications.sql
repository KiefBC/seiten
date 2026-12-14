-- A receipt contains a one-way digest, never the webhook body or the remote path.
CREATE TABLE media_delivery (
    digest TEXT PRIMARY KEY NOT NULL,
    expires_at INTEGER NOT NULL
);
CREATE INDEX delivery_expiry ON media_delivery(expires_at);

-- Full requests and non-recursive folder checks share the existing root worker.
CREATE TABLE media_change (
    root_id TEXT NOT NULL REFERENCES media_root(id),
    scope TEXT NOT NULL CHECK(scope IN ('full','folder')),
    directory TEXT NOT NULL,
    due_at INTEGER,
    run_id TEXT UNIQUE REFERENCES scan_run(id),
    again INTEGER NOT NULL DEFAULT 0 CHECK(again IN (0,1)),
    attempts INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    PRIMARY KEY(root_id,scope,directory),
    CHECK(scope='folder' OR (directory='' AND run_id IS NULL))
);
CREATE INDEX pending_changes ON media_change(root_id,due_at);

-- Remember the scope of historical scans without retaining extra path copies.
CREATE TABLE media_target_run (
    run_id TEXT PRIMARY KEY NOT NULL REFERENCES scan_run(id)
);

-- The Plex refresh signal survives a restart even when no roots are configured.
CREATE TABLE media_signal (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    running INTEGER NOT NULL DEFAULT 0 CHECK(running IN (0,1)),
    due_at INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0
);
