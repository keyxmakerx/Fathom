-- 0240 -- the organisation's drawn models (d62, ADR-0101, approved on the Sign-offs page
-- 2026-12-11). A box drawn in the face editor can be saved as a model in the organisation's
-- catalogue, so the next box like it is placed with that drawing.
--
-- Not a design field: a model enters no design, undo or change history, and writes no chain
-- entry, as faceplate templates (0076) do not. A box placed from one records only the model's id
-- and version (Chassis.drawn_model and drawn_version, schema 0.43); its drawing is copied into
-- the design as its own ports and marks, so a later version never changes it silently.
--
-- A. DRAWN MODEL VERSIONS. One row per version, insert only: a version is never edited or
--   removed, so a box placed from version 3 can always be shown what version 4 changes. Anyone
--   holding `draw` somewhere in the organisation may save a new model or the next version of
--   one (`src/drawn_models.rs` decides). Sealed under the organisation content key: the name,
--   vendor, kind, size, every face's ports and marks, the citation and the change note. In the
--   clear: ids, version, who and when, the key epoch.
--
-- B. SIGNATURES. A Steward of the organisation who did not draw a version may sign it; until
--   then the catalogue shows it unvouched. One row per signed version, insert only. Its sealed
--   body names the signer, and the associated data binds the version, so a signature cannot be
--   moved to another version or made by writing a row by hand.
--
-- No entry types change, so 0075's list stands.

-- ---------------------------------------------------------------------------
-- A. drawn_models
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS drawn_models (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE CASCADE,
    model_id        text        NOT NULL CHECK (char_length(model_id) = 26),
    version         integer     NOT NULL CHECK (version BETWEEN 1 AND 1000),
    created_by      text        NOT NULL REFERENCES accounts(id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    key_epoch       integer     NOT NULL CHECK (key_epoch >= 1),
    ciphertext      bytea       NOT NULL CHECK (octet_length(ciphertext) BETWEEN 17 AND 262144),
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    PRIMARY KEY (organisation_id, model_id, version)
);

ALTER TABLE drawn_models ENABLE ROW LEVEL SECURITY;
ALTER TABLE drawn_models FORCE ROW LEVEL SECURITY;

REVOKE UPDATE, DELETE ON drawn_models FROM fathom_app;

CREATE POLICY drawn_models_readable ON drawn_models
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY drawn_models_insertable ON drawn_models
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

-- Every version is kept: no role, the owner's included, updates, deletes or truncates one
-- (the same fence 0071 and 0072 put on their tables).
CREATE TRIGGER drawn_models_append_only
    BEFORE UPDATE OR DELETE ON drawn_models
    FOR EACH ROW EXECUTE FUNCTION fathom_authority_is_append_only();
CREATE TRIGGER drawn_models_no_truncate
    BEFORE TRUNCATE ON drawn_models
    FOR EACH STATEMENT EXECUTE FUNCTION fathom_authority_is_append_only();

-- ---------------------------------------------------------------------------
-- B. drawn_model_signatures
-- ---------------------------------------------------------------------------

CREATE TABLE IF NOT EXISTS drawn_model_signatures (
    organisation_id text        NOT NULL,
    model_id        text        NOT NULL,
    version         integer     NOT NULL,
    signed_by       text        NOT NULL REFERENCES accounts(id),
    signed_at       timestamptz NOT NULL DEFAULT now(),
    key_epoch       integer     NOT NULL CHECK (key_epoch >= 1),
    ciphertext      bytea       NOT NULL CHECK (octet_length(ciphertext) BETWEEN 17 AND 4096),
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    PRIMARY KEY (organisation_id, model_id, version),
    FOREIGN KEY (organisation_id, model_id, version)
        REFERENCES drawn_models (organisation_id, model_id, version)
);

ALTER TABLE drawn_model_signatures ENABLE ROW LEVEL SECURITY;
ALTER TABLE drawn_model_signatures FORCE ROW LEVEL SECURITY;

REVOKE UPDATE, DELETE ON drawn_model_signatures FROM fathom_app;

CREATE POLICY drawn_model_signatures_readable ON drawn_model_signatures
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY drawn_model_signatures_insertable ON drawn_model_signatures
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

CREATE TRIGGER drawn_model_signatures_append_only
    BEFORE UPDATE OR DELETE ON drawn_model_signatures
    FOR EACH ROW EXECUTE FUNCTION fathom_authority_is_append_only();
CREATE TRIGGER drawn_model_signatures_no_truncate
    BEFORE TRUNCATE ON drawn_model_signatures
    FOR EACH STATEMENT EXECUTE FUNCTION fathom_authority_is_append_only();
