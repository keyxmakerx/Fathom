//! Successor to `stores_nothing.rs`, and **its premise changed with
//! `migrations/0007_key_hierarchy_and_designs.sql`.**
//!
//! # What this gate used to say, and why that sentence is now false
//!
//! `tests/stores_nothing.rs` forbade any table but the migrations table,
//! because ADR-0040 requires a data key per tenant **and** per design from the
//! first stored byte and `docs/OPEN-QUESTIONS.md` A1 -- where the master key
//! lives -- was open. This file then narrowed that to an allowlist of tables
//! that carry identity and structure, each claiming to hold **no design
//! payload, no device credential and no wrapped key**.
//!
//! ADR-0043 answered A1. `0007` creates the first tables that DO hold
//! key-protected material: wrapped keys, and the ciphertext of every design.
//! So the old claim -- "nothing here is protected by a key" -- cannot be made
//! about this schema any more, and **adding those tables to the old allowlist
//! would have been a lie in a list that exists to be true.**
//!
//! # What it says now, and why this is the stronger gate
//!
//! Three claims, in ascending order of how hard they are to fake:
//!
//! 1. **Every table is declared, and declares its kind.** A table is either
//!    plaintext-by-design, with a stated reason it carries nothing
//!    key-protected, or key-protected, naming the columns that hold the
//!    protected material and the key that protects them. A new table cannot
//!    appear without someone answering that question in the same diff.
//! 2. **A declared ciphertext column is `bytea`.** Checked against the live
//!    schema. Ciphertext in a `text` column means an encoding, and an encoding
//!    is where a plaintext copy gets kept "temporarily".
//! 3. **THE ONE THAT ACTUALLY TESTS THE CLAIM.** A design containing a
//!    distinctive marker is written through the real write path, and then
//!    every column of every row of every table in the database is swept --
//!    with row-level security bypassed, so nothing is hidden -- for that
//!    marker, as text and as the hex a `bytea` renders to. It must appear
//!    **nowhere**. That is a database-wide version of the old "stores
//!    nothing": the payload may be stored, and it may only be stored
//!    encrypted, including in any audit, metadata or diagnostic column
//!    anybody adds later.
//!
//!    It carries a **positive control**: a value that is deliberately in the
//!    clear -- an organisation's display name -- must be FOUND by the same
//!    sweep. Without that, a sweep that silently scanned nothing would pass.
//!
//! # What this gate does not claim
//!
//! It does not claim Fathom cannot read a design.
//! `docs/PHASE-2-STORAGE-DESIGN.md` §2a: the server encrypts, and the server
//! decrypts, because it has to serve designs. This gate is about what a
//! database dump discloses, which is the boundary ADR-0043 §5 draws.
//!
//! `display_name` on `organisations` and `scopes` is still plaintext:
//! `docs/OPEN-QUESTIONS.md` V2 decided in principle that it should be
//! encrypted, and §11.3 cost 3 is why it has not happened yet -- every
//! server-side surface that names a design or a scope loses the name, and a
//! plaintext copy kept in an audit row is the leak returning through a side
//! door. `designs` has no name column at all for exactly that reason.

use std::collections::BTreeSet;
use std::path::Path;

mod support;

/// How a table relates to the key hierarchy. Every table in the schema is one
/// or the other, and saying which is the whole control.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Protection {
    /// Carries no design payload, no device credential and no wrapped key.
    /// **This is a claim about the table, not a hope.**
    NoKeyProtectedMaterial,
    /// Holds key-protected material in the named columns.
    KeyProtected {
        /// The columns that hold it. Checked against the live schema: each
        /// must exist and must be `bytea`.
        columns: &'static [&'static str],
        /// Which key protects them, in one phrase.
        under: &'static str,
    },
}

struct TableClaim {
    name: &'static str,
    protection: Protection,
    /// Why the claim above is true. **Adding a table here is a claim, not a
    /// formality.**
    why: &'static str,
}

