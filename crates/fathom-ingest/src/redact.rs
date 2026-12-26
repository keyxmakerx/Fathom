//! Stage 4 — **the gate** (`14` §9).
//!
//! *"NOTHING PASSES UNGATED."* Position is not negotiable: the gate runs after
//! shape and before bind, so no stage that produces anything durable has ever
//! held pre-redaction text. ADR-0002's amended invariant 3 is the contract —
//! *"A pasted capture may contain a credential; it is redacted at the ingest
//! gate and the unredacted text never reaches the encryptor."*
//!
//! Three structural properties ship here (`14` §9.1's table, slice half):
//! the graph side cannot hold a secret because `SecretPlaceholder` has no
//! text constructor; the capture text is private to [`RedactedCapture`],
//! which only this module constructs; and every stage after the gate reads
//! either that capture or the tree's post-gate segments, where a redacted
//! position holds marker text and carries the `redacted` flag.

use std::collections::{BTreeMap, BTreeSet};

use crate::dict::{self, Dictionary, Match, PathSeg, ValueSpec};
use crate::frame::{ByteSpan, LineOrdinal, LineOutcome, LogicalLine, Outcome};
use crate::lex::{self, TokenKind};
use crate::shape::{self, Stmt, StmtIdx, StmtTree, UnshapedLine};

/// Only the gate constructs one; the text field is private (14 §9.1's
/// "CaptureStore::insert takes a RedactedCapture" property, at this slice's
/// boundary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactedCapture {
    text: String,
}

impl RedactedCapture {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn seal(text: String) -> RedactedCapture {
        RedactedCapture { text }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropManifest {
    pub entries: Vec<RedactionEntry>,
    /// 14 §9.6: user pre-redactions — bound, not counted as drops.
    pub already_redacted: Vec<LineOrdinal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactionEntry {
    pub ordinal: LineOrdinal,
    pub span: ByteSpan, // of the marker, post-redaction
    pub label: RedactLabel,
    pub detectors: DetectorSet,
    /// 14 §9.5: for the in-session report only; the persistence layer must
    /// not store it. Enforced by doc comment now, by the store weld later.
    pub orig_len: u32,
}

/// Ingest-side labels. The first five mirror fathom_ir's SecretLabel
/// one-to-one; Unknown covers 14 §9.4's safety-net detections, which have no
/// graph-side label. Extending SecretLabel itself is WO-01 §7 trigger 5 —
/// owner/planning work, not this crate's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RedactLabel {
    Psk,
    CertKey,
    SnmpCommunity,
    TacacsKey,
    Password,
    Unknown,
}

impl RedactLabel {
    pub fn to_secret_label(self) -> Option<fathom_ir::scalar::SecretLabel> {
        use fathom_ir::scalar::SecretLabel;
        Some(match self {
            RedactLabel::Psk => SecretLabel::Psk,
            RedactLabel::CertKey => SecretLabel::CertKey,
            RedactLabel::SnmpCommunity => SecretLabel::SnmpCommunity,
            RedactLabel::TacacsKey => SecretLabel::TacacsKey,
            RedactLabel::Password => SecretLabel::Password,
            RedactLabel::Unknown => return None,
        })
    }

    /// Every label, in [`Self::position`] order: the exact set a marker may carry
    /// ([`marker_len`]).
    pub const ALL: [RedactLabel; 6] = [
        RedactLabel::Psk,
        RedactLabel::CertKey,
        RedactLabel::SnmpCommunity,
        RedactLabel::TacacsKey,
        RedactLabel::Password,
        RedactLabel::Unknown,
    ];

    /// Where this label sits in [`Self::ALL`]. The match is exhaustive, so a new label does not
    /// compile until it has a place, and a test checks the place holds it.
    pub const fn position(self) -> usize {
        match self {
            RedactLabel::Psk => 0,
            RedactLabel::CertKey => 1,
            RedactLabel::SnmpCommunity => 2,
            RedactLabel::TacacsKey => 3,
            RedactLabel::Password => 4,
            RedactLabel::Unknown => 5,
        }
    }

    /// The marker token: psk, cert-key, snmp-community, tacacs-key,
    /// password, unknown.
    pub fn token(self) -> &'static str {
        match self {
            RedactLabel::Psk => "psk",
            RedactLabel::CertKey => "cert-key",
            RedactLabel::SnmpCommunity => "snmp-community",
            RedactLabel::TacacsKey => "tacacs-key",
            RedactLabel::Password => "password",
            RedactLabel::Unknown => "unknown",
        }
    }
}

/// Bit set over the detectors that fired (a value may be caught by several;
/// 14 §9.2: "redacted once and the manifest records both reasons").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectorSet(pub u8);

impl DetectorSet {
    pub const PATH: u8 = 1;
    pub const CRYPT_PREFIX: u8 = 2;
    pub const PEM_ARMOUR: u8 = 4;
    pub const LONG_HEX: u8 = 8;
    pub const BASE64: u8 = 16;
    pub const LEAF_NAME: u8 = 32;
    /// #104: destroyed because broken or unclosed quoting next to a destroyed secret
    /// leaves the secret's extent unknown, not because the text itself tripped anything.
    pub const QUOTE_WRAP: u8 = 64;
    /// A token whose own shape says it carries a secret: a vendor's key prefix
    /// ([`vendor_key_prefix`]) or a URL with a password in it ([`url_password`]).
    pub const KEY_PREFIX: u8 = 128;
}

/// 14 §9.4's secret-word list, case-folded, hyphens = underscores.
///
/// **`simple-password` is an addition to §9.4's list, made 2026-08-15, and it is
/// a defect fix rather than a convenience.** The list was transcribed verbatim
/// until the OSPF entries landed and made the gap reachable.
///
/// Junos spells OSPF's plain-text authentication
///
/// ```text
/// set protocols ospf area A interface I authentication simple-password <key>
/// ```
///
/// and `simple-password` was not `password`: `is_secret_word` was whole-string
/// equality after folding, so the two never matched. (It matches by COMPONENT
/// as well now — `dict::is_secret_word` carries that fix and the six live
/// credentials that forced it. The paragraph below is kept in the past tense it
/// belongs to: it is the reasoning for this member's existence, not a
/// description of today's test.) With no entry declaring a
/// `secret:` at that path, the ONLY thing standing between that key and the
/// store was `base64ish`, the length-and-alphabet safety net.
///
/// **`base64ish` requires 24 characters. Juniper documents this key as 1 to 8.**
/// Two independent pages, both read 2026-08-15:
///
/// - <https://www.juniper.net/documentation/us/en/software/junos/ospf/topics/topic-map/configuring-ospf-authentication.html>
///   — *"The simple key can be from 1 through 8 characters and can include ASCII
///   strings."* and *"Simple authentication uses a plain-text password that is
///   included in the transmitted packet."*
/// - <https://www.juniper.net/documentation/us/en/software/junos/ospf/topics/ref/statement/authentication-edit-protocols-ospf.html>
///   — names `simple-password`, `md5`, `multi-active-md5` and `keychain` as the
///   four forms, and states the MD5 bound separately (*"The MD5 key values can
///   be from 1 through 16 characters long"*), which the `md5` and `key` members
///   below already cover.
///
/// So the safety net could not catch a legal value of this statement — not
/// "rarely", but never, the maximum being a third of the minimum. The canary
/// that was supposed to guard this path used a 28-character value, which no
/// Junos device would have accepted, so it passed while the path was open for
/// every value that could really appear.
///
/// Found by pasting a plausible key into the shipped artifact in Chromium and
/// reading it back out of the EXPORTED JOURNAL — the file an operator keeps.
///
/// A length heuristic is the wrong instrument for a short secret. The right one
/// is the name, which is what this list is for.
///
/// # `bindpw` and `otp_seed` — added 2026-08-16 with the OPNsense table path
///
/// Component matching splits on `-`, `_` and `.` and tests each part, which is
/// what catches `user_password`, `ipsec_psk` and `radius_secret` — the shapes a
/// mis-pasted OPNsense export carries. It cannot catch a name whose credential
/// word is CONCATENATED rather than separated, and OPNsense has exactly two
/// that matter. Both key strings were read out of the vendor's own source on
/// 2026-08-16, not recalled:
///
/// - `ldap_bindpw` — `src/opnsense/mvc/app/library/OPNsense/Auth/LDAP.php` on
///   `opnsense/core` master maps `'ldap_bindpw' => 'ldapBindPassword'` in its
///   `$confMap`. Splitting gives `ldap` and `bindpw`, neither of which was a
///   member, so the LDAP bind password had no name coupling at all. (Its
///   sibling `'radius_secret' => 'sharedSecret'`, from `Auth/Radius.php`, was
///   already caught by the `secret` component.)
/// - `otp_seed` — a plaintext TOTP seed, listed by `64` §7 as the leading
///   example of its own class: *"secrets under names with no credential word"*.
///   `docs.opnsense.org/manual/users.html` names the field *"OTP seed"* (read
///   2026-08-16). Whoever holds it mints valid second factors forever.
///
/// **This closes named instances and NOT the class**, and the distinction is the
/// whole lesson of the `simple-password` entry above. `64` §7 records the rest
/// as open.
///
/// # `mmonitUrl` — OPEN, AND NOTHING HERE CATCHES IT
///
/// **CORRECTED 2026-08-16.** The paragraph that stood here said `pieces()`,
/// splitting on `:` in the unshaped sweep, catches OPNsense's `mmonitUrl` —
/// documented by the vendor as `https://user:pass@192.168.1.10:8443/collector`
/// (docs.opnsense.org/manual/monit.html, read 2026-08-16). **It does not, and it
/// categorically cannot.** Driven three ways, every one `drops: 0` with the
/// value verbatim: through the shipped artifact and read back out of the
/// exported journal, through a width-refused row that really does enter
/// `gate_unshaped`, and through the Junos `key=value` sweep.
///
/// The reason is structural rather than a tuning failure. `pieces()` splits on
/// `=`, `:` and `,` and then runs only `crypt_prefix`, `long_hex` and
/// `base64ish`; `base64ish` requires every character to be alphanumeric, `+` or
/// `/`, so any piece of a URL is rejected by its `@` and its `.` however long the
/// password is. And `key_names_a_secret` sees the left-hand side of the first
/// `:`, which is `https`.
///
/// So this is an OPEN GAP and is recorded as one. A false claim of protection is
/// worse than a stated hole: the hole gets closed, and the claim gets trusted.
/// Closing it needs a value-shaped rule — a URL with a userinfo component is a
/// credential wherever it appears — which is a different instrument from this
/// list and is not built.
pub const SECRET_WORD_LIST: [&str; 33] = [
    "key",
    "keys",
    "key-string",
    "secret",
    "shared-secret",
    "password",
    "passwd",
    "simple-password",
    // Run together with no separator and no case boundary, so neither the
    // component split nor the case split can reach them. Both are real OPNsense
    // credential names carried in `64` §7 and both were driven through the
    // shipped artifact on 2026-08-16 at values a real box holds: `privkey` holds
    // a plaintext SSH private key under `//system/backup/*` and a WireGuard
    // server key (opnsense/core master `Wireguard/Server.xml` declares it), and
    // `basicauthpass` is caddy's, under the top-level `<Pischem>` element.
    "privkey",
    "basicauthpass",
    "plain-text-password",
    "encrypted-password",
    "psk",
    "pre-shared-key",
    "passphrase",
    "community",
    "snmp-community-string",
    // `trap-group` — added 2026-08-17. NOT a new class of secret: the dictionary
    // has declared `snmp.trap-group` with `secret: { label: snmp-community }`
    // since it was written, so the value has always been destroyed on a config
    // this engine understands.
    //
    // IT IS HERE BECAUSE IT WAS THE ONLY ONE OF THE FOURTEEN DECLARED SECRETS
    // WITH EXACTLY ONE DETECTOR. Every other declared secret is caught twice —
    // once by the dictionary path and once by this leaf-name list — so the
    // dictionary going missing, going stale or being replaced degrades those
    // thirteen to a second net and this one to nothing. Found 2026-08-17 by an
    // adversarial review of the "hand in your own engine" proposal, and proved
    // with a canary rather than argued: a `set snmp trap-group <name>` line
    // dropped its value with the shipped dictionary and kept it without one.
    //
    // The proposal is not built and may never be. The gap it exposed is real
    // today for a different reason — `43` §5's offline artifact can be launched
    // with a dictionary that failed to splice — and closing it costs a word.
    // The rule it argues for is bigger than the word and belongs to `03`:
    // NOTHING ARRIVING AFTER THE BUILD MAY REDUCE WHAT THIS GATE DESTROYS,
    // ONLY INCREASE IT.
    "trap-group",
    "authentication-key",
    "auth-key",
    "md5",
    "hmac",
    "credential",
    "token",
    "bearer",
    "phash",
    "passhash",
    "private-key",
    "bindpw",
    "otp_seed",
    // TP-Link's SNMPv3 user passwords, `… cmode SHA cpwd P emode DES epwd P` (TP-Link
    // "Configuring SNMP & RMON", read 2026-12-12; `omada-sw/secrets.yaml`). Added 2026-12-12 when
    // a TP-Link line inside a paste read as another platform, or in a note, kept its `cpwd`.
    "cpwd",
    "epwd",
    // F5 BIG-IP's LDAP search account password, `auth ldap NAME { bind-pw … }` (tmsh reference
    // 17.0.0, `auth ldap`, read 2026-12-19; `bigip/secrets.yaml`). Added 2026-12-19 when a BIG-IP
    // config in a note kept it: its parts, `bind` and `pw`, are neither a word here.
    "bind-pw",
];

// ---------------------------------------------------------------------------
// The gate
// ---------------------------------------------------------------------------

/// The marker written into the capture — unquoted, so the stored capture
/// cannot be pasted back into a box as working config (`14` §14.3).
fn marker(label: RedactLabel) -> String {
    format!("{MARKER_OPEN}:{}>", label.token())
}

/// What opens every marker the gate writes ([`marker`]) and the placeholder pasted text may
/// already carry (`<REDACTED>`).
const MARKER_OPEN: &str = "<REDACTED";

/// The length of the marker `text` starts with, if it starts with one. The one grammar for a
/// marker, used by the gate ([`pre_redacted`]) and by every check that runs again over gated text
/// ([`looks_like_credential_after_gate`]): the gate's own `<REDACTED:label>` for a label in
/// [`RedactLabel::ALL`] ([`marker`] writes nothing else), or `<REDACTED>`, a placeholder pasted
/// text already carried (`14` §9.6). A look-alike (`<REDACTED:Hunter2>`, `<redacted:password>`,
/// `<REDACTED:password >`) is not one.
fn marker_len(text: &str) -> Option<usize> {
    let rest = text.strip_prefix(MARKER_OPEN)?;
    if rest.starts_with('>') {
        return Some(MARKER_OPEN.len() + 1);
    }
    let rest = rest.strip_prefix(':')?;
    RedactLabel::ALL.iter().find_map(|l| {
        rest.strip_prefix(l.token())?
            .starts_with('>')
            .then_some(MARKER_OPEN.len() + 1 + l.token().len() + 1)
    })
}

/// Where the first marker in `text` starts ([`marker_len`]), if there is one.
fn first_marker(text: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(at) = text.get(from..).and_then(|t| t.find(MARKER_OPEN)) {
        let start = from + at;
        if text.get(start..).and_then(marker_len).is_some() {
            return Some(start);
        }
        from = start + MARKER_OPEN.len();
    }
    None
}

/// `text` with its markers ([`marker_len`]) taken out to nothing, so what is glued to one is read
/// as the word it is: `<REDACTED:password>Pp4q` reads `Pp4q`. Linear in the text's length.
fn without_markers(text: &str) -> std::borrow::Cow<'_, str> {
    if first_marker(text).is_none() {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARKER_OPEN) {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        match marker_len(from) {
            Some(len) => rest = from.get(len..).unwrap_or(""),
            None => {
                out.push_str(MARKER_OPEN);
                rest = from.get(MARKER_OPEN.len()..).unwrap_or("");
            }
        }
    }
    out.push_str(rest);
    std::borrow::Cow::Owned(out)
}

/// [`looks_like_credential_bare`] over a line the gate has already been through: a `Capture` and a
/// device reading, and nothing else (typed fields read a marker as text). The gate's markers
/// ([`marker_len`]) are read as the secrets they replaced.
///
/// - **A named value.** When words name the marker (`secret`, `key 7`, `auth sha`,
///   `authentication md5 key-string 7`, `password=`, `<Key>`) and only what that statement's
///   device writes after a value follows ([`after_a_value`]), up to the line's end, the next
///   secret's name, a `name=value` pair, a tag or a comment, the names and the marker leave the
///   reading: `enable secret <REDACTED:password>`, `snmp-server community
///   <REDACTED:snmp-community> RO 10`, `crypto isakmp key <REDACTED:psk> address 192.0.2.1`, `add
///   name=admin password=<REDACTED:password> group=full` read clean. Anything else after it is read
///   as the named value: `enable secret <REDACTED:password> 12345678` reads `enable secret
///   12345678`, `… RO P@ssword` reads `… community P@ssword`.
/// - **An unnamed value** (`username <REDACTED:unknown> privilege 15`) is read twice, as `none`
///   (a filled slot, so every later word stays where it stands) and as absent (with what its
///   statement's device writes after it), and the line is refused if either reading is: a marker
///   put where no secret was never hides one (`snmp-server host 192.0.2.1 <REDACTED:unknown>
///   Pub1ic`, `snmp-server <REDACTED> user u1 grp1 v3 auth sha AuthPass1 …`).
/// - **An attribute's value** under a name that names no secret (`uuid="<REDACTED:unknown>"`), or
///   a pair the gate redacted both sides of, leaves the reading.
///
/// Text glued to a marker is text (`<REDACTED:password>Pp4q` reads `Pp4q`). The rule this keeps,
/// tested over every refused line in the corpus and this crate (`tests/after_gate.rs`): putting a
/// marker into a line the bare check refuses never makes it pass, unless the marker fills the
/// value's own slot. Linear in the line's length: two readings, and each value looks ahead at most
/// [`AFTER_A_VALUE_WORDS`] words.
pub fn looks_like_credential_after_gate(line: &str) -> bool {
    let words: Vec<AfterGate<'_>> = line.split_whitespace().map(after_gate_word).collect();
    let form = Form::of(&words);
    looks_like_credential_bare(&after_gate_reading(&words, &form, true))
        || looks_like_credential_bare(&after_gate_reading(&words, &form, false))
}

/// One reading of a gated line for [`looks_like_credential_after_gate`]. `filled`: an unnamed
/// marker reads as `none`, a filled slot; otherwise it reads as absent, with what its device wrote
/// after it. Both are read, so a marker put where no secret was never hides one: the first keeps
/// `snmp-server host 192.0.2.1 version 2c <REDACTED:unknown> udp-port 162` from reading `udp-port`
/// as the community, the second keeps `snmp-server host 192.0.2.1 <REDACTED:unknown> Pub1ic` and
/// `snmp-server <REDACTED> user … auth sha AuthPass1` from hiding the community and the keys.
fn after_gate_reading(words: &[AfterGate<'_>], form: &Form, filled: bool) -> String {
    let mut out: Vec<&str> = Vec::with_capacity(words.len());
    let mut i = 0;
    while let Some(word) = words.get(i) {
        let slot = match word {
            AfterGate::Text(t, _) => {
                out.push(t);
                i += 1;
                continue;
            }
            AfterGate::Filled(slot) => *slot,
        };
        let (own, chain) = match slot {
            Slot::Pair => {
                i += 1;
                continue;
            }
            Slot::Own(name) if !names_a_value(name) => {
                i += 1;
                continue;
            }
            Slot::Own(name) => (Some(name), 0),
            Slot::Bare => {
                // Back over at most six words a device writes before a value, to the first that
                // names it: `key 7`, `auth sha`, `authentication md5 key-string 7`,
                // `message-digest-key 1 md5 7`.
                let mut chain = 0;
                for back in 0..out.len().min(6) {
                    let at = out.len() - 1 - back;
                    let w = out.get(at).copied().unwrap_or("");
                    let before = at.checked_sub(1).and_then(|b| out.get(b)).copied();
                    if names_the_value(w) {
                        chain = back + 1;
                    } else if !between_name_and_value(w, before) {
                        break;
                    }
                }
                if chain == 0 {
                    i += 1;
                    if filled {
                        out.push("none");
                    } else if words
                        .get(i)
                        .is_some_and(|w| matches!(w, AfterGate::Text(t, _) if t.chars().any(char::is_alphanumeric)))
                    {
                        // Absent, with what its statement's device writes after it, but not the
                        // punctuation a person writes there (`admin <REDACTED> / 1234`).
                        i = after_value(words, i, &[], form, false).0;
                    }
                    continue;
                }
                (None, chain)
            }
        };
        let names: Vec<String> = out
            .iter()
            .rev()
            .take(chain)
            .map(|w| unwrapped(w).to_lowercase())
            .collect();
        match after_value(words, i + 1, &names, form, own.is_some()) {
            (_, false) => {
                out.truncate(out.len().saturating_sub(chain));
                i += 1;
            }
            (typed, true) => {
                // A word typed beside the marker is read as the value its name names.
                out.extend(own);
                i = typed;
            }
        }
    }
    out.join(" ")
}

/// Which statement a gated line is, for the words [`after_a_value`] passes over: each is passed
/// over only after the statements whose syntax puts it there.
#[derive(Default)]
struct Form {
    /// `snmp-server community`, Junos `set snmp community`.
    community: bool,
    /// `snmp-server user`, `snmpv3 user`.
    snmp_user: bool,
    /// `snmp-server host`.
    snmp_host: bool,
    /// `crypto isakmp key`.
    isakmp: bool,
    /// `tacacs-server host`, `radius-server host`.
    aaa_host: bool,
    /// `ntp authentication-key`.
    ntp_key: bool,
    /// Junos `set snmp trap-group NAME targets ADDR`.
    trap_group: bool,
}

impl Form {
    fn of(words: &[AfterGate<'_>]) -> Self {
        let lower: Vec<String> = words
            .iter()
            .map(|w| match w {
                AfterGate::Text(t, _) => unwrapped(t).to_lowercase(),
                AfterGate::Filled(_) => String::new(),
            })
            .collect();
        let mut form = Form::default();
        for (a, b) in lower.iter().zip(lower.iter().skip(1)) {
            match (a.as_str(), b.as_str()) {
                ("snmp-server" | "snmp", "community") => form.community = true,
                ("snmp-server" | "snmpv3", "user") => form.snmp_user = true,
                ("snmp-server", "host") => form.snmp_host = true,
                ("isakmp", "key") => form.isakmp = true,
                ("tacacs-server" | "radius-server", "host") => form.aaa_host = true,
                ("ntp", "authentication-key") => form.ntp_key = true,
                ("snmp", "trap-group") => form.trap_group = true,
                _ => {}
            }
        }
        form
    }
}

/// One word of a line the gate has been through.
enum AfterGate<'a> {
    /// A word that is a marker ([`marker_len`]) and what a device writes around a value: a quote,
    /// a closing tag, a `;`.
    Filled(Slot<'a>),
    /// Any other word, with markers taken out to nothing. `true` when it is a `name=value` pair
    /// whose name the gate redacted (RouterOS `<REDACTED:unknown>=private`).
    Text(std::borrow::Cow<'a, str>, bool),
}

/// What names a filled value in its own word.
#[derive(Clone, Copy)]
enum Slot<'a> {
    /// Nothing: the words before it may (`secret <REDACTED:password>`).
    Bare,
    /// `password=`, `uuid="`, `<Key>`.
    Own(&'a str),
    /// A `name=value` pair the gate redacted both sides of (`<REDACTED:unknown>=<REDACTED:unknown>`).
    Pair,
}

fn after_gate_word(word: &str) -> AfterGate<'_> {
    let Some(first) = first_marker(word) else {
        return AfterGate::Text(std::borrow::Cow::Borrowed(word), false);
    };
    let stripped = without_markers(word);
    let prefix = word.get(..first).unwrap_or("");
    // The text before the first marker is kept as it is, so what follows it is the rest.
    let tail = stripped.get(first..).unwrap_or("");
    let name = if prefix.is_empty() || matches!(prefix, "\"" | "'" | "(" | "[") {
        Some("")
    } else if let Some(tag) = prefix
        .strip_prefix('<')
        .and_then(|p| p.strip_suffix('>'))
        .filter(|t| !t.is_empty() && t.chars().all(|c| c.is_alphanumeric() || "-_:".contains(c)))
    {
        Some(tag)
    } else {
        let bare = prefix
            .strip_suffix("=\"")
            .or_else(|| prefix.strip_suffix("='"))
            .or_else(|| prefix.strip_suffix(":\""))
            .or_else(|| prefix.strip_suffix('='))
            .or_else(|| prefix.strip_suffix(':'));
        bare.filter(|b| {
            b.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && b.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c))
        })
    };
    // After the marker, only what closes a value: a quote, `>`, `;`, or the element's own end tag.
    let closes = |t: &str| t.chars().all(|c| "\"'>/),;]".contains(c));
    let tail_ok = closes(tail)
        || name.is_some_and(|n| {
            prefix.starts_with('<')
                && tail
                    .strip_prefix("</")
                    .and_then(|t| t.strip_prefix(n))
                    .is_some_and(closes)
        });
    match name {
        Some("") if tail_ok => AfterGate::Filled(Slot::Bare),
        Some(name) if tail_ok => AfterGate::Filled(Slot::Own(name)),
        _ => {
            let pair = prefix.is_empty() && tail.starts_with('=');
            if pair && closes(tail.get(1..).unwrap_or("")) {
                return AfterGate::Filled(Slot::Pair);
            }
            AfterGate::Text(stripped, pair)
        }
    }
}

/// How far [`after_value`] looks past a value. The longest run a device writes there is four
/// words (`address 192.0.2.1 255.255.255.0 no-xauth`, `view V RO 10`); past eight, the next word
/// is read as the value.
const AFTER_A_VALUE_WORDS: usize = 8;

/// Where the words a device writes after a filled value end, from `at`: the index, and whether
/// the word there is typed beside the value (`true`) or the line ends or something else starts
/// there ([`ends_a_value`], `false`). Another bare marker is passed over. `names` are the words
/// that named the value, nearest first.
fn after_value(
    words: &[AfterGate<'_>],
    at: usize,
    names: &[String],
    form: &Form,
    own: bool,
) -> (usize, bool) {
    let mut j = at;
    while j < at + AFTER_A_VALUE_WORDS {
        let Some(word) = words.get(j) else {
            return (j, false);
        };
        if ends_a_value(words, j, form, own) {
            return (j, false);
        }
        let take = match word {
            AfterGate::Filled(Slot::Bare) => 1,
            AfterGate::Filled(_) => return (j, false),
            AfterGate::Text(..) => after_a_value(words, j, j == at, names, form),
        };
        if take == 0 {
            return (j, true);
        }
        j += take;
    }
    (j, true)
}

/// How many words from `at` a device writes after a value, as its statement's own syntax puts
/// them ([`Form`]), or 0. Each word is passed over only after the statements that take it, with
/// only the argument it takes there, and the argument is judged: a number only in its range, a
/// name only when it has no digit ([`a_device_name`]), an address only when it is one.
///
/// - `snmp-server community STRING [view NAME] {ro|rw} [ACL]`: "Cisco IOS in a Nutshell", 2nd ed.,
///   `snmp-server community` (O'Reilly), read 2026-12-12; `[ipv6 NACL]` in later releases. A
///   standard IP access list is numbered 1–99 or 1300–1999 (Cisco, "IP Access List Overview", IOS
///   XE 15.2S configuration guide, read 2026-12-12). Junos's `set snmp community NAME authorization
///   read-only|read-write` and `clients PREFIX`.
/// - `snmp-server user … priv aes 128 KEY access ACL`, `snmp-server host … COMMUNITY udp-port N`,
///   and `tacacs-server`/`radius-server host … key KEY port|auth-port|acct-port N timeout N`.
/// - `crypto isakmp key [0|6] KEY {address ADDR [MASK] | ipv6 ADDR/PREFIX | hostname FQDN}
///   [no-xauth]`: Cisco IOS Security Command Reference, Commands A to C, `crypto isakmp key`, read
///   2026-12-12 (the host name is the peer's fully qualified domain name).
/// - `ntp authentication-key N md5 KEY [encryption-type]`: Cisco Community, "NTP encryption",
///   quoting the command's syntax, read 2026-12-12. Only after `authentication-key … md5`, and
///   only one or two digits (the types IOS writes are 0, 6 and 7).
/// - Junos `set snmp trap-group NAME targets ADDR` (the repository's documented branch fixture),
///   where the gate redacts `targets` too: an address after the name.
fn after_a_value(
    words: &[AfterGate<'_>],
    at: usize,
    first: bool,
    names: &[String],
    form: &Form,
) -> usize {
    let arg = |k: usize| match words.get(at + k) {
        Some(AfterGate::Text(t, false)) => Some(unwrapped(t)),
        _ => None,
    };
    let Some(w) = arg(0) else {
        return 0;
    };
    if !w.chars().any(char::is_alphanumeric) {
        return 1;
    }
    let lower = w.to_lowercase();
    let number_in = |k: usize, lo: u64, hi: u64| {
        arg(k).is_some_and(|a| {
            a.len() <= 10
                && a.chars().all(|c| c.is_ascii_digit())
                && a.parse::<u64>().is_ok_and(|n| (lo..=hi).contains(&n))
        })
    };
    let acl = |k: usize| {
        number_in(k, 1, 99) || number_in(k, 1300, 1999) || arg(k).is_some_and(a_device_name)
    };
    let address = |a: &str| an_ipv4_address(a) || an_ipv6_address(a);
    let with = |ok: bool| if ok { 2 } else { 0 };
    match lower.as_str() {
        "ro" | "rw" if form.community => {
            if acl(1) {
                2
            } else {
                1
            }
        }
        "read-only" | "read-write" if form.community => 1,
        "view" if form.community => with(arg(1).is_some_and(a_device_name)),
        "authorization" if form.community => with(
            arg(1).is_some_and(|a| matches!(a.to_lowercase().as_str(), "read-only" | "read-write")),
        ),
        "clients" if form.community => with(arg(1).is_some_and(address)),
        "ipv6" if form.community => with(arg(1).is_some_and(a_device_name)),
        "access" if form.snmp_user => with(acl(1)),
        "emode" if form.snmp_user => with(arg(1).is_some_and(|a| {
            matches!(
                a.to_lowercase().as_str(),
                "des" | "aes" | "3des" | "aes128" | "aes256"
            )
        })),
        "udp-port" if form.snmp_host => with(number_in(1, 1, 65_535)),
        "port" | "auth-port" | "acct-port" if form.aaa_host => with(number_in(1, 1, 65_535)),
        "timeout" | "retransmit" if form.aaa_host => with(number_in(1, 1, 1_000)),
        "address" if form.isakmp => {
            if arg(1).is_some_and(|a| a.eq_ignore_ascii_case("ipv6"))
                && arg(2).is_some_and(an_ipv6_address)
            {
                3
            } else if arg(1).is_some_and(an_ipv4_address) {
                if arg(2).is_some_and(an_ipv4_address) {
                    3
                } else {
                    2
                }
            } else {
                0
            }
        }
        "ipv6" if form.isakmp => with(arg(1).is_some_and(an_ipv6_address)),
        "mask" if form.isakmp => with(arg(1).is_some_and(an_ipv4_address)),
        "hostname" if form.isakmp => with(arg(1).is_some_and(a_domain_name)),
        "no-xauth" if form.isakmp => 1,
        "targets" if form.trap_group => with(arg(1).is_some_and(address)),
        _ if form.trap_group && address(w) => 1,
        _ if form.ntp_key
            && first
            && w.len() <= 2
            && w.chars().all(|c| c.is_ascii_digit())
            && names.iter().any(|n| n == "md5") =>
        {
            1
        }
        _ => 0,
    }
}

/// A view or access list name a device takes after its word: letters, `-` and `_`, and no digit,
/// so a password with a digit in it (`hunter2`, `PASSWORD2026`, `HUNTER22`, `12345678`) is never
/// taken for one. One with no digit and no symbol (`RO Abcdefgh`) is: a known limit.
fn a_device_name(word: &str) -> bool {
    word.chars().any(|c| c.is_ascii_alphabetic())
        && word
            .chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '-' | '_'))
}

