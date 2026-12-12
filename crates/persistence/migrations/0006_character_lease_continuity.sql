-- Phase 12 C7R revised Option A: admission-time continuity marker.
-- Apply only with no live game-server processes holding character leases.
-- An unexpired lease at migration time is an incompatible live holder.

DO $$
BEGIN
    IF EXISTS (
        SELECT 1
        FROM character_leases
        WHERE expires_at > clock_timestamp()
    ) THEN
        RAISE EXCEPTION
            'migration 0006 requires no live character leases; stop all game servers and wait for lease expiry first';
    END IF;
END $$;

ALTER TABLE character_leases
    ADD COLUMN continuity text NOT NULL DEFAULT 'settled',
    ADD COLUMN holder_process_id text;

ALTER TABLE character_leases
    ADD CONSTRAINT character_leases_continuity_check
        CHECK (continuity IN ('live', 'settled', 'recovering'));

ALTER TABLE character_leases
    ADD CONSTRAINT character_leases_holder_when_unresolved CHECK (
        (
            continuity = 'settled'
            AND holder_process_id IS NULL
        )
        OR (
            continuity IN ('live', 'recovering')
            AND holder_process_id IS NOT NULL
            AND octet_length(holder_process_id) BETWEEN 1 AND 128
        )
    );

-- Controlled migration: every existing row is treated as cleanly settled.
-- Do not invent live holders or auto-clear unresolved sessions at startup.
UPDATE character_leases
SET continuity = 'settled',
    holder_process_id = NULL;