const TABLES: &[TableClaim] = &[
    TableClaim {
        name: "_fathom_migrations",
        protection: Protection::NoKeyProtectedMaterial,
        why: "migration bookkeeping -- version numbers, filenames, byte lengths, checksums. \
              Never carries anything about a tenant, a design or a credential.",
    },
    // ---- ADR-0055 stream (a): `accounts` changes kind ---------------------
    //
    // It was `NoKeyProtectedMaterial` with the reason "carries no
    // authentication secret at all -- how an account proves who it is is
    // undecided". `0018` decides it, and one of the two answers IS a
    // key-protected secret, so the old claim cannot be made about this table
    // any more and leaving it would be a lie in a list that exists to be true
    // (this file's own header, on the same move for `0007`).
    TableClaim {
        name: "accounts",
        protection: Protection::KeyProtected {
            columns: &["totp_secret_ct"],
            under: "a subkey of the site chain key (`fathom/credentials/totp/v1`), which is \
                    derived from the chain master behind ADR-0043's provider interface and is \
                    never in PostgreSQL. `0018` §B, and the same construction \
                    `site_settings_versions.value_ct` uses one label over",
        },
        why: "identity -- id, email, display_name, still \"Low -- must be queryable\" per \
              `docs/PHASE-2-STORAGE-DESIGN.md` §1 -- and, since ADR-0055 decision 10, the \
              person's own credential. Three of those columns are declared and one is not, and \
              the difference is the point:\n\
              \n\
              * `totp_secret_ct` IS key-protected: it is the shared secret an app code is \
                computed from, it opens every future code, and it is sealed whole. Declared \
                above.\n\
              * `totp_secret_nonce` is a 96-bit AEAD nonce and `totp_secret_key_epoch` is an \
                integer. Neither is secret -- a nonce is published beside its ciphertext by \
                construction -- and neither is `bytea`-and-ciphertext, so declaring them would \
                claim a protection they do not have. `tenant_keys` and `design_payload` \
                declare only their ciphertext columns for the same reason.\n\
              * `password_hash` is NOT key-protected and `0018` §A argues it at length: a \
                password hash is already the one-way, salted, memory-hard function OWASP and \
                NIST describe, and wrapping it in this server's AEAD would add a second key an \
                attacker who has the database does not need -- and would suggest a property \
                (recoverability) a password hash must never have.\n\
              * `operator_key_hold_until` (`0021`) is a timestamp, and `credential_seal`, \
                `credential_row_version` and `credential_seq` (`0025`) are the integrity cover \
                over it and over the four columns above. A seal is a MAC — it holds no \
                plaintext, it opens nothing, and it is not key-PROTECTED material any more \
                than `backup_codes.row_seal` or `account_keys.row_seal` is; it is computed \
                under `grants::site_row_key`, which is derived from the chain master behind \
                ADR-0043's provider interface and is likewise never in PostgreSQL. `0021`'s \
                own header said the hold did not need sealing, because the seal on an \
                operator's authority is the `operator_keys` row the hold prevents being \
                written; that argument still holds and `0025` covers the column anyway, so \
                clearing it outside this server is the same kind of unverifiable as clearing \
                the app code.\n\
              \n\
              **No device credential arrives here either** (CLAUDE.md rule 4): this is the \
              PERSON's credential, which is a different noun, and `0018`'s header draws the \
              same line at the schema.",
    },
    TableClaim {
        name: "organisations",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the tenant boundary: id and a plaintext display_name (see the file header on \
              `docs/OPEN-QUESTIONS.md` V2). No design payload, credential or key lands here.",
    },
    TableClaim {
        name: "memberships",
        protection: Protection::NoKeyProtectedMaterial,
        why: "an account's role inside one organisation. Structure, not a secret.",
    },
    TableClaim {
        name: "scopes",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the organisation -> network -> building -> rack hierarchy: opaque ids, a kind, a \
              materialised path built from those ids, and a plaintext display_name.",
    },
    TableClaim {
        name: "principals",
        protection: Protection::NoKeyProtectedMaterial,
        why: "an opaque id, a `kind` of `steward` or `operator`, and a creation time. There is \
              no free-text column at all, so there is nothing a payload could hide in.",
    },
    TableClaim {
        name: "operators",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the machine-side principals -- an opaque id, a display name, a creation time. No \
              authentication secret: `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §4.5 gives the \
              operator surface no password path.",
    },
    TableClaim {
        name: "master_keys",
        protection: Protection::NoKeyProtectedMaterial,
        why: "ADR-0043 §4's stamp, and it holds NO KEY: a `key_id` is \
              HMAC-SHA-256(master key, \"fathom/key/id/v1\") truncated to 8 bytes -- a keyed \
              one-way function of the key, published so that a restore with the wrong key says \
              which two ids differ instead of failing like corruption. Retired rows are kept \
              forever and nothing deletes from this table.",
    },
    TableClaim {
        name: "chain_master_keys",
        protection: Protection::NoKeyProtectedMaterial,
        why: "ADR-0043 §4's stamp for the OTHER root, added by \
              `0008_append_only_fence_and_chain_master.sql`, and it holds NO KEY for the same \
              reason `master_keys` does not: a `key_id` is HMAC-SHA-256(chain master, \
              \"fathom/key/id/v1\") truncated to 8 bytes. It exists so that a lost chain key \
              file -- which startup recreates -- reports the wrong key rather than reporting \
              every history in the database as forged.",
    },
    TableClaim {
        name: "designs",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a design's id, its tenant, its scope, who created it and when. Deliberately NO \
              name column -- §11.3 cost 3 -- so there is no plaintext design name here to \
              leak. The contents live in `design_payload`.",
    },
    TableClaim {
        name: "tenant_keys",
        protection: Protection::KeyProtected {
            columns: &["wrapped_key"],
            under: "the master key, which lives in a file PostgreSQL cannot read (ADR-0043 §1)",
        },
        why: "one random data key per organisation, sealed with `LP(aad_bytes) || key` as the \
              wrapped plaintext (§4's B1 fix). The key itself is never in this database in the \
              clear, and the master key that opens it is never in this database at all.",
    },
    TableClaim {
        name: "design_keys",
        protection: Protection::KeyProtected {
            columns: &["wrapped_key"],
            under: "the tenant key, which is itself wrapped under the master key",
        },
        why: "one random data key per design -- MANDATORY, not preferred (§12.3): random \
              96-bit nonces are safe only because one key covers one design's versions.",
    },
    TableClaim {
        name: "design_payload",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the design key, wrapped under the tenant key, wrapped under the master key",
        },
        why: "THE DESIGNS THEMSELVES, encrypted whole (§3) -- partial encryption would leak the \
              estate's shape while protecting only the labels. This is the table the sweep \
              below exists for.",
    },
    TableClaim {
        name: "design_change",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the design key, wrapped under the tenant key, wrapped under the master key",
        },
        why: "one accepted live change per row (ADR-0063), sealed like a payload under a \
              different associated-data tag. `body_digest` is a keyed digest used only to \
              recognise a retried batch.",
    },
    TableClaim {
        name: "design_checkpoint",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the design key, wrapped under the tenant key, wrapped under the master key",
        },
        why: "the design's head as a full face at a version, written by the server \
              (ADR-0063). Derived from chained data, so it has no chain entry of its own.",
    },
    TableClaim {
        name: "chain_entries",
        protection: Protection::KeyProtected {
            columns: &["metadata"],
            under: "the organisation content key on an organisation entry, and a site metadata \
                    key derived from the chain master on a site entry. A DESIGN entry's \
                    metadata is canonical plaintext in this same column and is declared as \
                    such below.",
        },
        why: "the tamper-evident history at three levels. The MAC tags, sequence numbers and \
              entry types are in the clear by design -- §11.2 keys `content_hash` precisely so \
              that a dump holder cannot use it as a confirmation oracle against a guessed \
              payload. What changed with 0009 is the `metadata` column: on the ORGANISATION \
              chain it is AEAD ciphertext (§7.3), because the vault will file recipient sets \
              and mode changes there and in the clear that is an access map for anyone holding \
              a dump; on the SITE chain it is ciphertext under a key derived from the chain \
              master. On the DESIGN chain it stays canonical plaintext -- an actor, an entry \
              type and two version numbers -- and the design's contents live encrypted in \
              `design_payload`. No key is stored in this table.",
    },
    TableClaim {
        name: "field_definitions",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "custom-field definitions (ADR-0062). Name, type and choices are one sealed blob; \
              the plaintext columns are the definition id, its kind, a version counter, the \
              creator and an archived flag, none of which names a field.",
    },
    TableClaim {
        name: "faceplate_templates",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "faceplate templates (migration 0076, sign-off r114): the name, role and ports, one \
              sealed blob. In the clear: the template id, who made it and when, the key epoch.",
    },
    TableClaim {
        name: "shared_views",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "Inventory views shared with the organisation (migration 0105, INV-1): the name, \
              kind, filter line and sorts, one sealed blob. In the clear: the view id, who made \
              it and when, the key epoch.",
    },
    TableClaim {
        name: "drawn_models",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "the organisation's drawn models (migration 0240, ADR-0101): name, vendor, kind, \
              size, every face's ports and marks, citation and note, one sealed blob per \
              version. In the clear: the model id, the version, who saved it and when, the key \
              epoch.",
    },
    TableClaim {
        name: "drawn_model_signatures",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "a Steward's signature on one drawn model version (migration 0240, ADR-0101): the \
              sealed body names the signer and its associated data binds the version. In the \
              clear: the model id, version, signer, when, the key epoch.",
    },
    TableClaim {
        name: "organisation_tags",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "the organisation's tag list (migration 0160, sign-off d86): each tag's name and \
              meaning, one sealed blob. In the clear: the tag id, who made it, when it was made \
              and last changed, the key epoch.",
    },
    TableClaim {
        name: "member_cable_views",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "one person's Cables list for one design (migration 0076, sign-off r114): the \
              groups, ticks and hidden cable ids, one sealed blob. In the clear: the \
              organisation, account and design ids, when, the key epoch.",
    },
    TableClaim {
        name: "member_teaching",
        protection: Protection::NoKeyProtectedMaterial,
        why: "\"type it yourself\" (0041): ids, one boolean, who set it and when. A teaching \
              setting, not a credential, a payload or a key.",
    },
    TableClaim {
        name: "organisation_termix",
        protection: Protection::NoKeyProtectedMaterial,
        why: "Termix switched off for a whole organisation (0056), and Fetch from Termix \
              switched on (0063): an id, two booleans, who set them and when. No Termix address \
              and no Termix key.",
    },
    TableClaim {
        name: "organisation_device_read",
        protection: Protection::NoKeyProtectedMaterial,
        why: "Device reading switched on for an organisation, and the management ranges a read \
              may reach (0067): an id, one boolean, address ranges with their ports and the id of \
              the vault login a Steward set for each, who set them and when. No login itself, no \
              community string and nothing a device answered.",
    },
    TableClaim {
        name: "device_read_engines",
        protection: Protection::KeyProtected {
            columns: &["sealed"],
            under: "the device reading key, derived from the tenant key by HKDF under its own \
                    label `fathom/device-reading/v1` (migration 0073)",
        },
        why: "one SNMPv3 agent someone saw or confirmed: its address, engine id and the device it \
              was read for, sealed. Beside it in the clear: an HMAC of the address under the \
              same derived key, a state word, who saw or approved it and when, the key epoch.",
    },
    TableClaim {
        name: "device_readings",
        protection: Protection::KeyProtected {
            columns: &["sealed"],
            under: "the device reading key, derived from the tenant key by HKDF under its own \
                    label `fathom/device-reading/v1` (migration 0073)",
        },
        why: "what one read of one device found, after the redaction gate's detector: sealed. \
              Beside it in the clear: ids, the design and element, the kind, who read it and \
              when, the chain entry's sequence and the key epoch.",
    },
    TableClaim {
        name: "device_read_dismissals",
        protection: Protection::KeyProtected {
            columns: &["sealed"],
            under: "the device reading key, derived from the tenant key by HKDF under its own \
                    label `fathom/device-reading/v1` (migration 0073)",
        },
        why: "one difference someone dismissed: the field and the value read, sealed. Beside it \
              in the clear: the design and element ids, an HMAC of the field, who dismissed it \
              and when, the key epoch.",
    },
    TableClaim {
        name: "device_read_refusals",
        protection: Protection::NoKeyProtectedMaterial,
        why: "how many times in a row a device refused one vault login, and until when Fathom \
              waits before sending it there again (migration 0078, sign-off r117 finding 10). \
              The device is named only by an HMAC of its address under the device reading key; \
              the login only by its vault entry id and version. No password, key or reading.",
    },
    TableClaim {
        name: "device_read_sources",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a monitoring source a Steward listed (migration 0180, sign-off \
              research-discovery-status): its system, name, address, port, API path, the name on \
              its certificate, a CA certificate when a private authority signed it (public, and \
              refused if it holds a private key), the id of the vault login holding its token, \
              who added or removed it and when. The token itself stays in the vault.",
    },
    TableClaim {
        name: "device_read_found",
        protection: Protection::KeyProtected {
            columns: &["sealed"],
            under: "the device reading key, derived from the tenant key by HKDF under its own \
                    label `fathom/device-reading/v1` (migration 0073)",
        },
        why: "one design's Found choices (migration 0180): the source it reads, its host groups \
              and the finds hidden or ignored, by address, MAC or name, sealed. Beside it in the \
              clear: the organisation and design ids, who changed it and when, the key epoch.",
    },
    TableClaim {
        name: "order_types",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "order types (ADR-0084, migration 0075): the Steward's file, its shared field sets \
              and the teams its slugs were matched to, one sealed blob. In the clear: the type \
              id, a version, who saved it and when, the chain entry's sequence, the key epoch.",
    },
    TableClaim {
        name: "orders",
        protection: Protection::NoKeyProtectedMaterial,
        why: "one row per order (migration 0075): ids, the W- number, the order type and \
              version it was opened from, who opened it and when, a status word. Every answer \
              and reason is in `order_events`, sealed.",
    },
    TableClaim {
        name: "order_events",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "each thing done on an order (migration 0075): the action's words (answers, \
              reasons, which job or stage) sealed. In the clear: ids, a sequence, when, who, \
              the action word, the chain entry's sequence, the key epoch.",
    },
    TableClaim {
        name: "engines",
        protection: Protection::NoKeyProtectedMaterial,
        why: "engine packs as an operator installed them (migration 0170, ADR-0044 Phase 5): \
              each pack is the dictionary the browser's redaction gate loads, licensed for anyone \
              to read, plus its id, version, state, digest, signer fingerprint and row seal. No \
              design, no credential, no key.",
    },
    TableClaim {
        name: "engine_author_keys",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the operator's list of trusted engine author keys (migration 0170): public keys, \
              their fingerprints, the name the operator gave each, who added it and the row \
              seal. A public key is public.",
    },
    TableClaim {
        name: "engine_versions",
        protection: Protection::NoKeyProtectedMaterial,
        why: "every version of an installed engine kept (migration 0171): the pack exactly as \
              installed and its SHA-256. A pack is the dictionary every browser's redaction \
              gate loads, licensed for anyone to read: no design, no credential, no key.",
    },
    TableClaim {
        name: "design_engine_pins",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the engine version each design reads with (migration 0172): ids, an engine id, a \
              version number, who set it and when. No design content, no credential, no key.",
    },
    TableClaim {
        name: "member_termix",
        protection: Protection::NoKeyProtectedMaterial,
        why: "Termix switched off for one person (0056): ids, one boolean, who set it and when. \
              No Termix address and no Termix key.",
    },
    TableClaim {
        name: "cable_corrections",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "what a floor visitor typed about a cable: a proposed label, or where it really \
              is. One sealed blob. The plaintext columns are ids, the kind, the sender, the \
              state and the decision, none of which holds typed words.",
    },
    TableClaim {
        name: "verify_counts",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "one run of Verify over a room, rack, store or site (migration 0082, ADR-0094): the \
              optional note a person typed, one sealed blob. The plaintext columns are ids, the \
              scope's node id, who started it, its state and decision and the times, none of \
              which holds typed words.",
    },
    TableClaim {
        name: "verify_scans",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "one thing read in a count (migration 0082): the text a camera or a person read off \
              a label, one sealed blob. The plaintext columns are ids, who scanned, when, the \
              bucket word and the matched node's id, none of which holds what was read.",
    },
    TableClaim {
        name: "unsorted_entries",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "one thing taken in that the design does not hold yet (migration 0120, ADR-0094): \
              what was read off its label and the note a person typed, one sealed blob. The \
              plaintext columns are ids, where it was as a node id, the count and scan it came \
              from, who, its state and decision, the node it became, a photo count and times, \
              none of which holds typed or read words.",
    },
    TableClaim {
        name: "unsorted_photos",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "up to two photos of an Unsorted entry (migration 0120): the picture, sealed and \
              bound to its entry and slot, since a box label can show serials. The plaintext \
              columns are ids, the slot, who, when and the picture's size in bytes.",
    },
    TableClaim {
        name: "org_content_keys",
        protection: Protection::KeyProtected {
            columns: &["wrapped_key"],
            under: "the tenant key, which is itself wrapped under the master key",
        },
        why: "one random data key per organisation, encrypting that organisation's chain entry \
              metadata (§7.3). Deliberately NOT the chain key -- a routine verifier holds that \
              one, and if it also opened organisation metadata then handing someone the ability \
              to verify a history would hand them the access map. Wrapped under the TENANT key, \
              which is what makes §12.6's re-wrap cover it without touching a byte of it.",
    },
    TableClaim {
        name: "deployments",
        protection: Protection::NoKeyProtectedMaterial,
        why: "one row: this deployment's opaque id and when it was first seen. It is the name \
              the site chain is sealed under (§7.1), so it is append-only by trigger -- but it \
              is an identifier and a timestamp, and there is no free-text column for anything \
              to hide in.",
    },
    TableClaim {
        name: "audit_spool",
        protection: Protection::NoKeyProtectedMaterial,
        why: "sealed entries queued for shipping off the box (§9). It carries exactly §7.3's \
              in-the-clear list -- seq, entry type, chain kind and id, timestamps, \
              chain_key_epoch and the seal -- and DELIBERATELY no metadata, in either form: a \
              copy of the ciphertext here would be a second copy of a thing already stored \
              once, and a copy of the plaintext would be §11.3 cost 3's leak through a side \
              door. A seal is a MAC tag, not a key.",
    },
    // ---- 0011, the authority layer (admin design §3.2) --------------------
    //
    // Six tables, none of them key-protected, and the reason is the same for
    // all six and is the point of the layer: **authority is expressed in
    // PUBLIC KEYS, SIGNATURES AND MAC TAGS.** A signature is not a secret, a
    // fingerprint is a hash of a public key, and a row seal is a MAC tag
    // whose key is the chain key -- which is behind ADR-0043's provider
    // interface and never in PostgreSQL. Nothing here is decrypted to be
    // used; it is verified.
    TableClaim {
        name: "organisation_roots",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the organisation root PUBLIC key, its 16-byte id salt, the chain sequence its \
              genesis was announced in, and a row seal. §6.1 splits or wraps the PRIVATE half \
              on the creator's side and this server never receives it -- see \
              `grants::bootstrap_organisation`, which takes a public key and signatures and \
              nothing else.",
    },
    TableClaim {
        name: "account_keys",
        protection: Protection::NoKeyProtectedMaterial,
        why: "one row per enrolled signing key: the PUBLIC key, its fingerprint, the algorithm, \
              and a succession signature. §1.3 withholds it from the operator plane not because \
              it is secret but because a keyring is the map of who can sign what; the private \
              halves are §15.1's software keys, held wherever the steward holds them, and are \
              not in this database in any form.",
    },
    TableClaim {
        name: "scope_grants",
        protection: Protection::NoKeyProtectedMaterial,
        why: "who may open which scope, and the signature that says so. Every column is either \
              an opaque id, a capability word, a timestamp, a public-key fingerprint, a \
              64-byte signature or a MAC tag. §11.3's standing disclosure applies -- the \
              permission map is structure and is readable from a dump -- and that is stated \
              there rather than re-litigated here.",
    },
    TableClaim {
        name: "grant_secondings",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the second signature §3.5's quorum needs. Same shape as `scope_grants`: ids, a \
              fingerprint, a signature, a seal.",
    },
    TableClaim {
        name: "grant_suspensions",
        protection: Protection::NoKeyProtectedMaterial,
        why: "append-only suspend/unsuspend acts. Ids, a word, a timestamp, an optional \
              fingerprint and signature, a seal. The one authority table an OPERATOR principal \
              may legitimately appear in (§1.1's suspend verb), which is a fact about \
              authority and not about keys.",
    },
    TableClaim {
        name: "grant_revocations",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the positive, append-only fact that a grant is dead (§3.2). A revoker id, a \
              fingerprint, a signature, a chain sequence and a seal.",
    },
    TableClaim {
        name: "teams",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a team's display record (0066): an id, the organisation, a slug, a name and a \
              deleted flag. Plain text under the tenant policy, as `accounts.display_name` is; \
              it grants nothing, `team_acts` does.",
    },
    TableClaim {
        name: "team_acts",
        protection: Protection::NoKeyProtectedMaterial,
        why: "append-only signed acts on teams (0066, ADR-0081): ids, act and role words, a \
              capability, fingerprints, a 64-byte signature, a chain sequence and a seal. The \
              permission map again, structure readable from a dump as for `scope_grants`.",
    },
    TableClaim {
        name: "team_role_defs",
        protection: Protection::NoKeyProtectedMaterial,
        why: "append-only signed role definitions (0071): a role id, its title (a word like \
              \"Maintenance tech\", plain text as a team's name is), the canonical powers \
              list, a retired flag, fingerprints, a 64-byte signature, a chain sequence and a \
              seal. What a role may do, readable from a dump as the permission map is.",
    },
    TableClaim {
        name: "plan_rules",
        protection: Protection::KeyProtected {
            columns: &["reason_ct"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "append-only signed folder rules (0072, 0139): a folder id, whether plans there \
              must be approved, whether clashing work is stopped, a freeze's instants and zone, \
              fingerprints, a 64-byte signature, a chain sequence and a seal. A permission \
              setting, readable from a dump as the permission map is. A freeze's reason is the \
              Steward's words about the network, so it is sealed like the design's own words.",
    },
    TableClaim {
        name: "plan_approvals",
        protection: Protection::KeyProtected {
            columns: &["reason_ct"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "append-only signed approvals of a plan (0072): design and plan ids, the plan's \
              digest, the kind, a team id, fingerprints, a signature, a chain sequence and a \
              seal, all public. An emergency start's reason is the person's words about the \
              network, so it is sealed like the design's own words.",
    },
    TableClaim {
        name: "plan_approval_asks",
        protection: Protection::KeyProtected {
            columns: &["note_ct"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "who asked for a plan's approval and who sent it back (0072): ids, the plan's \
              digest, the kind and a time. The note is sealed like an approval's reason.",
    },
    TableClaim {
        name: "organisation_auth_head",
        protection: Protection::NoKeyProtectedMaterial,
        why: "one row per organisation: the authority epoch, the chain sequence, how many \
              grants are live, a keyed digest over them and the head seal. Two MAC tags and \
              three integers. Keyed under the organisation chain key so that a dump cannot \
              recompute them, which is integrity rather than confidentiality.",
    },
    // ---- 0013, sessions (admin design §4) ---------------------------------
    //
    // Three tables, none key-protected, and the reason is §4.1 itself: a
    // session is held together by a PUBLIC key the browser keeps the private
    // half of, a MAC tag this server takes under a key PostgreSQL cannot
    // read, and nonces that authorise nothing. **There is no password
    // anywhere in this schema** (§4.5, §5.1, OPEN-QUESTIONS C2), so there is
    // no verifier to protect either.
    TableClaim {
        name: "sessions",
        protection: Protection::NoKeyProtectedMaterial,
        why: "one row per live session: the principal and its kind, the browser's session \
              PUBLIC key (§4.2 generates the private half non-extractable in WebCrypto and it \
              never leaves the browser), the consumed bind nonce, the evidence signature and \
              its digest, a SHA-256 of the bearer token rather than the token, and the row \
              MAC. Every one of those is a public value, a signature or a hash; the MAC's key \
              is the site-scoped row key, behind ADR-0043's provider interface and never in \
              PostgreSQL.",
    },
    TableClaim {
        name: "session_nonces",
        protection: Protection::NoKeyProtectedMaterial,
        why: "32 random bytes, single-use, deleted at verification (§4.2). A nonce authorises \
              nothing on its own -- it is an input to a message somebody still has to sign -- \
              so it is not a secret this table is protecting.",
    },
    TableClaim {
        name: "sign_in_attempts",
        protection: Protection::NoKeyProtectedMaterial,
        why: "§13 item 7's fixed-window counters: a bucket kind, a bucket key (an opaque \
              account id, a source address, or since 0014 a KEYED HASH of a claimed address \
              -- NEVER an address that was typed), a window start, a count and two latches. \
              No credential, no key material, and nothing that was ever secret. The keyed \
              hash's key is derived from the site chain key and is not in PostgreSQL, which \
              is what makes the column a grouping rather than a list of addresses.",
    },
    // ---- 0014, sign-out recorded rather than only performed ---------------
    TableClaim {
        name: "session_revocations",
        protection: Protection::NoKeyProtectedMaterial,
        why: "one append-only row per signed-out session: the session id, the principal, a \
              reason, the time, the site-chain seq of the `account_signed_out` entry, and the \
              row MAC. A session id is not a secret and none of the rest ever was; the MAC's \
              key is the site-scoped row key, behind ADR-0043's provider interface and never \
              in PostgreSQL. It exists because deleting the session row left last night's \
              backup holding bytes that verified for ever.",
    },
    // ---- 0015, the operator console and the enrolment path ----------------
    TableClaim {
        name: "operator_keys",
        protection: Protection::NoKeyProtectedMaterial,
        why: "one operator's enrolled ES256 PUBLIC key, its fingerprint, the site-chain seq of \
              the entry that enrolled it, and a row seal. `account_keys` carries the same claim \
              for the account plane and for the same reason: a public key is public, and the \
              private half never reaches this server at all.",
    },
    TableClaim {
        name: "site_install",
        protection: Protection::NoKeyProtectedMaterial,
        why: "one row, written at first start: the install-time notice address §6.2 pins an \
              organisation's enrolment claim to. An address is identity, not a credential -- \
              `accounts.email` carries the same claim -- and no role may ever UPDATE this one.",
    },
    TableClaim {
        name: "organisation_shells",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a name, the operator who created it, the chain seq that recorded it, and the \
              organisation its claim eventually produced. §6.2's shell holds no data by \
              definition: it exists precisely because there is nothing in it yet.",
    },
    TableClaim {
        name: "enrolment_tokens",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the HASH of a single-use enrolment token, never the token, plus which subject it \
              names, who issued it (an operator, or since `0037` the steward account and \
              invitation that did), when it expires and whether it has been spent. The token \
              itself is returned once and is gone from this server the moment it is handed \
              out; the hash is useless to redeem with, exactly as `sessions.token_hash` is.",
    },
    TableClaim {
        name: "organisation_invitations",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a steward's invitation to a person: the name and the contact email the steward \
              typed, in the clear and the same class as `accounts` (identity, \"Low -- must be \
              queryable\"), the sign-in name the server chose, the capability and scope asked \
              for, the fingerprint of the key the person enrolled when they joined, and the \
              state. No link and no key material: the link's hash is on `enrolment_tokens`, \
              and a public-key fingerprint is public by construction.",
    },
    TableClaim {
        name: "site_settings_versions",
        protection: Protection::KeyProtected {
            columns: &["value_ct"],
            under: "a subkey of the site chain key (`fathom/site/settings/v1`), which is derived \
                  from the chain master behind ADR-0043's provider interface and is never in \
                  PostgreSQL. §5.3: \"AEAD; SMTP credentials are credentials.\" `value_digest` \
                  is a digest of the ciphertext and is what §5.4's sealed entry names.",
        },
        why: "one version of one site setting. The value is a credential often enough to be \
              treated as one always, so it is stored only as ciphertext; everything else on the \
              row -- who requested it, who seconded it, when it takes effect, which sealed \
              entry applied it -- is the audit trail of the change and is meant to be read.",
    },
    TableClaim {
        name: "mail_outbox",
        protection: Protection::KeyProtected {
            columns: &["summary_ct", "body_ct"],
            under: "a subkey of the site chain key (`fathom/mail/outbox/v1`), derived from the \
                  chain master behind ADR-0043's provider interface and never in PostgreSQL. \
                  The AAD names the row id and the part, so a summary does not open as a body.",
        },
        why: "ADR-0085 decision 7's outbox. The recipient's address and a few words of what the \
              mail is are sealed in `summary_ct`; the whole message, which may hold a reset or \
              invitation link, is sealed in `body_ct` and removed once the mail is sent or \
              fails. In the clear: the kind (reset or invitation), the state, the tries, the \
              times, and the mail server's own reply, which is what Steward › Mail shows.",
    },
    // ---- ADR-0106: notices by mail (`0136`) -------------------------------
    TableClaim {
        name: "mail_people",
        protection: Protection::KeyProtected {
            columns: &["address_ct", "pending_ct"],
            under: "a subkey of the site chain key (`fathom/mail/people/v1`), never in \
                    PostgreSQL; the AAD names the account and the part.",
        },
        why: "where a person's notices go when their sign-in is not that address: a confirmed \
              address and one waiting for its link, both sealed. In the clear: the account, the \
              tagged SHA-256 of the waiting link's token (`crypto::token_hash` of a random \
              token, not a secret's stand-in), when it was sent and expires, the digest hour and \
              when the last digest went.",
    },
    TableClaim {
        name: "mail_choices",
        protection: Protection::NoKeyProtectedMaterial,
        why: "per account and notice kind, `now`, `digest` or `off`. Settings, not content.",
    },
    TableClaim {
        name: "mail_waiting",
        protection: Protection::KeyProtected {
            columns: &["line_ct"],
            under: "a subkey of the site chain key (`fathom/mail/waiting/v1`), never in \
                    PostgreSQL; the AAD names the row.",
        },
        why: "notices waiting for a person's digest: each one's number, title and name, sealed \
              together. In the clear: the account, the organisation, the kind, when.",
    },
    TableClaim {
        name: "mail_places",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a keyed hash (HMAC under the people subkey) of an account and the network a \
              sign-in came from, so a sign-in from a new place is mailed once. The network \
              itself is not kept, and the hash cannot be reversed without the key.",
    },
    TableClaim {
        name: "mail_organisations",
        protection: Protection::NoKeyProtectedMaterial,
        why: "per organisation: whether work titles go in notices, the last day due-tomorrow \
              mails were checked, and which Steward last changed the switch.",
    },
    TableClaim {
        name: "organisation_log_shipping",
        protection: Protection::NoKeyProtectedMaterial,
        why:
            "Sign-off d49: where an organisation's trail is shipped (a host the operator listed, a \
              port and a path), how, how much each entry carries, the pinned certificate's SHA-256 \
              and subject, the id of the vault login an HTTPS token comes from, who set it, and \
              the sender's last result. The token is never kept here: it is opened from the vault \
              under vault.key for each batch.",
    },
    TableClaim {
        name: "log_ship_spool",
        protection: Protection::KeyProtected {
            columns: &["body_ct"],
            under: "a subkey of the site chain key (`fathom/log-ship/v1`). The AAD names the \
                  organisation and the part.",
        },
        why:
            "Sign-off d49: trail entries waiting to be shipped. Who, when, which design, the kind \
              of change and (as the Steward chose) the thing's name and values are all sealed in \
              `body_ct`; in the clear only the organisation id and when it was queued.",
    },
    TableClaim {
        name: "log_ship_leaving",
        protection: Protection::NoKeyProtectedMaterial,
        why:
            "A log server shipping no longer goes to, for the day it is still sent what waited for \
              it: the settings `organisation_log_shipping` held (host, port, path, level, the \
              certificate's SHA-256, the vault login's id, who set it) and up to which spool \
              number. No entry and no token.",
    },
    TableClaim {
        name: "scope_trail_reading",
        protection: Protection::NoKeyProtectedMaterial,
        why:
            "Sign-off d49: a folder's rule that only Draw and Steward read its trail. Two ids, one \
              boolean, who set it and when.",
    },
    TableClaim {
        name: "operator_requests",
        protection: Protection::NoKeyProtectedMaterial,
        why: "§5.5's two operator assertions for creating an operator: a display name, the two \
              operator ids, their two signatures over the change digest, the delay, and which \
              operator the applied request produced. Signatures are not secrets -- they are \
              what a later reader verifies -- and there is no free-text column a payload could \
              hide in.",
    },
    TableClaim {
        name: "operator_read_samples",
        protection: Protection::NoKeyProtectedMaterial,
        why: "§1.1's sampling latch: one row per (operator session, console surface), so that \
              `operator_read` is written once per surface per session rather than once per \
              poll. A session id and a surface name, and nothing else.",
    },
    TableClaim {
        name: "firmware_images",
        protection: Protection::NoKeyProtectedMaterial,
        why: "ADR-0045's staging record: which scope an image was staged for, the operator's own \
              name for the file, its length, the SHA-256 that was declared, the SHA-256 this \
              server computed over the bytes it wrote, and the state machine between them. \
              **The image itself is not here** -- one to two gigabytes goes to a directory, and \
              `0017` §A says why. A firmware image is a public vendor artefact, not a secret; \
              the two hashes are hashes of it. **No device credential can arrive on this table**: \
              there is no column for a password, a key, a host key or a device address, which is \
              CLAUDE.md rule 4's shape and ADR-0045 §4.1's decision made structural.",
    },
    TableClaim {
        name: "firmware_upload_tokens",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the HASH of a single-use upload token, never the token. It authorises exactly one \
              thing -- sending the bytes of one already-declared image, at the length and hash \
              that declaration named -- and it is returned once, to the steward who declared, \
              and is gone from this server the moment it is handed out. The hash is useless to \
              upload with, exactly as `sessions.token_hash` is useless to sign with.",
    },
    TableClaim {
        name: "firmware_fetch_tokens",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the HASH of the one-time URL a switch collects an image from, plus who issued it, \
              which sealed entry recorded that, when it expires, and whether and from where it \
              was redeemed. **The URL is a credential and this table does not hold it** -- \
              `H(LP(\"fathom/firmware/token/v1\") || LP(token))` and nothing more, so a database \
              read hands an attacker a hash and a hash cannot be fetched with. It is not \
              key-protected material either: it protects a public vendor image, it is single-use \
              and minutes long, and it wraps no key.",
    },
    TableClaim {
        name: "firmware_windows",
        protection: Protection::NoKeyProtectedMaterial,
        why: "who opened a maintenance's firmware window, when it closes, and who closed it: \
              ids and times. It holds no credential and wraps no key; the URLs it allows are \
              the hashed rows in `firmware_fetch_tokens`.",
    },
    // ---- Sign-off r71: migration 0062's three firmware settings tables ----
    TableClaim {
        name: "firmware_server_settings",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the admin's saved firmware limits (r71): six byte and count limits, the stall \
              time, and the address devices download from, each nullable to mean the settings \
              file's. Who changed them, when, a version, and a row seal. A size limit and a \
              URL a switch reaches are not secrets; the address is checked for shape and \
              cannot carry credentials (`check_fetch_base_url` refuses `user@`). The seal is a \
              MAC, not a key.",
    },
    TableClaim {
        name: "firmware_org_ceilings",
        protection: Protection::NoKeyProtectedMaterial,
        why: "one organisation's firmware ceiling in bytes and whether the admin has locked it, \
              with the reason shown to its Stewards, who changed it, a version and a row seal. \
              The reason is checked: text shaped like a credential is refused \
              (`check_reason`). Nothing here wraps a key.",
    },
    TableClaim {
        name: "firmware_org_settings",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a Steward's own firmware total and download address for their organisation, who \
              set them and when. Both are limits and an address, not secrets, and the address \
              is checked as on `firmware_server_settings`.",
    },
    // ---- ADR-0055 stream (a): migration 0018's two new tables -------------
    //
    // Added at the END of this list, in a labelled block, so the other two
    // ADR-0055 streams' additions land beside them and the merge is
    // mechanical. `operator_account_bindings` (`0019`) and the placement
    // table (`0020`) belong to streams (b) and (c) and are NOT declared here.
    TableClaim {
        name: "backup_codes",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the HASH of a single-use backup code, never the code. \
              `H(LP(\"fathom/credentials/backup/code/v1\") || LP(code))` -- `0018` §C, the same \
              construction `enrolment_tokens` and `firmware_fetch_tokens` already use -- so a \
              database read hands an attacker a SHA-256 digest and a digest cannot be signed in \
              with. The ten codes are returned once, at the moment the app code is confirmed, \
              and are gone from this server before the transaction commits. It is not \
              key-protected material either: it wraps no key, and a one-way hash is not \
              something a key opens.",
    },
    TableClaim {
        name: "password_reset_tokens",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the HASH of a reset token, never the token -- \
              `H(LP(\"fathom/credentials/reset/token/v1\") || LP(token))`, `0018` §D, the same \
              reasoning `enrolment_tokens` carries. Beside it: which account, the SOURCE the \
              request came from (never a destination -- the destination is always \
              `accounts.email`, which is what stops an operator-supplied address being an open \
              relay), when it expires, whether it was spent, and the seal. Every one of those \
              is the audit trail of a reset and is meant to be read. No key, no design payload \
              and no device credential lands here.",
    },
    // ---- ADR-0055 stream (b) --------------------------------------------
    //
    // Added at the END of the list so that the three parallel ADR-0055 streams
    // merge mechanically. Stream (a) claims `backup_codes` and
    // `password_reset_tokens` and `0018`'s new `accounts` columns; stream (c)
    // claims `0020`'s placement table.
    TableClaim {
        name: "operator_account_bindings",
        protection: Protection::NoKeyProtectedMaterial,
        why: "ADR-0055 decision 1's sealed fact: operator X holds the custody on account Y. Two \
              opaque ids, the site-chain `seq` of the entry that created it, a timestamp, and a \
              32-byte seal over the pair. **No secret of any kind**, and deliberately no address \
              -- the address lives on `accounts` and this row points at it, so a database read \
              hands an attacker two ulids. Not key-protected material either: it wraps no key \
              and carries no payload. What the seal gives it is tamper evidence, which \
              `0019`'s own header argues a column on `operators` could not have had without \
              re-sealing every existing row under a key the migration role does not hold.",
    },
    // ADR-0055 stream (c) -- migration `0020_console_placement.sql`.
    TableClaim {
        name: "console_placements",
        protection: Protection::NoKeyProtectedMaterial,
        why: "where the operator console answers: host names, address ranges, the window the \
              change was made under, which operator asked and their signature over it, which \
              operator confirmed it on the new host, and whether it reverted and why. **Host \
              names and CIDR ranges are configuration, not credentials** -- the same values \
              FATHOM_ADMIN_HOSTS and FATHOM_ADMIN_SOURCES carry in the environment, where they \
              are also in the clear, and a reader who has this table already has the \
              environment. There is no free-text column a payload could hide in, and the \
              signature is what a later reader verifies rather than something to keep. **No \
              SMTP value lands here**: `smtp` is one more sealed `site_settings_versions` row \
              (`0015` §F), which is where its ciphertext claim already is.",
    },
    // ADR-0061 round 10 -- migration `0031_design_files.sql`.
    TableClaim {
        name: "design_files",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the design key, like `design_payload`; the file id and design are bound in \
                    the AEAD associated data",
        },
        why: "files attached to docs. The bytes are sealed whole; the file name, size and the \
              gate's result live in the chained design graph. The text of a file has passed the \
              server's credential check and the browser's redaction gate before it is sealed. \
              `nonce`, `key_epoch` and the other columns are not secret.",
    },
    // ---- The password vault (ADR-0042 Mode A, ADR-0071) -- `0042_vault.sql` --
    //
    // Its own schema, `vault`, so the operator plane's grants on `public` never reach it and a
    // schema-wide grant written later for `public` cannot either. Names carry the schema.
    TableClaim {
        name: "vault.keys",
        protection: Protection::KeyProtected {
            columns: &["sealed_private"],
            under: "a key the server never holds: for a person, Argon2id over their passphrase \
                    and the 128-bit vault key from their Emergency Kit (ADR-0043 §6); for the \
                    organisation's recovery key, the secret printed on the recovery sheet",
        },
        why: "each person's vault public key and the organisation's recovery public key, with \
              the account-key signatures that vouch for them. Public keys, fingerprints, KDF \
              parameters and signatures are public by construction; only the sealed private \
              half is key-protected, and the server cannot open it.",
    },
    TableClaim {
        name: "vault.entries",
        protection: Protection::KeyProtected {
            columns: &["meta_ct", "secret_ct"],
            under: "`meta_ct` under the organisation content key with the entry id in the \
                    associated data; `secret_ct` under a per-entry key the browser made, which \
                    the server only ever sees wrapped to recipients' vault keys",
        },
        why: "one stored login. The name, kind and which devices use it are sealed metadata; \
              the password itself is sealed in the browser before it is sent. Owner, version \
              and timestamps are structure, not secrets.",
    },
    TableClaim {
        name: "vault.wraps",
        protection: Protection::KeyProtected {
            columns: &["wrap"],
            under: "ECDH P-256 to one recipient's vault public key, HKDF-SHA256, AES-256-GCM \
                    (storage design §13.7); only that recipient's private key opens it",
        },
        why: "one recipient's copy of one entry's key. `wrap_digest` is a hash of the wrap the \
              signed share commits to, not a secret.",
    },
    TableClaim {
        name: "vault.shares",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the signed list of who holds an entry at one epoch: account ids, key fingerprints \
              and wrap digests, with the sharer's ES256 signature. It must be readable to be \
              checked, and it names no password.",
    },
    TableClaim {
        name: "vault.recovery_uses",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a record that an admin opened an entry with the recovery sheet: who, which entry, \
              when. Written before the wrap is served.",
    },
    // ---- Logins Fathom can use (Mode B, ADR-0071 part two) -- `0043_vault_fathom.sql` --
    TableClaim {
        name: "vault.fathom_copies",
        protection: Protection::KeyProtected {
            columns: &["copy_ct"],
            under: "a per-organisation key derived (HKDF-SHA256) from `vault.key`, a root key \
                    file of its own beside `master.key` and `chain.key`; the organisation, \
                    login, epoch and key id are bound in the associated data",
        },
        why: "Fathom's own copy of a login its owner let it use. Only `copy_ct` is the login; \
              the consent statement, signatures, fingerprints and states are what make the \
              change auditable and must be readable to be checked.",
    },
    TableClaim {
        name: "vault.fathom_reads",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a record that Fathom opened a login: which one, for what, on which device, at \
              whose request. Written, with its chain entry, before the copy is opened.",
    },
    // ---- Breach checks (ADR-0071 part three) -- `0044_vault_breach.sql` --
    TableClaim {
        name: "vault.breach_policy",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the organisation's breach-check settings: on or off, how often, warn or refuse, per \
              kind of login. Settings, not secrets; changes are on the organisation's history.",
    },
    TableClaim {
        name: "vault.breach_results",
        protection: Protection::NoKeyProtectedMaterial,
        why: "whether a holder's browser found a login's password in a breach list, and when. \
              One bit per login and epoch; the password and its hash never reach the server.",
    },
    // ---- Outside vaults (ADR-0071 part four) -- `0045_vault_outside.sql` --
    TableClaim {
        name: "vault.outside_connections",
        protection: Protection::KeyProtected {
            columns: &["secret_ct"],
            under: "a per-organisation key derived (HKDF-SHA256) from `vault.key`; the \
                    organisation, connection and key id are bound in the associated data",
        },
        why: "a member's connection to their own outside vault. Only `secret_ct` is secret: the \
              API key and the organisation key their browser opened. The address, the \
              collection's id and name, the device id and the state are what an admin sees \
              and must be readable. Disconnecting empties `secret_ct`.",
    },
    TableClaim {
        name: "vault.outside_items",
        protection: Protection::KeyProtected {
            columns: &["meta_ct"],
            under: "the same `vault.key`-derived key under its own tag; the organisation, item \
                    and key id are bound in the associated data",
        },
        why: "a login pulled from an outside vault: its name, kind and devices, sealed. The \
              password is never stored; it is read from the outside vault at each use.",
    },
    TableClaim {
        name: "vault.outside_reads",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a record that Fathom read a pulled login: which one, for what, on which device, at \
              whose request. Written, with its chain entry, before the item is opened.",
    },
    // ADR-0072 -- migration `0046_ai_access_keys.sql`.
    TableClaim {
        name: "ai_policies",
        protection: Protection::NoKeyProtectedMaterial,
        why: "one row per organisation: whether AI keys are allowed there, the account ids that \
              may make keys, the most any key may see (`layout`, `addresses`, `notes`), the \
              longest a key lasts, and the folder ids where a second person accepts ideas. \
              `row_seal` is an HMAC over that row, which a key opens nothing with.",
    },
    TableClaim {
        name: "ai_keys",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the PUBLIC half of a P-256 key a person's own computer made, its owner, its label, \
              its folders and tiers, when it ends and who stopped it and why. **The private half \
              never reaches this server** (ADR-0072 decision 3): a database read hands an \
              attacker a public key, which verifies a signature and cannot make one. \
              A connector grant (`kind = 'connector'`, ADR-0072 decision 15) has no key at \
              all, only the client id of the app it was given to, which is public. \
              `row_seal` is an HMAC over the row so a widened row is refused, not obeyed.",
    },
    TableClaim {
        name: "ai_key_directory",
        protection: Protection::NoKeyProtectedMaterial,
        why: "which organisation a key id belongs to, read before any organisation is chosen so \
              the request can be verified inside it. Two ids, nothing else.",
    },
    TableClaim {
        name: "ai_request_nonces",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the HASH of each spent request nonce and when it may be forgotten, so a replayed \
              request is refused. `H(LP(\"fathom/ai/nonce/v1\") || LP(key_id) || LP(nonce))`; a \
              nonce is not a secret even before it is hashed.",
    },
    TableClaim {
        name: "ai_key_use",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a count of requests per key per day, the last time and the address it came from, \
              shown to the key's owner and the organisation's Stewards.",
    },
    TableClaim {
        name: "ai_site_switch",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the operator's one switch for AI on this server: allowed or not, the reason they \
              gave, who and when, and a seal under the site row key.",
    },
    TableClaim {
        name: "ai_recommendations",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under:
                "the organisation's content key, under the tenant key; the idea id, design, key \
                    and owner are bound in the AEAD associated data",
        },
        why: "an AI's idea for a design: the title, reason and steps are sealed whole after each \
              line has passed the credential check. Dismissing one seals an empty body in its \
              place. The design id, state, who decided and `step_count` are not secret.",
    },
    TableClaim {
        name: "order_job_holds",
        protection: Protection::NoKeyProtectedMaterial,
        why: "which account holds which order job: the order id, the job's key from its \
              definition and the account, of the same kind as `orders.status` and \
              `order_events.by_account`. No answer, name or note.",
    },
    TableClaim {
        name: "ai_order_notes",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under:
                "the organisation's content key, under the tenant key; the note id, order, job, \
                    key and owner are bound in the AEAD associated data",
        },
        why: "an AI's few words on an order job its person picked up, sealed whole after the \
              credential check. Dismissing one seals an empty body in its place. The order, \
              job, state and who decided are not secret.",
    },
    TableClaim {
        name: "ai_design_changes",
        protection: Protection::NoKeyProtectedMaterial,
        why: "that an AI connection made a change to a design (ADR-0077): the design, batch and \
              version, the connection and its owner, how many operations and when. No text: \
              the summary is the batch label inside the sealed change.",
    },
    TableClaim {
        name: "ai_oauth_clients",
        protection: Protection::NoKeyProtectedMaterial,
        why: "an AI app that registered itself for the connector sign-in (RFC 7591): the id this \
              server gave it, the name it gave, and the addresses it may return to. A public \
              client: there is no client secret, here or anywhere.",
    },
    TableClaim {
        name: "ai_oauth_codes",
        protection: Protection::NoKeyProtectedMaterial,
        why: "a one-minute sign-in code, stored only as a labelled SHA-256 of 32 random bytes, \
              so a database read cannot be traded for a token. Beside it: the grant, the app, \
              its return address, the PKCE challenge (itself a hash) and when it was spent.",
    },
    TableClaim {
        name: "ai_oauth_tokens",
        protection: Protection::NoKeyProtectedMaterial,
        why: "access and refresh tokens, stored only as a labelled SHA-256 of 32 random bytes; \
              the token itself exists only in the app that holds it. Beside it: the grant, the \
              sign-in it belongs to, its kind, and when it ends or was spent.",
    },
    TableClaim {
        name: "estate_rows",
        protection: Protection::KeyProtected {
            columns: &["sealed"],
            under: "the estate index key, derived from the tenant key by HKDF under its own \
                    label (ADR-0079 decision 3)",
        },
        why: "one row per device, card, optic, power supply or spare in a design: its name, \
              model, serial, place, addresses and ports, sealed. Beside it in the clear: the \
              design and element ids, the kind and the design version it was built from.",
    },
    TableClaim {
        name: "estate_terms",
        protection: Protection::NoKeyProtectedMaterial,
        why: "keyed hashes (HMAC under a key derived from the tenant key) of the words a row is \
              found by, beside the design and element ids. A hash cannot be read back; what \
              the database learns is which rows share a term (ADR-0079 decision 3).",
    },
    TableClaim {
        name: "estate_tags",
        protection: Protection::KeyProtected {
            columns: &["sealed"],
            under: "the estate index key, derived from the tenant key by HKDF under its own \
                    label (ADR-0079 decision 3)",
        },
        why: "one row per design (migration 0160, sign-off d86): every tag the design holds and \
              how many things carry it, sealed. In the clear: the design id and the version it \
              was built from.",
    },
    TableClaim {
        name: "estate_addresses",
        protection: Protection::NoKeyProtectedMaterial,
        why:
            "one row per design (migrations 0308 and 0309): keyed hashes (HMAC under a key derived from the \
              tenant key) of the IP addresses and address blocks drawn in it, beside the design id and the version it \
              was built from. A hash cannot be read back; what the database learns is which \
              designs share an address.",
    },
    TableClaim {
        name: "estate_built",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the design version each design's index rows were last built from. Ids and a \
              number.",
    },
    TableClaim {
        name: "work_numbers",
        protection: Protection::NoKeyProtectedMaterial,
        why: "the Fathom number of each piece of work (a plan, an issue, a spare that is out), \
              beside its design and element ids. Ids and a number (sign-off r74).",
    },
    TableClaim {
        name: "ai_ipam_ideas",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation's content key, under the tenant key; the idea id, key, owner \
                    and kind are bound in the AEAD associated data",
        },
        why: "an AI's idea for the organisation's IP plan (migration 0133, MOD-3): the record's \
              fields and the reason are sealed whole after every string has passed the \
              credential check. Dismissing one seals an empty body in its place. The kind, \
              folder id, state, who decided and the record an accepted one made are ids and \
              tokens.",
    },
    TableClaim {
        name: "ipam_records",
        protection: Protection::KeyProtected {
            columns: &["sealed"],
            under: "the IP plan store key, derived from the tenant key by HKDF under its own \
                    label `fathom/ip-plan/v1` (ADR-0083 decision 1)",
        },
        why: "one record of the organisation's IP plan (a prefix, range, address, reservation, \
              VRF, route target, VLAN group, VLAN, ASN range or ASN): its fields, sealed. Beside \
              it in the clear: its id, kind, folder id, version and the tenant key epoch.",
    },
    TableClaim {
        name: "ipam_unique",
        protection: Protection::NoKeyProtectedMaterial,
        why: "keyed hashes (HMAC under a key derived from the tenant key) of a record's VRF and \
              network, beside the record id, so the database refuses a duplicate. What it learns \
              is which records share a network (ADR-0083 decision 5).",
    },
    TableClaim {
        name: "ipam_allocations",
        protection: Protection::NoKeyProtectedMaterial,
        why: "keyed hashes of what asked for a block (an allocation key such as a work number \
              and slot), beside the record and parent ids, so the same request gets the same \
              answer (ADR-0083 decision 5).",
    },
    TableClaim {
        name: "account_passkeys",
        protection: Protection::NoKeyProtectedMaterial,
        why: "ADR-0100's passkeys: a credential id the authenticator chose, a P-256 PUBLIC key, \
              the relying-party id it is scoped to, the owner's own name for it, the WebAuthn \
              flags and signature counter, and the times. A public key is what a verifier is \
              meant to hold; the private key never leaves the authenticator. `row_seal` is a MAC \
              under the site row key (`authority::row_seal`), not a ciphertext and not a wrapped \
              key: it makes a key swapped in the table unverifiable, it hides nothing.",
    },
    TableClaim {
        name: "passkey_challenges",
        protection: Protection::NoKeyProtectedMaterial,
        why: "ADR-0100's registration challenges: 32 random bytes, whose they are, which session \
              asked, and when they expire. A challenge is sent to the browser in the clear by \
              design (W3C WebAuthn Level 3, 25 Aug 2026, §13.5.3) and is spent once.",
    },
    // ---- 0090, which organisations a session has opened (#50, #86) ----------
    TableClaim {
        name: "session_organisations",
        protection: Protection::NoKeyProtectedMaterial,
        why: "one row the first time a session opens an organisation: the session id, the \
              organisation id, the session's own account id (a foreign key to the session's \
              principal) and a time. Ids and a time, nothing that was ever secret; it decides \
              which sessions an organisation's Steward sees and may end.",
    },
    TableClaim {
        name: "organisation_sign_outs",
        protection: Protection::NoKeyProtectedMaterial,
        why: "per organisation and person, the latest time a Steward signed them out there, \
              as a whole second: ids and a number. Sessions issued before it are refused in \
              that organisation.",
    },
    TableClaim {
        name: "view_link_settings",
        protection: Protection::NoKeyProtectedMaterial,
        why: "per organisation, whether view links are allowed, a generation number, and who \
              changed it when (#50, 0091): a flag, a number, an id and a time.",
    },
    TableClaim {
        name: "view_links",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation content key, which is wrapped under the tenant key",
        },
        why: "a view link's snapshot of a design (#50, 0091): one sealed blob holding the \
              narrowed design, its name and the catalogue models it uses. The plaintext \
              columns are ids, the SHA-256 of the link's token (never the token), times, the \
              two ticks and open counts.",
    },
    TableClaim {
        name: "purchase_keys",
        protection: Protection::KeyProtected {
            columns: &["wrapped_key"],
            under: "the tenant key, which is itself wrapped under the master key",
        },
        why: "one random data key per organisation for Purchases (0320, ADR-0111 decision 1.6). The \
              other columns are an id, epochs, a nonce, a status and a write count.",
    },
    TableClaim {
        name: "purchase_suppliers",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation's purchases key, which is wrapped under the tenant key",
        },
        why: "a supplier's name, sealed (0320). Plaintext: ids, a keyed hash of the name, a \
              version, who and when.",
    },
    TableClaim {
        name: "purchases",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation's purchases key, which is wrapped under the tenant key",
        },
        why: "a purchase's PO number, deliver-to place and contact line, and a supplier's name as \
              typed on one a slip started, sealed (0320, 0321). Plaintext: ids, keyed hashes of \
              the PO number and the typed name, versions, state, who and when.",
    },
    TableClaim {
        name: "purchase_lines",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation's purchases key, which is wrapped under the tenant key",
        },
        why: "a line's part, model, description, quantity, place and note, sealed (0320). \
              Plaintext: ids, a revision, who and when.",
    },
    TableClaim {
        name: "purchase_prices",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation's purchases key, which is wrapped under the tenant key",
        },
        why: "a line's price and currency, sealed under its own label (0320). Plaintext: ids, \
              a revision, who and when.",
    },
    TableClaim {
        name: "purchase_slips",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation's purchases key, which is wrapped under the tenant key",
        },
        why: "a packing slip's number, back-order counts and reason, sealed (0321). Plaintext: \
              ids, the phone's receive id, a keyed digest of what it sent, a keyed hash of the \
              number, a revision, who and when.",
    },
    TableClaim {
        name: "purchase_units",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation's purchases key, which is wrapped under the tenant key",
        },
        why: "one received unit's serial number, sealed (0321). Plaintext: ids, its slip and \
              line, its place on the slip, a revision, who and when, and where it went (node, \
              Unsorted entry and claim ids).",
    },
    TableClaim {
        name: "purchase_node_ids",
        protection: Protection::NoKeyProtectedMaterial,
        why: "append-only: every node id Purchases gave out, its design, its unit, who asked and \
              when (0321, ADR-0111 7.1). Ids and times, no name, serial or price.",
    },
    TableClaim {
        name: "purchase_put_backs",
        protection: Protection::KeyProtected {
            columns: &["ciphertext"],
            under: "the organisation's purchases key, which is wrapped under the tenant key",
        },
        why: "the reason a unit was put back to waiting, as typed, sealed (0321, ADR-0111 7.4). \
              Plaintext: ids, who and when.",
    },
    TableClaim {
        name: "purchase_files",
        protection: Protection::KeyProtected {
            columns: &["name_ciphertext", "ciphertext"],
            under: "the organisation's purchases key, which is wrapped under the tenant key",
        },
        why: "a purchase's file: its bytes, and its name and type, sealed (0322). Plaintext: \
              ids, the kind, the size, a revision, who and when.",
    },
    TableClaim {
        name: "purchase_grants",
        protection: Protection::NoKeyProtectedMaterial,
        why: "append-only signed Purchases access (0323): ids, the level words, membership act ids, \
              an end date, fingerprints, a 64-byte signature, a chain sequence and a seal. Who \
              may see prices, readable from a dump as the permission map is.",
    },
];

