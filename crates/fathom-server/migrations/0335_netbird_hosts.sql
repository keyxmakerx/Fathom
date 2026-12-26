-- 0335 -- NetBird hosts a Steward lets Fathom read (ADR-0114; schema 0.58). Number 0335 was handed
-- out by the director thread for NetBird step two.
--
-- A. HOSTS. A NetBird management API Fathom reads over HTTPS GET: a self-hosted one by an address
--   inside a management range a Steward listed, or NetBird Cloud by a **named public host** (a DNS
--   name, only when a Steward turned that on for the organisation). `trust` is `exact` (one
--   certificate, by SHA-256) or `public_ca` (a chain to the roots Fathom ships, signed by one of up
--   to four issuing keys a Steward confirmed). `confirmed` is those fingerprints, one per line;
--   `learned` is what the last first contact showed, as canonical JSON, so a Steward can type the
--   last 16 hex of a key they were shown. The token stays in the vault: `login` is its id. Like
--   `device_read_sources` this is the organisation's own setting and sits in the clear: names,
--   addresses and public-key fingerprints, nothing secret. A removed host keeps its row.
--   **Sealed.** Each row carries a MAC (`row_seal`, the organisation's row key, over the row's
--   id, name, host, address, trust, keys, what it showed, routes, login and whether it is removed,
--   with its version and the chain entry that filed its last change), checked at every read: a
--   row edited in the database fails closed and nothing is sent to it.
--
-- B. THE SETTING. Whether named public hosts may be added at all; off until a Steward turns it
--   on, so Fathom contacts no public name by default.
--
-- Chain entries reuse `device_read_source_set` (system `netbird`), so no entry type is added.

CREATE TABLE IF NOT EXISTS netbird_hosts (
    organisation_id  text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id               text        NOT NULL CHECK (char_length(id) = 26),
    name             text        NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    host             text        NOT NULL CHECK (char_length(host) BETWEEN 3 AND 253),
    address          text        NULL CHECK (char_length(address) BETWEEN 2 AND 45),
    trust            text        NOT NULL CHECK (trust IN ('exact', 'public_ca')),
    confirmed        text        NOT NULL DEFAULT '' CHECK (char_length(confirmed) <= 400),
    learned          text        NULL CHECK (char_length(learned) <= 4000),
    routes           boolean     NOT NULL DEFAULT false,
    login            text        NOT NULL CHECK (login ~ '^cred_[0-9A-HJKMNP-TV-Z]{26}$'),
    added_by         text        NOT NULL REFERENCES accounts(id),
    added_at         timestamptz NOT NULL DEFAULT now(),
    row_version      integer     NOT NULL DEFAULT 1,
    chain_seq        bigint      NOT NULL DEFAULT 0,
    row_seal         bytea       NOT NULL,
    removed_by       text        NULL REFERENCES accounts(id),
    removed_at       timestamptz NULL,
    PRIMARY KEY (organisation_id, id)
);

ALTER TABLE netbird_hosts ENABLE ROW LEVEL SECURITY;
ALTER TABLE netbird_hosts FORCE ROW LEVEL SECURITY;
REVOKE DELETE, TRUNCATE, UPDATE ON netbird_hosts FROM fathom_app;
GRANT UPDATE (confirmed, learned, routes, row_version, chain_seq, row_seal, removed_by, removed_at) ON netbird_hosts TO fathom_app;

CREATE POLICY netbird_hosts_tenant ON netbird_hosts
    USING (organisation_id = current_setting('app.tenant_id', true))
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

CREATE TABLE IF NOT EXISTS netbird_settings (
    organisation_id  text        NOT NULL PRIMARY KEY REFERENCES organisations(id) ON DELETE RESTRICT,
    public_hosts     boolean     NOT NULL DEFAULT false,
    set_by           text        NOT NULL REFERENCES accounts(id),
    set_at           timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE netbird_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE netbird_settings FORCE ROW LEVEL SECURITY;
REVOKE DELETE, TRUNCATE ON netbird_settings FROM fathom_app;

CREATE POLICY netbird_settings_tenant ON netbird_settings
    USING (organisation_id = current_setting('app.tenant_id', true))
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
