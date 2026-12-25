//! #444 P2: a BIG-IP HA pair is one device whose units each paste their own config. The second
//! unit's paste goes through the same gate as the first, joins the pair as its next chassis,
//! and writes only what is its own; what it reads differently is reported, never written.

use fathom_ir::bag::FieldBag;
use fathom_ir::generated::ir_types::{DeviceField, EdgeKind, NodeKind};
use fathom_wasm::protocol::{
    decode_reply, ReplyView, ERR_WELD_REFUSED, FACE_JOIN, FACE_TR_HOP, PASTE_PLATFORMS,
};
use fathom_wasm::shell::Shell;
use fathom_wasm::{OP_EQUIP_ADD, OP_EXPORT_PLAIN, OP_PASTE_INTO, OP_TRACE};

#[allow(dead_code)]
mod common;

const TS: u64 = 1_786_147_200_000;

fn fresh() -> u128 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(100);
    u128::from(N.fetch_add(10_000, std::sync::atomic::Ordering::Relaxed))
}

fn bigip() -> u8 {
    let i = PASTE_PLATFORMS.iter().position(|p| *p == "bigip").unwrap();
    ((i + 1) << 1) as u8
}

fn into_frame(display: &str, text: &str) -> Vec<u8> {
    let mut f = Vec::new();
    f.extend_from_slice(&TS.to_le_bytes());
    f.extend_from_slice(&fresh().to_le_bytes());
    f.push(bigip());
    f.extend_from_slice(&(display.len() as u16).to_le_bytes());
    f.extend_from_slice(display.as_bytes());
    f.extend_from_slice(text.as_bytes());
    f
}

fn place(shell: &mut Shell) -> String {
    let mut v = Vec::new();
    v.extend_from_slice(&TS.to_le_bytes());
    v.extend_from_slice(&fresh().to_le_bytes());
    let fields = [
        (DeviceField::Hostname.key().0, "placeholder"),
        (DeviceField::Platform.key().0, "bigip"),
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

/// One unit's config. `own` is its non-floating self IP's address; `pool_port` lets a test make
/// the units disagree; `secret` is a real-length monitor password, which must never arrive.
fn unit(host: &str, own: &str, pool_port: &str, secret: &str) -> String {
    format!(
        "sys global-settings {{
    hostname {host}
}}
cm device-group /Common/lb-pair1 {{
    devices {{
        /Common/bigip-a.example.net {{ }}
        /Common/bigip-b.example.net {{ }}
    }}
    type sync-failover
}}
cm traffic-group /Common/traffic-group-1 {{
    unit-id 1
}}
net vlan /Common/internal {{
    tag 20
}}
net self /Common/self_{host} {{
    address {own}/24
    traffic-group /Common/traffic-group-local-only
    vlan internal
}}
net self /Common/self_float {{
    address 10.20.0.10/24
    traffic-group /Common/traffic-group-1
    vlan internal
}}
ltm monitor http /Common/m1 {{
    password {secret}
}}
ltm pool /Common/web_pool {{
    members {{
        /Common/web1:{pool_port} {{
            address 10.20.0.21
        }}
        /Common/web2:80 {{
            address 10.20.0.22
        }}
    }}
}}
"
    )
}

fn rows(reply: &[u8]) -> Vec<fathom_wasm::protocol::FaceRowView> {
    match decode_reply(reply).expect("well-formed") {
        ReplyView::FaceRows(rows) => rows,
        other => panic!("expected rows, got {other:?}"),
    }
}

fn join_of(reply: &[u8]) -> Vec<(String, String, String)> {
    rows(reply)
        .into_iter()
        .filter(|r| r.role == FACE_JOIN)
        .map(|r| {
            (
                r.strings[0].clone(),
                r.strings[1].clone(),
                r.strings[2].clone(),
            )
        })
        .collect()
}

fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

