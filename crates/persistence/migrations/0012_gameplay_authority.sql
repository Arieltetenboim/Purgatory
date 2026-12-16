-- Wave 1 gameplay authority binding.
-- These columns record the World Session that admitted the character.
-- A null binding is historical and never authorizes an account release.
-- Capacity, transfer identity, and admission-result columns are not part of
-- this migration.

ALTER TABLE character_leases
    ADD COLUMN authority_credential_id text,
    ADD COLUMN authority_occupancy_generation bigint,
    ADD COLUMN authority_holder text;

ALTER TABLE character_leases
    ADD CONSTRAINT character_leases_authority_complete CHECK (
        (
            authority_credential_id IS NULL
            AND authority_occupancy_generation IS NULL
            AND authority_holder IS NULL
        )
        OR (
            authority_credential_id IS NOT NULL
            AND char_length(authority_credential_id) BETWEEN 8 AND 128
            AND authority_occupancy_generation IS NOT NULL
            AND authority_occupancy_generation > 0
            AND authority_holder IS NOT NULL
            AND octet_length(authority_holder) BETWEEN 1 AND 128
        )
    );
