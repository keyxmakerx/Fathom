-- 0082 -- Verify: counting what is there (ADR-0094 decisions 5, 6 and 13; plan VER-1).
--
-- Numbered 0082 because 0079 to 0081 belong to PRs still open. Shaped exactly
-- like cable corrections (0036), and for the same reasons: a count is an observation, not a
-- network fact, so it is NOT a graph node and never changes the design by itself. Accepting it is
-- an ordinary edit the accepter makes in the client.
--
-- `verify_counts` is one run of Verify over a room, a rack, a store or a site (`scope_kind`, with
-- `scope` the node id exactly as the client writes it: `room:`, `rack:`, `store:`, or for a site
-- the premises node, `premises:`). `verify_scans` is each thing read in it. The client matches a
-- scan against the design and says which of four places it landed in (`bucket`); this server
-- cannot read the design and only checks shape.
--
-- What a person typed (the count's note) and what a camera or a person read (a scan's text) is
-- ONE JSON blob per row, sealed under the organisation content key (tenant, id, the row's plain
-- columns and the epoch are in the associated data); there is no plaintext copy. The plain
-- columns are the ones the server decides on: who, which place, which node, what state, when.
-- The matched `node` is a node id, never typed words.
--
-- Nothing is deleted: the app role has no DELETE. On a count it may change only the decision
-- columns and the sealed body; on a scan only the sealed body (a dismissal re-seals the note and
-- every scan's text as empty, so what was read is not kept). Who started a count and who
-- scanned are the session's account on INSERT; whoever decided a count is the session's account
-- on UPDATE (the `account_keys` pattern, 0011, as 0036 does).

CREATE TABLE IF NOT EXISTS verify_counts (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    design_id       text        NOT NULL,
    scope_kind      text        NOT NULL CHECK (scope_kind IN ('room', 'rack', 'store', 'site')),
    scope           text        NOT NULL,
    started_by      text        NOT NULL REFERENCES accounts(id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    state           text        NOT NULL DEFAULT 'open'
                    CHECK (state IN ('open', 'finished', 'accepted', 'dismissed')),
    finished_at     timestamptz,
    decided_by      text        REFERENCES accounts(id),
    decided_at      timestamptz,
    version         bigint      NOT NULL DEFAULT 1 CHECK (version >= 1),
    ciphertext      bytea       NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    key_epoch       integer     NOT NULL CHECK (key_epoch >= 1),
    PRIMARY KEY (organisation_id, id),
    FOREIGN KEY (design_id, organisation_id) REFERENCES designs (id, organisation_id)
        ON DELETE RESTRICT,
    -- The scope's node kind goes with the scope kind: a site is its premises node.
    CHECK (scope ~ ('^' || CASE scope_kind WHEN 'site' THEN 'premises' ELSE scope_kind END
                    || ':[0-9A-HJKMNP-TV-Z]{26}$')),
    CHECK ((state IN ('open', 'finished')) = (decided_by IS NULL AND decided_at IS NULL)),
    CHECK ((state = 'open') = (finished_at IS NULL))
);

CREATE INDEX IF NOT EXISTS verify_counts_design_idx
    ON verify_counts (organisation_id, design_id, state, created_at);

ALTER TABLE verify_counts ENABLE ROW LEVEL SECURITY;
ALTER TABLE verify_counts FORCE ROW LEVEL SECURITY;

REVOKE DELETE, UPDATE ON verify_counts FROM fathom_app;
GRANT UPDATE (state, finished_at, decided_by, decided_at, version, ciphertext, nonce, key_epoch)
    ON verify_counts TO fathom_app;

CREATE POLICY verify_counts_readable ON verify_counts
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY verify_counts_insertable ON verify_counts
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                       AND started_by = current_setting('app.account_id', true)
                       AND state = 'open');
CREATE POLICY verify_counts_updatable ON verify_counts
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                    AND (decided_by IS NULL
                         OR decided_by = current_setting('app.account_id', true)));

CREATE TABLE IF NOT EXISTS verify_scans (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    count_id        text        NOT NULL,
    scanned_by      text        NOT NULL REFERENCES accounts(id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    -- found: in the scope and the records agree. elsewhere: the records put it elsewhere.
    -- unknown: not in Fathom. repeat: already counted in this run.
    bucket          text        NOT NULL CHECK (bucket IN ('found', 'elsewhere', 'unknown', 'repeat')),
    -- The matched node's id as the client writes it; NULL exactly when nothing matched.
    node            text        CHECK (node ~ '^[a-z][a-z0-9-]*:[0-9A-HJKMNP-TV-Z]{26}$'),
    ciphertext      bytea       NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    key_epoch       integer     NOT NULL CHECK (key_epoch >= 1),
    PRIMARY KEY (organisation_id, id),
    FOREIGN KEY (organisation_id, count_id) REFERENCES verify_counts (organisation_id, id)
        ON DELETE RESTRICT,
    CHECK ((bucket = 'unknown') = (node IS NULL))
);

CREATE INDEX IF NOT EXISTS verify_scans_count_idx
    ON verify_scans (organisation_id, count_id, created_at, id);
-- "Last verified" asks for the newest scan of each node.
CREATE INDEX IF NOT EXISTS verify_scans_node_idx
    ON verify_scans (organisation_id, node, created_at)
    WHERE node IS NOT NULL;

ALTER TABLE verify_scans ENABLE ROW LEVEL SECURITY;
ALTER TABLE verify_scans FORCE ROW LEVEL SECURITY;

REVOKE DELETE, UPDATE ON verify_scans FROM fathom_app;
GRANT UPDATE (ciphertext, nonce, key_epoch) ON verify_scans TO fathom_app;

CREATE POLICY verify_scans_readable ON verify_scans
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY verify_scans_insertable ON verify_scans
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                       AND scanned_by = current_setting('app.account_id', true));
CREATE POLICY verify_scans_updatable ON verify_scans
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
