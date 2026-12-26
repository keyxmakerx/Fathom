//! Migrations: the machinery for changing the schema.
//!
//! Every file in `migrations/` is embedded and applied in order, each once:
//! any version not yet recorded in the migrations table runs, so a gap left by
//! a branch still in flight is filled when it lands. The first migration
//! creates that table (`migrations/0001_migrations_table.sql`).
//!
//! # Why the files are embedded rather than read from disk
//!
//! `43` §5.4's container runs with a read-only filesystem. A migration runner
//! that reads a directory at startup either needs that directory mounted — one
//! more thing to get wrong in a deployment — or silently applies nothing when
//! the mount is missing, which is the worst of the three outcomes. `include_str!`
//! makes the migrations part of the binary, so the binary and its schema cannot
//! disagree.

use std::fmt;

use tokio_postgres::Client;

/// One migration, embedded at compile time.
pub struct Migration {
    pub version: i32,
    pub name: &'static str,
    pub sql: &'static str,
}

/// Every migration, in order. **Adding one here is the only way to add one.**
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "0001_migrations_table.sql",
        sql: include_str!("../migrations/0001_migrations_table.sql"),
    },
    Migration {
        version: 2,
        name: "0002_identity_and_scope.sql",
        sql: include_str!("../migrations/0002_identity_and_scope.sql"),
    },
    Migration {
        version: 3,
        name: "0003_write_side_isolation.sql",
        sql: include_str!("../migrations/0003_write_side_isolation.sql"),
    },
    Migration {
        version: 4,
        name: "0004_principals.sql",
        sql: include_str!("../migrations/0004_principals.sql"),
    },
    Migration {
        version: 5,
        name: "0005_planes.sql",
        sql: include_str!("../migrations/0005_planes.sql"),
    },
    Migration {
        version: 6,
        name: "0006_runtime_role.sql",
        sql: include_str!("../migrations/0006_runtime_role.sql"),
    },
    Migration {
        version: 7,
        name: "0007_key_hierarchy_and_designs.sql",
        sql: include_str!("../migrations/0007_key_hierarchy_and_designs.sql"),
    },
    Migration {
        version: 8,
        name: "0008_append_only_fence_and_chain_master.sql",
        sql: include_str!("../migrations/0008_append_only_fence_and_chain_master.sql"),
    },
    Migration {
        version: 9,
        name: "0009_chains_at_three_levels.sql",
        sql: include_str!("../migrations/0009_chains_at_three_levels.sql"),
    },
    Migration {
        version: 10,
        name: "0010_entry_type_belongs_to_kind.sql",
        sql: include_str!("../migrations/0010_entry_type_belongs_to_kind.sql"),
    },
    Migration {
        version: 11,
        name: "0011_authority.sql",
        sql: include_str!("../migrations/0011_authority.sql"),
    },
    Migration {
        version: 12,
        name: "0012_authority_corrections.sql",
        sql: include_str!("../migrations/0012_authority_corrections.sql"),
    },
    Migration {
        version: 13,
        name: "0013_sessions.sql",
        sql: include_str!("../migrations/0013_sessions.sql"),
    },
    Migration {
        version: 14,
        name: "0014_session_hardening.sql",
        sql: include_str!("../migrations/0014_session_hardening.sql"),
    },
    Migration {
        version: 15,
        name: "0015_operator_console.sql",
        sql: include_str!("../migrations/0015_operator_console.sql"),
    },
    Migration {
        version: 17,
        name: "0017_firmware_staging.sql",
        sql: include_str!("../migrations/0017_firmware_staging.sql"),
    },
    // 0016 does not exist: see `0015_operator_console.sql` section B2 for why
    // the number was retired rather than reused, and
    // `docs/archive/2026-09-21-adr-0055-build-contracts.md` for why these
    // three start at 18 rather than at the number ADR-0055's prose uses.
    Migration {
        version: 18,
        name: "0018_credentials.sql",
        sql: include_str!("../migrations/0018_credentials.sql"),
    },
    Migration {
        version: 19,
        name: "0019_operator_account_binding.sql",
        sql: include_str!("../migrations/0019_operator_account_binding.sql"),
    },
    Migration {
        version: 20,
        name: "0020_console_placement.sql",
        sql: include_str!("../migrations/0020_console_placement.sql"),
    },
    Migration {
        version: 21,
        name: "0021_operator_seat_hold.sql",
        sql: include_str!("../migrations/0021_operator_seat_hold.sql"),
    },
    // ADR-0055 stream (a). Appended at the END of this list so the other two
    // streams' additions land beside it; if stream (b) also lands a 22,
    // renumber one of the two — see 0022's own MERGE NOTE.
    Migration {
        version: 22,
        name: "0022_setup_token_subject.sql",
        sql: include_str!("../migrations/0022_setup_token_subject.sql"),
    },
    // ADR-0055 stream (b).
    Migration {
        version: 23,
        name: "0023_operator_quorum_and_the_operator_key.sql",
        sql: include_str!("../migrations/0023_operator_quorum_and_the_operator_key.sql"),
    },
    // ADR-0055 fix (a): `recover_operator` retires the lost browser's key,
    // which needs a privilege `0015` §I deliberately took away and said would
    // come back in a migration somebody had to write down.
    Migration {
        version: 24,
        name: "0024_operator_key_retirement.sql",
        sql: include_str!("../migrations/0024_operator_key_retirement.sql"),
    },
    // ADR-0055 fix (S3), the credential plane. **24 is left free on purpose**:
    // the fix stream working on the operator plane lands one there, and a
    // migration's number is its apply order, so these two must not collide.
    // If 24 is absent when this merges, the lead renumbers this file rather
    // than leaving a hole -- `migrate::run`'s gate is the ORDER of this list
    // and the checksum of each file, not a dense sequence (0016 is already
    // missing, see the note above).
    Migration {
        version: 25,
        name: "0025_credential_seal.sql",
        sql: include_str!("../migrations/0025_credential_seal.sql"),
    },
    // ADR-0055 decision 1, applied to a deployment that started before it:
    // `OperatorStore::adopt_first_operator_from_install` records the adoption
    // with a site entry type this constraint has to allow.
    Migration {
        version: 26,
        name: "0026_operator_adoption.sql",
        sql: include_str!("../migrations/0026_operator_adoption.sql"),
    },
    // ADR-0057 decision 2: `sessions.totp_verified_at`, so an operator
    // sign-in can tell how stale the account session endorsing it is.
    Migration {
        version: 27,
        name: "0027_operator_signin_needs_the_account.sql",
        sql: include_str!("../migrations/0027_operator_signin_needs_the_account.sql"),
    },
    // ADR-0057 decisions 4, 6 and 7: the reload, the grace token and the
    // bound address.
    Migration {
        version: 28,
        name: "0028_session_reload_hardening.sql",
        sql: include_str!("../migrations/0028_session_reload_hardening.sql"),
    },
    // ADR-0057 decision 8: the browser label on a signed-in session.
    Migration {
        version: 29,
        name: "0029_signed_in_browsers.sql",
        sql: include_str!("../migrations/0029_signed_in_browsers.sql"),
    },
    // ADR-0060 step 3b: encrypted design names.
    Migration {
        version: 30,
        name: "0030_design_names.sql",
        sql: include_str!("../migrations/0030_design_names.sql"),
    },
    // ADR-0061 round 10: files on docs, sealed under the design key.
    Migration {
        version: 31,
        name: "0031_design_files.sql",
        sql: include_str!("../migrations/0031_design_files.sql"),
    },
    // Docs files follow-up: delete for good.
    Migration {
        version: 33,
        name: "0033_design_files_delete.sql",
        sql: include_str!("../migrations/0033_design_files_delete.sql"),
    },
    // ADR-0063: live co-editing storage and its NOTIFY triggers.
    Migration {
        version: 34,
        name: "0034_live_co_editing.sql",
        sql: include_str!("../migrations/0034_live_co_editing.sql"),
    },
    // ADR-0062: organisation-wide custom-field definitions.
    Migration {
        version: 35,
        name: "0035_field_definitions.sql",
        sql: include_str!("../migrations/0035_field_definitions.sql"),
    },
    // Cable corrections from the floor.
    Migration {
        version: 36,
        name: "0036_cable_corrections.sql",
        sql: include_str!("../migrations/0036_cable_corrections.sql"),
    },
    // Steward-issued invitations, "Waiting for you" and batch confirm.
    Migration {
        version: 37,
        name: "0037_steward_invitations.sql",
        sql: include_str!("../migrations/0037_steward_invitations.sql"),
    },
    // Firmware images may name their platform and release.
    Migration {
        version: 38,
        name: "0038_firmware_platform_version.sql",
        sql: include_str!("../migrations/0038_firmware_platform_version.sql"),
    },
    // A steward adds a person and they are in at once (ADR-0065).
    Migration {
        version: 39,
        name: "0039_added_at_once.sql",
        sql: include_str!("../migrations/0039_added_at_once.sql"),
    },
    // A practice space for the person who runs the server (ADR-0069).
    Migration {
        version: 40,
        name: "0040_practice_spaces.sql",
        sql: include_str!("../migrations/0040_practice_spaces.sql"),
    },
    // "Type it yourself": a teaching setting per member (sign-off card r30-nocopy).
    Migration {
        version: 41,
        name: "0041_type_it_yourself.sql",
        sql: include_str!("../migrations/0041_type_it_yourself.sql"),
    },
    // The password vault, Mode A, in its own schema (ADR-0071).
    Migration {
        version: 42,
        name: "0042_vault.sql",
        sql: include_str!("../migrations/0042_vault.sql"),
    },
    // Logins Fathom itself can use: the vault's Mode B (ADR-0071 part two).
    Migration {
        version: 43,
        name: "0043_vault_fathom.sql",
        sql: include_str!("../migrations/0043_vault_fathom.sql"),
    },
    Migration {
        version: 44,
        name: "0044_vault_breach.sql",
        sql: include_str!("../migrations/0044_vault_breach.sql"),
    },
    // Outside vaults, per person (ADR-0071 part four).
    Migration {
        version: 45,
        name: "0045_vault_outside.sql",
        sql: include_str!("../migrations/0045_vault_outside.sql"),
    },
    // AI access keys: a person's AI reads as them, and recommends (ADR-0072).
    Migration {
        version: 46,
        name: "0046_ai_access_keys.sql",
        sql: include_str!("../migrations/0046_ai_access_keys.sql"),
    },
    // Delinea Secret Server, the second kind of outside vault.
    Migration {
        version: 47,
        name: "0047_vault_delinea.sql",
        sql: include_str!("../migrations/0047_vault_delinea.sql"),
    },
    // Passbolt, the third kind of outside vault, and a connection that waits for its folder.
    Migration {
        version: 48,
        name: "0048_vault_passbolt.sql",
        sql: include_str!("../migrations/0048_vault_passbolt.sql"),
    },
    // A person may change their own name.
    Migration {
        version: 49,
        name: "0049_account_name.sql",
        sql: include_str!("../migrations/0049_account_name.sql"),
    },
    // A folder says what kind of place it is, and whether it is a hub (ADR-0074).
    Migration {
        version: 50,
        name: "0050_scope_place.sql",
        sql: include_str!("../migrations/0050_scope_place.sql"),
    },
    // A steward moves a design into another folder, and the move is filed (ADR-0074).
    Migration {
        version: 51,
        name: "0051_design_moved.sql",
        sql: include_str!("../migrations/0051_design_moved.sql"),
    },
    // Custom fields on a spare: definitions may apply to `part` (ADR-0076).
    Migration {
        version: 52,
        name: "0052_field_part.sql",
        sql: include_str!("../migrations/0052_field_part.sql"),
    },
    // Which AI account a connection uses, as its owner gave it.
    Migration {
        version: 53,
        name: "0053_ai_key_account.sql",
        sql: include_str!("../migrations/0053_ai_key_account.sql"),
    },
    // May an AI connection change designs: the organisation's tick and the connection's.
    Migration {
        version: 54,
        name: "0054_ai_may_change.sql",
        sql: include_str!("../migrations/0054_ai_may_change.sql"),
    },
    // Which changes to a design an AI connection made, for History and the limits.
    Migration {
        version: 55,
        name: "0055_ai_design_changes.sql",
        sql: include_str!("../migrations/0055_ai_design_changes.sql"),
    },
    // A steward switches Termix off, for everyone or for one person (ADR-0078 decision 6).
    Migration {
        version: 56,
        name: "0056_termix_access.sql",
        sql: include_str!("../migrations/0056_termix_access.sql"),
    },
    // What an AI may do, by kind of work: the admin's ceiling, the organisation's levels,
    // folder rules, the only kinds and fields, limits, and the connection's own levels.
    Migration {
        version: 57,
        name: "0057_ai_work.sql",
        sql: include_str!("../migrations/0057_ai_work.sql"),
    },
    // The estate index: search and Inventory across every design (ADR-0079).
    Migration {
        version: 58,
        name: "0058_estate_index.sql",
        sql: include_str!("../migrations/0058_estate_index.sql"),
    },
    // A firmware image's SHA-512, and the weekly re-check of every stored image (r62).
    Migration {
        version: 59,
        name: "0059_firmware_recheck.sql",
        sql: include_str!("../migrations/0059_firmware_recheck.sql"),
    },
    // Retiring a firmware image: the file goes, the record stays (r62).
    Migration {
        version: 60,
        name: "0060_firmware_retire.sql",
        sql: include_str!("../migrations/0060_firmware_retire.sql"),
    },
    // An MD5 beside the other two hashes, for vendors that publish nothing better (r62, r70).
    Migration {
        version: 61,
        name: "0061_firmware_md5.sql",
        sql: include_str!("../migrations/0061_firmware_md5.sql"),
    },
    // Firmware's limits on the Admin and Steward pages, sealed and audited (r71).
    Migration {
        version: 62,
        name: "0062_firmware_settings.sql",
        sql: include_str!("../migrations/0062_firmware_settings.sql"),
    },
    // Fetch from Termix, off unless a steward turns it on (ADR-0080 decision 9).
    Migration {
        version: 63,
        name: "0063_termix_fetch.sql",
        sql: include_str!("../migrations/0063_termix_fetch.sql"),
    },
    // The Work tab: plans and issues in the estate index, and Fathom numbers (r74).
    Migration {
        version: 64,
        name: "0064_work.sql",
        sql: include_str!("../migrations/0064_work.sql"),
    },
    // The IP plan store: sealed records, unique space and allocation keys (ADR-0083).
    Migration {
        version: 65,
        name: "0065_ipam.sql",
        sql: include_str!("../migrations/0065_ipam.sql"),
    },
    // Teams: a third kind of principal and the signed log of team acts (ADR-0081).
    Migration {
        version: 66,
        name: "0066_teams.sql",
        sql: include_str!("../migrations/0066_teams.sql"),
    },
    // Device reading switched on by a Steward, and its management ranges (ADR-0082 §4.4).
    Migration {
        version: 67,
        name: "0067_device_read.sql",
        sql: include_str!("../migrations/0067_device_read.sql"),
    },
    // The estate index's terms by element, so a design's rebuild does not read every term in
    // the organisation once per row it deletes (ADR-0089 §8.4). Version 68 was left free for
    // it while it waited; every unrecorded version is applied, so a database that already has
    // 69 and later still gets it.
    Migration {
        version: 68,
        name: "0068_estate_terms_by_element.sql",
        sql: include_str!("../migrations/0068_estate_terms_by_element.sql"),
    },
    // The Firmware capability, between Draw and Steward (sign-off r95).
    Migration {
        version: 69,
        name: "0069_firmware_capability.sql",
        sql: include_str!("../migrations/0069_firmware_capability.sql"),
    },
    // A cleaned firmware file name keeps the original (sign-off r95 follow-up).
    Migration {
        version: 70,
        name: "0070_firmware_renamed_from.sql",
        sql: include_str!("../migrations/0070_firmware_renamed_from.sql"),
    },
    // Team roles with a title and powers a root Steward sets (ADR-0081, card r102 v2).
    Migration {
        version: 71,
        name: "0071_team_roles.sql",
        sql: include_str!("../migrations/0071_team_roles.sql"),
    },
    // Plans a folder asks to be approved before they start (card r102-plan-approval v2).
    Migration {
        version: 72,
        name: "0072_plan_approvals.sql",
        sql: include_str!("../migrations/0072_plan_approvals.sql"),
    },
    // Reading a device: confirmed engines, readings and dismissals (ADR-0082; r90, r100).
    Migration {
        version: 73,
        name: "0073_device_readings.sql",
        sql: include_str!("../migrations/0073_device_readings.sql"),
    },
    // The system account: the actor of a change the server makes itself (sign-off r107).
    Migration {
        version: 74,
        name: "0074_system_account.sql",
        sql: include_str!("../migrations/0074_system_account.sql"),
    },
    // Orders: order types, orders and each order's history (ADR-0084 piece 2; r103, r105).
    Migration {
        version: 75,
        name: "0075_orders.sql",
        sql: include_str!("../migrations/0075_orders.sql"),
    },
    // Faceplate templates and each person's Cables list, sealed (sign-off r114).
    Migration {
        version: 76,
        name: "0076_templates_and_cable_views.sql",
        sql: include_str!("../migrations/0076_templates_and_cable_views.sql"),
    },
    // Reading a device over SSH: host keys beside engine ids, and a `config` reading (ADR-0082).
    // Written as 0076; renumbered 0077 when combined, as 0076 went to templates and Cables lists.
    Migration {
        version: 77,
        name: "0077_device_read_ssh.sql",
        sql: include_str!("../migrations/0077_device_read_ssh.sql"),
    },
    // A wait after a device refuses a login, so repeated presses cannot lock its account
    // (sign-off r117, finding 10).
    Migration {
        version: 78,
        name: "0078_device_read_refusals.sql",
        sql: include_str!("../migrations/0078_device_read_refusals.sql"),
    },
    // The mail outbox: written with the act that causes a mail, sent later by a worker
    // (ADR-0085 decision 7, the alpha card's Mail, 2026-11-14).
    Migration {
        version: 79,
        name: "0079_mail_outbox.sql",
        sql: include_str!("../migrations/0079_mail_outbox.sql"),
    },
    // The overdue clock's action on an order (ADR-0084 decision 11). 0079 is the mail outbox's,
    // on its own branch.
    Migration {
        version: 80,
        name: "0080_order_overdue.sql",
        sql: include_str!("../migrations/0080_order_overdue.sql"),
    },
    // The overdue clock on a timer too, reading only each order's next due time (ADR-0092).
    Migration {
        version: 81,
        name: "0081_order_clock.sql",
        sql: include_str!("../migrations/0081_order_clock.sql"),
    },
    // Verify: counts and their scans, sealed, shaped like cable corrections (ADR-0094). Numbered
    // 0082: 0079 to 0081 belong to PRs still open.
    Migration {
        version: 82,
        name: "0082_verify_counts.sql",
        sql: include_str!("../migrations/0082_verify_counts.sql"),
    },
    // Which organisations a session has opened, so a Steward sees and ends only those (#50, #86).
    // Numbered 0090: the feature-complete threads were given 0090 to 0099.
    Migration {
        version: 90,
        name: "0090_session_organisations.sql",
        sql: include_str!("../migrations/0090_session_organisations.sql"),
    },
    Migration {
        version: 91,
        name: "0091_view_links.sql",
        sql: include_str!("../migrations/0091_view_links.sql"),
    },
    Migration {
        version: 100,
        name: "0100_passkeys.sql",
        sql: include_str!("../migrations/0100_passkeys.sql"),
    },
    // Inventory views shared with the organisation (INV-1), shaped like 0076's templates.
    // Numbered 0105: 0083 to 0104 are left for the threads working beside this one.
    Migration {
        version: 105,
        name: "0105_shared_views.sql",
        sql: include_str!("../migrations/0105_shared_views.sql"),
    },
    // Receive and Unsorted: things taken in that the design does not hold yet, and up to two
    // photos each, sealed (ADR-0094 decision 10; VER-5). 0120 to 0124 were given to Verify so
    // parallel branches do not collide.
    Migration {
        version: 120,
        name: "0120_unsorted.sql",
        sql: include_str!("../migrations/0120_unsorted.sql"),
    },
    // Wi-Fi networks become rows of the estate index (MOD-10). Numbered 0125, the range MODEL-GAPS
    // gives the model-gap work, so a parallel branch's migration never takes the same number.
    Migration {
        version: 125,
        name: "0125_estate_wifi_rows.sql",
        sql: include_str!("../migrations/0125_estate_wifi_rows.sql"),
    },
    // An AI's ideas for the IP plan (MOD-3; sign-off r-model-gaps-build, r-ipam-ideas). 0133 to
    // 0135 were given to the IP plan thread.
    Migration {
        version: 133,
        name: "0133_ai_ipam_ideas.sql",
        sql: include_str!("../migrations/0133_ai_ipam_ideas.sql"),
    },
    // Notices by mail: a person's address and choices, the digest, new-place sign-ins, a
    // Steward's titles switch (ADR-0085 part two, ADR-0106). 0136 to 0138 were given to this work
    // by the director thread.
    Migration {
        version: 136,
        name: "0136_mail_notices.sql",
        sql: include_str!("../migrations/0136_mail_notices.sql"),
    },
    // A folder's hard stop on clashing work, and change freezes (ADR-0107; #315, #316). The
    // director gave this work 0139 to 0141.
    Migration {
        version: 139,
        name: "0139_plan_stops.sql",
        sql: include_str!("../migrations/0139_plan_stops.sql"),
    },
    // Decided cable corrections are cleared a year after their decision (#126).
    Migration {
        version: 145,
        name: "0145_correction_sweep.sql",
        sql: include_str!("../migrations/0145_correction_sweep.sql"),
    },
    // Each saved version names the last batch it carries, so History reads a save's changes
    // without downloading it (#140).
    Migration {
        version: 146,
        name: "0146_payload_batch_tail.sql",
        sql: include_str!("../migrations/0146_payload_batch_tail.sql"),
    },
    // The trail shipped to an organisation's own log server, and a folder's trail rule (sign-off
    // d49). Numbered 0150: the director gave this build 0150 to 0159.
    Migration {
        version: 150,
        name: "0150_log_shipping.sql",
        sql: include_str!("../migrations/0150_log_shipping.sql"),
    },
    // Organisation-wide tags and each design's tags in the estate index (sign-off d86). Numbered
    // 0160: the director gave this build 0160 to 0169.
    Migration {
        version: 160,
        name: "0160_organisation_tags.sql",
        sql: include_str!("../migrations/0160_organisation_tags.sql"),
    },
    // Engines as signed data packs and the operator's trusted author keys (ADR-0044 Phase 5,
    // card research-engines-pastes). Numbered from the range 0170 to 0179 this work was given.
    Migration {
        version: 170,
        name: "0170_engines.sql",
        sql: include_str!("../migrations/0170_engines.sql"),
    },
    // Every version of an engine kept, and the version each design reads with (ADR-0044 Rule 4,
    // second half).
    Migration {
        version: 171,
        name: "0171_engine_versions.sql",
        sql: include_str!("../migrations/0171_engine_versions.sql"),
    },
    Migration {
        version: 172,
        name: "0172_design_engine_pins.sql",
        sql: include_str!("../migrations/0172_design_engine_pins.sql"),
    },
    // Discovery and live status: Zabbix sources, a source's host list as a reading, the Found
    // list's choices per design (ADR-0089 §9.3; sign-off research-discovery-status). 0180 to
    // 0189 were given to this work by the director thread.
    Migration {
        version: 180,
        name: "0180_discovery_status.sql",
        sql: include_str!("../migrations/0180_discovery_status.sql"),
    },
    // Every chain entry type in one list, applied after every migration that redefines it
    // (combined PR 4): 0100 and 0180 each held 0075's list plus their own.
    Migration {
        version: 190,
        name: "0190_entry_types_union.sql",
        sql: include_str!("../migrations/0190_entry_types_union.sql"),
    },
    // A view shared with one design (d48): an index for its list. 0200 to 0209 are this build's.
    Migration {
        version: 200,
        name: "0200_design_shared_views.sql",
        sql: include_str!("../migrations/0200_design_shared_views.sql"),
    },
    // The estate overview: a folder's spot and serving hub, and connection points in the estate
    // index (ADR-0095). Numbered 0210: the director gave this build 0210 to 0219.
    Migration {
        version: 210,
        name: "0210_estate_overview.sql",
        sql: include_str!("../migrations/0210_estate_overview.sql"),
    },
    // Proxmox over its API: certificates beside host keys, and a `proxmox` reading (ADR-0103).
    // Numbered from 0220: the director gave this build 0220 to 0229.
    Migration {
        version: 220,
        name: "0220_device_read_proxmox.sql",
        sql: include_str!("../migrations/0220_device_read_proxmox.sql"),
    },
    // The organisation's drawn models and their signatures, sealed, insert only (d62, ADR-0101).
    // Numbered 0240 from the director's block for this build thread.
    Migration {
        version: 240,
        name: "0240_drawn_models.sql",
        sql: include_str!("../migrations/0240_drawn_models.sql"),
    },
    // 0190's chain entry types plus `design_engine_pinned` (0172's pins), run after 0190 so the
    // union does not drop it on a new server.
    Migration {
        version: 300,
        name: "0300_entry_types_pins.sql",
        sql: include_str!("../migrations/0300_entry_types_pins.sql"),
    },
    // The Admin console rework's three site entry types (ADR-0108), in the 0300 block where
    // every entry-type redefinition now lives.
    Migration {
        version: 301,
        name: "0301_admin_console_entry_types.sql",
        sql: include_str!("../migrations/0301_admin_console_entry_types.sql"),
    },
    // Cable corrections: the entry types for a send and a dismissal (#126), as the union of
    // every earlier list. Entry-type lists live in the 0300 block so they apply after 0190.
    Migration {
        version: 302,
        name: "0302_correction_entry_types.sql",
        sql: include_str!("../migrations/0302_correction_entry_types.sql"),
    },
    // A fifth kind of AI work, drafting documents (sign-off ai-drafts): the work check widens
    // from four entries to four or five; a row from before reads `docs` as Ideas.
    Migration {
        version: 303,
        name: "0303_ai_work_docs.sql",
        sql: include_str!("../migrations/0303_ai_work_docs.sql"),
    },
    // Who holds which order job, in the clear, so an AI's my_work finds a person's held jobs in
    // SQL instead of replaying every order they ever touched (issue #513).
    Migration {
        version: 304,
        name: "0304_order_job_holds.sql",
        sql: include_str!("../migrations/0304_order_job_holds.sql"),
    },
    // An AI's ideas for the IP plan can change or release a record (sign-off ai-ip-plan, 0305;
    // 0304 belongs to the orders work).
    Migration {
        version: 305,
        name: "0305_ai_ipam_idea_changes.sql",
        sql: include_str!("../migrations/0305_ai_ipam_idea_changes.sql"),
    },
    // An AI may suggest a VLAN group to add (sign-off ai-ip-first-fill, Q1).
    Migration {
        version: 306,
        name: "0306_ai_ipam_idea_vlan_group.sql",
        sql: include_str!("../migrations/0306_ai_ipam_idea_vlan_group.sql"),
    },
    // Firmware downloads belong to a started maintenance: windows, and URLs limited to listed addresses.
    Migration {
        version: 307,
        name: "0307_firmware_windows.sql",
        sql: include_str!("../migrations/0307_firmware_windows.sql"),
    },
    // A log server shipping no longer goes to still gets what waited for it, for a bounded time
    // (security audit of 21 Dec 2026, finding 5), and the addresses each design draws are indexed
    // (finding 3). 0307 belongs to the firmware work.
    Migration {
        version: 308,
        name: "0308_security_audit_fixes.sql",
        sql: include_str!("../migrations/0308_security_audit_fixes.sql"),
    },
    // A long drawn range is indexed as every address in it, so the index is built again.
    Migration {
        version: 309,
        name: "0309_estate_ranges.sql",
        sql: include_str!("../migrations/0309_estate_ranges.sql"),
    },
    // An AI's note on an order job, words only (sign-off ai-drafts-2, order mode A).
    Migration {
        version: 310,
        name: "0310_ai_order_notes.sql",
        sql: include_str!("../migrations/0310_ai_order_notes.sql"),
    },
    // Zabbix source rows sealed; rows from before are sealed once at start-up (#579).
    Migration {
        version: 312,
        name: "0312_source_seal.sql",
        sql: include_str!("../migrations/0312_source_seal.sql"),
    },
    // NetBird hosts a Steward lets Fathom read, and the public-host setting (ADR-0114).
    Migration {
        version: 335,
        name: "0335_netbird_hosts.sql",
        sql: include_str!("../migrations/0335_netbird_hosts.sql"),
    },
    // Prometheus and Alertmanager sources a Steward lets Fathom read (ADR-0115).
    Migration {
        version: 345,
        name: "0345_monitor_sources.sql",
        sql: include_str!("../migrations/0345_monitor_sources.sql"),
    },
];

