//! A capture the gate has redacted is not refused again for its markers (2026-12-12). The server
//! re-checks every stored capture line by line (`fathom-workspace` `credential_line`, bare), and
//! the device reader does the same (`device_reading::gate_lines`). Both read the gate's own
//! `<REDACTED:label>` as text, so `enable secret <REDACTED:password>` was refused on every
//! platform. Both now call `looks_like_credential_after_gate`. This drives one paste per front end
//! through its own reader, at real lengths (CLAUDE.md rule 2), and checks the stored capture.

use std::path::{Path, PathBuf};

use fathom_ingest::dict::Dictionary;
use fathom_ingest::redact::{looks_like_credential_after_gate, looks_like_credential_bare};

fn dict(platform: &str) -> Dictionary {
    let root: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate lives two levels under the repo root")
        .to_path_buf();
    Dictionary::load_platform(&root, platform).expect("ships")
}

type Reader =
    fn(&[u8], &Dictionary) -> Result<fathom_ingest::IngestOutput, fathom_ingest::IngestRefusal>;

fn pastes() -> Vec<(&'static str, Reader, String, &'static [&'static str])> {
    vec![
        (
            "junos-srx",
            fathom_ingest::ingest,
            "set system root-authentication encrypted-password \"$6$rounds=5000$saltEX01$odJFCrnl2edlBDdz1C5Jau2RJtBRnlWmTSHf6pWkLUyifDLkDmWJ6UuVTAIjvFu7WICPhDeOZIiBOB/Y6sHrFH\"\n\
             set snmp community R3adOnlyCommunity2026 authorization read-only\n\
             set security ike policy IKE-POL pre-shared-key ascii-text \"$9$Hk5FCtu0IcSeKMwYgaJUH.PQ\"\n"
                .to_owned(),
            &["odJFCrnl2edlBDdz1C5", "R3adOnlyCommunity2026", "Hk5FCtu0IcSeK"],
        ),
        (
            "edgeos",
            fathom_ingest::ingest,
            "set system login user admin authentication plaintext-password Correct-Horse-Battery-2026\n"
                .to_owned(),
            &["Correct-Horse-Battery-2026"],
        ),
        (
            "eos",
            fathom_ingest::blockcfg::ingest_eos,
            "username admin privilege 15 secret 0 Hunter2x!\nsnmp-server community Pub1icRW ro\n"
                .to_owned(),
            &["Hunter2x!", "Pub1icRW"],
        ),
        (
            "unifi-sw",
            fathom_ingest::blockcfg::ingest_unifi,
            "username \"admin\" password Abcd1234x level 15\n\
             snmp-server community \"Pub1ic\" ro\n\
             snmp-server user u1 grp1 auth-sha AuthPass1 priv-des PrivPass1\n"
                .to_owned(),
            &["Abcd1234x", "Pub1ic", "AuthPass1", "PrivPass1"],
        ),
        (
            "omada-sw",
            fathom_ingest::blockcfg::ingest_blockcfg,
            "!T2600G-28TS\n#\n\
             user name ops privilege operator password 0 Qz7#pw\n\
             enable password 0 abc123\n\
             snmp-server community x read-only\n\
             snmp-server user ops local grp smode v3 slev authPriv cmode SHA cpwd Abc12345 emode DES epwd Def67890\n\
             tacacs-server host 192.0.2.6 port 49 timeout 5 key 0 TacK3y\n#\n"
                .to_owned(),
            &["Qz7#pw", "abc123", "Abc12345", "Def67890", "TacK3y"],
        ),
        (
            "routeros",
            fathom_ingest::routeros::ingest_routeros,
            "/snmp community\nset [ find default=yes ] name=R3adOnlyHome\n\
             add name=v3 authentication-password=AuthPass1 encryption-password=PrivPass1 security=private\n\
             /user\nadd name=admin password=Correct-Horse-Admin-26 group=full\n\
             /ppp secret\nadd name=vpn password=Vpn4Pass7x service=l2tp\n\
             /interface pppoe-client\nadd name=pppoe-out1 password=Isp4Pass9 user=me@isp interface=ether1\n\
             /interface wireless security-profiles\nadd name=home mode=dynamic-keys wpa2-pre-shared-key=HomeWifi2026x\n"
                .to_owned(),
            &["R3adOnlyHome", "Correct-Horse-Admin-26", "AuthPass1", "PrivPass1", "Vpn4Pass7x", "Isp4Pass9", "HomeWifi2026x"],
        ),
        (
            "pfsense",
            fathom_ingest::xml::ingest_xml,
            "<?xml version=\"1.0\"?>\n<pfsense>\n<snmpd>\n<rocommunity>R3adOnlyHome</rocommunity>\n</snmpd>\n\
             <system>\n<user>\n<name>admin</name>\n<bcrypt-hash>$2y$10$AMCpA.Z.RNaferLp1yzFq.BvaGgfqaJKtQug7OErbocyNagsEK6xW</bcrypt-hash>\n</user>\n</system>\n</pfsense>\n"
                .to_owned(),
            &["R3adOnlyHome", "AMCpA.Z.RNaferLp1yzFq"],
        ),
        (
            "opnsense",
            fathom_ingest::xml::ingest_xml,
            "<?xml version=\"1.0\"?>\n<opnsense>\n<OPNsense>\n<IPsec>\n<preSharedKeys>\n\
             <preSharedKey uuid=\"Correct-Horse-Site-To-Site-Key-99\">\n<ident>192.0.2.1</ident>\n\
             <Key>Correct-Horse-Site-To-Site-Key-99</Key>\n</preSharedKey>\n</preSharedKeys>\n</IPsec>\n</OPNsense>\n</opnsense>\n"
                .to_owned(),
            &["Correct-Horse-Site-To-Site-Key-99"],
        ),
        (
            "bigip",
            fathom_ingest::bigip::ingest_bigip,
            "auth user ops1 {\n    encrypted-password Ops1Pass\n}\n\
             auth radius-server r1 {\n    secret RadK3y\n}\n\
             sys snmp {\n    communities {\n        c1 {\n            community-name Pub1ic\n        }\n    }\n}\n"
                .to_owned(),
            &["Ops1Pass", "RadK3y", "Pub1ic"],
        ),
    ]
}

/// The server's own check (`looks_like_credential_bare`, which `find_credential` asks) refuses every
/// BIG-IP credential line, as tmsh prints it, that reaches it un-gated: the second wall behind the
/// browser's gate (CLAUDE.md rule 4).
#[test]
fn a_bigip_credential_that_arrives_ungated_is_refused() {
    for line in [
        "    encrypted-password $6$Rk3vQm1x$Y2l0aGlzaXNub3Rh.zJSGIy2z3SRqlAQDzojXYNoxz72gnbwWkEQ/sOvvap8SOq9bUPedUxvRqL4s0qWwlm63A",
        // A Secure Vault cryptogram under a word that names nothing (2026-12-19 review).
        "            value $M$Kd$U3ludGhWYXVsdE9ubHk=",
        "            data $M$Ti$Jh/EsK9GLFOp02s5m8kgjg==",
        "    secret $M$Ti$Jh/EsK9GLFOp02s5m8kgjg==",
        "    bind-pw $M$Lp$U3ludGhMZGFwQmluZA==",
        "            community-name Pub1ic",
        "            auth-password Au12cd34",
        "            privacy-password Pr12cd34",
        "            community Pub1ic",
        "            passphrase Ab12cd35",
        "    preshared-key-encrypted $M$As$U3ludGhQc2s=",
        "    password Ab12cd35",
        "modify auth user ops1 password Ops1Clear",
    ] {
        assert!(looks_like_credential_bare(line), "{line}");
    }
}

#[test]
fn a_redacted_capture_reads_clean_after_the_gate() {
    let mut refused_before = 0;
    for (platform, read, paste, secrets) in pastes() {
        let out = read(paste.as_bytes(), &dict(platform)).expect("within the caps");
        let text = out.capture.text();
        for s in secrets {
            assert!(!text.contains(s), "{platform}: {s} survived:\n{text}");
        }
        // Some readers quarantine a whole line (`<word> <word>`) rather than mark a value.
        let marked = text.contains("<REDACTED:");
        for line in text.lines() {
            assert!(
                !looks_like_credential_after_gate(line),
                "{platform}: a redacted line is still refused: {line:?}\n{text}"
            );
        }
        // What the server refused before: a marker read as a word.
        if marked {
            refused_before += text
                .lines()
                .filter(|l| looks_like_credential_bare(l))
                .count();
        }
    }
    // Without the helper these captures were refused; if none was, this test proves nothing.
    assert!(refused_before >= 5, "{refused_before}");
}

#[test]
fn a_password_typed_beside_a_marker_is_still_refused() {
    for line in [
        "enable secret <REDACTED:password> Pp4q",
        "enable secret <REDACTED:password>Pp4q",
        "username admin secret 9 <REDACTED:password> hunter2",
        "snmp-server community <REDACTED:snmp-community> Pub1icRW RO",
        "snmp-server community <REDACTED:snmp-community> Pp4q RO",
        "crypto isakmp key <REDACTED:psk> Sh4r3dKey address 192.0.2.1",
        "<preSharedKey uuid=\"<REDACTED:unknown>Pp4q\">",
        "<preSharedKey uuid=\"<REDACTED:unknown>\"> Pp4q",
        "snmp-server user u g v3 auth sha <REDACTED:password> priv aes 128 Pr1vPass",
        // Look-alikes are text.
        "enable secret <REDACTED:Hunter2>",
        "enable secret <redacted:password>",
        "enable secret <REDACTED:password >",
        "<preSharedKey uuid=\"<REDACTED:Hunter2>\">",
        // The second attack round (2026-12-12): a device word, a second marker or a positional
        // marker between the name and a typed value.
        "enable secret <REDACTED:password> RO Pp4q",
        "enable secret <REDACTED:password> <REDACTED:password> Pp4q",
        "enable secret <REDACTED:password> timeout Hunter2x",
        "enable secret <REDACTED:password> su cisco123",
        "enable secret <REDACTED:password> view Pp4q",
        "username <REDACTED:unknown> privilege 15 secret 0 Hunter2x!",
        "tacacs-server host <REDACTED:unknown> port 49 timeout 5 key 0 TacK3y",
        // A typed value before a marker, glued to an `=`.
        "enable secret Pp4q= <REDACTED:password>",
        "add name=v3 authentication-password=AuthPass1 encryption-password=<REDACTED:password>",
        "<user password=\"Pp4q\" uuid=\"<REDACTED:unknown>\">",
        "iDRAC root/calvin <REDACTED:unknown>",
        "add name=admin password=<REDACTED:password> Pp4q",
        "<Key><REDACTED:psk></Key> Pp4q",
        // Text glued to a marker is text.
        "enable secret <REDACTED:password>!@#$%",
        "enable secret <REDACTED:password>x<REDACTED:password>",
        "enable secret <REDACTED:password> 0 Pp4q",
        "ntp authentication-key 1 md5 <REDACTED:password> Pp4q",
        "neighbor 192.0.2.1 password <REDACTED:password> Pp4q",
        "snmp-server community <REDACTED:snmp-community> RO 10 Pp4q",
        "<password><REDACTED:password></password> Pp4q",
        "key: <REDACTED:password> Pp4q",
        "wifi: <REDACTED:psk> Gw4k",
        // The director's check of #476 (2026-12-12): a number only where the form takes one, an
        // argument word only with the argument its form takes, judged as a secret, and an
        // unnamed marker that leaves every later word where it stands.
        "enable secret <REDACTED:password> 12345678",
        "psk <REDACTED:psk> 87654321",
        "pre-shared-key <REDACTED:psk> 0 12345678",
        "pre-shared-key <REDACTED:psk> deadbeef:cafe1234",
        "snmp-server community <REDACTED:snmp-community> 12345678",
        "snmp-server community <REDACTED:snmp-community> RO P@ssword",
        "snmp-server community <REDACTED:snmp-community> RO hunter2",
        "snmp-server community <REDACTED:snmp-community> view hunter2 RO",
        "crypto isakmp key <REDACTED:psk> hostname hunter2",
        "crypto isakmp key <REDACTED:psk> vrf hunter2",
        "crypto isakmp key <REDACTED:psk> address 192.0.2.1 hunter2",
        "ntp authentication-key 1 md5 <REDACTED:password> 12345678",
        "tacacs-server host 192.0.2.6 key <REDACTED:tacacs-key> timeout 12345678",
        "snmp-server host <REDACTED:unknown> version 2c Pub1ic",
        "snmp-server host <REDACTED:unknown> Pub1ic",
        // `<REDACTED>` is a marker of the same grammar: a value typed beside it is still read.
        "enable secret <REDACTED> Pp4q",
        // The director's re-check (2026-12-12): an unnamed marker must not become the community
        // or hide the keys after it, and an argument word only after the statements that take it,
        // with no digit in a name.
        "snmp-server host 192.0.2.1 <REDACTED:unknown> Pub1ic",
        "snmp-server host 192.0.2.1 version 2c <REDACTED:unknown> Pub1ic",
        "snmp-server host 192.0.2.1 traps version 2c <REDACTED:unknown> Pub1ic",
        "snmp-server host 192.0.2.1 informs version 2c <REDACTED:unknown> Pub1ic",
        "snmp-server <REDACTED> user u1 grp1 v3 auth sha AuthPass1 priv aes 128 PrivPass1",
        "enable secret <REDACTED:password> RO 12345678",
        "psk <REDACTED:psk> access 87654321",
        "snmp-server community <REDACTED:snmp-community> RO PASSWORD2026",
        "snmp-server community <REDACTED:snmp-community> view HUNTER22 RO",
        "snmp-server community <REDACTED:snmp-community> RO 12345678",
        "tacacs-server key <REDACTED:tacacs-key> port 49",
    ] {
        assert!(looks_like_credential_after_gate(line), "{line}");
    }
}

#[test]
fn the_three_forms_and_an_attribute_read_clean() {
    for line in [
        "enable secret <REDACTED:password>",
        "enable secret 5 <REDACTED:password>",
        "snmp-server community <REDACTED:snmp-community> RO",
        "snmp-server community <REDACTED:snmp-community> RW 10",
        "<preSharedKey uuid=\"<REDACTED:unknown>\">",
        "crypto isakmp key <REDACTED:psk> address 192.0.2.1",
        "snmp-server user u g v3 auth sha <REDACTED:password> priv aes 128 <REDACTED:password>",
        "snmp-server host 192.0.2.1 version 2c <REDACTED:snmp-community> udp-port 162",
        "tacacs-server host 192.0.2.6 key 7 <REDACTED:tacacs-key>",
        "snmp-server community <REDACTED:snmp-community> view RO-VIEW RO 10",
        "snmp-server community <REDACTED:snmp-community> RO SNMP-ACL",
        "username <REDACTED:unknown> privilege 15 secret 5 <REDACTED:password>",
        "radius-server host 192.0.2.7 auth-port 1812 acct-port 1813 key 7 <REDACTED:password>",
        "set security ike policy IKE-POL pre-shared-key ascii-text \"<REDACTED:psk>\"",
        "pre-shared-key ascii-text \"<REDACTED:psk>\"; ## SECRET-DATA",
        "add name=admin password=<REDACTED:password> group=full",
        "add name=vpn password=<REDACTED:password> service=l2tp",
        "add name=pppoe-out1 password=<REDACTED:password> user=me@isp interface=ether1",
        "add name=peer secret=<REDACTED:password> preshared-key=<REDACTED:psk>",
        "add name=home wpa2-pre-shared-key=<REDACTED:psk>",
        "<rocommunity><REDACTED:snmp-community></rocommunity>",
        "<Key><REDACTED:psk></Key>",
        // Words a device writes between a secret's name and its value, or after it.
        "ntp authentication-key 1 md5 <REDACTED:password> 7",
        "ip ospf message-digest-key 1 md5 7 <REDACTED:password>",
        "standby 1 authentication md5 key-string 7 <REDACTED:password>",
        "wpa-psk ascii 8 <REDACTED:psk>",
        "set snmp community <REDACTED:snmp-community> authorization read-only",
        "set protocols ospf area 0 interface ge-0/0/0 authentication md5 1 key \"<REDACTED:password>\"",
        "crypto isakmp key <REDACTED:psk> address ipv6 2001:db8::1/128",
        " pre-shared-key local <REDACTED:psk>",
        "<user name=\"admin\" password=\"<REDACTED:password>\"/>",
        "\"password\": \"<REDACTED:password>\",",
        "snmp-server community <REDACTED:snmp-community> RO SNMP-ACL",
        "snmp-server community <REDACTED:snmp-community> RW 1300",
        "set snmp community <REDACTED:snmp-community> clients 192.0.2.0/24",
        "crypto isakmp key 6 <REDACTED:psk> address 192.0.2.1 255.255.255.255 no-xauth",
        "crypto isakmp key <REDACTED:psk> ipv6 2001:db8::1/128",
        "tacacs-server host 192.0.2.6 key <REDACTED:tacacs-key> timeout 5",
        "username <REDACTED:unknown> privilege 15 secret 9 <REDACTED:password>",
        "enable secret <REDACTED>",
        "set snmp trap-group <REDACTED:snmp-community> <REDACTED:unknown> 192.0.2.20",
        "set snmp trap-group <REDACTED:snmp-community> targets 192.0.2.20",
        "snmp-server user ops local grp smode v3 slev authPriv cmode SHA cpwd <REDACTED:password> emode DES epwd <REDACTED:password>",
        "set system root-authentication encrypted-password \"<REDACTED>\"",
    ] {
        assert!(!looks_like_credential_after_gate(line), "{line}");
    }
}

#[test]
fn an_unnamed_marker_leaves_the_words_after_it_where_they_stand() {
    // The line without the marker is refused, so the line with it must be.
    assert!(looks_like_credential_bare(
        "snmp-server host 192.0.2.1 version 2c Pub1ic"
    ));
    assert!(looks_like_credential_after_gate(
        "snmp-server host <REDACTED:unknown> version 2c Pub1ic"
    ));
}

/// Every checked-in fixture through its reader (the gate), then the after-gate check: a capture the
/// gate stored is never refused for what the gate left in it (2026-12-12, the director's re-check:
/// the Junos branch fixture's `trap-group … targets` line was).
#[test]
fn every_fixture_reads_clean_after_the_gate() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).expect("the fixtures are checked in") {
        let path = entry.expect("a fixture").path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_owned();
        let (platform, read): (&str, Reader) = if name.starts_with("junos-srx") {
            ("junos-srx", fathom_ingest::ingest)
        } else if name.starts_with("opnsense") && name.ends_with(".csv") {
            ("opnsense", fathom_ingest::csv::ingest_csv)
        } else if name.starts_with("bigip") {
            ("bigip", fathom_ingest::bigip::ingest_bigip)
        } else {
            panic!("{name}: a fixture with no reader named here; add it");
        };
        let paste = std::fs::read(&path).expect("reads");
        let out = read(&paste, &dict(platform)).expect("within the caps");
        for line in out.capture.text().lines() {
            assert!(
                !looks_like_credential_after_gate(line),
                "{name}: a gated line is refused: {line:?}"
            );
        }
        seen += 1;
    }
    assert!(seen >= 4, "{seen}");
}

