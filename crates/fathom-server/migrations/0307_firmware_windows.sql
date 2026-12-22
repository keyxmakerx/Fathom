-- 0307 -- Firmware downloads belong to a maintenance window.
--
-- 1. A fetch URL can be limited to the addresses a maintenance names (`allowed_sources`; empty
--    means any, as before). A fetch from anywhere else is refused WITHOUT spending the token, in
--    the same guarded UPDATE that spends it.
-- 2. A window is opened for a maintenance plan by a person (Start) and closed by a person (Done)
--    or by its own expiry. A URL is issued inside an open window and is only good while it is
--    open: closing a window voids every URL it issued that was not yet used. The fetch door never
--    reads a design; it reads only its own token row (`voided_at`, `expires_at`).
-- 3. Two organisation-chain entry types, mirrored by `EntryType` in `src/chain.rs`. The list is
--    0302's union plus these two; at combine time the highest entry-type file carries the union.

ALTER TABLE firmware_fetch_tokens
    ADD COLUMN IF NOT EXISTS allowed_sources inet[] NOT NULL DEFAULT '{}'
        CHECK (cardinality(allowed_sources) <= 64),
    ADD COLUMN IF NOT EXISTS window_id text
        CHECK (window_id IS NULL OR char_length(window_id) = 26),
    ADD COLUMN IF NOT EXISTS voided_at timestamptz;

CREATE TABLE IF NOT EXISTS firmware_windows (
    id              text        PRIMARY KEY CHECK (id ~ '^[0-9A-HJKMNP-TV-Z]{26}$'),
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE CASCADE,
    -- The design the maintenance plan is in, and the plan's id inside it. Neither is checked
    -- against the design's contents: the server reads no design payload here, and the capability
    -- is checked against the design's own folder.
    design_id       text        NOT NULL CHECK (char_length(design_id) = 26),
    plan_id         text        NOT NULL CHECK (char_length(plan_id) BETWEEN 1 AND 80),
    opened_by       text        NOT NULL REFERENCES accounts(id),
    opened_seq      bigint      NOT NULL CHECK (opened_seq >= 1),
    opened_at       timestamptz NOT NULL DEFAULT now(),
    expires_at      timestamptz NOT NULL,
    closed_at       timestamptz,
    closed_by       text        REFERENCES accounts(id),
    closed_seq      bigint      CHECK (closed_seq >= 1),
    CHECK (expires_at > opened_at),
    CHECK ((closed_at IS NULL) = (closed_by IS NULL)),
    UNIQUE (id, organisation_id)
);

-- One open window per plan at a time. An expired but never closed window still holds the slot
-- until the next open closes it (the server does that in one transaction).
CREATE UNIQUE INDEX IF NOT EXISTS firmware_windows_one_open_per_plan
    ON firmware_windows (organisation_id, design_id, plan_id) WHERE closed_at IS NULL;

ALTER TABLE firmware_windows ENABLE ROW LEVEL SECURITY;
ALTER TABLE firmware_windows FORCE  ROW LEVEL SECURITY;

CREATE POLICY firmware_windows_readable ON firmware_windows
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY firmware_windows_insertable ON firmware_windows
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY firmware_windows_updatable ON firmware_windows
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

-- Nothing deletes a window; closing is the only change.
REVOKE UPDATE, DELETE ON firmware_windows FROM fathom_app;
GRANT UPDATE (closed_at, closed_by, closed_seq) ON firmware_windows TO fathom_app;

-- Closing a window voids its unused URLs. Redemption's columns stay as 0017 granted them.
GRANT UPDATE (voided_at) ON firmware_fetch_tokens TO fathom_app;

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
                                -- This file, firmware windows.
                                'firmware_window_opened', 'firmware_window_closed'))
    );

ALTER TABLE chain_entries FORCE ROW LEVEL SECURITY;
