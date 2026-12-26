-- 0322 -- Purchases: files (ADR-0111 decision 4).
--
-- A file's bytes and its name are sealed under the purchases key, each bound to the
-- organisation, purchase, file id, kind, revision and key epoch, so a row moved to another
-- purchase, or relabelled, does not open. The database reads a file's kind and size (1.4).
-- Every key includes the organisation (9.4). No role gets DELETE.

CREATE TABLE IF NOT EXISTS purchase_files (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    purchase_id     text        NOT NULL,
    kind            text        NOT NULL CHECK (kind IN ('order', 'slip', 'slip_priced')),
    -- `first_kind` and `without_edit` never change after the insert. `first_kind`: the kind it was added as, which the
    -- server numbers its names by, so no other kind moves a receiver's numbers.
    -- `without_edit`: added by someone without Edit, which is what the day's allowance counts.
    first_kind      text        NOT NULL CHECK (first_kind IN ('order', 'slip', 'slip_priced')),
    -- Moved to `slip` and given a slip's name by the server, so it counts in that series.
    named_as_slip   boolean     NOT NULL DEFAULT false,
    without_edit    boolean     NOT NULL,
    size_bytes      bigint      NOT NULL CHECK (size_bytes >= 0),
    revision        bigint      NOT NULL DEFAULT 1 CHECK (revision >= 1),
    added_by        text        NOT NULL,
    added_at        timestamptz NOT NULL DEFAULT clock_timestamp(),
    updated_by      text        NOT NULL,
    updated_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
    -- Delete for good: the bytes are emptied; who and when stay.
    deleted_by      text,
    deleted_at      timestamptz,
    key_epoch       int         NOT NULL,
    name_nonce      bytea       NOT NULL CHECK (octet_length(name_nonce) = 12),
    name_ciphertext bytea       NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    ciphertext      bytea       NOT NULL,
    PRIMARY KEY (organisation_id, id),
    FOREIGN KEY (organisation_id, purchase_id)
        REFERENCES purchases (organisation_id, id) ON DELETE RESTRICT,
    FOREIGN KEY (organisation_id, key_epoch)
        REFERENCES purchase_keys (organisation_id, key_epoch),
    CHECK ((deleted_by IS NULL) = (deleted_at IS NULL)),
    CHECK (deleted_at IS NULL OR octet_length(ciphertext) = 0)
);
CREATE INDEX IF NOT EXISTS purchase_files_purchase_idx
    ON purchase_files (organisation_id, purchase_id, kind);
CREATE INDEX IF NOT EXISTS purchase_files_kept_idx
    ON purchase_files (organisation_id, kind) WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS purchase_files_day_idx
    ON purchase_files (organisation_id, added_by, added_at) WHERE without_edit;

ALTER TABLE purchase_files ENABLE ROW LEVEL SECURITY;
ALTER TABLE purchase_files FORCE  ROW LEVEL SECURITY;
CREATE POLICY purchase_files_readable ON purchase_files
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_files_insertable ON purchase_files
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_files_updatable ON purchase_files
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

REVOKE UPDATE, DELETE ON purchase_files FROM fathom_app;
GRANT UPDATE (kind, named_as_slip, revision, updated_by, updated_at, deleted_by, deleted_at, key_epoch,
              name_nonce, name_ciphertext, nonce, ciphertext)
    ON purchase_files TO fathom_app;
