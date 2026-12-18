-- Explicit occupancy credential classification.
-- An accounts row is a password identity. A dev_users row without one is a
-- development identity. A missing account_sessions row never becomes
-- development. An ambiguous row aborts this migration.

ALTER TABLE account_occupancy
    ADD COLUMN credential_kind text;

UPDATE account_occupancy AS o
   SET credential_kind = CASE
           WHEN EXISTS (SELECT 1 FROM accounts AS a WHERE a.login = o.owner_login)
               THEN 'password_session'
           WHEN EXISTS (SELECT 1 FROM dev_users AS d WHERE d.login = o.owner_login)
            AND NOT EXISTS (SELECT 1 FROM accounts AS a WHERE a.login = o.owner_login)
               THEN 'development'
           ELSE NULL
       END;

DO $$
DECLARE
    unclassified integer;
    foreign_credential integer;
BEGIN
    SELECT count(*) INTO unclassified
      FROM account_occupancy
     WHERE credential_kind IS NULL
        OR credential_kind NOT IN ('development', 'password_session');
    IF unclassified <> 0 THEN
        RAISE EXCEPTION
            'account occupancy credential kind is unclassified or ambiguous';
    END IF;

    -- A password credential that decodes to another account's session is
    -- inconsistent. Development rows are not compared to account_sessions.
    -- Non-hex password credentials do not decode and stay password_session.
    SELECT count(*) INTO foreign_credential
      FROM account_occupancy AS o
      JOIN accounts AS a ON a.login = o.owner_login
      JOIN account_sessions AS s
        ON o.credential_kind = 'password_session'
       AND s.session_id = (
           SELECT decode(c.credential, 'hex')
             FROM (SELECT o.credential_id AS credential) AS c
            WHERE c.credential ~ '^[0-9a-f]{32}$'
       )
       AND s.account_id <> a.account_id;
    IF foreign_credential <> 0 THEN
        RAISE EXCEPTION
            'account occupancy credential belongs to another account';
    END IF;
END $$;

ALTER TABLE account_occupancy
    ALTER COLUMN credential_kind SET NOT NULL;

ALTER TABLE account_occupancy
    ADD CONSTRAINT account_occupancy_credential_kind
        CHECK (credential_kind IN ('development', 'password_session'));
