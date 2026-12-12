-- 0090 -- Which organisations a session has opened (#50; #86's sessions-in-two-organisations decision).
--
-- Numbered 0090 because 0083 to 0089 may be taken by PRs still open (the feature-complete threads were
-- given 0090 to 0099 so parallel branches do not collide).
--
-- A session belongs to an account, not an organisation (`0013`), and one account can be a member of
-- two organisations. Before this table, organisation A's Steward listing a member's signed-in
-- browsers saw every one of them, including a laptop used only for organisation B, and could end
-- them. The decision (Sign-offs card "people-permissions-choices", pick A): an organisation's Steward
-- sees and ends only the sessions that have opened THAT organisation.
--
-- One row the first time a session opens an organisation's tenant context
-- (`sessions::open_tenant_context`, after membership has been checked), and never touched again:
-- `INSERT ... ON CONFLICT DO NOTHING`, so no request takes a row lock after the first. A session's
-- "last active" stays the session's own `last_seen_at`.
--
-- Nothing in it is secret: a session id, an organisation id, an account id and a time. There is no
-- row MAC, deliberately: a forged row can only make a session VISIBLE to one more organisation's
-- Steward (who could then sign it out, costing the person a sign-in and granting nobody anything),
-- and a deleted row can only hide one from them; anyone who can write this table can already write
-- `sessions`. The row goes when the session does (`ON DELETE CASCADE`: sign-out, an administrator's
-- end, expiry sweeps), so it never outlives what it describes.

-- The pair a row's (session, account) must match: a row names a session together with that
-- session's own principal, so the account the policy binds is the session's, not a claim.
CREATE UNIQUE INDEX IF NOT EXISTS sessions_id_principal_key ON sessions (id, principal_id);

CREATE TABLE IF NOT EXISTS session_organisations (
    session_id      text        NOT NULL,
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE CASCADE,
    -- The session's principal, kept here so the RLS policy can bind it to the request's own
    -- account without reading `sessions` (which needs session custody). The foreign key below
    -- makes it the session's own: a row for another account's session is refused (attack round).
    account_id      text        NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    first_used_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (session_id, organisation_id),
    FOREIGN KEY (session_id, account_id) REFERENCES sessions (id, principal_id) ON DELETE CASCADE
);

-- Sessions live when this migration runs have no row yet, so each is counted as having opened
-- every organisation its account belongs to. Seen and ended by more Stewards than it strictly
-- should be, once, rather than invisible to all of them; written before the policies below.
INSERT INTO session_organisations (session_id, organisation_id, account_id, first_used_at)
SELECT s.id, m.organisation_id, s.principal_id, s.issued_at
  FROM sessions s
  JOIN memberships m ON m.account_id = s.principal_id
 WHERE s.principal_kind = 'steward'
ON CONFLICT DO NOTHING;

CREATE INDEX IF NOT EXISTS session_organisations_org_idx
    ON session_organisations (organisation_id, account_id);

ALTER TABLE session_organisations ENABLE ROW LEVEL SECURITY;
ALTER TABLE session_organisations FORCE ROW LEVEL SECURITY;

-- Insert and read only. Rows leave by cascade, which row-level security does not apply to.
REVOKE UPDATE, DELETE ON session_organisations FROM fathom_app;

CREATE POLICY session_organisations_readable ON session_organisations
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY session_organisations_insertable ON session_organisations
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                       AND account_id = current_setting('app.account_id', true));

-- Signing someone out of an organisation also refuses, in that organisation, every session of
-- theirs issued before it (attack round, #50). Ending only the sessions that had opened the
-- organisation left a browser that had not yet opened it signed in, able to open it afterwards:
-- "sign everyone out" did not reach a stolen session that kept quiet. One row per person and
-- organisation, the latest time; `sessions::open_tenant_context` refuses a session issued before
-- it. A person signs in again and carries on.
CREATE TABLE IF NOT EXISTS organisation_sign_outs (
    organisation_id     text   NOT NULL REFERENCES organisations(id) ON DELETE CASCADE,
    account_id          text   NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    signed_out_at_unix  bigint NOT NULL CHECK (signed_out_at_unix > 0),
    PRIMARY KEY (organisation_id, account_id)
);

ALTER TABLE organisation_sign_outs ENABLE ROW LEVEL SECURITY;
ALTER TABLE organisation_sign_outs FORCE ROW LEVEL SECURITY;

-- Written and moved forward only; a row goes with its organisation or account.
REVOKE DELETE ON organisation_sign_outs FROM fathom_app;

CREATE POLICY organisation_sign_outs_readable ON organisation_sign_outs
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY organisation_sign_outs_insertable ON organisation_sign_outs
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY organisation_sign_outs_movable ON organisation_sign_outs
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
               WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