/// A fully qualified domain name: two or more labels of letters, digits and `-`, the last all
/// letters (`peer.example.com`).
fn a_domain_name(word: &str) -> bool {
    let labels: Vec<&str> = word.trim_end_matches('.').split('.').collect();
    labels.len() >= 2
        && labels
            .iter()
            .all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && labels
            .last()
            .is_some_and(|l| l.chars().all(|c| c.is_ascii_alphabetic()))
}

/// Four numbers 0–255 with dots, and an optional `/0`–`/32`.
fn an_ipv4_address(word: &str) -> bool {
    let (addr, len) = word
        .split_once('/')
        .map_or((word, None), |(a, l)| (a, Some(l)));
    let octets: Vec<&str> = addr.split('.').collect();
    octets.len() == 4
        && octets
            .iter()
            .all(|o| (1..=3).contains(&o.len()) && o.parse::<u8>().is_ok())
        && len.is_none_or(|l| l.len() <= 2 && l.parse::<u8>().is_ok_and(|n| n <= 32))
}

/// Groups of one to four hex digits with colons, at least two colons, and an optional
/// `/0`–`/128` (`2001:db8::1/128`). `deadbeef:cafe1234` is not one.
fn an_ipv6_address(word: &str) -> bool {
    let (addr, len) = word
        .split_once('/')
        .map_or((word, None), |(a, l)| (a, Some(l)));
    addr.matches(':').count() >= 2
        && addr
            .split(':')
            .all(|g| g.len() <= 4 && g.chars().all(|c| c.is_ascii_hexdigit()))
        && len.is_none_or(|l| l.len() <= 3 && l.parse::<u8>().is_ok_and(|n| n <= 128))
}