/// A cheap checksum over a migration's bytes.
///
/// **Not a security control and not claimed as one.** It exists to notice an
/// already-applied migration having been edited, which is a mistake people make
/// and which silently produces two databases with different schemas. A real
/// digest would mean a cryptographic dependency in a crate that has no other
/// use for one; `deps/decisions/` would carry a record whose stated job was
/// "detect a typo".
pub fn checksum(sql: &str) -> i64 {
    // FNV-1a, 64-bit, taken to i64 because Postgres has no unsigned types.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in sql.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    hash as i64
}

/// What went wrong applying migrations.
#[derive(Debug)]
pub enum MigrateError {
    /// The database refused something.
    Database(tokio_postgres::Error),
    /// A migration already recorded as applied does not match the file that is
    /// embedded now.
    Changed {
        version: i32,
        recorded_len: i32,
        embedded_len: i32,
        recorded_checksum: i64,
        embedded_checksum: i64,
    },
}

impl fmt::Display for MigrateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(e) => write!(f, "the database refused a migration: {e}"),
            Self::Changed {
                version,
                recorded_len,
                embedded_len,
                recorded_checksum,
                embedded_checksum,
            } => write!(
                f,
                "migration {version} was applied from a file of {recorded_len} bytes with \
                 checksum {recorded_checksum}, and the embedded one is {embedded_len} bytes with \
                 checksum {embedded_checksum}. An applied migration has been edited. Fix it \
                 forward with a new migration; do not edit this one back."
            ),
        }
    }
}

