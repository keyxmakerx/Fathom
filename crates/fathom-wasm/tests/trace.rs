//! `OP_TRACE` through the shell, the way the page calls it (ADR-0061 item 9).
//!
//! A paste makes one device with no cables, so a trace of it walks the route and
//! the firewall hop and then stops at the first thing the design does not state:
//! the port behind the interface. The cabled walk is asserted in
//! `fathom-inventory`'s own tests; this file holds the wire.

mod common;

use fathom_wasm::protocol::{
    decode_reply, FaceRowView, ReplyView, ERR_BAD_FRAME, ERR_NOT_INITIALISED, FACE_PASTE,
    FACE_TR_HEAD, FACE_TR_HOP, FACE_TR_MEMBER, FACE_TR_POL,
};
use fathom_wasm::shell::Shell;
use fathom_wasm::{OP_PASTE, OP_TRACE};

const TS: u64 = 1_786_147_200_000;
const ENTROPY: u128 = 0x0000_0000_0000_0000_2026;

const SRX: &str = "\
set system host-name srx-branch-01
set interfaces ge-0/0/0 unit 0 family inet address 203.0.113.2/30
set interfaces ge-0/0/1 unit 0 family inet address 10.0.0.1/24
set routing-options static route 198.51.100.0/24 next-hop 203.0.113.1
set security zones security-zone trust interfaces ge-0/0/1.0
set security zones security-zone untrust interfaces ge-0/0/0.0
set security policies from-zone trust to-zone untrust policy allow-web match source-address any
set security policies from-zone trust to-zone untrust policy allow-web match destination-address any
set security policies from-zone trust to-zone untrust policy allow-web match application junos-https
set security policies from-zone trust to-zone untrust policy allow-web then permit
";

fn frame(text: &str) -> Vec<u8> {
    let mut f = Vec::with_capacity(25 + text.len());
    f.extend_from_slice(&TS.to_le_bytes());
    f.extend_from_slice(&ENTROPY.to_le_bytes());
    f.push(0);
    f.extend_from_slice(text.as_bytes());
    f
}

fn face(reply: &[u8]) -> Vec<FaceRowView> {
    match decode_reply(reply).expect("a well-formed reply") {
        ReplyView::FaceRows(rows) => rows,
        other => panic!("expected FaceRows, got {other:?}"),
    }
}

fn pasted() -> (Shell, String) {
    let mut shell = common::booted_shell();
    let rows = face(&shell.handle(OP_PASTE, &frame(SRX)));
    let device = rows.first().expect("a head").strings[5].clone();
    assert_eq!(rows[0].role, FACE_PASTE);
    (shell, device)
}

fn trace(shell: &mut Shell, from: &str, to: &str, flow: &str) -> Vec<FaceRowView> {
    face(&shell.handle(OP_TRACE, format!("{from}\n{to}\n{flow}").as_bytes()))
}

#[test]
fn a_trace_names_the_route_and_stops_where_the_design_stops() {
    let (mut shell, device) = pasted();
    let rows = trace(&mut shell, &device, "198.51.100.77", "6 443");
    let head = &rows[0];
    assert_eq!(head.role, FACE_TR_HEAD);
    assert_eq!(head.strings[1], "198.51.100.77");
    assert_eq!(head.strings[2], "TCP 443");
    assert!(
        head.strings[3].contains("is not tied to a port"),
        "stops at the port behind the interface: {}",
        head.strings[3]
    );

    let hops: Vec<&FaceRowView> = rows.iter().filter(|r| r.role == FACE_TR_HOP).collect();
    let kinds: Vec<&str> = hops.iter().map(|h| h.strings[1].as_str()).collect();
    assert_eq!(kinds, ["start", "device", "stop"]);
    let device_hop = hops[1];
    assert!(device_hop.strings[3].contains("static route 198.51.100.0/24 via 203.0.113.1"));
    // The firewall hop reads its zones: no ingress interface was named.
    assert!(device_hop.strings[7].starts_with("no ingress interface to untrust"));
}