/// A word after a filled value that starts something its statement's device writes next, so the
/// value's slot ends there: the next SNMPv3 key's name (`priv`, Omada's `epwd`) after `snmp-server
/// user`, an element's end tag, Junos's `## SECRET-DATA`, and after a value named in its own word
/// (`password=<REDACTED:password>`) the next `name=value` pair. Nothing else: a word that merely
/// names a secret is read as the value, so a marker put before it hides nothing.
fn ends_a_value(words: &[AfterGate<'_>], at: usize, form: &Form, own: bool) -> bool {
    let Some(AfterGate::Text(t, pair)) = words.get(at) else {
        return false;
    };
    let t: &str = t;
    if t.starts_with("</")
        || (t == "##"
            && matches!(words.get(at + 1), Some(AfterGate::Text(n, _)) if n.eq_ignore_ascii_case("SECRET-DATA")))
    {
        return true;
    }
    let lower = unwrapped(t).to_lowercase();
    if form.snmp_user && (matches!(lower.as_str(), "priv" | "epwd") || lower.starts_with("priv-")) {
        return true;
    }
    if !own {
        return false;
    }
    if *pair {
        return true;
    }
    t.split_once('=').is_some_and(|(key, _)| {
        let key = key.trim_start_matches(['[', '(']);
        key.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && key
                .chars()
                .all(|c| c.is_alphanumeric() || "-_.:".contains(c))
            && !shaped_like_a_typed_password(key)
    })
}

/// A word shaped like something a person typed as a password: [`strong_shaped`], or a short one
/// with a digit, a capital or symbol, and a letter after the digit or a symbol (`Pp4q`, `Cm4!`).
fn shaped_like_a_typed_password(word: &str) -> bool {
    let lower = word.to_lowercase();
    let chars: Vec<char> = word.chars().collect();
    let letter_after_digit = chars
        .windows(2)
        .any(|p| matches!(p, [d, l] if d.is_ascii_digit() && l.is_alphabetic()));
    strong_shaped(word)
        || (word.chars().any(|c| c.is_ascii_digit())
            && word.chars().any(|c| c.is_uppercase() || is_symbol(c))
            && (letter_after_digit || word.chars().any(is_symbol))
            && !NOT_A_PASSWORD.contains(&lower.as_str())
            && !names_an_algorithm(&lower))
}

/// A word that names the filled value after it in a chain: a plain word ([`names_a_value`]), with
/// only a `:`, `=` or quotes around it. A placeholder (`<secret>`, `{BGP_KEY}`) or a word in prose
/// punctuation (`(console pw)`) is a value or a sentence, not the name of one.
fn names_the_value(word: &str) -> bool {
    let t = word.trim_end_matches([':', '=']).trim_matches(['"', '\'']);
    !t.is_empty()
        && t.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        && names_a_value(t)
}

/// Words a device writes between a secret's name and the secret: a key type (one digit: `secret
/// 5`, `key 7`), a key id after the words that take one (`authentication-key 1`,
/// `message-digest-key 10`), an algorithm and its size (`sha`, `aes 128`), an encoding
/// (`ascii-text`, `hexadecimal`). A longer number is read as the value, not passed over.
fn between_name_and_value(word: &str, before: Option<&str>) -> bool {
    let w = word.to_lowercase();
    let before = before
        .map(|b| unwrapped(b).to_lowercase())
        .unwrap_or_default();
    let digits = !w.is_empty() && w.chars().all(|c| c.is_ascii_digit());
    (digits && w.len() == 1)
        || (digits
            && w.len() <= 5
            && matches!(before.as_str(), "authentication-key" | "message-digest-key"))
        || (matches!(w.as_str(), "128" | "192" | "256") && before == "aes")
        || matches!(
            w.as_str(),
            "sha"
                | "md5"
                | "des"
                | "aes"
                | "3des"
                | "simple"
                | "plain"
                | "text"
                | "cipher"
                | "encrypted"
                | "hashed"
                | "ascii-text"
                | "hexadecimal"
                | "ascii"
                | "hex"
                | "local"
                | "remote"
        )
        // A cipher, not a Diffie-Hellman group (`keys group14` names no key after it).
        || (names_an_algorithm(&w)
            && !["group", "dh", "ecp", "modp"].iter().any(|g| w.starts_with(g)))
}

/// A word whose value is a secret: a [`SECRET_WORD_LIST`] word, a typed one (`pw`, `wifi:`), an SNMPv3 key
/// word, or a word [`Statement`] reads a secret after.
fn names_a_value(word: &str) -> bool {
    let w = word.to_lowercase();
    let w = w.trim_end_matches([':', '=']);
    dict::is_secret_word(w)
        || typed_secret_word(w).is_some()
        || snmp_key_word(w)
        || matches!(
            w,
            "auth"
                | "priv"
                | "authentication"
                | "authentication-mode"
                | "privacy-mode"
                | "rocommunity"
                | "rwcommunity"
                | "trapcommunity"
                | "auth_pass"
                | "auth-pass"
                | "psksecret"
                | "key-string"
                | "pre-shared-key"
                | "message-digest-key"
                | "authentication-key"
                | "wpa-psk"
        )
}

#[derive(Debug, Clone)]
struct Edit {
    start: u32,
    end: u32,
    text: String,
    ordinal: LineOrdinal,
    label: RedactLabel,
    detectors: u8,
    /// Set on a value redaction; the gate re-points this node's segment at a
    /// freshly interned marker (§4.6 rule 1).
    node: Option<StmtIdx>,
    /// Set on a quarantine: the whole line's outcome changes.
    quarantine: bool,
}

pub(crate) struct Gated {
    pub(crate) drops: DropManifest,
    /// Post-redaction span of every logical line, in ordinal order.
    pub(crate) spans: Vec<ByteSpan>,
}

/// Sorts the edits and folds each one that overlaps the edit before into it. Returns the edits
/// to write and the ones folded into them.
fn fold(mut edits: Vec<Edit>) -> (Vec<Edit>, Vec<Edit>) {
    edits.sort_by_key(|e| (e.start, e.end));
    let mut kept: Vec<Edit> = Vec::new();
    // Edits folded into another: their bytes are the other's, but the node each one marks and
    // the line each one quarantines are still theirs (#524's ninth round).
    let mut folded: Vec<Edit> = Vec::new();
    for edit in edits {
        // An edit that overlaps the one before is folded into it: its bytes past that one's end
        // are destroyed too, under the first edit's marker, and its detectors join that marker's.
        // Dropping it whole (the rule before #524's eighth round) left those bytes in clear.
        if let Some(last) = kept.last_mut().filter(|k| k.end > edit.start) {
            // A quarantine is the sweep's verdict on the bytes it covers. One wholly inside an
            // edit that already destroys them (a dictionary-named secret the sweep also caught)
            // leaves nothing on its line to judge, so it does not quarantine the line; one that
            // reaches past it does.
            let reaches = edit.end > last.end;
            last.end = last.end.max(edit.end);
            last.detectors |= edit.detectors;
            folded.push(Edit {
                quarantine: edit.quarantine && reaches,
                ..edit
            });
            continue;
        }
        kept.push(edit);
    }

    (kept, folded)
}

/// The tree rewrite: a redacted position's segment is re-pointed at a fresh marker segment and
/// flagged, for a folded edit too. Never rewritten in place — interning is shared, and a secret
/// whose text collides with a literal segment used elsewhere would otherwise corrupt unrelated
/// statements (§4.6 rule 1). A quarantine sets its line's outcome.
fn mark(tree: &mut StmtTree, outcomes: &mut [Outcome], kept: &[Edit], folded: &[Edit]) {
    let all = kept
        .iter()
        .map(|e| (e, false))
        .chain(folded.iter().map(|e| (e, true)));
    for (edit, was_folded) in all {
        if let Some(StmtIdx(node)) = edit.node {
            let seg = shape::SegId(tree.segs.len() as u32);
            tree.segs.push(edit.text.clone());
            if let Some(n) = tree.arena.get_mut(node as usize) {
                n.seg = seg;
                n.redacted = Some(edit.label);
            }
        }
        if edit.quarantine {
            // A folded edit's flag does not replace a quarantine its line already has.
            if let Some(o) = outcomes
                .get_mut(edit.ordinal.0 as usize)
                .filter(|o| !(was_folded && matches!(o.outcome, LineOutcome::Quarantined { .. })))
            {
                o.outcome = LineOutcome::Quarantined {
                    label: edit.label,
                    orig_len: edit.end.saturating_sub(edit.start),
                };
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn gate(
    capture: &mut String,
    lines: &[LogicalLine],
    tree: &mut StmtTree,
    outcomes: &mut [Outcome],
    stmts: &[Stmt],
    unshaped: &[UnshapedLine],
    noise: &[UnshapedLine],
    matches: &[Match],
    dict: &Dictionary,
) -> Gated {
    gate_with_forced(
        capture,
        lines,
        tree,
        outcomes,
        stmts,
        unshaped,
        noise,
        matches,
        dict,
        &[],
    )
}

/// [`gate`], plus positions a front end requires destroyed whatever any
/// detector says: `(statement index, path position)`. Used by a platform whose
/// format hides secrets where no detector can see them (`xml.rs`: pfSense
/// stores keys and passwords base64-encoded, and packages add secret fields
/// nobody can list), so its front end destroys every value the dictionary
/// does not describe. This can only add destruction, never remove it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn gate_with_forced(
    capture: &mut String,
    lines: &[LogicalLine],
    tree: &mut StmtTree,
    outcomes: &mut [Outcome],
    stmts: &[Stmt],
    unshaped: &[UnshapedLine],
    noise: &[UnshapedLine],
    matches: &[Match],
    dict: &Dictionary,
    forced: &[(usize, usize)],
) -> Gated {
    gate_with_decoded(
        capture,
        lines,
        tree,
        outcomes,
        stmts,
        unshaped,
        noise,
        matches,
        dict,
        forced,
        &[],
    )
}

/// A span of the capture and the text it MEANS, for a format whose bytes are
/// not its text (`xml.rs`: `<![CDATA[psk: x]]>`, `psk&#58; x`). The sweep over
/// the raw bytes reads the word before a `:` as `<![CDATA[psk`, which is no
/// secret word, so a credential in a field the dictionary keeps was stored.
/// This is the same sweep, run over the decoded text; the edit still replaces
/// the raw span. It is run IN ADDITION to the raw sweep, so it can only add
/// destruction (`.context/conventions.md`, the ingest gate only ever grows).
pub(crate) struct DecodedSweep {
    pub(crate) line: LineOrdinal,
    pub(crate) span: ByteSpan,
    pub(crate) text: String,
}

/// [`gate_with_forced`], plus the sweep over [`DecodedSweep`]s.
#[allow(clippy::too_many_arguments)]
pub(crate) fn gate_with_decoded(
    capture: &mut String,
    lines: &[LogicalLine],
    tree: &mut StmtTree,
    outcomes: &mut [Outcome],
    stmts: &[Stmt],
    unshaped: &[UnshapedLine],
    noise: &[UnshapedLine],
    matches: &[Match],
    dict: &Dictionary,
    forced: &[(usize, usize)],
    decoded: &[DecodedSweep],
) -> Gated {
    let mut edits: Vec<Edit> = Vec::new();
    let mut already: BTreeSet<u32> = BTreeSet::new();

    // The label a forced position is destroyed under: the matched entry's, when that entry
    // names this very position a secret; otherwise `unknown`. A label is a word in the marker
    // and the manifest, never a reason to destroy less.
    for (at, pos) in forced {
        let Some(stmt) = stmts.get(*at) else {
            continue;
        };
        let Some(token) = stmt.tokens.get(*pos) else {
            continue;
        };
        let label = matches
            .get(*at)
            .and_then(|m| m.entry)
            .and_then(|e| dict.entry(e))
            .filter(|e| e.secret_pos() == Some(*pos))
            .and_then(|e| e.secret)
            .unwrap_or(RedactLabel::Unknown);
        edits.push(Edit {
            start: token.span.start,
            end: token.span.end,
            text: marker(label),
            ordinal: stmt.line,
            label,
            detectors: DetectorSet::PATH,
            node: stmt.path.get(*pos).copied(),
            quarantine: false,
        });
    }

    for (idx, stmt) in stmts.iter().enumerate() {
        let m = match matches.get(idx) {
            Some(m) => *m,
            None => continue,
        };
        gate_statement(capture, tree, dict, stmt, m, &mut edits, &mut already);
    }
    // A line that produced a statement had its values read by `gate_statement`; a front end that
    // also sweeps it (blockcfg sweeps every line) keeps that reading's narrower redaction.
    // A sweep of part of a line (an XML comment beside an element) is read whole either way.
    let stated: BTreeSet<u32> = stmts.iter().map(|s| s.line.0).collect();
    let whole_at = |ordinal: LineOrdinal, span: ByteSpan| {
        let full = lines.get(ordinal.0 as usize).map(|l| ByteSpan {
            start: l.pieces.first().map(|p| p.start).unwrap_or(0),
            end: l.pieces.last().map(|p| p.end).unwrap_or(0),
        });
        !stated.contains(&ordinal.0) || full.is_some_and(|f| f != span)
    };
    let whole = |line: &UnshapedLine| whole_at(line.line, line.span);
    for line in unshaped {
        gate_unshaped(capture, dict, line, whole(line), &mut edits);
    }
    // Noise lines, at the same aggression. `14` §9.7's sweep applies to any
    // line that produced no statement, and a prompt-prefixed line is exactly
    // that — see `shape.rs`'s `LineClass::Noise` arm for what this closes.
    for line in noise {
        gate_unshaped(capture, dict, line, whole(line), &mut edits);
    }
    for d in decoded {
        let token = lex::Token {
            kind: TokenKind::Bare,
            span: d.span,
        };
        gate_unshaped_texts(
            capture,
            dict,
            d.line,
            d.span,
            &[token],
            std::slice::from_ref(&d.text),
            whole_at(d.line, d.span),
            &mut edits,
        );
    }
    gate_wrapped_tails(capture, dict, outcomes, unshaped, noise, &mut edits);
    // A line the sweep quarantines whole loses its labelled edits to the sketch, which destroys
    // more; the sketch takes the label an entry named there when the line has exactly one, so the
    // manifest still says what was on the line.
    let mut named: BTreeMap<u32, BTreeSet<RedactLabel>> = BTreeMap::new();
    for edit in edits
        .iter()
        .filter(|e| !e.quarantine && e.label != RedactLabel::Unknown)
    {
        named.entry(edit.ordinal.0).or_default().insert(edit.label);
    }
    for edit in edits
        .iter_mut()
        .filter(|e| e.quarantine && e.label == RedactLabel::Unknown)
    {
        if let Some(labels) = named.get(&edit.ordinal.0) {
            if let [only] = labels.iter().copied().collect::<Vec<_>>()[..] {
                edit.label = only;
            }
        }
    }

    // Deterministic, non-overlapping edit order. A bracket list expands into
    // several statements sharing their head tokens, so the same position can
    // be proposed twice; the first proposal stands.
    let (kept, folded) = fold(edits);
    // Rewrite the buffer, recording each marker's post-redaction span.
    let mut rebuilt = String::with_capacity(capture.len());
    let mut cursor = 0u32;
    let mut entries: Vec<RedactionEntry> = Vec::new();
    for edit in &kept {
        rebuilt.push_str(crate::frame::slice(
            capture,
            ByteSpan {
                start: cursor,
                end: edit.start,
            },
        ));
        let new_start = rebuilt.len() as u32;
        rebuilt.push_str(&edit.text);
        entries.push(RedactionEntry {
            ordinal: edit.ordinal,
            span: ByteSpan {
                start: new_start,
                end: rebuilt.len() as u32,
            },
            label: edit.label,
            detectors: DetectorSet(edit.detectors),
            orig_len: edit.end.saturating_sub(edit.start),
        });
        cursor = edit.end;
    }
    rebuilt.push_str(crate::frame::slice(
        capture,
        ByteSpan {
            start: cursor,
            end: capture.len() as u32,
        },
    ));
    *capture = rebuilt;

    // Every span recorded from here on is in post-redaction coordinates
    // (`14` §9.5).
    let shifts = shifts_before(&kept);
    let spans: Vec<ByteSpan> = lines
        .iter()
        .map(|line| ByteSpan {
            start: remap(
                line.pieces.first().map(|p| p.start).unwrap_or(0),
                &kept,
                &shifts,
            ),
            end: remap(
                line.pieces.last().map(|p| p.end).unwrap_or(0),
                &kept,
                &shifts,
            ),
        })
        .collect();

    mark(tree, outcomes, &kept, &folded);

    Gated {
        drops: DropManifest {
            entries,
            already_redacted: already.into_iter().map(LineOrdinal).collect(),
        },
        spans,
    }
}

/// #104 item 1: the tail of a quoted value a terminal wrapped onto its own line.
///
/// `... pre-shared-secret 'Correct-Horse` then `battery-staple'`: the first line has an
/// unterminated quote and is gated on its own, and the second is a bare word that trips
/// no detector, so half the secret was stored. The framer rightly does not join lines
/// inside a quote (a backslash before the break included), so the gate does it here:
/// every line straight after an unterminated quote that does not start with a verb is
/// quarantined, and so is the next one, until a line carries a quote character (the
/// likely close) or a verb, blank or noise line ends the run. It costs residue text,
/// never a bound fact: these lines never shape.
fn gate_wrapped_tails(
    capture: &str,
    dict: &Dictionary,
    outcomes: &[Outcome],
    unshaped: &[UnshapedLine],
    noise: &[UnshapedLine],
    edits: &mut Vec<Edit>,
) {
    let is_quote = |c: char| c == lex::JUNOS_SET.quote || Some(c) == lex::JUNOS_SET.alt_quote;
    let mut open = false;
    for (idx, o) in outcomes.iter().enumerate() {
        let LineOutcome::Unshaped { reason } = o.outcome else {
            open = false;
            continue;
        };
        let line = unshaped
            .iter()
            .chain(noise)
            .find(|l| l.line.0 as usize == idx);
        let verb_initial = line
            .and_then(|l| l.tokens.first())
            .is_some_and(|t| shape::VERBS.contains(&lex::token_text(capture, t)));
        let unterminated = reason == crate::frame::ShapeError::UnterminatedQuote;
        match line {
            Some(line) if open && !verb_initial => {
                let texts: Vec<String> = line
                    .tokens
                    .iter()
                    .map(|t| lex::interned_text(capture, t, &lex::JUNOS_SET))
                    .collect();
                edits.push(Edit {
                    start: line.span.start,
                    end: line.span.end,
                    text: sketch(capture, dict, &line.tokens, &texts),
                    ordinal: line.line,
                    label: RedactLabel::Unknown,
                    detectors: DetectorSet::QUOTE_WRAP,
                    node: None,
                    quarantine: true,
                });
                // A quote on the tail most likely closes the value; a tail that is
                // itself unterminated (`staple"` lexes as a word then an open quote)
                // still closes it. Either way the run ends here.
                open = !unterminated && !crate::frame::slice(capture, line.span).contains(is_quote);
            }
            _ => open = unterminated,
        }
    }
}

/// The length change of every edit before each one: `shifts[i]` is the sum over `kept[..i]`, so
/// [`remap`] finds a shift with a binary search, not a walk (a paste of many lines, each with an
/// edit, cost the product of the two: 2 MiB took up to 49 s in the browser, #524's last check).
fn shifts_before(kept: &[Edit]) -> Vec<i64> {
    let mut shifts = Vec::with_capacity(kept.len() + 1);
    let mut delta: i64 = 0;
    shifts.push(delta);
    for edit in kept {
        delta += edit.text.len() as i64 - i64::from(edit.end - edit.start);
        shifts.push(delta);
    }
    shifts
}

/// Old offset -> new offset. `kept` is sorted and non-overlapping, so the
/// shift at `pos` is the sum of the length changes of the edits that end at or
/// before it: those are a prefix of `kept`, found by a binary search.
fn remap(pos: u32, kept: &[Edit], shifts: &[i64]) -> u32 {
    let before = kept.partition_point(|edit| edit.end <= pos);
    let delta = shifts.get(before).copied().unwrap_or_default();
    (i64::from(pos) + delta).max(0) as u32
}

fn gate_statement(
    capture: &str,
    tree: &StmtTree,
    dict: &Dictionary,
    stmt: &Stmt,
    m: Match,
    edits: &mut Vec<Edit>,
    already: &mut BTreeSet<u32>,
) {
    let segs: Vec<String> = stmt
        .path
        .iter()
        .map(|idx| shape::seg_text(tree, *idx).to_owned())
        .collect();

    // PEM armour quarantines the whole line: set-form Junos has no
    // framer-level block forms in scope, and quarantine errs toward
    // destruction, which is `14` §9.7's own stated direction of error.
    if segs.iter().any(|s| s.starts_with("-----BEGIN")) {
        edits.push(Edit {
            start: stmt.span.start,
            end: stmt.span.end,
            text: sketch(capture, dict, &stmt.tokens, &[]),
            ordinal: stmt.line,
            label: RedactLabel::CertKey,
            detectors: DetectorSet::PEM_ARMOUR,
            node: None,
            quarantine: true,
        });
        return;
    }

    let entry = m.entry.and_then(|e| dict.entry(e));
    // "Argument tokens": on a dictionary-matched statement the tokens its
    // captures consume plus the unconsumed trailing tokens; on an Unmapped
    // statement every token after the longest known prefix.
    let mut args: Vec<usize> = Vec::new();
    match entry {
        Some(e) => {
            for (idx, seg) in e.path.iter().enumerate() {
                if matches!(seg, PathSeg::Capture(_)) {
                    args.push(idx);
                }
            }
            for idx in m.consumed..segs.len() {
                args.push(idx);
            }
        }
        None => args.extend(m.known_prefix..segs.len()),
    }
    let secret_pos = entry.and_then(|e| e.secret.and_then(|_| e.secret_pos()));
    let statement = statement_of(&segs);
    let mut first_hit: Option<usize> = None;
    let mut hit: BTreeSet<usize> = BTreeSet::new();

    for at in args {
        let text = match segs.get(at) {
            Some(t) => t.as_str(),
            None => continue,
        };
        let mut detectors = 0u8;
        let mut label = RedactLabel::Unknown;
        if Some(at) == secret_pos {
            detectors |= DetectorSet::PATH;
            if let Some(l) = entry.and_then(|e| e.secret) {
                label = l;
            }
        }
        if crypt_prefix(text) {
            detectors |= DetectorSet::CRYPT_PREFIX;
        }
        if pieces(text).any(vendor_key_prefix) || url_password(text) {
            detectors |= DetectorSet::KEY_PREFIX;
        }
        if long_hex(text) {
            detectors |= DetectorSet::LONG_HEX;
        }
        // The base64 guard: `14` §9.4's three-condition rule keeps
        // fingerprints and descriptions alive. A statement the dictionary
        // matched is never "no better information" -- but that is only true of
        // the tokens the entry actually DESCRIBES.
        //
        // DEFECT, found 2026-08-15 during this reconciliation. This guard read
        // `entry.is_none()`, so teaching the dictionary any prefix of a
        // statement switched the base64 detector off for the WHOLE line,
        // including trailing tokens the entry never described. Driven:
        //
        //   set protocols ospf area 0.0.0.0 interface ge-0/0/0.0 \
        //       authentication simple-password <28 chars>
        //
        // -- a form Juniper documents at exactly that hierarchy level -- was
        // DESTROYED at baseline `adbb590`, where nothing under `protocols`
        // matched and `entry` was `None`, and would have been STORED VERBATIM
        // once the OSPF entries landed. `simple-password` is not a member of
        // `SECRET_WORD_LIST` (that list holds `password`, and `is_secret_word`
        // is whole-string equality after folding), so no other detector fires
        // and the leaf-name walk below cannot save it.
        //
        // The rule is the same one the `leaf_hit` match below states: a token
        // past the end of the entry's path is a token the entry never
        // described, so the entry is the wrong authority on it. Two detectors
        // had this bug; fixing one and leaving the other is what made a latent
        // hole into a live invariant-3 regression.
        let described_by_entry = entry.is_some_and(|e| at < e.path.len());
        if !described_by_entry && base64ish(text) {
            detectors |= DetectorSet::BASE64;
        }
        // A description is the one value a person types into a box, and pfSense and OPNsense
        // `descr` fields carry notes like `WAN pppoe pw Pp4q` and `wifi:Wq3zKEY` (found
        // 2026-12-12). None of the shape detectors above reads a short typed password, so a value
        // these two platforms' entries bind as free text is read with the bare check. Only these
        // two: on other platforms a description is read by the shape detectors alone, as before,
        // because the bare check would destroy descriptions there that carry no credential
        // (`BGP community: 65000:100`, `PW Core1 to Edge2`), found by this change's attack round.
        if entry.is_some_and(|e| captures_free_text(e, at))
            && matches!(dict.platform(), "pfsense" | "opnsense")
            && looks_like_credential_bare(text)
        {
            detectors |= DetectorSet::LEAF_NAME;
        }
        let leaf_hit = match entry {
            // A token PAST the end of what the entry consumed is a token the
            // entry says nothing about, so the entry's own path cannot be the
            // only authority on whether it follows a secret word. The raw line
            // is also consulted there.
            //
            // This is a defect fix, not a widening convenience, and it was
            // found twice independently. (a) The hole was already reachable
            // through the shipped `security-zone … interfaces <unit>` partial
            // entry: `set security zones security-zone Z interfaces ge-0/0/0.0
            // <anything> secret VALUE` matched that entry, so the walk ran over
            // a six-segment path that ends at `interfaces` and never saw the
            // word `secret` on the actual line. (b) The BGP entries make it
            // reachable a second way: `set protocols bgp group G neighbor
            // 203.0.113.1 authentication-key <key>` matches the six-segment
            // `… neighbor $n` entry, leaving `authentication-key` and the key
            // itself as trailing tokens. Judged by the entry's path the walk
            // looks back over `neighbor` and `group` and says clean; judged by
            // the statement it looks back over `authentication-key` and
            // destroys the key. Adding bare-stanza entries (2026-08-15)
            // multiplies the reachable paths, which is what made the hole worth
            // closing rather than merely worth noting.
            //
            // The two walks are UNIONED, never swapped, so this branch is
            // strictly stronger than either alone. They see different windows
            // and each has a blind spot the other covers: the entry walk skips
            // captures and so reaches two LITERALS back in the path, while the
            // raw walk sees the two physical segments before the token, one of
            // which is usually the preceding capture's value and therefore a
            // wasted slot. `14` §9.7 states the direction of error for this
            // gate as destruction, so: hit if either hits.
            //
            // `secret_exempt` suppresses only its own half. An exemption is a
            // claim about the shape the entry models -- the field card's
            // `perfect-forward-secrecy keys group14` -- granted by review for
            // one statement form, and it cannot speak for tokens outside that
            // form, so it may not veto the raw walk.
            //
            // THE ENTRY WALK IS BOUNDED TO ONE TOKEN PAST THE PATH, AND THAT
            // BOUND IS A DEFECT FIX (2026-08-29).
            //
            // `leaf_name_walk(path, at)` starts `path.iter().take(at)`, which
            // for every `at >= path.len()` is the WHOLE path — so it returns
            // the same answer for a token one past the entry as for a token
            // twenty past it. It has no notion of distance once it leaves the
            // modelled path, because the tokens out there are not IN the path
            // to be counted.
            //
            // That was harmless while no short entry path carried a secret
            // word. Adding `trap-group` to the word list on 2026-08-17 — to
            // give `snmp.trap-group` the second detector every other declared
            // secret already had — made it reachable, and it destroyed the
            // whole tail of the statement:
            //
            //   set snmp trap-group branch-traps targets 192.0.2.20 \
            //       categories link routing
            //
            // is one secret (`branch-traps`, which Juniper puts in the trap
            // PDU as the community) followed by five tokens of ordinary
            // configuration — and all six were destroyed, unbounded, because
            // `[snmp, trap-group, $g]` is three segments long and every token
            // past it looks equally adjacent to `trap-group`.
            //
            // **This reduces what the gate destroys, which is the dangerous
            // direction**, so it is bounded as narrowly as the defect allows:
            // the entry walk still runs for the token IMMEDIATELY past the
            // modelled path, which is the only position the path's own leaf
            // names can honestly speak about. Everything beyond that is judged
            // by `raw_walk`, which reads the statement's real preceding tokens
            // and has always had the two-token bound this one lacked. The
            // union is unchanged in strength for every case the paragraphs
            // above describe: the BGP key sits two past its entry and is
            // caught by the raw walk on `authentication-key`; the zones hole
            // is caught by the raw walk on `secret`; a bare
            // `set snmp trap-group NAME` is at `path.len() - 1` and never
            // reaches this arm at all.
            //
            // `14` §9.7 makes destruction the safe direction of error, and it
            // still is — but destroying an unbounded run of the network is not
            // erring toward safety, it is erring toward an estate that has
            // lost the addresses it exists to record (`38` §14.4: the secrets
            // are 2% of the file, the other 98% is the network).
            Some(e) if at >= e.path.len() => {
                raw_walk(&segs, at, &statement)
                    || (at == e.path.len() && !e.secret_exempt && dict::leaf_name_walk(&e.path, at))
            }
            Some(e) => {
                // The suppression the field card's own `perfect-forward-secrecy
                // keys group14` line forces (§12 item 2).
                !e.secret_exempt && dict::leaf_name_walk(&e.path, at)
            }
            None => raw_walk(&segs, at, &statement),
        };
        if leaf_hit {
            detectors |= DetectorSet::LEAF_NAME;
        }
        if detectors == 0 {
            continue;
        }
        if pre_redacted(text) {
            already.insert(stmt.line.0);
            continue;
        }
        let token = match stmt.tokens.get(at) {
            Some(t) => *t,
            None => continue,
        };
        first_hit.get_or_insert(at);
        hit.insert(at);
        edits.push(Edit {
            start: token.span.start,
            end: token.span.end,
            text: marker(label),
            ordinal: stmt.line,
            label,
            detectors,
            node: stmt.path.get(at).copied(),
            quarantine: false,
        });
    }

    // #104 items 2 and 3: a destroyed value followed by broken quoting. The lexer's
    // token boundaries are only as good as the quoting, and a value like
    // `'it's  horse  staple'` lexes as `'it's`, `horse`, `staple'`: the first two sit
    // within the leaf-name walk's two-token reach and the third does not. Where any
    // token from the first destroyed one onward has a quote that does not open and
    // close it cleanly, where the secret ends is unknown, so everything after it on the
    // line goes too. Destruction is §9.7's direction of error, and this only fires on a
    // line that already lost a secret.
    let Some(first) = first_hit else {
        return;
    };
    let broken = stmt
        .tokens
        .iter()
        .skip(first)
        .any(|t| quoting_is_broken(capture, t));
    if !broken {
        return;
    }
    for at in first + 1..segs.len() {
        if hit.contains(&at) {
            continue;
        }
        let Some(token) = stmt.tokens.get(at) else {
            continue;
        };
        edits.push(Edit {
            start: token.span.start,
            end: token.span.end,
            text: marker(RedactLabel::Unknown),
            ordinal: stmt.line,
            label: RedactLabel::Unknown,
            detectors: DetectorSet::QUOTE_WRAP,
            node: stmt.path.get(at).copied(),
            quarantine: false,
        });
    }
}

/// Does this token's quoting leave its extent in doubt? A quoted token that is not
/// exactly one quote, its content and the same quote (`'a'b`, `'it's`), or a bare token
/// carrying a quote character (`staple'`).
/// Whether the path position `at` is a capture the entry binds as free text (`Text`).
fn captures_free_text(entry: &dict::Entry, at: usize) -> bool {
    let Some(PathSeg::Capture(name)) = entry.path.get(at) else {
        return false;
    };
    entry
        .nodes
        .iter()
        .flat_map(|n| n.fields.iter())
        .chain(entry.edges.iter().flat_map(|e| e.fields.iter()))
        .any(|f| {
            matches!(&f.value, dict::ValueSpec::From { from, ty: dict::ValueTy::Text } if from == name)
        })
}

fn quoting_is_broken(capture: &str, token: &lex::Token) -> bool {
    let raw = lex::token_text(capture, token);
    let is_quote = |c: char| c == lex::JUNOS_SET.quote || Some(c) == lex::JUNOS_SET.alt_quote;
    match token.kind {
        lex::TokenKind::Quoted => {
            let Some(q) = raw.chars().next() else {
                return false;
            };
            let Some(inner) = raw.strip_prefix(q).and_then(|t| t.strip_suffix(q)) else {
                return true;
            };
            // An unescaped quote of either kind inside means pieces were glued.
            let mut escaped = false;
            for c in inner.chars() {
                if escaped {
                    escaped = false;
                } else if c == lex::JUNOS_SET.escape {
                    escaped = true;
                } else if is_quote(c) {
                    return true;
                }
            }
            false
        }
        lex::TokenKind::Bare => raw.chars().any(is_quote),
        _ => false,
    }
}

/// `14` §9.7's DECISION: an `Unshaped` line is run through the value-shape
/// detectors at token granularity, at maximum aggression, and a line that
/// trips any of them is quarantined — text destroyed, shape sketch stored.
fn gate_unshaped(
    capture: &str,
    dict: &Dictionary,
    line: &UnshapedLine,
    whole: bool,
    edits: &mut Vec<Edit>,
) {
    let texts: Vec<String> = line
        .tokens
        .iter()
        .map(|t| lex::interned_text(capture, t, &lex::JUNOS_SET))
        .collect();
    gate_unshaped_texts(
        capture,
        dict,
        line.line,
        line.span,
        &line.tokens,
        &texts,
        whole,
        edits,
    );
}

/// [`gate_unshaped`] over tokens whose text the caller has already read.
#[allow(clippy::too_many_arguments)]
fn gate_unshaped_texts(
    capture: &str,
    dict: &Dictionary,
    ordinal: LineOrdinal,
    span: ByteSpan,
    tokens: &[lex::Token],
    texts: &[String],
    whole: bool,
    edits: &mut Vec<Edit>,
) {
    // Detection reads WORDS: a quoted token (`'snmp community X'`) is one lexer token but
    // the leaf-name walk and the shape detectors work on whitespace-separated words,
    // so each token's words are laid out flat. The sketch below still uses the tokens.
    let words: Vec<String> = texts
        .iter()
        .flat_map(|t| {
            let mut w: Vec<String> = t.split_whitespace().map(str::to_owned).collect();
            if w.is_empty() {
                w.push(t.clone());
            }
            w
        })
        .collect();
    let statement = statement_of(&words);
    let mut detectors = 0u8;
    let mut label = RedactLabel::Unknown;
    for (at, text) in words.iter().enumerate() {
        if text.starts_with("-----BEGIN") {
            detectors |= DetectorSet::PEM_ARMOUR;
            label = RedactLabel::CertKey;
        }
        // The content detectors run from token 0. They used to start at token
        // 2, and the cost was a whole class of paste: a **bare private key**.
        //
        //   -----BEGIN RSA PRIVATE KEY-----
        //   MIIEowIBAAKCAQEA…                <- one token, at index 0
        //   -----END RSA PRIVATE KEY-----
        //
        // The armour line was caught and quarantined; the key underneath was
        // one token on its own line, never reached index 2, and survived into
        // the capture in full. Demonstrated against the shipped code.
        //
        // `raw_walk` still needs its offset and keeps it below — it reads the
        // tokens *before* `at` to decide whether a leaf name marks this one as
        // a secret, so at index 0 and 1 there is nothing for it to read. The
        // other three are pure functions of the token's own text and never
        // needed the offset at all.
        // The content detectors run over the token AND over its pieces split
        // on `=`, `:` and `,` — see `pieces`. A whole-token test is a Junos
        // assumption: Junos writes `… ascii-text $9$abc`, with a space, so the
        // secret is its own token. Almost nothing else does.
        if url_password(text) {
            detectors |= DetectorSet::KEY_PREFIX;
        }
        for piece in pieces(text) {
            if crypt_prefix(piece) {
                detectors |= DetectorSet::CRYPT_PREFIX;
            }
            if vendor_key_prefix(piece) {
                detectors |= DetectorSet::KEY_PREFIX;
            }
            if long_hex(piece) {
                detectors |= DetectorSet::LONG_HEX;
            }
            if base64ish(piece) {
                detectors |= DetectorSet::BASE64;
            }
        }
        // `key=value` and `key: value`, where the key is a secret word. This is
        // the shape of NetworkManager keyfiles, WireGuard configs, systemd
        // units, `docker compose config` output and `/etc/shadow` — none of
        // which the leaf-name walk below can see, because on those the leaf
        // name is not a preceding *token*, it is the left half of one.
        if let Some((lhs, rhs)) = text.split_once(['=', ':']) {
            if sweep_key_names_a_secret(lhs.trim())
                || (netbird_env_name(lhs) && filled_value(rhs))
                || (nb_word(lhs) == "key" && uuid_shape(bare_value(rhs)))
                || (lhs == "--setup-key" && filled_value(rhs))
                || (lhs == "-k" && uuid_shape(bare_value(rhs)))
            {
                detectors |= DetectorSet::LEAF_NAME;
            }
        }
        // `-kUUID`, and a whole JSON object in one token (`{"id":1,"key":"UUID"}`).
        if nb_word(text)
            .strip_prefix("-k")
            .is_some_and(|v| uuid_shape(bare_value(v)))
            || json_setup_key(text)
            || unquoted_json_key(text)
        {
            detectors |= DetectorSet::LEAF_NAME;
        }
        // `<name>value</name>`, the shape of a pfSense `config.xml` pasted somewhere that
        // is not the pfSense reader: a note, or a fragment with no `<pfsense>` root. The
        // element's name is the key, as the left half of `key=value` is above.
        if let Some(name) = xml_element_name(text) {
            if sweep_key_names_a_secret(name) {
                detectors |= DetectorSet::LEAF_NAME;
            }
        }
        // `at >= 1`, not `>= 2`. `raw_walk` looks back at most two tokens, so
        // one preceding token is enough for it to have something to read — and
        // at `>= 2` the shape `key-string <secret>` was missed outright, which
        // is a live secret form on Arista, Omada and Sodola.
        if at >= 1 && raw_walk(&words, at, &statement) {
            detectors |= DetectorSet::LEAF_NAME;
        }
    }
    // A comment or other line that produced no statement (`whole`), read whole by the shared
    // detector: an XML comment `<!-- old root pw Cm4z -->` names its password with a word no token
    // rule above knows (found 2026-12-12). Bare, because this sweep's direction of error is
    // destruction.
    if whole && detectors == 0 && looks_like_credential_bare(&words.join(" ")) {
        detectors |= DetectorSet::LEAF_NAME;
    }
    if detectors == 0 {
        return;
    }
    edits.push(Edit {
        start: span.start,
        end: span.end,
        text: sketch(capture, dict, tokens, texts),
        ordinal,
        label,
        detectors,
        node: None,
        quarantine: true,
    });
}

/// §4.6's two-position leaf-name walk over raw tokens: no capture positions
/// are known, so every preceding token counts as a position.
/// A token, plus its pieces split on the separators the lexer does not treat
/// as separators: `=`, `:` and `,`.
///
/// `lex.rs`'s table separates on space, tab, quote and brackets and nothing
/// else, which is correct for Junos set-form and wrong for the rest of the
/// world. Without this, a whole-token detector never sees the secret in
/// `psk=hunter2`, `PrivateKey=<base64>`, `root:$6$…:19000:…` or
/// `DB_PASSWORD: hunter2` — all four were demonstrated leaking, verbatim, with
/// `drops = 0`, against the shipped code on 2026-08-10.
///
/// The whole token is yielded first so nothing that fired before can stop
/// firing: this only ever adds detections.
/// Does this `key=`/`key:` left-hand side name a secret?
///
/// `is_secret_word` is an exact match against `14` §9.4's list, which is right
/// for a Junos path segment — those are exactly `pre-shared-key`, `secret`,
/// `community`. It is wrong for a settings key, where the secret word is a
/// *component* of a compound name: `DB_PASSWORD`, `admin_password`,
/// `TlsDnsApiKey`. So each `_`, `-` and `.` separated part is tested too.
///
/// **Only on the safety-net path.** `14` §9.7 puts the unshaped sweep at
/// maximum aggression on purpose, and a false positive there quarantines a
/// line Fathom had already failed to understand — it costs a residue line's
/// text, not a fact. The bound-statement path keeps the exact match, because
/// there redaction is driven by the dictionary and precision is the point.
fn key_names_a_secret(lhs: &str) -> bool {
    let lhs = uncommented(lhs);
    if dict::is_secret_word(lhs) {
        return true;
    }
    lhs.split(['_', '-', '.'])
        .any(|part| !part.is_empty() && dict::is_secret_word(part))
}

/// A key with the comment marker written against it taken off: `#psk="…"`, the line
/// `wpa_passphrase` prints above the hashed key with the passphrase itself in it
/// (`printf("\t#psk=\"%s\"\n", passphrase)` in hostap's `wpa_supplicant/wpa_passphrase.c`, read
/// 2026-12-12 at the github.com/rsta2/hostap mirror, main; w1.fi could not be reached), and a
/// setting commented out where it stood (`#password=…`, `;secret=…`). A commented secret is
/// still a secret: the line is stored as pasted.
fn uncommented(lhs: &str) -> &str {
    lhs.trim_start_matches(['#', ';', '!'])
}

/// A token and its pieces, as described above `key_names_a_secret`.
/// `<` and `>` are separators too (#104 item 4): a base64 key inside an XML element,
/// `<prv>LS0tLS1CRUdJTi…</prv>`, is one token whose angle brackets kept `base64ish` from
/// ever seeing the value. `[` and `]` too (2026-12-12): a doc's link syntax,
/// `[[x:7K3MQ9ZP2WRT8VXN4HJC6BDF5A]]`, hid a key from every shape the same way.
fn pieces(text: &str) -> impl Iterator<Item = &str> + '_ {
    std::iter::once(text).chain(
        text.split(['=', ':', ',', '<', '>', '[', ']'])
            .filter(|p| !p.is_empty()),
    )
}

/// The name of the element a token opens, `password` in `<password>x</password>`.
/// Only an opening tag with its `>` in the same token counts, so `<REDACTED:psk>` and a
/// bare `<` in prose are not elements.
fn xml_element_name(word: &str) -> Option<&str> {
    let rest = word.strip_prefix('<')?;
    let end = rest.find('>')?;
    let name = &rest[..end];
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    ok.then_some(name)
}

/// Settings keys that name a credential in another platform's export and that neither
/// [`SECRET_WORD_LIST`] nor its component split can see, matched as a whole key (or the
/// last `.` part of a RouterOS v7 dotted key), never by component.
///
/// #104 item 4: a paste is gated by one dictionary, and the note box runs the set-form
/// dictionaries only, so a RouterOS or pfSense secret that reaches either door is
/// guarded by this sweep alone. Each name below is one the platform's own dictionary
/// declares `secret:` (`corpus/dict/routeros/secrets.yaml`, `corpus/dict/pfsense/
/// secrets.yaml`, sources in their READMEs). Found 2026-10-25 by driving every declared
/// secret through every dictionary's gate: `pin=8841` and `<rocommunity>…` survived.
///
/// They are NOT added to [`SECRET_WORD_LIST`], for two reasons. That list also drives
/// the dictionary gate's secret coupling, and `identity` would refuse `/system identity
/// set name=`, which is a hostname. And it drives ADR-0041's hint over typed text, where
/// `source: 10.0.0.1` must not be marked. Here a false positive costs only the text of
/// a line Fathom did not understand (`14` §9.7).
///
/// - RouterOS: `pin` (LTE, PPP client), `sim-pin`, `cak` (MACsec), `identity`
///   (ZeroTier's private identity), and the four script bodies, which can hold any
///   credential in any spelling (`source`, `on-event`, `up-script`, `down-script`).
/// - pfSense: names run together with no separator: `rocommunity`, `rwcommunity`,
///   `ipsecpsk`, `privatekey`, `accountkey`, `vouchersyncpass`, and the password
///   hashes `bcrypt-hash`, `sha512-hash`.
pub const SWEEP_KEY_LIST: [&str; 16] = [
    "pin",
    "sim-pin",
    "cak",
    "identity",
    "source",
    "on-event",
    "up-script",
    "down-script",
    "rocommunity",
    "rwcommunity",
    "ipsecpsk",
    "privatekey",
    "accountkey",
    "vouchersyncpass",
    "bcrypt-hash",
    "sha512-hash",
];

/// [`key_names_a_secret`], plus [`SWEEP_KEY_LIST`]. The unshaped sweep's question only.
fn sweep_key_names_a_secret(lhs: &str) -> bool {
    if key_names_a_secret(lhs) {
        return true;
    }
    let fold = |s: &str| s.to_ascii_lowercase().replace('_', "-");
    let whole = fold(uncommented(lhs));
    let last = whole.rsplit('.').next().unwrap_or("").to_owned();
    SWEEP_KEY_LIST.iter().any(|w| *w == whole || *w == last)
}

// ---------------------------------------------------------------------------
// ADR-0041 D5 — the hint, built from nothing the gate does not already have
// ---------------------------------------------------------------------------

/// **Does a hand-typed value LOOK like a credential? A HINT, never a fact.**
///
/// ADR-0041 answers the hole `2026-09-03-the-gate-is-only-on-the-paste-box.mjs`
/// proved: every write path that is not `OP_PASTE` parses raw bytes straight
/// into a typed slot, so the schema's nineteen free-text `notes` and
/// `description` fields are ungated by construction. The owner's decision
/// (ADR-0041 §2) is to MARK a value that looks like a credential wherever it
/// is shown, never to refuse or destroy it — refusing is defeated by
/// rewording and protects only the person typing, where the mark protects
/// whoever reads the field next.
///
/// **Built from nothing new (D5).** Two instruments the gate already runs,
/// and no third: the [`SECRET_WORD_LIST`] adjacency rule
/// ([`adjacent_secret_word`], the same `key: value` / `key=value` shape
/// [`key_names_a_secret`] already tests against Junos's own set-form) and the
/// three value shapes the unshaped sweep already runs over free text —
/// [`crypt_prefix`], [`long_hex`] and [`base64ish`], read through [`pieces`].
/// A second, hand-tuned detector was refused for the gate itself for exactly
/// this reason — `49` §1: *"a second implementation … maintained by one
/// person, guaranteed to drift"* — and the reasoning is identical here.
///
/// **Never gates anything.** This function decides nothing about whether a
/// value is kept; it is a pure predicate over already-typed text, called
/// after the value has already been accepted and stored (D1). Whatever calls
/// it may render a mark; nothing may call it to refuse a write.
///
/// **Direction of error, same as the gate's (D8).** A missed key costs a
/// credential left unmarked; a false mark costs a glance. So a bare shape
/// match (`crypt_prefix`/`long_hex`/`base64ish`) trips on its own, with no
/// secret word required — the exact instrument the gate's own safety net
/// uses for the same reason. What it does NOT do is flag a secret word on
/// its own with no shape and no delimiter next to it: `"replaced the key
/// switch in rack 4"` must read clean, and the unit tests below pin that
/// prose alongside real credential shapes a device would actually accept.
pub fn looks_like_credential(text: &str) -> bool {
    on_every_reading(text, hint)
        || decoded_reading(text).is_some_and(|d| on_every_reading(&d, hint))
}

/// A key that names a credential in a request body, a query string, a config file or a page.
/// Its parts are split at `_`, `-`, `.` and a camelCase boundary ([`key_parts`]); it names one
/// when its last part, or its last two or three parts joined with `-`, is a [`SECRET_WORD_LIST`]
/// word (so the list stays the one place a credential's name is kept: `bindPassword`,
/// `ldapBindPw` as `bind-pw`, `otpSeed` as `otp_seed`, `community`), or one of the few names
/// only a request carries ([`KEYED_ONLY_NAMES`]: `pwd`, `pw`, `apikey`, `apitoken`, …), or ends
/// in `password`, `passwd`, `secret`, `token` or `passphrase` run together (`newpassword`,
/// `apitoken`). `key`, `keys`, `md5` and `hmac` name one only after `api`, `secret`, `private`
/// or `access` (`api_key`, `privateKey`; `aws_secret_access_key`), because alone they are a
/// JSON object's or a table's own words (`{"key": "name"}`, `sort_key`, `"md5": checksum`).
/// `pass` only after another part (`db_pass`): alone it is a test count (`pass=0 fail=0`).
/// Sources for the camelCase forms, read 2026-12-20: F5 Declarative Onboarding's
/// authentication examples (`bindPassword`, `newPassword`, `privateKey`); the AWS CLI's
/// credentials file (`aws_secret_access_key`).
fn names_a_credential_key(key: &str) -> bool {
    // The shortest name is two letters (`pw`): a one-letter key is none, and is not split.
    if key.len() < 2 {
        return false;
    }
    let parts = key_parts(key);
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    // Compared in place, `_` and `-` alike, with nothing allocated per list word: this runs for
    // every key in a line, and a line may hold tens of thousands (`a::` repeated).
    let dash = |b: u8| matches!(b, b'_' | b'-');
    let listed = |name: &str| {
        SECRET_WORD_LIST.iter().any(|w| {
            w.len() == name.len()
                && w.bytes()
                    .zip(name.bytes())
                    .all(|(x, y)| x == y || (dash(x) && dash(y)))
                && !KEYED_QUALIFIED.contains(w)
        }) || KEYED_ONLY_NAMES
            .iter()
            .any(|k| name.bytes().filter(|b| *b != b'-').eq(k.bytes()))
    };
    let n = parts.len();
    for take in 1..=3.min(n) {
        if listed(&parts.get(n - take..).unwrap_or_default().join("-")) {
            return true;
        }
    }
    let run_together = parts.last().is_some_and(|last| {
        ["password", "passwd", "secret", "token", "passphrase"]
            .iter()
            .any(|w| last.ends_with(w))
    });
    run_together
        || matches!(
            parts.as_slice(),
            [_, .., "pass"] | [.., "api" | "secret" | "private" | "access", "key" | "keys"]
        )
}

/// [`SECRET_WORD_LIST`] words that name a credential as a key's last part only after a
/// qualifier (see [`names_a_credential_key`]).
const KEYED_QUALIFIED: [&str; 4] = ["key", "keys", "md5", "hmac"];

/// Names a request or a config file gives a credential that are not [`SECRET_WORD_LIST`] words,
/// compared with `-` taken out: `pwd`, `pw` (`adminPW`, `rootPw`), `apikey`, `apitoken`,
/// `secretkey`, `privatekey`, `accesstoken`, `clientsecret`.
const KEYED_ONLY_NAMES: [&str; 8] = [
    "pwd",
    "pw",
    "apikey",
    "apitoken",
    "secretkey",
    "privatekey",
    "accesstoken",
    "clientsecret",
];

/// A key's parts, lower case: split at `_`, `-` and `.`, before a capital that follows a small
/// letter or a digit (`accessToken`), and before the last capital of a run that a small letter
/// follows (`APIKey` reads `api`, `key`). At most 64 characters are read: no key is longer.
fn key_parts(key: &str) -> Vec<String> {
    let chars: Vec<char> = key.chars().take(64).collect();
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' || c == '-' || c == '.' {
            if !cur.is_empty() {
                parts.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let prev = i.checked_sub(1).and_then(|j| chars.get(j)).copied();
        let next = chars.get(i + 1).copied();
        let boundary = c.is_ascii_uppercase()
            && prev.is_some_and(|p| {
                p.is_ascii_lowercase()
                    || p.is_ascii_digit()
                    || (p.is_ascii_uppercase() && next.is_some_and(|n| n.is_ascii_lowercase()))
            });
        if boundary && !cur.is_empty() {
            parts.push(std::mem::take(&mut cur));
        }
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
}

/// `text` with escaped line breaks and tabs read as spaces and other backslashes dropped, so
/// `\"password\":\"x\"` reads as JSON and `\r\n\r\npassword=` keeps its key apart. Encodings are
/// [`decoded_reading`]'s, read beside this, never instead of it.
fn keyed_reading(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '\\' {
            match rest.as_bytes().get(1) {
                Some(b'r' | b'n' | b't') => {
                    out.push(' ');
                    rest = rest.get(2..).unwrap_or_default();
                }
                _ => rest = rest.get(1..).unwrap_or_default(),
            }
            continue;
        }
        out.push(c);
        rest = rest.get(c.len_utf8()..).unwrap_or_default();
    }
    out
}

/// The named character references [`decode_once`] reads (HTML Living Standard, named character
/// references, read 2026-12-20), each to the ASCII character it names.
const NAMED_REFERENCES: [(&str, char); 14] = [
    ("quot", '"'),
    ("apos", '\''),
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("equals", '='),
    ("colon", ':'),
    ("sol", '/'),
    ("num", '#'),
    ("percnt", '%'),
    ("plus", '+'),
    ("semi", ';'),
    ("comma", ','),
    ("nbsp", ' '),
];

/// What `text` reads as once the encodings a form, a URL, a JSON string or a page put on it are
/// taken off, two layers deep (`%2526` is `%26` is `&`; `&amp;quot;` is `&quot;` is `"`), or
/// `None` when nothing in it is encoded. Every check reads this beside the text as written
/// ([`looks_like_credential`], [`looks_like_credential_bare`]), never instead of it, so
/// decoding can only add to what is refused (#524's security round: decoding `%26` alone read
/// `password=%26Zq93Ap!k7` as an empty value). Linear: two passes, each a fixed amount of work
/// per character.
fn decoded_reading(text: &str) -> Option<String> {
    let once = decode_once(text)?;
    Some(decode_once(&once).unwrap_or(once))
}

/// One layer of [`decoded_reading`]: percent-encoding of any ASCII character (RFC 3986 §2.1),
/// `+` as a space (the WHATWG URL Standard's `application/x-www-form-urlencoded`), a JSON string's
/// `\uXXXX` below 128 and its escapes (RFC 8259 §7), numeric character references below 128 and
/// [`NAMED_REFERENCES`] (HTML Living Standard §13.5), and typographic quotes as plain ones. All
/// read 2026-12-20. A control character decodes to a space. `None` when nothing changed.
fn decode_once(text: &str) -> Option<String> {
    if !text.contains([
        '%', '+', '\\', '&', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}',
    ]) {
        return None;
    }
    let ascii = |v: u32| -> Option<char> {
        let c = char::from_u32(v).filter(char::is_ascii)?;
        Some(if c.is_ascii_control() { ' ' } else { c })
    };
    let hex = |s: &str| u32::from_str_radix(s, 16).ok();
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let hex_at = |from: usize, len: usize| -> Option<char> {
            rest.get(from..from + len)
                .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(hex)
                .and_then(ascii)
        };
        let (decoded, used) = match c {
            // `%u003d`, the old JavaScript `escape()` form (#524's second round, R2-6).
            '%' if matches!(rest.as_bytes().get(1), Some(b'u' | b'U')) => (hex_at(2, 4), 6),
            '%' => (hex_at(1, 2), 3),
            '+' => (Some(' '), 1),
            '\\' => match rest.as_bytes().get(1) {
                Some(b'u') => (hex_at(2, 4), 6),
                // `\x3d`, a C or JavaScript string's hex escape (R2-6).
                Some(b'x' | b'X') => (hex_at(2, 2), 4),
                Some(b'r' | b'n' | b't') => (Some(' '), 2),
                Some(&b @ (b'"' | b'\'' | b'/' | b'\\')) => (Some(char::from(b)), 2),
                _ => (None, 1),
            },
            '&' => {
                let body: String = rest
                    .get(1..)
                    .unwrap_or_default()
                    .chars()
                    .take(10)
                    .take_while(|c| *c != ';')
                    .collect();
                let closed = rest
                    .get(1 + body.len()..)
                    .is_some_and(|r| r.starts_with(';'));
                // HTML also reads a numeric reference, and `amp`, `lt`, `gt` and `quot`, with no
                // `;` (`&#61Hunter22`): the digits, or the name, end it (R2-6).
                if rest.as_bytes().get(1) == Some(&b'#') {
                    // Any number of leading zeros (`&#0000061`, #524's third round), then at most
                    // six digits.
                    let hexed = rest.get(2..).is_some_and(|r| r.starts_with(['x', 'X']));
                    let (radix, lead) = if hexed { (16, 3) } else { (10, 2) };
                    let num = rest.get(lead..).unwrap_or_default();
                    let zeros = num.len() - num.trim_start_matches('0').len();
                    let sig: String = num
                        .get(zeros..)
                        .unwrap_or_default()
                        .chars()
                        .take(6)
                        .take_while(|c| c.is_digit(radix))
                        .collect();
                    let n = zeros + sig.len();
                    let semi = usize::from(num.get(n..).is_some_and(|r| r.starts_with(';')));
                    let v = (n > 0)
                        .then(|| {
                            u32::from_str_radix(if sig.is_empty() { "0" } else { &sig }, radix)
                                .ok()
                                .and_then(ascii)
                        })
                        .flatten();
                    (v, lead + n + semi)
                } else if closed {
                    let v = NAMED_REFERENCES
                        .iter()
                        .find(|(n, _)| n.eq_ignore_ascii_case(&body))
                        .map(|(_, c)| *c);
                    (v, 2 + body.len())
                } else {
                    match ["amp", "lt", "gt", "quot"].iter().find(|n| {
                        body.get(..n.len())
                            .is_some_and(|h| h.eq_ignore_ascii_case(n))
                    }) {
                        Some(n) => (
                            NAMED_REFERENCES
                                .iter()
                                .find(|(m, _)| m == n)
                                .map(|(_, c)| *c),
                            1 + n.len(),
                        ),
                        None => (None, 1),
                    }
                }
            }
            '\u{2018}' | '\u{2019}' => (Some('\''), c.len_utf8()),
            '\u{201C}' | '\u{201D}' => (Some('"'), c.len_utf8()),
            _ => (None, c.len_utf8()),
        };
        let step = match decoded {
            Some(d) => {
                out.push(d);
                changed = true;
                used
            }
            None => {
                out.push(c);
                c.len_utf8()
            }
        };
        rest = rest.get(step..).unwrap_or_default();
    }
    changed.then_some(out)
}

/// A placeholder written where a value goes, `<secret>` or `<your password here>`: a `<`, words
/// of letters, spaces, `_` and `-`, and a `>` (`14` §9.6's shape, as [`pre_redacted`] reads it).
fn placeholder_at(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('<') else {
        return false;
    };
    let inner: String = rest
        .chars()
        .take(KEYED_VALUE_CHARS)
        .take_while(|c| *c != '>')
        .collect();
    !inner.is_empty()
        && rest.get(inner.len()..).is_some_and(|r| r.starts_with('>'))
        && inner
            .chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, ' ' | '_' | '-'))
}

