-- 0301 -- three site entry types for the Admin console rework (ADR-0108).
--
-- `operator_request_cancelled` (ADR-0055 decision 3's cancel button), `admin_check_recorded`
-- (Health's key-file tick-off) and `security_flag_decided` (Security's "Looks fine" and "Looked
-- into it").
-- Entry-type redefinitions live in the 0300 block (wave 2 allocations), so this runs after
-- 0190 and 0300 on a new server and keeps the whole list: 0190's union, 0300's
-- `design_engine_pinned` (engine pinning, #466, which lands first), and these three, mirrored by
-- `EntryType::kinds()`. A later file that redefines the list must hold all of these.
--
-- It also gives `0015` §G's seconder fence its other half (ADR-0108 decision 9): an admin and the
-- seat they asked for are a sponsor pair, and neither seconds the other. The fence already
-- refused a seconder the requester created; it now also refuses the requester's own creator.
--
-- The migration itself reads no table, so invariant 11 does not arise: the fence reads
-- `operators` only when it fires, as `SECURITY DEFINER` with the search path pinned, as `0015`
-- §G's did. The NO FORCE / FORCE pair around chain_entries is 0075's, kept as it was.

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
                                -- 0300, the engine version a design reads with (#466).
                                'design_engine_pinned'))
    );

ALTER TABLE chain_entries FORCE ROW LEVEL SECURITY;

-- ---------------------------------------------------------------------------
-- The seconder fence, both ways round (ADR-0108 decision 9). `0015` §G's function as it was,
-- plus the clause that reads the requester's `created_by`.
-- ---------------------------------------------------------------------------
CREATE OR REPLACE FUNCTION fathom_seconder_is_independent() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $fn$
DECLARE
    seconder_created_by text;
    seconder_first_signin timestamptz;
    seconder_disabled timestamptz;
    requester_created_by text;
BEGIN
    IF NEW.seconded_by IS NULL THEN
        RETURN NEW;
    END IF;

    SELECT created_by, first_independent_signin_at, disabled_at
      INTO seconder_created_by, seconder_first_signin, seconder_disabled
      FROM operators WHERE id = NEW.seconded_by;

    IF NOT FOUND THEN
        RAISE EXCEPTION 'the seconder is not an operator (admin design 5.5)';
    END IF;

    IF seconder_disabled IS NOT NULL THEN
        RAISE EXCEPTION 'a disabled operator cannot second (admin design 5.5)';
    END IF;

    IF seconder_created_by IS NOT NULL AND seconder_created_by = NEW.requested_by THEN
        RAISE EXCEPTION
            'the seconder was created by the requester, so two ids are not two humans '
            '(admin design 5.5)';
    END IF;

    SELECT created_by INTO requester_created_by FROM operators WHERE id = NEW.requested_by;
    IF requester_created_by IS NOT NULL AND requester_created_by = NEW.seconded_by THEN
        RAISE EXCEPTION
            'the seconder asked for the requester''s seat, so two ids may be one human '
            '(ADR-0108 decision 9)';
    END IF;

    IF seconder_first_signin IS NULL THEN
        RAISE EXCEPTION
            'the seconder has no independent sign-in on record (admin design 5.5)';
    END IF;

    IF seconder_first_signin > now() - interval '7 days' THEN
        RAISE EXCEPTION
            'the seconder''s first independent sign-in is newer than the longest delay window '
            'in force (admin design 5.5)';
    END IF;

    RETURN NEW;
END
$fn$;
