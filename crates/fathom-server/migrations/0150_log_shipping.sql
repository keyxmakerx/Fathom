-- 0150 -- the trail shipped to an organisation's own log server, and a folder's rule for who reads
-- the trail (Sign-offs card d49, approved 11 Dec 2026 with every pick as pre-selected).
--
-- Numbered 0150: the director gave this build 0150 to 0159; 0083 to 0149 belong to other threads.
--
-- A. `organisation_log_shipping`: one row per organisation, set by a Steward. Where (a host the
--    operator lists in FATHOM_LOG_SHIPPING_HOSTS, and a port), how (syslog over TLS, or HTTPS with
--    JSON to a path), how much each entry carries (`names`, `kinds`, `values`), and the log server's
--    certificate, pinned as the SHA-256 of its DER bytes when the Steward accepts it. The HTTPS
--    token is never typed or kept here: it is a vault login (ADR-0042) Fathom may use, named by
--    `credential_id` and opened from Fathom's own copy in the vault, under vault.key, for each batch
--    sent, as the Steward who chose it, each opening filed as a vault read (director's check,
--    finding 3). Turned off or deleted in the vault, it is not used again.
-- B. `log_ship_spool`: entries waiting to be sent, each sealed under a subkey of the site chain
--    key, written in the
--    transaction of the act it records. Only while the organisation's shipping is on.
-- C. `scope_trail_reading`: a folder's rule that only Draw and Steward read its designs' trail.
-- D. Two organisation-chain entry types: `log_shipping_set` and `trail_reading_set`.
--
-- One capability, `app.log_ship_custody`, opens A and B to the sending worker, as
-- `app.mail_custody` does for the mail outbox (0079). A member's own requests reach A and B through
-- the tenant policy.
--
-- **The entry-type list (D) is rewritten whole**, as every migration that adds a type does. A later
-- migration from another thread that rewrites it from a base without these two types removes them:
-- whoever combines the branches keeps the union.

-- ---------------------------------------------------------------------------
-- A. Settings
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS organisation_log_shipping (
    organisation_id  text        PRIMARY KEY REFERENCES organisations(id) ON DELETE RESTRICT,
    shipping_on      boolean     NOT NULL,
    transport        text        NOT NULL CHECK (transport IN ('syslog_tls', 'https_json')),
    host             text        NOT NULL CHECK (char_length(host) BETWEEN 1 AND 253),
    port             integer     NOT NULL CHECK (port BETWEEN 1 AND 65535),
    -- HTTPS only: the path posted to, starting with '/'.
    path             text        NOT NULL DEFAULT '' CHECK (char_length(path) <= 512),
    level            text        NOT NULL CHECK (level IN ('names', 'kinds', 'values')),
    pin_sha256       bytea       NULL CHECK (pin_sha256 IS NULL OR octet_length(pin_sha256) = 32),
    -- HTTPS only: the vault login whose password is the token. Never a copy of it.
    credential_id    text        NULL,
    set_by           text        NOT NULL REFERENCES accounts(id),
    set_at           timestamptz NOT NULL DEFAULT now(),
    last_sent_at     timestamptz NULL,
    last_try_at      timestamptz NULL,
    last_error       text        NULL CHECK (last_error IS NULL OR char_length(last_error) <= 400),
    -- Entries removed unsent: after waiting past the bound (FATHOM_LOG_SHIPPING_MAX_AGE_DAYS or
    -- FATHOM_LOG_SHIPPING_MAX_ENTRIES), or when shipping was pointed at another host or turned
    -- off; counted so the page says so.
    dropped          bigint      NOT NULL DEFAULT 0 CHECK (dropped >= 0)
);

ALTER TABLE organisation_log_shipping ENABLE ROW LEVEL SECURITY;
ALTER TABLE organisation_log_shipping FORCE ROW LEVEL SECURITY;
REVOKE DELETE, TRUNCATE ON organisation_log_shipping FROM fathom_app;

CREATE POLICY organisation_log_shipping_tenant ON organisation_log_shipping
    USING (organisation_id = current_setting('app.tenant_id', true)
           OR current_setting('app.log_ship_custody', true) = 'yes')
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
           OR current_setting('app.log_ship_custody', true) = 'yes');

-- ---------------------------------------------------------------------------
-- B. The spool
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS log_ship_spool (
    spool_seq        bigserial   PRIMARY KEY,
    organisation_id  text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    queued_at        timestamptz NOT NULL DEFAULT now(),
    body_ct          bytea       NOT NULL CHECK (octet_length(body_ct) BETWEEN 17 AND 65536),
    body_nonce       bytea       NOT NULL CHECK (octet_length(body_nonce) = 12)
);
CREATE INDEX IF NOT EXISTS log_ship_spool_org_idx ON log_ship_spool (organisation_id, spool_seq);

ALTER TABLE log_ship_spool ENABLE ROW LEVEL SECURITY;
ALTER TABLE log_ship_spool FORCE ROW LEVEL SECURITY;
REVOKE UPDATE, TRUNCATE ON log_ship_spool FROM fathom_app;

CREATE POLICY log_ship_spool_tenant ON log_ship_spool
    USING (organisation_id = current_setting('app.tenant_id', true)
           OR current_setting('app.log_ship_custody', true) = 'yes')
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
           OR current_setting('app.log_ship_custody', true) = 'yes');

GRANT USAGE ON SEQUENCE log_ship_spool_spool_seq_seq TO fathom_app;

-- ---------------------------------------------------------------------------
-- C. A folder's trail rule
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS scope_trail_reading (
    organisation_id  text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    scope_id         text        NOT NULL REFERENCES scopes(id) ON DELETE RESTRICT,
    draw_and_up      boolean     NOT NULL,
    set_by           text        NOT NULL REFERENCES accounts(id),
    set_at           timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (organisation_id, scope_id)
);

ALTER TABLE scope_trail_reading ENABLE ROW LEVEL SECURITY;
ALTER TABLE scope_trail_reading FORCE ROW LEVEL SECURITY;
REVOKE DELETE, TRUNCATE ON scope_trail_reading FROM fathom_app;

CREATE POLICY scope_trail_reading_tenant ON scope_trail_reading
    USING (organisation_id = current_setting('app.tenant_id', true))
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

-- ---------------------------------------------------------------------------
-- D. ENTRY TYPES: 0075's list plus `log_shipping_set` and `trail_reading_set` on the organisation
-- chain; mirrored by `EntryType::kinds()` in `src/chain.rs`.
-- ---------------------------------------------------------------------------
-- Combined PR 4: this list is the union of every migration's types (0075, 0091, 0100, 0150, 0170,
-- 0180), because a server that already ran later migrations runs this file late. 0190 sets the
-- same list again.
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
