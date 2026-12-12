-- 0172 -- the engine version each design reads with (ADR-0044 Rule 4, second half; the shape the
-- director accepted on 2026-12-12). Numbered from the range 0170 to 0179 this work was given.
--
--   design_engine_pins   one row per (design, engine): the version a paste into that design is
--                        read with. Set at the design's first reading that uses the engine, by
--                        whoever pasted; moved only by a Steward choosing another kept version,
--                        or by the server when a newer version destroys a secret the pinned one
--                        does not (a pin never holds back redaction: `engines::served`).
--
-- **What a pin can and cannot change.** A pasted config is read and redacted with ONE dictionary
-- (`fathom_ingest::ingest`: the gate and the binder read the same match), so the pinned version
-- is the gate as well. That is safe because a pinned version is served only while it keeps every
-- secret any version of its engine has named (`engines.secret_floor`, under that row's seal) and
-- every secret the image ships. A pin row changed behind the server's back can therefore only pick
-- another kept version that passes the same check, never a weaker gate, so it carries no seal;
-- every change to one is on the organisation's chain (`design_engine_pinned`).
--
-- Each organisation reads and writes only its own pins. The operator plane may read them, to
-- count how many designs read with each kept version (Admin > Engines shows only the counts).
-- Designs are never deleted, so RESTRICT, as 0082 does.
--
-- ENTRY TYPES, organisation chain: `design_engine_pinned` (set at a first reading, followed when a
-- newer version destroys more, or chosen by a Steward). The list is 0170's plus this one;
-- mirrored by `EntryType::kinds()` in `src/chain.rs`. NOTE for whoever combines branches: any
-- other migration that redefines `chain_entries_type_belongs_to_kind` must carry it as well.

CREATE TABLE IF NOT EXISTS design_engine_pins (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    design_id       text        NOT NULL,
    engine_id       text        NOT NULL REFERENCES engines(engine_id) ON DELETE RESTRICT,
    version         integer     NOT NULL,
    pinned_by       text        NOT NULL REFERENCES accounts(id),
    pinned_at       timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organisation_id, design_id, engine_id),
    FOREIGN KEY (design_id, organisation_id) REFERENCES designs (id, organisation_id)
        ON DELETE RESTRICT,
    FOREIGN KEY (engine_id, version) REFERENCES engine_versions (engine_id, version)
        ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS design_engine_pins_version_idx
    ON design_engine_pins (engine_id, version);

ALTER TABLE design_engine_pins ENABLE ROW LEVEL SECURITY;
ALTER TABLE design_engine_pins FORCE  ROW LEVEL SECURITY;

REVOKE DELETE ON design_engine_pins FROM fathom_app;
REVOKE UPDATE ON design_engine_pins FROM fathom_app;
GRANT UPDATE (version, pinned_by, pinned_at) ON design_engine_pins TO fathom_app;

CREATE POLICY design_engine_pins_readable ON design_engine_pins
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true)
                      OR current_setting('app.operator_custody', true) = 'yes');
CREATE POLICY design_engine_pins_insertable ON design_engine_pins
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                           AND pinned_by = current_setting('app.account_id', true));
CREATE POLICY design_engine_pins_updatable ON design_engine_pins
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                        AND pinned_by = current_setting('app.account_id', true));

-- ---------------------------------------------------------------------------
-- ENTRY TYPES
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
                                -- 0170.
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
                                -- 0172.
                                'design_engine_pinned'))
    );

ALTER TABLE chain_entries FORCE ROW LEVEL SECURITY;
