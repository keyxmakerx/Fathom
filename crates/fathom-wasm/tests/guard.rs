//! `OP_GUARD_CHECK`, through the wire: a proposed change in, every refusal out, from the same
//! `fathom_workspace::guard_change` the server runs where it accepts one.

use fathom_graph::{
    Actor, BatchId, Confidence, Graph, Op, Origin, ProvenanceId, ProvenanceRecord, Timestamp,
    UserId,
};
use fathom_id::Ulid;
use fathom_ir::generated::accessors::slot_to_canon;
use fathom_ir::generated::ir_types::{EdgeKind, HostnameField, NodeKind, WifiNetworkField};
use fathom_ir::scalar::{Fqdn, Text};
use fathom_wasm::protocol::{decode_reply, ReplyView, FACE_GUARD};
use fathom_wasm::shell::Shell;
use fathom_wasm::OP_GUARD_CHECK;

const AT: u64 = 1_700_000_000_000;

fn ulid(n: u128) -> Ulid {
    Ulid::from_parts(AT, n).expect("48-bit timestamp")
}

fn prov(n: u128) -> ProvenanceRecord {
    ProvenanceRecord {
        id: ProvenanceId(ulid(1_000_000 + n)),
        origin: Origin::Hand,
        asserted_at: Timestamp(AT),
        asserted_by: Actor::User(UserId(ulid(7))),
        confidence: Confidence::Asserted,
        supersedes: None,
    }
}

/// A change document that adds a network with `ssid`, a hostname `name` (answered by a device
/// added with it, when `anchored`) and, when `selfish`, a DNS server forwarding to itself.
fn change_doc(ssid: &str, name: &str, selfish: bool, anchored: bool) -> Vec<u8> {
    let mut g = Graph::new();
    let mut values = Vec::new();
    g.begin_batch(BatchId(ulid(1)), "proposed").unwrap();
    let net = g
        .insert_node(NodeKind::WifiNetwork, ulid(10), prov(1))
        .unwrap();
    g.set_field(
        net.into(),
        WifiNetworkField::Ssid.key(),
        Text(ssid.into()),
        prov(2),
    )
    .unwrap();
    values.push(slot_to_canon(WifiNetworkField::Ssid.key(), &Text(ssid.into())).unwrap());
    let host = g
        .insert_node(NodeKind::Hostname, ulid(11), prov(3))
        .unwrap();
    g.set_field(
        host.into(),
        HostnameField::Name.key(),
        Fqdn(name.into()),
        prov(4),
    )
    .unwrap();
    values.push(slot_to_canon(HostnameField::Name.key(), &Fqdn(name.into())).unwrap());
    if anchored {
        let dev = g.insert_node(NodeKind::Device, ulid(14), prov(7)).unwrap();
        g.insert_edge(EdgeKind::ServedBy, ulid(15), host, dev, prov(8))
            .unwrap();
    }
    if selfish {
        let dns = g
            .insert_node(NodeKind::DnsServer, ulid(12), prov(5))
            .unwrap();
        g.insert_edge(EdgeKind::Forwards, ulid(13), dns, dns, prov(6))
            .unwrap();
    }
    g.end_batch().unwrap();
    let batch = g.log().last().unwrap().clone();
    let mut provenance: Vec<ProvenanceRecord> = batch
        .ops
        .iter()
        .map(|op| match op {
            Op::AddNode { prov, .. } | Op::AddEdge { prov, .. } | Op::SetField { prov, .. } => {
                g.provenance(*prov).unwrap().clone()
            }
            other => panic!("{other:?}"),
        })
        .collect();
    provenance.sort_by_key(|r| r.id);
    fathom_workspace::write_change(&fathom_workspace::Change {
        batch,
        provenance,
        values,
    })
}

fn rows(reply: &[u8]) -> Vec<Vec<String>> {
    match decode_reply(reply) {
        Ok(ReplyView::FaceRows(rows)) => rows
            .iter()
            .map(|r| {
                assert_eq!(r.role, FACE_GUARD);
                r.strings.to_vec()
            })
            .collect(),
        Ok(ReplyView::Empty) => Vec::new(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_refusal_of_a_change_comes_back_as_a_row() {
    // No estate loaded: the guards need none.
    let mut shell = Shell::new();
    let reply = shell.handle(
        OP_GUARD_CHECK,
        &change_doc(&"a".repeat(33), "localhost", true, true),
    );
    let got = rows(&reply);
    let codes: Vec<&str> = got.iter().map(|r| r[0].as_str()).collect();
    assert_eq!(
        codes,
        ["ssid-too-long", "hostname-one-label", "forwards-itself"]
    );
    assert_eq!(got[0][1], format!("wifi-network:{}", ulid(10)));
    assert_eq!(got[0][2], "ssid");
    assert!(got[0][3].contains("at most 32 octets"), "{}", got[0][3]);
    assert_eq!(got[2][2], "", "an edge has no field");
}

#[test]
fn a_change_no_guard_objects_to_answers_with_no_rows() {
    let mut shell = Shell::new();
    let reply = shell.handle(
        OP_GUARD_CHECK,
        &change_doc(&"é".repeat(16), "nas.home.arpa", false, true),
    );
    assert!(rows(&reply).is_empty(), "{reply:?}");
}

#[test]
fn a_hostname_with_nothing_to_answer_it_is_refused_on_the_design_after_the_change() {
    // The rule is about the design the change leaves, which the shell makes itself.
    let mut shell = Shell::new();
    let reply = shell.handle(
        OP_GUARD_CHECK,
        &change_doc("guest", "nas.home.arpa", false, false),
    );
    let got = rows(&reply);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0][0], "hostname-no-anchor");
    assert_eq!(got[0][1], format!("hostname:{}", ulid(11)));
    assert_eq!(got[0][2], "");
    assert!(
        got[0][3].contains("Say what answers this name"),
        "{}",
        got[0][3]
    );
}

#[test]
fn a_document_that_does_not_read_is_an_error_not_a_pass() {
    let mut shell = Shell::new();
    let reply = shell.handle(OP_GUARD_CHECK, b"not a change");
    assert!(
        matches!(decode_reply(&reply), Ok(ReplyView::Error(_))),
        "{reply:?}"
    );
}
