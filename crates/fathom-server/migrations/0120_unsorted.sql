-- 0120 -- Receive and Unsorted: scan now, sort later (ADR-0094 decisions 10, 11 and 13; plan VER-5).
--
-- Numbered 0120 because 0079 to 0119 may belong to branches in flight (the feature-complete
-- threads were given 0120 to 0124 for Verify). Shaped like the count store (0082) and for the same
-- reasons: an Unsorted entry is something a person met that the design does not hold yet, not a
-- network fact, so it is NOT a graph node. Turning it into a device or a spare is an ordinary edit
-- the sorter makes in the client; this store only records that it happened, and into which node.
--
-- `unsorted_entries` is one thing taken in. It comes from Receive on a phone (`count_id` and
-- `scan_id` NULL) or from a Verify count's "Not in Fathom" scan, moved here when the count is
-- accepted (both set, and a scan moves once). `place` is where it was, if the person chose one:
-- a room, rack, store or site node id, never typed words.
--
-- What was read and the note a person typed are ONE JSON blob, sealed under the organisation
-- content key (tenant, id, the row's fixed plain columns and the epoch are in the associated
-- data). `unsorted_photos` holds up to two pictures per entry, each sealed the same way and bound
-- to its entry and slot. A photo of a box label can show serials, so it is held as a serial is
-- (decision 11). `bytes` is the size of the picture, kept so the per-design ceiling can be counted
-- without opening anything; it is 0 once the picture has been emptied.
--
-- Nothing is deleted: the app role has no DELETE. Sorting empties the photos (they have been
-- copied into the design's own sealed files by then); discarding empties the photos and re-seals
-- the body as empty, so what was read is not kept, as a dismissed count is. Who added an entry or
-- a photo is the session's account on INSERT; whoever sorted or discarded it is the session's
-- account on UPDATE (the `account_keys` pattern, 0011, as 0036 and 0082 do).

CREATE TABLE IF NOT EXISTS unsorted_entries (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    design_id       text        NOT NULL,
    added_by        text        NOT NULL REFERENCES accounts(id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    place           text        CHECK (place ~ '^(room|rack|store|premises):[0-9A-HJKMNP-TV-Z]{26}$'),
    count_id        text,
    scan_id         text,
    state           text        NOT NULL DEFAULT 'waiting'
                    CHECK (state IN ('waiting', 'sorted', 'discarded')),
    -- The node it was turned into, as the client writes it; set exactly when sorted.
    became          text        CHECK (became ~ '^[a-z][a-z0-9-]*:[0-9A-HJKMNP-TV-Z]{26}$'),
    decided_by      text        REFERENCES accounts(id),
    decided_at      timestamptz,
    version         bigint      NOT NULL DEFAULT 1 CHECK (version >= 1),
    photos          smallint    NOT NULL DEFAULT 0 CHECK (photos BETWEEN 0 AND 2),
    ciphertext      bytea       NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    key_epoch       integer     NOT NULL CHECK (key_epoch >= 1),
    PRIMARY KEY (organisation_id, id),
    FOREIGN KEY (design_id, organisation_id) REFERENCES designs (id, organisation_id)
        ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, count_id) REFERENCES verify_counts (organisation_id, id)
        ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, scan_id) REFERENCES verify_scans (organisation_id, id)
        ON DELETE RESTRICT,
    UNIQUE (organisation_id, scan_id),
    CHECK ((count_id IS NULL) = (scan_id IS NULL)),
    CHECK ((state = 'waiting') = (decided_by IS NULL AND decided_at IS NULL)),
    CHECK ((state = 'sorted') = (became IS NOT NULL))
);

CREATE INDEX IF NOT EXISTS unsorted_entries_design_idx
    ON unsorted_entries (organisation_id, design_id, state, created_at);

ALTER TABLE unsorted_entries ENABLE ROW LEVEL SECURITY;
ALTER TABLE unsorted_entries FORCE ROW LEVEL SECURITY;

REVOKE DELETE, UPDATE ON unsorted_entries FROM fathom_app;
GRANT UPDATE (state, became, decided_by, decided_at, version, photos, ciphertext, nonce, key_epoch)
    ON unsorted_entries TO fathom_app;

CREATE POLICY unsorted_entries_readable ON unsorted_entries
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY unsorted_entries_insertable ON unsorted_entries
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                       AND added_by = current_setting('app.account_id', true)
                       AND state = 'waiting');
CREATE POLICY unsorted_entries_updatable ON unsorted_entries
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                    AND (decided_by IS NULL
                         OR decided_by = current_setting('app.account_id', true)));

CREATE TABLE IF NOT EXISTS unsorted_photos (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    entry_id        text        NOT NULL,
    slot            smallint    NOT NULL CHECK (slot IN (1, 2)),
    added_by        text        NOT NULL REFERENCES accounts(id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    bytes           integer     NOT NULL CHECK (bytes >= 0),
    ciphertext      bytea       NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    key_epoch       integer     NOT NULL CHECK (key_epoch >= 1),
    PRIMARY KEY (organisation_id, entry_id, slot),
    FOREIGN KEY (organisation_id, entry_id) REFERENCES unsorted_entries (organisation_id, id)
        ON DELETE RESTRICT
);

ALTER TABLE unsorted_photos ENABLE ROW LEVEL SECURITY;
ALTER TABLE unsorted_photos FORCE ROW LEVEL SECURITY;

REVOKE DELETE, UPDATE ON unsorted_photos FROM fathom_app;
GRANT UPDATE (bytes, ciphertext, nonce, key_epoch) ON unsorted_photos TO fathom_app;

CREATE POLICY unsorted_photos_readable ON unsorted_photos
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY unsorted_photos_insertable ON unsorted_photos
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                       AND added_by = current_setting('app.account_id', true));
CREATE POLICY unsorted_photos_updatable ON unsorted_photos
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