impl std::error::Error for MigrateError {}

impl From<tokio_postgres::Error> for MigrateError {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Database(e)
    }
}

/// A fixed advisory-lock key, arbitrary but stable, so two processes racing to
/// migrate a fresh database serialise instead of both attempting the same
/// `CREATE TABLE`. Only matters the first time a database is migrated: once
/// `_fathom_migrations` records a version, every later caller sees it recorded
/// and skips straight past. Spelled out because the repository layer's tests
/// are the first thing in this crate to run several process-separate test
/// binaries against one freshly created database at once.
///
/// **Public so a test can hold it.** `pg_advisory_lock` is session-level and
/// re-entrant within one session, so a test that takes this lock on the very
/// client it then passes to [`run`] serialises itself against every other
/// session's migration attempt without deadlocking against its own.
pub const MIGRATION_LOCK_KEY: i64 = 0x4641_5448_4d47_5231; // "FATHMGR1", read as bytes

/// Apply every migration that has not been applied, in order.
///
/// Migration 1 is special and has to be: it creates the table the others are
/// recorded in, so it runs before the table can be read.
pub async fn run(client: &mut Client) -> Result<u32, MigrateError> {
    // The advisory lock below is per database, but `CREATE ROLE` writes the
    // cluster-wide `pg_authid`: two databases migrating at once (parallel test
    // binaries, or two containers starting together) can both pass migration
    // 5's "role missing?" check and one then loses. A migration is one
    // transaction, so the loser rolled back whole; running again finds the role.
    let mut attempts = 0;
    loop {
        match run_once(client).await {
            Err(MigrateError::Database(e)) if is_role_race(&e) && attempts < 5 => {
                attempts += 1;
                tokio::time::sleep(std::time::Duration::from_millis(100 * attempts)).await;
            }
            other => return other,
        }
    }
}

