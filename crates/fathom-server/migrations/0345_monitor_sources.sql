-- 0345 -- Prometheus and Alertmanager a Steward lets Fathom read (ADR-0115; no schema change).
-- Number 0345 was handed out by the director thread for monitoring.
--
-- A monitoring source Fathom reads over HTTPS GET, by an address inside a range a Steward listed
-- for reading (no DNS, no redirects, no plain HTTP). `confirmed` is the one certificate a Steward
-- pinned, its SHA-256 as the reader writes it; `learned` is what the last first contact showed,
-- so a Steward can type the last 16 hex of it. `auth` is `none`, `bearer` (a vault API login) or
-- `basic` (a vault login); the secret stays in the vault and `login` is its id. `jobs` is the
-- explicit list of Prometheus jobs whose targets count as a device's reachability, one per line.
-- Names, addresses and public fingerprints: nothing secret. A removed source keeps its row.
--
-- **Sealed.** Each row carries a MAC (`row_seal`, the organisation's row key, over every column
-- that decides where a login goes, what is trusted there, and what is read, with the row's
-- version and the chain entry that filed its last change), checked at every read: a row edited in
-- the database fails closed and nothing is sent to it.
--
-- Chain entries reuse `device_read_source_set` (system `prometheus` or `alertmanager`).

CREATE TABLE IF NOT EXISTS monitor_sources (
    organisation_id  text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id               text        NOT NULL CHECK (char_length(id) = 26),
    system           text        NOT NULL CHECK (system IN ('prometheus', 'alertmanager')),
    name             text        NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    address          text        NOT NULL CHECK (char_length(address) BETWEEN 2 AND 45),
    port             integer     NOT NULL CHECK (port BETWEEN 1 AND 65535),
    tls_name         text        NULL CHECK (char_length(tls_name) BETWEEN 3 AND 253),
    auth             text        NOT NULL CHECK (auth IN ('none', 'bearer', 'basic')),
    login            text        NULL CHECK (login ~ '^cred_[0-9A-HJKMNP-TV-Z]{26}$'),
    confirmed        text        NOT NULL DEFAULT '' CHECK (char_length(confirmed) <= 95),
    learned          text        NOT NULL DEFAULT '' CHECK (char_length(learned) <= 95),
    jobs             text        NOT NULL DEFAULT '' CHECK (char_length(jobs) <= 2400),
    added_by         text        NOT NULL REFERENCES accounts(id),
    added_at         timestamptz NOT NULL DEFAULT now(),
    row_version      integer     NOT NULL DEFAULT 1,
    chain_seq        bigint      NOT NULL DEFAULT 0,
    row_seal         bytea       NOT NULL,
    removed_by       text        NULL REFERENCES accounts(id),
    removed_at       timestamptz NULL,
    PRIMARY KEY (organisation_id, id),
    CHECK ((auth = 'none') = (login IS NULL))
);

ALTER TABLE monitor_sources ENABLE ROW LEVEL SECURITY;
ALTER TABLE monitor_sources FORCE ROW LEVEL SECURITY;
REVOKE DELETE, TRUNCATE, UPDATE ON monitor_sources FROM fathom_app;
GRANT UPDATE (confirmed, learned, jobs, row_version, chain_seq, row_seal, removed_by, removed_at) ON monitor_sources TO fathom_app;

CREATE POLICY monitor_sources_tenant ON monitor_sources
    USING (organisation_id = current_setting('app.tenant_id', true))
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
