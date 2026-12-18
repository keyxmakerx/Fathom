-- 0170 -- engines as signed data packs, installed by an operator (ADR-0044 Phase 5; card
-- research-engines-pastes, approved 2026-12-11). Numbered from the range the director gave this
-- work (0170 to 0179).
--
--   engines              one row per engine id this server has ever installed. `bundle` is the
--                        pack exactly as it arrived (`engine_pack.rs`: one file, data only,
--                        optionally signed by its author), so Export hands back the same bytes.
--                        A removed engine keeps its row, with no bundle, so `highest_version`
--                        still refuses bringing back an older one (the rollback attack).
--   engine_author_keys   the operator's list of trusted author keys. An engine signed by one of
--                        these is shown as vouched, with the name given here; any other is
--                        unvouched and shows its signer's fingerprint.
--
-- **Nothing in either table is secret.** A pack is the dictionary the browser's redaction gate
-- loads, licensed for anyone to read; a public key is public. What matters is that nobody edits
-- them behind the operator's back, so each row carries a seal under the site row key bound to the
-- site chain entry that wrote it, and a row that does not verify is never served.
--
-- Every signed-in person reads `engines` (the browser gate needs the dictionaries); only the
-- operator plane writes either table. The app role deletes from neither.
--
-- ENTRY TYPES, site chain: `engine_installed` (new, upgrade, downgrade, re-install; by an operator
-- or by the image on start), `engine_set` (enabled, disabled, removed), `engine_author_key_set`
-- (a key added to or removed from the list). The list is 0075's plus these three; mirrored by
-- `EntryType::kinds()` in `src/chain.rs`. NOTE for whoever combines branches: any other migration
-- that redefines `chain_entries_type_belongs_to_kind` must carry these three as well.

CREATE TABLE IF NOT EXISTS engines (
    engine_id        text        PRIMARY KEY CHECK (engine_id ~ '^[a-z][a-z0-9-]{0,39}$'),
    state            text        NOT NULL CHECK (state IN ('enabled', 'disabled', 'removed')),
    version          integer     NULL CHECK (version IS NULL OR version >= 1),
    highest_version  integer     NOT NULL CHECK (highest_version >= 1),
    bundle           bytea       NULL CHECK (bundle IS NULL OR octet_length(bundle) BETWEEN 16 AND 1048576),
    bundle_sha256    bytea       NULL CHECK (bundle_sha256 IS NULL OR octet_length(bundle_sha256) = 32),
    -- Who signed the last version installed, kept through Remove (NULL: it was unsigned), so
    -- Remove then install is held to the Different signer tick.
    signer_fpr       bytea       NULL CHECK (signer_fpr IS NULL OR octet_length(signer_fpr) = 32),
    -- The SHA-256 of every version ever installed, one `version<TAB>hex` per line, kept through
    -- Remove: a version number used here only ever comes back byte for byte, Downgrade or not.
    version_digests  text        NOT NULL CHECK (version_digests <> '' AND char_length(version_digests) <= 1048576),
    -- Every shape any version under this id has named as secret, one `platform<TAB>shape` per
    -- line, sorted; kept through Remove so a later install can never name fewer.
    secret_floor     text        NOT NULL DEFAULT '' CHECK (char_length(secret_floor) <= 1048576),
    -- 'image' when the image installed it on start; otherwise the operator's id.
    installed_by     text        NOT NULL CHECK (char_length(installed_by) BETWEEN 1 AND 80),
    changed_by       text        NOT NULL CHECK (char_length(changed_by) BETWEEN 1 AND 80),
    changed_at       timestamptz NOT NULL DEFAULT now(),
    changed_seq      bigint      NOT NULL CHECK (changed_seq >= 1),
    row_version      integer     NOT NULL CHECK (row_version >= 1),
    row_seal         bytea       NOT NULL CHECK (octet_length(row_seal) = 32),
    CHECK ((state = 'removed') = (bundle IS NULL)),
    CHECK ((bundle IS NULL) = (version IS NULL)),
    CHECK ((bundle IS NULL) = (bundle_sha256 IS NULL)),
    CHECK (version IS NULL OR highest_version >= version)
);

CREATE TABLE IF NOT EXISTS engine_author_keys (
    fingerprint  bytea       PRIMARY KEY CHECK (octet_length(fingerprint) = 32),
    public_key   bytea       NOT NULL CHECK (octet_length(public_key) = 65),
    name         text        NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    added_by     text        NOT NULL CHECK (char_length(added_by) BETWEEN 1 AND 80),
    added_at     timestamptz NOT NULL DEFAULT now(),
    added_seq    bigint      NOT NULL CHECK (added_seq >= 1),
    row_seal     bytea       NOT NULL CHECK (octet_length(row_seal) = 32)
);

ALTER TABLE engines            ENABLE ROW LEVEL SECURITY;
ALTER TABLE engines            FORCE  ROW LEVEL SECURITY;
ALTER TABLE engine_author_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE engine_author_keys FORCE  ROW LEVEL SECURITY;

-- Everyone signed in loads the enabled dictionaries, and sees whose key vouched for them.
CREATE POLICY engines_readable ON engines FOR SELECT USING (true);
CREATE POLICY engines_insertable ON engines
    FOR INSERT WITH CHECK (current_setting('app.operator_custody', true) = 'yes');
CREATE POLICY engines_updatable ON engines
    FOR UPDATE USING (current_setting('app.operator_custody', true) = 'yes')
            WITH CHECK (current_setting('app.operator_custody', true) = 'yes');
REVOKE DELETE ON engines FROM fathom_app;

CREATE POLICY engine_author_keys_readable ON engine_author_keys FOR SELECT USING (true);
CREATE POLICY engine_author_keys_insertable ON engine_author_keys
    FOR INSERT WITH CHECK (current_setting('app.operator_custody', true) = 'yes');
-- Removing a key from the list is the one delete: the act is on the site chain, and a key
-- removed is a key that vouches for nothing, so a missing row can only make less trusted.
CREATE POLICY engine_author_keys_deletable ON engine_author_keys
    FOR DELETE USING (current_setting('app.operator_custody', true) = 'yes');
REVOKE UPDATE ON engine_author_keys FROM fathom_app;

-- ---------------------------------------------------------------------------
-- ENTRY TYPES
-- ---------------------------------------------------------------------------
-- Combined PR 4: this list is the union of every list in the tree (0075, 0091, 0100, 0150, 0170, 0180),
-- not 0075's plus this file's. A server that already ran combined PR 3 applies this file after
-- 0100 and 0180, so a narrower list would refuse the passkey and discovery entries it holds
-- (the CHECK is validated against every row) and drop their types. 0190 restates it last.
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
                                -- 0100, passkeys.
                                'passkey_added', 'passkey_removed',
                                -- 0170, engines.
                                'engine_installed', 'engine_set',
                                'engine_author_key_set'))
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
                                'order_type_saved', 'order_event',
                                -- 0091, view links.
                                'view_links_allowed', 'view_link_made',
                                'view_link_opened', 'view_link_ended',
                                -- 0150, log shipping.
                                'log_shipping_set', 'trail_reading_set',
                                -- 0180, discovery.
                                'device_read_source_set', 'device_read_swept'))
    );

ALTER TABLE chain_entries FORCE ROW LEVEL SECURITY;
