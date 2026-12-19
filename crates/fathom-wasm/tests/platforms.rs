//! Several dictionaries held at once: Junos SRX, Junos EX, EdgeOS and the OPNsense
//! rules CSV. A paste names its platform or has it detected, an unsure paste is
//! refused with the candidates, and the gate runs for every platform with
//! real-length secrets in that platform's own syntax (CLAUDE.md rules 2 and 4).

use fathom_ir::generated::ir_types::DeviceField;
use fathom_wasm::protocol::{
    decode_reply, ReplyView, ERR_NOTHING_UNDERSTOOD, ERR_PASTE_FRAME, ERR_PLATFORM_CHOICE,
    ERR_REDACTION_UNPROVEN, PASTE_PLATFORMS,
};
use fathom_wasm::shell::Shell;
use fathom_wasm::{
    OP_DICT, OP_EQUIP_ADD, OP_EXPORT_PLAIN, OP_PASTE, OP_PASTE_INTO, OP_REDACT_TEXT,
};

#[allow(dead_code)]
mod common;

const TS: u64 = 1_786_147_200_000;

/// A new entropy per call: a design refuses a reused identifier.
fn fresh() -> u128 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(100);
    u128::from(N.fetch_add(10_000, std::sync::atomic::Ordering::Relaxed))
}

fn frame(flags: u8, text: &str) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend_from_slice(&TS.to_le_bytes());
    f.extend_from_slice(&fresh().to_le_bytes());
    f.push(flags);
    f.extend_from_slice(text.as_bytes());
    f
}

/// The platform flag for `OP_PASTE`'s byte 24.
fn named(platform: &str) -> u8 {
    let i = PASTE_PLATFORMS.iter().position(|p| *p == platform).unwrap();
    ((i + 1) << 1) as u8
}

fn into_frame(flags: u8, display: &str, text: &str) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend_from_slice(&TS.to_le_bytes());
    f.extend_from_slice(&fresh().to_le_bytes());
    f.push(flags);
    f.extend_from_slice(&(display.len() as u16).to_le_bytes());
    f.extend_from_slice(display.as_bytes());
    f.extend_from_slice(text.as_bytes());
    f
}

/// A bare device placed by hand, as the page does before a paste-into; returns its display id.
fn place(shell: &mut Shell, platform: &str) -> String {
    let mut v = Vec::new();
    v.extend_from_slice(&TS.to_le_bytes());
    v.extend_from_slice(&fresh().to_le_bytes());
    let fields = [
        (DeviceField::Hostname.key().0, "placeholder"),
        (DeviceField::Platform.key().0, platform),
    ];
    v.push(fields.len() as u8);
    for (k, val) in fields {
        v.extend_from_slice(&(k as u16).to_le_bytes());
        v.extend_from_slice(&(val.len() as u16).to_le_bytes());
        v.extend_from_slice(val.as_bytes());
    }
    match decode_reply(&shell.handle(OP_EQUIP_ADD, &v)).expect("well-formed") {
        ReplyView::FaceRows(rows) => rows[0].strings[0].clone(),
        other => panic!("{other:?}"),
    }
}

fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

// Real-length values, in each platform's own syntax.
const EX_ROOT: &str = "$6$rounds=5000$saltEX01$odJFCrnl2edlBDdz1C5Jau2RJtBRnlWmTSHf6pWkLUyifDLkDmWJ6UuVTAIjvFu7WICPhDeOZIiBOB/Y6sHrFH";
const EX_SNMP: &str = "R3adOnlyCommunity2026";
const EX_BGP: &str = "Tr0ubador-BGP-MD5-Key-Tr0ubador-BGP-MD5-Key-Tr0ubador-BGP-MD5-Key-Tr0ubador-BGP-MD5-Key-Tr0ubador-BGP-MD";
const EDGE_PLAIN: &str = "Correct-Horse-Battery-2026";
const EDGE_CRYPT: &str = "$6$rounds=5000$saltsalt12$AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCdEfGh";
const EDGE_PSK: &str = "Correct-Horse-Site-To-Site-Key-99";
const EDGE_PPPOE: &str = "isp-Pw93xnQ2";

fn ex_config() -> String {
    format!(
        "set system host-name ex-access-01\n\
         set system root-authentication encrypted-password \"{EX_ROOT}\"\n\
         set snmp community {EX_SNMP} authorization read-only\n\
         set vlans staff vlan-id 10\n\
         set interfaces ge-0/0/1 unit 0 family ethernet-switching interface-mode access\n\
         set interfaces ge-0/0/1 unit 0 family ethernet-switching vlan members staff\n\
         set interfaces ge-0/0/2 unit 0 family ethernet-switching interface-mode trunk\n\
         set interfaces ge-0/0/2 unit 0 family ethernet-switching vlan members staff\n\
         set interfaces ge-0/0/5 ether-options 802.3ad ae0\n\
         set interfaces ge-0/0/6 ether-options 802.3ad ae0\n\
         set interfaces ae0 aggregated-ether-options lacp active\n\
         set interfaces irb unit 10 family inet address 10.0.10.1/24\n\
         set protocols bgp group CORE neighbor 10.0.10.254 authentication-key {EX_BGP}\n"
    )
}

fn edge_config() -> String {
    format!(
        "set system host-name home-gw-01\n\
         set system login user admin authentication plaintext-password \"{EDGE_PLAIN}\"\n\
         set system login user bk authentication encrypted-password \"{EDGE_CRYPT}\"\n\
         set interfaces ethernet eth0 description \"WAN uplink\"\n\
         set interfaces ethernet eth0 pppoe 0 password \"{EDGE_PPPOE}\"\n\
         set interfaces switch switch0 vif 20 address 172.16.20.1/24\n\
         set vpn ipsec site-to-site peer 203.0.113.9 authentication pre-shared-secret \"{EDGE_PSK}\"\n"
    )
}

