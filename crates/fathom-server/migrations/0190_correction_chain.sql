-- 0190 -- cable corrections on the organisation's history, and a clear-out of old ones (#126).
--
-- A. ENTRY TYPES. A correction sent from the floor and one dismissed are filed on the organisation
--   chain (`correction_sent`, `correction_dismissed`): ids, the kind word and the actor, never the
--   text. An accepted one is an ordinary design edit, already in the design's own history. The
--   list is 0180's plus these two; mirrored by `EntryType::kinds()` in `src/chain.rs`. Numbered
--   above 0180 because 0180 redefines the same constraint and a lower number would run first.
--
-- B. CLEAR-OUT. A decided correction (accepted or dismissed) is deleted a year after it was
--   decided (`corrections::KEEP_DECIDED_DAYS`); an open one never is. The app role gains DELETE
--   for that alone: the policy holds the age and the state, and only a transaction that set
--   `app.correction_sweep` may use it (and see those rows), so no request path deletes one.
--
-- Nothing here reads an existing table, so invariant 11 does not arise; the NO FORCE / FORCE pair
-- around chain_entries is 0075's, kept as it was.

-- ---------------------------------------------------------------------------
-- A. Entry types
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
                                -- 0100, passkeys: combined PR 3 keeps the list the union.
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
                                'order_type_saved', 'order_event',
                                -- 0180.
                                'device_read_source_set', 'device_read_swept',
                                -- This file.
                                'correction_sent', 'correction_dismissed'))
    );

ALTER TABLE chain_entries FORCE ROW LEVEL SECURITY;

-- ---------------------------------------------------------------------------
-- B. The clear-out
-- ---------------------------------------------------------------------------
GRANT DELETE ON cable_corrections TO fathom_app;

CREATE POLICY cable_corrections_swept ON cable_corrections
    FOR DELETE USING (current_setting('app.correction_sweep', true) = 'yes'
                      AND state <> 'open'
                      AND decided_at < now() - interval '365 days');
-- A DELETE with a WHERE clause also needs the rows visible to SELECT; the sweep sees only the
-- rows it may delete.
CREATE POLICY cable_corrections_sweep_sees ON cable_corrections
    FOR SELECT USING (current_setting('app.correction_sweep', true) = 'yes'
                      AND state <> 'open'
                      AND decided_at < now() - interval '365 days');