/// A credential written as a key and its value the way a request, a config file or a page
/// carries one, anywhere in the text, escaped quotes read as quotes:
///
/// - a form, query string or INI file: `password=FormPw55&`, `?apikey=Ak9Qz7Lm2`, `password =
///   Hunter22`, `<user password="Px77"/>`. The value right after the `=`, or with a space on both
///   sides of it, so `password= is set below` reads as the sentence it is;
/// - JSON and JavaScript: `"password":"JsPw0rd77"`, `\"client_secret\": \"CsX8\"`, and a key
///   without quotes when its value has them, `{password: "Js77"}`;
/// - XML: `<password>Px77</password>`, `<ns:Password><![CDATA[Px77]]></ns:Password>`;
/// - any of these encoded, through the decoded reading every check reads beside the text
///   ([`decoded_reading`]).
///
/// A quoted value is read to its closing quote, so one that starts with `&` or `,`
/// (`"clientSecret":"&Zq93"`) is still read.
/// Found by the 2026-12-19 re-checks of the BIG-IP reader: a monitor's request body held them
/// inside a quoted string, where no word-level rule reads, and rule 4 has the server refuse a
/// credential the browser's gate missed. A value that is empty, all punctuation, a gate marker
/// ([`marker_len`]) or a placeholder ([`placeholder_at`]) is no credential; nor is JSON's bare
/// `null`, `true` or `false`, though the same word in quotes is a password a device takes
/// (`"password":"null"`, #519). A value that only starts with `<` (`<Hunter22`) is one. Linear
/// in the text's length: a value is read for at most [`KEYED_VALUE_CHARS`] characters and an XML
/// tag for at most [`KEYED_TAG_CHARS`], so a writer cannot stall the check with a long run of
/// keys (the 2026-12-19 final re-check: `apikey=<` 20,000 times).
fn keyed_credential(text: &str) -> bool {
    if !text.contains(['=', ':', '>']) {
        return false;
    }
    let t = keyed_reading(text);
    let bytes = t.as_bytes();
    // `.` too, for a dotted key in quotes (`{"db.password": "x"}`).
    let is_key = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
    // `spaced`: spaces before the value may be skipped. `need_quote`: the value must be quoted.
    let value_at = |from: usize, spaced: bool, need_quote: bool| -> bool {
        let rest = t.get(from..).unwrap_or_default();
        let rest = if spaced { rest.trim_start() } else { rest };
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
        let unquoted = rest.trim_start_matches(['"', '\'']);
        let quoted = quote.is_some();
        if need_quote && !quoted {
            return false;
        }
        let rest = unquoted;
        if marker_len(rest).is_some() || placeholder_at(rest) {
            return false;
        }
        if shell_expansion(rest, quote) {
            return false;
        }
        let value: String = rest
            .chars()
            .take(KEYED_VALUE_CHARS)
            .take_while(|c| match quote {
                Some(q) => *c != q && *c != '\n',
                None => {
                    !c.is_whitespace() && !matches!(c, '"' | '\'' | '&' | ',' | ';' | '}' | ')')
                }
            })
            .collect();
        !value.is_empty()
            && value.chars().any(|c| c.is_alphanumeric())
            && (quoted || !matches!(value.as_str(), "null" | "true" | "false"))
    };
    let mut at = 0;
    while at < bytes.len() {
        if bytes.get(at) == Some(&b'<') && xml_credential(&t, at) {
            return true;
        }
        if !bytes.get(at).copied().is_some_and(is_key) {
            at += 1;
            continue;
        }
        let start = at;
        while bytes.get(at).copied().is_some_and(is_key) {
            at += 1;
        }
        let key = t.get(start..at).unwrap_or_default();
        if !names_a_credential_key(key) {
            continue;
        }
        let before = start.checked_sub(1).and_then(|i| bytes.get(i)).copied();
        let after = t.get(at..).unwrap_or_default();
        let gap = after.len() - after.trim_start().len();
        match (bytes.get(at).copied(), bytes.get(at + gap).copied()) {
            (Some(b'='), _) if value_at(at + 1, false, false) => return true,
            // `password = Hunter22`: a space on both sides of the `=`.
            (Some(b' ' | b'\t'), Some(b'='))
                if t.get(at + gap + 1..)
                    .is_some_and(|r| r.starts_with([' ', '\t']))
                    && value_at(at + gap + 1, true, false) =>
            {
                return true;
            }
            // `"password": "x"`, quotes on the key.
            (Some(q @ (b'"' | b'\'')), _) if before == Some(q) => {
                let after = t.get(at + 1..).unwrap_or_default();
                let gap = after.len() - after.trim_start().len();
                if after.trim_start().starts_with(':') && value_at(at + 1 + gap + 1, true, false) {
                    return true;
                }
            }
            // `{password: "x"}`: no quotes on the key, so the value needs them.
            (_, Some(b':'))
                if !matches!(before, Some(b'"' | b'\'' | b':'))
                    && value_at(at + gap + 1, true, true) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// Whether the `<` at `at` in `t` opens an XML element that names a credential and holds one:
/// `<password>Px77</password>`, with a namespace prefix or attributes on the tag, its value
/// perhaps in a CDATA section, and the element closing right after it. A self-closing tag
/// (`<password/>`) holds none. Reads at most
/// [`KEYED_TAG_CHARS`] of the tag and [`KEYED_VALUE_CHARS`] of the value.
fn xml_credential(t: &str, at: usize) -> bool {
    // The gate's own `<REDACTED:password>` is a marker, not an element.
    if t.get(at..).and_then(marker_len).is_some() {
        return false;
    }
    let tag: String = t
        .get(at + 1..)
        .unwrap_or_default()
        .chars()
        .take(KEYED_TAG_CHARS)
        .take_while(|c| *c != '>' && *c != '<')
        .collect();
    let rest = t.get(at + 1 + tag.len()..).unwrap_or_default();
    if !rest.starts_with('>') || tag.ends_with('/') {
        return false;
    }
    let name = tag.split(char::is_whitespace).next().unwrap_or_default();
    let local = name.rsplit(':').next().unwrap_or_default();
    if local.is_empty()
        || !local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || !names_a_credential_key(local)
    {
        return false;
    }
    let body = rest.get(1..).unwrap_or_default();
    let body = body.strip_prefix("<![CDATA[").unwrap_or(body);
    if marker_len(body).is_some() {
        return false;
    }
    let value: String = body
        .chars()
        .take(KEYED_VALUE_CHARS)
        .take_while(|c| *c != '<' && *c != ']')
        .collect();
    // The element must close right after its value, so a placeholder in a sentence (`set
    // password <password> then commit`) is not read as one.
    let after = body.get(value.len()..).unwrap_or_default();
    let after = after.strip_prefix("]]>").unwrap_or(after);
    let value = value.trim();
    after.starts_with("</") && !value.is_empty() && value.chars().any(|c| c.is_alphanumeric())
}

/// How far [`xml_credential`] reads a tag for its `>`: a name and a few attributes.
const KEYED_TAG_CHARS: usize = 256;

/// How far [`keyed_credential`] reads a value: enough to tell any credential from a marker or a
/// word, and a bound on its work.
const KEYED_VALUE_CHARS: usize = 64;

/// [`looks_like_credential`] over one reading of the text (see [`on_every_reading`]).
fn hint(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    for token in text.split_whitespace() {
        if url_password(token) {
            return true;
        }
        for piece in pieces(token) {
            if crypt_prefix(piece)
                || vendor_key_prefix(piece)
                || long_hex(piece)
                || base64ish(piece)
            {
                return true;
            }
        }
    }
    netbird_line(text)
        || adjacent_secret_word(text)
        || secret_word_then_password(text)
        || keyed_credential(text)
        || basic_credential(text)
        || named_value(text)
}

/// A word that names a secret with a password right after it and no `:`/`=` between: `enable
/// password Hunter2!`, `username admin secret Hunter2!`, `snmp-server community Pub1icRW RW`, `log in
/// as admin with password Hunter2!`. Found 2026-12-12 checking device docs (PR #451): a doc's body
/// is read by this prose check, and these read clean while [`looks_like_credential_bare`] caught
/// them. The value must be [`strong_shaped`], so `password reset procedure` and `the key switch`
/// still read clean; a plain-word password after the name (`enable secret cisco`) is left to the
/// bare check, which reads any word there.
///
/// A short password counts too after `pw`, `pwd`, `pass`, `psk`, `key` and the words that always
/// name one (`guest wifi pw Gw4k`, `WAN pppoe pw Pp4q`, `<!-- old root pw Cm4z -->`, `pw is
/// Gw4k`): people write four-character passwords in a box's description, and the checks that found
/// these (2026-12-12) found them in pfSense and OPNsense `descr` fields and XML comments. Such a
/// value needs a digit and a capital or symbol ([`short_typed_value`]). All lower case (`pass
/// inet6`, `key mgmt2`) is left to the bare check, because prose and pf rules put such words there.
fn secret_word_then_password(text: &str) -> bool {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    for (at, token) in tokens.iter().enumerate() {
        let strong = strong_shaped(token);
        let short = short_typed_value(&tokens, at);
        if !strong && !short {
            continue;
        }
        // The name is the word before, or the one before `is`, `-` or `=` (`pw is Gw4k`).
        let mut names = vec![at.checked_sub(1)];
        if at >= 2
            && tokens
                .get(at - 1)
                .is_some_and(|w| CONNECTORS.contains(&w.to_lowercase().as_str()))
        {
            names.push(Some(at - 2));
        }
        for name in names.into_iter().flatten().filter_map(|i| tokens.get(i)) {
            let lower = name.to_lowercase();
            let typed = typed_secret_word(name).is_some_and(|t| match t {
                Typed::Strong | Typed::Pass => true,
                Typed::Label => strong,
                Typed::Pin | Typed::Wifi => false,
            });
            let secret = dict::is_secret_word(name) || dict::is_secret_word(unwrapped(name));
            let short_name = matches!(
                unwrapped(&lower),
                "psk" | "key" | "password" | "passwd" | "secret"
            );
            if typed || snmp_key_word(&lower) || (secret && (strong || short_name)) {
                return true;
            }
        }
    }
    false
}

/// Words a person puts between a password's name and the password: `pw is Gw4k`, `pw - Gw4k`.
const CONNECTORS: [&str; 4] = ["is", "-", "=", "was"];

/// A short typed password after its name: a [`pass_value`] with a digit and a capital or symbol
/// (`Pp4q`, `Gw4k`, `Cm4z!`). Not a protocol or algorithm name (`Pass IPv6`, `psk IKEv2`), a
/// number (`key No.4`), or the first end of a link (`PW Pe1a to Pe2b`, `pass Sw1a to Sw1b`).
fn short_typed_value(tokens: &[&str], at: usize) -> bool {
    let Some(token) = tokens.get(at) else {
        return false;
    };
    let w = unwrapped(token);
    let lower = w.to_lowercase();
    // A letter after a digit, or a symbol: `Pp4q`, `Cm4!`. A capitalised word ending in digits is a
    // name in a rule or a link (`pass Wan2 failover`, `pass Tcp22 from mgmt`, `PW Core1`).
    let chars: Vec<char> = w.chars().collect();
    let letter_after_digit = chars
        .windows(2)
        .any(|p| matches!(p, [d, l] if d.is_ascii_digit() && l.is_alphabetic()));
    pass_value_at(tokens, at)
        && w.chars().any(|c| c.is_ascii_digit())
        && w.chars().any(|c| c.is_uppercase() || is_symbol(c))
        && (letter_after_digit || w.chars().any(is_symbol))
        && !NOT_A_PASSWORD.contains(&lower.as_str())
        && !names_an_algorithm(&lower)
        && !lower.starts_with("no.")
        && !links_to(tokens, at)
}

/// Whether the word at `at` is the first end of a link: `PW Core1 to Edge2`, `Sw1a <-> Sw1b`.
fn links_to(tokens: &[&str], at: usize) -> bool {
    tokens.get(at + 1).is_some_and(|n| {
        matches!(
            n.to_lowercase().as_str(),
            "to" | "->" | "<->" | "<-" | "and"
        )
    })
}

/// A cipher or hash with its mode or size run on (`AES256CBC`, `AES256GCM16`, `sha256`, `group14`).
/// Only the name, a size and a mode: `Sha2Pass` is a password.
fn names_an_algorithm(lower: &str) -> bool {
    [
        "aes", "sha", "des", "3des", "md5", "chacha", "hmac", "group", "dh", "ecp", "modp",
    ]
    .iter()
    .filter_map(|a| lower.strip_prefix(a))
    .any(|rest| {
        let mut rest = rest.to_owned();
        for mode in ["cbc", "gcm", "ctr", "cfb", "poly", "hmac"] {
            rest = rest.replace(mode, "");
        }
        rest.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | ')' | ','))
    })
}

/// Protocol and algorithm names shaped like a short password, which follow `pass`, `psk` and `key`
/// in rule descriptions and notes (`Pass IPv6 ICMP`, `IPsec psk IKEv2 to HQ`).
const NOT_A_PASSWORD: [&str; 26] = [
    "ipv4", "ipv6", "icmp6", "icmpv6", "inet6", "dhcpv6", "ospfv2", "ospfv3", "ripv2", "snmpv2",
    "snmpv2c", "snmpv3", "ikev1", "ikev2", "l2tp", "l2tpv3", "wpa2", "wpa3", "md5", "sha1",
    "sha256", "sha384", "sha512", "aes128", "aes256", "6to4",
];

/// A word an SNMPv3 user line puts its password after, in CLIs where the word itself says so.
/// TP-Link Omada switches: `snmp-server user NAME local GROUP smode v3 slev authPriv cmode SHA cpwd
/// PASS emode DES epwd PASS`, each password 1 to 16 characters, TP-Link's own example `cpwd 11111`
/// (T2600G Series CLI Reference Guide, `snmp-server user`, manualowl.com p. 508-509, read
/// 2026-12-12). UniFi and EdgeSwitch: `snmp-server user NAME GROUP auth-md5|auth-sha PASS
/// [priv-des PASS]`, or `auth-sha-key`/`priv-des-key` with a generated key, the password 1 to 32
/// characters (EdgeSwitch CLI Reference Guide, help.uisp.com article 22591720570135, read
/// 2026-12-12). Later algorithm names (`auth-sha256`, `priv-aes128`) are read the same way, as
/// `crate::blockcfg` reads them.
fn snmp_key_word(word: &str) -> bool {
    let w = word.trim_end_matches([':', ',']);
    if matches!(w, "cpwd" | "epwd") {
        return true;
    }
    let w = w.strip_suffix("-key").unwrap_or(w);
    let algorithm = |rest: &str, names: &[&str]| {
        names.iter().any(|n| {
            rest.strip_prefix(n)
                .is_some_and(|tail| tail.chars().all(|c| c.is_ascii_digit()))
        })
    };
    w.strip_prefix("auth-")
        .is_some_and(|r| algorithm(r, &["md5", "sha"]))
        || w.strip_prefix("priv-")
            .is_some_and(|r| algorithm(r, &["des", "3des", "aes"]))
}

/// The `SECRET_WORD_LIST` adjacency rule, over a whole hand-typed value
/// rather than one pre-split token.
///
/// `key_names_a_secret`'s own caller (`gate_unshaped`) reads one WHITESPACE
/// TOKEN at a time — right for Junos and NetworkManager-style
/// `key=value`/`key:value` with no space around the separator. A person
/// typing a description writes `"psk: hunter2"`, with a space after the
/// colon, so the key and its value are two different tokens and neither
/// alone carries both halves. This walks the text's own `=`/`:` positions
/// instead of a pre-split token boundary, takes the word immediately before
/// the separator and the text immediately after it, and asks the existing
/// rule the same question `key_names_a_secret` already asks.
///
/// Deliberately NOT `raw_walk`'s bare-adjacency rule — a secret word found
/// among the two preceding TOKENS with no separator required. That rule is
/// right for the ingest gate, where `14` §9.7 fixes the direction of error
/// as destruction and an over-triggered line costs a residue entry, not a
/// sentence a person wrote. Run over free prose it flags `"replaced the KEY
/// switch"` — `switch` sits one token after `key` — which is exactly the
/// false positive this record's own unit tests pin against. The delimiter
/// is what tells a credential's `name: value` apart from a sentence that
/// merely mentions the name.
fn adjacent_secret_word(text: &str) -> bool {
    for (idx, ch) in text.char_indices() {
        if ch != '=' && ch != ':' {
            continue;
        }
        // A name worth matching is short; looking back further made a long line without
        // spaces cost the square of its length (a 25 MiB upload held a thread for hours).
        let mut from = idx.saturating_sub(64);
        while !text.is_char_boundary(from) {
            from += 1;
        }
        let before = text[from..idx].trim_end();
        // The name is the word right before this separator, back to a space or the separator
        // before it: in a run of `"token":` the name is `"token"`, never the run, so a long
        // line of separators with no spaces costs each byte once (#519: `"token":` 20,000 times
        // took 0.9 s unoptimised, reading 64 bytes of run at each `:`). Separators right before
        // this one are part of it (`pass=:calvin` reads `pass`). Every part the longer reading
        // saw is still read, at the separator after it; a code path's middle part is now read
        // as a name too (`crate::keys::X` reads `keys`), which can only refuse more.
        let named = before.trim_end_matches(['=', ':']);
        let word = named
            .rsplit(|c: char| c.is_whitespace() || c == '=' || c == ':')
            .next()
            .unwrap_or("");
        let after = text[idx + ch.len_utf8()..].trim_start();
        // No name a rule below reads is shorter than two letters (`pw`), so a one-letter word
        // stops here: a line of `a::` reaches this at every separator (#524's third round).
        if word.len() < 2 || after.is_empty() {
            continue;
        }
        if key_names_a_secret(word) {
            return true;
        }
        let Some(typed) = typed_secret_word(word) else {
            continue;
        };
        // The value's first word, read no further than a password runs, so a long line with many
        // `=` costs its length and not its square.
        let mut end = after.len().min(256);
        while !after.is_char_boundary(end) {
            end -= 1;
        }
        let value = after[..end].split_whitespace().next().unwrap_or("");
        // `Pin::At` and `credentials::seal` are paths in code, not a label and its value.
        if text[..idx].ends_with(':') || after.starts_with(':') || value.contains("::") {
            continue;
        }
        let pair = unwrapped(value)
            .split_once(['/', ':'])
            .is_some_and(|(user, pass)| !user.is_empty() && !pass.is_empty());
        let hit = match typed {
            Typed::Strong => true,
            Typed::Pass => labelled_value(value),
            Typed::Label => {
                labelled_value(value)
                    && (password_shaped(value) || pair || unwrapped(value).chars().count() >= 6)
            }
            Typed::Pin => pin_shaped(value),
            Typed::Wifi => wifi_key(value),
        };
        if hit {
            return true;
        }
    }
    false
}

fn raw_walk(texts: &[String], at: usize, statement: &Statement) -> bool {
    texts
        .iter()
        .take(at)
        .rev()
        .take(2)
        .any(|t| dict::is_secret_word(t))
        || sa_key(texts, at)
        || netbird_key(texts, at)
        // The statements [`Statement`] knows, within the same two words: an SNMP host's
        // community (`snmp-server host ADDR COMMUNITY`), SNMPv3 `auth`/`priv`, the VRRP, HSRP
        // and GLBP keys. The block-config readers and the server's check already read them; a
        // device line inside a paste read as another platform, or in a note, is read the same.
        || (1..=2).any(|back| at.checked_sub(back).is_some_and(|k| statement.names_a_secret(k)))
}

/// [`Statement`] over one line's words, built once per line so [`raw_walk`] stays linear. Read
/// loosely, as the block-config reader reads it: a device's line, not prose.
fn statement_of(texts: &[String]) -> Statement {
    let lower: Vec<String> = texts.iter().map(|t| t.to_lowercase()).collect();
    let words: Vec<&str> = lower.iter().map(String::as_str).collect();
    Statement::new(&words, true)
}

/// The algorithm words `ip xfrm` writes a key two words after, by iproute2's own names for them
/// (`algo_types` in `ip/ipxfrm.c`; `comp` has none and is not here). One list: the `ip` reader
/// (`iproute.rs`) and [`sa_key`] both read it.
pub(crate) const SA_KEY_WORDS: [&str; 4] = ["enc", "auth", "auth-trunc", "aead"];

/// An IPsec SA's key, wherever the paste was read as and with or without its `src … dst …`
/// header: whatever stands two words after one of [`SA_KEY_WORDS`] (`enc cbc(aes) KEY`,
/// `auth-trunc hmac(sha256) KEY 128`, `aead rfc4106(gcm(aes)) KEY 128`). Every length and shape
/// counts, because every one is a key a host takes (all read 2026-12-12):
///
/// - iproute2's `xfrm_algo_parse` (`ip/xfrm_state.c`, main) takes `0x` and any number of hex
///   digits, an odd count padded, and otherwise copies the word itself as the key;
/// - the kernel's netlink path (`verify_one_alg`, `net/xfrm/xfrm_user.c`, torvalds/linux master)
///   checks only that the attribute is as long as the key it declares;
/// - the algorithms then take keys far shorter than any shape detector reads: Blowfish from 4
///   bytes (`BF_MIN_KEY_SIZE`, `include/crypto/blowfish.h`), HMAC from 1 (`hmac_setkey`,
///   `crypto/hmac.c`, which refuses short keys only under FIPS).
///
/// The type words are not secret words, so nothing else here catches the key. The cost is the
/// word two after `auth` in a line that is not an SA, which on every platform shipped is a
/// credential too (`snmp-server user U G v3 auth sha PASS`).
fn sa_key(texts: &[String], at: usize) -> bool {
    at.checked_sub(2)
        .and_then(|k| texts.get(k))
        .is_some_and(|k| SA_KEY_WORDS.iter().any(|w| k.eq_ignore_ascii_case(w)))
}

/// Whether `word` is one of [`SECRET_WORD_LIST`]'s words, read the way [`raw_walk`] reads a
/// token (`dict::is_secret_word`). Public so a caller that must thin a line before handing it
/// to [`looks_like_credential_bare`] can keep the secret words in it without a second list.
pub fn names_a_secret(word: &str) -> bool {
    dict::is_secret_word(word)
}

/// [`raw_walk`]'s own rule -- a [`SECRET_WORD_LIST`] word within the two
/// whitespace tokens immediately before a value, with no `:`/`=` required --
/// over a plain `&str` rather than `gate_unshaped`'s pre-collected
/// `Vec<String>`. Not a second detector: same predicate
/// (`dict::is_secret_word`), same two-token lookback, restated only because
/// the caller below has no lexed token list to hand it.
///
/// [`looks_like_credential`] deliberately will not do this (its own doc, and
/// `looks_like_credential_needs_the_delimiter_not_bare_adjacency` below) for
/// its *existing* caller, which marks free-typed fields where a sentence
/// like "replaced the KEY switch" must read clean. This function is for a
/// second, narrower caller: a re-check over `Capture.text`/`Note.text`,
/// which the schema promises hold pasted device output, not hand-typed
/// prose. Real devices overwhelmingly write `keyword <secret>` with a bare
/// space and no delimiter -- `snmp-server community s3cr3tR0 RO`, `enable
/// secret cisco123`, `crypto isakmp key Sh4redS3cret address 10.0.0.1`.
/// `looks_like_credential` reads such a line only when the value is
/// [`strong_shaped`] ([`secret_word_then_password`]); this reads any value.
///
/// **Still a hint over unstructured text, not the bound-statement path.** Since
/// 2026-12-12 (PR #441's attack round, then two rounds against this change) it
/// also reads what a person types and what devices write with no secret word:
/// the typed words in [`typed_secret_word`] (`pw Winter2026!`, `pass: calvin`,
/// `PIN 4821`), a user name beside a password ([`login_pair`]), a password-shaped
/// word with a secret word after it (`Winter2026! is the password`), and the
/// statements [`Statement`] knows (HSRP, VRRP and GLBP text keys, SNMPv3
/// `auth`/`priv`, an SNMP host's community, keepalived's `auth_pass`). Hidden
/// characters are read every way they could be meant ([`on_every_reading`]).
/// A keyword none of these carry is still not caught here, and nor are
/// look-alike letters from other scripts (`pаssword` with a Cyrillic `а`): this
/// closes named forms, not the class.
pub fn looks_like_credential_bare(text: &str) -> bool {
    on_every_reading(text, bare)
        || decoded_reading(text).is_some_and(|d| on_every_reading(&d, bare))
}

/// [`looks_like_credential_bare`] over one reading of the text (see [`on_every_reading`]).
/// Linear in the text's length: every rule reads facts [`Statement::new`] gathered once.
fn bare(text: &str) -> bool {
    if hint(text) {
        return true;
    }
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let lower: Vec<String> = tokens.iter().map(|t| t.to_lowercase()).collect();
    let words: Vec<&str> = lower.iter().map(String::as_str).collect();
    let statement = Statement::new(&words, false);
    let tool = Tool::of(&words);
    // Every keyword rule asks the same question: is anything written after it? A keyword that
    // ends the text names a credential and carries none.
    let last = tokens.len().saturating_sub(1);
    // A password with a word naming it within three words after it: `Winter2026! is the password`.
    // Eight characters or more and starting with a letter, because prose names keys after an
    // algorithm (`Ed25519 verifying key`) and code puts a name after an index (`by_key[0]`).
    let mut shaped_at: Option<usize> = None;
    let mut named_after = false;
    for (at, token) in tokens.iter().enumerate() {
        let next = tokens.get(at + 1).copied();
        let wrapped_secret = dict::is_secret_word(unwrapped(token));
        // A secret word inside punctuation (`(password`, `**Password**`, `password,`) counts when a
        // password follows it, not before any word: `the key, and` is a sentence.
        let secret = (dict::is_secret_word(token) && !pfs_group(&words, at))
            || (wrapped_secret && next.is_some_and(|v| strong_shaped(v) || is_factory_password(v)));
        let typed = typed_secret_word(token);
        // `pw` and `pass` name it only as the last word (`Winter2026! (console pw)`); before that
        // they are as likely a pseudowire or a test result (`… link test pass`).
        let names = secret
            || wrapped_secret
            || matches!(typed, Some(Typed::Strong))
            || (matches!(typed, Some(Typed::Pass)) && at == last);
        named_after |= names && shaped_at.is_some_and(|s| at - s <= 3);
        let w = unwrapped(token);
        if strong_shaped(w)
            && w.chars().count() >= 8
            && w.chars().next().is_some_and(char::is_alphabetic)
        {
            shaped_at = Some(at);
        }
        if run_together(w) {
            return true;
        }
        // An IPsec SA's key ([`sa_key`]), narrowed for text that may be prose: `ip xfrm state`
        // prints the kernel's algorithm name, and every keyed one carries brackets (`cbc(aes)`,
        // `hmac(sha256)`; the `.name`s in `net/xfrm/xfrm_algo.c`, torvalds/linux master, read
        // 2026-12-12), so `auth via LDAP` reads clean. A short name typed on a command line
        // (`enc aes KEY`) is the gate's to destroy, which reads any.
        let back = |n: usize| at.checked_sub(n).and_then(|i| words.get(i)).copied();
        if back(2).is_some_and(|k| SA_KEY_WORDS.contains(&k))
            && back(1).is_some_and(|alg| alg.contains('('))
        {
            return true;
        }
        if at >= last {
            continue;
        }
        let typed_hit = match typed {
            Some(Typed::Strong) => true,
            Some(Typed::Pass | Typed::Label) => {
                pass_value_at(&tokens, at + 1) && !links_to(&tokens, at + 1)
            }
            Some(Typed::Pin) => next.is_some_and(pin_shaped),
            Some(Typed::Wifi) | None => false,
        };
        if secret
            || typed_hit
            || statement.names_a_secret(at)
            || tool.flag_names_a_secret(token, next)
        {
            return true;
        }
    }
    // `Winter2026! (console pw)`: the name comes last, so no rule above saw a word after it.
    named_after || login_pair(&tokens, &words)
}

/// Junos's `perfect-forward-secrecy keys groupN`: the word after `keys` names a Diffie-Hellman
/// group, not a key ("perfect-forward-secrecy (Security)", juniper.net, Junos 13.1 reference,
/// syntax `perfect-forward-secrecy { keys (group1 | group2); }`, read 2026-12-12; later releases add
/// higher group numbers). Only `group` and one or two digits, and only right after that statement.
fn pfs_group(words: &[&str], at: usize) -> bool {
    let word = |i: usize| words.get(i).copied().unwrap_or("");
    let statement = at
        .checked_sub(1)
        .map(word)
        .is_some_and(|p| p == "perfect-forward-secrecy")
        || (at.checked_sub(1).map(word) == Some("{")
            && at.checked_sub(2).map(word) == Some("perfect-forward-secrecy"));
    let group = word(at + 1).trim_end_matches(';');
    word(at) == "keys"
        && statement
        && group
            .strip_prefix("group")
            .is_some_and(|n| (1..=2).contains(&n.len()) && n.chars().all(|c| c.is_ascii_digit()))
}

/// Command-line tools that take a password or community as a flag's value, as an order-type step or
/// a note copies them: `sshpass -p PASS`, `racadm -u root -p PASS`, `ipmitool -U root -P PASS`
/// (capital `-P`: lower-case `-p` is its port), `snmpwalk -v2c -c COMMUNITY`, `curl -u USER:PASS`.
/// The forms came from this change's attack round; the tools' manual pages were not re-read, and
/// reading a flag's value as a credential costs at most that word.
#[derive(Default)]
struct Tool {
    sshpass: bool,
    racadm: bool,
    ipmitool: bool,
    snmp: bool,
    curl: bool,
}

impl Tool {
    fn of(words: &[&str]) -> Self {
        let mut tool = Self::default();
        for w in words {
            let name = w.rsplit('/').next().unwrap_or(w);
            match name {
                "sshpass" => tool.sshpass = true,
                "racadm" => tool.racadm = true,
                "ipmitool" => tool.ipmitool = true,
                "curl" | "wget" => tool.curl = true,
                n if n.starts_with("snmp") && !n.starts_with("snmp-") => tool.snmp = true,
                _ => {}
            }
        }
        tool
    }

    /// Whether `flag` (as written, case kept) is followed by a credential.
    fn flag_names_a_secret(&self, flag: &str, value: Option<&str>) -> bool {
        match flag {
            "-p" => self.sshpass || self.racadm,
            "-P" => self.ipmitool,
            "-c" => self.snmp,
            "-u" | "--user" => {
                self.curl
                    && value
                        .and_then(|v| unwrapped(v).split_once(':'))
                        .is_some_and(|(u, p)| !u.is_empty() && !p.is_empty())
            }
            _ => false,
        }
    }
}

/// A secret's name run into its value with nothing between that a person sees: `passwordSummer2024!`,
/// which a joiner or soft hyphen typed between them leaves behind ([`on_every_reading`] takes those
/// out). The value must start a new word (a capital, a digit or a symbol) and be [`strong_shaped`].
fn run_together(word: &str) -> bool {
    let lower = word.to_lowercase();
    ["password", "passwd", "secret", "pass", "pwd", "pw"]
        .iter()
        .any(|name| {
            lower.starts_with(name)
                && word.get(name.len()..).is_some_and(|rest| {
                    rest.chars().count() >= 8
                        && rest.chars().next().is_some_and(|c| !c.is_lowercase())
                        && strong_shaped(rest)
                })
        })
}

/// Characters that are invisible or change how text displays: controls, zero-width and
/// bidi-override characters, blank-looking letters, private-use code points. Fathom refuses them in
/// names it shows (`fathom_server::field_defs`), and the credential checks read text through them.
/// U+2800 (braille blank), U+17B4–U+17B5 (Khmer inherent vowels), U+180B–U+180F (Mongolian
/// variation selectors), U+1BCA0–U+1BCA3 (shorthand format controls), U+FFF0–U+FFF8 (unassigned
/// specials), U+13430–U+1343F (Egyptian hieroglyph format controls) and U+1D159 (a musical null
/// notehead) were added 2026-12-12: each draws nothing, or nothing a reader can tell apart, and is not
/// whitespace, so one inside `password⠀Summer2024!` hid the value from the credential checks.
pub fn is_unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{0600}'..='\u{0605}'
            | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
            | '\u{2800}' | '\u{3164}' | '\u{E000}'..='\u{F8FF}' | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFB}' | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D159}' | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E0FFF}' | '\u{F0000}'..='\u{10FFFF}')
}

/// An [`is_unsafe_char`] that is not whitespace. Tabs and line breaks already split words, so they
/// are read as written.
fn is_hidden(c: char) -> bool {
    is_unsafe_char(c) && !c.is_whitespace()
}

/// The most hidden characters [`on_every_reading`] tries every combination of: 2^4 readings.
const MAX_HIDDEN: usize = 4;