const SRX_PSK: &str = "Srx-IKE-Pre-Shared-Key-Of-A-Realistic-Length-0042";
const SHORT: &str = "hunter22";

fn srx_config() -> String {
    format!("set system host-name srx-branch-01\n\
     set security ike policy P1 pre-shared-key ascii-text \"{SRX_PSK}\"\n\
     set snmp community {SHORT} authorization read-only\n\
     set security zones security-zone trust interfaces ge-0/0/1.0\n\
     set security zones security-zone untrust interfaces ge-0/0/0.0\n\
     set security policies from-zone trust to-zone untrust policy allow-out match source-address any\n\
     set security policies from-zone trust to-zone untrust policy allow-out then permit\n")
}

fn platform_of(reply: &[u8]) -> String {
    match decode_reply(reply).expect("well-formed") {
        ReplyView::FaceRows(rows) => rows[0].strings[7].clone(),
        other => panic!("expected an estate, got {other:?}"),
    }
}

fn refusal(reply: &[u8]) -> (u16, String) {
    match decode_reply(reply).expect("well-formed") {
        ReplyView::Error(e) => (e.code, e.detail),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn each_platform_is_detected_with_all_four_booted() {
    for (text, want) in [
        (srx_config(), "junos-srx"),
        (ex_config(), "junos-ex"),
        (edge_config(), "edgeos"),
    ] {
        let mut shell = common::all_booted_shell();
        let got = platform_of(&shell.handle(OP_PASTE, &frame(0, &text)));
        assert_eq!(got, want);
    }
}

#[test]
fn a_named_platform_is_used_and_detection_is_skipped() {
    let mut shell = common::all_booted_shell();
    let flag = named("junos-ex");
    let got = platform_of(&shell.handle(OP_PASTE, &frame(flag, &ex_config())));
    assert_eq!(got, "junos-ex");
}

#[test]
fn an_unsure_paste_is_refused_with_candidates_and_stores_nothing() {
    // Names, interfaces and addresses read about equally under SRX and EX.
    let text = "set system host-name sw1\nset interfaces ge-0/0/1 description uplink\n";
    let mut shell = common::all_booted_shell();
    platform_of(&shell.handle(OP_PASTE, &frame(0, &srx_config())));
    let before = shell.handle(OP_EXPORT_PLAIN, &[]);
    let (code, detail) = refusal(&shell.handle(OP_PASTE, &frame(0, text)));
    assert_eq!(code, ERR_PLATFORM_CHOICE);
    assert_eq!(
        shell.handle(OP_EXPORT_PLAIN, &[]),
        before,
        "a refusal stores nothing"
    );
    assert!(
        detail.contains("junos-srx") && detail.contains("junos-ex"),
        "{detail}"
    );
    // Answering the question works.
    let got = platform_of(&shell.handle(OP_PASTE, &frame(named("junos-srx"), text)));
    assert_eq!(got, "junos-srx");
}

#[test]
fn text_no_platform_understands_is_refused_before_storage() {
    let mut shell = common::all_booted_shell();
    platform_of(&shell.handle(OP_PASTE, &frame(0, &srx_config())));
    let before = shell.handle(OP_EXPORT_PLAIN, &[]);
    let secret = "UnrecognisedSecretValue-0123456789";
    let text = format!("hostname r1\nenable secret 9 {secret}\n");
    let (code, _) = refusal(&shell.handle(OP_PASTE, &frame(0, &text)));
    assert_eq!(code, ERR_NOTHING_UNDERSTOOD);
    assert_eq!(shell.handle(OP_EXPORT_PLAIN, &[]), before);
}

#[test]
fn an_unknown_platform_code_is_a_bad_frame() {
    let mut shell = common::all_booted_shell();
    // Code 12 is one past the last platform; bit 5 is outside the platform field.
    for flags in [0x18u8, 0x20, 0x22] {
        let (code, _) = refusal(&shell.handle(OP_PASTE, &frame(flags, "set system host-name x\n")));
        assert_eq!(code, ERR_PASTE_FRAME, "flags {flags:#04x}");
    }
}

#[test]
fn every_platform_can_be_named_in_the_frame() {
    // A named platform must reach its own front end, never ERR_PASTE_FRAME. What a
    // one-line paste binds varies; only the frame refusal is ruled out here.
    let mut shell = common::all_booted_shell();
    for platform in PASTE_PLATFORMS {
        let reply = shell.handle(OP_PASTE, &frame(named(platform), "hostname x\n"));
        if let ReplyView::Error(e) = decode_reply(&reply).unwrap() {
            let code = e.code;
            assert_ne!(
                code, ERR_PASTE_FRAME,
                "{platform} was refused as a bad frame"
            );
        }
    }
}

#[test]
fn no_secret_survives_for_any_platform() {
    let cases: [(&str, String, &[&str]); 3] = [
        ("junos-ex", ex_config(), &[EX_ROOT, EX_SNMP, EX_BGP]),
        (
            "edgeos",
            edge_config(),
            &[EDGE_PLAIN, EDGE_CRYPT, EDGE_PSK, EDGE_PPPOE],
        ),
        ("junos-srx", srx_config(), &[SRX_PSK, SHORT]),
    ];
    for (platform, text, secrets) in cases {
        // Named and detected both: the gate is not a property of the route taken.
        for flags in [0, named(platform)] {
            let mut shell = common::all_booted_shell();
            let reply = shell.handle(OP_PASTE, &frame(flags, &text));
            assert_eq!(platform_of(&reply), platform);
            let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
            for s in secrets {
                assert!(!contains(&reply, s), "{platform} reply leaks {s}");
                assert!(!contains(&stored, s), "{platform} stored design leaks {s}");
            }
        }
    }
}

#[test]
fn a_pasted_note_is_redacted_with_every_set_form_dictionary() {
    let note = format!("{}\n{}", ex_config(), edge_config());
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_REDACT_TEXT, note.as_bytes());
    for s in [
        EX_ROOT, EX_SNMP, EX_BGP, EDGE_PLAIN, EDGE_CRYPT, EDGE_PSK, EDGE_PPPOE,
    ] {
        assert!(!contains(&reply, s), "the note reply leaks {s}");
    }
}

/// The door that stores gated text (`Capture.text`): paste under a placed device, with a
/// hint and without. Secrets must be absent from the stored design and the reply.
#[test]
fn paste_into_gates_every_platform_and_stores_no_secret() {
    let cases: [(&str, String, Vec<&str>); 3] = [
        ("junos-ex", ex_config(), vec![EX_ROOT, EX_SNMP, EX_BGP]),
        (
            "edgeos",
            edge_config(),
            vec![EDGE_PLAIN, EDGE_CRYPT, EDGE_PSK, EDGE_PPPOE],
        ),
        ("junos-srx", srx_config(), vec![SRX_PSK, SHORT]),
    ];
    for (platform, text, secrets) in cases {
        for flags in [0, named(platform)] {
            let mut shell = common::all_booted_shell();
            let display = place(&mut shell, platform);
            let reply = shell.handle(OP_PASTE_INTO, &into_frame(flags, &display, &text));
            assert_eq!(platform_of(&reply), platform);
            let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
            assert!(
                contains(&stored, "REDACTED"),
                "{platform}: the capture is stored, gated"
            );
            for s in &secrets {
                assert!(!contains(&reply, s), "{platform} reply leaks {s}");
                assert!(!contains(&stored, s), "{platform} stored capture leaks {s}");
            }
        }
    }
}

#[test]
fn a_pasted_note_is_redacted_once_per_secret_with_the_platforms_label() {
    let mut shell = common::all_booted_shell();
    let note = "set system login user admin authentication plaintext-password \"Hx7!pq2W-realistic-pass\"\n";
    let reply = shell.handle(OP_REDACT_TEXT, note.as_bytes());
    match decode_reply(&reply).expect("well-formed") {
        ReplyView::FaceRows(rows) => {
            let drops = rows
                .iter()
                .filter(|r| r.role == fathom_wasm::protocol::FACE_DROP)
                .count();
            assert_eq!(
                drops, 1,
                "one secret, one drop row, however many dictionaries ran"
            );
            assert!(!contains(&reply, "Hx7!pq2W"));
            assert!(
                !contains(&reply, "REDACTED:unknown"),
                "a later pass must not relabel"
            );
        }
        other => panic!("{other:?}"),
    }
}

/// EdgeOS prints single-quoted values; a multi-word one must go whole, through both doors
/// and with or without a platform named.
#[test]
fn single_quoted_secrets_are_destroyed_whole() {
    let psk = "correct horse battery staple of a realistic length 2026";
    let community = "my read only community string";
    let text = format!(
        "set system host-name quote-gw\n\
         set vpn ipsec site-to-site peer 203.0.113.9 authentication pre-shared-secret '{psk}'\n\
         set service snmp community '{community}' authorization ro\n\
         set interfaces ethernet eth0 description 'WAN uplink'\n"
    );
    let words = [
        "correct",
        "horse",
        "battery",
        "staple",
        "realistic",
        "length",
        "2026",
        "read",
        "only",
        "string",
    ];
    let clean = |bytes: &[u8], door: &str| {
        for w in words {
            assert!(!contains(bytes, w), "{door}: `{w}` survived");
        }
    };
    for flags in [0, named("edgeos")] {
        let mut shell = common::all_booted_shell();
        let reply = shell.handle(OP_PASTE, &frame(flags, &text));
        assert_eq!(platform_of(&reply), "edgeos");
        clean(&reply, "paste reply");
        clean(&shell.handle(OP_EXPORT_PLAIN, &[]), "paste stored");

        let mut shell = common::all_booted_shell();
        let display = place(&mut shell, "edgeos");
        let reply = shell.handle(OP_PASTE_INTO, &into_frame(flags, &display, &text));
        clean(&reply, "paste-into reply");
        clean(&shell.handle(OP_EXPORT_PLAIN, &[]), "paste-into stored");
    }
    clean(
        &common::all_booted_shell().handle(OP_REDACT_TEXT, text.as_bytes()),
        "note",
    );
    // The harmless quoted value still binds.
    let mut shell = common::all_booted_shell();
    platform_of(&shell.handle(OP_PASTE, &frame(0, &text)));
    assert!(contains(&shell.handle(OP_EXPORT_PLAIN, &[]), "WAN uplink"));
}

/// Awkward quoting must never hide a secret from the gate: an unterminated quote,
/// apostrophes mid-word, a value split by an inner quote, a wrapped line. Each input
/// is checked through every door, with a platform named and without.
#[test]
fn odd_quoting_never_leaves_a_secret() {
    let psk = "QkA1walrusjumbo";
    let cases: Vec<(String, Vec<&str>)> = vec![
        (format!("set vpn ipsec site-to-site peer 203.0.113.9 authentication pre-shared-secret '{psk} tail"), vec![psk, "tail"]),
        (format!("set service snmp community '{psk} ro"), vec![psk]),
        (format!("set system login user o'brien authentication plaintext-password '{psk}"), vec![psk]),
        (format!("set vpn ipsec site-to-site peer 203.0.113.9 authentication pre-shared-secret \"{psk}"), vec![psk]),
        (format!("set interfaces ethernet eth0 description Bob's 'x \\\nset vpn ipsec site-to-site peer 203.0.113.9 authentication pre-shared-secret {psk}"), vec![psk]),
        (format!("set vpn ipsec site-to-site peer bob's-office authentication pre-shared-secret \\\n{psk}"), vec![psk]),
        ("set vpn ipsec site-to-site peer 203.0.113.9 authentication pre-shared-secret 'QkA9it's QkA9tail'".to_owned(), vec!["QkA9tail"]),
        ("set vpn ipsec site-to-site peer 203.0.113.9 authentication pre-shared-secret 'QkD4a'QkD4b QkD4c".to_owned(), vec!["QkD4b", "QkD4c"]),
        ("mysql -e 'SET PASSWORD = QkQ1pw'".to_owned(), vec!["QkQ1pw"]),
        ("echo 'snmp community QkQ2com'".to_owned(), vec!["QkQ2com"]),
        ("echo \"snmp community QkQ3com\"".to_owned(), vec!["QkQ3com"]),
    ];
    for (text, secrets) in cases {
        let text = format!("set system host-name odd-gw\n{text}\n");
        for flags in [named("edgeos"), named("junos-srx")] {
            let mut shell = common::all_booted_shell();
            let display = place(&mut shell, "edgeos");
            let into = shell.handle(OP_PASTE_INTO, &into_frame(flags, &display, &text));
            let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
            let mut fresh = common::all_booted_shell();
            let new = fresh.handle(OP_PASTE, &frame(flags, &text));
            let note = fresh.handle(OP_REDACT_TEXT, text.as_bytes());
            for s in &secrets {
                for (door, bytes) in [
                    ("paste-into", &into),
                    ("stored", &stored),
                    ("paste", &new),
                    ("note", &note),
                ] {
                    assert!(!contains(bytes, s), "{door} leaks {s} for {text:?}");
                }
            }
        }
    }
}

// RouterOS: its own front end, detected by an exact sniff, and gated before storage.
const ROS_WG: &str = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
const ROS_USER: &str = "Correct-Horse-Admin-26";
const ROS_SNMP: &str = "R3adOnlyHome";
const ROS_WIFI: &str = "Correct Horse Battery 2026";

fn ros_config() -> String {
    format!(
        "# 2026-10-01 09:12:44 by RouterOS 7.15.3\n\
         /interface bridge\n\
         add name=bridge1 vlan-filtering=yes\n\
         /interface wireguard\n\
         add listen-port=13231 name=wg0 private-key=\"{ROS_WG}\"\n\
         /interface vlan\n\
         add interface=bridge1 name=staff vlan-id=20\n\
         /interface wifi security\n\
         add name=home passphrase=\"{ROS_WIFI}\"\n\
         /snmp community\n\
         add addresses=10.0.20.0/24 name={ROS_SNMP}\n\
         /ip address\n\
         add address=10.0.20.1/24 interface=staff\n\
         /system identity\n\
         set name=R1\n\
         /user\n\
         add group=full name=admin password={ROS_USER}\n"
    )
}

#[test]
fn a_routeros_export_is_detected_and_no_secret_survives() {
    let secrets = [ROS_WG, ROS_USER, ROS_SNMP, ROS_WIFI];
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, &ros_config()));
    assert_eq!(platform_of(&reply), "routeros");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    for s in secrets {
        assert!(!contains(&reply, s), "reply leaks {s}");
        assert!(!contains(&stored, s), "stored design leaks {s}");
    }

    let mut shell = common::all_booted_shell();
    let display = place(&mut shell, "routeros");
    let reply = shell.handle(OP_PASTE_INTO, &into_frame(0, &display, &ros_config()));
    assert_eq!(platform_of(&reply), "routeros");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    assert!(
        contains(&stored, "REDACTED"),
        "the capture is stored, gated"
    );
    for s in secrets {
        assert!(!contains(&reply, s), "paste-into reply leaks {s}");
        assert!(!contains(&stored, s), "paste-into stored capture leaks {s}");
    }
}

