-- 0334 -- questions put to Fathom's own AI about a design (ADR-0109 step 4).
--
-- `in_app_ai_asks` counts, per person per day, how many questions were sent; a person's cap and the
-- organisation's cap (the sum over its people) are read from it. Nothing else is kept here: no
-- question, no answer, no design text. Each question is also on the organisation chain as
-- `in_app_ai_asked`: the design, the person, the provider, host and model, the outcome in a word and
-- the tokens counted; never the question, the answer or the key.
CREATE TABLE IF NOT EXISTS in_app_ai_asks (
    organisation_id text    NOT NULL,
    account_id      text    NOT NULL,
    day             date    NOT NULL,
    calls           integer NOT NULL DEFAULT 0 CHECK (calls >= 0),
    input_tokens    bigint  NOT NULL DEFAULT 0 CHECK (input_tokens >= 0),
    output_tokens   bigint  NOT NULL DEFAULT 0 CHECK (output_tokens >= 0),
    PRIMARY KEY (organisation_id, account_id, day),
    FOREIGN KEY (organisation_id) REFERENCES organisations (id) ON DELETE RESTRICT
);

ALTER TABLE in_app_ai_asks ENABLE ROW LEVEL SECURITY;
ALTER TABLE in_app_ai_asks FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS in_app_ai_asks_readable ON in_app_ai_asks;
CREATE POLICY in_app_ai_asks_readable ON in_app_ai_asks
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
DROP POLICY IF EXISTS in_app_ai_asks_insertable ON in_app_ai_asks;
CREATE POLICY in_app_ai_asks_insertable ON in_app_ai_asks
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                           AND account_id = current_setting('app.account_id', true));
DROP POLICY IF EXISTS in_app_ai_asks_updatable ON in_app_ai_asks;
CREATE POLICY in_app_ai_asks_updatable ON in_app_ai_asks
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true)
                      AND account_id = current_setting('app.account_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                        AND account_id = current_setting('app.account_id', true));

REVOKE DELETE ON in_app_ai_asks FROM fathom_app;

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
                                -- 0333, a call to the server's own AI model.
                                'in_app_ai_called',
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
                                -- 0331, a design marked never to a model.
                                'design_ai_blocked', 'design_ai_unblocked',
                                -- 0334, a question put to the server's own AI about a design.
                                'in_app_ai_asked', 'in_app_ai_tiers_changed'))
    );

ALTER TABLE chain_entries FORCE ROW LEVEL SECURITY;