#[test]
fn the_second_unit_joins_the_pair_as_its_next_chassis() {
    let mut shell = common::all_booted_shell();
    let device = place(&mut shell);
    let first = shell.handle(
        OP_PASTE_INTO,
        &into_frame(
            &device,
            &unit("bigip-a.example.net", "10.20.0.11", "80", "Mq7vR2pX9kLw"),
        ),
    );
    assert!(join_of(&first).is_empty(), "a first unit is no join");

    let second = shell.handle(
        OP_PASTE_INTO,
        &into_frame(
            &device,
            &unit("bigip-b.example.net", "10.20.0.12", "80", "Zt4nB8qY1cHs"),
        ),
    );
    let join = join_of(&second);
    let has = |o: &str, kind: &str, name: &str| {
        join.iter()
            .any(|j| j.0 == o && j.1 == kind && j.2.contains(name))
    };
    assert!(has("agrees", "Vlan", "internal"), "{join:#?}");
    assert!(
        has("agrees", "RedundancyGroup", "traffic-group-1"),
        "{join:#?}"
    );
    assert!(has("agrees", "Interface", "self_float"), "{join:#?}");
    assert!(has("agrees", "LbPool", "web_pool"), "{join:#?}");
    assert!(has("own", "Interface", "self_bigip-b"), "{join:#?}");

    // Neither password reached the reply or the design: the second paste is gated as the first.
    let plain = shell.handle(OP_EXPORT_PLAIN, &[]);
    for k in ["Mq7vR2pX9kLw", "Zt4nB8qY1cHs"] {
        assert!(!contains(&second, k), "{k} reached the reply");
        assert!(!contains(&plain, k), "{k} reached the design");
    }

    let graph = shell.estate_for_test().expect("an estate");
    assert_eq!(
        graph.nodes_of_kind(NodeKind::Device).count(),
        1,
        "the pair is one device"
    );
    assert_eq!(
        graph.nodes_of_kind(NodeKind::Capture).count(),
        2,
        "each unit's capture"
    );
    let chassis: Vec<_> = graph.nodes_of_kind(NodeKind::Chassis).collect();
    assert_eq!(chassis.len(), 2, "a chassis per unit");
    let name = fathom_ir::generated::ir_types::ChassisField::Hostname.key();
    let names: Vec<String> = chassis
        .iter()
        .filter_map(|c| c.field(name))
        .filter_map(|v| v.downcast_ref::<fathom_ir::scalar::Identifier>())
        .map(|i| i.0.clone())
        .collect();
    assert!(
        names.iter().any(|n| n == "bigip-a.example.net"),
        "{names:?}"
    );
    assert!(
        names.iter().any(|n| n == "bigip-b.example.net"),
        "{names:?}"
    );

    // The synced objects are not written twice.
    assert_eq!(graph.nodes_of_kind(NodeKind::Vlan).count(), 1);
    assert_eq!(graph.nodes_of_kind(NodeKind::RedundancyGroup).count(), 1);
    assert_eq!(graph.nodes_of_kind(NodeKind::LbPool).count(), 1);
    // Each unit's own self IP is tied to its own chassis; the floating one to neither.
    let ties: Vec<_> = graph.edges_of_kind(EdgeKind::OfUnit).collect();
    assert_eq!(ties.len(), 2, "one tie per unit's own self IP");
    assert_ne!(ties[0].to, ties[1].to, "to different chassis");
    assert_eq!(graph.edges_of_kind(EdgeKind::FloatsIn).count(), 1);
}

#[test]
fn a_unit_that_reads_differently_is_reported_and_the_pair_keeps_its_reading() {
    let mut shell = common::all_booted_shell();
    let device = place(&mut shell);
    shell.handle(
        OP_PASTE_INTO,
        &into_frame(
            &device,
            &unit("bigip-a.example.net", "10.20.0.11", "80", "Mq7vR2pX9kLw"),
        ),
    );
    let mut b = unit("bigip-b.example.net", "10.20.0.12", "8080", "Zt4nB8qY1cHs");
    b.push_str("ltm pool /Common/only_b {\n}\n");
    let second = shell.handle(OP_PASTE_INTO, &into_frame(&device, &b));
    let join = join_of(&second);
    assert!(
        join.iter()
            .any(|j| j.0 == "differs" && j.2.contains("web_pool")),
        "{join:#?}"
    );
    assert!(
        join.iter().any(|j| j.0 == "only" && j.2.contains("only_b")),
        "{join:#?}"
    );
    let graph = shell.estate_for_test().expect("an estate");
    assert_eq!(
        graph.nodes_of_kind(NodeKind::LbPool).count(),
        1,
        "only_b is not written"
    );
}