#[test]
fn set_form_detection_never_reads_a_routeros_export() {
    // Booting RouterOS leaves every set-form platform detected as before.
    for (text, want) in [(srx_config(), "junos-srx"), (edge_config(), "edgeos")] {
        let mut shell = common::all_booted_shell();
        assert_eq!(platform_of(&shell.handle(OP_PASTE, &frame(0, &text))), want);
    }
}

// pfSense: a `config.xml` backup, its own front end, every undescribed value destroyed.
const PF_HASH: &str = "$2y$10$AMCpA.Z.RNaferLp1yzFq.BvaGgfqaJKtQug7OErbocyNagsEK6xW";
const PF_PPP: &str = "aXNwLVB3OTN4blEy";
const PF_PSK: &str = "Correct-Horse-Site-To-Site-Key-99";

fn pf_config() -> String {
    format!(
        "<?xml version=\"1.0\"?>\n<pfsense>\n\t<system>\n\t\t<hostname>fw1</hostname>\n\
         \t\t<user>\n\t\t\t<name>admin</name>\n\t\t\t<bcrypt-hash>{PF_HASH}</bcrypt-hash>\n\t\t</user>\n\
         \t</system>\n\t<interfaces>\n\t\t<lan>\n\t\t\t<enable></enable>\n\t\t\t<if>igb1</if>\n\
         \t\t\t<ipaddr>192.168.1.1</ipaddr>\n\t\t\t<subnet>24</subnet>\n\t\t</lan>\n\t</interfaces>\n\
         \t<ppps>\n\t\t<ppp>\n\t\t\t<password><![CDATA[{PF_PPP}]]></password>\n\t\t</ppp>\n\t</ppps>\n\
         \t<ipsec>\n\t\t<phase1>\n\t\t\t<ikeid>1</ikeid>\n\t\t\t<pre-shared-key>{PF_PSK}</pre-shared-key>\n\
         \t\t</phase1>\n\t</ipsec>\n</pfsense>\n"
    )
}

