-- 0321 -- Purchases: packing slips, the units that arrived, and every node id given out
-- (ADR-0111 decisions 1, 7.1, 8 and 9.4).
--
-- A slip's number, its back-order counts and a unit's serial are in sealed bodies under the
-- purchases key; the plain columns are ids, which record belongs to which, who and when, and
-- keyed hashes (decision 1.4). Every key and unique index includes the organisation (9.4).
-- No role gets DELETE.

-- ---------------------------------------------------------------------------
-- A. A purchase started from a slip has no supplier until someone with Edit joins it (1.2). Until
--    then the keyed hash of the name as typed stands for the supplier's (1.5); the name itself
--    is in the sealed header.
-- ---------------------------------------------------------------------------
ALTER TABLE purchases ADD COLUMN IF NOT EXISTS typed_name_hash bytea
    CHECK (octet_length(typed_name_hash) = 32);
ALTER TABLE purchases DROP CONSTRAINT IF EXISTS purchases_has_one_supplier_name;
ALTER TABLE purchases ADD CONSTRAINT purchases_has_one_supplier_name
    CHECK ((supplier_id IS NULL) = (typed_name_hash IS NOT NULL));
GRANT UPDATE (typed_name_hash) ON purchases TO fathom_app;
-- The waiting caps count these (1.2).
CREATE INDEX IF NOT EXISTS purchases_waiting_idx
    ON purchases (organisation_id, created_by) WHERE supplier_id IS NULL;
-- Whether a slip started the purchase. Set at the INSERT and never changed: the day's cap counts
-- these although a supplier has been joined since (1.2).
ALTER TABLE purchases ADD COLUMN IF NOT EXISTS from_slip boolean NOT NULL DEFAULT false;
CREATE INDEX IF NOT EXISTS purchases_from_slip_idx
    ON purchases (organisation_id, created_by, created_at) WHERE from_slip;

-- ---------------------------------------------------------------------------
-- B. Slips.
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS purchase_slips (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    purchase_id     text        NOT NULL,
    -- The id the phone made for this receive, and a keyed digest of what it sent (8.1).
    receive_id      text        NOT NULL CHECK (char_length(receive_id) = 26),
    receive_digest  bytea       NOT NULL CHECK (octet_length(receive_digest) = 32),
    -- Keyed hash of the slip number in one form; NULL when it holds no letter or digit (1.5).
    number_hash     bytea       CHECK (octet_length(number_hash) = 32),
    revision        bigint      NOT NULL DEFAULT 1 CHECK (revision >= 1),
    created_by      text        NOT NULL,
    -- The clock, not the transaction's start: slips are listed newest first in the order they
    -- were saved (8.3).
    created_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
    updated_by      text        NOT NULL,
    updated_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
    voided_by       text,
    voided_at       timestamptz,
    key_epoch       int         NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext      bytea       NOT NULL,
    PRIMARY KEY (organisation_id, id),
    UNIQUE (organisation_id, purchase_id, id),
    UNIQUE (organisation_id, receive_id),
    FOREIGN KEY (organisation_id, purchase_id)
        REFERENCES purchases (organisation_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, key_epoch)
        REFERENCES purchase_keys (organisation_id, key_epoch),
    CHECK ((voided_by IS NULL) = (voided_at IS NULL))
);
CREATE INDEX IF NOT EXISTS purchase_slips_number_idx
    ON purchase_slips (organisation_id, number_hash) WHERE number_hash IS NOT NULL;
CREATE INDEX IF NOT EXISTS purchase_slips_newest_idx
    ON purchase_slips (organisation_id, created_at DESC, id DESC);

