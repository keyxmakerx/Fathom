-- 0180 -- discovery and live status (ADR-0089 §9.3 and §9.4; sign-off research-discovery-status,
-- #56 A and #58 A, the owner, 11 December 2026). Numbers 0180 to 0189 were given to this work by
-- the director thread; this file uses 0180.
--
-- A. SOURCES. A monitoring system Fathom reads, Zabbix first: a Steward adds it under Steward ›
--   Device reading › Sources with its address (inside a listed range), port, API path, the name
--   its certificate carries, a CA to trust for it, and a vault login (an API token, read-only) by
--   id. Like the ranges in `organisation_device_read`, these are the organisation's settings and
--   sit in the clear; the token never does, it stays in the vault. A removed source keeps its row
--   (`removed_at`), so the history that names it still resolves.
--
-- B. A SOURCE'S HOST LIST is a reading like a device's: `device_readings.kind` gains `source`,
--   with `element_id` `source:<id>`, sealed and kept the same way (`src/device_reading.rs`).
--   The up/down status (#58) is never stored: it is read when asked and held in memory.
--
-- C. THE FOUND LIST'S CHOICES, per design: which source and host groups it reads, and the finds
--   someone hid or ignored. One sealed row per design, under the device-reading key, so the
--   addresses and MACs named there are never in the clear.
--
-- D. ENTRY TYPES: 0075's list plus `device_read_source_set` and `device_read_swept`. Whichever
--   migration merges after this must carry them forward.
--
-- Nothing here reads an existing table, so invariant 11 (forced row-level security in a
-- migration's reads) does not arise; the NO FORCE / FORCE pair around chain_entries below is
-- 0075's, kept as it was.

-- ---------------------------------------------------------------------------
-- A. device_read_sources
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS device_read_sources (
    organisation_id  text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id               text        NOT NULL CHECK (char_length(id) = 26),
    system           text        NOT NULL CHECK (system IN ('zabbix')),
    name             text        NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    address          text        NOT NULL CHECK (char_length(address) BETWEEN 2 AND 45),
    port             integer     NOT NULL CHECK (port BETWEEN 1 AND 65535),
    path             text        NOT NULL CHECK (char_length(path) BETWEEN 1 AND 200),
    tls_name         text        NULL CHECK (char_length(tls_name) BETWEEN 1 AND 253),
    ca_pem           text        NULL CHECK (char_length(ca_pem) BETWEEN 1 AND 65536),
    login            text        NOT NULL CHECK (char_length(login) = 26),
    added_by         text        NOT NULL REFERENCES accounts(id),
    added_at         timestamptz NOT NULL DEFAULT now(),
    removed_by       text        NULL REFERENCES accounts(id),
    removed_at       timestamptz NULL,
    PRIMARY KEY (organisation_id, id)
);

ALTER TABLE device_read_sources ENABLE ROW LEVEL SECURITY;
ALTER TABLE device_read_sources FORCE ROW LEVEL SECURITY;
REVOKE DELETE, TRUNCATE, UPDATE ON device_read_sources FROM fathom_app;
GRANT UPDATE (removed_by, removed_at) ON device_read_sources TO fathom_app;

CREATE POLICY device_read_sources_tenant ON device_read_sources
    USING (organisation_id = current_setting('app.tenant_id', true))
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

-- ---------------------------------------------------------------------------
-- B. device_readings.kind gains `source`
-- ---------------------------------------------------------------------------
ALTER TABLE device_readings
    DROP CONSTRAINT IF EXISTS device_readings_kind_check;

ALTER TABLE device_readings
    ADD CONSTRAINT device_readings_kind_check
    CHECK (kind IN ('device', 'macarp', 'config', 'source'));

-- ---------------------------------------------------------------------------
-- C. device_read_found
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS device_read_found (
    organisation_id  text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    design_id        text        NOT NULL CHECK (char_length(design_id) = 26),
    key_epoch        integer     NOT NULL,
    sealed           bytea       NOT NULL CHECK (octet_length(sealed) BETWEEN 17 AND 1048576),
    nonce            bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    set_by           text        NOT NULL REFERENCES accounts(id),
    set_at           timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organisation_id, design_id)
);

ALTER TABLE device_read_found ENABLE ROW LEVEL SECURITY;
ALTER TABLE device_read_found FORCE ROW LEVEL SECURITY;
REVOKE DELETE, TRUNCATE ON device_read_found FROM fathom_app;

CREATE POLICY device_read_found_tenant ON device_read_found
    USING (organisation_id = current_setting('app.tenant_id', true))
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

-- ---------------------------------------------------------------------------
-- D. ENTRY TYPES. 0075's list, 0100's two passkey types, plus this file's two; mirrored by `EntryType::kinds()` in
-- `src/chain.rs`.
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
                                -- This file.
                                'device_read_source_set', 'device_read_swept'))
    );

ALTER TABLE chain_entries FORCE ROW LEVEL SECURITY;
