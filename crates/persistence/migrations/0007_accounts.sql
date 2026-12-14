-- MMO overhaul Phase 2 accounts (ADR-0079). Applied after 0004_current_health.sql.
-- Do not edit 0001, 0002, 0003, or 0004.
--
-- dev_users stays the one namespace of login names. An accounts row makes a
-- login a password account; a login without one is a development allowlist
-- entry that only dev-login builds accept. Times are Unix seconds from the
-- auth service or channel server clock. Session and token ids are random
-- bytes; refresh tokens are stored only as SHA-256.

CREATE TABLE accounts (
    account_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    login text NOT NULL UNIQUE REFERENCES dev_users (login),
    password_hash text NOT NULL,
    created_at bigint NOT NULL,
    failed_logins integer NOT NULL DEFAULT 0,
    locked_until bigint NOT NULL DEFAULT 0,
    disabled boolean NOT NULL DEFAULT false,
    CONSTRAINT accounts_hash_length CHECK (char_length(password_hash) BETWEEN 20 AND 256),
    CONSTRAINT accounts_failed_nonnegative CHECK (failed_logins >= 0),
    CONSTRAINT accounts_login_account UNIQUE (login, account_id)
);

CREATE TABLE account_sessions (
    session_id bytea PRIMARY KEY,
    account_id bigint NOT NULL REFERENCES accounts (account_id),
    created_at bigint NOT NULL,
    expires_at bigint NOT NULL,
    revoked_at bigint,
    revoke_reason text,
    CONSTRAINT account_sessions_id_width CHECK (octet_length(session_id) = 16),
    CONSTRAINT account_sessions_expiry CHECK (expires_at > created_at),
    CONSTRAINT account_sessions_revocation CHECK (
        (revoked_at IS NULL AND revoke_reason IS NULL)
        OR (
            revoked_at IS NOT NULL
            AND revoke_reason IN ('logout', 'superseded', 'refresh_reuse')
        )
    )
);

CREATE INDEX account_sessions_live
    ON account_sessions (account_id)
    WHERE revoked_at IS NULL;

CREATE TABLE refresh_tokens (
    token_hash bytea PRIMARY KEY,
    session_id bytea NOT NULL REFERENCES account_sessions (session_id),
    issued_at bigint NOT NULL,
    expires_at bigint NOT NULL,
    used_at bigint,
    CONSTRAINT refresh_tokens_hash_width CHECK (octet_length(token_hash) = 32),
    CONSTRAINT refresh_tokens_expiry CHECK (expires_at > issued_at)
);

CREATE INDEX refresh_tokens_session ON refresh_tokens (session_id);

-- One session token admits one channel connection. Rows are kept until the
-- token could no longer verify, then pruned.
CREATE TABLE consumed_session_tokens (
    jti bytea PRIMARY KEY,
    keep_until bigint NOT NULL,
    CONSTRAINT consumed_session_tokens_jti_width CHECK (octet_length(jti) = 16)
);

CREATE INDEX consumed_session_tokens_keep_until ON consumed_session_tokens (keep_until);

-- Characters of an account name it. The pair must match the account row, so
-- account_id cannot point at another login's account. Development-login
-- characters keep account_id NULL.
ALTER TABLE characters ADD COLUMN account_id bigint;

ALTER TABLE characters
    ADD CONSTRAINT characters_account_matches_owner
        FOREIGN KEY (owner_login, account_id) REFERENCES accounts (login, account_id);

CREATE INDEX characters_account ON characters (account_id) WHERE account_id IS NOT NULL;

-- The runtime role cannot insert development users. Registration creates the
-- login row and its account together through this function, which runs with
-- the migration role's rights and can only make password accounts.
CREATE FUNCTION register_account(p_login text, p_password_hash text, p_now bigint)
RETURNS bigint
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path FROM CURRENT
AS $$
DECLARE
    new_id bigint;
BEGIN
    INSERT INTO dev_users (login) VALUES (p_login);
    INSERT INTO accounts (login, password_hash, created_at)
        VALUES (p_login, p_password_hash, p_now)
        RETURNING account_id INTO new_id;
    RETURN new_id;
END;
$$;

REVOKE ALL ON FUNCTION register_account(text, text, bigint) FROM PUBLIC;