/// `CREATE ROLE` lost a race with another database's migration. It loses in
/// one of two ways: while the winner's transaction is still open, as a unique
/// violation on `pg_authid`; or after the winner committed but past this
/// transaction's "role missing?" check, as "role ... already exists"
/// (42710, raised by PostgreSQL's `CreateRole`; seen on main's CI 2026-11-03,
/// run 41573203757, once the Rust tests ran in more databases at once).
fn is_role_race(e: &tokio_postgres::Error) -> bool {
    use tokio_postgres::error::SqlState;
    e.as_db_error().is_some_and(|d| {
        (d.code() == &SqlState::UNIQUE_VIOLATION
            && d.constraint() == Some("pg_authid_rolname_index"))
            || (d.code() == &SqlState::DUPLICATE_OBJECT && d.routine() == Some("CreateRole"))
    })
}

async fn run_once(client: &mut Client) -> Result<u32, MigrateError> {
    client
        .execute("SELECT pg_advisory_lock($1)", &[&MIGRATION_LOCK_KEY])
        .await?;
    let result = run_locked(client).await;
    // Released whether or not migration succeeded -- an error here must not
    // wedge every other process waiting on this lock.
    let _ = client
        .execute("SELECT pg_advisory_unlock($1)", &[&MIGRATION_LOCK_KEY])
        .await;
    result
}

