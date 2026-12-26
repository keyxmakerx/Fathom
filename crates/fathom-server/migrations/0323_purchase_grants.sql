-- 0323 -- purchase grants: who may receive, read and edit Purchases (ADR-0111 decision 2).
--
-- A grant is a signed act, stored as `team_role_defs` rows are (0071): append-only, sealed,
-- signed by a Steward of the organisation's root, announced on the organisation chain and in
-- the authority head's digest, so a removed or edited row refuses the organisation's
-- authority. The newest row for a subject decides; nothing falls back to an older one.
--
-- The policy is tenant-only, as 0071's is: a policy that hid rows from the operator's own path
-- would make the digest disagree and lock the organisation out. Every key and unique index
-- includes the organisation (9.4).

CREATE TABLE IF NOT EXISTS purchase_grants (
    organisation_id  text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id               text        NOT NULL CHECK (char_length(id) = 26),
    subject_id       text        NOT NULL CHECK (char_length(subject_id) = 26),
    subject_sort     text        NOT NULL CHECK (subject_sort IN ('person', 'team')),
    team_subject     text        GENERATED ALWAYS AS
                                 (CASE WHEN subject_sort = 'team' THEN subject_id END) STORED,
    -- A set, comma-separated, in one fixed order. Empty takes access away.
    level            text        NOT NULL CHECK (level IN
                                 ('', 'receive', 'read', 'edit', 'receive,read', 'receive,edit',
                                  'read,edit', 'receive,read,edit')),
    -- For a team: the ids of the membership acts it covers, sorted, comma-separated (2.3).
    covers           text        NOT NULL
                                 CHECK (covers ~ '^([0-9A-Z]{26}(,[0-9A-Z]{26})*)?$'),
    ends_unix        bigint      NOT NULL CHECK (ends_unix >= 0),

    signed_by        text        NOT NULL,
    signer_key_fpr   bytea       NOT NULL CHECK (octet_length(signer_key_fpr) = 32),
    signature        bytea       NOT NULL CHECK (octet_length(signature) = 64),
    at_unix          bigint      NOT NULL,
    auth_epoch       integer     NOT NULL CHECK (auth_epoch >= 1),

    chain_seq        bigint      NOT NULL CHECK (chain_seq >= 1),
    row_seal         bytea       NOT NULL CHECK (octet_length(row_seal) = 32),
    created_at       timestamptz NOT NULL DEFAULT now(),

    PRIMARY KEY (organisation_id, id),
    UNIQUE (organisation_id, chain_seq),
    FOREIGN KEY (team_subject, organisation_id) REFERENCES teams (id, organisation_id),
    -- No team hands out prices (2.3).
    CHECK (subject_sort = 'person' OR level IN ('', 'receive')),
    CHECK ((subject_sort = 'team' AND level <> '') OR covers = ''),
    CHECK (level <> '' OR ends_unix = 0)
);

CREATE TRIGGER purchase_grants_append_only
    BEFORE UPDATE OR DELETE ON purchase_grants
    FOR EACH ROW EXECUTE FUNCTION fathom_authority_is_append_only();
CREATE TRIGGER purchase_grants_no_truncate
    BEFORE TRUNCATE ON purchase_grants
    FOR EACH STATEMENT EXECUTE FUNCTION fathom_authority_is_append_only();
-- 0074: the system account is never a subject or a signer.
CREATE TRIGGER purchase_grants_refuse_system_account
    BEFORE INSERT OR UPDATE ON purchase_grants
    FOR EACH ROW EXECUTE FUNCTION fathom_refuse_system_account('subject_id', 'signed_by');

ALTER TABLE purchase_grants ENABLE ROW LEVEL SECURITY;
ALTER TABLE purchase_grants FORCE  ROW LEVEL SECURITY;
CREATE POLICY purchase_grants_readable ON purchase_grants
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY purchase_grants_insertable ON purchase_grants
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
REVOKE UPDATE, DELETE ON purchase_grants FROM fathom_app;

-- The operator plane reads what the authority head covers, as for team_role_defs.
GRANT SELECT ON purchase_grants TO fathom_operator;
CREATE POLICY purchase_grants_readable_by_operator_plane ON purchase_grants
    FOR SELECT TO fathom_operator USING (current_user = 'fathom_operator');