/// `check` over every way the text could be meant. A hidden character ([`is_hidden`]) either joins
/// what is on both sides of it or separates them, and a person cannot see which, so with up to
/// [`MAX_HIDDEN`] of them every combination is read; with more, the text is read as a credential
/// (a label does not need five invisible characters, and a false answer here only withholds or
/// refuses it). A zero-width joiner right after a symbol is part of an emoji (`👨‍💻`) and is simply
/// taken out, and so are the characters that only ever join or mark (see the loop below). Fullwidth forms (`ｐｗ：Ｗｉｎｔｅｒ`) are read as the
/// ASCII they show.
///
/// Found in PR #441's attack round, then this change's own: a zero-width space joined `password`
/// to its value in one token no rule matched, one inside a 32-digit hex key split it into halves
/// too short for [`long_hex`], and two (`pass\u{200B}word\u{200B}Summer2024!`) defeated a reading
/// that took them all out or made them all spaces.
fn on_every_reading(text: &str, check: fn(&str) -> bool) -> bool {
    let plain = !text
        .chars()
        .any(|c| is_hidden(c) || ('\u{FF01}'..='\u{FF5E}').contains(&c));
    if plain {
        return check(text);
    }
    let mut chars: Vec<char> = Vec::with_capacity(text.len());
    for c in text.chars() {
        let emoji_part = c == '\u{200D}'
            && chars
                .last()
                .is_some_and(|p: &char| !p.is_ascii() && !p.is_alphanumeric());
        // Characters that only ever join or mark: a soft hyphen from a word processor, Persian's
        // zero-width non-joiner (`طبقه‌ی`), direction marks, and variation selectors (`1️⃣`, `✔️`).
        // Taken out, never read as a space and never counted, so ordinary text with many of them
        // is not read as hiding something. A name run into its value that one leaves behind is
        // [`run_together`]'s.
        let typographic = matches!(
            c,
            '\u{00AD}' | '\u{061C}' | '\u{200C}' | '\u{200E}' | '\u{200F}' | '\u{FE00}'
                ..='\u{FE0F}'
        );
        if emoji_part || typographic {
            continue;
        }
        let c = if ('\u{FF01}'..='\u{FF5E}').contains(&c) {
            char::from_u32(c as u32 - 0xFEE0).unwrap_or(c)
        } else {
            c
        };
        chars.push(c);
    }
    let hidden: Vec<usize> = (0..chars.len())
        .filter(|&i| chars.get(i).is_some_and(|c| is_hidden(*c)))
        .collect();
    if hidden.len() > MAX_HIDDEN {
        return true;
    }
    (0u32..(1 << hidden.len())).any(|as_space| {
        let reading: String = chars
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match hidden.iter().position(|h| *h == i) {
                Some(n) if as_space & (1 << n) != 0 => Some(' '),
                Some(_) => None,
                None => Some(*c),
            })
            .collect();
        check(&reading)
    })
}

/// How a word a person types for a password names one.
#[derive(Clone, Copy)]
enum Typed {
    /// Means a password and nothing else: anything after it is read as one.
    Strong,
    /// `pass`, `pw`, `p/w`, `pwd`: each is also something else (`pass through panel 3`, `PASS
    /// Cat6A` on a cable tester, a pseudowire `PW 100 to PE2`, the shell's `pwd`). A credential when
    /// the next word is a [`pass_value`], or after a `:`/`=` when the value is [`labelled_value`].
    /// (`mdp`, French for password, is left out: in a label it is a main distribution panel.)
    Pass,
    /// A plural or a heading word (`passwords`, `credentials`, `passcode`, `u/p`): as
    /// [`Typed::Pass`], and after a `:`/`=` a user/password pair counts too (`creds: root/calvin`).
    Label,
    /// `pin`, `pins`, also a connector's pins (`pins: 1/2 TX`, `pins 1236`): only four to eight
    /// digits after it that are not a pinout ([`pin_shaped`]).
    Pin,
    /// `wifi`, `wlan`, `wi-fi`: a network's name as often as its key, so only after a `:`/`=`
    /// (`wifi:Wq3zKEY`, found in an OPNsense `descr` on 2026-12-12) and only a [`pass_value`] that
    /// is not a band (`wifi: Office5G`, `wlan: 2.4GHz`). Never read with no delimiter: `wifi Guest4k`
    /// is as likely the network.
    Wifi,
}

/// The word, without the punctuation a person types around it (`(pw:`, `PASS=`), as a [`Typed`].
/// None of these is in [`SECRET_WORD_LIST`]: that list also drives the dictionary gate, where
/// `pass` is a pf rule's action. Found in PR #441's attack round: `pw Winter2026!` and `pass:
/// Winter2026!` read clean, and the list matches whole words, so plurals were not secret words.
fn typed_secret_word(token: &str) -> Option<Typed> {
    // `$PWD` and `${pw}` are a shell's variables, not a label.
    if token
        .trim_start_matches(['"', '\'', '(', '`'])
        .starts_with('$')
    {
        return None;
    }
    let word = token
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '/')
        .to_lowercase();
    match word.as_str() {
        // The same word in the languages a typed note is most likely to use besides English.
        "pswd" | "psw" | "pword" | "passwort" | "kennwort" | "contraseña" | "contrasena"
        | "senha" | "wachtwoord" | "psksecret" => Some(Typed::Strong),
        // `pwd` is also the shell's print-working-directory (`cd /srv && pwd`).
        "pass" | "pw" | "pws" | "p/w" | "pwd" | "pwds" => Some(Typed::Pass),
        "passwords" | "passcode" | "passcodes" | "secrets" | "creds" | "credentials" | "u/p"
        | "user/pass" | "user/pw" | "user/password" | "username/password" | "login/pass"
        | "login/password" => Some(Typed::Label),
        "pin" | "pins" => Some(Typed::Pin),
        "wifi" | "wlan" | "wi-fi" => Some(Typed::Wifi),
        // `auth-pwd`, `admin_pwd`, `wifi.pwd`: a name ending in `pwd` is a password's name.
        w if w.rsplit(['-', '_', '.']).next() == Some("pwd") => Some(Typed::Strong),
        _ => None,
    }
}

/// The word without the marks prose wraps around it (`**Make`, `(see`, `"fail",`). A password's
/// own last character often is one (`Winter2026!`), so `!`, `?`, `#` and `$` stay.
fn unwrapped(word: &str) -> &str {
    word.trim_end_matches("-->")
        .trim_end_matches("--")
        .trim_start_matches(['(', '[', '{', '"', '\'', '*', '`', '<'])
        .trim_end_matches([')', ']', '}', '"', '\'', '*', '`', '>', ',', ';', ':', '.'])
}

/// A symbol that is not one words are joined with (`entry-driven`, `single_row`, `phase's`, `e.g.`,
/// `and/or`).
fn is_symbol(c: char) -> bool {
    !c.is_alphanumeric()
        && !c.is_whitespace()
        && !matches!(c, '-' | '_' | '\'' | '\u{2019}' | '.' | '/')
}

/// A word that reads as a password rather than an English word: four or more characters, with a
/// letter and a digit or a [`is_symbol`]. The test beside a word that names a login (`admin/…`,
/// `creds: …`), so it may be short: HSRP's and VRRP's text strings run to eight characters (Cisco
/// IOS First Hop Redundancy Protocols Command Reference, `standby authentication`, `vrrp
/// authentication`, read 2026-12-12).
fn password_shaped(word: &str) -> bool {
    let w = unwrapped(word);
    w.chars().count() >= 4
        && w.chars().any(char::is_alphabetic)
        && w.chars().any(|c| c.is_numeric() || is_symbol(c))
}

/// A word that reads as a password even beside a word that is often something else (`pass`,
/// `pw`): six or more characters, starting with a letter or symbol, with a lower-case letter, a
/// digit, and an upper-case letter or symbol. Six is Junos's default minimum, and a Junos password
/// needs "at least one change of case or character class" ("Plain-Text Password Requirements",
/// juniper.net, read 2026-12-12). Narrower than what devices take, on purpose: `PASS Cat6A` on a
/// cable tester, `PW 100` for a pseudowire, `VLAN10`, `10GbE` and `0.42dB` all follow those words
/// in real labels. A password outside this shape is still read after a word that always names
/// one (`pwd`, `password`) or after a `:`/`=` (`pass: calvin`).
fn strong_shaped(word: &str) -> bool {
    let w = unwrapped(word);
    w.chars().count() >= 6
        && w.chars().next().is_some_and(|c| !c.is_numeric())
        && w.chars().any(char::is_lowercase)
        && w.chars().any(char::is_numeric)
        && w.chars().any(|c| c.is_uppercase() || is_symbol(c))
        && !names_a_place(w)
}

/// A port, VLAN, room or rack name: a word Fathom's labels are full of, shaped like a password by
/// [`strong_shaped`]'s letter-and-digit test. Letters then a digit, where the letters are one of
/// [`PLACE_PREFIXES`] (`Vlan100`, `Gi1`, `Rack12`, `Cat6a-UTP`) or a slash follows the digit
/// (`Ethernet1/49`).
fn names_a_place(word: &str) -> bool {
    let w = word.to_lowercase();
    let head: String = w.chars().take_while(|c| c.is_alphabetic()).collect();
    let rest = w.get(head.len()..).unwrap_or("");
    rest.chars().next().is_some_and(|c| c.is_ascii_digit())
        && (PLACE_PREFIXES.contains(&head.as_str()) || rest.contains('/'))
}

/// Two letters, one digit, then lower-case letters or symbols (`Pp4q`, `Pp4!`, `Te1a`): a short
/// password as often as a patch panel or port. Read as a password only as the last word of the
/// text (`WAN pppoe pw Pp4q`, `old root pw Cm4z -->`), where a label rarely ends; before more words
/// it stays a place (`PASS Pp4a link test`, `key Sw1a cabinet`).
fn lettered_tail(word: &str) -> bool {
    let w = unwrapped(word);
    let head = w.chars().take_while(|c| c.is_alphabetic()).count();
    let rest = w.get(head..).unwrap_or("");
    let tail = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    head <= 2
        && rest.len() - tail.len() == 1
        && !tail.is_empty()
        && tail.chars().all(|c| c.is_ascii_lowercase() || is_symbol(c))
}

/// Whether the word at `at` ends the text, or only an XML comment's close follows it.
fn ends_text(tokens: &[&str], at: usize) -> bool {
    tokens
        .get(at + 1..)
        .is_some_and(|rest| rest.iter().all(|t| *t == "-->" || *t == "--"))
}

/// [`pass_value`] for the word at `at`, reading a [`lettered_tail`] word at the end of the text as
/// a password rather than a place.
fn pass_value_at(tokens: &[&str], at: usize) -> bool {
    let Some(token) = tokens.get(at) else {
        return false;
    };
    if lettered_tail(token) && ends_text(tokens, at) {
        return pass_value_shape(unwrapped(token));
    }
    pass_value(token)
}

/// The value after `wifi:` or `wlan:` read as the network's key, not its name, band or interface.
/// WPA-Personal takes a passphrase of 8 to 63 characters (IEEE Std 802.11-2016 J.4.1, "between 8
/// and 63 ASCII-encoded characters", as quoted in Fuchsia's `wlan_rsn` `psk.rs`, docs.fuchsia.dev,
/// read 2026-12-12), so eight or more letters with a digit count unless they read as an interface,
/// band or device name (`ath0_wlan0`, `igb2.30`, `80MHz`, `Aironet2802`). Shorter is still what
/// people type (`wifi:Wq3zKEY`, found 2026-12-12), and
/// counts when the digit sits between letters and it has both cases (`Wq3zKEY`), which a network or
/// access point name rarely does (`Guest2`, `mesh1`, `U6-Pro`, `ap-lobby-01`).
fn wifi_key(value: &str) -> bool {
    let w = unwrapped(value);
    let lower = w.to_lowercase();
    if !labelled_value(value)
        || !pass_value(w)
        || names_a_place(w)
        || lower.ends_with("hz")
        || lower.ends_with("dbm")
        || lower.starts_with("802.11")
        || w.contains(['_', '.', '-', '+'])
    {
        return false;
    }
    let chars: Vec<char> = w.chars().collect();
    let inner_digit = chars.windows(3).any(
        |t| matches!(t, [a, d, b] if a.is_alphabetic() && d.is_ascii_digit() && b.is_alphabetic()),
    );
    let both_cases =
        chars.iter().any(|c| c.is_uppercase()) && chars.iter().any(|c| c.is_lowercase());
    let band = ["2g", "5g", "6g", "6e"].iter().any(|b| lower.ends_with(b));
    // A name with a number on the end (`Building2`, `Aironet2802`, `backhaul5`) is a network or an
    // access point; a key has a letter after a digit or a symbol.
    let letter_after_digit = chars
        .windows(2)
        .any(|p| matches!(p, [d, l] if d.is_ascii_digit() && l.is_alphabetic()));
    let keyed = letter_after_digit || chars.iter().any(|c| is_symbol(*c));
    !band
        && keyed
        && chars.iter().any(|c| c.is_lowercase())
        && (chars.len() >= 8 || (inner_digit && both_cases))
}

/// See [`names_a_place`].
const PLACE_PREFIXES: [&str; 52] = [
    "vlan",
    "vl",
    "gi",
    "gig",
    "gigabitethernet",
    "te",
    "tengigabitethernet",
    "fa",
    "fastethernet",
    "eth",
    "ethernet",
    "et",
    "xe",
    "ge",
    "po",
    "port",
    "ports",
    "portchannel",
    "lo",
    "loopback",
    "mgmt",
    "tu",
    "tunnel",
    "irb",
    "ae",
    "hu",
    "twe",
    "fo",
    "sfp",
    "qsfp",
    "room",
    "rm",
    "rack",
    "idf",
    "mdf",
    "floor",
    "fl",
    "row",
    "pe",
    "ce",
    "sw",
    "cat",
    "cab",
    "panel",
    "pp",
    "slot",
    "bay",
    "psu",
    "ups",
    "pdu",
    "ap",
    "esxi",
];

/// What follows `pass`, `pw` or a heading word with no `:`/`=` before it, read as a password: a
/// [`strong_shaped`] word, a factory password (`console pw cisco`), a word of letters with a digit or
/// symbol that starts with a letter and has a lower-case one (`pw hunter22`), or eight or more
/// capitals and digits (`iLO pw ABCD1234`, HPE's factory shape). Never a port or place name
/// ([`names_a_place`]): `PW Vlan100 to PE2`, `trunk pass Vlan10`.
fn pass_value(word: &str) -> bool {
    let w = unwrapped(word);
    !names_a_place(w) && pass_value_shape(w)
}

/// [`pass_value`]'s shapes, without its place test.
fn pass_value_shape(w: &str) -> bool {
    let lettered = w.chars().next().is_some_and(char::is_alphabetic)
        && w.chars().any(char::is_lowercase)
        && password_shaped(w);
    let capitals = w.chars().count() >= 8
        && w.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && w.chars().any(|c| c.is_ascii_digit())
        && w.chars().any(|c| c.is_ascii_uppercase());
    strong_shaped(w) || is_factory_password(w) || lettered || capitals
}

/// A SIM or door PIN: four to eight digits. Pinouts (`pin 4`, `pins 1/2`) carry one digit.
fn pin_shaped(word: &str) -> bool {
    let w = unwrapped(word);
    let digits: Vec<u32> = w.chars().filter_map(|c| c.to_digit(10)).collect();
    // `pins 1236`, `pins 4578`: RJ45 pin numbers, one to eight, each above the one before.
    let pinout = digits.iter().all(|d| (1..=8).contains(d))
        && digits.windows(2).all(|p| matches!(p, [a, b] if a < b));
    (4..=8).contains(&w.chars().count()) && digits.len() == w.chars().count() && !pinout
}

/// The value after `pass:` or `pw=`: four or more characters, unless it reads as a test result
/// (`Pass: 12`, `PASS: 100%`, `pass: 4/4`, `Pass: yes`). Digits alone count from six, which a
/// Wi-Fi key or a PIN-style password reaches and a count rarely does.
fn labelled_value(value: &str) -> bool {
    let v = unwrapped(value);
    let lower = v.to_lowercase();
    let measure = v
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '%' | '/' | '.' | ',' | '-'));
    let digits = v.chars().all(|c| c.is_ascii_digit());
    // `PW: PE1-PE2`, `PASS: NEXT`: a value with no lower-case letter is a name or a result, unless
    // it is all capitals and digits (`ABCD1234`).
    let cased = v.chars().any(char::is_lowercase) || pass_value(v);
    v.chars().count() >= 4
        && !PROSE_VALUES.contains(&lower.as_str())
        && (!measure || (digits && v.chars().count() >= 6))
        && (cased || measure)
}

/// Words that follow a password's name in a sentence about it, not as its value: `Pass: yes`,
/// `Credentials: stored in the vault`, `VRRP authentication not configured`.
const PROSE_VALUES: [&str; 44] = [
    "yes",
    "no",
    "none",
    "true",
    "false",
    "n/a",
    "ok",
    "fail",
    "failed",
    "fails",
    "failing",
    "passed",
    "permit",
    "deny",
    "pending",
    "todo",
    "tbd",
    "tbc",
    "same",
    "see",
    "stored",
    "rotated",
    "changed",
    "unchanged",
    "unknown",
    "blank",
    "empty",
    "handed",
    "reset",
    "set",
    "not",
    "is",
    "isn't",
    "was",
    "disabled",
    "enabled",
    "configured",
    "removed",
    "missing",
    "off",
    "on",
    "mismatch",
    "label",
    "unreachable",
];

/// Words a sentence about an SNMPv3 key word puts after it (`use auth-sha and priv-des`, `auth-sha
/// for v3 users`, `auth-sha256 preferred`), read only after those words ([`snmp_key_word`]).
/// Kept apart from [`PROSE_VALUES`], which the first-hop and community rules also read: there they
/// would hide a key a device takes (`standby 1 authentication only`).
const SENTENCE_WORDS: [&str; 20] = [
    "for",
    "and",
    "or",
    "with",
    "to",
    "in",
    "the",
    "of",
    "are",
    "be",
    "uses",
    "must",
    "should",
    "only",
    "also",
    "preferred",
    "everywhere",
    "vs",
    "required",
    "by",
];

/// What a statement's words say about where its credentials are, gathered once so each word's
/// question is answered without reading the line again (a line of a million words once cost the
/// square of that). Shared with [`crate::blockcfg`], which reads the rest of such a line as the
/// credential, so this rule and that reader cannot drift.
///
/// - `authentication simple|encrypt|text|plain KEY`, and `authentication-mode simple plain KEY`:
///   OSPF, RIP and VRRP in FASTPATH-style CLIs, Cisco's `vrrp 1 authentication text KEY` (Cisco IOS
///   First Hop Redundancy Protocols Command Reference, read 2026-12-12), and H3C's `vrrp vrid 1
///   authentication-mode simple plain KEY`, a plaintext key of 1 to 8 characters (H3C High
///   Availability Command Reference, `vrrp vrid authentication-mode`, read 2026-12-12).
/// - `standby|vrrp|glbp|hsrp|nhrp N authentication KEY`: Cisco's first-hop protocols also take the text
///   string with no `text` before it, `standby 1 authentication hsrpPW` (same Cisco reference;
///   GLBP: Cisco IOS IP Application Services Command Reference, `glbp authentication`, both read
///   2026-12-12). `auth` too, because IOS takes any unambiguous abbreviation and a note copies what
///   was typed. Only within three words of the protocol and not before a word that says there is
///   none (`VRRP authentication not configured`), because `authentication` alone starts many lines
///   that carry no key (`aaa authentication login default local`, 802.1X's `authentication
///   port-control auto`).
/// - `users snmpv3 encryption … des|aes KEY`. Read by [`crate::blockcfg`] wherever `encryption`
///   comes first ([`Statement::new`]'s `loose`); over typed text only on an `snmpv3` line, because
///   `IPsec phase 1: encryption aes 256` is a cipher, not a key.
/// - `snmp-server user NAME GROUP v3 auth sha KEY priv aes 128 KEY`, and the `snmpv3 user NAME auth
///   sha KEY priv aes KEY` form of ProCurve-style CLIs: every word from `auth` or `priv` on. A device
///   takes at least eight characters there (Cisco Community, "SNMP v3 and minimum password length",
///   read 2026-12-12). Huawei-style `snmp-agent usm-user … authentication-mode sha KEY
///   privacy-mode aes128 KEY` and net-snmp's `createUser NAME SHA KEY AES KEY` are read the same
///   way; their vendor pages were not read (the forms came from this change's attack round), and
///   reading them costs at most the algorithm name.
/// - `snmp-server host ADDR [vrf NAME] [informs|traps] [version 1|2c] COMMUNITY`: the community
///   string has no keyword before it (Cisco's own example, `snmp-server host myhost.cisco.com
///   informs version 2c public`, Cisco IOS SNMP Support Command Reference, read 2026-12-12). Under
///   `version 3` that word is a user name and is not read as a credential.
/// - `rocommunity`, `rwcommunity` (net-snmp, and pfSense's names the repository's own
///   `corpus/dict/pfsense/secrets.yaml` declares secret) and keepalived's `auth_pass` ("Keepalived
///   configuration synopsis", `authentication { auth_type PASS|AH auth_pass string }`, read
///   2026-12-12).
/// - From this change's second attack round, vendor pages not read, at the cost of at most a word
///   that was not a key: `ip nhrp authentication KEY`, net-snmp's `trap2sink HOST COMMUNITY` and
///   `trapcommunity`, H3C's `params securityname COMMUNITY v2c`, CARP's `vhid 1 pass KEY`, and
///   FortiOS's `set psksecret KEY`.
/// - TP-Link Omada's `cpwd KEY` and `epwd KEY`, and UniFi's `auth-sha KEY priv-des KEY`
///   ([`snmp_key_word`], with their sources). Found by a check on 2026-12-12 in lines copied
///   without their `snmp-server user` head, so the word alone is enough.
///
/// Every list is read once, in [`Statement::new`]: the second attack round found `vrrp … auth`
/// repeated over a line cost the square of its length when each word looked back for its protocol.
pub(crate) struct Statement {
    /// For each word, the nearest word before it that names a protocol with a text key
    /// (`standby`, `vrrp`, `glbp`, `hsrp`, `nhrp`).
    keyed_protocol_before: Vec<Option<usize>>,
    /// First `encryption`, when this statement's `des`/`aes` is followed by a key.
    encryption: Option<usize>,
    /// The first word that opens a Cisco- or ProCurve-style SNMPv3 user (`snmp-server user`,
    /// `snmpv3`), and the first that opens a Huawei-style one (`snmp-agent usm-user`). Kept apart:
    /// one must never switch the other's keywords off.
    snmp_user: Option<usize>,
    usm_user: Option<usize>,
    /// `createUser` is the first word.
    create_user: bool,
    /// The word after which an SNMP host's community string sits.
    community_after: Option<usize>,
    /// The statement names `v1` or `v2c` (H3C's `params securityname COMMUNITY v2c`).
    v1_or_v2c: bool,
    /// `vhid` came before (OpenBSD CARP's `vhid 1 pass KEY`).
    vhid: Option<usize>,
    /// Each word, lower case, without a trailing `:` or `,`.
    words: Vec<String>,
}

impl Statement {
    /// `words` are lower case. `loose` keeps [`crate::blockcfg`]'s reading of `encryption … des|aes`
    /// on any line.
    pub(crate) fn new(words: &[&str], loose: bool) -> Self {
        let words: Vec<String> = words
            .iter()
            .map(|w| w.trim_end_matches([':', ',']).to_owned())
            .collect();
        let at = |i: usize| words.get(i).map_or("", String::as_str);
        let mut keyed_protocol_before = Vec::with_capacity(words.len());
        let mut last = None;
        for (i, w) in words.iter().enumerate() {
            keyed_protocol_before.push(last);
            if matches!(w.as_str(), "standby" | "vrrp" | "glbp" | "hsrp" | "nhrp") {
                last = Some(i);
            }
        }
        let snmpv3 = loose || words.iter().any(|w| w == "snmpv3");
        let encryption = snmpv3
            .then(|| words.iter().position(|w| w == "encryption"))
            .flatten();
        let snmp_user = (0..words.len()).find(|&i| {
            (at(i).ends_with("snmp-server") && at(i + 1) == "user") || at(i) == "snmpv3"
        });
        let usm_user =
            (0..words.len()).find(|&i| at(i).ends_with("snmp-agent") && at(i + 1) == "usm-user");
        let community_after = (0..words.len())
            .find(|&i| at(i).ends_with("snmp-server") && at(i + 1) == "host")
            .and_then(|host| {
                // The address, then the optional words before the community string.
                let mut i = host + 2;
                loop {
                    match at(i + 1) {
                        "vrf" => i += 2,
                        "informs" | "traps" => i += 1,
                        "version" => {
                            return matches!(at(i + 2), "1" | "2c" | "v1" | "v2c" | "2")
                                .then_some(i + 2);
                        }
                        _ => return Some(i),
                    }
                }
            });
        Self {
            keyed_protocol_before,
            encryption,
            snmp_user,
            usm_user,
            create_user: at(0) == "createuser",
            community_after,
            v1_or_v2c: words.iter().any(|w| w == "v1" || w == "v2c"),
            vhid: words.iter().position(|w| w == "vhid"),
            words,
        }
    }

    /// Whether the word at `at` is followed by a credential.
    pub(crate) fn names_a_secret(&self, at: usize) -> bool {
        let word = |i: usize| self.words.get(i).map_or("", String::as_str);
        let w = word(at);
        let prev = at.checked_sub(1).map_or("", word);
        // The rules this reader shared with blockcfg before 2026-12-12: never narrowed, so that
        // reader destroys no less than it did.
        let shared = (matches!(w, "simple" | "encrypt" | "text" | "plain")
            && prev.starts_with("authentication"))
            || (matches!(w, "des" | "aes") && self.encryption.is_some_and(|e| e < at))
            || (self.snmp_user.is_some_and(|o| o < at) && matches!(w, "auth" | "priv"))
            || (self.usm_user.is_some_and(|o| o < at)
                && matches!(w, "authentication-mode" | "privacy-mode"));
        // The rest read a word a person may write in a sentence about the statement, so not
        // before a word that says there is no key (`VRRP authentication not configured`).
        let prose = PROSE_VALUES.contains(&word(at + 1)) || word(at + 1) == "-";
        let keyed = (w == "authentication" || w == "auth" || w.starts_with("authentication-"))
            && self
                .keyed_protocol_before
                .get(at)
                .copied()
                .flatten()
                .is_some_and(|f| at - f <= 3);
        let new = keyed
            || (self.create_user && at >= 2)
            || self.community_after == Some(at)
            || (matches!(prev, "trapsink" | "trap2sink" | "informsink"))
            || (w == "securityname" && self.v1_or_v2c)
            || (w == "pass" && self.vhid.is_some_and(|v| v < at))
            || matches!(
                w,
                "rocommunity"
                    | "rwcommunity"
                    | "rocommunity6"
                    | "rwcommunity6"
                    | "trapcommunity"
                    | "auth_pass"
                    | "auth-pass"
                    | "psksecret"
            );
        // `cpwd` and `epwd` mean nothing else, and TP-Link takes any 1 to 16 characters after
        // them. `auth-sha` and `priv-des` are also written about (`SNMPv3 auth-sha priv-aes128 on
        // all switches`): not before a sentence word or another algorithm (`esp auth-sha1
        // enc-aes128`).
        let next = word(at + 1);
        let snmp = matches!(w, "cpwd" | "epwd")
            || (snmp_key_word(w)
                && !prose
                && !SENTENCE_WORDS.contains(&next)
                && !snmp_key_word(next)
                && !next.starts_with("enc-")
                && !next.starts_with("esp-")
                && !names_an_algorithm(next.trim_start_matches('(')));
        shared || snmp || (new && !prose)
    }
}

/// User names devices ship with, which a person writes beside the password: `root/calvin`, `admin
/// / Winter2026!`. Dell iDRAC ships `root` with the legacy password `calvin` (Dell KB 000133536,
/// read 2026-12-12); Lenovo XClarity Controller `USERID` / `PASSW0RD` (pubs.lenovo.com, "Logging in
/// to the XClarity Controller", read 2026-12-12); Supermicro BMC `ADMIN` / `ADMIN` (Supermicro, "BMC
/// Unique Password Guide", read 2026-12-12).
const LOGIN_NAMES: [&str; 7] = [
    "admin",
    "administrator",
    "root",
    "userid",
    "ubnt",
    "netadmin",
    "sysadmin",
];

/// User names that are also ordinary words (`Cisco/C9300 uplink`, `operator desk`): a pair counts
/// only when the password is the name again, a known default, or password-shaped beside a
/// [`LOGIN_CONTEXT`] word.
const AMBIGUOUS_NAMES: [&str; 4] = ["cisco", "pi", "operator", "manager"];

/// Factory and placeholder passwords that are plain words: Dell's `calvin` and Lenovo's `PASSW0RD`
/// (sources at [`LOGIN_NAMES`]), HSRP's default text string `cisco` (Cisco IOS First Hop Redundancy
/// Protocols Command Reference, read 2026-12-12), and the placeholders people leave.
const DEFAULT_PASSWORDS: [&str; 11] = [
    "calvin",
    "passw0rd",
    "cisco",
    "password",
    "changeme",
    "raspberry",
    "1234",
    "12345",
    "123456",
    "12345678",
    "public",
];

/// A factory password a person types after a password's name: Dell's `calvin`, HSRP's `cisco`.
fn is_factory_password(word: &str) -> bool {
    matches!(
        unwrapped(word).to_lowercase().as_str(),
        "calvin" | "cisco" | "passw0rd" | "changeme"
    )
}

/// One of [`DEFAULT_PASSWORDS`], whatever its case and the punctuation around it.
fn is_default_password(word: &str) -> bool {
    DEFAULT_PASSWORDS.contains(&unwrapped(word).to_lowercase().as_str())
}

/// Words that say a pair near them is a login: `console: netops / Winter2026!`.
const LOGIN_CONTEXT: [&str; 19] = [
    "console",
    "login",
    "logon",
    "ssh",
    "telnet",
    "web",
    "gui",
    "ui",
    "https",
    "idrac",
    "ilo",
    "ipmi",
    "bmc",
    "xcc",
    "imm",
    "cimc",
    "user",
    "creds",
    "credentials",
];

