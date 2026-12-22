-- 0308 -- two fixes from the security audit of 21 Dec 2026.
--
-- A. LOG SHIPPING (finding 5). A log server shipping no longer goes to still gets what waited for
-- it, for a bounded time.
--
-- Until now, turning shipping off or pointing it at another host deleted every entry still
-- waiting, the `log_shipping_set` entry among them, so the log server that was left saw only
-- silence. Now `log_ship::set` writes one row here with the settings as they were, and the worker
-- sends the entries up to `last_seq` there, the last of them saying shipping was turned off or
-- moved. After `until_at` the row goes, and what is still waiting goes with it, counted in
-- `organisation_log_shipping.dropped`.
--
-- Which entries are whose: a spool entry belongs to the row with the smallest `last_seq` that is
-- not below its `spool_seq`; an entry above every row belongs to the settings in force.
CREATE TABLE IF NOT EXISTS log_ship_leaving (
    -- The `spool_seq` of the entry that says shipping left, the last one this log server gets.
    last_seq         bigint      PRIMARY KEY,
    organisation_id  text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    transport        text        NOT NULL CHECK (transport IN ('syslog_tls', 'https_json')),
    host             text        NOT NULL CHECK (char_length(host) BETWEEN 1 AND 253),
    port             integer     NOT NULL CHECK (port BETWEEN 1 AND 65535),
    path             text        NOT NULL DEFAULT '' CHECK (char_length(path) <= 512),
    -- The lower of the level before and the level saved with the change.
    level            text        NOT NULL CHECK (level IN ('names', 'kinds', 'values')),
    pin_sha256       bytea       NOT NULL CHECK (octet_length(pin_sha256) = 32),
    -- HTTPS only: the vault login whose password is the token. Never a copy of it.
    credential_id    text        NULL,
    -- The Steward who had chosen that login; the vault is asked as them.
    set_by           text        NOT NULL REFERENCES accounts(id),
    until_at         timestamptz NOT NULL,
    last_try_at      timestamptz NULL
);
CREATE INDEX IF NOT EXISTS log_ship_leaving_org_idx
    ON log_ship_leaving (organisation_id, last_seq);

ALTER TABLE log_ship_leaving ENABLE ROW LEVEL SECURITY;
ALTER TABLE log_ship_leaving FORCE ROW LEVEL SECURITY;
-- Only when it was last tried ever changes.
REVOKE UPDATE, TRUNCATE ON log_ship_leaving FROM fathom_app;
GRANT UPDATE (last_try_at) ON log_ship_leaving TO fathom_app;

CREATE POLICY log_ship_leaving_tenant ON log_ship_leaving
    USING (organisation_id = current_setting('app.tenant_id', true)
           OR current_setting('app.log_ship_custody', true) = 'yes')
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
           OR current_setting('app.log_ship_custody', true) = 'yes');

-- B. DRAWN ADDRESSES (finding 3). One row per design: a keyed hash of every IP address anything in
-- it carries, whatever kind of thing that is, rebuilt with the design's index rows. A read with a
-- range's login asks it whether an address is drawn in a design the reader cannot open. A design
-- indexed before this has no row and counts as never indexed, so it is rebuilt. Replaced whole, so
-- the app role inserts and deletes and never updates.
CREATE TABLE IF NOT EXISTS estate_addresses (
    organisation_id text    NOT NULL,
    design_id       text    NOT NULL,
    design_version  bigint  NOT NULL CHECK (design_version >= 1),
    addresses       bytea[] NOT NULL,
    PRIMARY KEY (organisation_id, design_id),
    FOREIGN KEY (design_id, organisation_id) REFERENCES designs (id, organisation_id)
        ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS estate_addresses_idx ON estate_addresses USING gin (addresses);

ALTER TABLE estate_addresses ENABLE ROW LEVEL SECURITY;
ALTER TABLE estate_addresses FORCE  ROW LEVEL SECURITY;
REVOKE UPDATE, TRUNCATE ON estate_addresses FROM fathom_app;

CREATE POLICY estate_addresses_select ON estate_addresses FOR SELECT
    USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY estate_addresses_insert ON estate_addresses FOR INSERT
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY estate_addresses_delete ON estate_addresses FOR DELETE
    USING (organisation_id = current_setting('app.tenant_id', true));
