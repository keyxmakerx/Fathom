-- 0320 -- Purchases: the purchases key, suppliers, purchases, lines and prices (ADR-0111
-- decisions 1, 3 and 9.4).
--
-- A purchase belongs to the organisation, not to a design. Everything a person typed is in a
-- sealed body under the organisation's purchases key; the plain columns are ids, which record
-- belongs to which, versions, who and when, and keyed hashes (decision 1.4).
--
-- Every primary key, unique index and foreign key includes the organisation: they ignore
-- row-level security (9.4). Who-columns have no foreign key for the same reason: `accounts` has
-- no organisation to include. No role gets DELETE.

-- ---------------------------------------------------------------------------
-- A. The purchases key, one per organisation, wrapped under the tenant key (1.6).
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS purchase_keys (
    organisation_id  text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    key_epoch        int         NOT NULL CHECK (key_epoch >= 1),
    key_id           text        NOT NULL CHECK (key_id ~ '^[0-9a-f]{16}$'),
    wrapped_key      bytea       NOT NULL,
    wrap_nonce       bytea       NOT NULL CHECK (octet_length(wrap_nonce) = 12),
    tenant_key_epoch int         NOT NULL CHECK (tenant_key_epoch >= 1),
    wrap_version     int         NOT NULL CHECK (wrap_version >= 1),
    aead_alg_id      smallint    NOT NULL CHECK (aead_alg_id >= 1),
    status           text        NOT NULL DEFAULT 'active'
                                 CHECK (status IN ('active', 'retired', 'compromised')),
    -- A detector, never the nonce source, as on the other key tables.
    writes_under_key bigint      NOT NULL DEFAULT 0 CHECK (writes_under_key >= 0),
    created_at       timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organisation_id, key_epoch),
    FOREIGN KEY (organisation_id, tenant_key_epoch)
        REFERENCES tenant_keys (organisation_id, key_epoch)
);
CREATE UNIQUE INDEX IF NOT EXISTS purchase_keys_one_active_idx
    ON purchase_keys (organisation_id) WHERE status = 'active';

-- ---------------------------------------------------------------------------
-- B. Suppliers.
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS purchase_suppliers (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    -- Keyed hash of the name in one form (1.5); NULL when it holds no letter or digit.
    name_hash       bytea       CHECK (octet_length(name_hash) = 32),
    version         bigint      NOT NULL DEFAULT 1 CHECK (version >= 1),
    revision        bigint      NOT NULL DEFAULT 1 CHECK (revision >= 1),
    created_by      text        NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_by      text        NOT NULL,
    updated_at      timestamptz NOT NULL DEFAULT now(),
    key_epoch       int         NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext      bytea       NOT NULL,
    PRIMARY KEY (organisation_id, id),
    FOREIGN KEY (organisation_id, key_epoch)
        REFERENCES purchase_keys (organisation_id, key_epoch)
);
CREATE UNIQUE INDEX IF NOT EXISTS purchase_suppliers_name_idx
    ON purchase_suppliers (organisation_id, name_hash) WHERE name_hash IS NOT NULL;

-- ---------------------------------------------------------------------------
-- C. Purchases. Two versions: `version` moves with what every level sees, `price_version` with
--    the price side only (3.3).
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS purchases (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    -- NULL only for a purchase started from a slip, before it is joined to a supplier (1.2).
    supplier_id     text,
    po_hash         bytea       CHECK (octet_length(po_hash) = 32),
    version         bigint      NOT NULL DEFAULT 1 CHECK (version >= 1),
    revision        bigint      NOT NULL DEFAULT 1 CHECK (revision >= 1),
    price_version   bigint      NOT NULL DEFAULT 0 CHECK (price_version >= 0),
    price_by        text,
    price_at        timestamptz,
    closed_by       text,
    closed_at       timestamptz,
    voided_by       text,
    voided_at       timestamptz,
    created_by      text        NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_by      text        NOT NULL,
    updated_at      timestamptz NOT NULL DEFAULT now(),
    key_epoch       int         NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext      bytea       NOT NULL,
    PRIMARY KEY (organisation_id, id),
    FOREIGN KEY (organisation_id, supplier_id)
        REFERENCES purchase_suppliers (organisation_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, key_epoch)
        REFERENCES purchase_keys (organisation_id, key_epoch),
    CHECK ((closed_by IS NULL) = (closed_at IS NULL)),
    CHECK ((voided_by IS NULL) = (voided_at IS NULL)),
    CHECK ((price_by IS NULL) = (price_at IS NULL))
);
-- One PO number to a supplier among purchases that are not voided.
CREATE UNIQUE INDEX IF NOT EXISTS purchases_po_idx
    ON purchases (organisation_id, supplier_id, po_hash)
    WHERE po_hash IS NOT NULL AND voided_at IS NULL;
