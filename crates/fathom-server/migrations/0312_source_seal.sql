-- 0312 -- Seal the monitoring sources Fathom reads (#579 and the director's check, 2026-12-26).
-- No schema/ change.
--
-- A source (`device_read_sources`, Zabbix) decides where a vault login is sent and which
-- certificate authority is trusted there. Until now a row edited in the database was believed.
-- From here each row carries a MAC (`row_seal`, the organisation's row key, over every column that
-- decides where the login goes and what is trusted, whether the source is removed, the row's
-- version and the chain entry that filed its last change), checked at every read: a row edited
-- in the database, un-removed, or added by hand fails closed and nothing is sent to it.
--
-- SQL cannot make the MAC, so rows that exist now are marked `legacy` here and sealed once by the
-- server as it starts (`discovery::seal_legacy_sources`), each as it stands. An unsealed row that
-- is not marked `legacy` is never sealed and never read.

ALTER TABLE device_read_sources
    ADD COLUMN IF NOT EXISTS row_version integer NOT NULL DEFAULT 1,
    ADD COLUMN IF NOT EXISTS chain_seq    bigint  NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS row_seal     bytea   NULL
        CHECK (row_seal IS NULL OR octet_length(row_seal) = 32),
    ADD COLUMN IF NOT EXISTS legacy       boolean NOT NULL DEFAULT false;

-- A vault login's id is `cred_` and a ULID (31 characters); the table took 26 only, so a real
-- login could never be listed. Both lengths are allowed now.
ALTER TABLE device_read_sources DROP CONSTRAINT IF EXISTS device_read_sources_login_check;
ALTER TABLE device_read_sources
    ADD CONSTRAINT device_read_sources_login_check CHECK (char_length(login) IN (26, 31));

-- Invariant 11: the table's reads are under forced row-level security. This one statement reads
-- and writes every organisation's rows, so it runs with the policy off for this statement only.
ALTER TABLE device_read_sources NO FORCE ROW LEVEL SECURITY;
UPDATE device_read_sources SET legacy = true WHERE row_seal IS NULL;
ALTER TABLE device_read_sources FORCE ROW LEVEL SECURITY;

GRANT UPDATE (row_version, chain_seq, row_seal, legacy) ON device_read_sources TO fathom_app;

-- The start-up pass must find which organisations hold a legacy row before it can enter any one of
-- them. This policy lets it see exactly those rows (unsealed and marked legacy), and only while
-- the transaction says `app.source_seal_custody`, which `discovery::seal_legacy_sources` alone
-- sets. Nothing else is opened, and it writes nothing: each row is sealed inside its own tenant.
CREATE POLICY device_read_sources_seal_custody ON device_read_sources
    FOR SELECT
    USING (current_setting('app.source_seal_custody', true) = 'yes'
           AND legacy AND row_seal IS NULL);