async fn run_locked(client: &mut Client) -> Result<u32, MigrateError> {
    run_locked_through(client, i32::MAX).await
}

/// Apply the migrations up to and including `last`, and no later one. For a test that needs a
/// database as an older build left it, to prove what a later migration does to the rows in it.
pub async fn run_through(client: &mut Client, last: i32) -> Result<u32, MigrateError> {
    client
        .execute("SELECT pg_advisory_lock($1)", &[&MIGRATION_LOCK_KEY])
        .await?;
    let result = run_locked_through(client, last).await;
    let _ = client
        .execute("SELECT pg_advisory_unlock($1)", &[&MIGRATION_LOCK_KEY])
        .await;
    result
}

async fn run_locked_through(client: &mut Client, last: i32) -> Result<u32, MigrateError> {
    let mut applied = 0;

    // Migration 1 creates the table the others are recorded in, so on a fresh
    // database there is no bookkeeping to read and it must simply run. On
    // every LATER run there is, and it is checked like any other migration.
    // Asking once, here, is what makes that distinction: version 1 used to be
    // re-executed and re-counted unconditionally, so `run` never returned
    // `Ok(0)` and a server whose schema was already current logged
    // "migrations applied" on every start, for ever.
    let bookkeeping_exists: bool = client
        .query_one("SELECT to_regclass('_fathom_migrations') IS NOT NULL", &[])
        .await?
        .get(0);

    for m in MIGRATIONS.iter().filter(|m| m.version <= last) {
        // Each migration and its bookkeeping in ONE transaction. Without this a
        // crash between the two leaves a migration applied and unrecorded,
        // which the next start would apply again.
        let tx = client.transaction().await?;

        if bookkeeping_exists || m.version > 1 {
            let existing = tx
                .query_opt(
                    "SELECT byte_len, checksum FROM _fathom_migrations WHERE version = $1",
                    &[&m.version],
                )
                .await?;
            if let Some(row) = existing {
                let recorded_len: i32 = row.get(0);
                let recorded_checksum: i64 = row.get(1);
                let embedded_len = i32::try_from(m.sql.len()).unwrap_or(i32::MAX);
                let embedded_checksum = checksum(m.sql);
                // THE CHECKSUM, not only the length. The gate exists to
                // notice an applied migration having been EDITED, and an edit
                // that leaves the byte count alone -- swapping two characters,
                // changing a `<` to a `>`, renaming a column to another name
                // of the same width -- is exactly the edit a length
                // comparison cannot see. The length is kept as well only
                // because it makes the message say which of the two moved.
                if recorded_len != embedded_len || recorded_checksum != embedded_checksum {
                    return Err(MigrateError::Changed {
                        version: m.version,
                        recorded_len,
                        embedded_len,
                        recorded_checksum,
                        embedded_checksum,
                    });
                }
                tx.commit().await?;
                continue;
            }
        }

        tx.batch_execute(m.sql).await?;
        let len = i32::try_from(m.sql.len()).unwrap_or(i32::MAX);
        tx.execute(
            "INSERT INTO _fathom_migrations (version, name, byte_len, checksum) \
             VALUES ($1, $2, $3, $4) ON CONFLICT (version) DO NOTHING",
            &[&m.version, &m.name, &len, &checksum(m.sql)],
        )
        .await?;
        tx.commit().await?;
        applied += 1;
    }

    Ok(applied)
}

