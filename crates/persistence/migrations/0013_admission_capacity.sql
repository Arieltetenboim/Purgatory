-- Wave 2 admission capacity and transfer identity.
-- Do not edit migrations 0001 through 0012.
-- `capacity` is the channel's player cap. 200 is the server default for
-- PURGATORY_CHANNEL_CAPACITY, used only to backfill rows that already exist.
-- A claim writes the running server's configured cap.
-- `pending_transfer_id` is the source's transfer fence. The move updates the
-- lease only while that id is still stored.
-- `admission_jti` is the one ticket result for the current lease. It is not a
-- history of tickets.

ALTER TABLE channel_generations
    ADD COLUMN capacity bigint NOT NULL DEFAULT 200;

ALTER TABLE channel_generations
    ADD CONSTRAINT channel_generations_capacity_positive CHECK (capacity > 0);

ALTER TABLE character_leases
    ADD COLUMN pending_transfer_id text,
    ADD COLUMN admission_jti text;

ALTER TABLE character_leases
    ADD CONSTRAINT character_leases_pending_transfer_id_len CHECK (
        pending_transfer_id IS NULL
        OR char_length(pending_transfer_id) BETWEEN 8 AND 80
    );

ALTER TABLE character_leases
    ADD CONSTRAINT character_leases_admission_jti_len CHECK (
        admission_jti IS NULL OR char_length(admission_jti) BETWEEN 8 AND 80
    );