/// Every marker form the gate's grammar reads: each label's, and `<REDACTED>`.
const MARKERS: [&str; 7] = [
    "<REDACTED:psk>",
    "<REDACTED:cert-key>",
    "<REDACTED:snmp-community>",
    "<REDACTED:tacacs-key>",
    "<REDACTED:password>",
    "<REDACTED:unknown>",
    "<REDACTED>",
];

/// The string literals in a Rust source, one per line of text they hold.
fn literals(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        // A comment, a char literal (`'"'`) or a lifetime holds no literal.
        if c == '/' && chars.peek() == Some(&'/') {
            for c in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
            continue;
        }
        if c == '\'' {
            let mut ahead = chars.clone();
            match (ahead.next(), ahead.next()) {
                (Some('\\'), _) => {
                    for c in chars.by_ref() {
                        if c == '\'' {
                            break;
                        }
                    }
                    // The escape's own quote, then the closing one.
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                    }
                }
                (Some(_), Some('\'')) => {
                    chars.next();
                    chars.next();
                }
                _ => {}
            }
            continue;
        }
        if c != '"' {
            continue;
        }
        let mut lit = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('n') => lit.push('\n'),
                    Some('t') => lit.push('\t'),
                    Some('\n') => {
                        while chars.peek().is_some_and(|c| c.is_whitespace()) {
                            chars.next();
                        }
                    }
                    Some(other) => lit.push(other),
                    None => break,
                },
                '"' => break,
                c => lit.push(c),
            }
        }
        out.extend(lit.lines().map(str::to_owned));
    }
    out
}