#[test]
fn a_pfsense_backup_is_detected_and_no_secret_survives() {
    let secrets = [PF_HASH, PF_PPP, PF_PSK];
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, &pf_config()));
    assert_eq!(platform_of(&reply), "pfsense");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    for s in secrets {
        assert!(!contains(&reply, s), "reply leaks {s}");
        assert!(!contains(&stored, s), "stored design leaks {s}");
    }

    let mut shell = common::all_booted_shell();
    let display = place(&mut shell, "pfsense");
    let reply = shell.handle(OP_PASTE_INTO, &into_frame(0, &display, &pf_config()));
    assert_eq!(platform_of(&reply), "pfsense");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    assert!(
        contains(&stored, "REDACTED"),
        "the capture is stored, gated"
    );
    for s in secrets {
        assert!(!contains(&reply, s), "paste-into reply leaks {s}");
        assert!(!contains(&stored, s), "paste-into stored capture leaks {s}");
    }
}

// OPNsense: its `config.xml` shares the `opnsense` dictionary with the rules CSV,
// and is told by its root element even when the device names `opnsense`.
const OPN_HASH: &str = "$2y$10$YRVoF4SgskIsrXOvOQjGieB9XqHPRra9R7d80B3BZdbY/j21TwBfS";
const OPN_PSK: &str = "Painite-Site-To-Site-PSK-0f3e9a1c7b2d4e6f8a0b1c2d3e4f5a6b7c8d9e0f";
const OPN_SNMP: &str = "Painite-RO-Community-7Hq2xWm9Lp4Zr";