/// Schemas a migration may create besides `public`. Each one's tables are named `schema.table`
/// in [`TABLES`] and are held to the same claims.
const SCHEMAS: &[&str] = &["vault"];

/// Object kinds a migration may create that are not themselves a place to
/// store row data: an index accelerates reads of an already-allowed table,
/// and a row-level-security policy is an access rule, not a place to put
/// rows. Both are still read off the SQL by [`created_objects`] and reported
/// by name, so a `CREATE INDEX`/`CREATE POLICY` on a table that is not on
/// [`TABLES`] is still visible in a diff, just not failed here --
/// there would be no table for it to index or govern in the first place.
///
/// `role` joined the list with `migrations/0005_planes.sql`: a database role
/// is a principal a connection authenticates as, not a relation, and it holds
/// no rows at all. Which roles exist and what they may read is checked by
/// `tests/planes.rs`, table by table, off the live schema.
/// `function` and `trigger` joined the list with
/// `migrations/0009_chains_at_three_levels.sql`. Neither holds a row: a
/// trigger is a rule attached to a table that already has to be declared
/// above, and the function it calls raises an exception and returns nothing.
/// Both are still read off the SQL by [`created_objects`] and reported by
/// name, so one appearing on a table that is not in [`TABLES`] is visible in a
/// diff. A `CONSTRAINT TRIGGER` (`migrations/0025_credential_seal.sql`) is a
/// trigger with a firing time, and holds no rows either.
const NON_STORAGE_KINDS: &[&str] = &["index", "policy", "role", "function", "trigger"];

