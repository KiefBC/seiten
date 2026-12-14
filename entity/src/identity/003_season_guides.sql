-- A reviewed season mapping narrows a particular show's default guide.
-- Removing the pointer preserves the rule and all earlier decisions.
CREATE TABLE season_guide (
    entry_id TEXT NOT NULL,
    season INTEGER NOT NULL CHECK(season > 0),
    primary_slug TEXT NOT NULL,
    rule_id TEXT NOT NULL UNIQUE,
    PRIMARY KEY(entry_id,season),
    FOREIGN KEY(entry_id,rule_id) REFERENCES mapping_rule(source_entry_id,id)
);
