-- 0311 -- The opt-in SCP/SFTP firmware add-on (ADR-0045 §, sign-off 2026-12-21: option B).
--
-- A grant is what a person asked for inside an open firmware window: two throwaway accounts on the
-- add-on's sshd (one SFTP, one legacy SCP), good for one image, from the listed addresses only,
-- until the window closes or the grant's own time. The ROW holds who, what, from where and until
-- when. It never holds the password or its hash: the hash goes to the sidecar's spool file and
-- nowhere else, and the password is shown once.
-- The entry-type list is 0307's union plus one type (mirrored by `EntryType` in src/chain.rs); at
-- combine time the highest entry-type file carries the union.

CREATE TABLE IF NOT EXISTS firmware_ssh_grants (
    id              text        PRIMARY KEY CHECK (id ~ '^[0-9A-HJKMNP-TV-Z]{26}$'),
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE CASCADE,
    window_id       text        NOT NULL,
    image_id        text        NOT NULL CHECK (char_length(image_id) = 26),
    sftp_user       text        NOT NULL CHECK (sftp_user ~ '^w[a-z0-9]{12}$'),
    scp_user        text        NOT NULL CHECK (scp_user ~ '^w[a-z0-9]{12}$' AND scp_user <> sftp_user),
    allowed_sources inet[]      NOT NULL
        CHECK (cardinality(allowed_sources) BETWEEN 1 AND 64 AND NOT (allowed_sources && ARRAY['0.0.0.0/0'::inet, '::/0'::inet])),
    issued_by       text        NOT NULL REFERENCES accounts(id),
    issued_seq      bigint      NOT NULL CHECK (issued_seq >= 1),
    issued_at       timestamptz NOT NULL DEFAULT now(),
    expires_at      timestamptz NOT NULL,
    ended_at        timestamptz,
    CHECK (expires_at > issued_at),
    FOREIGN KEY (window_id, organisation_id) REFERENCES firmware_windows (id, organisation_id)
);

CREATE INDEX IF NOT EXISTS firmware_ssh_grants_by_window ON firmware_ssh_grants (window_id) WHERE ended_at IS NULL;

ALTER TABLE firmware_ssh_grants ENABLE ROW LEVEL SECURITY;
ALTER TABLE firmware_ssh_grants FORCE  ROW LEVEL SECURITY;

CREATE POLICY firmware_ssh_grants_readable ON firmware_ssh_grants
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY firmware_ssh_grants_insertable ON firmware_ssh_grants
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY firmware_ssh_grants_updatable ON firmware_ssh_grants
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

-- The spool sweep (a timer, nobody signed in) reads every organisation's rows to decide what each spool file is.
-- It READS only: there is no write policy for it, every write it makes is under the grant's own organisation.
CREATE POLICY firmware_ssh_grants_readable_for_sweep ON firmware_ssh_grants
    FOR SELECT USING (current_setting('app.firmware_ssh_sweep', true) = 'yes');

-- Nothing deletes a grant; ending it is the only change.
REVOKE UPDATE, DELETE ON firmware_ssh_grants FROM fathom_app;
GRANT UPDATE (ended_at) ON firmware_ssh_grants TO fathom_app;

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
                                -- This file, SCP/SFTP grants.
                                'firmware_ssh_grant_issued', 'firmware_ssh_grant_ended'))
    );

ALTER TABLE chain_entries FORCE ROW LEVEL SECURITY;
