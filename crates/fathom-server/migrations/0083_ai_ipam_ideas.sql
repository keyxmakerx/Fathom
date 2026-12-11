-- 0083 -- An AI's ideas for the IP plan (MOD-3, the writing half; sign-off r-model-gaps-build,
-- pick A, approved 2026-12-11).
--
-- Numbered 0083 because 0079 to 0081 belong to PRs still open and 0082 is Verify's.
--
-- Shaped like `ai_recommendations` (0046), which is per design; the IP plan is per organisation,
-- so this sits beside it. What the AI sent (the record's fields and why) is ONE JSON blob sealed
-- under the organisation content key, bound to tenant, id, key, owner, kind and epoch. The plain
-- columns are the ones the server decides on: which connection, whose, which kind of record, in
-- which folder (so a person sees only ideas in a folder they may read), what state, and the record
-- an accepted idea made. A dismissal re-seals the body as empty, so what the AI wrote is not kept
-- once nobody wants it. Nothing is deleted: the app role has no DELETE, and may change only the
-- decision columns and the sealed body.

CREATE TABLE IF NOT EXISTS ai_ipam_ideas (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    key_id          text        NOT NULL REFERENCES ai_keys(id) ON DELETE RESTRICT,
    owner           text        NOT NULL REFERENCES accounts(id),
    kind            text        NOT NULL
                    CHECK (kind IN ('prefix', 'range', 'address', 'reservation', 'vlan', 'asn')),
    folder_id       text,
    created_at      timestamptz NOT NULL DEFAULT now(),
    state           text        NOT NULL DEFAULT 'open'
                    CHECK (state IN ('open', 'accepted', 'dismissed')),
    decided_by      text        REFERENCES accounts(id),
    decided_at      timestamptz,
    record_id       text        CHECK (record_id IS NULL OR char_length(record_id) = 26),
    version         bigint      NOT NULL DEFAULT 1 CHECK (version >= 1),
    ciphertext      bytea       NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    key_epoch       integer     NOT NULL CHECK (key_epoch >= 1),
    PRIMARY KEY (organisation_id, id),
    CHECK ((state = 'open') = (decided_by IS NULL AND decided_at IS NULL)),
    CHECK ((state = 'accepted') = (record_id IS NOT NULL))
);

CREATE INDEX IF NOT EXISTS ai_ipam_ideas_state_idx
    ON ai_ipam_ideas (organisation_id, state, created_at);
CREATE INDEX IF NOT EXISTS ai_ipam_ideas_key_idx
    ON ai_ipam_ideas (organisation_id, key_id, created_at);

ALTER TABLE ai_ipam_ideas ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_ipam_ideas FORCE  ROW LEVEL SECURITY;

REVOKE DELETE, UPDATE ON ai_ipam_ideas FROM fathom_app;
GRANT UPDATE (state, decided_by, decided_at, record_id, version, ciphertext, nonce, key_epoch)
    ON ai_ipam_ideas TO fathom_app;

CREATE POLICY ai_ipam_ideas_readable ON ai_ipam_ideas
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY ai_ipam_ideas_insertable ON ai_ipam_ideas
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                       AND owner = current_setting('app.account_id', true));
CREATE POLICY ai_ipam_ideas_updatable ON ai_ipam_ideas
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                    AND (decided_by IS NULL
                         OR decided_by = current_setting('app.account_id', true)));
