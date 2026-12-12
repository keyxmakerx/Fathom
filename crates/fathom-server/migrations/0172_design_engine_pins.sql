-- 0172 -- the engine version each design reads with (ADR-0044 Rule 4, second half; the shape the
-- director accepted on 2026-12-12). Numbered from the range 0170 to 0179 this work was given.
--
--   design_engine_pins   one row per (design, engine): the version a paste into that design is
--                        read with. Set at the design's first reading that uses the engine, by
--                        whoever pasted; moved only by a Steward choosing another kept version,
--                        or by the server when a newer version destroys a secret the pinned one
--                        does not (a pin never holds back redaction: `engines::served`).
--
-- **What a pin can and cannot change.** A pasted config is read and redacted with ONE dictionary
-- (`fathom_ingest::ingest`: the gate and the binder read the same match), so the pinned version
-- is the gate as well. That is safe because a pinned version is served only while it keeps every
-- secret any version of its engine has named (`engines.secret_floor`, under that row's seal) and
-- every secret the image ships. A pin row changed behind the server's back can therefore only pick
-- another kept version that passes the same check, never a weaker gate, so it carries no seal;
-- every change to one is on the organisation's chain (`design_engine_pinned`).
--
-- Each organisation reads and writes only its own pins. The operator plane may read them, to
-- count how many designs read with each kept version (Admin > Engines shows only the counts).
-- Designs are never deleted, so RESTRICT, as 0082 does.
--
-- ENTRY TYPES, organisation chain: `design_engine_pinned` (set at a first reading, followed when a
-- newer version destroys more, or chosen by a Steward). Added to the chain's type list by 0300,
-- which runs after 0190's union; a list here would be dropped by it on a new server.

CREATE TABLE IF NOT EXISTS design_engine_pins (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    design_id       text        NOT NULL,
    engine_id       text        NOT NULL REFERENCES engines(engine_id) ON DELETE RESTRICT,
    version         integer     NOT NULL,
    pinned_by       text        NOT NULL REFERENCES accounts(id),
    pinned_at       timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organisation_id, design_id, engine_id),
    FOREIGN KEY (design_id, organisation_id) REFERENCES designs (id, organisation_id)
        ON DELETE RESTRICT,
    FOREIGN KEY (engine_id, version) REFERENCES engine_versions (engine_id, version)
        ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS design_engine_pins_version_idx
    ON design_engine_pins (engine_id, version);

ALTER TABLE design_engine_pins ENABLE ROW LEVEL SECURITY;
ALTER TABLE design_engine_pins FORCE  ROW LEVEL SECURITY;

REVOKE DELETE ON design_engine_pins FROM fathom_app;
REVOKE UPDATE ON design_engine_pins FROM fathom_app;
GRANT UPDATE (version, pinned_by, pinned_at) ON design_engine_pins TO fathom_app;

CREATE POLICY design_engine_pins_readable ON design_engine_pins
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true)
                      OR current_setting('app.operator_custody', true) = 'yes');
CREATE POLICY design_engine_pins_insertable ON design_engine_pins
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                           AND pinned_by = current_setting('app.account_id', true));
CREATE POLICY design_engine_pins_updatable ON design_engine_pins
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                        AND pinned_by = current_setting('app.account_id', true));
