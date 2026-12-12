-- Phase 12 C7R character ability cooldown continuity.
-- Applied after 0004_current_health.sql.
-- Do not edit 0001–0004.
--
-- Absolute wall-clock ready-at times survive logout, reconnect, character
-- switch, clean restart, and offline expiry. Simulation-tick ready-at stays
-- World-authoritative during live play. Abrupt process crash durability is
-- not required. Rows are replaced only by an applied character snapshot that
-- explicitly carries cooldown state.

CREATE TABLE character_ability_cooldowns (
    character_id bytea NOT NULL REFERENCES characters (character_id),
    ability_content_id integer NOT NULL,
    ready_at_unix_ms bigint NOT NULL,
    PRIMARY KEY (character_id, ability_content_id),
    CONSTRAINT character_ability_cooldowns_ready_at_positive
        CHECK (ready_at_unix_ms > 0)
);

CREATE INDEX character_ability_cooldowns_ready_at
    ON character_ability_cooldowns (ready_at_unix_ms);
