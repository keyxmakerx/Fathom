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
             set snmp community R3adOnlyCommunity2026 authorization read-only\n"
                .to_owned(),
            &["odJFCrnl2edlBDdz1C5", "R3adOnlyCommunity2026"],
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
            "/snmp community\nset [ find default=yes ] name=R3adOnlyHome\n/user\nadd name=admin password=Correct-Horse-Admin-26\n"
                .to_owned(),
            &["R3adOnlyHome", "Correct-Horse-Admin-26"],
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
    ]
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
    ] {
        assert!(!looks_like_credential_after_gate(line), "{line}");
    }
}