/// Words a device writes around a value but never as one, for [`takes_the_value_slot`]. Held here,
/// apart from the check's own grammar, so the test does not grade the check by itself.
const DEVICE_WORDS: [&str; 39] = [
    "ro",
    "rw",
    "read-only",
    "read-write",
    "view",
    "priv",
    "auth",
    "access",
    "address",
    "ipv6",
    "hostname",
    "mask",
    "no-xauth",
    "port",
    "udp-port",
    "auth-port",
    "acct-port",
    "timeout",
    "retransmit",
    "authorization",
    "clients",
    "targets",
    "md5",
    "sha",
    "aes",
    "des",
    "3des",
    "emode",
    "epwd",
    "##",
    "secret-data",
    "simple",
    "plain",
    "text",
    "ascii-text",
    "hexadecimal",
    "local",
    "remote",
    "encrypted",
];

fn clean(word: &str) -> String {
    word.trim_matches(|c: char| matches!(c, '"' | '\'' | ';' | ','))
        .to_lowercase()
}

/// A number or an address: `12345678`, `192.0.2.1`, `2001:db8::1/128`.
fn numeric(w: &str) -> bool {
    (!w.is_empty()
        && w.chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == '/'))
        || (w.contains(':')
            && w.chars()
                .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '/'))
}