#[test]
fn a_second_paste_outside_a_pair_is_still_refused() {
    let mut shell = common::all_booted_shell();
    let device = place(&mut shell);
    let solo = "sys global-settings {\n    hostname solo.example.net\n}\nnet vlan /Common/internal {\n    tag 20\n}\n";
    shell.handle(OP_PASTE_INTO, &into_frame(&device, solo));
    let again = shell.handle(OP_PASTE_INTO, &into_frame(&device, solo));
    match decode_reply(&again).expect("well-formed") {
        ReplyView::Error(e) => {
            assert_eq!(e.code, ERR_WELD_REFUSED);
            assert!(e.detail.contains("AlreadyCaptured"), "{}", e.detail);
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    // A unit of another pair is refused too.
    let other = unit("bigip-c.example.net", "10.20.0.13", "80", "Pk3sW7dN5fGj")
        .replace("lb-pair1", "lb-pair2");
    let device2 = place(&mut shell);
    shell.handle(
        OP_PASTE_INTO,
        &into_frame(
            &device2,
            &unit("bigip-a.example.net", "10.20.0.11", "80", "Mq7vR2pX9kLw"),
        ),
    );
    match decode_reply(&shell.handle(OP_PASTE_INTO, &into_frame(&device2, &other)))
        .expect("well-formed")
    {
        ReplyView::Error(e) => assert_eq!(e.code, ERR_WELD_REFUSED),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// The group a unit names must be the pair's exactly: case and partition included. `lb-pair1`
/// printed inside `/Common` and `/Common/lb-pair1` are the same object (tmsh drops the partition
/// it lists from), but a look-alike in another case or another partition is another pair.
#[test]
fn a_look_alike_group_name_joins_no_pair() {
    let first = unit("bigip-a.example.net", "10.20.0.11", "80", "Mq7vR2pX9kLw");
    for other in [
        "/Common/LB-PAIR1",
        "/Common/Lb-pair1",
        "/Tenant1/lb-pair1",
        "/Common/lb-pair10",
    ] {
        let mut shell = common::all_booted_shell();
        let device = place(&mut shell);
        shell.handle(OP_PASTE_INTO, &into_frame(&device, &first));
        let b = unit("bigip-b.example.net", "10.20.0.12", "80", "Zt4nB8qY1cHs").replace(
            "cm device-group /Common/lb-pair1 {",
            &format!("cm device-group {} {{", other),
        );
        match decode_reply(&shell.handle(OP_PASTE_INTO, &into_frame(&device, &b)))
            .expect("well-formed")
        {
            ReplyView::Error(e) => assert_eq!(e.code, ERR_WELD_REFUSED, "{other}"),
            ReplyView::FaceRows(_) => panic!("{other:?} joined the pair named /Common/lb-pair1"),
            other => panic!("{other:?}"),
        }
    }
    // The same group, printed without its partition, is the same pair.
    let mut shell = common::all_booted_shell();
    let device = place(&mut shell);
    shell.handle(OP_PASTE_INTO, &into_frame(&device, &first));
    let b = unit("bigip-b.example.net", "10.20.0.12", "80", "Zt4nB8qY1cHs").replace(
        "cm device-group /Common/lb-pair1 {",
        "cm device-group lb-pair1 {",
    );
    assert!(!join_of(&shell.handle(OP_PASTE_INTO, &into_frame(&device, &b))).is_empty());
}

/// #444 P3, option A: a trace at the pair names the pair (its device group, without the
/// partition) and its units, never one unit, because which one is active is not recorded. One
/// unit pasted is no pair yet, and its hop keeps the device's name.
#[test]
fn a_trace_at_the_pair_names_the_pair_and_both_units() {
    let mut shell = common::all_booted_shell();
    let device = place(&mut shell);
    shell.handle(
        OP_PASTE_INTO,
        &into_frame(
            &device,
            &unit("bigip-a.example.net", "10.20.0.11", "80", "Mq7vR2pX9kLw"),
        ),
    );
    let start = |shell: &mut Shell| {
        rows(&shell.handle(OP_TRACE, format!("{device}\n10.20.0.21\n6 80").as_bytes()))
            .into_iter()
            .find(|r| r.role == FACE_TR_HOP)
            .expect("a first hop")
    };
    let one = start(&mut shell);
    assert_eq!(one.strings[1], "start");
    assert_eq!(one.strings[2], "bigip-a.example.net", "one unit is no pair");
    assert_eq!(one.strings[7].split('\n').nth(2).unwrap_or(""), "");
    assert_eq!(one.strings[3], "from this device", "one unit is a device");

    shell.handle(
        OP_PASTE_INTO,
        &into_frame(
            &device,
            &unit("bigip-b.example.net", "10.20.0.12", "80", "Zt4nB8qY1cHs"),
        ),
    );
    let pair = start(&mut shell);
    assert_eq!(pair.strings[2], "lb-pair1", "the pair, by its group");
    assert_eq!(
        pair.strings[3], "from this pair",
        "its words name the pair too"
    );
    let mut units: Vec<&str> = pair.strings[7]
        .split('\n')
        .nth(2)
        .unwrap_or("")
        .split('\t')
        .collect();
    units.sort_unstable();
    assert_eq!(units, ["bigip-a.example.net", "bigip-b.example.net"]);

    // The floating address has one holder, the pair, so a walk to it ends there.
    let to_float: Vec<_> =
        rows(&shell.handle(OP_TRACE, format!("{device}\n10.20.0.10\n").as_bytes()))
            .into_iter()
            .filter(|r| r.role == FACE_TR_HOP)
            .collect();
    let end = to_float.last().expect("hops");
    assert_eq!(
        (end.strings[1].as_str(), end.strings[2].as_str()),
        ("end", "lb-pair1"),
        "{to_float:#?}"
    );
}