fn opn_config() -> String {
    format!(
        "<?xml version=\"1.0\"?>\n<opnsense>\n  <system>\n    <hostname>painite</hostname>\n\
         \x20   <user>\n      <name>root</name>\n      <password>{OPN_HASH}</password>\n    </user>\n\
         \x20 </system>\n  <interfaces>\n    <lan>\n      <enable>1</enable>\n      <if>igb1</if>\n\
         \x20     <ipaddr>192.168.1.1</ipaddr>\n      <subnet>24</subnet>\n    </lan>\n  </interfaces>\n\
         \x20 <OPNsense>\n    <IPsec>\n      <preSharedKeys>\n        <preSharedKey uuid=\"1b2c3d4e\">\n\
         \x20         <ident>203.0.113.9</ident>\n          <Key>{OPN_PSK}</Key>\n        </preSharedKey>\n\
         \x20     </preSharedKeys>\n    </IPsec>\n    <netsnmp>\n      <general>\n\
         \x20       <community>{OPN_SNMP}</community>\n      </general>\n    </netsnmp>\n  </OPNsense>\n</opnsense>\n"
    )
}

#[test]
fn an_opnsense_backup_is_detected_and_no_secret_survives() {
    let secrets = [OPN_HASH, OPN_PSK, OPN_SNMP];
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, &opn_config()));
    assert_eq!(platform_of(&reply), "opnsense");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    assert!(contains(&stored, "painite"), "the hostname binds");
    for s in secrets {
        assert!(!contains(&reply, s), "reply leaks {s}");
        assert!(!contains(&stored, s), "stored design leaks {s}");
    }

    // Pasted into a device that is already OPNsense: the XML, not the rules CSV, reads it.
    let mut shell = common::all_booted_shell();
    let display = place(&mut shell, "opnsense");
    let reply = shell.handle(OP_PASTE_INTO, &into_frame(0, &display, &opn_config()));
    assert_eq!(platform_of(&reply), "opnsense");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    assert!(
        contains(&stored, "REDACTED"),
        "the capture is stored, gated"
    );
    assert!(contains(&stored, "igb1"), "the interface binds");
    for s in secrets {
        assert!(!contains(&reply, s), "paste-into reply leaks {s}");
        assert!(!contains(&stored, s), "paste-into stored capture leaks {s}");
    }
}

#[test]
fn an_encrypted_pfsense_backup_is_refused_and_stores_nothing() {
    let mut shell = common::all_booted_shell();
    platform_of(&shell.handle(OP_PASTE, &frame(0, &srx_config())));
    let before = shell.handle(OP_EXPORT_PLAIN, &[]);
    let text = "---- BEGIN config.xml ----\nU2FsdGVkX1+vupppZksvRf5pq5g5XjFRIipRkwB0K1Y96Qsv2Lm+31cmzaAILwyt\n---- END config.xml ----\n";
    let (code, _) = refusal(&shell.handle(OP_PASTE, &frame(0, text)));
    assert_eq!(code, ERR_NOTHING_UNDERSTOOD);
    assert_eq!(shell.handle(OP_EXPORT_PLAIN, &[]), before);
}

/// `ip addr` output with an `ip xfrm state` SA pasted under it. The keys are
/// `0x`-prefixed hex as `ip xfrm state` prints them (lists.strongswan.org
/// users 2017-08 message 011358, read 2026-10-16), at their real 256-bit
/// length.
fn linux_paste() -> String {
    "root@fw1:~# ip addr\n\
     2: eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc mq state UP group default qlen 1000\n\
     \x20\x20\x20\x20link/ether 52:54:00:12:34:56 brd ff:ff:ff:ff:ff:ff\n\
     \x20\x20\x20\x20inet 192.0.2.10/24 brd 192.0.2.255 scope global eth0\n\
     \x20\x20\x20\x20\x20\x20\x20valid_lft forever preferred_lft forever\n\
     \x20\x20\x20\x20auth-trunc hmac(sha256) 0x6f7a3562e5e18fafa95683bf589c6c98c2be237732a5403e22a3e48c65654314 128\n\
     \x20\x20\x20\x20enc cbc(aes) 0x77bbcc462b7217af56052a6cb6c008af4052542a13d674e1d6136f6df9c8522e\n"
        .to_owned()
}

const LINUX_KEYS: [&str; 2] = [
    "6f7a3562e5e18fafa95683bf589c6c98c2be237732a5403e22a3e48c65654314",
    "77bbcc462b7217af56052a6cb6c008af4052542a13d674e1d6136f6df9c8522e",
];