CREATE INDEX IF NOT EXISTS purchases_listed_idx
    ON purchases (organisation_id, created_at DESC, id DESC);

-- ---------------------------------------------------------------------------
-- D. Lines, and prices apart from them (3.1).
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS purchase_lines (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    purchase_id     text        NOT NULL,
    revision        bigint      NOT NULL DEFAULT 1 CHECK (revision >= 1),
    created_by      text        NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_by      text        NOT NULL,
    updated_at      timestamptz NOT NULL DEFAULT now(),
    key_epoch       int         NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext      bytea       NOT NULL,
    PRIMARY KEY (organisation_id, id),
    UNIQUE (organisation_id, purchase_id, id),
    FOREIGN KEY (organisation_id, purchase_id)
        REFERENCES purchases (organisation_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, key_epoch)
        REFERENCES purchase_keys (organisation_id, key_epoch)
);

-- Append only: the newest revision is the line's price, the older ones its history.
CREATE TABLE IF NOT EXISTS purchase_prices (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    purchase_id     text        NOT NULL,
    line_id         text        NOT NULL,
    revision        bigint      NOT NULL CHECK (revision >= 1),
    created_by      text        NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    key_epoch       int         NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext      bytea       NOT NULL,
    PRIMARY KEY (organisation_id, line_id, revision),
    FOREIGN KEY (organisation_id, purchase_id, line_id)
        REFERENCES purchase_lines (organisation_id, purchase_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, key_epoch)
        REFERENCES purchase_keys (organisation_id, key_epoch)
);

-- ---------------------------------------------------------------------------
-- E. Row-level security by organisation, forced; only the statements the app needs (9.4).
-- ---------------------------------------------------------------------------
ALTER TABLE purchase_keys      ENABLE ROW LEVEL SECURITY;
ALTER TABLE purchase_keys      FORCE  ROW LEVEL SECURITY;
ALTER TABLE purchase_suppliers ENABLE ROW LEVEL SECURITY;
ALTER TABLE purchase_suppliers FORCE  ROW LEVEL SECURITY;
ALTER TABLE purchases          ENABLE ROW LEVEL SECURITY;
ALTER TABLE purchases          FORCE  ROW LEVEL SECURITY;
ALTER TABLE purchase_lines     ENABLE ROW LEVEL SECURITY;
ALTER TABLE purchase_lines     FORCE  ROW LEVEL SECURITY;
ALTER TABLE purchase_prices    ENABLE ROW LEVEL SECURITY;
ALTER TABLE purchase_prices    FORCE  ROW LEVEL SECURITY;

CREATE POLICY purchase_keys_readable ON purchase_keys
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_keys_insertable ON purchase_keys
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_keys_updatable ON purchase_keys
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

CREATE POLICY purchase_suppliers_readable ON purchase_suppliers
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_suppliers_insertable ON purchase_suppliers
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_suppliers_updatable ON purchase_suppliers
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

CREATE POLICY purchases_readable ON purchases
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchases_insertable ON purchases
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchases_updatable ON purchases
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

CREATE POLICY purchase_lines_readable ON purchase_lines
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_lines_insertable ON purchase_lines
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_lines_updatable ON purchase_lines
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

CREATE POLICY purchase_prices_readable ON purchase_prices
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_prices_insertable ON purchase_prices
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

-- 0006 grants every new table SELECT, INSERT, UPDATE and DELETE.
REVOKE UPDATE, DELETE ON purchase_keys, purchase_suppliers, purchases, purchase_lines,
    purchase_prices FROM fathom_app;
GRANT UPDATE (writes_under_key) ON purchase_keys TO fathom_app;
GRANT UPDATE (name_hash, version, revision, updated_by, updated_at, key_epoch, nonce, ciphertext)
    ON purchase_suppliers TO fathom_app;
GRANT UPDATE (supplier_id, po_hash, version, revision, price_version, price_by, price_at,
              closed_by, closed_at, voided_by, voided_at, updated_by, updated_at, key_epoch,
              nonce, ciphertext)
    ON purchases TO fathom_app;
GRANT UPDATE (revision, updated_by, updated_at, key_epoch, nonce, ciphertext)
    ON purchase_lines TO fathom_app;