/// Whether `words[i]` is a word a device writes beside a value, where `at` is the marker's place.
/// A number or address counts only where the statement takes one there, as the reader's grammar
/// does: a key type (one digit) or a key id (after `authentication-key`, `message-digest-key`) or
/// an AES size before the value; after it, an ACL after `RO`/`RW`/`access`, a port, a timeout, a
/// level, an address after `address`/`mask`/`clients`/`targets`/`ipv6` or after another address,
/// and the NTP key type right after an `md5` value. `enable secret <M> 12345678` is not exempt.
fn device_at(words: &[&str], i: usize, at: usize) -> bool {
    let w = clean(words[i]);
    if !numeric(&w) {
        return DEVICE_WORDS.contains(&w.as_str()) || !w.chars().any(char::is_alphanumeric);
    }
    let prev = i
        .checked_sub(1)
        .map(|p| clean(words[p]))
        .unwrap_or_default();
    if i < at {
        let digits = w.chars().all(|c| c.is_ascii_digit());
        return (digits && w.len() == 1)
            || (digits
                && w.len() <= 5
                && matches!(prev.as_str(), "authentication-key" | "message-digest-key"))
            || (matches!(w.as_str(), "128" | "192" | "256") && prev == "aes");
    }
    if i == at && prev == "md5" && w.len() <= 2 && w.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    i > at
        && (matches!(
            prev.as_str(),
            "ro" | "rw"
                | "access"
                | "port"
                | "udp-port"
                | "auth-port"
                | "acct-port"
                | "timeout"
                | "retransmit"
                | "level"
                | "privilege"
                | "address"
                | "mask"
                | "clients"
                | "targets"
                | "ipv6"
        ) || (numeric(&prev) && prev.contains('.')))
}