/// Whether the schema this connection sees is already at the version this
/// binary embeds, without applying anything.
///
/// `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §15.0: a server with no
/// migration credential still starts and serves **provided the schema is
/// already at the expected version**, and refuses only where it would
/// actually need to migrate. This is the read-only half of [`run`] that
/// makes that decidable — it takes `&Client`, not `&mut Client`, and issues
/// no write, so it works from the runtime pool's connection, which holds no
/// DDL and no write privilege on `_fathom_migrations` at all.
///
/// `Ok(false)` covers two shapes the caller cannot tell apart from here and
/// does not need to: the bookkeeping table does not exist yet (never
/// migrated), or it exists but is missing a version this binary embeds
/// (partially migrated, or migrated by an older binary). Either way,
/// migrating is what is needed next, and this function only answers whether
/// that is true — `main.rs` decides what refusing looks like.
///
/// `Err(MigrateError::Changed { .. })` is the one case that is not "needs
/// migrating": a recorded migration exists and its checksum disagrees with
/// the embedded file, which is drift a fresh migration run would refuse too
/// (see [`run_locked`]) and this surfaces the same way rather than silently
/// treating it as current.
pub async fn verify_current(client: &Client) -> Result<bool, MigrateError> {
    let bookkeeping_exists: bool = client
        .query_one("SELECT to_regclass('_fathom_migrations') IS NOT NULL", &[])
        .await?
        .get(0);
    if !bookkeeping_exists {
        return Ok(false);
    }

    for m in MIGRATIONS {
        let existing = client
            .query_opt(
                "SELECT byte_len, checksum FROM _fathom_migrations WHERE version = $1",
                &[&m.version],
            )
            .await?;
        let Some(row) = existing else {
            return Ok(false);
        };
        let recorded_len: i32 = row.get(0);
        let recorded_checksum: i64 = row.get(1);
        let embedded_len = i32::try_from(m.sql.len()).unwrap_or(i32::MAX);
        let embedded_checksum = checksum(m.sql);
        if recorded_len != embedded_len || recorded_checksum != embedded_checksum {
            return Err(MigrateError::Changed {
                version: m.version,
                recorded_len,
                embedded_len,
                recorded_checksum,
                embedded_checksum,
            });
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_unique_and_ascending() {
        let mut last = 0;
        for m in MIGRATIONS {
            assert!(m.version > last, "{} is not after {last}", m.version);
            last = m.version;
        }
    }

    #[test]
    fn the_first_migration_is_the_migrations_table() {
        assert_eq!(MIGRATIONS[0].version, 1);
        assert!(MIGRATIONS[0].sql.contains("_fathom_migrations"));
    }

    #[test]
    fn the_checksum_notices_an_edit() {
        assert_ne!(
            checksum("CREATE TABLE a ();"),
            checksum("CREATE TABLE b ();")
        );
        // ...including a whitespace-only one, which is the shape of the edit
        // someone makes without thinking it counts.
        assert_ne!(checksum("SELECT 1"), checksum("SELECT  1"));
    }
}
