-- MMO overhaul Phase 3 (ADR-0081, ADR-0083). Applied after 0007_accounts.sql.
-- A channel is one server process. The lease row records which channel holds
-- it, so the World Director can move it with a compare-and-set on
-- (generation, holder_channel) and the target can admit the arrival with a
-- second one. NULL is a lease taken before this migration or by a process
-- that has not claimed a channel; such a lease cannot be moved.

ALTER TABLE character_leases
    ADD COLUMN holder_channel bigint;

ALTER TABLE character_leases
    ADD CONSTRAINT character_leases_holder_nonnegative
    CHECK (holder_channel IS NULL OR holder_channel >= 0);

CREATE INDEX character_leases_holder
    ON character_leases (holder_channel)
    WHERE holder_channel IS NOT NULL;

-- Channel ids are 1-based from Phase 3; the single-process server used the
-- fixed id 0. Its ordinary ground drops become unscoped, so the next channel
-- claim retires them, as unclaimed ground loot is retired after any restart.
UPDATE item_instances
SET ground_channel_id = NULL, ground_generation = NULL
WHERE state = 'live' AND location_kind = 'ground' AND ground_channel_id = 0;