/// Whether a marker put at `at` fills a value's own slot rather than sitting beside a secret: the
/// words before it name a secret (with only device words between), and only device words follow
/// it. `snmp-server community RO` is refused because the bare check reads `RO` as the community;
/// `snmp-server community <REDACTED:snmp-community> RO` is that line with its value, not a line
/// that hides one.
fn takes_the_value_slot(words: &[&str], at: usize) -> bool {
    let mut named = false;
    for i in (at.saturating_sub(6)..at).rev() {
        let bare = words[i]
            .trim_end_matches([':', '='])
            .trim_matches(['"', '\''])
            .to_lowercase();
        // `authentication text KEY`: VRRP and HSRP put the key after the type word `text` (EOS
        // `vrrp ID peer authentication text KEY`, `corpus/dict/eos/secrets.yaml`), so a marker
        // after `text` fills the key's own slot. Added when #472's prefix
        // `vrrp 1 peer authentication text` met this sweep in combined PR 7.
        let typed_key =
            bare == "text" && i > 0 && words[i - 1].eq_ignore_ascii_case("authentication");
        if fathom_ingest::redact::names_a_secret(&bare) || typed_key {
            named = true;
            break;
        }
        if !device_at(words, i, at) {
            break;
        }
    }
    named && (at..words.len()).all(|i| device_at(words, i, at))
}