/// Every migration file on disk, read from the directory rather than from
/// the `MIGRATIONS` constant -- so a file added and not yet wired in is
/// still checked.
fn migration_files() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("migrations/ must exist") {
        let path = entry.expect("readable entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("sql") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .expect("a file name")
            .to_string();
        let sql = std::fs::read_to_string(&path).expect("readable migration");
        out.push((name, sql));
    }
    out.sort();
    assert!(!out.is_empty(), "no migrations were found to check");
    out
}

/// Strip `--` line comments and `/* */` blocks, so a table named only inside
/// a comment is not counted -- and, more importantly, so a real
/// `CREATE TABLE` cannot be hidden from this test by putting a decoy in a
/// comment.
fn strip_comments(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let bytes: Vec<char> = sql.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == '-' && bytes.get(i + 1) == Some(&'-') {
            while i < bytes.len() && bytes[i] != '\n' {
                i += 1;
            }
        } else if bytes[i] == '/' && bytes.get(i + 1) == Some(&'*') {
            i += 2;
            while i < bytes.len() && !(bytes[i] == '*' && bytes.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// Every identifier this SQL creates, by object kind.
///
/// Deliberately blunt: it looks for `CREATE`, skips the modifiers PostgreSQL
/// allows between `CREATE` and the object kind, and takes the next
/// identifier. A blunt reader that over-reports is the right failure
/// direction here -- a false positive is one line in this file explaining
/// why an object is fine; a false negative is a table nobody noticed.
/// Replace every single-quoted SQL string literal with a space, and return
/// the literals alongside.
///
/// **Why this was needed, and what it costs.** `0007` writes
/// `CHECK (entry_type IN ('create', 'update', 'reencrypt'))`, and the blunt
/// reader below saw `create` followed by `update` and reported that the
/// migration creates "an update called reencrypt". A word inside a string
/// literal is data, not DDL.
///
/// The cost is that DDL hidden inside a literal -- `EXECUTE 'CREATE TABLE
/// ...'` -- would stop being seen, so
/// [`no_migration_hides_ddl_inside_a_string_literal`] checks the literals
/// themselves. Two narrow checks beat one blunt one that has to be argued
/// with every time a constraint mentions a verb.
fn strip_string_literals(sql: &str) -> (String, Vec<String>) {
    let mut out = String::with_capacity(sql.len());
    let mut literals = Vec::new();
    let chars: Vec<char> = sql.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '\'' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        i += 1;
        let mut literal = String::new();
        while i < chars.len() {
            if chars[i] == '\'' {
                // '' is an escaped quote inside a literal, not the end of one.
                if chars.get(i + 1) == Some(&'\'') {
                    literal.push('\'');
                    i += 2;
                    continue;
                }
                i += 1;
                break;
            }
            literal.push(chars[i]);
            i += 1;
        }
        literals.push(literal);
        out.push(' ');
    }
    (out, literals)
}

fn created_objects(sql: &str) -> Vec<(String, String)> {
    const MODIFIERS: &[&str] = &[
        "or",
        "replace",
        "unlogged",
        "temporary",
        "temp",
        "global",
        "local",
        "unique",
        "materialized",
        "recursive",
        "if",
        "not",
        "exists",
        // `CREATE CONSTRAINT TRIGGER` (`0025`) is a trigger; without this the
        // reader files it as a thing of kind `constraint` called `trigger`.
        "constraint",
    ];
    let (cleaned, _literals) = strip_string_literals(&strip_comments(sql));
    let cleaned = cleaned.to_ascii_lowercase();
    let words: Vec<&str> = cleaned
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
        .filter(|w| !w.is_empty())
        .collect();

    let mut found = Vec::new();
    let mut i = 0;
    while i < words.len() {
        if words[i] != "create" {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < words.len() && MODIFIERS.contains(&words[j]) {
            j += 1;
        }
        if j >= words.len() {
            break;
        }
        let kind = words[j].to_string();
        // Skip the modifiers that can also follow the kind: `IF NOT EXISTS`.
        let mut k = j + 1;
        while k < words.len() && MODIFIERS.contains(&words[k]) {
            k += 1;
        }
        if k < words.len() {
            found.push((kind, words[k].to_string()));
        }
        i = j + 1;
    }
    found
}

fn allowed_table_names() -> BTreeSet<String> {
    TABLES.iter().map(|t| t.name.to_string()).collect()
}

#[test]
fn every_table_the_migrations_create_is_on_the_allowlist() {
    let allowed = allowed_table_names();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (name, sql) in migration_files() {
        for (kind, ident) in created_objects(&sql) {
            if kind != "table" {
                continue;
            }
            assert!(
                allowed.contains(&ident),
                "{name} creates a table called `{ident}`, which is not in this test's \
                 `TABLES`. That list is the whole control: a table must be declared there as \
                 either carrying no key-protected material, with a stated reason, or as \
                 key-protected, naming the columns and the key that protects them."
            );
            seen.insert(ident);
        }
    }
    assert_eq!(
        seen, allowed,
        "the migrations must create every table on the allowlist, and nothing this test has not \
         been told about"
    );
}

#[test]
fn the_migrations_create_no_view_sequence_or_other_undeclared_place_to_put_rows() {
    // A view, materialised view or sequence is still a place data could end
    // up; an index or a row-level-security policy is not. G8's original
    // point ("this order stores NOTHING") is preserved for every OTHER kind
    // of object -- it just no longer covers `table` itself, which has its
    // own allowlist above.
    for (name, sql) in migration_files() {
        for (kind, ident) in created_objects(&sql) {
            assert!(
                kind == "table"
                    || NON_STORAGE_KINDS.contains(&kind.as_str())
                    || (kind == "schema" && SCHEMAS.contains(&ident.as_str())),
                "{name} creates a {kind} called `{ident}`, which is neither an allowlisted table \
                 nor one of {NON_STORAGE_KINDS:?}. Anything else is an undeclared place to put \
                 rows."
            );
        }
    }
}

#[test]
fn the_checker_itself_detects_what_it_is_looking_for() {
    // A test that only ever passes is not evidence. Drive the reader over
    // SQL it MUST flag, so a change that broke it would be caught here
    // rather than by the absence of an error.
    let cases = [
        ("CREATE TABLE tenants (id uuid);", "tenants"),
        ("create unlogged table Designs (id uuid);", "designs"),
        ("CREATE TABLE IF NOT EXISTS users (id uuid);", "users"),
        ("CREATE\n  TABLE\n  nodes (id uuid);", "nodes"),
        (
            "CREATE TABLE IF NOT EXISTS vault.keys (id text);",
            "vault.keys",
        ),
    ];
    for (sql, expected) in cases {
        let found = created_objects(sql);
        assert!(
            found.iter().any(|(k, n)| k == "table" && n == expected),
            "the reader missed `{expected}` in: {sql}\nsaw: {found:?}"
        );
    }

    // ...and it must not be fooled by a decoy in a comment.
    let decoy = "-- CREATE TABLE tenants (id uuid);\nCREATE TABLE _fathom_migrations (a int);";
    let found = created_objects(decoy);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].1, "_fathom_migrations");

    // A view is reported as a view, not silently ignored -- and not
    // mistaken for one of the non-storage kinds this test allows.
    let view = "CREATE MATERIALIZED VIEW estate AS SELECT 1;";
    assert!(created_objects(view).iter().any(|(k, _)| k == "view"));
    assert!(!NON_STORAGE_KINDS.contains(&"view"));

    // A policy and an index must both be recognised as their own kinds
    // (never silently folded into "table"), which is what lets the other
    // test above tell them apart from an undeclared storage object.
    let policy = "CREATE POLICY p ON scopes USING (true);";
    assert!(created_objects(policy)
        .iter()
        .any(|(k, n)| k == "policy" && n == "p"));
    let index = "CREATE INDEX idx ON scopes (path);";
    assert!(created_objects(index)
        .iter()
        .any(|(k, n)| k == "index" && n == "idx"));
    // ...and a role, which `migrations/0005_planes.sql` creates inside a
    // `DO $$ ... $$` block. If the reader stopped seeing it, a `CREATE TABLE`
    // in the same block would stop being seen too.
    let role = "DO $$ BEGIN CREATE ROLE fathom_operator NOLOGIN; END $$;";
    assert!(created_objects(role)
        .iter()
        .any(|(k, n)| k == "role" && n == "fathom_operator"));
}

#[test]
fn every_embedded_migration_matches_a_file_on_disk() {
    // `include_str!` means the binary carries the SQL, so a file could be
    // renamed or removed and the binary would not notice. This test is the
    // thing that notices.
    let on_disk: BTreeSet<String> = migration_files().into_iter().map(|(n, _)| n).collect();
    let embedded: BTreeSet<String> = fathom_server::migrate::MIGRATIONS
        .iter()
        .map(|m| m.name.to_string())
        .collect();
    assert_eq!(
        on_disk, embedded,
        "the migrations on disk and the ones embedded in the binary differ"
    );

    for m in fathom_server::migrate::MIGRATIONS {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("migrations")
            .join(m.name);
        let sql = std::fs::read_to_string(&path).expect("readable migration");
        assert_eq!(
            sql, m.sql,
            "{} on disk differs from the embedded copy",
            m.name
        );
    }
}

/// The static SQL scan above proves what the migration *text* declares. This
/// proves what a real, migrated database actually contains -- the two could
/// disagree if, say, a table were created by something other than a
/// `CREATE TABLE` this reader recognises.
#[tokio::test]
async fn the_real_database_holds_exactly_the_allowed_tables() {
    let pool = support::migrated_pool().await;
    let client = pool.get().await.expect("connection");
    let rows = client
        .query(
            "SELECT CASE WHEN schemaname = 'public' THEN tablename \
                    ELSE schemaname || '.' || tablename END \
               FROM pg_tables WHERE schemaname NOT IN ('pg_catalog', 'information_schema')",
            &[],
        )
        .await
        .expect("list tables");
    let schemas: BTreeSet<String> = client
        .query(
            "SELECT nspname FROM pg_namespace \
              WHERE nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast') \
                AND nspname NOT LIKE 'pg_temp_%' AND nspname NOT LIKE 'pg_toast_temp_%'",
            &[],
        )
        .await
        .expect("list schemas")
        .iter()
        .map(|r| r.get::<_, String>(0))
        .collect();
    let expected_schemas: BTreeSet<String> = std::iter::once("public")
        .chain(SCHEMAS.iter().copied())
        .map(String::from)
        .collect();
    assert_eq!(
        schemas, expected_schemas,
        "the database holds a schema this test was not told about, or lost one"
    );
    let actual: BTreeSet<String> = rows.iter().map(|r| r.get::<_, String>(0)).collect();

    assert_eq!(
        actual,
        allowed_table_names(),
        "the real database's tables must match `TABLES` exactly -- if this fails, \
         something is creating (or has stopped creating) a table that the static SQL scan above \
         did not catch"
    );
}

/// Every column declared as holding key-protected material exists, and is
/// `bytea`.
///
/// **Why the type matters.** Ciphertext in a `text` column means somebody
/// chose an encoding, and an encoding is where a plaintext copy gets kept "for
/// debugging". `bytea` also means a `::text` cast renders hex rather than
/// whatever the bytes happen to spell, which is what makes the sweep below
/// able to search a whole database uniformly.
#[tokio::test]
async fn every_declared_ciphertext_column_exists_and_is_bytea() {
    let pool = support::migrated_pool().await;
    let client = pool.get().await.expect("connection");

    let mut checked = 0;
    for table in TABLES {
        let Protection::KeyProtected { columns, under } = table.protection else {
            continue;
        };
        assert!(
            !under.is_empty(),
            "{} is declared key-protected without naming the key",
            table.name
        );
        for column in columns {
            let (schema, bare) = table.name.split_once('.').unwrap_or(("public", table.name));
            let row = client
                .query_opt(
                    "SELECT data_type FROM information_schema.columns \
                     WHERE table_schema = $1 AND table_name = $2 AND column_name = $3",
                    &[&schema, &bare, column],
                )
                .await
                .expect("read the column's type");
            let data_type: String = row
                .unwrap_or_else(|| {
                    panic!(
                        "{}.{column} is declared as holding key-protected material and does not \
                         exist",
                        table.name
                    )
                })
                .get(0);
            assert_eq!(
                data_type, "bytea",
                "{}.{column} holds key-protected material and is {data_type}, not bytea",
                table.name
            );
            checked += 1;
        }
    }
    assert!(
        checked >= 5,
        "only {checked} key-protected columns were checked; the hierarchy has at least five \
         (three wrapped keys, one payload, and organisation chain metadata)"
    );
}

/// **The one that tests the claim.**
///
/// Write a design carrying a distinctive marker through the real write path,
/// then sweep every column of every row of every table for it — as a
/// superuser, so row-level security hides nothing — and require that it
/// appears nowhere. Then sweep for a value that IS in the clear and require
/// that it appears, so the sweep cannot pass by scanning nothing.
#[tokio::test]
async fn a_marker_written_as_a_design_appears_in_no_column_of_any_table() {
    use fathom_server::crypto::Key32;
    use fathom_server::keys::KeyRing;
    use fathom_server::repo::ScopeKind;
    use fathom_server::{designs, repo};

    // The same master key every other test in this crate uses: ADR-0043 §4
    // allows one active master key per database, so a second one here would
    // be refused -- which is itself correct behaviour, and tested in
    // `tests/design_storage.rs`.
    let ring = KeyRing::from_keys(Key32::from_bytes([21; 32]), Key32::from_bytes([71; 32]));
    let pool = support::migrated_pool().await;

    let stamp = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    // Two values: one that must never be stored in the clear, one that is
    // deliberately in the clear and is the positive control.
    let marker = format!("SWEEPMARKER-{stamp}-10.1.1.0/24-core-fw-01");
    let in_the_clear = format!("SWEEPCONTROL-{stamp}");

    let account = repo::create_account(&pool, &format!("sweep-{stamp}@example.test"), "Sweeper")
        .await
        .expect("account");
    let org = repo::create_organisation(&pool, account.id, &in_the_clear)
        .await
        .expect("organisation");
    let network = repo::create_scope(
        &pool,
        org.id,
        account.id,
        None,
        ScopeKind::Network,
        "sweep network",
    )
    .await
    .expect("network");
    let design = designs::create_design(&pool, org.id, account.id, network.id)
        .await
        .expect("design");
    designs::write_version(
        &pool,
        &ring,
        org.id,
        account.id,
        design,
        format!(r#"{{"devices":[{{"name":"{marker}"}}]}}"#).as_bytes(),
        1,
    )
    .await
    .expect("write the design");

    let found_marker = sweep(&marker).await;
    assert!(
        found_marker.is_empty(),
        "the design's marker was found in the clear in: {found_marker:?}. A design payload may \
         be stored, and it may only be stored ENCRYPTED -- including in any audit, metadata or \
         diagnostic column."
    );

    // The positive control. If this fails, the sweep is broken, and the
    // assertion above proved nothing.
    let found_control = sweep(&in_the_clear).await;
    assert!(
        found_control.contains(&"organisations".to_string()),
        "the sweep did not find a value that IS stored in the clear ({in_the_clear}), so it \
         cannot be trusted to have looked for the marker either. Found: {found_control:?}"
    );
}

/// Every table in which `needle` appears, as text or as the hex a `bytea`
/// renders to.
///
/// Casting a whole row to `text` is what makes this uniform: every column of
/// every type arrives in one string, `bytea` included, so a column added later
/// is swept without this function being edited.
async fn sweep(needle: &str) -> Vec<String> {
    let client = support::superuser_client_on_test_database().await;
    let hex: String = needle.bytes().map(|b| format!("{b:02x}")).collect();

    let tables: Vec<(String, String)> = client
        .query(
            "SELECT CASE WHEN schemaname = 'public' THEN tablename \
                    ELSE schemaname || '.' || tablename END, \
                    quote_ident(schemaname) || '.' || quote_ident(tablename) \
               FROM pg_tables WHERE schemaname NOT IN ('pg_catalog', 'information_schema')",
            &[],
        )
        .await
        .expect("list tables")
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    assert!(
        !tables.is_empty(),
        "no tables to sweep is not a passing state"
    );

    let mut hits = Vec::new();
    for (name, quoted) in tables {
        let rows = client
            .query(&format!("SELECT t::text FROM {quoted} t"), &[])
            .await
            .unwrap_or_else(|e| panic!("sweep {name}: {e}"));
        for row in rows {
            let rendered: Option<String> = row.get(0);
            let Some(rendered) = rendered else { continue };
            if rendered.contains(needle) || rendered.to_ascii_lowercase().contains(&hex) {
                hits.push(name.clone());
                break;
            }
        }
    }
    hits
}

/// The complement to [`strip_string_literals`]: nothing may create a place to
/// put rows from inside a string literal, where the reader above no longer
/// looks.
///
/// This is the `EXECUTE format('CREATE TABLE %I ...')` shape. No migration in
/// this chain does it, and if one ever wants to, it should be an argued change
/// to this test rather than a quiet bypass of the one above.
#[test]
fn no_migration_hides_ddl_inside_a_string_literal() {
    const HIDDEN: &[&str] = &[
        "create table",
        "create unlogged table",
        "create view",
        "create materialized view",
        "create sequence",
        "create temp table",
        "create temporary table",
    ];
    for (name, sql) in migration_files() {
        let (_, literals) = strip_string_literals(&strip_comments(&sql));
        for literal in literals {
            let flat = literal.to_ascii_lowercase();
            let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
            for shape in HIDDEN {
                assert!(
                    !flat.contains(shape),
                    "{name} has `{shape}` inside a string literal. The object reader strips \
                     literals so that a CHECK constraint naming a verb is not mistaken for DDL; \
                     dynamic DDL would therefore pass unseen."
                );
            }
        }
    }
}

/// The literal stripper itself, driven over what it must and must not do.
#[test]
fn the_literal_stripper_keeps_ddl_and_drops_data() {
    let (stripped, literals) =
        strip_string_literals("CHECK (t IN ('create', 'update'));\nCREATE TABLE x (a int);");
    assert_eq!(literals, vec!["create".to_string(), "update".to_string()]);
    assert!(stripped.contains("CREATE TABLE x"), "{stripped}");
    assert!(!stripped.contains("'create'"), "{stripped}");

    // A doubled quote is an escaped quote, not the end of the literal: a
    // stripper that got this wrong would resynchronise on the wrong side and
    // could hide real DDL after it.
    let (stripped, literals) =
        strip_string_literals("SELECT 'it''s fine'; CREATE TABLE y (a int);");
    assert_eq!(literals, vec!["it's fine".to_string()]);
    assert!(stripped.contains("CREATE TABLE y"), "{stripped}");

    // And the reader, driven over the exact shape that caught this out.
    let sql = "CREATE TABLE chain_entries (entry_type text CHECK (entry_type IN ('create', \
               'update', 'reencrypt')));";
    let found = created_objects(sql);
    assert_eq!(
        found,
        vec![("table".to_string(), "chain_entries".to_string())],
        "{found:?}"
    );
}

/// Every declaration says something. A blank reason is an entry someone added
/// to make a test pass, which is the failure mode this list exists to prevent
/// — the list is only a control while each line of it is a sentence somebody
/// had to be willing to write.
#[test]
fn every_table_declares_a_reason_and_no_table_is_declared_twice() {
    let mut seen = BTreeSet::new();
    for table in TABLES {
        assert!(
            seen.insert(table.name),
            "{} is declared twice in TABLES",
            table.name
        );
        assert!(
            table.why.len() > 40,
            "{} is declared with no real reason: {:?}",
            table.name,
            table.why
        );
        if let Protection::KeyProtected { columns, under } = table.protection {
            assert!(
                !columns.is_empty(),
                "{} is declared key-protected and names no column",
                table.name
            );
            assert!(
                under.len() > 10,
                "{} is declared key-protected and does not say under which key",
                table.name
            );
        }
    }
    assert!(
        TABLES
            .iter()
            .any(|t| matches!(t.protection, Protection::KeyProtected { .. })),
        "no table is declared key-protected. Since 0007 at least three are, and a list that \
         claims otherwise is the old premise coming back."
    );
}
