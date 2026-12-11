-- 0105 -- Inventory views shared with the organisation (INV-1, plan decision Q4, card r164).
--
-- A saved view is a kind, a filter line and its sorts. Until now one was kept only in one
-- browser's localStorage ("Mine"). This keeps the ones a person chose to share with everyone in
-- the organisation, shaped exactly like 0076's faceplate templates:
--
-- * Not a design field: a view never enters a design, its undo or its change history, and
--   writes no chain entry.
-- * The name, the kind, the filter line and the sorts are one blob sealed under the organisation
--   content key. A filter line can carry names from a design (`rack:LON1-A02`), which is why the
--   kind and line are sealed too. In the clear: ids, who and when, the key epoch.
-- * Anyone holding `draw` somewhere in the organisation may share one; its maker (while they
--   still draw) or a Steward may rename or remove it (`src/shared_views.rs` decides). A rename
--   is a new row that replaces the old one in one transaction, so the app role never updates.
--   A removed view is deleted: it is a starting point, not a record.
-- * `design_id` is room for a view shared with one design rather than the whole organisation
--   (sign-off d48's "yours, share to the design"). NULL means the organisation. Nothing writes it
--   yet, and today's list reads only NULL rows, so a design's view never leaks organisation-wide
--   through older code once something does.
--
-- No entry types change.

CREATE TABLE IF NOT EXISTS shared_views (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE CASCADE,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    created_by      text        NOT NULL REFERENCES accounts(id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    key_epoch       integer     NOT NULL CHECK (key_epoch >= 1),
    ciphertext      bytea       NOT NULL CHECK (octet_length(ciphertext) BETWEEN 17 AND 16384),
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    design_id       text,
    PRIMARY KEY (organisation_id, id),
    FOREIGN KEY (design_id, organisation_id)
        REFERENCES designs (id, organisation_id) ON DELETE CASCADE
);

ALTER TABLE shared_views ENABLE ROW LEVEL SECURITY;
ALTER TABLE shared_views FORCE ROW LEVEL SECURITY;

REVOKE UPDATE ON shared_views FROM fathom_app;

CREATE POLICY shared_views_readable ON shared_views
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY shared_views_insertable ON shared_views
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY shared_views_deletable ON shared_views
    FOR DELETE USING (organisation_id = current_setting('app.tenant_id', true));