-- ---------------------------------------------------------------------------
-- C. Received units, one row each. A unit a correction took away keeps its row (removed_at).
--
--    What part 3 (placing, ADR-0111 7) writes is here already: the home, the Unsorted entry the
--    unit is offered to, and the running claim. Nothing sets them yet; voiding reads and ends
--    them.
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS purchase_units (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    purchase_id     text        NOT NULL,
    slip_id         text        NOT NULL,
    line_id         text        NOT NULL,
    position        int         NOT NULL CHECK (position >= 0),
    revision        bigint      NOT NULL DEFAULT 1 CHECK (revision >= 1),
    created_by      text        NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
    updated_by      text        NOT NULL,
    updated_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
    removed_by      text,
    removed_at      timestamptz,
    -- The node id the unit lives at (7.1): one of those given out for this unit.
    home_node       text,
    offer_entry_id  text,
    claim_node      text,
    claim_by        text,
    claim_until     timestamptz,
    key_epoch       int         NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext      bytea       NOT NULL,
    PRIMARY KEY (organisation_id, id),
    FOREIGN KEY (organisation_id, purchase_id, slip_id)
        REFERENCES purchase_slips (organisation_id, purchase_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, purchase_id, line_id)
        REFERENCES purchase_lines (organisation_id, purchase_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, offer_entry_id)
        REFERENCES unsorted_entries (organisation_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, key_epoch)
        REFERENCES purchase_keys (organisation_id, key_epoch),
    CHECK ((removed_by IS NULL) = (removed_at IS NULL)),
    CHECK ((claim_node IS NULL) = (claim_by IS NULL)),
    CHECK ((claim_node IS NULL) = (claim_until IS NULL)),
    CHECK (removed_at IS NULL
           OR (home_node IS NULL AND offer_entry_id IS NULL AND claim_node IS NULL))
);
CREATE INDEX IF NOT EXISTS purchase_units_slip_idx
    ON purchase_units (organisation_id, purchase_id, slip_id);
-- The day's cap on the rows one person makes counts these (1.7).
CREATE INDEX IF NOT EXISTS purchase_units_made_idx
    ON purchase_units (organisation_id, created_by, created_at);
-- An entry holds one unit's offer.
CREATE UNIQUE INDEX IF NOT EXISTS purchase_units_offer_idx
    ON purchase_units (organisation_id, offer_entry_id) WHERE offer_entry_id IS NOT NULL;

-- ---------------------------------------------------------------------------
-- D. Every node id Purchases ever gave out (7.1). Only added to: never updated or deleted, so an
--    id that has had its turn is still known. The server makes the id.
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS purchase_node_ids (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    node_id         text        NOT NULL
                    CHECK (node_id ~ '^[a-z][a-z0-9-]*:[0-9A-HJKMNP-TV-Z]{26}$'),
    design_id       text        NOT NULL,
    unit_id         text        NOT NULL,
    claimed_by      text        NOT NULL,
    claimed_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (organisation_id, node_id),
    UNIQUE (organisation_id, unit_id, node_id),
    FOREIGN KEY (design_id, organisation_id) REFERENCES designs (id, organisation_id)
        ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, unit_id)
        REFERENCES purchase_units (organisation_id, id) ON DELETE RESTRICT
);
-- One person's claims in a day are counted.
CREATE INDEX IF NOT EXISTS purchase_node_ids_day_idx
    ON purchase_node_ids (organisation_id, claimed_by, claimed_at);
CREATE TRIGGER purchase_node_ids_append_only
    BEFORE UPDATE OR DELETE ON purchase_node_ids
    FOR EACH ROW EXECUTE FUNCTION fathom_authority_is_append_only();
CREATE TRIGGER purchase_node_ids_no_truncate
    BEFORE TRUNCATE ON purchase_node_ids
    FOR EACH STATEMENT EXECUTE FUNCTION fathom_authority_is_append_only();

-- A home or a claim is one of the ids given out for that unit.
ALTER TABLE purchase_units DROP CONSTRAINT IF EXISTS purchase_units_home_was_given_out;
ALTER TABLE purchase_units ADD CONSTRAINT purchase_units_home_was_given_out
    FOREIGN KEY (organisation_id, id, home_node)
    REFERENCES purchase_node_ids (organisation_id, unit_id, node_id) ON DELETE RESTRICT;
