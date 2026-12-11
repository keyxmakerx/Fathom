-- 0100 -- Passkeys as a second factor (ADR-0100; admin design §15.4).
--
-- Numbered 0100 so parallel branches do not collide (0083 to 0099 are left to them).
--
-- A passkey stands BESIDE the app code: an account adds one only once its app code is
-- confirmed, and at sign-in either one is the second factor after the password. So nothing here
-- touches `accounts`, and the "has a second factor" gate still reads the app code.
--
-- `account_passkeys` is one credential record (WebAuthn Level 3 §7.1, its last step): the credential
-- id, the public key Fathom parsed itself out of the COSE key (never the browser's
-- `getPublicKey()`), the RP ID it was made for, backup eligibility, and the counter. It holds
-- no secret: a public key opens nothing. What it must resist is SUBSTITUTION, a database writer
-- putting their own public key on someone's account, so every row carries a seal under the site
-- row key over everything that decides a sign-in, and is filed against its chain entry
-- (`passkey_added`, then `passkey_removed` at version 2), the `backup_codes` pattern (0018 §C).
-- The counter, backup state and last use move at every sign-in and are not sealed: the counter
-- is a signal (§7.2, the signature-counter step). A database writer who LOWERS it mutes that
-- signal for a cloned key; one who raises it locks the real key out. Neither lets a key that is
-- not the owner's sign in. Restoring a whole retired row to an older copy is the same class of
-- attack as on every sealed row here: it needs database write, the password and that device.
--
-- `passkey_challenges` is the registration challenge, single use, bound to the account and the
-- session that asked, five minutes. A sign-in's challenge needs no row: it is derived from the
-- session challenge the sign-in nonce already makes single use (`webauthn::signin_challenge`).
--
-- Nothing is deleted from `account_passkeys`: removing a passkey retires it.
--
-- No existing table is read, so invariant 11's NO FORCE / FORCE pair is needed only around the
-- chain constraint rewrite, as every rewrite before it.

CREATE TABLE IF NOT EXISTS account_passkeys (
    id              text        PRIMARY KEY CHECK (char_length(id) = 26),
    account_id      text        NOT NULL REFERENCES accounts(id) ON DELETE RESTRICT,
    credential_id   bytea       NOT NULL UNIQUE
                                CHECK (octet_length(credential_id) BETWEEN 1 AND 1023),
    public_key      bytea       NOT NULL CHECK (octet_length(public_key) = 65),
    rp_id           text        NOT NULL CHECK (char_length(rp_id) BETWEEN 1 AND 253),
    name            text        NOT NULL CHECK (char_length(name) BETWEEN 1 AND 64),
    backup_eligible boolean     NOT NULL,
    backup_state    boolean     NOT NULL,
    user_verified   boolean     NOT NULL,
    sign_count      bigint      NOT NULL DEFAULT 0 CHECK (sign_count BETWEEN 0 AND 4294967295),
    created_at      timestamptz NOT NULL,
    created_seq     bigint      NOT NULL CHECK (created_seq >= 1),
    last_used_at    timestamptz,
    retired_at      timestamptz,
    retired_seq     bigint,
    row_version     integer     NOT NULL DEFAULT 1 CHECK (row_version >= 1),
    row_seal        bytea       NOT NULL CHECK (octet_length(row_seal) = 32),
    CHECK ((retired_at IS NULL) = (retired_seq IS NULL)),
    CHECK (backup_eligible OR NOT backup_state)
);

CREATE INDEX IF NOT EXISTS account_passkeys_account_idx
    ON account_passkeys (account_id) WHERE retired_at IS NULL;

CREATE TABLE IF NOT EXISTS passkey_challenges (
    challenge   bytea       PRIMARY KEY CHECK (octet_length(challenge) = 32),
    account_id  text        NOT NULL REFERENCES accounts(id) ON DELETE RESTRICT,
    session_id  text        NOT NULL CHECK (char_length(session_id) BETWEEN 1 AND 64),
    expires_at  timestamptz NOT NULL
);

CREATE INDEX IF NOT EXISTS passkey_challenges_expiry_idx ON passkey_challenges (expires_at);

-- ---------------------------------------------------------------------------
-- ROW-LEVEL SECURITY
--
-- `app.credential_custody` is a session doing its OWN credential work (0018 §E): it sees and
-- changes only its own account's rows. `app.session_custody` is sign-in, which reads a passkey
-- and moves its counter, and `recover-operator` on the host, which retires them with the app
-- code (ADR-0055 decision 8). Nobody deletes a passkey; only an expired challenge is deleted.
-- ---------------------------------------------------------------------------
ALTER TABLE account_passkeys   ENABLE ROW LEVEL SECURITY;
ALTER TABLE account_passkeys   FORCE  ROW LEVEL SECURITY;
ALTER TABLE passkey_challenges ENABLE ROW LEVEL SECURITY;
ALTER TABLE passkey_challenges FORCE  ROW LEVEL SECURITY;

CREATE POLICY account_passkeys_readable ON account_passkeys
    FOR SELECT USING (
        (current_setting('app.credential_custody', true) = 'yes'
         AND account_id = current_setting('app.account_id', true))
        OR current_setting('app.session_custody', true) = 'yes');
CREATE POLICY account_passkeys_insertable ON account_passkeys
    FOR INSERT WITH CHECK (
        current_setting('app.credential_custody', true) = 'yes'
        AND account_id = current_setting('app.account_id', true));
CREATE POLICY account_passkeys_updatable ON account_passkeys
    FOR UPDATE USING (
        (current_setting('app.credential_custody', true) = 'yes'
         AND account_id = current_setting('app.account_id', true))
        OR current_setting('app.session_custody', true) = 'yes')
    WITH CHECK (
        (current_setting('app.credential_custody', true) = 'yes'
         AND account_id = current_setting('app.account_id', true))
        OR current_setting('app.session_custody', true) = 'yes');

