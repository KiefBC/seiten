-- Keep superseded rule sets for audit. A one-episode range and an
-- exception can have identical endpoints but different precedence.
CREATE TABLE provider_rule (
    rule_id TEXT PRIMARY KEY NOT NULL REFERENCES mapping_rule(id),
    evidence TEXT NOT NULL CHECK(evidence IN ('range','exception','manual_range','manual_episode','block')),
    active INTEGER NOT NULL CHECK(active IN (0,1))
);
CREATE INDEX mapping_rule_revision ON mapping_rule(revision_id);