/// A user name and a password beside it: `NAME/PASS`, `NAME / PASS`, `NAME:PASS`, `NAME, PASS`,
/// `NAME - PASS`, `NAME\PASS`. Found in PR #441's attack round: `console: admin / Winter2026!`
/// carries no secret word at all.
///
/// - A device's own user name ([`LOGIN_NAMES`]): the password is [`strong_shaped`], the name again
///   (`ubnt/ubnt`), a known default (`root/calvin`), or password-shaped beside a login word. Also
///   with no separator at all when the password is long or a factory one (`admin Winter2026!`).
/// - A name that is also a word ([`AMBIGUOUS_NAMES`]): the name again, a known default, or
///   password-shaped with a lower-case letter beside a [`LOGIN_CONTEXT`] word.
/// - Any other name of letters: only `NAME/PASS` or `NAME\PASS`, with a [`strong_shaped`]
///   password, beside a login word (`console: netops / Winter2026!`; `web UI on mgmt/vlan99` is not). Not a password
///   shape alone (`model: NUC13ANHi5`, `names: [Management1]` and
///   `explain:error:junos-srx/NO_PROPOSAL.p1` are shaped like `monitor/Winter2026!`, which is
///   therefore not caught), not a `:` (`layout: single_row` beside `role: console`), and not the
///   name again (`any/any/any`, `Intel, "Intel`, `body: body`).
///
/// Not a pair: `user@host:port` (`ssh admin@core-sw-1:22`), a path in code (`admin::verify`), and a
/// name with digits in it (`core-sw-1/Te1`).
fn login_pair(tokens: &[&str], words: &[&str]) -> bool {
    enum Piece<'a> {
        Word(&'a str, usize),
        Sep(char),
    }
    let mut pieces: Vec<Piece> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        // An address's path is not a login (`https://docs.example.org/user-handbook/0.1a`); one that
        // carries a password is [`url_password`]'s.
        if token.contains("://") {
            continue;
        }
        // Nor is a path: a pair has one slash, and a name has no dot before it
        // (`dell.com/support/manuals/en-us/poweredge-r740xd`, `Kit/Board/Mini-PC`).
        let slashes = token.matches(['/', '\\']).count();
        let dotted = token
            .split(['/', '\\'])
            .next()
            .is_some_and(|head| slashes > 0 && head.contains('.'));
        if slashes > 1 || dotted {
            continue;
        }
        if matches!(*token, "-" | "–" | "—") {
            pieces.push(Piece::Sep('-'));
            continue;
        }
        let mut start = 0;
        for (at, c) in token.char_indices() {
            if matches!(c, '/' | '\\' | ':' | ',') {
                if let Some(w) = token.get(start..at).filter(|w| !w.is_empty()) {
                    pieces.push(Piece::Word(w, i));
                }
                pieces.push(Piece::Sep(c));
                start = at + c.len_utf8();
            }
        }
        if let Some(w) = token.get(start..).filter(|w| !w.is_empty()) {
            pieces.push(Piece::Word(w, i));
        }
    }
    let context_at: Vec<usize> = words
        .iter()
        .enumerate()
        .filter(|(_, w)| LOGIN_CONTEXT.contains(&w.trim_matches(|c: char| !c.is_alphanumeric())))
        .map(|(i, _)| i)
        .collect();
    pieces.windows(3).enumerate().any(|(n, three)| {
        let [Piece::Word(a, ai), Piece::Sep(sep), Piece::Word(b, bi)] = three else {
            return false;
        };
        // `admin::verify` is a path; a `:` right before the name is one too.
        let doubled = |k: usize| matches!(pieces.get(k), Some(Piece::Sep(c)) if c == sep);
        if *sep == ':' && (doubled(n + 3) || n.checked_sub(1).is_some_and(doubled)) {
            return false;
        }
        // `NAME:PASS` is one word; across a space (`root: Blake3`) it is a field and its value,
        // unless the value is a long password or a factory one (`admin: Winter2026!`, `root: calvin`).
        let long = |p: &str| strong_shaped(p) && unwrapped(p).chars().count() >= 8;
        if *sep == ':' && ai != bi && !(long(b) || is_default_password(b)) {
            return false;
        }
        let a = a
            .trim_start_matches(['(', '[', '"', '\'', '*', '`'])
            .to_lowercase();
        let (name, realm) = a.split_once('@').unwrap_or((a.as_str(), ""));
        // `root@pam` is a Proxmox realm; `admin@10.0.0.5` is a host, and what follows its `:` a port.
        if !realm.chars().all(char::is_alphabetic) {
            return false;
        }
        let pass = unwrapped(b);
        let pass_lower = pass.to_lowercase();
        let same = pass_lower == name && name.chars().count() >= 3;
        let default = is_default_password(pass);
        let context = context_at.iter().any(|c| c != ai && c != bi);
        let near = context && password_shaped(pass) && pass.chars().any(char::is_lowercase);
        // Not `password_shaped` alone after a device's user name: `Admin/HR-2F`, `root / esxi-01`
        // and `admin - fw-edge-1` name places and hosts, and vault entries are named like that.
        // `admin/Cm4z`: a short password beside a device's user name, found in an XML comment by
        // the attack round on 2026-12-12. Both cases and a digit, with no `-` or `.` (`Admin/HR-2F`).
        let short = pass.chars().count() >= 4
            && pass.chars().any(|c| c.is_ascii_digit())
            && pass.chars().any(char::is_uppercase)
            && pass.chars().any(char::is_lowercase)
            && !pass.contains(['-', '.'])
            && !names_a_place(pass)
            && !NOT_A_PASSWORD.contains(&pass_lower.as_str());
        if LOGIN_NAMES.contains(&name) {
            strong_shaped(pass) || short || same || default || (near && !names_a_place(pass))
        } else if AMBIGUOUS_NAMES.contains(&name) {
            same || default || (near && !names_a_place(pass))
        } else {
            !name.is_empty()
                && matches!(sep, '/' | '\\')
                && name
                    .chars()
                    .all(|c| c.is_alphabetic() || matches!(c, '_' | '-'))
                && context
                && strong_shaped(pass)
        }
    }) || words
        .windows(2)
        .zip(tokens.iter().skip(1))
        .any(|(pair, pass)| {
            // `admin Winter2026!`, `iDRAC root calvin`: a device's user name, then its password with no
            // mark between, which a spreadsheet's tab leaves when pasted.
            let name = pair
                .first()
                .map_or("", |w| w.split('@').next().unwrap_or(""));
            LOGIN_NAMES.contains(&name)
                && ((strong_shaped(pass) && unwrapped(pass).chars().count() >= 8)
                    || is_factory_password(pass))
        })
}

/// `14` §9.7's sketch: the first two tokens are kept only if neither trips a
/// detector and both are in the dictionary's known segment set; every other
/// token becomes `<word>` or `<quoted>`; no character of any token beyond the
/// second survives.
///
/// # THE LENGTH IS GONE, AND THAT IS A DELIBERATE DEVIATION FROM `14` §9.7
///
/// §9.7 specifies `<word:LEN>` and `<quoted:LEN>` with the token's exact byte
/// length, and that is what this emitted until 2026-08-21. **It was a length
/// oracle for every secret the gate destroys.**
///
/// A quarantined line is, by construction, one the gate believes carries a
/// secret. So `set snmp community <word:12>` says: the community string on
/// this box is exactly twelve characters. With `head_safe` keeping the first
/// two tokens verbatim, the reader gets the statement's name *and* the
/// secret's exact length — which is most of what a guesser wants and all of
/// what a search-space calculation needs.
///
/// **The corpus already forbids this quantity being kept.** Fifty lines above,
/// [`RedactionEntry::orig_len`] carries `14` §9.5's rule in its own doc
/// comment — *"for the in-session report only; the persistence layer must not
/// store it"*. The sketch is written into the capture, and the capture is
/// welded into the workspace as `Origin::Parsed` provenance. So the sketch was
/// persisting, on the operator's own disk, the exact quantity §9.5 says must
/// not be persisted.
///
/// Survivable while nothing left the machine, which is why four reviews and a
/// dedicated adversarial pass over `38` §14 did not catch it until one did.
/// **It stops being survivable the moment a capture crosses a wire**, which is
/// what `49` decided this product will do.
///
/// The number bought nothing it cost. What makes a quarantined line
/// recognisable to the person who pasted it is its SHAPE — how many tokens,
/// which were quoted, and the two head words when they are safe to keep. The
/// length of the fifth token identifies nothing to a human and hands an
/// attacker a bound. It is not bucketed or coarsened, because a bucket is
/// still an oracle with fewer bits; it is removed.
///
/// The deviation follows the precedent set by `simple-password`'s addition to
/// `SECRET_WORD_LIST`: where `14` and a live leak disagree, the leak wins and
/// the reason is written down here rather than in a commit message.
fn sketch(capture: &str, dict: &Dictionary, tokens: &[lex::Token], texts: &[String]) -> String {
    let text_at = |at: usize| -> String {
        texts
            .get(at)
            .cloned()
            .or_else(|| {
                tokens
                    .get(at)
                    .map(|t| lex::interned_text(capture, t, &lex::JUNOS_SET))
            })
            .unwrap_or_default()
    };
    let head_safe = tokens.len() >= 2
        && (0..2).all(|at| {
            let text = text_at(at);
            dict.is_known_segment(&text)
                && !crypt_prefix(&text)
                && !long_hex(&text)
                && !base64ish(&text)
                && !dict::is_secret_word(&text)
        });
    let mut out = String::new();
    for (at, token) in tokens.iter().enumerate() {
        if at > 0 {
            out.push(' ');
        }
        if head_safe && at < 2 {
            out.push_str(&text_at(at));
            continue;
        }
        // No length. See this function's doc comment: the byte count was a
        // length oracle for the secret this line was quarantined to protect.
        match token.kind {
            TokenKind::Quoted => out.push_str("<quoted>"),
            _ => out.push_str("<word>"),
        }
    }
    out
}

/// `^\$([0-9a-z]{1,2}|M)\$` — `$1$` md5crypt, `$5$`, `$6$`, `$8$`, `$9$`, and `$M$`, the
/// prefix of a value F5 BIG-IP's Secure Vault encrypted with its master key (`password
/// $M$…==` in `bigip.conf`). Source: F5 techdocs, BIG-IP 13.1.0 Secure Vault Administration,
/// "Format of encrypted object strings", read 2026-12-19, which names `$M$` as the BIG-IP
/// prefix. A cryptogram is not a password, but it is the master key away from one.
fn crypt_prefix(text: &str) -> bool {
    let rest = match text.strip_prefix('$') {
        Some(r) => r,
        None => return false,
    };
    let head: String = rest.chars().take_while(|c| *c != '$').collect();
    (head == "M"
        || ((1..=2).contains(&head.chars().count())
            && head
                .chars()
                .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase())))
        && rest.len() > head.len()
        && rest.get(head.len()..).map(|r| r.starts_with('$')) == Some(true)
}

/// A key that names itself by its first characters, whatever follows.
///
/// `tskey-`: every key Tailscale issues starts so — `tskey-auth` (pre-authentication keys, the
/// one a person pastes into `tailscale up --authkey`), `tskey-api`, `tskey-client`,
/// `tskey-scim`, `tskey-webhook`. Source: Tailscale, "Key prefixes",
/// <https://tailscale.com/docs/reference/key-prefixes>, read 2026-10-25. Their keys are
/// case-sensitive, and so is this test. The prefix alone is not a key, so it must have
/// something after it.
fn vendor_key_prefix(text: &str) -> bool {
    text.strip_prefix("tskey-")
        .is_some_and(|rest| !rest.is_empty())
        || netbird_token(text)
}

/// A NetBird personal access token (`nbp_`) or reverse-proxy access token (`nbx_`): the prefix
/// and a tail of letters and digits (36 after the prefix in NetBird's own code, 40 characters
/// in all; any tail of 20 or more is refused, so a token cut short or re-wrapped still is).
/// Source: netbirdio/netbird at 5aa4de77, `management/server/types/personal_access_token.go`
/// and `proxy_access_token.go`, read 2026-12-26 by the director's security check of #576.
/// Case-insensitive: a pasted token may have been upper-cased.
pub(crate) fn netbird_token(text: &str) -> bool {
    let b = text.as_bytes();
    (0..b.len()).any(|i| {
        let Some(head) = b.get(i..i + 4) else {
            return false;
        };
        let prefix = head.first().is_some_and(|c| c.eq_ignore_ascii_case(&b'n'))
            && head.get(1).is_some_and(|c| c.eq_ignore_ascii_case(&b'b'))
            && head
                .get(2)
                .is_some_and(|c| matches!(c.to_ascii_lowercase(), b'p' | b'x'))
            && head.get(3) == Some(&b'_');
        // Anything that is not a letter, a digit or `_` bounds it: quotes, brackets, backticks,
        // `**`, a URL's `/` (the director's round 2 of #576).
        let bounded = i
            .checked_sub(1)
            .and_then(|p| b.get(p))
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || *c == b'_'));
        prefix
            && bounded
            && b.get(i + 4..)
                .is_some_and(|t| t.iter().take_while(|c| c.is_ascii_alphanumeric()).count() >= 20)
    })
}

/// Whether `text` holds an 8-4-4-4-12 UUID anywhere in it (`(UUID)`, `UUID.`, `staff-UUID`), once
/// the characters that cannot be seen are taken out (a zero-width space split into it). For NetBird's
/// own fields only: a setup key is a bare UUID there and nothing else tells it from an id.
pub fn contains_uuid_shape(text: &str) -> bool {
    let clean: String = text.chars().filter(|c| !is_unsafe_char(*c)).collect();
    clean
        .as_bytes()
        .windows(36)
        .any(|w| std::str::from_utf8(w).is_ok_and(uuid_shape))
}

/// An 8-4-4-4-12 hexadecimal UUID in either case: the shape of a NetBird setup key
/// (`management/server/types/setupkey.go`, an upper-case UUID, read 2026-12-26).
pub fn uuid_shape(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// A value with its quotes, trailing comma and brackets taken off.
fn bare_value(v: &str) -> &str {
    v.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '(' | '`'))
}

/// Whether `v` is a filled value rather than a place a value comes from or went from: empty,
/// an expansion (`$KEY`, `${KEY}`) or a gate marker (`<REDACTED:unknown>`).
fn filled_value(v: &str) -> bool {
    let v = bare_value(v);
    !v.is_empty() && !v.starts_with('$') && !v.starts_with('<')
}

/// A word with the quotes, brackets, backticks and colons round it taken off.
fn nb_word(t: &str) -> &str {
    t.trim_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
}

/// The environment names NetBird reads a setup key or a token from (`client/internal/profilemanager`
/// and `infrastructure_files/`, read 2026-12-26), upper-cased.
fn netbird_env_name(lhs: &str) -> bool {
    let n = nb_word(lhs.trim().trim_start_matches("export ")).to_ascii_uppercase();
    matches!(
        n.as_str(),
        "NETBIRD_SETUP_KEY"
            | "NB_SETUP_KEY"
            | "NETBIRD_PAT"
            | "NB_PAT"
            | "NETBIRD_API_TOKEN"
            | "NB_API_TOKEN"
            | "NETBIRD_PERSONAL_ACCESS_TOKEN"
            | "NETBIRD_PROXY_TOKEN"
            | "NB_PROXY_TOKEN"
    )
}

/// A line that hands NetBird a secret by name, whatever the value looks like: `netbird up -k KEY`
/// (also `-k=KEY`, `-kKEY`, in backticks, or continued from the line before) and `--setup-key KEY`,
/// `NETBIRD_SETUP_KEY=KEY` and the other names in [`netbird_env_name`] (also as JSON keys), and the
/// API's `"key": "<UUID>"` (a setup key's one field). `-k` is read only inside a `netbird up` or
/// `netbird login` command, or when what follows it is a UUID: `tar -k file` is not a key. A value
/// that is empty, an expansion or a gate marker is not read as a secret.
fn netbird_line(text: &str) -> bool {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut cmd = false;
    for (at, token) in tokens.iter().enumerate() {
        let word = nb_word(token);
        let base = word.rsplit('/').next().unwrap_or(word);
        if base.eq_ignore_ascii_case("netbird")
            && tokens
                .get(at + 1)
                .is_some_and(|n| matches!(nb_word(n), "up" | "login"))
        {
            cmd = true;
        }
        if let Some((lhs, rhs)) = token.split_once(['=', ':']) {
            if netbird_env_name(lhs) {
                // `NAME=value`, `NAME: value` (the value may be the next word) and `"NAME":"value"`.
                if filled_value(rhs) {
                    return true;
                }
                let skip = usize::from(tokens.get(at + 1) == Some(&"="));
                if bare_value(rhs).is_empty()
                    && tokens.get(at + 1 + skip).is_some_and(|v| filled_value(v))
                {
                    return true;
                }
            }
            if (lhs == "--setup-key" && filled_value(rhs))
                || (lhs == "-k" && (cmd || uuid_shape(bare_value(rhs))) && filled_value(rhs))
            {
                return true;
            }
        } else if netbird_env_name(token)
            && tokens.get(at + 1) == Some(&"=")
            && tokens.get(at + 2).is_some_and(|v| filled_value(v))
        {
            return true;
        }
        // `-kUUID`: the flag run into its value.
        if let Some(v) = word
            .strip_prefix("-k")
            .filter(|v| !v.is_empty() && !v.starts_with('-'))
        {
            if cmd && filled_value(v) || uuid_shape(bare_value(v)) {
                return true;
            }
        }
        if matches!(word, "-k" | "--setup-key") {
            if let Some(v) = tokens.get(at + 1) {
                let any_command = word == "--setup-key";
                if filled_value(v) && (any_command || cmd || uuid_shape(bare_value(v))) {
                    return true;
                }
            }
        }
    }
    json_setup_key(text)
}

/// The lexer takes the quotes off, so a compact object reaches the gate as one word,
/// `id:1,key:<UUID>,name:x}`: a `key:` that starts the word or follows a `,` or `{`.
fn unquoted_json_key(text: &str) -> bool {
    text.match_indices("key:").any(|(i, _)| {
        let before = text[..i].chars().next_back();
        before.is_none_or(|c| matches!(c, ',' | '{' | '"'))
            && text.get(i + 4..i + 40).is_some_and(uuid_shape)
    })
}

/// `"key": "<UUID>"`, spaced or not: how NetBird's API and a saved response write a setup key.
fn json_setup_key(text: &str) -> bool {
    let mut rest = text;
    while let Some(i) = rest.find("\"key\"") {
        let after = rest[i + 5..].trim_start();
        if let Some(v) = after.strip_prefix(':') {
            let v = v.trim_start();
            if let Some(v) = v.strip_prefix('"') {
                if v.get(..36).is_some_and(uuid_shape) {
                    return true;
                }
            }
        }
        rest = &rest[i + 5..];
    }
    false
}

/// A word that is a NetBird secret given its neighbours: the value after `-k` or `--setup-key`
/// (`-k` inside a `netbird up` or `netbird login` line, or when the value is a UUID), and a setup
/// key's UUID after a `"key":` (the gate's token walk).
fn netbird_key(texts: &[String], at: usize) -> bool {
    let Some(prev) = at.checked_sub(1).and_then(|p| texts.get(p)) else {
        return false;
    };
    let value = texts.get(at).map_or("", String::as_str);
    if !filled_value(value) {
        return false;
    }
    let cmd = || {
        // At most 64 words back: a command's flags are near it, and a line of thousands of `-k`
        // words must not cost a scan back to the start for each (linear time per line).
        let from = at.saturating_sub(64);
        texts.iter().enumerate().take(at).skip(from).any(|(i, t)| {
            nb_word(t)
                .rsplit('/')
                .next()
                .is_some_and(|b| b.eq_ignore_ascii_case("netbird"))
                && texts
                    .get(i + 1)
                    .is_some_and(|n| matches!(nb_word(n), "up" | "login"))
        })
    };
    (prev.as_str() == "--setup-key")
        || (prev.as_str() == "-k" && (uuid_shape(bare_value(value)) || cmd()))
        || (prev.ends_with("\"key\":") && uuid_shape(bare_value(value)))
}

/// Whether a keyed value is only a shell's expansion, which is where a value comes from, not the
/// value (#524's second round, R2-FP, narrowed in its third and fourth, R3-3, R4-5 and R4-6):
/// `${NAME}`, and unquoted `$NAME`, where NAME is upper snake case and names a credential itself
/// ([`names_a_credential_key`]: `PG_PASS`, `DB_PASSWORD`, `API_TOKEN`), and unquoted `$(cat
/// PATH)` or `$(< PATH)` with PATH a plain path. Each must be closed and the whole of the value.
/// Everything else is read as a value: `$Zq93Apk7x`, `$SUPERADMIN`, `"$(cat f)"`, `$(sshpass -p
/// …)`, and `"$ecret1"`, because a `$` in a value a device takes is literal.
fn shell_expansion(rest: &str, quote: Option<char>) -> bool {
    let Some(r) = rest.strip_prefix('$') else {
        return false;
    };
    // The value ends where the expansion does: at its closing quote, or unquoted at a space,
    // `;`, `&`, `|` or the end.
    let ends = |after: &str| match quote {
        Some(q) => after.starts_with(q),
        None => after
            .chars()
            .next()
            .is_none_or(|c| c.is_whitespace() || matches!(c, ';' | '&' | '|')),
    };
    // An upper snake case name that names a credential, and its length.
    let named = |t: &str| -> Option<usize> {
        let n = t
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
            .count();
        let name = t.get(..n)?;
        (name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_uppercase() || b == b'_')
            && names_a_credential_key(name))
        .then_some(n)
    };
    if let Some(inner) = r.strip_prefix('{') {
        return named(inner).is_some_and(|n| {
            inner
                .get(n..)
                .and_then(|a| a.strip_prefix('}'))
                .is_some_and(ends)
        });
    }
    if quote.is_some() {
        return false;
    }
    if let Some(inner) = r.strip_prefix('(') {
        // `$(cat PATH)` or `$(< PATH)` and nothing else: a path of letters, digits and `/ . _ -
        // ~`, with no space, argument or expansion in it. Read from the left and no further than
        // the path runs, so a line of `$( ` costs its length and not its square (the final check
        // of #524: 4 MiB took 85 s).
        let inner = inner.trim_start_matches(' ');
        let Some(command) = inner
            .strip_prefix("cat ")
            .or_else(|| inner.strip_prefix('<'))
        else {
            return false;
        };
        let path = command.trim_start_matches(' ');
        let n = path
            .bytes()
            .take(KEYED_VALUE_CHARS)
            .take_while(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'~')
            })
            .count();
        return n > 0
            && path
                .get(n..)
                .map(|a| a.trim_start_matches(' '))
                .and_then(|a| a.strip_prefix(')'))
                .is_some_and(ends);
    }
    named(r).is_some_and(|n| r.get(n..).is_some_and(ends))
}

/// A field of a name/value pair: the name's field (`name`, `key`, CloudFormation's
/// `ParameterKey`) or the value's (`value`, `ParameterValue`), in any case.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PairField {
    Name,
    Value,
}

/// The name and value fields written on one line, in order, each with what it holds: `name:
/// DB_PASSWORD`, `"value": "Hunter22"`, `<property name="password" value="Px77"/>`. A field is
/// one of [`PairField`]'s words standing alone (not the end of `username` or `sort_key`), an
/// optional closing quote, `:` or `=`, then a value, quoted or bare. Read once along the line,
/// each value for at most [`KEYED_VALUE_CHARS`] characters.
fn pair_fields(line: &str) -> Vec<(PairField, String)> {
    let lower = line.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let Some(c) = bytes.get(at).copied() else {
            break;
        };
        let starts = at == 0
            || bytes
                .get(at - 1)
                .is_some_and(|b| !b.is_ascii_alphanumeric() && *b != b'_' && *b != b'-');
        if !starts || !c.is_ascii_alphabetic() {
            at += 1;
            continue;
        }
        let rest = lower.get(at..).unwrap_or_default();
        let found = [
            ("parameterkey", PairField::Name),
            ("parametervalue", PairField::Value),
            ("name", PairField::Name),
            ("key", PairField::Name),
            ("value", PairField::Value),
        ]
        .into_iter()
        .find(|(w, _)| {
            rest.starts_with(w)
                && rest
                    .as_bytes()
                    .get(w.len())
                    .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_' && *b != b'-')
        });
        let Some((word, field)) = found else {
            at += 1;
            continue;
        };
        at += word.len();
        let tail = line.get(at..).unwrap_or_default();
        let tail = tail.strip_prefix(['"', '\'']).unwrap_or(tail).trim_start();
        let Some(tail) = tail.strip_prefix([':', '=']) else {
            continue;
        };
        let tail = tail.trim_start();
        let quote = tail.chars().next().filter(|c| matches!(c, '"' | '\''));
        let body = if quote.is_some() {
            tail.get(1..).unwrap_or_default()
        } else {
            tail
        };
        let value: String = body
            .chars()
            .take(KEYED_VALUE_CHARS)
            .take_while(|c| match quote {
                Some(q) => *c != q,
                None => !c.is_whitespace() && !matches!(c, ',' | '}' | ']' | '>' | '/' | '"'),
            })
            .collect();
        out.push((field, value));
    }
    out
}

/// Whether a value field's value is one: not empty, not a gate marker or a placeholder, and
/// with a letter or digit in it.
fn pair_value_is_set(value: &str) -> bool {
    !value.is_empty()
        && marker_len(value).is_none()
        && !placeholder_at(value)
        && value.chars().any(char::is_alphanumeric)
}

/// Whether the name fields of a line name a credential ([`names_a_credential_key`]: `DB_PASSWORD`,
/// `api_key`, `password`), and whether its value fields hold a value.
fn pair_reading(line: &str) -> (bool, bool, bool) {
    let fields = pair_fields(line);
    let named = fields
        .iter()
        .any(|(f, v)| *f == PairField::Name && names_a_credential_key(v));
    let has_name = fields.iter().any(|(f, _)| *f == PairField::Name);
    let set = fields
        .iter()
        .any(|(f, v)| *f == PairField::Value && pair_value_is_set(v));
    (named, has_name, set)
}

/// A credential written as a name/value pair on one line, its name in one field and its value
/// in another, so no key names it: `<property name="password" value="Px77"/>`, `{"name":
/// "api_key", "value": "Ak9q"}`, CloudFormation's `{"ParameterKey": "DbPassword",
/// "ParameterValue": "Pw77"}`, `- {name: DB_PASSWORD, value: Hunter22}`. #525. Sources, read
/// 2026-12-21: Kubernetes, "Define Environment Variables for a Container" (`env` "specifying a
/// value directly for each variable that you name", `- name: …` / `value: …`); AWS
/// CloudFormation API Reference, `Parameter` (`ParameterKey`, "The key associated with the
/// parameter"; `ParameterValue`, "The input value associated with the parameter").
fn named_value(text: &str) -> bool {
    if !text.contains([':', '=']) {
        return false;
    }
    let (named, _, set) = pair_reading(text);
    named && set
}

/// A name/value pair written over two lines, as a Kubernetes `env` list and pretty-printed JSON
/// write it: `line` holds a value field with a value and no name field, and the line before it
/// names a credential in a name field and holds no value field. The line after it counts too
/// when the pair goes on there, as JSON's `"value": "Ak9q",` then `"name": "client_secret"`
/// does: `line` ends in a comma and the next does not start a YAML list item (`- name: …`),
/// which is another pair. `prev` and `next` are the lines around it, if any. #525.
pub fn named_value_across(prev: Option<&str>, line: &str, next: Option<&str>) -> bool {
    if !line.contains([':', '=']) {
        return false;
    }
    let (_, has_name, set) = pair_reading(line);
    if has_name || !set {
        return false;
    }
    let names = |other: &str| {
        let (named, _, other_set) = pair_reading(other);
        named && !other_set
    };
    let goes_on = line.trim_end().ends_with(',');
    prev.is_some_and(names)
        || next.is_some_and(|n| goes_on && !n.trim_start().starts_with('-') && names(n))
}

/// Whether `word` is Basic credentials however short: base64 (RFC 4648 §4) of bytes with a `:`
/// after a non-empty printable-ASCII user-id, the user-id, a colon and the password RFC 7617 §2 joins (both
/// read 2026-12-20). `YTpi` is `a:b`. A word of letters that decodes to no such text (`Basic
/// connectivity`) is not.
pub(crate) fn basic_pair(word: &str) -> bool {
    let body = word.trim_end_matches('=');
    // Padding may be left off, as some writers do: only a length base64 never has is refused.
    if body.len() < 4 || body.len() % 4 == 1 || word.len() - body.len() > 2 {
        return false;
    }
    let mut bits: u32 = 0;
    let mut held = 0;
    let mut text: Vec<u8> = Vec::with_capacity(body.len());
    for b in body.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return false,
        };
        bits = (bits << 6) | u32::from(v);
        held += 6;
        if held >= 8 {
            held -= 8;
            text.push((bits >> held) as u8);
            bits &= (1 << held) - 1;
        }
    }
    // A non-empty printable-ASCII user-id, a colon, then any bytes: RFC 7617 §2.1's own example,
    // `test:123£`, is `dGVzdDoxMjPCow==` in UTF-8, and §2 "continues to leave the default encoding
    // undefined, as long as it is compatible with US-ASCII" (read 2026-12-20), so Latin-1's
    // `dGVzdDoxMjOj` is one too. The password's bytes are not checked: §2 forbids control
    // characters in it, but a gate does not bet on a writer following that. An empty user-id is
    // not taken: it made 144 of 16,873 words after `Basic ` read as credentials (`Options`,
    // `Only`; #524's fourth round, R4-4).
    text.iter().position(|b| *b == b':').is_some_and(|colon| {
        colon > 0
            && text
                .get(..colon)
                .unwrap_or_default()
                .iter()
                .all(|b| (0x20..0x7f).contains(b))
    })
}

/// The word an HTTP scheme is followed by, as written in text: past any run of spaces (RFC 7235
/// §2.1 allows `1*SP`, read 2026-12-20), cut at a literal escape (`YTpi\r\n`, `YTpi\"`), and
/// with quotes, brackets and sentence punctuation taken off its ends (`(Basic YTpi).`).
pub(crate) fn scheme_word(after: &str) -> &str {
    let word = after
        .trim_start()
        .split(char::is_whitespace)
        .next()
        .unwrap_or("");
    let word = word.split('\\').next().unwrap_or("");
    word.trim_start_matches(['"', '\'', '(', '[', '<'])
        .trim_end_matches(['"', '\'', ')', ']', '>', '.', ',', ';', ':', '!', '?', '}'])
}