REVOKE DELETE, TRUNCATE ON account_passkeys FROM fathom_app;
REVOKE UPDATE ON account_passkeys FROM fathom_app;
GRANT UPDATE (sign_count, backup_state, last_used_at, retired_at, retired_seq, row_version,
              row_seal)
    ON account_passkeys TO fathom_app;

CREATE POLICY passkey_challenges_own ON passkey_challenges
    FOR ALL USING (
        current_setting('app.credential_custody', true) = 'yes'
        AND account_id = current_setting('app.account_id', true))
    WITH CHECK (
        current_setting('app.credential_custody', true) = 'yes'
        AND account_id = current_setting('app.account_id', true));
-- Any credential act may sweep expired challenges, whoever asked for them.
CREATE POLICY passkey_challenges_sweep ON passkey_challenges
    FOR DELETE USING (
        current_setting('app.credential_custody', true) = 'yes' AND expires_at < now());

REVOKE UPDATE, TRUNCATE ON passkey_challenges FROM fathom_app;

-- ---------------------------------------------------------------------------
-- ENTRY TYPES. 0075's list plus this file's two, both on the site chain beside the app code's
-- (a credential act belongs to the account plane, not one organisation); mirrored by
-- `EntryType::kinds()` in `src/chain.rs`.
-- ---------------------------------------------------------------------------
ALTER TABLE chain_entries NO FORCE ROW LEVEL SECURITY;

ALTER TABLE chain_entries
    DROP CONSTRAINT IF EXISTS chain_entries_type_belongs_to_kind;

ALTER TABLE chain_entries
    ADD CONSTRAINT chain_entries_type_belongs_to_kind
    CHECK (
        (chain_kind = 'design'
             AND entry_type IN ('create', 'update', 'reencrypt', 'change'))
     OR (chain_kind = 'site'
             AND entry_type IN ('deployment_started', 'shipper_gap',
                                'spool_pressure', 'rewrap',
                                'account_signin', 'account_signin_failed',
                                'account_signed_out',
                                'operator_signin', 'operator_signin_failed',
                                'operator_signed_out',
                                'account_disabled', 'account_enabled',
                                'account_created',
                                'operator_bootstrapped', 'operator_created',
                                'operator_seconded', 'operator_enrolled',
                                'operator_disabled', 'operator_read',
                                'enrolment_token_issued', 'enrolment_token_redeemed',
                                'enrolment_token_expired',
                                'authenticator_registered',
                                'org_shell_created',
                                'setting_requested', 'setting_seconded',
                                'setting_applied', 'setting_cancelled',
                                'setting_unresolvable', 'single_operator_mode',
                                'grant_suspended',
                                'password_set', 'totp_enrolled',
                                'reset_requested', 'reset_spent',
                                'backup_code_used',
                                'operator_recovered_from_host',
                                'console_placement_requested',
                                'console_placement_confirmed',
                                'console_placement_reverted',
                                'operator_key_enrolled',
                                'operator_seat_hold_cleared',
                                'operator_adopted',
                                -- 0046.
                                'ai_switch_changed', 'ai_key_disabled',
                                -- 0049.
                                'account_renamed',
                                -- 0062.
                                'firmware_server_settings_changed',
                                'firmware_ceiling_changed',
                                -- This file.
                                'passkey_added', 'passkey_removed'))
     OR (chain_kind = 'org'
             AND entry_type IN ('org_genesis', 'rewrap',
                                'account_key_enrolled', 'account_key_superseded',
                                'account_key_retired',
                                'grant_signed', 'grant_seconded',
                                'grant_suspended', 'grant_unsuspended',
                                'grant_revoked', 'auth_head_advanced',
                                'firmware_staged', 'firmware_fetch_issued',
                                'firmware_fetch_redeemed',
                                'invitation_issued', 'invitation_closed',
                                'firmware_models_changed',
                                -- 0041.
                                'type_it_yourself_set',
                                -- 0042.
                                'vault_key_enrolled', 'vault_key_superseded',
                                'vault_entry_created', 'vault_shared',
                                'vault_share_revoked', 'vault_entry_deleted',
                                'vault_recovery_used',
                                -- 0043.
                                'vault_mode_changed', 'vault_read',
                                -- 0044.
                                'vault_breach_policy_set',
                                -- 0045.
                                'vault_outside_changed', 'vault_outside_read',
                                -- 0046.
                                'ai_policy_changed', 'ai_key_made', 'ai_key_changed',
                                'ai_key_disabled', 'ai_recommendation_decided',
                                -- 0051.
                                'design_moved',
                                -- 0056.
                                'termix_access_set',
                                -- 0060.
                                'firmware_retired',
                                -- 0062.
                                'firmware_ceiling_changed',
                                'firmware_org_settings_changed',
                                -- 0065.
                                'ipam_record_created', 'ipam_record_changed',
                                'ipam_record_deleted',
                                -- 0066.
                                'team_created', 'team_renamed', 'team_deleted',
                                'team_member_added', 'team_member_removed',
                                'team_role_set', 'team_role_cleared',
                                'team_grant_signed', 'team_grant_revoked',
                                -- 0067.
                                'device_read_set',
                                -- 0071.
                                'team_role_defined',
                                -- 0072.
                                'plan_rule_set', 'plan_approval_signed',
                                -- 0073.
                                'device_read_done', 'device_read_engine_approved',
                                'device_read_dismissed',
                                -- 0075.
                                'order_type_saved', 'order_event'))
    );

ALTER TABLE chain_entries FORCE ROW LEVEL SECURITY;
