-- 0171 -- every version of an engine kept, so a design can go on reading with the one it was
-- drawn against (ADR-0044 Rule 4, second half: "a design records the engine versions it was drawn
-- against"). Numbered from the range 0170 to 0179 this work was given.
--
--   engine_versions   one row per (engine, version) this server has installed: the pack exactly
--                     as it arrived. `engines` (0170) still holds the version in use; this is
--                     what a pinned design may still be read with.
--
-- **No seal of its own, and none is needed.** A version's bytes are served only when their
-- SHA-256 is the one `engines.version_digests` names for that version, and that column is under
-- the `engines` row's seal. Changing a row here makes it unservable, never different.
--
-- **Nothing here is secret**, as for `engines`: a pack is the dictionary the browser's gate loads.
-- Every signed-in person reads it; only the operator plane (an install, by an operator or by the
-- image on start) writes it. The app role neither updates nor deletes: a version kept is kept, so
-- a design pinned to it never loses it, and Remove takes an engine out of service without taking
-- its history.

CREATE TABLE IF NOT EXISTS engine_versions (
    engine_id      text        NOT NULL REFERENCES engines(engine_id) ON DELETE RESTRICT,
    version        integer     NOT NULL CHECK (version >= 1),
    bundle         bytea       NOT NULL CHECK (octet_length(bundle) BETWEEN 16 AND 1048576),
    bundle_sha256  bytea       NOT NULL CHECK (octet_length(bundle_sha256) = 32),
    kept_at        timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (engine_id, version)
);

ALTER TABLE engine_versions ENABLE ROW LEVEL SECURITY;
ALTER TABLE engine_versions FORCE  ROW LEVEL SECURITY;

CREATE POLICY engine_versions_readable ON engine_versions FOR SELECT USING (true);
CREATE POLICY engine_versions_insertable ON engine_versions
    FOR INSERT WITH CHECK (current_setting('app.operator_custody', true) = 'yes');
REVOKE UPDATE, DELETE ON engine_versions FROM fathom_app;

-- The version each engine has in use now, kept from the start. The migration role owns the
-- table, so it writes past row security only while FORCE is off, as 0170 does for chain_entries.
ALTER TABLE engine_versions NO FORCE ROW LEVEL SECURITY;
INSERT INTO engine_versions (engine_id, version, bundle, bundle_sha256)
    SELECT engine_id, version, bundle, bundle_sha256 FROM engines WHERE bundle IS NOT NULL
    ON CONFLICT (engine_id, version) DO NOTHING;
ALTER TABLE engine_versions FORCE ROW LEVEL SECURITY;