/// Basic credentials anywhere in the text, however short: the word `Basic` (any case, glued to
/// what is before it by punctuation, `Authorization:Basic`) and, after it, a word that
/// [`basic_pair`] reads as a user-id and password. Every occurrence is read. Found by #524's
/// security round: the server read Basic credentials only through [`base64ish`], which needs 24
/// characters, so `Authorization: Basic YWRtaW46SHVudGVyMjI=` passed every check.
fn basic_credential(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.match_indices("basic").any(|(at, _)| {
        let starts_word = lower[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        let rest = text.get(at + 5..).unwrap_or_default();
        starts_word && rest.starts_with(char::is_whitespace) && basic_pair(scheme_word(rest))
    })
}

/// A URL that carries its own password: `scheme://user:password@host`. RFC 3986 §3.2.1 names
/// the form (and deprecates it), and devices store it as typed: Junos takes
/// `ftp://username<:password>@host` as an archive site ("Back Up Configurations to an Archive
/// Site", Junos OS CLI User Guide, juniper.net, read 2026-11-12), and `| display set` prints
/// it back. Anywhere in the token, so quotes around the URL do not hide it. A `:` inside an
/// IPv6 literal or after the first `/` is not a password.
///
/// The user may be empty (`redis://:Pw77@cache`, a password with no user name: redis.io's
/// connection URLs, read by #524's security round 2026-12-20). Linear in the token's length
/// (#524: `://` repeated made the old reading, one search back from each, cost 32 s on 2 MB):
/// the userinfo ends at the token's last `@`, found once, and the user at the first `:` after
/// each `://`, and those spans do not overlap from one `://` to the next.
fn url_password(text: &str) -> bool {
    let Some(last_at) = text.rfind('@') else {
        return false;
    };
    let mut from = 0;
    for (at, _) in text.match_indices("://") {
        let start = at + 3;
        if start >= last_at {
            break;
        }
        // Each user is read from its own `://` to the first `:` after it, and never past the
        // next `://`'s colon, so no character is read twice.
        let scan_from = start.max(from);
        let Some(colon) = text.get(scan_from..last_at).and_then(|t| t.find(':')) else {
            break;
        };
        let colon = scan_from + colon;
        from = colon + 1;
        let user = text.get(start..colon).unwrap_or_default();
        let password = text.get(colon + 1..last_at).unwrap_or_default();
        if !password.is_empty() && !user.contains(['/', '[', '@']) {
            return true;
        }
    }
    false
}

/// `^[0-9a-fA-F]{32,}$` — 32 hex characters is 128 bits.
fn long_hex(text: &str) -> bool {
    text.chars().count() >= 32 && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// `^[A-Za-z0-9+/]{24,}={0,2}$`.
fn base64ish(text: &str) -> bool {
    let body = text.trim_end_matches('=');
    let pad = text.chars().count() - body.chars().count();
    pad <= 2
        && body.chars().count() >= 24
        && body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/')
}

/// `14` §9.6: the value consists of ≤ 2 distinct characters, or matches
/// `^<[A-Za-z_ -]+>$`, or equals a placeholder our own emitter writes.
fn pre_redacted(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let distinct: BTreeSet<char> = text.chars().collect();
    // The two-distinct-character rule recognises a mask an operator typed
    // themselves — `xxxxxxxxxxxx`, `************`. It carries a length floor
    // because without one it also recognises **`1111`**, which is not a mask,
    // it is a bad password. Before 2026-08-10 that value was kept in the
    // capture *verbatim* and reported back as `already_redacted` — Fathom told
    // the operator their secret was safe because they had redacted it, having
    // in fact stored it.
    //
    // The asymmetry decides the floor and is worth stating: destroying a real
    // mask costs nothing, because a mask carries no information. Keeping a real
    // password is a breach of invariant 3. So a short low-variety value is
    // treated as a secret and destroyed, and only a long one is trusted as a
    // mask.
    //
    // `14` §9.6 states the rule without the floor. This narrows it, in the safe
    // direction, and the narrowing is filed as a proposed amendment rather than
    // taken silently — see `70` §13.
    const MASK_MIN_CHARS: usize = 8;
    if distinct.len() <= 2 && text.chars().count() >= MASK_MIN_CHARS {
        return true;
    }
    if text == "<PSK>" {
        return true;
    }
    // A marker ([`marker_len`]), the gate's own or `<REDACTED>`: a later pass over already-gated
    // text (`OP_REDACT_TEXT` runs one pass per dictionary) must not redact it again. A look-alike
    // (`<REDACTED:Hunter2>`) is not one, and is redacted.
    if marker_len(text) == Some(text.len()) {
        return true;
    }
    let inner = text.strip_prefix('<').and_then(|t| t.strip_suffix('>'));
    match inner {
        Some(i) => {
            !i.is_empty()
                && i.chars()
                    .all(|c| c.is_ascii_alphabetic() || c == '_' || c == ' ' || c == '-')
        }
        None => false,
    }
}

/// True when this node's token was redacted by the gate. The flag, not the
/// marker text, is the authority (§4.6 rule 2).
pub(crate) fn is_redacted(tree: &StmtTree, idx: StmtIdx) -> Option<RedactLabel> {
    tree.arena.get(idx.0 as usize).and_then(|n| n.redacted)
}

/// The `SecretPlaceholder` a `secret_placeholder:` field spec constructs. It
/// takes the entry's label and never the argument's text — WO-01 §4.4's only
/// path into the type.
pub(crate) fn placeholder_of(spec: &ValueSpec) -> Option<fathom_ir::scalar::SecretPlaceholder> {
    match spec {
        ValueSpec::Secret { label } => Some(fathom_ir::scalar::SecretPlaceholder::new(*label)),
        _ => None,
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    /// #524's ninth round: an edit folded into one that overlaps it still marks its own node and
    /// quarantines its own line, its detectors join the marker it is folded under, and a folded
    /// flag does not replace the label a line's own quarantine gave it.
    #[test]
    fn a_folded_edit_keeps_its_node_mark_and_its_quarantine() {
        let edit = |start, end, line, label, node: Option<u32>, quarantine, detectors| Edit {
            start,
            end,
            text: "<REDACTED>".to_owned(),
            ordinal: LineOrdinal(line),
            label,
            detectors,
            node: node.map(StmtIdx),
            quarantine,
        };
        let edits = vec![
            // A sketch over line 0 and a value inside it, carrying a node.
            edit(10, 20, 1, RedactLabel::Password, Some(1), false, 0b10),
            edit(0, 15, 0, RedactLabel::Unknown, None, true, 0b01),
            // Line 1's own quarantine first, then a folded one with another label.
            edit(30, 40, 1, RedactLabel::Password, None, true, 0),
            edit(35, 38, 1, RedactLabel::Unknown, Some(0), true, 0),
            // A value the sweep also caught, the same bytes: the line is not quarantined.
            edit(50, 60, 2, RedactLabel::CertKey, None, false, 0),
            edit(50, 60, 2, RedactLabel::CertKey, None, true, 0),
            // A quarantine reaching past the value it overlaps: the line is.
            edit(70, 75, 3, RedactLabel::Password, None, false, 0),
            edit(72, 80, 3, RedactLabel::Unknown, None, true, 0),
        ];
        let (kept, folded) = fold(edits);
        assert_eq!(
            kept.iter().map(|e| (e.start, e.end)).collect::<Vec<_>>(),
            [(0, 20), (30, 40), (50, 60), (70, 80)]
        );
        assert_eq!(kept[0].detectors, 0b11);
        assert_eq!(folded.len(), 4);
        let node = |line| shape::StmtNode {
            seg: shape::SegId(0),
            parent: None,
            children: Vec::new(),
            span: ByteSpan { start: 0, end: 0 },
            line: LineOrdinal(line),
            terminal: true,
            redacted: None,
        };
        let mut tree = StmtTree {
            arena: vec![node(1), node(0)],
            roots: Vec::new(),
            segs: vec!["S3cretValue".to_owned()],
        };
        let mut outcomes: Vec<Outcome> = (0..4)
            .map(|_| Outcome::new(LineOutcome::Unmapped { known_prefix: 0 }))
            .collect();
        mark(&mut tree, &mut outcomes, &kept, &folded);
        assert_eq!(tree.arena[1].redacted, Some(RedactLabel::Password));
        assert_eq!(tree.arena[0].redacted, Some(RedactLabel::Unknown));
        assert!(tree
            .arena
            .iter()
            .all(|n| tree.segs[n.seg.0 as usize] != "S3cretValue"));
        assert!(matches!(
            outcomes[0].outcome,
            LineOutcome::Quarantined { .. }
        ));
        assert!(matches!(
            outcomes[1].outcome,
            LineOutcome::Quarantined {
                label: RedactLabel::Password,
                ..
            }
        ));
        assert!(matches!(outcomes[2].outcome, LineOutcome::Unmapped { .. }));
        assert!(matches!(
            outcomes[3].outcome,
            LineOutcome::Quarantined { .. }
        ));
    }

    #[test]
    fn crypt_prefix_detector() {
        assert!(crypt_prefix("$9$abcdef"));
        assert!(crypt_prefix("$1$xyz"));
        assert!(crypt_prefix("$M$Ti$Jh/EsK9GLFOp02s5m8kgjg=="));
        assert!(!crypt_prefix("$MM$x"));
        assert!(!crypt_prefix("$$abc"));
        assert!(!crypt_prefix("aes-256-cbc"));
        assert!(!crypt_prefix("$abcd$x"));
    }

    /// CLAUDE.md rule 2: the shapes a device stores. Junos documents the archive-site form;
    /// the passwords are ordinary ones, short, with no shape of their own.
    #[test]
    fn url_password_detector() {
        for url in [
            "ftp://backup:B4ckup!@10.1.1.20/configs",
            "\"scp://netops:Summer24@[2001:db8::20]/configs\"",
            "ftp://u:p@h",
            "http://user:pa/ss@198.51.100.4:8080/x",
        ] {
            assert!(url_password(url), "{url}");
            assert!(looks_like_credential(url), "{url}");
        }
        for clean in [
            "scp://backup@10.1.1.20/configs",
            "https://vault.example.org:8443/path",
            "http://[2001:db8::1]:8080/a@b",
            "ftp://10.1.1.20/dir/a:b@c",
            "ftp://user:@10.1.1.20/",
            "admin@example.org",
            "10.0.0.1:22",
        ] {
            assert!(!url_password(clean), "{clean}");
        }
    }

    #[test]
    fn vendor_key_prefix_detector() {
        // Shapes from Tailscale's own key-prefix list; the characters after the prefix are made up.
        assert!(vendor_key_prefix(
            "tskey-auth-kN3vP8qR2CNTRL-Vx7mQ2pL9sT4wZ8bY6cF1hJ3kD5gA0e"
        ));
        assert!(vendor_key_prefix("tskey-api-k8sXmP2CNTRL-a"));
        assert!(!vendor_key_prefix("tskey-"));
        assert!(!vendor_key_prefix("TSKEY-auth-x"));
        assert!(!vendor_key_prefix("tailscale"));
        // In a typed line, with no secret word near it and `--authkey` joined by `=`.
        assert!(looks_like_credential(
            "tailscale up --authkey=tskey-auth-kN3vP8qR2CNTRL-Vx7mQ2"
        ));
        assert!(looks_like_credential(
            "use tskey-auth-kN3vP8qR2CNTRL-Vx7mQ2 for the NAS"
        ));
    }

    #[test]
    fn long_hex_and_base64_detectors() {
        assert!(long_hex(&"a".repeat(32)));
        assert!(!long_hex(&"a".repeat(31)));
        assert!(!long_hex("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"));
        assert!(base64ish("QUJDREVGR0hJSktMTU5PUFFSU1RVVg=="));
        assert!(!base64ish("short"));
        assert!(!base64ish("has-a-hyphen-in-it-which-is-not-base64"));
    }

    #[test]
    fn pre_redaction_detector() {
        assert!(pre_redacted("<REDACTED>"));
        assert!(pre_redacted("<PSK>"));
        assert!(pre_redacted("xxxxxxxx"));
        assert!(pre_redacted("********"));
        assert!(!pre_redacted("$9$EXAMPLEnotARealKey01234"));
        assert!(!pre_redacted("aes-256-cbc"));
        // The gate's own markers, by the one grammar; a look-alike is redacted.
        for label in RedactLabel::ALL {
            assert!(pre_redacted(&marker(label)), "{label:?}");
        }
        assert!(!pre_redacted("<REDACTED:hunter-two>"));
        assert!(!pre_redacted("<REDACTED:password >"));
    }

    #[test]
    fn a_pfs_group_is_not_a_key_but_a_word_typed_there_is() {
        for line in [
            "set security ipsec policy P perfect-forward-secrecy keys group14",
            "perfect-forward-secrecy { keys group2; }",
        ] {
            assert!(!looks_like_credential_bare(line), "{line}");
        }
        for line in [
            "set security ipsec policy P perfect-forward-secrecy keys Pp4q",
            "set security ipsec policy P perfect-forward-secrecy keys Group14x",
            "keys group14",
        ] {
            assert!(looks_like_credential_bare(line), "{line}");
        }
    }

    #[test]
    fn every_label_sits_at_its_place_in_the_list_a_marker_is_read_by() {
        for (at, label) in RedactLabel::ALL.iter().enumerate() {
            assert_eq!(label.position(), at, "{label:?}");
            assert_eq!(marker_len(&marker(*label)), Some(marker(*label).len()));
        }
        assert_eq!(marker_len("<REDACTED>x"), Some(10));
        assert_eq!(marker_len("<REDACTED:Hunter2>"), None);
        assert_eq!(marker_len("<redacted:password>"), None);
    }

    #[test]
    fn labels_map_onto_the_graph_side_one_for_one() {
        use fathom_ir::scalar::SecretLabel;
        assert_eq!(RedactLabel::Psk.to_secret_label(), Some(SecretLabel::Psk));
        assert_eq!(RedactLabel::Unknown.to_secret_label(), None);
        assert_eq!(
            marker(RedactLabel::SnmpCommunity),
            "<REDACTED:snmp-community>"
        );
    }

    #[test]
    fn secret_words_fold_hyphens_and_case() {
        assert!(dict::is_secret_word("Pre-Shared-Key"));
        assert!(dict::is_secret_word("pre_shared_key"));
        assert!(!dict::is_secret_word("ascii-text"));
    }

    // -----------------------------------------------------------------
    // ADR-0041 D5 — looks_like_credential
    //
    // Rule 0 (CLAUDE.md) applies to these fixtures exactly as it does to the
    // gate's own: pinned against what a device would actually accept and
    // what a person would actually type, never against what the detector
    // happens to need. A detector that marks everything is as useless as
    // one that marks nothing (ADR-0041 §8) — so every test below is paired
    // with a sibling that must come out the other way.
    // -----------------------------------------------------------------

    #[test]
    fn looks_like_credential_catches_real_credential_shapes() {
        // An IPsec PSK: 41 alphanumeric characters — base64ish on shape
        // alone, no adjacency needed.
        assert!(looks_like_credential(
            "IPsec PSK: n3JHwd82ka0ppwiVzLp7YXjLp2Qz3Rt5Uv1Wx2Yz3"
        ));
        // An SNMP community: 13 characters, too short for any shape
        // detector to reach (base64ish needs 24, long_hex needs 32). This
        // one trips ONLY through the SECRET_WORD_LIST adjacency rule on
        // `community:` — the same case `simple-password` (CLAUDE.md rule 0)
        // exists to guard against for the gate itself.
        assert!(looks_like_credential("snmp community: h4ckM3not2024"));
        // A hex key: 32 lowercase hex characters — long_hex on shape alone.
        assert!(looks_like_credential(
            "backup key: a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4"
        ));
        // `pre-shared-key=value`, no space — the Junos-adjacent shape
        // `key_names_a_secret` was built for, over a value with no shape of
        // its own (mixed case, digits and punctuation, nothing base64ish or
        // hex about it).
        assert!(looks_like_credential("pre-shared-key=Str0ngP@ssw0rd!"));
        // A $9$ Junos crypt hash, standalone — no secret word nearby at all,
        // caught purely by `crypt_prefix`.
        assert!(looks_like_credential("$9$EXAMPLEnotARealKey01234"));
    }

    #[test]
    fn looks_like_credential_leaves_ordinary_prose_alone() {
        // Each sentence carries a SECRET_WORD_LIST word — PSK, key,
        // password — with nothing shaped and no `:`/`=` beside it, which is
        // exactly the shape a hand-typed description actually has.
        assert!(!looks_like_credential(
            "backup link to the Denver PSK gateway"
        ));
        assert!(!looks_like_credential("replaced the key switch in rack 4"));
        assert!(!looks_like_credential(
            "password reset procedure documented in the wiki"
        ));
        assert!(!looks_like_credential("uplink to core-sw-2, port 24"));
        assert!(!looks_like_credential(""));
    }

    #[test]
    fn looks_like_credential_needs_the_delimiter_not_bare_adjacency() {
        // `raw_walk`'s bare two-token lookback is deliberately NOT reused
        // here (see `adjacent_secret_word`'s doc comment): a secret word one
        // token before an ordinary word must not trip —
        assert!(!looks_like_credential("the key switch failed over"));
        // — only a secret word immediately followed by `:`/`=` and a value
        // does.
        assert!(looks_like_credential("key: aB3xR9"));
    }

    #[test]
    fn looks_like_credential_bare_catches_real_device_lines_with_no_delimiter() {
        // Real-device, space-separated forms (CLAUDE.md rule 2): none of
        // these carry a `:`/`=`, and `looks_like_credential_bare` must read
        // every one. (Since 2026-12-12 the prose check reads those whose value
        // is shaped like a password too; see
        // `looks_like_credential_reads_a_password_after_its_name_in_prose`.)
        for line in [
            "snmp-server community s3cr3tR0 RO",
            "enable secret cisco123",
            "enable password 7 0822455D0A16",
            "username admin password Str0ngP@ss",
            "set system root-authentication plain-text-password-value Tr0ub4dor",
            "crypto isakmp key Sh4redS3cret address 10.0.0.1",
            "radius-server host 10.0.0.1 key R@d1usK3y99",
            "tacacs-server key tac_plus_key1",
        ] {
            assert!(looks_like_credential_bare(line), "{line}");
        }
    }

    #[test]
    fn looks_like_credential_bare_inherits_raw_walks_own_false_positive_on_prose() {
        // NOT a false-positive-free instrument: `raw_walk`'s own doc names
        // exactly this sentence as the cost of bare adjacency ("switch sits
        // one token after key"). `looks_like_credential_bare` is for
        // `Capture.text`/`Note.text` re-checks, not for marking arbitrary
        // typed prose, precisely because of this trade-off -- see its own
        // doc comment.
        assert!(looks_like_credential_bare(
            "replaced the key switch in rack 4"
        ));
        assert!(!looks_like_credential_bare("uplink to core-sw-2, port 24"));
        assert!(!looks_like_credential_bare(""));
    }
    #[test]
    fn looks_like_credential_bare_catches_pr_441_attack_rounds_typed_passwords() {
        // PR #441's attack round, verbatim: each read clean before 2026-12-12, and an AI key
        // reads cable labels at layout.
        for line in [
            "pw Winter2026!",
            "pass: Winter2026!",
            "console: admin / Winter2026!",
            "vrrp 1 authentication text vrrpPW",
            "standby 1 authentication hsrpPW",
            "snmp-server user monitor NETOPS v3 auth sha Auth1234 priv aes 128 Priv1234",
        ] {
            assert!(looks_like_credential_bare(line), "{line}");
        }
    }

    #[test]
    fn looks_like_credential_bare_catches_what_real_devices_accept() {
        // CLAUDE.md rule 2: values at the lengths and shapes a device takes, not long ones.
        for line in [
            // HSRP's default text string is `cisco`, up to eight characters; VRRP's text string
            // too, with or without `text` (Cisco FHRP Command Reference, read 2026-12-12).
            "standby 1 authentication cisco",
            "standby authentication text cisco",
            "vrrp 10 authentication Vr1",
            "glbp 1 authentication text gl8pk3y",
            // SNMPv3 takes eight characters at the least (Cisco Community, read 2026-12-12).
            "snmp-server user ops OPS v3 auth sha256 abcdefgh",
            "snmp-server user ops OPS v3 auth md5 abcdefgh priv des56 abcdefgh",
            // The community string of a v1/v2c trap host has no keyword before it.
            "snmp-server host 10.0.0.5 version 2c Publ1cTr4p",
            "snmp-server host 10.0.0.5 informs version 2c public",
            "snmp-server host 10.0.0.5 public",
            "snmp-server host 10.0.0.5 vrf MGMT traps n0c-ro",
            // Junos's default: six characters, one change of case or class (read 2026-12-12).
            "pw: abcde1",
            "PW: abcdef",
            "pwd hunter2",
            "p/w Spring24",
            "pass Abc123",
            "Pass=abcdef1",
            "SIM pin: 4821",
            "creds root / calvin",
            "credentials: admin/admin",
            // Device logins: Dell iDRAC root/calvin, Lenovo XCC USERID/PASSW0RD, Supermicro
            // ADMIN/ADMIN (vendor pages read 2026-12-12), Proxmox's `root@pam`.
            "iDRAC root/calvin",
            "XCC USERID/PASSW0RD",
            "BMC ADMIN / ADMIN",
            "root@pam / Pr0xm0x!",
            "admin:Winter2026!",
            "web ui admin/admin",
            "passwords: Spring2025",
            "Passwort: Sommer2024",
        ] {
            assert!(looks_like_credential_bare(line), "{line}");
        }
    }

    #[test]
    fn looks_like_credential_bare_reads_through_hidden_characters() {
        // A zero-width space joined `password` to its value; another split a 32-digit key.
        for line in [
            "password\u{200B}Summer2024!",
            "a1b2c3d4e5f6a1b2\u{200B}c3d4e5f6a1b2c3d4",
            "pw\u{2060}Winter2026!",
            "pass\u{FEFF}: Winter2026!",
            "standby 1 authen\u{200D}tication hsrpPW",
            "p\u{00AD}w Winter2026!",
            "\u{202E}pw Winter2026!",
        ] {
            assert!(looks_like_credential_bare(line), "{line:?}");
        }
        // The prose hint reads them the same way.
        assert!(looks_like_credential(
            "a1b2c3d4e5f6a1b2\u{200B}c3d4e5f6a1b2c3d4"
        ));
        assert!(looks_like_credential("password\u{200B}: Summer2024!"));
        // A hidden character in ordinary text does not make it a credential.
        assert!(!looks_like_credential_bare("uplink\u{200B} to core-sw-2"));
    }

    #[test]
    fn looks_like_credential_hint_reads_typed_words_only_with_a_delimiter() {
        assert!(looks_like_credential("pw: Winter2026!"));
        assert!(looks_like_credential("pass= hunter2"));
        assert!(looks_like_credential("PIN: 4821"));
        assert!(looks_like_credential("credentials: admin/admin"));
        // Without the delimiter a typed note keeps reading clean, as ADR-0053 §5 wants.
        assert!(!looks_like_credential("pw reset is in the wiki"));
        assert!(!looks_like_credential("pass through to panel 3"));
        assert!(!looks_like_credential("Pass: 12, Fail: 0"));
        assert!(!looks_like_credential("pass: permit"));
        assert!(!looks_like_credential("Pin: 1 (TX+)"));
        assert!(!looks_like_credential("secrets: none"));
        assert!(!looks_like_credential("pin: Pin::At { x, y }"));
        assert!(!looks_like_credential("docker run -v \"$PWD\":/work:ro"));
    }

    /// The 2026-12-19 re-check of #517: a request body inside a quoted string (a load
    /// balancer's health monitor) carries a password as JSON or as a form, with its quotes
    /// escaped or not. The values are short, as a person sets them (CLAUDE.md rule 2).
    #[test]
    fn looks_like_credential_bare_catches_a_keyed_credential_in_a_request_body() {
        for line in [
            r#"    send "POST /login HTTP/1.1\r\n\r\n{\"user\":\"probe\",\"password\":\"Js77\"}""#,
            r#"{"user":"probe","password":"Js77"}"#,
            r#"{"client_secret": "CsX8"}"#,
            r#"    send "POST /token HTTP/1.1\r\n\r\n{\"client_secret\": \"CsX8\"}""#,
            r#"    send "POST /auth HTTP/1.0\r\n\r\nusername=probe&password=Fp55""#,
            r#"    send "POST /token HTTP/1.1\r\n\r\ngrant_type=client_credentials&client_secret=CsX8""#,
            r#"    send "GET /health?apikey=Ak9Q HTTP/1.1\r\n\r\n""#,
            r#"curl -d 'api_key=Ak9Q' https://example.net/x"#,
            r#"{'access_token': 'At5x'}"#,
        ] {
            assert!(looks_like_credential_bare(line), "{line}");
        }
    }

    #[test]
    fn a_keyed_shape_that_carries_no_credential_is_left() {
        for line in [
            r#"{"password":"<REDACTED:password>"}"#,
            "password=<REDACTED:password>&user=probe",
            r#"{"password": null, "token_type": "bearer"}"#,
            r#"{"password":""}"#,
            "password= is set below",
            "api_key_id=5 expires_in=3600",
            r#"recv "200 OK""#,
            // A test count is not a password (the final re-check of #517).
            "pass=0 fail=0 skip=2",
            r#"{"pass": 12, "fail": 0}"#,
        ] {
            assert!(!keyed_credential(line), "{line}");
        }
        for line in ["pass=0 fail=0 skip=2", r#"{"pass": 12, "fail": 0}"#] {
            assert!(!looks_like_credential(line), "{line}");
            assert!(!looks_like_credential_bare(line), "{line}");
        }
    }

    /// Every check a credential must meet: the prose check, the server's bare check, and the
    /// check the server runs again over gated text (#524's security round, L6).
    fn refused_everywhere(line: &str) {
        assert!(looks_like_credential(line), "prose: {line}");
        assert!(looks_like_credential_bare(line), "bare: {line}");
        assert!(looks_like_credential_after_gate(line), "after gate: {line}");
    }

    /// #519: the keyed shapes the final re-check of #517 left. Each value is short, as a person
    /// sets one (CLAUDE.md rule 2), and each line is one every check must refuse. Sources, read
    /// 2026-12-20: F5 Declarative Onboarding's authentication examples (`bindPassword`,
    /// `newPassword`), the AWS CLI's credentials file (`aws_secret_access_key = …`), RFC 3986
    /// §2.1 (percent-encoding), the HTML Living Standard's named character references, and RFC
    /// 6749 §4.4 (`client_secret`, `access_token`).
    #[test]
    fn keyed_credentials_519_are_caught_by_every_check() {
        for line in [
            // camelCase and compound keys
            r#"{"bindPassword": "pw1x"}"#,
            r#"{"newPassword":"Np7x","oldPassword":"Op7x"}"#,
            r#"{"accessToken":"At5x"}"#,
            r#"{"clientSecret":"Cs8x"}"#,
            r#"{"APIKey":"Ak9q"}"#,
            "secret_key=Sk9x",
            r#"{"private_key": "Pk9x"}"#,
            "aws_secret_access_key=wJx9",
            // spaces around `=`
            "aws_secret_access_key = wJx9",
            "password = Hunter22",
            "password = hunter",
            // percent and HTML encoding
            "password%3DHunter22",
            "username%3Dops%26password%3Dhunter",
            "password&#61;Hunter22",
            "password&#x3D;Hunter22",
            "&quot;password&quot;:&quot;Js77&quot;",
            "&lt;password&gt;Px77&lt;/password&gt;",
            // JavaScript keys without quotes, XML attributes and elements
            r#"{password: "Js77"}"#,
            r#"const cfg = { apiKey: 'Ak9q' };"#,
            r#"<user name="ops" password="Px77"/>"#,
            r#"<user name="ops" password = "Px77"/>"#,
            "<password>Px77</password>",
            "<ns:Password>px</ns:Password>",
            "<password><![CDATA[Px77]]></password>",
            r#"    send "POST /x HTTP/1.1\r\n\r\n<login><password>Px77</password></login>""#,
            // value rules
            "password=<Hunter22",
            r#"{"password":"<Hunter22"}"#,
            r#"{"password":"null"}"#,
            r#"{"password":"true"}"#,
            r#"{"password":"false"}"#,
        ] {
            refused_everywhere(line);
        }
    }

    /// #524's security round. Medium 1, a regression: reading `%26` as `&` made the value after
    /// `password=` empty, so the decoded reading is read beside the text, never instead of it.
    /// Medium 2: Basic credentials however short, on the server too. Medium 5: `+`, a JSON
    /// string's `\uXXXX`, numeric references, two layers, typographic quotes. 6 and L1, L2: keys
    /// the secret-word list names, dotted keys, an empty user, `pass=:calvin`, a value that starts
    /// with `&`. Sources as above, and RFC 7617 §2 (Basic), RFC 7235 §2.1 (`1*SP`), RFC 8259 §7
    /// (JSON escapes), the WHATWG URL Standard (`+` as a space), all read 2026-12-20.
    #[test]
    fn the_524_round_shapes_are_caught_by_every_check() {
        for line in [
            // 1
            "a=1&password=%26Zq93Ap!k7",
            "?password=%26Zq93Ap!k7",
            "a=1&token=%26ab12cd34ef",
            "a=1&apikey=%20abcdef012345",
            // 2
            "Authorization: Basic YWRtaW46SHVudGVyMjI=",
            "Authorization:Basic YTpi",
            "Basic  YTpi",
            "the probe sends (Basic YTpi).",
            r#"X-Auth: Basic b3A6UHc\r\n"#,
            r#"a \"b\" Basic Zq93Ap1abcdefg Basic YTpi"#,
            // 5
            "password+%3D+Hunter22",
            r#"{\u0022password\u0022:\u0022Js77\u0022}"#,
            r"password\u003dHunter22",
            "password%253DHunter22",
            "user=ops%250Apassword%253DHunter22",
            "&#60;password&#62;Px77&#60;/password&#62;",
            "&#x3c;password&#x3e;Px77&#x3c;/password&#x3e;",
            "&#039;password&#039;: &#039;Js77&#039;",
            "&amp;quot;password&amp;quot;:&amp;quot;Js77&amp;quot;",
            "\u{201C}password\u{201D}: \u{201C}Js77\u{201D}",
            // 6, L1, L2
            r#"{"db.password": "Dp77"}"#,
            r#"{"adminPW": "Ap77"}"#,
            r#"{"rootPw": "Rp77"}"#,
            r#"{"ldapBindPw": "Lb77"}"#,
            "bindpw=Bp77",
            r#"{"otpSeed": "Os77"}"#,
            "apitoken=At77",
            r#"{"snmpCommunity": "Pub1ic"}"#,
            "redis://:Pw77@cache.example.net:6379",
            "pass=:calvin",
            r#"{"clientSecret":"&Zq93"}"#,
            r#"{"password":"$ecret1"}"#,
            // The second round: R2-3, RFC 7617 §2.1's own UTF-8 example; R2-6, the prose check
            // reads what the bare one does. Three layers of percent-encoding (`%25253D`) are left
            // out: two is what a form inside a URL inside a form makes.
            "Authorization: Basic dGVzdDoxMjPCow==",
            r"password\x3dHunter22",
            "password%u003dHunter22",
            "password&#61Hunter22",
            "&ltpassword&gtPx77&lt/password&gt",
            // #524's third round: a `$` that only starts a value (R3-3), any number of leading
            // zeros, and Basic in Latin-1, which RFC 7617 §2 leaves open.
            "SMTP_PASS=$Zq93Apk7x",
            "apikey=$Zq93Apk7x",
            "db_pass=${Zq93Apk7x}",
            r#"{"passphrase":"${Zq93Apk7x}"}"#,
            r#"{"password":"$(echo Zq93Apk7x)"}"#,
            r#"{"password":"$(cat /run/pw)"}"#,
            "PGPASSWORD=$(printf Zq93Apk7x) psql",
            // #524's fourth round: only `$(cat PATH)` and `$(< PATH)` (R4-5), and only a name that
            // names a credential (R4-6).
            "PGPASSWORD=$(sshpass -p Zq93Ap ssh h) psql",
            "PGPASSWORD=$(/bin/echo Zq93Ap) psql",
            "PGPASSWORD=$(command echo Zq93Ap) psql",
            "PGPASSWORD=$(cat <<< Zq93Ap) psql",
            "PGPASSWORD=$(vault kv get -field=pw secret/pg) psql",
            "DB_PASS=$HUNTER_TWO_2024",
            "apikey=$SUPERADMIN",
            "apikey=${SUPERADMIN}",
            "PGPASSWORD=$PG_PASSx7 psql",
            "password&#0000061Hunter22",
            "password&#x000003dHunter22",
            "Authorization: Basic dGVzdDoxMjOj",
        ] {
            refused_everywhere(line);
        }
        // R2-FP: a shell expansion is where a value comes from, not the value (as before #519).
        for line in [
            "PGPASSWORD=$(cat /run/secrets/pg) pg_dump -h db fathom",
            r#"export PGPASSWORD="${PG_PASS}""#,
            "PGPASSWORD=$PG_PASS psql -h db",
            "PGPASSWORD=${PG_PASS}; psql",
            "PGPASSWORD=$(< /run/secrets/pg) psql",
        ] {
            assert!(!looks_like_credential(line), "prose: {line}");
            assert!(!looks_like_credential_bare(line), "bare: {line}");
        }
    }

    /// #519's widening and #524's leave the shapes that carry no credential: a key that only
    /// mentions one, JSON's bare `null`/`true`/`false` and a flag's `true`, the gate's own
    /// markers in every new form, a placeholder in a sentence, an empty or self-closing element,
    /// a key alone that only a qualifier makes a credential's, and code.
    #[test]
    fn keyed_shapes_519_that_carry_no_credential_are_left() {
        for line in [
            r#"{"tokenType": "bearer", "passwordPolicy": "strict"}"#,
            r#"{"password": null}"#,
            r#"{"password": true}"#,
            "save_password=true remember_token=false",
            r#"{"password":""}"#,
            "password= is set below",
            "password=<REDACTED:password>",
            "<password><REDACTED:password></password>",
            "<password><![CDATA[<REDACTED:password>]]></password>",
            "password = <REDACTED:password>",
            r#"{password: <REDACTED:password>}"#,
            r#"{password: "<REDACTED:password>"}"#,
            "set the password to <your password here> then commit",
            "set system login password <password> then commit",
            "<password/>",
            "<password></password>",
            "<password>   </password>",
            r#"{"key": "name", "md5": "d41d8cd9"}"#,
            "api_key_id=5 expires_in=3600",
            r#"let t = token::parse("x");"#,
            r#"pin: Pin::At { x, y }"#,
            r#"{"pass": 12, "fail": 0}"#,
            "pass=0 fail=0 skip=2",
        ] {
            assert!(!keyed_credential(line), "{line}");
        }
        for line in [
            "Basic auth only",
            "Basic connectivity to core",
            "C++ and C# are both taught",
        ] {
            assert!(!looks_like_credential(line), "prose: {line}");
            assert!(!looks_like_credential_bare(line), "bare: {line}");
        }
        // #524's fourth round, R4-4: a word that decodes to an empty user-id (`:` first) or a
        // user-id outside printable ASCII is not Basic credentials.
        for word in ["Options", "Only", "Og==", "gDpi"] {
            assert!(!basic_pair(word), "{word}");
        }
        for word in ["YTpi", "dGVzdDoxMjPCow==", "dGVzdDoxMjOj"] {
            assert!(basic_pair(word), "{word}");
        }
    }

    /// The final check of #524: `$( ` repeated made R4-5's search for the `)` read to the end of
    /// the line at every key, so 4 MiB took 85 s in the after-gate check. Each check must cost
    /// the line's length: four times the line may take at most eight times as long (a square
    /// would take sixteen). A ratio, not a bound in seconds, because the after-gate check reads a
    /// line in several forms and is slower per byte than a fixed bound allows on a busy runner.
    /// The keyed rule is also timed alone at 512 KB and 2 MiB, since the regression only shows
    /// at those sizes. Run from [`a_long_line_without_spaces_is_read_in_linear_time_by_both_checks`],
    /// after its own timings, not as a test of its own: run beside them, its seconds of work
    /// slowed theirs past their bound on CI.
    fn a_line_of_shell_openers_costs_its_length_in_every_check() {
        let once = |check: fn(&str) -> bool, text: &str| {
            let started = std::time::Instant::now();
            let _ = check(text);
            started.elapsed()
        };
        // Read again, up to three times, keeping the fastest of each, only while the bound fails:
        // on a machine running other tests, load that arrives during one run slowed it alone
        // (the 2 MiB run once took 8.2 times the 512 KB one in the parallel suite, and 4.0 times
        // alone), and the fastest run is the check's own cost. A square fails every time.
        let time = |check: fn(&str) -> bool, short: &str, long: &str| {
            let (mut a, mut b) = (once(check, short), once(check, long));
            for _ in 1..3 {
                if b < a * 8 {
                    break;
                }
                a = a.min(once(check, short));
                b = b.min(once(check, long));
            }
            (a, b)
        };
        let short = "PGPASSWORD=$( ".repeat(40_000 / 14);
        let long = "PGPASSWORD=$( ".repeat(160_000 / 14);
        for (name, check) in [
            ("prose", looks_like_credential as fn(&str) -> bool),
            ("bare", looks_like_credential_bare),
            ("after_gate", looks_like_credential_after_gate),
        ] {
            let (a, b) = time(check, &short, &long);
            assert!(
                b < a * 8,
                "{name}: 40 KB took {a:?} and 160 KB took {b:?}, more than linear"
            );
        }
        // The keyed rule alone, where the search was, at the sizes where a search that a fast
        // byte scan runs shows its square: 512 KB and 2 MiB.
        let short = "PGPASSWORD=$( ".repeat(512 * 1024 / 14);
        let long = "PGPASSWORD=$( ".repeat(2 * 1024 * 1024 / 14);
        let (a, b) = time(keyed_credential, &short, &long);
        assert!(
            b < a * 8,
            "keyed: 512 KB took {a:?} and 2 MiB took {b:?}, more than linear"
        );
    }

    /// #519 and #524: a long line with no spaces, made of one short unit, cost the older rules
    /// beside [`keyed_credential`] about a second unoptimised (`"token":` 20,000 times), and
    /// [`url_password`] the square of its length (`://` repeated: 32 s on 2 MB). Each check must
    /// cost a line's length: eight times the line (320 KB against 40 KB) may take at most sixteen
    /// times as long, where a square takes sixty-four, with a tenth of a second for a busy
    /// runner's noise. A ratio, not a bound in seconds: a bound of one second at 160 KB failed
    /// three times on CI's shared runners, for lines read here in a third of that (#524's final
    /// check), while it still tells the square from linear only by the margin a runner's load
    /// leaves. A bound of ten seconds stays, for a rule that turns slow without turning square.
    #[test]
    fn a_long_line_without_spaces_is_read_in_linear_time_by_both_checks() {
        let units = [
            "\"token\":",
            "apikey=<",
            "password=x&",
            "<password>",
            "%3D",
            "&#61;",
            "\\x",
            "a::",
            "%2525",
            "&amp;",
            "+",
            "\\u0026",
            "basic ",
            "://",
            "a://",
            "x@",
            "://x",
        ];
        let line =
            |unit: &str, len: usize, tail: &str| format!("{}{tail}", unit.repeat(len / unit.len()));
        let mut lines: Vec<(&str, &str)> = units.iter().map(|u| (*u, "")).collect();
        lines.push(("://", "a@b"));
        lines.push(("a://", "@b"));
        let once = |check: fn(&str) -> bool, text: &str| {
            let started = std::time::Instant::now();
            let _ = check(text);
            started.elapsed()
        };
        // Read again, up to three times, keeping the fastest of each, only while the bound fails:
        // in the parallel suite, load that arrived during one 320 KB run slowed it alone (`x@`:
        // 38 ms against 728 ms), and the fastest run is the check's own cost. A square fails
        // every time.
        let linear = |a: std::time::Duration, b: std::time::Duration| {
            b < a * 16 + std::time::Duration::from_millis(100)
                && b < std::time::Duration::from_secs(10)
        };
        let time = |check: fn(&str) -> bool, short: &str, long: &str| {
            let (mut a, mut b) = (once(check, short), once(check, long));
            for _ in 1..3 {
                if linear(a, b) {
                    break;
                }
                a = a.min(once(check, short));
                b = b.min(once(check, long));
            }
            (a, b)
        };
        for (unit, tail) in lines {
            let (short, long) = (line(unit, 40_000, tail), line(unit, 320_000, tail));
            for (name, check) in [
                ("prose", looks_like_credential as fn(&str) -> bool),
                ("bare", looks_like_credential_bare),
            ] {
                let (a, b) = time(check, &short, &long);
                assert!(
                    linear(a, b),
                    "{name}: `{unit}{tail}` over 40 KB took {a:?} and over 320 KB {b:?}"
                );
            }
        }
        a_line_of_shell_openers_costs_its_length_in_every_check();
    }

    /// The final re-check of #517: an escaped line break glued to the key once its backslashes
    /// were dropped (`\r\n\r\npassword=` read `rnrnpassword`), and the prose check (notes, plans,
    /// issues) now refuses a typed `password=…` too.
    #[test]
    fn a_keyed_credential_after_escaped_line_breaks_is_caught_by_both_checks() {
        for line in [
            r#"    send "POST /l HTTP/1.1\r\n\r\npassword=Zq93Ap""#,
            r#"send "GET /\tapikey=Ak9Q""#,
            "the lab box is password=changeme for now",
            r#"ltm monitor http /Common/m1 { defaults-from /Common/http send "POST /l\r\n\r\npassword=Zq93Ap" }"#,
        ] {
            assert!(looks_like_credential_bare(line), "bare: {line}");
            assert!(looks_like_credential(line), "prose: {line}");
        }
    }

    /// The final re-check of #517: reading every value to its end made a long run of keys cost
    /// the square of its length (`apikey=<` 20,000 times, 160 KB, took 14.5 s). It now reads
    /// each in about 20 ms, unoptimised; the bound is a second because CI runs every test binary
    /// at once on a shared runner (124 ms there once), and a second still tells linear from the
    /// square by more than ten times. (What the older rules beside it cost over such a line is
    /// unchanged by this, and is #519's.)
    #[test]
    fn a_long_run_of_keys_is_read_in_linear_time() {
        for unit in [
            "apikey=<",
            "password=x&",
            "\"token\":",
            "\\\"secret\\\": \\\"",
            "password=",
        ] {
            let text = unit.repeat(20_000);
            let started = std::time::Instant::now();
            let _ = keyed_credential(&text);
            let took = started.elapsed();
            assert!(
                took < std::time::Duration::from_secs(1),
                "{unit:?} x 20,000 took {took:?}"
            );
        }
    }

    #[test]
    fn looks_like_credential_bare_leaves_labels_and_lines_that_carry_none() {
        for line in [
            "pass through to patch panel 3",
            "pass-through panel B, port 12",
            "pass 2 of 3",
            "pin 1-2 crossed",
            "RJ45 pin 4 TX+",
            "admin/user VLANs",
            "root/branch office link",
            "cisco/meraki uplink",
            "Gi1/0/24 to core-sw-2 Te1/1/1",
            "aaa authentication login default group tacacs+ local",
            "authentication port-control auto",
            "authentication host-mode multi-auth",
            "ip ospf authentication message-digest",
            "standby 1 ip 10.0.0.1",
            "vrrp 1 priority 110",
            "snmp-server host 10.0.0.5 version 3 priv monitor",
            "snmp-server user",
            "console port on rear",
            "console to oob-sw-1 port 3",
            "login banner updated",
            "admin VLAN 99",
            "operator desk 4",
            "bypass relay on panel 2",
            "hop and therefore a derived-graph pass. Unresolved.",
            "the vault keeps passwords for every member",
            "credentials never kept",
            "admin/Ops handover",
            "passive optics in tray 2",
            "",
        ] {
            assert!(!looks_like_credential_bare(line), "{line}");
        }
    }
    #[test]
    fn looks_like_credential_bare_reads_every_combination_of_hidden_characters() {
        // The second attack round: two hidden characters, one joining and one separating, defeated
        // a reading that took them all out or made them all spaces.
        for line in [
            "pass\u{200B}word\u{200B}Summer2024!",
            "p\u{200B}w\u{200B}Winter2026!",
            "standby 1 authen\u{200B}tication\u{200B}hsrpPW",
            // Characters that draw nothing and are not whitespace.
            "password\u{2800}Summer2024!",
            "a1b2c3d4e5f6a1b2\u{2800}c3d4e5f6a1b2c3d4",
            "password\u{180B}Summer2024!",
            "password\u{17B5}Summer2024!",
            "password\u{1BCA0}Summer2024!",
            // Fullwidth forms read as the ASCII they show.
            "\u{FF50}\u{FF57} Winter2026!",
            "pw\u{FF1A}Winter2026!",
            // More hidden characters than any label needs.
            "u\u{200B}p\u{200B}l\u{200B}i\u{200B}n\u{200B}k",
        ] {
            assert!(looks_like_credential_bare(line), "{line:?}");
        }
        // An emoji's joiner and variation selector are part of it, not hidden text.
        assert!(!looks_like_credential_bare(
            "\u{1F468}\u{200D}\u{1F4BB} on call \u{2714}\u{FE0F} done \u{2764}\u{FE0F}"
        ));
    }

    #[test]
    fn looks_like_credential_bare_catches_the_second_rounds_near_neighbours() {
        for line in [
            // Factory passwords are plain words (Dell `calvin`, Cisco HSRP's `cisco`).
            "pass: calvin",
            "user: root pass: calvin",
            "pass: cisco",
            "user: admin pass: admin",
            "wifi pass: 12345678",
            "pass: Cisco-Lab",
            // Any user name beside a login word, or with a password no word could be.
            "console: netops / Winter2026!",
            "creds: netops / Winter2026!",
            "ssh netops/Winter2026!",
            // Every separator a person types.
            "admin/ Winter2026!",
            "admin /Winter2026!",
            "admin, Winter2026!",
            "admin - Winter2026!",
            "admin\\Winter2026!",
            "admin/password",
            "admin/1234",
            "admin / 1234",
            "root/calvin",
            "admin/admin",
            // Punctuation around a secret word, and the name after the password.
            "(password Winter2026!)",
            "password, Winter2026!",
            "**Password** Winter2026!",
            "enable password, cisco",
            "Winter2026! (console pw)",
            "Winter2026! is the password",
            "HSRP authentication cisco",
            "HSRP authentication: cisco",
            "standby 1 auth cisco",
            "PIN 4821",
            "passwords Spring2025 Summer2025",
            // Other vendors' lines. H3C: 1 to 8 plain characters (read 2026-12-12).
            "vrrp vrid 1 authentication-mode simple plain vrrpPW",
            "vrrp vrid 1 authentication-mode simple cipher vrrpPW",
            "snmp-server host 10.0.0.5 version v2c public",
            "snmp-server host 10.0.0.5 version 2 public",
            "snmpv3 user monitor auth sha Auth1234 priv aes Priv1234",
            "snmp-agent usm-user v3 monitor NETOPS simple authentication-mode sha Auth1234 privacy-mode aes128 Priv1234",
            "createUser monitor SHA Auth1234 AES Priv1234",
            "rocommunity public",
            "auth_pass 1111",
            "set auth-pwd Auth1234",
        ] {
            assert!(looks_like_credential_bare(line), "{line}");
        }
    }

    #[test]
    fn looks_like_credential_bare_leaves_the_second_rounds_real_labels() {
        for line in [
            // Pseudowires and a French main distribution panel.
            "PW 100 to PE2",
            "MPLS PW to site B",
            "2 PWs to PE1 over core",
            "PW: 100 (xconnect to PE2)",
            "MDP feed A, breaker 14",
            "fed from MDP 2 breaker 14",
            "P/W supply B",
            // Cable testers and trunks.
            "Fluke: PASS, Cat6A, 42m",
            "PASS Cat6A 42m",
            "Test result: Pass 0.42dB",
            "pass 10GbE to panel B",
            "pass VLAN10 through trunk",
            "Pass: 12, Fail: 0",
            "PASS: 100%",
            "pass: 4/4",
            // Pinouts.
            "pins: 1/2 TX, 3/6 RX",
            "Pins: 4/5 + 7/8 PoE",
            "Pin: 1:1 straight-through",
            // Ciphers and prose about authentication.
            "IPsec phase 1: encryption aes 256, sha256, group 14",
            "WPA2 encryption AES only",
            "VRRP authentication not configured",
            "HSRP standby group 1, no authentication configured",
            "Standby RADIUS server for 802.1X authentication on floor 2",
            // Pairs that are not logins.
            "ssh root@10.0.0.5:2222",
            "ssh admin@core-sw-1:22",
            "Cisco/C9300 uplink",
            "Cisco/ISR4451 to ISP",
            "console: cisco/juniper rollover cables in drawer",
            "SSH root/admin disabled per policy",
            "admin/mgmt VLAN 99, web UI on .1",
            "BMC admin / user roles",
            "operator:someone@example.com",
            "admin::verify",
            "Operator::counts_towards_quorum",
            "core-sw-1/Te1/1/1 to dist-2",
        ] {
            assert!(!looks_like_credential_bare(line), "{line}");
        }
    }

    #[test]
    fn looks_like_credential_reads_a_password_after_its_name_in_prose() {
        // PR #451's check of device docs: the prose form, which reads a doc's body, missed these.
        for line in [
            "enable password Hunter2!",
            "username admin secret Hunter2!",
            "snmp-server community Pub1icRW RW",
            "log in as admin with password Hunter2!",
            "password [[x:7K3MQ9ZP2WRT8VXN4HJC6BDF5A]]",
            "pw Winter2026!",
        ] {
            assert!(looks_like_credential(line), "{line}");
            assert!(looks_like_credential_bare(line), "{line}");
        }
        for line in [
            "password reset procedure documented in the wiki",
            "the key switch failed over",
            "community strings live in the vault",
            "PW 100 to PE2",
        ] {
            assert!(!looks_like_credential(line), "{line}");
        }
    }

    #[test]
    fn looks_like_credential_bare_catches_the_third_rounds_forms() {
        // The second attack round on this change: each read clean.
        for line in [
            "admin: Winter2026!",
            "root: calvin",
            "iDRAC root: calvin",
            "admin Winter2026!",
            "iDRAC root calvin",
            "admin\tWinter2026!",
            "login: admin Winter2026!",
            "username/password: netops/Winter2026!",
            "u/p: netops/Winter2026!",
            "user/pass netops/Winter2026!",
            "console pw cisco",
            "enable pw cisco",
            "iLO pw ABCD1234",
            "pw cisco123",
            "pw hunter22",
            "pswd: Winter2026!",
            "psw: Winter2026!",
            "sshpass -p Winter2026! ssh admin@10.0.0.5",
            "ipmitool -I lanplus -H 10.0.0.9 -U root -P calvin chassis status",
            "racadm -r 10.0.0.9 -u root -p calvin getsysinfo",
            "snmpwalk -v2c -c Pub1icRO 10.0.0.5",
            "curl -u netops:Winter2026! https://10.0.0.5/api",
            "ip nhrp authentication cisco",
            "trap2sink 10.0.0.5 Pub1icRO",
            "trapcommunity Pub1icRO",
            "snmp-agent target-host trap address udp-domain 10.0.0.5 params securityname Pub1icRO v2c",
            "ifconfig carp0 vhid 1 pass mekmitasdigoat 192.168.0.1",
            "snmpv3 monitor auth Auth1234 priv Priv1234",
            "set psksecret Winter2026!",
            // Characters outside the first set that draw nothing.
            "password\u{FFF0}Summer2024!",
            "password\u{1D159}Summer2024!",
            "password\u{13430}Summer2024!",
            // A joiner or soft hyphen between a name and its value, taken out.
            "password\u{00AD}Summer2024!",
            "password\u{200C}Summer2024!",
        ] {
            assert!(looks_like_credential_bare(line), "{line:?}");
        }
    }

    #[test]
    fn looks_like_credential_bare_leaves_the_third_rounds_real_labels() {
        for line in [
            "Admin - IDF2",
            "Admin - Floor2",
            "Admin, Rm204",
            "Admin/HR-2F",
            "Admin - VLAN99",
            "STP root - core-sw-1",
            "admin - fw-edge-1",
            "root / esxi-01",
            "Gi1/0/24 link test pass",
            "Port Gi1/0/12 pass",
            "Gi1/0/1-24 all pass",
            "Cat6a-UTP pass",
            "Core-sw-01 creds in vault",
            "Gi1/0/24 needs no password.",
            "PW Vlan100 to PE2",
            "PW Gi0/0/1 to PE2",
            "PW: PE1-PE2 vc 100",
            "MDP Room101 breaker 14",
            "MDP: Basement",
            "trunk pass Vlan10",
            "PASS: NEXT 4.2dB",
            "Fluke PASS Cat6a-UTP 90m",
            "uses pins 1236 only",
            "PoE mode B pins 4578",
            "pin: 1236",
            "VRRP authentication TBD",
            "VRRP authentication isn't configured",
            "VRRP auth - none",
            "standby PSU authentication label",
            "web UI on mgmt/vlan99",
            "SSH from mgmt/vlan99 only",
            "iLO to oob/sw-01",
            "IPMI shared LAN/eth0",
            "console: row/rack12",
            "user ports Gi/Te1-4",
            "Credentials: stored in the vault",
            "Credentials: handed over to site contact",
            "Passwords: rotated 2026-11",
            "pw: same as before",
            "no password, VLAN10 only",
            "replaced the key, sw-core-01 back up",
            "door key, Rack12",
            "run pwd to check dir",
            "cd /srv && pwd && ls",
            "passcode lock on rack",
            "snmp-server host 10.0.0.5 unreachable",
            "rocommunity removed from all hosts",
            "auth_pass rotated",
            "ssh -p 2222 admin@10.0.0.5",
            "ipmitool -p 623 -H 10.0.0.9 sensor list",
            // Ordinary writing with characters that only join or mark.
            "\u{0633}\u{0648}\u{0626}\u{06CC}\u{0686} \u{0637}\u{0628}\u{0642}\u{0647}\u{200C}\u{06CC} \u{062F}\u{0648}\u{0645} \u{0645}\u{06CC}\u{200C}\u{0631}\u{0648}\u{062F} \u{06A9}\u{0627}\u{0628}\u{0644}\u{200C}\u{0647}\u{0627} \u{0628}\u{0631}\u{0686}\u{0633}\u{0628}\u{200C}\u{06AF}\u{0630}\u{0627}\u{0631}\u{06CC} \u{0634}\u{062F}\u{0647}\u{200C}\u{0627}\u{0646}\u{062F}",
            "uplink\u{AD}port to core\u{AD}switch in the com\u{AD}mu\u{AD}ni\u{AD}ca\u{AD}tions room",
            "1\u{FE0F}\u{20E3} rack 2\u{FE0F}\u{20E3} patch 3\u{FE0F}\u{20E3} test 4\u{FE0F}\u{20E3} label 5\u{FE0F}\u{20E3} done",
            "\u{200E}Rack 4\u{200E} \u{200E}port 12\u{200E} \u{200E}done",
            "key\u{AD}board tray, rack 4",
        ] {
            assert!(!looks_like_credential_bare(line), "{line:?}");
        }
    }

    #[test]
    fn both_checks_catch_short_passwords_typed_into_a_description() {
        // Found 2026-12-12 in pfSense and OPNsense `descr` fields and XML comments. People use
        // four-character passwords, so the tests do.
        for line in [
            "WAN pppoe pw Pp4q",
            "guest wifi pw Gw4k",
            "wifi:Wq3zKEY",
            "wlan: Wq3zKEY",
            "<!-- old root pw Cm4z -->",
            "pwd Pp4q",
            "pass Pp4q",
            "psk Gw4k",
            "key Gw4k",
            "PSK: Gw4k!",
            "guest wifi pw is Gw4k",
            "guest wifi pw - Gw4k",
            "<!-- WAN pppoe pw Pp4q-->",
            "wifi: Summer2024x",
        ] {
            assert!(looks_like_credential(line), "{line}");
            assert!(looks_like_credential_bare(line), "{line}");
        }
    }

    #[test]
    fn a_sentence_word_never_hides_a_first_hop_key() {
        // The attack round on 2026-12-12: adding sentence words to `PROSE_VALUES` hid these from
        // the bare check and from blockcfg, and a device takes each (HSRP text up to 8 characters).
        for line in [
            "standby 1 authentication only",
            "vrrp 1 authentication also",
            "ip nhrp authentication with",
            "auth_pass only",
            "rocommunity the",
            "snmp-server host 10.0.0.5 only",
            "cpwd none",
            "cpwd unknown",
        ] {
            assert!(looks_like_credential_bare(line), "{line}");
        }
    }

    #[test]
    fn the_bare_check_catches_snmpv3_passwords_after_their_own_words() {
        // TP-Link's own example (`cpwd 11111`, 1 to 16 characters) and EdgeSwitch's 1-character
        // minimum: see `snmp_key_word` for both sources. Copied without the `snmp-server user` head.
        for line in [
            "cpwd Ab12cd35",
            "auth-sha Au12cd34 priv-des Pr12cd34",
            "snmp-server user admin local group2 smode v3 slev authPriv cmode MD5 cpwd 11111 emode DES epwd 22222",
            "cpwd 11111",
            "epwd 22222",
            "auth-sha a priv-des b",
            "snmp-server user u1 grp1 auth-md5 x",
            "auth-sha256 Ab1x priv-aes128 Cd2y",
            "auth-sha-key 0123456789abcdef0123456789abcdef0123456789abcdef",
        ] {
            assert!(looks_like_credential_bare(line), "{line}");
        }
        // A strong password after the word is caught in a note too.
        assert!(looks_like_credential("cpwd Ab12cd35"));
        assert!(looks_like_credential("auth-sha Au12cd34"));
    }

    #[test]
    fn the_new_words_leave_sentences_and_labels_alone() {
        for line in [
            "auth-sha for v3 users",
            "priv-des not supported here",
            "SNMPv3 auth-sha priv-aes128 on all switches",
            "auth-sha256 preferred",
            "esp auth-sha1 enc-aes128",
            "use auth-sha and priv-des on every switch",
            "wifi: Office5G",
            "wifi: on",
            "wifi: 2.4GHz",
            "wifi: Guest",
            "wlan: 802.11ax",
            "wifi Guest4k",
            "PASS Cat6A",
            "PW Vlan100 to PE2",
            "pass PP4",
            "patch PP4 to Rack4b",
            "pass in on em0",
            "the pw is in the vault",
            "pw: see vault",
        ] {
            assert!(!looks_like_credential_bare(line), "{line}");
            assert!(!looks_like_credential(line), "{line}");
        }
        // All lower case after `pass` or `key` is a pf rule or prose to the note check; the bare
        // check still reads it.
        for line in ["pass inet6 proto icmp6", "key mgmt2", "pass test1"] {
            assert!(!looks_like_credential(line), "{line}");
        }
        // The attack round's labels and sentences, read clean by the note check.
        for line in [
            "PW Core1 to Edge2",
            "PW Pe1a to Pe2b",
            "uplink pass Sw1a to Sw1b",
            "Pass IPv6 ICMP",
            "pass IPv4 to LAN",
            "IPsec psk IKEv2 to HQ",
            "cabinet key No.4 is in the key safe",
            "door key Rm101A",
            "rack keys Box3",
            "wifi: Guest2",
            "wifi: ap-lobby-01",
            "WLAN: wlc01 mgmt",
            "wifi: ath0_wlan0",
            "wifi: igb2.30",
            "Guest wifi: opt3",
            "wifi: U6-Pro",
            "wifi: ch36 80MHz",
            "wifi: IoT-2.4",
            "wifi: mesh1",
            "wifi: -65dBm",
            "wifi: PoE+ ports 1-8",
        ] {
            assert!(!looks_like_credential(line), "{line}");
        }
        // `cpwd` means nothing but the password, so the bare check reads any word after it, as it
        // reads any word after `password`.
        assert!(looks_like_credential_bare("cpwd is the auth password"));
    }

    #[test]
    fn the_credential_checks_cost_the_length_of_a_long_line_not_its_square() {
        // The second attack round: 160 KB took four seconds, and a 25 MiB line would have taken a
        // day. This times every shape at one length and at four times it. Linear cost grows about
        // four times; quadratic, sixteen. Comparing the two keeps the test about the shape of the
        // cost, not about how fast the machine running it is.
        fn run(n: usize) -> std::time::Duration {
            let started = std::time::Instant::now();
            for text in [
                "a=".repeat(4 * n),
                "a ".repeat(4 * n),
                format!("{}\u{200B}", "a ".repeat(4 * n)),
                "admin/x ".repeat(n),
                "snmp-server host ".repeat(n),
                "vrrp authentication ".repeat(n),
                // The second round: each `auth` looked back over every `vrrp` before it.
                "vrrp a a a auth ".repeat(n),
                format!(
                    "\u{200B}\u{200B}\u{200B}\u{200B}{}",
                    "vrrp 1 auth not ".repeat(n)
                ),
                // This change's rules: a short value, a link, a comment's close, a Wi-Fi label.
                "pw is Pp4q --> ".repeat(n),
                "PW Pe1a to ".repeat(n),
                "wifi:Wq3zKEY auth-sha sha256 ".repeat(n),
            ] {
                let _ = looks_like_credential_bare(&text);
                let _ = looks_like_credential(&text);
            }
            // The check over a gated line: markers in a row, device words after one, names
            // before one, glued markers, pairs.
            for text in [
                "<REDACTED:password> ".repeat(2 * n),
                format!("secret {}", "<REDACTED:password> RO view v ".repeat(n)),
                "authentication md5 key-string 7 <REDACTED:password> ".repeat(n),
                "<REDACTED:password><REDACTED:psk>x".repeat(n),
                "password=<REDACTED:password> group=full ".repeat(n),
                format!("enable secret {}Pp4q", "<REDACTED:password> 10 ".repeat(n)),
            ] {
                let _ = looks_like_credential_after_gate(&text);
            }
            started.elapsed()
        }
        let short = run(1_500);
        let long = run(6_000);
        assert!(
            long < short * 8,
            "four times the length took {:.1} times as long ({short:?}, then {long:?})",
            long.as_secs_f64() / short.as_secs_f64()
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod named_value_tests {
    use super::*;

    /// #525: a credential whose name is in one field and its value in another, on one line, in
    /// XML, JSON, CloudFormation's parameters and YAML's flow form, is refused by every check.
    #[test]
    fn a_name_value_pair_on_one_line_is_refused_by_every_check() {
        for line in [
            r#"<property name="password" value="Px77"/>"#,
            r#"<add key="ApiKey" value="Ak9qZ"/>"#,
            r#"{"name": "api_key", "value": "Ak9q"}"#,
            r#"{"name":"API_TOKEN","value":"Tk3m9"}"#,
            r#"{"value": "Ak9q", "name": "client_secret"}"#,
            r#"{"ParameterKey": "DbPassword", "ParameterValue": "Pw77"}"#,
            "- {name: DB_PASSWORD, value: Hunter22}",
            r#"{"Key": "SMTP_PASS", "Value": "Sm7tp"}"#,
        ] {
            assert!(looks_like_credential(line), "prose: {line}");
            assert!(looks_like_credential_bare(line), "bare: {line}");
            assert!(looks_like_credential_after_gate(line), "after gate: {line}");
        }
    }

    /// The pairs that carry no credential: a name that only mentions one, an empty, marked,
    /// placeholder or shell-sourced value, and the gate's own marker.
    #[test]
    fn a_name_value_pair_that_carries_no_credential_is_left() {
        for line in [
            r#"{"name": "password_policy", "value": "strict"}"#,
            r#"{"name": "token_ttl", "value": "3600"}"#,
            r#"{"name": "username", "value": "ops"}"#,
            r#"{"name": "password", "value": ""}"#,
            r#"<property name="password" value="<REDACTED:password>"/>"#,
            r#"{"name": "DB_HOST", "value": "db.example.net"}"#,
        ] {
            assert!(!named_value(line), "{line}");
        }
    }

    /// Over two lines, as a Kubernetes `env` list (Kubernetes, "Define Environment Variables
    /// for a Container", read 2026-12-21) and pretty-printed JSON write it: the value line is
    /// refused, in either order, and a value sourced elsewhere (`valueFrom`) or a name that
    /// names none is not.
    #[test]
    fn a_name_value_pair_over_two_lines_is_read_together() {
        let across =
            |prev: &str, line: &str, next: &str| named_value_across(Some(prev), line, Some(next));
        assert!(across(
            "    - name: DB_PASSWORD",
            "      value: Hunter22",
            "    - name: X"
        ));
        // The next item's name is not this value's.
        assert!(!across(
            "    - name: DB_HOST",
            "      value: db.example.net",
            "    - name: DB_PASSWORD"
        ));
        assert!(across(
            "  \"name\": \"api_key\",",
            "  \"value\": \"Ak9q\"",
            "}"
        ));
        assert!(across(
            "{",
            "  \"value\": \"Ak9q\",",
            "  \"name\": \"client_secret\""
        ));
        assert!(!across(
            "    - name: DEMO_GREETING",
            "      value: \"Hello\"",
            ""
        ));
        assert!(!across(
            "    - name: DB_PASSWORD",
            "      valueFrom:",
            "        secretKeyRef:"
        ));
        assert!(!across("    - name: DB_PASSWORD", "      value: \"\"", ""));
    }
}