#[test]
fn ip_output_from_a_linux_host_is_detected_and_no_key_survives() {
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, &linux_paste()));
    assert_eq!(platform_of(&reply), "linux-host");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    for k in LINUX_KEYS {
        assert!(!contains(&reply, k), "reply leaks {k}");
        assert!(!contains(&stored, k), "stored design leaks {k}");
    }

    let mut shell = common::all_booted_shell();
    let display = place(&mut shell, "linux-host");
    let reply = shell.handle(OP_PASTE_INTO, &into_frame(0, &display, &linux_paste()));
    assert_eq!(platform_of(&reply), "linux-host");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    for k in LINUX_KEYS {
        assert!(!contains(&reply, k), "paste-into reply leaks {k}");
        assert!(!contains(&stored, k), "paste-into stored capture leaks {k}");
    }
}

#[test]
fn set_form_detection_never_reads_with_the_linux_dictionary() {
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, &srx_config()));
    assert_eq!(platform_of(&reply), "junos-srx");
}

/// An export that sets an MTU is read, not refused. The schema's
/// `Interface.mtu` is a structured `Mtu` (`{bytes, layer}`, `11` §4.4) with
/// no dictionary scalar yet, so a `u32` binding failed the whole paste at the
/// weld with a slot-type error. Neither dictionary binds it now: a correct
/// binding has to state the layer, and RouterOS's `mtu` is the L3 MTU, kept
/// apart from `l2mtu` (forum.mikrotik.com thread 139661, read 2026-10-16).
#[test]
fn an_export_that_sets_an_mtu_is_read() {
    let text = "/interface ethernet\nset [ find default-name=ether1 ] mtu=1500 name=wan\n/system identity\nset name=r1\n";
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, text));
    assert_eq!(platform_of(&reply), "routeros");
    let linux = "2: eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 9000 qdisc mq state UP\n    inet 192.0.2.10/24 scope global eth0\n";
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, linux));
    assert_eq!(platform_of(&reply), "linux-host");
}

/// A TP-Link switch config, its shape from a real T1700G-28TQ export
/// (community.tp-link.com topic 150823, read 2026-10-16), carrying credential
/// lines at TP-Link's documented lengths (README-omada-sw.md).
fn tplink_paste() -> String {
    "!T1700G-28TQRev2\n\
     #\n\
     vlan 4084\n\
     name \"GERENCIA4084\"\n\
     #\n\
     user name admin privilege admin secret 5 $1$K>@=/'}.Q7R2K9M4X8P1Z6W3N5B0LJHG$T2Y.\n\
     snmp-server user ops local grp smode v3 slev authPriv cmode SHA cpwd Abc12345 emode DES epwd Def67890\n\
     snmp-server host 192.0.2.9 162 pr1vate smode v2c\n\
     hostname \"SW_ALIANCA00\"\n\
     #\n\
     interface gigabitEthernet 1/0/1\n\
     description \"uplink\"\n\
     shutdown\n\
     #\n"
        .to_owned()
}

const TPLINK_SECRETS: [&str; 4] = [
    "Q7R2K9M4X8P1Z6W3N5B0LJHG",
    "Abc12345",
    "Def67890",
    "pr1vate",
];

#[test]
fn a_tplink_switch_config_is_detected_and_no_credential_survives() {
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, &tplink_paste()));
    assert_eq!(platform_of(&reply), "omada-sw");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    for k in TPLINK_SECRETS {
        assert!(!contains(&reply, k), "reply leaks {k}");
        assert!(!contains(&stored, k), "stored design leaks {k}");
    }
    assert!(contains(&stored, "SW_ALIANCA00"));

    let mut shell = common::all_booted_shell();
    let display = place(&mut shell, "omada-sw");
    let reply = shell.handle(OP_PASTE_INTO, &into_frame(0, &display, &tplink_paste()));
    assert_eq!(platform_of(&reply), "omada-sw");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    for k in TPLINK_SECRETS {
        assert!(!contains(&reply, k), "paste-into reply leaks {k}");
        assert!(!contains(&stored, k), "paste-into stored capture leaks {k}");
    }
}

#[test]
fn set_form_detection_never_reads_with_the_tplink_dictionary() {
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, &srx_config()));
    assert_eq!(platform_of(&reply), "junos-srx");
}

/// A UniFi switch's `show running-config` as a terminal paste: the session
/// and header from a real USW-48P-500 (jcutrer.com, read 2026-10-16), the
/// body in the EdgeSwitch syntax (README-unifi-sw.md).
fn unifi_paste() -> String {
    "US.v3.8.6# telnet localhost\n\
     (UBNT) >enable\n\
     (UBNT) #show run\n\
     !Current Configuration:\n\
     !\n\
     !System Description \"USW-48P-500,, Linux 3.6.5\"\n\
     !System Software Version \"\"\n\
     !\n\
     hostname \"rack-sw-1\"\n\
     configure\n\
     username \"ops\" password Op3rator!x level 1\n\
     snmp-server host 192.0.2.9 \"trap-community-20chr\"\n\
     snmp-server user u1 grp1 auth-sha AuthPass1 priv-des PrivPass1\n\
     interface 0/1\n\
     description \"uplink\"\n\
     exit\n\
     exit\n"
        .to_owned()
}

const UNIFI_SECRETS: [&str; 4] = [
    "Op3rator!x",
    "trap-community-20chr",
    "AuthPass1",
    "PrivPass1",
];

#[test]
fn a_unifi_switch_config_is_detected_and_no_credential_survives() {
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, &unifi_paste()));
    assert_eq!(platform_of(&reply), "unifi-sw");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    for k in UNIFI_SECRETS {
        assert!(!contains(&reply, k), "reply leaks {k}");
        assert!(!contains(&stored, k), "stored design leaks {k}");
    }
    assert!(contains(&stored, "rack-sw-1"));

    let mut shell = common::all_booted_shell();
    let display = place(&mut shell, "unifi-sw");
    let reply = shell.handle(OP_PASTE_INTO, &into_frame(0, &display, &unifi_paste()));
    assert_eq!(platform_of(&reply), "unifi-sw");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    for k in UNIFI_SECRETS {
        assert!(!contains(&reply, k), "paste-into reply leaks {k}");
        assert!(!contains(&stored, k), "paste-into stored capture leaks {k}");
    }
}