#[test]
fn a_policy_row_carries_the_stored_action_and_a_match_state_never_a_verdict() {
    let (mut shell, device) = pasted();
    let rows = trace(&mut shell, &device, "198.51.100.77", "6 443");
    let pols: Vec<&FaceRowView> = rows.iter().filter(|r| r.role == FACE_TR_POL).collect();
    // The set is for trust to untrust; with no ingress interface it is not placed on the hop, but
    // it is listed as "can't tell" with the gap named.
    assert!(
        !pols.is_empty(),
        "the set ending in the egress zone is listed"
    );
    for p in &pols {
        assert_eq!(p.strings[5], "can't tell");
        assert_eq!(p.strings[7], "unplaced");
    }
    let all: String = rows
        .iter()
        .flat_map(|r| r.strings.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    for banned in ["allowed", "denied", "blocked", "reachable", "permitted"] {
        assert!(!all.contains(banned), "`{banned}` in {all}");
    }
}

#[test]
fn a_trace_from_an_unreadable_start_says_so_in_the_head() {
    let (mut shell, _) = pasted();
    let rows = trace(&mut shell, "not an id", "198.51.100.77", "");
    assert!(rows[0].strings[3].contains("could not read"));
}

#[test]
fn no_estate_and_a_bad_frame_are_errors_not_traces() {
    let mut shell = common::booted_shell();
    let reply = shell.handle(OP_TRACE, b"a\nb\n");
    match decode_reply(&reply).expect("a reply") {
        ReplyView::Error(e) => assert_eq!(e.code, ERR_NOT_INITIALISED),
        other => panic!("expected an error, got {other:?}"),
    }
    let (mut shell, _) = pasted();
    let reply = shell.handle(OP_TRACE, b"just one line");
    match decode_reply(&reply).expect("a reply") {
        ReplyView::Error(e) => assert_eq!(e.code, ERR_BAD_FRAME),
        other => panic!("expected an error, got {other:?}"),
    }
}

#[test]
fn a_fourth_line_names_the_picked_table_and_a_fifth_is_a_bad_frame() {
    let (mut shell, device) = pasted();
    let plain = trace(&mut shell, &device, "198.51.100.77", "6 443");
    // This SRX has only its default table: a picked table changes nothing (r101's table picker).
    let picked = face(&shell.handle(
        OP_TRACE,
        format!("{device}\n198.51.100.77\n6 443\nRED").as_bytes(),
    ));
    assert_eq!(picked[0].strings, plain[0].strings);
    let reply = shell.handle(OP_TRACE, format!("{device}\na\n\nRED\nmore").as_bytes());
    match decode_reply(&reply).expect("a reply") {
        ReplyView::Error(e) => assert_eq!(e.code, ERR_BAD_FRAME),
        other => panic!("expected an error, got {other:?}"),
    }
}

/// Two SRX pastes joined by a route-based VPN (sign-off r96, round 2). The st0 lines are in the
/// shape Juniper's route-based VPN example writes ("Route-Based VPN with IKEv2", Junos VPN IPsec
/// guide, read 2026-11-02): `set interfaces st0 unit 0 family inet address 10.11.11.10/24`,
/// `set routing-options static route 192.168.168.0/24 next-hop st0.0` and `bind-interface st0.0`.
/// The trace crosses st0 to the other paste and ends at its LAN address.
const SITE_A: &str = "\
set system host-name srx-site-a
set interfaces ge-0/0/0 unit 0 family inet address 198.51.100.1/30
set interfaces ge-0/0/1 unit 0 family inet address 10.1.0.1/24
set interfaces st0 unit 0 family inet address 10.255.0.1/30
set routing-options static route 10.2.0.0/24 next-hop st0.0
set security ike gateway GW-B address 203.0.113.1
set security ike gateway GW-B external-interface ge-0/0/0.0
set security ipsec vpn VPN-B ike gateway GW-B
set security ipsec vpn VPN-B bind-interface st0.0
";

const SITE_B: &str = "\
set system host-name srx-site-b
set interfaces ge-0/0/0 unit 0 family inet address 203.0.113.1/30
set interfaces ge-0/0/1 unit 0 family inet address 10.2.0.1/24
set interfaces st0 unit 0 family inet address 10.255.0.2/30
set routing-options static route 10.1.0.0/24 next-hop st0.0
set security ike gateway GW-A address 198.51.100.1
set security ike gateway GW-A external-interface ge-0/0/0.0
set security ipsec vpn VPN-A ike gateway GW-A
set security ipsec vpn VPN-A bind-interface st0.0
";

fn frame_with(text: &str, entropy: u128) -> Vec<u8> {
    let mut f = Vec::with_capacity(25 + text.len());
    f.extend_from_slice(&TS.to_le_bytes());
    f.extend_from_slice(&entropy.to_le_bytes());
    f.push(0);
    f.extend_from_slice(text.as_bytes());
    f
}

#[test]
fn a_route_out_of_st0_crosses_to_the_other_pasted_site() {
    let mut shell = common::booted_shell();
    let a = face(&shell.handle(OP_PASTE, &frame_with(SITE_A, ENTROPY)));
    let device_a = a.first().expect("a head").strings[5].clone();
    let b = face(&shell.handle(OP_PASTE, &frame_with(SITE_B, ENTROPY + (1 << 40))));
    assert_eq!(b[0].role, FACE_PASTE);

    let rows = trace(&mut shell, &device_a, "10.2.0.1", "");
    let head = &rows[0];
    assert_eq!(head.strings[3], "", "the trace ends: {}", head.strings[3]);
    let hops: Vec<&FaceRowView> = rows.iter().filter(|r| r.role == FACE_TR_HOP).collect();
    let kinds: Vec<&str> = hops.iter().map(|h| h.strings[1].as_str()).collect();
    assert_eq!(kinds, ["start", "device", "tunnel", "end"]);
    let tunnel = hops[2];
    assert_eq!(tunnel.strings[2], "IPsec VPN-B");
    assert!(
        tunnel.strings[3].contains(
            "names 203.0.113.1, which srx-site-b holds; srx-site-b names 198.51.100.1 back"
        ),
        "{}",
        tunnel.strings[3]
    );
    assert_eq!(hops[3].strings[2], "srx-site-b");
}

/// NAT read from a paste and applied on the walk (sign-off r104). Site B publishes 10.2.0.100 to
/// the VPN and sends it on to its own 10.2.0.1, in the statement shapes Juniper's Destination NAT
/// topic prints (Example 1, read 2026-11-02). The trace from site A crosses st0, takes the NAT
/// line on site B's hop, and ends at the translated address.
#[test]
fn destination_nat_from_a_paste_moves_the_end_of_the_walk() {
    let site_b_nat = format!(
        "{SITE_B}\
set security zones security-zone vpn interfaces st0.0
set security nat destination pool web address 10.2.0.1/32
set security nat destination rule-set from-vpn from zone vpn
set security nat destination rule-set from-vpn rule web match destination-address 10.2.0.100/32
set security nat destination rule-set from-vpn rule web then destination-nat pool web
"
    );
    let mut shell = common::booted_shell();
    let a = face(&shell.handle(OP_PASTE, &frame_with(SITE_A, ENTROPY)));
    let device_a = a.first().expect("a head").strings[5].clone();
    let b = face(&shell.handle(OP_PASTE, &frame_with(&site_b_nat, ENTROPY + (1 << 40))));
    assert_eq!(b[0].role, FACE_PASTE);

    let rows = trace(&mut shell, &device_a, "10.2.0.100", "");
    let head = &rows[0];
    assert_eq!(head.strings[3], "", "the trace ends: {}", head.strings[3]);
    let hops: Vec<&FaceRowView> = rows.iter().filter(|r| r.role == FACE_TR_HOP).collect();
    let end = hops.last().expect("an end hop");
    assert_eq!(end.strings[1], "end");
    assert_eq!(end.strings[2], "srx-site-b");
    assert!(
        end.strings[3]
            .contains("destination NAT: 10.2.0.100 becomes 10.2.0.1 (rule set from-vpn, rule web)"),
        "{}",
        end.strings[3]
    );
    assert!(
        end.strings[3].contains("holds 10.2.0.1 (sent to 10.2.0.100)"),
        "{}",
        end.strings[3]
    );
}

/// ADR-0093: a trace that ended on a virtual address carries each member's walk and its reply,
/// each a `FACE_TR_MEMBER` head followed by its own hops.
#[test]
fn member_walks_follow_the_trace_on_the_wire() {
    use fathom_inventory::{Hop, MemberWalk, Trace};
    let hop = |kind: &'static str, title: &str| Hop {
        kind,
        title: title.to_owned(),
        detail: vec![format!("{title} detail")],
        ..Hop::default()
    };
    let t = Trace {
        from: "client".into(),
        to: "172.16.0.10".into(),
        hops: vec![hop("start", "client"), hop("pool", "f5-dmz")],
        members: vec![MemberWalk {
            label: "10.50.0.21:443 · web-1".into(),
            to: Trace {
                hops: vec![hop("start", "f5-dmz"), hop("end", "web-1")],
                ..Trace::default()
            },
            back: Trace {
                stopped: "no way back".into(),
                hops: vec![hop("stop", "could not establish")],
                ..Trace::default()
            },
            back_note: "the server replies to f5-dmz".into(),
        }],
        ..Trace::default()
    };
    let rows = face(&fathom_wasm::protocol::encode_trace_reply(&t));
    let roles: Vec<u8> = rows.iter().map(|r| r.role).collect();
    assert_eq!(
        roles,
        vec![
            FACE_TR_HEAD,
            FACE_TR_HOP,
            FACE_TR_HOP,
            FACE_TR_MEMBER,
            FACE_TR_HOP,
            FACE_TR_HOP,
            FACE_TR_MEMBER,
            FACE_TR_HOP
        ]
    );
    assert_eq!(
        rows[3].strings[..6],
        ["1", "10.50.0.21:443 · web-1", "to", "", "", "2"]
    );
    assert_eq!(
        rows[6].strings[..6],
        [
            "1",
            "10.50.0.21:443 · web-1",
            "back",
            "no way back",
            "the server replies to f5-dmz",
            "1"
        ]
    );
    assert_eq!(
        rows[4].strings[0], "1",
        "a member walk numbers its own hops from 1"
    );
}

