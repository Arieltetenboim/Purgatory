-- One authenticated occupancy per login. This is not account_sessions
-- (the password credential) and not character_leases (gameplay authority).
-- A second login must not revoke a live row.

CREATE TABLE account_occupancy (
    owner_login text PRIMARY KEY REFERENCES dev_users (login),
    generation bigint NOT NULL,
    credential_id text NOT NULL,
    attempt_id text NOT NULL,
    holder_process_id text NOT NULL,
    phase text NOT NULL,
    created_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    CONSTRAINT account_occupancy_generation_positive CHECK (generation > 0),
    CONSTRAINT account_occupancy_credential_len CHECK (char_length(credential_id) BETWEEN 8 AND 128),
    CONSTRAINT account_occupancy_attempt_len CHECK (char_length(attempt_id) BETWEEN 8 AND 128),
    CONSTRAINT account_occupancy_holder_len CHECK (octet_length(holder_process_id) BETWEEN 1 AND 128),
    CONSTRAINT account_occupancy_phase CHECK (phase IN ('authenticated', 'gameplay'))
);