ALTER TABLE purchase_units DROP CONSTRAINT IF EXISTS purchase_units_claim_was_given_out;
ALTER TABLE purchase_units ADD CONSTRAINT purchase_units_claim_was_given_out
    FOREIGN KEY (organisation_id, id, claim_node)
    REFERENCES purchase_node_ids (organisation_id, unit_id, node_id) ON DELETE RESTRICT;

-- The reason a unit was put back to waiting (7.4): sealed under the purchases key, one row each
-- time. The chain holds ids and a keyed digest of the reason.
CREATE TABLE IF NOT EXISTS purchase_put_backs (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    unit_id         text        NOT NULL,
    node_id         text        NOT NULL,
    done_by         text        NOT NULL,
    done_at         timestamptz NOT NULL DEFAULT clock_timestamp(),
    key_epoch       int         NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext      bytea       NOT NULL,
    PRIMARY KEY (organisation_id, id),
    FOREIGN KEY (organisation_id, unit_id, node_id)
        REFERENCES purchase_node_ids (organisation_id, unit_id, node_id) ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, key_epoch)
        REFERENCES purchase_keys (organisation_id, key_epoch)
);

-- ---------------------------------------------------------------------------
-- E. The mark on an Unsorted entry made from a unit (7.5). It outlives the offer, so a stale
--    entry is still known for what it is. Set only at INSERT: the app has no UPDATE on it.
--    Part 3 writes it, and keeps such entries out of the older sorting route.
-- ---------------------------------------------------------------------------
ALTER TABLE unsorted_entries ADD COLUMN IF NOT EXISTS purchase_unit text;
ALTER TABLE unsorted_entries DROP CONSTRAINT IF EXISTS unsorted_entries_purchase_unit;
ALTER TABLE unsorted_entries ADD CONSTRAINT unsorted_entries_purchase_unit
    FOREIGN KEY (organisation_id, purchase_unit)
    REFERENCES purchase_units (organisation_id, id) ON DELETE RESTRICT;

-- ---------------------------------------------------------------------------
-- F. Row-level security by organisation, forced; only the statements the app needs (9.4).
-- ---------------------------------------------------------------------------
ALTER TABLE purchase_slips    ENABLE ROW LEVEL SECURITY;
ALTER TABLE purchase_slips    FORCE  ROW LEVEL SECURITY;
ALTER TABLE purchase_units    ENABLE ROW LEVEL SECURITY;
ALTER TABLE purchase_units    FORCE  ROW LEVEL SECURITY;
ALTER TABLE purchase_node_ids ENABLE ROW LEVEL SECURITY;
ALTER TABLE purchase_node_ids FORCE  ROW LEVEL SECURITY;
ALTER TABLE purchase_put_backs ENABLE ROW LEVEL SECURITY;
ALTER TABLE purchase_put_backs FORCE  ROW LEVEL SECURITY;

CREATE POLICY purchase_slips_readable ON purchase_slips
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_slips_insertable ON purchase_slips
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_slips_updatable ON purchase_slips
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

CREATE POLICY purchase_units_readable ON purchase_units
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_units_insertable ON purchase_units
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_units_updatable ON purchase_units
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

CREATE POLICY purchase_node_ids_readable ON purchase_node_ids
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_node_ids_insertable ON purchase_node_ids
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

CREATE POLICY purchase_put_backs_readable ON purchase_put_backs
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_put_backs_insertable ON purchase_put_backs
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

REVOKE UPDATE, DELETE ON purchase_slips, purchase_units, purchase_node_ids, purchase_put_backs
    FROM fathom_app;
GRANT UPDATE (number_hash, revision, updated_by, updated_at, voided_by, voided_at, key_epoch,
              nonce, ciphertext)
    ON purchase_slips TO fathom_app;
GRANT UPDATE (line_id, position, revision, updated_by, updated_at, removed_by, removed_at, home_node,
              offer_entry_id, claim_node, claim_by, claim_until, key_epoch, nonce, ciphertext)
    ON purchase_units TO fathom_app;
