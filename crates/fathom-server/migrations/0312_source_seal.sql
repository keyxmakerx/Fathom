-- 0312 -- Seal the monitoring sources Fathom reads (#579 and the director's checks, 2026-12-26).
-- No schema/ change.
--
-- A source (`device_read_sources`, Zabbix) decides where a vault login is sent and which
-- certificate authority is trusted there. Until now a row edited in the database was believed.
-- From here each row carries a MAC (`row_seal`, the organisation's row key, over every column that
-- decides where the login goes and what is trusted, whether the source is removed, the row's
-- version and the chain entry that filed its last change), checked at every read: a row edited
-- in the database, or put there by hand (no valid seal), fails closed and nothing is sent to it.
--
-- **Existing rows are retired, not sealed.** A vault login's id is `cred_` and a ULID (31
-- characters); this table took 26 only, and the code refused anything else, so no source added
-- before this migration could ever open its token: none ever worked. They are marked removed, and
-- a Steward adds the source again. (Sealing them at start-up would have let anyone who can write
-- the table forge a source and have it sealed, so there is no such pass.)
--
-- A removed source stays removed: a trigger refuses clearing `removed_at`, so an old row (its
-- old version, chain entry and seal) cannot be put back in use.

ALTER TABLE device_read_sources DROP CONSTRAINT IF EXISTS device_read_sources_login_check;
ALTER TABLE device_read_sources
    ADD CONSTRAINT device_read_sources_login_check CHECK (char_length(login) IN (26, 31));

ALTER TABLE device_read_sources
    ADD COLUMN IF NOT EXISTS row_version integer NOT NULL DEFAULT 1,
    ADD COLUMN IF NOT EXISTS chain_seq    bigint  NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS row_seal     bytea   NULL
        CHECK (row_seal IS NULL OR octet_length(row_seal) = 32);

-- Invariant 11: this statement reads and writes every organisation's rows, so the policy is off
-- for it alone.
ALTER TABLE device_read_sources NO FORCE ROW LEVEL SECURITY;
UPDATE device_read_sources
   SET removed_at = now(), removed_by = added_by
 WHERE removed_at IS NULL;
ALTER TABLE device_read_sources FORCE ROW LEVEL SECURITY;

GRANT UPDATE (row_version, chain_seq, row_seal) ON device_read_sources TO fathom_app;

CREATE FUNCTION device_read_sources_stay_removed() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.removed_at IS NOT NULL AND NEW.removed_at IS NULL THEN
        RAISE EXCEPTION 'a removed monitoring source stays removed' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER device_read_sources_stay_removed
    BEFORE UPDATE ON device_read_sources
    FOR EACH ROW EXECUTE FUNCTION device_read_sources_stay_removed();
