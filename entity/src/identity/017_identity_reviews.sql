-- The observations stay immutable. An approval can add a provider alias or
-- confirm a previously unbound story. Undo preserves the full decision trail.
CREATE TABLE provider_review_event (
    id INTEGER PRIMARY KEY,
    entry_id TEXT NOT NULL,
    snapshot_id TEXT NOT NULL,
    subject TEXT NOT NULL,
    namespace TEXT NOT NULL,
    issue TEXT NOT NULL,
    evidence TEXT NOT NULL,
    action TEXT NOT NULL CHECK(action IN ('accept','automatic','dismiss','restore','undo')),
    external_id TEXT,
    promoted TEXT REFERENCES identity_decision(id),
    previous TEXT REFERENCES identity_decision(id),
    decided_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    FOREIGN KEY(entry_id,snapshot_id) REFERENCES provider_snapshot(entry_id,id)
);
CREATE INDEX provider_review_subject ON provider_review_event(entry_id,subject,namespace,id DESC);
CREATE INDEX provider_review_claim ON provider_review_event(namespace,external_id);