/// F5-4: a pasted BIG-IP's virtual server is a trace's end, and each member of its pool gets its
/// own walk. No member is in the design (one paste, one device), so each walk says it stops.
#[test]
fn a_trace_to_a_pasted_bigip_virtual_server_walks_each_member() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fathom-ingest/tests/fixtures/bigip-synthetic.conf");
    let paste = std::fs::read_to_string(path).expect("the sample ships");
    let mut shell = common::all_booted_shell();
    let rows = face(&shell.handle(OP_PASTE, &frame(&paste)));
    assert_eq!(rows[0].role, FACE_PASTE);
    let device = rows[0].strings[5].clone();
    let rows = trace(&mut shell, &device, "203.0.113.10", "6 80");
    let members: Vec<&FaceRowView> = rows.iter().filter(|r| r.role == FACE_TR_MEMBER).collect();
    let labels: Vec<&str> = members.iter().map(|m| m.strings[1].as_str()).collect();
    assert!(
        labels.iter().any(|l| l.starts_with("10.1.20.11:80"))
            && labels.iter().any(|l| l.starts_with("10.1.20.12:80")),
        "{labels:?}\n{rows:#?}"
    );
    // The pool hop names the virtual address and its pool; each member's walk leaves by the self
    // IP on the member's subnet, then stops at the port the paste does not tie to hardware.
    assert!(rows.iter().any(|r| r.role == FACE_TR_HOP
        && r.strings[3].contains("virtual address 203.0.113.10 port 80 (TCP)")
        && r.strings[3].contains("pool web_pool (2 members)")));
    assert!(rows.iter().any(|r| r.role == FACE_TR_HOP
        && r.strings[3].contains("connected: 10.1.20.11 is on 10.1.20.0/24")
        && r.strings[3].contains("out on self_internal.0")));
}

