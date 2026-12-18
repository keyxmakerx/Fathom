-- 0091 -- View links (#50, Sign-offs card "people-permissions-choices", pick A).
--
-- Numbered 0091: the feature-complete threads were given 0090 to 0099, and 0090 and 0091 are #50's.
--
-- Someone with no account opens a design from a link. What they see is a SNAPSHOT taken when the
-- link was made, narrowed by the same allowlist an AI key reads through (`ai_reading::shown`):
-- layout always, addresses and notes only when ticked, never passwords, the vault, history, who
-- made what, serials or anything an AI key is kept from. A link:
--
--  * exists only while a Steward of the whole organisation has allowed links (`view_link_settings`);
--    turning that off stops every link at its next open, and turning it back on revives none
--    (each link records the switch's generation it was made under);
--  * is made, listed and ended by a Steward of the design's folder; its maker can end it too;
--  * lasts 7 days by default and 30 at most (the CHECK below);
--  * is a 256-bit random token in the URL's fragment (`/view#vl_...`), stored here only as its
--    SHA-256, so neither the database nor a request line holds the link itself;
--  * puts every open on the organisation's sealed history (`view_link_opened`), and is capped at
--    `VIEW_LINK_OPENS_PER_HOUR` opens an hour so the sealed history cannot be grown at a
--    stranger's pace (`operator_read`'s argument, `chain.rs`).
--
-- The snapshot is ONE blob sealed under the organisation content key, with the organisation, the
-- link's id, the design and the epoch in the associated data. The plaintext columns are ids, times,
-- the ticks and counts.
--
-- The one read without an organisation: the open path finds a link by the hash of the token it
-- was given before it knows which organisation that is. `app.view_link_custody` opens SELECT on
-- this table and nothing else (no other table's policy names it); the server sets it, reads one
-- row by `token_hash`, clears it and pins `app.tenant_id` to that row's organisation for the
-- rest of the transaction (`view_links::open`). The one other reader is disabling an account
-- (`view_links::end_links_of_disabled_account`), which finds the organisations its links are in
-- and ends them under each one's own tenant. No SECURITY DEFINER anywhere.

CREATE TABLE IF NOT EXISTS view_link_settings (
    organisation_id text        PRIMARY KEY REFERENCES organisations(id) ON DELETE CASCADE,
    allowed         boolean     NOT NULL,
    -- Bumped on every change, so a link made while links were allowed, then off, then on again
    -- does not come back: a link opens only while its `generation` is the current one.
    generation      bigint      NOT NULL CHECK (generation >= 1),
    changed_by      text        NOT NULL REFERENCES accounts(id),
    changed_at      timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE view_link_settings ENABLE ROW LEVEL SECURITY;
ALTER TABLE view_link_settings FORCE ROW LEVEL SECURITY;
REVOKE DELETE ON view_link_settings FROM fathom_app;

CREATE POLICY view_link_settings_readable ON view_link_settings
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY view_link_settings_insertable ON view_link_settings
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                       AND changed_by = current_setting('app.account_id', true));
CREATE POLICY view_link_settings_updatable ON view_link_settings
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                    AND changed_by = current_setting('app.account_id', true));

CREATE TABLE IF NOT EXISTS view_links (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    design_id       text        NOT NULL,
    token_hash      bytea       NOT NULL UNIQUE CHECK (octet_length(token_hash) = 32),
    generation      bigint      NOT NULL CHECK (generation >= 1),
    made_by         text        NOT NULL REFERENCES accounts(id),
    made_at         timestamptz NOT NULL DEFAULT now(),
    expires_at      timestamptz NOT NULL,
    -- The version of the design the snapshot was taken from, and the ticks it was taken at.
    design_version  bigint      NOT NULL CHECK (design_version >= 1),
    addresses       boolean     NOT NULL,
    notes           boolean     NOT NULL,
    ended_at        timestamptz,
    ended_by        text        REFERENCES accounts(id),
    opens           bigint      NOT NULL DEFAULT 0 CHECK (opens >= 0),
    last_opened_at  timestamptz,
    hour_started_at timestamptz,
    hour_opens      integer     NOT NULL DEFAULT 0 CHECK (hour_opens >= 0),
    ciphertext      bytea       NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    key_epoch       integer     NOT NULL CHECK (key_epoch >= 1),
    PRIMARY KEY (organisation_id, id),
    FOREIGN KEY (design_id, organisation_id) REFERENCES designs (id, organisation_id)
        ON DELETE RESTRICT,
    -- 30 days at most (the card's ceiling), with a minute for the clock between the two reads.
    CHECK (expires_at > made_at AND expires_at <= made_at + interval '30 days 1 minute'),
    CHECK ((ended_at IS NULL) = (ended_by IS NULL))
);

CREATE INDEX IF NOT EXISTS view_links_design_idx
    ON view_links (organisation_id, design_id, made_at);

ALTER TABLE view_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE view_links FORCE ROW LEVEL SECURITY;

REVOKE DELETE, UPDATE ON view_links FROM fathom_app;
GRANT UPDATE (ended_at, ended_by, opens, last_opened_at, hour_started_at, hour_opens)
    ON view_links TO fathom_app;

CREATE POLICY view_links_readable ON view_links
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true)
                      OR current_setting('app.view_link_custody', true) = 'yes');
CREATE POLICY view_links_insertable ON view_links
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                       AND made_by = current_setting('app.account_id', true)
                       AND ended_at IS NULL AND opens = 0);
-- An end names the account ending it; the open counter is written with no account at all.
CREATE POLICY view_links_updatable ON view_links
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                    AND (ended_by IS NULL
                         OR ended_by = current_setting('app.account_id', true)));

-- An ended link stays ended: nothing clears `ended_at` once it is set.
CREATE OR REPLACE FUNCTION view_links_stay_ended() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.ended_at IS NOT NULL AND (NEW.ended_at IS DISTINCT FROM OLD.ended_at
                                     OR NEW.ended_by IS DISTINCT FROM OLD.ended_by) THEN
        RAISE EXCEPTION 'an ended view link stays ended';
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS view_links_stay_ended ON view_links;
CREATE TRIGGER view_links_stay_ended BEFORE UPDATE ON view_links
    FOR EACH ROW EXECUTE FUNCTION view_links_stay_ended();

-- A link is made now, by the database's clock, so the 30-day CHECK above bounds it from the
-- moment it was really made (an insert naming its own `made_at` cannot stretch it).
CREATE OR REPLACE FUNCTION view_links_made_now() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    NEW.made_at := now();
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS view_links_made_now ON view_links;
CREATE TRIGGER view_links_made_now BEFORE INSERT ON view_links
    FOR EACH ROW EXECUTE FUNCTION view_links_made_now();

-- The switch's generation only climbs: a link of an earlier generation never comes back.
CREATE OR REPLACE FUNCTION view_link_settings_generation_climbs() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.generation <= OLD.generation THEN
        RAISE EXCEPTION 'a view link switch''s generation only climbs';
    END IF;
    RETURN NEW;
END;
$$;

DROP TRIGGER IF EXISTS view_link_settings_generation_climbs ON view_link_settings;
CREATE TRIGGER view_link_settings_generation_climbs BEFORE UPDATE ON view_link_settings
    FOR EACH ROW EXECUTE FUNCTION view_link_settings_generation_climbs();

-- ---------------------------------------------------------------------------
-- ENTRY TYPES. 0075's list plus this file's four; mirrored by `EntryType::kinds()` in
-- `src/chain.rs`. (0090 added none.)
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