/// THE RULE (the director's re-check, 2026-12-12): putting a marker into a line the bare check
/// refuses never makes it pass. Only a marker that replaces the secret may, and an inserted one
/// replaces nothing. Every refused line in the corpus and in this crate's source and tests, with
/// each marker form inserted at every word.
#[test]
fn a_marker_put_into_a_refused_line_never_makes_it_pass() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = crate_dir
        .ancestors()
        .nth(2)
        .expect("repo root")
        .to_path_buf();
    let mut lines: Vec<String> = Vec::new();
    for dir in [crate_dir.join("src"), crate_dir.join("tests")] {
        for entry in std::fs::read_dir(dir).expect("reads") {
            let path = entry.expect("entry").path();
            if path.extension().is_some_and(|e| e == "rs") {
                lines.extend(literals(&std::fs::read_to_string(&path).expect("reads")));
            }
        }
    }
    let mut stack = vec![root.join("corpus")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).expect("reads") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                lines.extend(text.lines().map(str::to_owned));
            }
        }
    }
    lines.sort();
    lines.dedup();
    let refused: Vec<&String> = lines
        .iter()
        // A line that already holds a marker is refused for reading it as text, which is what
        // this check replaces; it is not a refused line to put one into.
        .filter(|l| l.len() <= 400 && !l.contains("<REDACTED") && looks_like_credential_bare(l))
        .collect();
    assert!(refused.len() >= 500, "{}", refused.len());
    let mut passed = Vec::new();
    for line in &refused {
        let words: Vec<&str> = line.split_whitespace().collect();
        for at in 0..=words.len() {
            if takes_the_value_slot(&words, at) {
                continue;
            }
            for m in MARKERS {
                let mut with = words.clone();
                with.insert(at, m);
                let with = with.join(" ");
                if !looks_like_credential_after_gate(&with) {
                    passed.push(with);
                    break;
                }
            }
        }
    }
    assert!(
        passed.is_empty(),
        "{} lines passed once a marker was put in; the first 40:\n{}",
        passed.len(),
        passed
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// The rule test's exemption takes a number only where the statement puts one, so digit secrets
/// stay in what it checks.
#[test]
fn the_rule_test_does_not_exempt_a_digit_secret() {
    let slot = |line: &str, at: usize| {
        let words: Vec<&str> = line.split_whitespace().collect();
        takes_the_value_slot(&words, at)
    };
    assert!(!slot("enable secret 12345678", 2));
    assert!(!slot("psk 87654321", 1));
    assert!(!slot("pre-shared-key 0 12345678", 1));
    assert!(!slot("pre-shared-key deadbeef:cafe1234", 1));
    assert!(slot("snmp-server community RO 10", 2));
    assert!(slot("crypto isakmp key address 192.0.2.1 255.255.255.0", 3));
    assert!(slot("ntp authentication-key 1 md5 7", 4));
    assert!(slot("tacacs-server host 192.0.2.6 key 7", 5));
}
