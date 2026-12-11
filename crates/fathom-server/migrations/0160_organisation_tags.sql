-- 0160 -- organisation-wide tags (sign-off d86, 11 Dec 2026; ADR-0059 amended).
--
-- A. ORGANISATION TAGS. The organisation's own tag list, kept by its Stewards (pick A: anyone
--   with Draw still makes a tag in a design; a Steward adds it to this list). A tag here is
--   the same tag as every design tag whose name folds to the same key; nothing in a design
--   points at a row. Sealed under the organisation content key, as faceplate templates are:
--   the name and its one-line meaning. In the clear: ids, who made it and when, when it last
--   changed, the key epoch. A rename or a new meaning replaces the sealed body; a delete
--   removes the row. The server decides who may write (`src/org_tags.rs`); nothing here
--   names a tag.
--
-- B. ESTATE TAGS. One row per design: every tag the design holds and how many things carry
--   each, sealed under the estate index key (ADR-0079 decision 3), rebuilt with the design's
--   index rows. Steward › Tags reads it to say where each tag is used without opening every
--   design. Replaced whole, so the app role inserts and deletes and never updates.
--
-- Neither table reads an existing one, so no row-level security dance is needed here.

-- ---------------------------------------------------------------------------
-- A. organisation_tags
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS organisation_tags (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE CASCADE,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    created_by      text        NOT NULL REFERENCES accounts(id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    key_epoch       integer     NOT NULL CHECK (key_epoch >= 1),
    ciphertext      bytea       NOT NULL CHECK (octet_length(ciphertext) BETWEEN 17 AND 4096),
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    PRIMARY KEY (organisation_id, id)
);

ALTER TABLE organisation_tags ENABLE ROW LEVEL SECURITY;
ALTER TABLE organisation_tags FORCE ROW LEVEL SECURITY;

REVOKE UPDATE, TRUNCATE ON organisation_tags FROM fathom_app;
GRANT UPDATE (updated_at, key_epoch, ciphertext, nonce) ON organisation_tags TO fathom_app;

CREATE POLICY organisation_tags_readable ON organisation_tags
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY organisation_tags_insertable ON organisation_tags
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY organisation_tags_updatable ON organisation_tags
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY organisation_tags_deletable ON organisation_tags
    FOR DELETE USING (organisation_id = current_setting('app.tenant_id', true));

-- ---------------------------------------------------------------------------
-- B. estate_tags
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS estate_tags (
    organisation_id text    NOT NULL,
    design_id       text    NOT NULL,
    design_version  bigint  NOT NULL CHECK (design_version >= 1),
    sealed          bytea   NOT NULL,
    nonce           bytea   NOT NULL CHECK (octet_length(nonce) = 12),
    PRIMARY KEY (organisation_id, design_id),
    FOREIGN KEY (design_id, organisation_id) REFERENCES designs (id, organisation_id)
        ON DELETE CASCADE
);

ALTER TABLE estate_tags ENABLE ROW LEVEL SECURITY;
ALTER TABLE estate_tags FORCE  ROW LEVEL SECURITY;

REVOKE UPDATE, TRUNCATE ON estate_tags FROM fathom_app;

CREATE POLICY estate_tags_select ON estate_tags FOR SELECT
    USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY estate_tags_insert ON estate_tags FOR INSERT
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY estate_tags_delete ON estate_tags FOR DELETE
    USING (organisation_id = current_setting('app.tenant_id', true));