#[test]
fn set_form_detection_never_reads_with_the_unifi_dictionary() {
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, &srx_config()));
    assert_eq!(platform_of(&reply), "junos-srx");
}

/// An Arista EOS `show running-config`, cut from a config Arista's AVD
/// generated (`examples/single-dc-l3ls`, read 2026-11-02) with short
/// credentials in place of its hash and type-7 passwords.
fn eos_paste() -> String {
    "!\n\
     username admin privilege 15 role network-admin secret 0 Adm1nPass9\n\
     !\n\
     hostname dc1-leaf1a\n\
     !\n\
     vlan 11\n   name VRF10_VLAN11\n!\n\
     interface Port-Channel5\n   switchport trunk allowed vlan 11\n   switchport mode trunk\n!\n\
     interface Ethernet5\n   channel-group 5 mode active\n!\n\
     interface Management1\n   ip address 172.16.1.101/24\n!\n\
     interface Vlan11\n   ip address virtual 10.10.11.1/24\n!\n\
     ip route 0.0.0.0/0 172.16.1.1\n\
     snmp-server user ops grp1 v3 auth sha Au7hPw1 priv aes Pr1vPw1\n\
     router bgp 65101\n   neighbor 10.255.255.0 password 0 BgpPw1\n!\n\
     end\n"
        .to_owned()
}

const EOS_SECRETS: [&str; 4] = ["Adm1nPass9", "Au7hPw1", "Pr1vPw1", "BgpPw1"];

#[test]
fn an_arista_config_is_detected_read_and_no_credential_survives() {
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(0, &eos_paste()));
    assert_eq!(platform_of(&reply), "eos");
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    for k in EOS_SECRETS {
        assert!(!contains(&reply, k), "reply leaks {k}");
        assert!(!contains(&stored, k), "stored design leaks {k}");
    }
    // The paste welded: what it bound is in the design (its edges are
    // checked in `fathom-ingest/tests/eos.rs`).
    for kept in [
        "dc1-leaf1a",
        "Port-Channel5",
        "Ethernet5",
        "VRF10_VLAN11",
        "Vlan11",
    ] {
        assert!(contains(&stored, kept), "{kept} was not stored");
    }
}

/// ADR-0044 Rule 2: a platform whose dictionary names no secret is redaction-unproven, and a
/// config read as it is refused, by detection or by name, through either paste door, and
/// nothing is stored. The same paste is taken once the dictionary names its secrets.
#[test]
fn a_platform_that_names_no_secret_is_refused_and_nothing_is_stored() {
    let mut shell = common::all_booted_shell();
    platform_of(&shell.handle(OP_PASTE, &frame(0, &srx_config())));
    // The EOS dictionary as an engine with no secret entries would ship it.
    let reply = shell.handle(
        OP_DICT,
        &common::platform_frame_without("eos", "secrets.yaml"),
    );
    assert!(reply.is_empty(), "the stripped dictionary boots");
    let before = shell.handle(OP_EXPORT_PLAIN, &[]);
    for flags in [0, named("eos")] {
        let (code, detail) = refusal(&shell.handle(OP_PASTE, &frame(flags, &eos_paste())));
        assert_eq!(code, ERR_REDACTION_UNPROVEN, "{detail}");
        assert_eq!(detail, "eos");
        assert_eq!(
            shell.handle(OP_EXPORT_PLAIN, &[]),
            before,
            "a refusal stores nothing"
        );
    }
    let device = place(&mut shell, "eos");
    let (code, _) = refusal(&shell.handle(
        OP_PASTE_INTO,
        &into_frame(named("eos"), &device, &eos_paste()),
    ));
    assert_eq!(code, ERR_REDACTION_UNPROVEN);

    // Every dictionary the image ships names its secrets, so none is refused.
    let reply = shell.handle(OP_DICT, &common::platform_frame_without("eos", ""));
    assert!(reply.is_empty());
    assert_eq!(
        platform_of(&shell.handle(OP_PASTE, &frame(0, &eos_paste()))),
        "eos"
    );
}

/// The block-config and `ip` packs' statements in a note, and inside a paste read as junos-srx:
/// SNMPv3 users in EOS, TP-Link and EdgeSwitch syntax, an EOS VRRP key, an SA key at the shortest
/// a host takes and a commented `wpa_passphrase` line. Every value goes, through the note door
/// (`OP_REDACT_TEXT`) and through the paste door with junos-srx named.
#[test]
fn block_pack_secrets_go_through_the_note_door_and_a_junos_paste() {
    let lines = "snmp-server user u1 g1 v3 auth sha Au7hpw01 priv aes Pr1vpw01\n\
        interface Ethernet1\n   vrrp 1 peer authentication text Vr1t\n\
        snmp-server user u1 local g1 smode v3 slev authPriv cmode SHA cpwd Ab12cd35 emode DES epwd Ef12cd35\n\
        snmp-server user u1 g1 auth-sha Au12cd34 priv-des Pr12cd34\n\
        snmp-server host 192.0.2.5 Cm12cd34\n\
        \tauth hmac(sha1) 0x5e\n\
        \t#psk=\"wpa3pass\"\n";
    let secrets = [
        "Au7hpw01", "Pr1vpw01", "Vr1t", "Ab12cd35", "Ef12cd35", "Au12cd34", "Pr12cd34", "Cm12cd34",
        "0x5e", "wpa3pass",
    ];
    let note = common::all_booted_shell().handle(OP_REDACT_TEXT, lines.as_bytes());
    let paste = format!("set system host-name r1\n{lines}");
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(OP_PASTE, &frame(named("junos-srx"), &paste));
    let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
    for s in secrets {
        assert!(!contains(&note, s), "the note reply leaks {s}");
        assert!(!contains(&reply, s), "the junos-srx paste reply leaks {s}");
        assert!(!contains(&stored, s), "the junos-srx paste stores {s}");
    }
}

