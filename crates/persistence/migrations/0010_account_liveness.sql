-- Frontend disconnect recovery is separate from activity idle and from
-- the 12-hour browsing cap. Existing rows keep their activity deadline as
-- the liveness deadline so a migration does not unlock a live session.

ALTER TABLE account_occupancy
    ADD COLUMN liveness_expires_at timestamptz;

UPDATE account_occupancy
   SET liveness_expires_at = expires_at
 WHERE liveness_expires_at IS NULL;

ALTER TABLE account_occupancy
    ALTER COLUMN liveness_expires_at SET NOT NULL;