/// #445: a route domain is a VRF, so a BIG-IP that has one still walks a default-table virtual
/// server's members out of the default table's self IP, never out of the route domain's.
#[test]
fn a_bigip_route_domain_keeps_its_own_table() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fathom-ingest/tests/fixtures/bigip-synthetic.conf");
    let paste = std::fs::read_to_string(path).expect("the sample ships")
        + "net route-domain /Common/tenant-a {\n    id 2\n    vlans {\n        v120\n    }\n}\n\
           net vlan /Common/v120 {\n    tag 120\n}\n\
           net self /Common/self_tenant {\n    address 10.1.20.2%2/24\n    vlan v120\n}\n";
    let mut shell = common::all_booted_shell();
    let rows = face(&shell.handle(OP_PASTE, &frame(&paste)));
    assert_eq!(rows[0].role, FACE_PASTE);
    let device = rows[0].strings[5].clone();
    // From the device itself, a device with VRFs asks which table the members are walked in;
    // the default is picked here.
    let asked = trace(&mut shell, &device, "203.0.113.10", "6 80");
    assert!(
        asked.iter().any(|r| r
            .strings
            .iter()
            .any(|s| s.contains("which table this flow uses could not be established"))),
        "{asked:#?}"
    );
    let rows = face(&shell.handle(
        OP_TRACE,
        format!("{device}\n203.0.113.10\n6 80\ndefault").as_bytes(),
    ));
    assert!(
        rows.iter().any(|r| r.role == FACE_TR_HOP
            && r.strings[3].contains("connected: 10.1.20.11 is on 10.1.20.0/24")
            && r.strings[3].contains("out on self_internal.0")),
        "{rows:#?}"
    );
    assert!(
        !rows
            .iter()
            .any(|r| r.strings.iter().any(|s| s.contains("self_tenant"))),
        "{rows:#?}"
    );
}