/// The synthetic BIG-IP config the ingest tests read (`fathom-ingest/tests/fixtures`), with one
/// command typed at the tmsh prompt in clear on top, as a person copying a session would.
fn bigip_paste() -> String {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fathom-ingest/tests/fixtures/bigip-synthetic.conf");
    format!(
        "root@(bigip1)(cfg-sync Standalone)(Active)(/Common)(tmos)# modify auth user ops1 password Ops1Clear\n{}",
        std::fs::read_to_string(fixture).expect("the sample ships")
    )
}

const BIGIP_SECRETS: [&str; 6] = [
    "Ops1Clear",
    "$M$",
    "$6$",
    "Lab-RO-2026",
    "Trap-C0mm",
    "K3yFtpPw",
];

/// F5-4: a BIG-IP's `tmsh list` output is told by its own sniff, read by its own front end, and
/// no credential reaches the reply or the stored design, by detection or with `bigip` named.
#[test]
fn a_bigip_config_is_detected_read_and_no_credential_survives() {
    for flags in [0, named("bigip")] {
        let mut shell = common::all_booted_shell();
        let reply = shell.handle(OP_PASTE, &frame(flags, &bigip_paste()));
        assert_eq!(platform_of(&reply), "bigip");
        let stored = shell.handle(OP_EXPORT_PLAIN, &[]);
        for k in BIGIP_SECRETS {
            assert!(!contains(&reply, k), "reply leaks {k}");
            assert!(!contains(&stored, k), "stored design leaks {k}");
        }
        for kept in [
            "bigip-r4600-a.example.net",
            "vs_web",
            "web_pool",
            "self_internal",
        ] {
            assert!(contains(&stored, kept), "{kept} was not stored");
        }
    }
}

/// ADR-0044 Rule 2 for BIG-IP: with its secrets file left out, the dictionary names no secret and
/// the config is refused, nothing stored.
#[test]
fn a_bigip_config_with_no_named_secrets_is_refused() {
    let mut shell = common::all_booted_shell();
    let reply = shell.handle(
        OP_DICT,
        &common::platform_frame_without("bigip", "secrets.yaml"),
    );
    assert!(reply.is_empty(), "the stripped dictionary boots");
    let before = shell.handle(OP_EXPORT_PLAIN, &[]);
    for flags in [0, named("bigip")] {
        let (code, detail) = refusal(&shell.handle(OP_PASTE, &frame(flags, &bigip_paste())));
        assert_eq!(code, ERR_REDACTION_UNPROVEN, "{detail}");
        assert_eq!(detail, "bigip");
        assert_eq!(
            shell.handle(OP_EXPORT_PLAIN, &[]),
            before,
            "a refusal stores nothing"
        );
    }
}

/// The same config in a note (`OP_REDACT_TEXT`), which no BIG-IP reader sees: the set-form gates'
/// shared word rules alone destroy every credential in it.
#[test]
fn a_bigip_config_in_a_note_keeps_no_credential() {
    // What only the BIG-IP reader destroys, by where it stands (the 2026-12-19 review, finding
    // 7): an iRule's body and an iApp variable's value, which no keyword names.
    let extra = "sys application service /Common/app1.app/app1 {\n    variables {\n        pool__note {\n            encrypted no\n            value VarPl41n\n        }\n    }\n}\n";
    let note = common::all_booted_shell().handle(
        OP_REDACT_TEXT,
        format!("{}{extra}", bigip_paste()).as_bytes(),
    );
    for k in BIGIP_SECRETS
        .iter()
        .chain(&["YWRtaW46cGFzc3dvcmQ", "VarPl41n"])
    {
        assert!(!contains(&note, k), "the note reply leaks {k}");
    }
}

/// The re-check at f4dd490, R2: a person pastes a piece of a config into a note, so its sniff
/// may not take it: only an iRule and an iApp, the whole of it indented, or every line behind a
/// list marker. Each still goes through the BIG-IP reader.
#[test]
fn a_piece_of_a_bigip_config_in_a_note_keeps_no_credential() {
    let piece = "ltm rule /Common/r1 {\nwhen HTTP_REQUEST {\n    set tok \"TokN0te1\"\n}\n}\nsys application service /Common/a.app/a {\n    variables {\n        pool__note {\n            encrypted no\n            value VarN0te2\n        }\n    }\n}\n";
    let indented: String = piece.lines().map(|l| format!("    {l}\n")).collect();
    let bulleted: String = piece.lines().map(|l| format!("- {l}\n")).collect();
    for (form, note) in [
        (
            "as pasted",
            format!("Notes from the change window:\n{piece}"),
        ),
        ("indented", format!("Notes:\n\n{indented}")),
        ("bulleted", format!("Notes:\n{bulleted}")),
    ] {
        let reply = common::all_booted_shell().handle(OP_REDACT_TEXT, note.as_bytes());
        for k in ["TokN0te1", "VarN0te2"] {
            assert!(!contains(&reply, k), "the note reply leaks {k}, {form}");
        }
    }
    // The final re-check of #517: a whole object on one line ends in `}`, and a quoted reply
    // marks its lines with `>> ` or `| `.
    let monitor = r#"ltm monitor http /Common/m1 { defaults-from /Common/http send "POST /l\r\n\r\npassword=Zq93Ap" }"#;
    for (form, note) in [
        ("one line", format!("From the change window:\n{monitor}\n")),
        ("quoted", format!(">> {monitor}\n")),
        ("piped", format!("| {monitor}\n")),
        (
            "glued",
            "ltm rule r1{\nwhen HTTP_REQUEST {\n    set tok \"TokN0te3\"\n}\n}\n".to_owned(),
        ),
    ] {
        let reply = common::all_booted_shell().handle(OP_REDACT_TEXT, note.as_bytes());
        for k in ["Zq93Ap", "TokN0te3"] {
            assert!(!contains(&reply, k), "the note reply leaks {k}, {form}");
        }
    }
}
