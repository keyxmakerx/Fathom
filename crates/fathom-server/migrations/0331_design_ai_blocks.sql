-- 0331 -- a design can be marked "never to a model" (ADR-0109 decision 4).
--
-- One row per marked design. A marked design is not read for any AI: not by a connected app, not by
-- Fathom's own AI. It is left out of the list of designs, answers "not found" like one the key does
-- not reach (so its existence is not confirmed), and while any design in an organisation is marked
-- the organisation's order jobs stay hidden from AI, as with a folder kept from AI (a job can name a
-- device in any design). Nothing about a marked design is sent or named.
--
-- **Who.** Anyone who can Draw on the design marks it (the cheap, tightening direction); only a
-- Steward of the organisation clears the mark (the loosening direction). Both are on the
-- organisation chain (`design_ai_blocked`, `design_ai_unblocked`): the design and the actor, never
-- any text.
--
-- Each organisation reads and writes only its own rows. Rows are deleted by a Steward's clearing.
-- The list of entry types is 0307's union plus these two; the highest entry-type file carries the
-- union, mirrored by `EntryType::kinds()` in `src/chain.rs`.

CREATE TABLE IF NOT EXISTS design_ai_blocks (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    design_id       text        NOT NULL,
    set_by          text        NOT NULL REFERENCES accounts(id),
    set_at          timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organisation_id, design_id),
    FOREIGN KEY (design_id, organisation_id) REFERENCES designs (id, organisation_id)
        ON DELETE RESTRICT
);

ALTER TABLE design_ai_blocks ENABLE ROW LEVEL SECURITY;
ALTER TABLE design_ai_blocks FORCE  ROW LEVEL SECURITY;

REVOKE UPDATE ON design_ai_blocks FROM fathom_app;

CREATE POLICY design_ai_blocks_readable ON design_ai_blocks
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY design_ai_blocks_insertable ON design_ai_blocks
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                           AND set_by = current_setting('app.account_id', true));
CREATE POLICY design_ai_blocks_deletable ON design_ai_blocks
    FOR DELETE USING (organisation_id = current_setting('app.tenant_id', true));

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
                                'engine_author_key_set',
                                -- 0301, the Admin console rework (ADR-0108).
                                'operator_request_cancelled',
                                'admin_check_recorded',
                                'security_flag_decided'))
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
                                'device_read_source_set', 'device_read_swept',
                                -- 0172, the engine version a design reads with.
                                'design_engine_pinned',
                                -- 0302, cable corrections (#126).
                                'correction_sent', 'correction_dismissed',
                                -- 0307, firmware windows.
                                'firmware_window_opened', 'firmware_window_closed',
                                -- This file, a design marked never to a model.
                                'design_ai_blocked', 'design_ai_unblocked'))
    );

ALTER TABLE chain_entries FORCE ROW LEVEL SECURITY;
