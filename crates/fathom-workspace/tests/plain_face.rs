//! The plaintext dev face (WO-05 §4.4–§4.5).
//!
//! Three headline proofs live here: **round-trip byte identity**, **version
//! present and checked**, and **the plaintext face is labelled as such**.
//!
//! The five-line vector in `PINNED` is typed in from WO-05 §4.4, never
//! regenerated from the code it checks. If the code disagrees with it, one of
//! the two is wrong and deciding which is not this test's job.

use fathom_graph::{
    Actor, BatchId, Confidence, ElementId, Graph, NodeId, Origin, ProvenanceId, ProvenanceRecord,
    Timestamp, UserId,
};
use fathom_id::Ulid;
use fathom_ir::generated::ir_types::{
    DeviceField, EdgeKind, HostService, IkeGatewayField, IkePolicyField, IkeProposalField,
    IpsecPolicyField, IpsecProposalField, IpsecVpnField, LogicalUnitField, NodeKind,
    RethInterfaceField, SiteField, TunnelInterfaceField, TunnelInterfaceTechnology,
    UsesProposalField, ZoneField, ZoneMemberField,
};
use fathom_ir::scalar::{Identifier, InterfaceName, PlatformId, Text};
use fathom_workspace::{check_plain_name, read_plain, write_plain, PlainError, PLAIN_WARNING};
use std::collections::BTreeSet;

/// WO-05 §4.4's pinned first vector, typed from the document.
///
/// Line 3 tracks `SCHEMA_VERSION` and is therefore the ONE line of this vector
/// that is not a constant of the file format: the document typed it when the
/// tree was at 0.1, ADR-0036 moved the tree to 0.2 on 2026-08-15, and ADR-0037
/// moved it to 0.3 on 2026-08-16. Subsequent bumps (0.4 relaxed cardinality,
/// 0.5 added `DhcpRelay`, 0.6 the cables session's `Cable.sheath` field and
/// two enum variants, 0.7 ADR-0050's `Rack.row`/`Rack.bay`, the `PowerSupply`
/// kind and the `FittedIn` edge, 0.8 ADR-0051 §1's `SitsOn`/`HasSurface`/`FixedTo`
/// edges, the `Surface` kind, `PhysicalPort.face` and the enum variants on
/// `PassiveNode.form`/`PhysicalPort.connector`, 0.9 ADR-0052 §3's `Capture` kind,
/// its `text`/`platform`/`line_count`/`shape` fields and the `HasCapture` edge,
/// 0.10 ADR-0053 §5's `Note` kind, its `text`/`how`/`line_count` fields, the
/// `Notable` class and the `HasNote` edge, 0.11 ADR-0058's `ContainerNetwork`/
/// `Container`/`PublishedPort` kinds, their fields, and the `HasContainerNetwork`/
/// `HasContainer`/`HasPublishedPort`/`AttachedTo`/`ParentUnit` edges, 0.12
/// ADR-0059's `Tag` kind, its `name` field, the `Taggable` class and the
/// `HasTag`/`TaggedWith` edges, 0.13 ADR-0060 step 7's `Label`/`Line` kinds
/// and `HasLabel`/`HasLine`/`LineEnd` edges, 0.16 custom fields' `FieldValue`
/// kind, its fields, the `Fieldable` class and the `HasFieldValue`
/// edge) move only this line
/// again. The payload below is
/// byte-identical across every bump, which is the useful thing this vector
/// proves — adding a kind and two edges changes the header and nothing else,
/// and adding a field or an enum variant does not even change the shape of a
/// value, so no existing workspace's body is rewritten by any of them.
///
/// **THAT IS TRUE AND IT IS NOT THE WHOLE STORY**, so it is said here rather
/// than left to be discovered: `read_plain` refuses a mismatched version on
/// THIS LINE, before the body is reached, and the migration chain is empty. A
/// 0.2 workspace is therefore unreadable by a 0.3 build regardless of the
/// payload being identical. Deliberate pre-release (nothing has shipped and
/// `schema/released/` holds no snapshot) and reasoned in ADR-0036 §5.2.
/// `pinned_header_tracks_the_schema_version` keeps the coupling honest rather
/// than leaving the next bump to discover it as a mystery diff.
const PINNED: &str = concat!(
    "fathom-plain 1\n",
    "THIS FILE IS PLAINTEXT. EVERY PROTECTION THE WORKSPACE HAS ENDS HERE.\n",
    "schema 0.58\n",
    "\n",
    r#"{"batches":[{"id":"00000000000000000000000002","label":"seed","ops":[{"add_node":{"node":"device:00000000000000000000000001","prov":"00000000000000000000000003"}}]}],"edges":[],"history":[],"nodes":[{"existence":"00000000000000000000000003","fields":{},"id":"device:00000000000000000000000001"}],"provenance":[{"asserted_at":0,"asserted_by":{"user":"00000000000000000000000004"},"confidence":"asserted","id":"00000000000000000000000003","origin":"hand"}]}"#,
    "\n",
);

/// The graph WO-05 §4.4 names, built exactly as it states it.
fn minimal_estate() -> Graph {
    let mut g = Graph::new();
    g.begin_batch(BatchId(Ulid(2)), "seed").expect("open");
    g.insert_node(
        NodeKind::Device,
        Ulid(1),
        ProvenanceRecord {
            id: ProvenanceId(Ulid(3)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(Ulid(4))),
            confidence: Confidence::Asserted,
            supersedes: None,
        },
    )
    .expect("bare device");
    g.end_batch().expect("close");
    g
}

const AT: u64 = 1_700_000_000_000;

fn ulid(n: u128) -> Ulid {
    Ulid::from_parts(AT, n).expect("48-bit timestamp")
}

fn prov(n: u128) -> ProvenanceRecord {
    ProvenanceRecord {
        id: ProvenanceId(ulid(1_000_000 + n)),
        origin: Origin::Hand,
        asserted_at: Timestamp(AT),
        asserted_by: Actor::User(UserId(ulid(u128::MAX))),
        confidence: Confidence::Asserted,
        supersedes: None,
    }
}

/// `11` §15's side-1 slice, plus a second batch that exercises the shapes a
/// one-batch estate never reaches: a superseded value, a clear, a tombstone
/// cascade — and therefore all four op kinds and all three presence states.
fn worked_example() -> Graph {
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "paste srx-a-01")
        .expect("open");

    let node = |g: &mut Graph, kind: NodeKind, n: u128| {
        g.insert_node(kind, ulid(n), prov(n)).expect("bare node")
    };
    let site = node(&mut g, NodeKind::Site, 1);
    let device = node(&mut g, NodeKind::Device, 2);
    let reth = node(&mut g, NodeKind::RethInterface, 3);
    let reth_unit = node(&mut g, NodeKind::LogicalUnit, 4);
    let st0 = node(&mut g, NodeKind::TunnelInterface, 5);
    let st0_unit = node(&mut g, NodeKind::LogicalUnit, 6);
    let zone_vpn = node(&mut g, NodeKind::Zone, 7);
    let zone_wan = node(&mut g, NodeKind::Zone, 8);
    let ike_proposal = node(&mut g, NodeKind::IkeProposal, 9);
    let ike_policy = node(&mut g, NodeKind::IkePolicy, 10);
    let ike_gateway = node(&mut g, NodeKind::IkeGateway, 11);
    let ipsec_proposal = node(&mut g, NodeKind::IpsecProposal, 12);
    let ipsec_policy = node(&mut g, NodeKind::IpsecPolicy, 13);
    let ipsec_vpn = node(&mut g, NodeKind::IpsecVpn, 14);

    let edge = |g: &mut Graph, kind: EdgeKind, from: NodeId, to: NodeId, n: u128| {
        g.insert_edge(kind, ulid(n), from, to, prov(n))
            .expect("edge")
    };
    edge(&mut g, EdgeKind::HasDevice, site, device, 20);
    edge(&mut g, EdgeKind::HasInterface, device, reth, 21);
    edge(&mut g, EdgeKind::HasUnit, reth, reth_unit, 22);
    edge(&mut g, EdgeKind::HasInterface, device, st0, 23);
    edge(&mut g, EdgeKind::HasUnit, st0, st0_unit, 24);
    edge(&mut g, EdgeKind::HasZone, device, zone_vpn, 25);
    edge(&mut g, EdgeKind::HasZone, device, zone_wan, 26);
    let member_vpn = edge(&mut g, EdgeKind::ZoneMember, zone_vpn, st0_unit, 27);
    let member_wan = edge(&mut g, EdgeKind::ZoneMember, zone_wan, reth_unit, 28);
    edge(&mut g, EdgeKind::HasIkeProposal, device, ike_proposal, 29);
    edge(&mut g, EdgeKind::HasIkePolicy, device, ike_policy, 30);
    edge(&mut g, EdgeKind::HasIkeGateway, device, ike_gateway, 31);
    edge(
        &mut g,
        EdgeKind::HasIpsecProposal,
        device,
        ipsec_proposal,
        32,
    );
    edge(&mut g, EdgeKind::HasIpsecPolicy, device, ipsec_policy, 33);
    edge(&mut g, EdgeKind::HasIpsecVpn, device, ipsec_vpn, 34);
    let uses_ike_proposal = edge(&mut g, EdgeKind::UsesProposal, ike_policy, ike_proposal, 35);
    edge(&mut g, EdgeKind::UsesIkePolicy, ike_gateway, ike_policy, 36);
    edge(
        &mut g,
        EdgeKind::ExternalInterface,
        ike_gateway,
        reth_unit,
        37,
    );
    edge(&mut g, EdgeKind::UsesIkeGateway, ipsec_vpn, ike_gateway, 38);
    let uses_ipsec_proposal = edge(
        &mut g,
        EdgeKind::UsesProposal,
        ipsec_policy,
        ipsec_proposal,
        39,
    );
    edge(
        &mut g,
        EdgeKind::UsesIpsecPolicy,
        ipsec_vpn,
        ipsec_policy,
        40,
    );
    edge(&mut g, EdgeKind::BindsInterface, ipsec_vpn, st0_unit, 41);

    g.set_field(
        ElementId::Node(site),
        SiteField::Name.key(),
        Text("Site A".to_owned()),
        prov(100),
    )
    .expect("Site.name");
    g.set_field(
        ElementId::Node(device),
        DeviceField::Hostname.key(),
        Identifier("srx-a-01".to_owned()),
        prov(101),
    )
    .expect("Device.hostname");
    g.set_field(
        ElementId::Node(device),
        DeviceField::Platform.key(),
        PlatformId("junos-srx".to_owned()),
        prov(102),
    )
    .expect("Device.platform");
    g.set_field(
        ElementId::Node(reth),
        RethInterfaceField::Name.key(),
        InterfaceName("reth0".to_owned()),
        prov(103),
    )
    .expect("reth0");
    g.set_field(
        ElementId::Node(reth_unit),
        LogicalUnitField::Index.key(),
        0u32,
        prov(104),
    )
    .expect("reth0.0");
    g.set_field(
        ElementId::Node(st0),
        TunnelInterfaceField::Name.key(),
        InterfaceName("st0".to_owned()),
        prov(105),
    )
    .expect("st0");
    g.set_field(
        ElementId::Node(st0),
        TunnelInterfaceField::Technology.key(),
        TunnelInterfaceTechnology::IpsecVti,
        prov(106),
    )
    .expect("st0 technology");
    g.set_field(
        ElementId::Node(st0_unit),
        LogicalUnitField::Index.key(),
        0u32,
        prov(107),
    )
    .expect("st0.0");
    g.set_field(
        ElementId::Node(zone_vpn),
        ZoneField::Name.key(),
        Identifier("VPN".to_owned()),
        prov(108),
    )
    .expect("zone VPN");
    g.set_field(
        ElementId::Node(zone_wan),
        ZoneField::Name.key(),
        Identifier("WAN".to_owned()),
        prov(109),
    )
    .expect("zone WAN");
    g.assert_absent(
        ElementId::Edge(member_vpn),
        ZoneMemberField::HostInboundSystemServices.key(),
        prov(110),
    )
    .expect("piece #2");
    g.set_field(
        ElementId::Edge(member_wan),
        ZoneMemberField::HostInboundSystemServices.key(),
        BTreeSet::from([HostService::Ike]),
        prov(111),
    )
    .expect("piece #3");
    for (element, key, name, n) in [
        (
            ike_proposal,
            IkeProposalField::Name.key(),
            "IKE-P1",
            112u128,
        ),
        (ike_policy, IkePolicyField::Name.key(), "IKE-POL", 113),
        (ike_gateway, IkeGatewayField::Name.key(), "GW-B", 114),
        (
            ipsec_proposal,
            IpsecProposalField::Name.key(),
            "IPSEC-P2",
            115,
        ),
        (ipsec_policy, IpsecPolicyField::Name.key(), "IPSEC-POL", 116),
        (ipsec_vpn, IpsecVpnField::Name.key(), "VPN-B", 117),
    ] {
        g.set_field(
            ElementId::Node(element),
            key,
            Identifier(name.to_owned()),
            prov(n),
        )
        .expect("name");
    }
    g.set_field(
        ElementId::Edge(uses_ike_proposal),
        UsesProposalField::Ordinal.key(),
        1u8,
        prov(118),
    )
    .expect("proposal ordinal");
    g.set_field(
        ElementId::Edge(uses_ipsec_proposal),
        UsesProposalField::Ordinal.key(),
        1u8,
        prov(119),
    )
    .expect("proposal ordinal");
    g.end_batch().expect("close");

    g.begin_batch(BatchId(ulid(500)), "rename, clear, retire")
        .expect("open");
    g.set_field(
        ElementId::Node(device),
        DeviceField::Hostname.key(),
        Identifier("srx-a-02".to_owned()),
        prov(200),
    )
    .expect("rename");
    g.clear_field(ElementId::Node(zone_wan), ZoneField::Name.key(), prov(201))
        .expect("clear");
    g.tombstone(
        ElementId::Edge(member_vpn),
        Timestamp(AT + 1),
        fathom_graph::Actor::User(fathom_graph::UserId::LOCAL),
    )
    .expect("tombstone");
    g.end_batch().expect("close");
    g
}

#[test]
fn minimal_estate_matches_the_pinned_vector() {
    let bytes = write_plain(&minimal_estate()).expect("writes");
    assert_eq!(
        String::from_utf8(bytes).expect("UTF-8"),
        PINNED,
        "the constructed bytes and WO-05 §4.4's pinned vector must agree"
    );
}

#[test]
fn worked_example_round_trips_byte_identical() {
    let first = write_plain(&worked_example()).expect("writes");
    let reloaded = read_plain(&first).expect("reads");
    let second = write_plain(&reloaded).expect("writes again");
    assert_eq!(first, second, "write -> read -> write is byte-identical");
}

/// ADR-0053 §1 and §4: the fifth op, and the two optional batch keys, through
/// the wire and back.
#[test]
fn revive_and_batch_fields_round_trip_byte_identical() {
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    let device = g
        .insert_node(NodeKind::Device, ulid(1), prov(1))
        .expect("device");
    g.end_batch().expect("close");

    g.begin_batch(BatchId(ulid(2)), "remove device")
        .expect("open");
    g.tombstone(
        ElementId::Node(device),
        Timestamp(AT + 1),
        Actor::User(UserId::LOCAL),
    )
    .expect("tombstone");
    let removed = g.end_batch().expect("close");

    g.begin_batch(BatchId(ulid(3)), "undo of remove device")
        .expect("open");
    g.set_batch_reverses(removed).expect("reverses");
    g.set_batch_comment(Text("bring it back".to_owned()))
        .expect("comment");
    g.revive(
        ElementId::Node(device),
        Timestamp(AT + 2),
        Actor::User(UserId::LOCAL),
    )
    .expect("revive");
    g.end_batch().expect("close");

    let first = write_plain(&g).expect("writes");
    let reloaded = read_plain(&first).expect("reads");
    let second = write_plain(&reloaded).expect("writes again");
    assert_eq!(first, second, "write -> read -> write is byte-identical");

    let text = String::from_utf8(first).expect("UTF-8");
    assert!(
        text.contains(r#"{"revive":"#),
        "the fifth op has its own tag"
    );
    assert!(
        text.contains(r#""comment":"bring it back""#),
        "the comment is written when present"
    );
    assert!(
        text.contains(r#""reverses":"#),
        "reverses is written when present"
    );
}

/// An ordinary batch sets neither key, and the wire says so by omission —
/// `PINNED` itself already proves this for `minimal_estate`'s one batch, so
/// this only pins the negative in words.
#[test]
fn a_batch_with_neither_key_omits_both() {
    let bytes = write_plain(&minimal_estate()).expect("writes");
    let text = String::from_utf8(bytes).expect("UTF-8");
    assert!(!text.contains("\"comment\""));
    assert!(!text.contains("\"reverses\""));
}

#[test]
fn empty_graph_round_trips_byte_identical() {
    let first = write_plain(&Graph::new()).expect("writes");
    let reloaded = read_plain(&first).expect("reads");
    assert_eq!(write_plain(&reloaded).expect("writes again"), first);
}

#[test]
fn banner_is_line_two_verbatim() {
    for bytes in [
        write_plain(&Graph::new()).expect("writes"),
        write_plain(&minimal_estate()).expect("writes"),
        write_plain(&worked_example()).expect("writes"),
    ] {
        let text = String::from_utf8(bytes).expect("UTF-8");
        let line2 = text.split('\n').nth(1).expect("a second line");
        assert_eq!(line2, PLAIN_WARNING);
    }
}

#[test]
fn face_version_2_refused_by_name() {
    let bumped = PINNED.replacen("fathom-plain 1", "fathom-plain 2", 1);
    match read_plain(bumped.as_bytes()).err() {
        Some(PlainError::UnsupportedFaceVersion { found }) => assert_eq!(found, "2"),
        other => panic!("a future face version must refuse by name: {other:?}"),
    }
}

/// The one line of `PINNED` that is not a format constant. Without this, the
/// next schema bump shows up as an unexplained golden-vector diff and the
/// tempting fix is to edit the vector until it passes.
#[test]
fn pinned_header_tracks_the_schema_version() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    assert!(
        PINNED.contains(&format!("\nschema {SCHEMA_VERSION}\n")),
        "PINNED's line 3 is stale: the tree is at {SCHEMA_VERSION}. Retype line 3 \
         and leave the payload alone — if the payload also moved, that is a \
         wire-format change and a different conversation."
    );
}

#[test]
fn schema_version_mismatch_refused_by_name() {
    // Any version that is NOT the tree's, so this keeps testing a mismatch
    // after every bump. 0.1 is the deliberate choice: it is the version this
    // build genuinely can no longer read, so the test doubles as the
    // downgrade case — an older workspace meeting a newer build.
    //
    // Both halves are taken from `SCHEMA_VERSION` rather than typed. The
    // comment above already promised this test "keeps testing a mismatch after
    // every bump" while the code named 0.2 twice, so ADR-0037's bump broke it
    // in two places and neither failure said what was actually wrong — the
    // `replacen` silently matched nothing and the file read cleanly, which is a
    // test that stops testing rather than one that fails. `PINNED`'s line 3 is
    // pinned to the constant by the test directly above, so this substitution
    // cannot miss.
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let bumped = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.1", 1);
    assert_ne!(bumped, PINNED, "the substitution must have landed");
    match read_plain(bumped.as_bytes()).err() {
        Some(PlainError::SchemaVersionMismatch { found, supported }) => {
            assert_eq!(found, "0.1");
            assert_eq!(supported, SCHEMA_VERSION);
        }
        other => panic!("a schema version difference must refuse by name: {other:?}"),
    }
}

/// A design saved at 0.10 (ADR-0058) still keeps opening at 0.14 — there is
/// no migration chain, so nothing shipped since is allowed to narrow what
/// already opened. Saving it again writes the current version.
#[test]
fn a_0_10_vector_opens_and_writes_0_14() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let at_0_10 = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.10", 1);
    assert_ne!(at_0_10, PINNED, "the substitution must have landed");
    let graph = read_plain(at_0_10.as_bytes()).expect("a 0.10 payload opens");
    let rewritten = write_plain(&graph).expect("writes");
    assert_eq!(
        String::from_utf8(rewritten).expect("UTF-8"),
        PINNED,
        "saving a 0.10 design writes the current schema version, byte-identical otherwise"
    );
}

/// ADR-0059 decision 9: a design saved at 0.11 keeps opening at 0.14, and
/// saving it again writes the current version, not the one it arrived at.
#[test]
fn a_0_11_vector_opens_and_writes_0_14() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let at_0_11 = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.11", 1);
    assert_ne!(at_0_11, PINNED, "the substitution must have landed");
    let graph = read_plain(at_0_11.as_bytes()).expect("a 0.11 payload opens");
    let rewritten = write_plain(&graph).expect("writes");
    assert_eq!(
        String::from_utf8(rewritten).expect("UTF-8"),
        PINNED,
        "saving a 0.11 design writes the current schema version, byte-identical otherwise"
    );
}

/// Four older versions are accepted, accumulated rather than replaced.
/// Anything else, including a version older than all of them, still refuses.
#[test]
fn an_unlisted_older_version_still_refused() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let at_0_9 = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.9", 1);
    match read_plain(at_0_9.as_bytes()).err() {
        Some(PlainError::SchemaVersionMismatch { found, .. }) => assert_eq!(found, "0.9"),
        other => panic!("0.9 is not an accepted older version: {other:?}"),
    }
}

/// ADR-0058 decision 6's second half: a 0.10 header cannot legitimately
/// hold a kind 0.11 added, because 0.10's editor never had it. Caught, not
/// opened.
#[test]
fn a_0_10_payload_holding_a_0_11_kind_is_refused() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::ContainerNetwork, ulid(1), prov(1))
        .expect("container network");
    g.end_batch().expect("close");
    let at_current = write_plain(&g).expect("writes");
    let text = String::from_utf8(at_current).expect("UTF-8");
    let at_0_10 = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.10", 1);
    assert_ne!(at_0_10, text, "the substitution must have landed");
    match read_plain(at_0_10.as_bytes()).err() {
        Some(PlainError::KindNotInDeclaredVersion {
            declared_version,
            element_kind,
        }) => {
            assert_eq!(declared_version, "0.10");
            assert_eq!(element_kind, "ContainerNetwork");
        }
        other => panic!("a 0.11-only kind under a 0.10 header must refuse: {other:?}"),
    }
}

/// ADR-0059 decision 9's second half: a 0.10 header cannot legitimately
/// hold a kind 0.12 added either — the same refusal a 0.11-only kind gets,
/// one version further back.
#[test]
fn a_0_10_payload_holding_a_0_12_kind_is_refused() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::Tag, ulid(1), prov(1)).expect("tag");
    g.end_batch().expect("close");
    let at_current = write_plain(&g).expect("writes");
    let text = String::from_utf8(at_current).expect("UTF-8");
    let at_0_10 = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.10", 1);
    assert_ne!(at_0_10, text, "the substitution must have landed");
    match read_plain(at_0_10.as_bytes()).err() {
        Some(PlainError::KindNotInDeclaredVersion {
            declared_version,
            element_kind,
        }) => {
            assert_eq!(declared_version, "0.10");
            assert_eq!(element_kind, "Tag");
        }
        other => panic!("a 0.12-only kind under a 0.10 header must refuse: {other:?}"),
    }
}

/// A design saved at 0.12 or 0.13 keeps opening at 0.14; saving it again
/// writes 0.14.
#[test]
fn a_0_12_and_0_13_vectors_open_and_write_0_14() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    for old in ["0.12", "0.13"] {
        let at_old = PINNED.replacen(
            &format!("schema {SCHEMA_VERSION}"),
            &format!("schema {old}"),
            1,
        );
        assert_ne!(at_old, PINNED, "the substitution must have landed");
        let graph = read_plain(at_old.as_bytes()).unwrap_or_else(|e| panic!("{old} opens: {e:?}"));
        let rewritten = write_plain(&graph).expect("writes");
        assert_eq!(
            String::from_utf8(rewritten).expect("UTF-8"),
            PINNED,
            "saving a {old} design writes the current schema version, byte-identical otherwise"
        );
    }
}

/// Custom fields (0.14): a 0.12 or 0.13 header cannot hold a `FieldValue`,
/// its editor never had one; the same payload under 0.14 round-trips.
#[test]
fn an_older_payload_holding_a_0_14_kind_is_refused() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::FieldValue, ulid(1), prov(1))
        .expect("field value");
    g.end_batch().expect("close");
    let at_current = write_plain(&g).expect("writes");
    let text = String::from_utf8(at_current).expect("UTF-8");
    assert!(text.contains(&format!("schema {SCHEMA_VERSION}")));
    let again = read_plain(text.as_bytes()).expect("a 0.14 payload holding a FieldValue opens");
    assert_eq!(
        String::from_utf8(write_plain(&again).expect("writes")).expect("UTF-8"),
        text,
        "a 0.14 FieldValue round-trips"
    );
    for old in ["0.10", "0.11", "0.12", "0.13"] {
        let at_old = text.replacen(
            &format!("schema {SCHEMA_VERSION}"),
            &format!("schema {old}"),
            1,
        );
        assert_ne!(at_old, text, "the substitution must have landed");
        match read_plain(at_old.as_bytes()).err() {
            Some(PlainError::KindNotInDeclaredVersion {
                declared_version,
                element_kind,
            }) => {
                assert_eq!(declared_version, old);
                assert_eq!(element_kind, "FieldValue");
            }
            other => panic!("a 0.14-only kind under a {old} header must refuse: {other:?}"),
        }
    }
}

/// Decision 9's second half: a 0.11 header cannot legitimately hold a kind
/// 0.12 added, because 0.11's editor never had it. Caught, not opened.
#[test]
fn a_0_11_payload_holding_a_0_12_kind_is_refused() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::Tag, ulid(1), prov(1)).expect("tag");
    g.end_batch().expect("close");
    let at_0_12 = write_plain(&g).expect("writes");
    let text = String::from_utf8(at_0_12).expect("UTF-8");
    let at_0_11 = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.11", 1);
    assert_ne!(at_0_11, text, "the substitution must have landed");
    match read_plain(at_0_11.as_bytes()).err() {
        Some(PlainError::KindNotInDeclaredVersion {
            declared_version,
            element_kind,
        }) => {
            assert_eq!(declared_version, "0.11");
            assert_eq!(element_kind, "Tag");
        }
        other => panic!("a 0.12-only kind under a 0.11 header must refuse: {other:?}"),
    }
}

#[test]
fn missing_banner_refused() {
    // A file whose warning has been edited away is refused, not tolerated.
    let stripped = PINNED.replacen(PLAIN_WARNING, "# nothing to see here", 1);
    assert!(matches!(
        read_plain(stripped.as_bytes()).err(),
        Some(PlainError::MissingPlaintextBanner)
    ));
    // Even a single byte of difference.
    let nudged = PINNED.replacen(PLAIN_WARNING, &PLAIN_WARNING.replace('.', "!"), 1);
    assert!(matches!(
        read_plain(nudged.as_bytes()).err(),
        Some(PlainError::MissingPlaintextBanner)
    ));
}

#[test]
fn sealed_magic_refused_as_not_plain() {
    // 32 §7.1's envelope magic: "FTHM\x1fREC".
    let mut sealed = vec![0x46, 0x54, 0x48, 0x4D, 0x1F, 0x52, 0x45, 0x43];
    sealed.extend_from_slice(&[0x01, 0x01, 0x00, 0x00]);
    assert!(matches!(
        read_plain(&sealed).err(),
        Some(PlainError::NotPlainFace)
    ));
    // And an ordinary text file is not this face either.
    assert!(matches!(
        read_plain(b"hello\n\n\n\n{}\n").err(),
        Some(PlainError::NotPlainFace)
    ));
}

#[test]
fn trailing_bytes_refused() {
    let mut extra = PINNED.as_bytes().to_vec();
    extra.push(b'x');
    match read_plain(&extra).err() {
        Some(PlainError::Json(e)) => {
            assert_eq!(e.reason, fathom_canon::ParseReason::TrailingBytes)
        }
        other => panic!("a byte after the final LF must refuse: {other:?}"),
    }
}

#[test]
fn noncanonical_ulid_in_body_refused() {
    // The same value, a second spelling: Crockford's `O` aliases `0`.
    let respelled = PINNED.replacen(
        r#""existence":"00000000000000000000000003""#,
        r#""existence":"O0000000000000000000000003""#,
        1,
    );
    assert_ne!(respelled, PINNED, "the vector must actually change");
    assert!(matches!(
        read_plain(respelled.as_bytes()).err(),
        Some(PlainError::Id(fathom_graph::IdParseError::NonCanonicalUlid))
    ));
    // And in a composite id's ULID segment.
    let respelled = PINNED.replacen(
        r#""id":"device:00000000000000000000000001""#,
        r#""id":"device:O0000000000000000000000001""#,
        1,
    );
    assert!(matches!(
        read_plain(respelled.as_bytes()).err(),
        Some(PlainError::Id(fathom_graph::IdParseError::NonCanonicalUlid))
    ));
}

#[test]
fn masquerading_names_refused() {
    for name in [
        "site-b.fathom",
        "x.frec",
        "y.fathom.fplain",
        "z.fcap",
        "m.fm",
    ] {
        assert!(
            matches!(
                check_plain_name(name).err(),
                Some(PlainError::MasqueradingName { .. })
            ),
            "{name} must not be worn by these bytes"
        );
    }
    assert!(matches!(
        check_plain_name("notes.txt").err(),
        Some(PlainError::NotPlainExtension { .. })
    ));
    assert!(check_plain_name("site-b.fplain").is_ok());
}

/// ADR-0060 step 7: a 0.12 design keeps opening at 0.14, and a 0.12 header
/// cannot hold a kind 0.13 added.
#[test]
fn a_0_12_header_opens_but_cannot_hold_a_0_13_kind() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let at_0_12 = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.12", 1);
    assert_ne!(at_0_12, PINNED, "the substitution must have landed");
    read_plain(at_0_12.as_bytes()).expect("a 0.12 payload opens");

    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::Label, ulid(1), prov(1))
        .expect("label");
    g.end_batch().expect("close");
    let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
    let old = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.12", 1);
    match read_plain(old.as_bytes()).err() {
        Some(PlainError::KindNotInDeclaredVersion {
            declared_version,
            element_kind,
        }) => {
            assert_eq!(declared_version, "0.12");
            assert_eq!(element_kind, "Label");
        }
        other => panic!("a 0.13-only kind under a 0.12 header must refuse: {other:?}"),
    }
}

/// ADR-0061 round 7: a 0.13 design keeps opening at 0.15, and a 0.13 header
/// cannot hold a plan.
#[test]
fn a_0_13_header_opens_but_cannot_hold_a_plan() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let at_0_13 = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.13", 1);
    assert_ne!(at_0_13, PINNED, "the substitution must have landed");
    read_plain(at_0_13.as_bytes()).expect("a 0.13 payload opens");

    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::MaintenancePlan, ulid(1), prov(1))
        .expect("plan");
    g.end_batch().expect("close");
    let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
    let old = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.13", 1);
    match read_plain(old.as_bytes()).err() {
        Some(PlainError::KindNotInDeclaredVersion {
            declared_version,
            element_kind,
        }) => {
            assert_eq!(declared_version, "0.13");
            assert_eq!(element_kind, "MaintenancePlan");
        }
        other => panic!("a 0.15-only kind under a 0.13 header must refuse: {other:?}"),
    }
}

/// A 0.14 header opens, and cannot hold a plan.
#[test]
fn a_0_14_header_opens_but_cannot_hold_a_plan() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let at_0_14 = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.14", 1);
    read_plain(at_0_14.as_bytes()).expect("a 0.14 payload opens");

    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::MaintenancePlan, ulid(1), prov(1))
        .expect("plan");
    g.end_batch().expect("close");
    let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
    let old = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.14", 1);
    assert!(matches!(
        read_plain(old.as_bytes()).err(),
        Some(PlainError::KindNotInDeclaredVersion { .. })
    ));
}

/// ADR-0061 troubleshooting: 0.15, 0.16 and 0.17 designs keep opening at 0.18, and no header
/// can hold an issue.
#[test]
fn a_0_15_to_0_17_header_opens_but_cannot_hold_an_issue() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    for old_version in ["0.15", "0.16", "0.17"] {
        let older = PINNED.replacen(
            &format!("schema {SCHEMA_VERSION}"),
            &format!("schema {old_version}"),
            1,
        );
        assert_ne!(older, PINNED, "the substitution must have landed");
        read_plain(older.as_bytes()).expect("an older payload opens");

        let mut g = Graph::new();
        g.begin_batch(BatchId(ulid(0)), "build").expect("open");
        g.insert_node(NodeKind::Issue, ulid(1), prov(1))
            .expect("issue");
        g.end_batch().expect("close");
        let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
        let old = text.replacen(
            &format!("schema {SCHEMA_VERSION}"),
            &format!("schema {old_version}"),
            1,
        );
        match read_plain(old.as_bytes()).err() {
            Some(PlainError::KindNotInDeclaredVersion {
                declared_version,
                element_kind,
            }) => {
                assert_eq!(declared_version, old_version);
                assert_eq!(element_kind, "Issue");
            }
            other => panic!("a 0.18-only kind under a {old_version} header must refuse: {other:?}"),
        }
    }
}

/// The ticked ideas (0.20) add only fields and an enum variant, so a 0.19 design opens and
/// may hold everything 0.19 had, a firmware target included.
#[test]
fn a_0_19_header_opens_and_holds_a_firmware_target() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.19", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.19 payload opens");

    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::FirmwareTarget, ulid(1), prov(1))
        .expect("firmware target");
    g.end_batch().expect("close");
    let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
    let old = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.19", 1);
    read_plain(old.as_bytes()).expect("a firmware target is legitimate under a 0.19 header");
}

/// Round 15's quality-of-life items (0.21) add only `PhysicalPort.mac`, so a 0.20 design opens.
#[test]
fn a_0_20_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.20", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.20 payload opens");
}

/// The describe-a-model builder (0.22) adds only port faces, so a 0.21 design opens.
#[test]
fn a_0_21_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.21", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.21 payload opens");
}

/// Cable runs and ties (0.23) add kinds: a 0.22 design opens, but none of the older accepted
/// headers may hold a run, a tie or a `Ties` edge.
#[test]
fn a_0_22_header_opens_and_older_ones_refuse_a_cable_run() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.22", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.22 payload opens");

    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::CableRun, ulid(1), prov(1))
        .expect("cable run");
    g.end_batch().expect("close");
    let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
    read_plain(text.as_bytes()).expect("a cable run is legitimate under the current header");
    for old_version in ["0.10", "0.15", "0.19", "0.20", "0.21", "0.22"] {
        let old = text.replacen(
            &format!("schema {SCHEMA_VERSION}"),
            &format!("schema {old_version}"),
            1,
        );
        match read_plain(old.as_bytes()).err() {
            Some(PlainError::KindNotInDeclaredVersion {
                declared_version,
                element_kind,
            }) => {
                assert_eq!(declared_version, old_version);
                assert_eq!(element_kind, "CableRun");
            }
            other => panic!("a 0.23-only kind under a {old_version} header must refuse: {other:?}"),
        }
    }
}

/// Missing links (0.24) add one optional `Cable` field and no kind, so a 0.23 design opens and may
/// hold the cable runs and ties that arrived with 0.23.
#[test]
fn a_0_23_header_opens_and_holds_a_cable_run() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.23", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.23 payload opens");

    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::CableRun, ulid(1), prov(1))
        .expect("cable run");
    g.end_batch().expect("close");
    let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
    let old = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.23", 1);
    read_plain(old.as_bytes()).expect("a 0.23 header may hold a cable run");
}

/// The LAG plan step (0.25) adds one enum variant and no kind, so a 0.24 design opens.
#[test]
fn a_0_24_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.24", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.24 payload opens");
}

/// Mesh VPNs (0.26) add kinds: a 0.25 design opens, but no older accepted header may hold a VPN.
#[test]
fn a_0_25_header_opens_and_older_ones_refuse_a_vpn() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.25", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.25 payload opens");

    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::OverlayNetwork, ulid(1), prov(1))
        .expect("vpn");
    g.end_batch().expect("close");
    let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
    read_plain(text.as_bytes()).expect("a VPN is legitimate under the current header");
    for old_version in ["0.10", "0.19", "0.23", "0.24", "0.25"] {
        let old = text.replacen(
            &format!("schema {SCHEMA_VERSION}"),
            &format!("schema {old_version}"),
            1,
        );
        match read_plain(old.as_bytes()).err() {
            Some(PlainError::KindNotInDeclaredVersion {
                declared_version,
                element_kind,
            }) => {
                assert_eq!(declared_version, old_version);
                assert_eq!(element_kind, "OverlayNetwork");
            }
            other => panic!("a 0.26-only kind under a {old_version} header must refuse: {other:?}"),
        }
    }
}

/// The lesson builder (0.27) adds kinds: a 0.26 design opens, and no older header may hold a lesson.
#[test]
fn a_0_26_header_opens_but_cannot_hold_a_lesson() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.26", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.26 payload opens");
    for kind in [NodeKind::Lesson, NodeKind::LessonStep] {
        let mut g = Graph::new();
        g.begin_batch(BatchId(ulid(0)), "build").expect("open");
        g.insert_node(kind, ulid(1), prov(1)).expect("lesson");
        g.end_batch().expect("close");
        let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
        let old = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.26", 1);
        assert!(
            read_plain(old.as_bytes()).is_err(),
            "a 0.26 header cannot hold {kind:?}"
        );
    }
}

/// Cards (0.28) add kinds: a 0.27 design opens, and no older header may hold a card.
#[test]
fn a_0_27_header_opens_but_cannot_hold_a_card() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.27", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.27 payload opens");
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::Card, ulid(1), prov(1))
        .expect("card");
    g.end_batch().expect("close");
    let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
    let old = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.27", 1);
    assert!(
        read_plain(old.as_bytes()).is_err(),
        "a 0.27 header cannot hold a Card"
    );
}

/// The room builder (0.29) adds kinds: a 0.28 design opens, and no older header may hold a room.
#[test]
fn a_0_28_header_opens_but_cannot_hold_a_room() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.28", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.28 payload opens");
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::Room, ulid(1), prov(1))
        .expect("room");
    g.end_batch().expect("close");
    let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
    let old = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.28", 1);
    assert!(
        read_plain(old.as_bytes()).is_err(),
        "a 0.28 header cannot hold a Room"
    );
}

/// Stock (0.30) adds kinds: a 0.29 design opens, and no older header may hold a spare.
#[test]
fn a_0_29_header_opens_but_cannot_hold_a_spare() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.29", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.29 payload opens");
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::StockItem, ulid(1), prov(1))
        .expect("stock item");
    g.end_batch().expect("close");
    let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
    let old = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.29", 1);
    assert!(
        read_plain(old.as_bytes()).is_err(),
        "a 0.29 header cannot hold a StockItem"
    );
}

/// A device's own chosen version (0.31) adds only a field: a 0.30 design opens.
#[test]
fn a_0_30_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.30", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.30 payload opens");
}

/// Links between sites (0.32) add only fields: a 0.31 design opens as it is.
#[test]
fn a_0_31_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.31", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.31 payload opens");
}

/// The plan-to-maintenance flow (0.33) adds only fields: a 0.32 design opens as it is.
#[test]
fn a_0_32_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.32", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.32 payload opens");
}

/// Termix in the work (0.34) adds only fields: a 0.33 design opens as it is.
#[test]
fn a_0_33_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.33", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.33 payload opens");
}

/// The Work tab's ticket parts (0.35) add only fields: a 0.34 design opens as it is.
#[test]
fn a_0_34_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.34", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.34 payload opens");
}

/// The IP plan store (0.36) adds kinds no design may hold: a 0.35 design opens as it is.
#[test]
fn a_0_35_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.35", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.35 payload opens");
}

/// A plan called off (0.37) adds one enum variant: a 0.36 design opens as it is.
#[test]
fn a_0_36_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.36", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.36 payload opens");
}

/// A plan's team (0.38) adds one optional field: a 0.37 design opens as it is.
#[test]
fn a_0_37_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.37", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.37 payload opens");
}

/// NAT on firewalls (0.39) adds a kind, an edge and a field: a 0.38 design opens as it is.
#[test]
fn a_0_38_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.38", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.38 payload opens");
}

/// Plaintext management (0.41) adds two optional fields: a 0.40 design opens as it is.
#[test]
fn a_0_40_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.40", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.40 payload opens");
}

/// Where a thing sits along a shelf (0.40) adds one optional field: a 0.39 design opens as it is.
#[test]
fn a_0_39_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.39", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.39 payload opens");
}

/// `ups` and `pdu` on `Device.role` (0.42) add two enum variants: a 0.41 design opens as it is.
#[test]
fn a_0_41_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.41", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.41 payload opens");
}

/// Load balancers (0.43) add kinds only: a 0.42 design opens as it is.
#[test]
fn a_0_42_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.42", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.42 payload opens");
}

/// StockItem joining Docable (0.44) widens what a DocOn may point at: a 0.43 design opens as it is.
#[test]
fn a_0_43_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.43", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.43 payload opens");
}

/// Shipments on spares (0.45) add a variant and two optional fields: a 0.44 design opens as it is.
#[test]
fn a_0_44_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.44", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.44 payload opens");
}

/// A doc's kind (0.46) adds one optional field: a 0.45 design opens as it is.
#[test]
fn a_0_45_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.45", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.45 payload opens");
}

/// Wi-Fi networks, hostnames and DNS (0.47) add kinds: a 0.46 design opens, and no header before
/// 0.47 may hold one of the four.
#[test]
fn a_0_46_header_opens_but_cannot_hold_wifi_hostnames_or_dns() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.46", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.46 payload opens");
    for kind in [
        NodeKind::WifiNetwork,
        NodeKind::Hostname,
        NodeKind::DnsServer,
        NodeKind::DnsZone,
    ] {
        let mut g = Graph::new();
        g.begin_batch(BatchId(ulid(0)), "build").expect("open");
        g.insert_node(kind, ulid(1), prov(1)).expect("node");
        g.end_batch().expect("close");
        let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
        let old = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.46", 1);
        assert!(
            read_plain(old.as_bytes()).is_err(),
            "a 0.46 header cannot hold {kind:?}"
        );
        read_plain(text.as_bytes()).expect("and a 0.47 header holds it");
    }
}

/// Guests on a hypervisor (0.49) add kinds: a 0.48 design opens, and no header before 0.49 may
/// hold a guest.
#[test]
fn a_0_48_header_opens_but_cannot_hold_guests() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.48", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.48 payload opens");
    for kind in [NodeKind::Guest, NodeKind::GuestNic] {
        let mut g = Graph::new();
        g.begin_batch(BatchId(ulid(0)), "build").expect("open");
        g.insert_node(kind, ulid(1), prov(1)).expect("node");
        g.end_batch().expect("close");
        let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
        let old = text.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.48", 1);
        assert!(
            read_plain(old.as_bytes()).is_err(),
            "a 0.48 header cannot hold {kind:?}"
        );
        read_plain(text.as_bytes()).expect("and a 0.49 header holds it");
    }
}

/// Connection points and arrangement pins (0.48) are additive: a 0.47 design opens as it is.
#[test]
fn a_0_47_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.47", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.47 payload opens");
}

/// Drawn faces (0.50) add a kind, an edge, two optional fields and a variant: a 0.49 design opens
/// as it is.
#[test]
fn a_0_49_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.49", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.49 payload opens");
}

/// A trunk's native VLAN and an unknown rack spot (0.51) only add and relax: a 0.50 design opens as
/// it is.
#[test]
fn a_0_50_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.50", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.50 payload opens");
}

/// NetBird read (0.58) only adds optional fields: a 0.57 design opens as it is.
#[test]
fn a_0_57_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.57", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.57 payload opens");
}

/// NetBird (0.57) only adds optional kinds and edges: a 0.54 design opens as it is.
#[test]
fn a_0_54_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.54", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.54 payload opens");
}

/// BIG-IP HA pairs (0.54) only add optional fields and reference edges: a 0.53 design opens as it is.
#[test]
fn a_0_53_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.53", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.53 payload opens");
}

/// A name on prefixes and ranges (0.53) only adds an optional field: a 0.52 design opens as it is.
#[test]
fn a_0_52_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.52", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.52 payload opens");
}

/// A lesson step's `walk` (0.52) only adds an optional field: a 0.51 design opens as it is.
#[test]
fn a_0_51_header_opens() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let older = PINNED.replacen(&format!("schema {SCHEMA_VERSION}"), "schema 0.51", 1);
    assert_ne!(older, PINNED, "the substitution must have landed");
    read_plain(older.as_bytes()).expect("a 0.51 payload opens");
}
/// A 0.15 design holds plans, and a 0.14 one does not (the plan kinds arrived at 0.15).
#[test]
fn a_0_15_header_holds_a_plan_and_a_0_16_one_too() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    for old_version in ["0.15", "0.16"] {
        let mut g = Graph::new();
        g.begin_batch(BatchId(ulid(0)), "build").expect("open");
        g.insert_node(NodeKind::MaintenancePlan, ulid(1), prov(1))
            .expect("plan");
        g.end_batch().expect("close");
        let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
        let old = text.replacen(
            &format!("schema {SCHEMA_VERSION}"),
            &format!("schema {old_version}"),
            1,
        );
        read_plain(old.as_bytes()).expect("a plan is legitimate at this header");
    }
}

/// The IP plan store's kinds (ADR-0083) are never nodes in a design: a payload holding one is
/// refused at the current version and at every older one.
#[test]
fn a_plan_record_in_a_design_is_refused_at_every_version() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(0)), "build").expect("open");
    g.insert_node(NodeKind::IpamPrefix, ulid(1), prov(1))
        .expect("the graph itself does not look at layers");
    g.end_batch().expect("close");
    let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
    for version in [SCHEMA_VERSION, "0.35", "0.10"] {
        let at = text.replacen(
            &format!("schema {SCHEMA_VERSION}"),
            &format!("schema {version}"),
            1,
        );
        assert!(
            matches!(
                read_plain(at.as_bytes()).err(),
                Some(PlainError::PlanRecordInDesign {
                    element_kind: "IpamPrefix"
                })
            ),
            "refused at {version}"
        );
    }
}

/// Firmware targets (0.19): 0.15 to 0.18 designs keep opening, and no older header can hold one.
#[test]
fn a_0_15_to_0_18_header_opens_but_cannot_hold_a_firmware_target() {
    use fathom_ir::generated::ir_types::SCHEMA_VERSION;
    for old_version in ["0.15", "0.16", "0.17", "0.18"] {
        let older = PINNED.replacen(
            &format!("schema {SCHEMA_VERSION}"),
            &format!("schema {old_version}"),
            1,
        );
        assert_ne!(older, PINNED, "the substitution must have landed");
        read_plain(older.as_bytes()).expect("an older payload opens");

        let mut g = Graph::new();
        g.begin_batch(BatchId(ulid(0)), "build").expect("open");
        g.insert_node(NodeKind::FirmwareTarget, ulid(1), prov(1))
            .expect("target");
        g.end_batch().expect("close");
        let text = String::from_utf8(write_plain(&g).expect("writes")).expect("UTF-8");
        let old = text.replacen(
            &format!("schema {SCHEMA_VERSION}"),
            &format!("schema {old_version}"),
            1,
        );
        match read_plain(old.as_bytes()).err() {
            Some(PlainError::KindNotInDeclaredVersion {
                declared_version,
                element_kind,
            }) => {
                assert_eq!(declared_version, old_version);
                assert_eq!(element_kind, "FirmwareTarget");
            }
            other => panic!("a 0.19-only kind under a {old_version} header must refuse: {other:?}"),
        }
    }
}

/// The `since:` keys in `schema/schema.yaml` reproduce the tables this crate
/// used to hand-write, kind for kind; a design-layer kind not listed is as old
/// as the oldest readable version.
#[test]
fn since_keys_match_the_old_hand_written_tables() {
    use fathom_ir::generated::ir_types::{EdgeKind as E, Layer, NodeKind as N};
    let nodes: &[(u32, &[N])] = &[
        (11, &[N::ContainerNetwork, N::Container, N::PublishedPort]),
        (12, &[N::Tag]),
        (13, &[N::Label, N::Line]),
        (14, &[N::Doc, N::DocLink, N::DocFile]),
        (15, &[N::MaintenancePlan, N::PlanStep]),
        (16, &[N::FieldValue]),
        (18, &[N::Issue, N::IssueStep]),
        (19, &[N::FirmwareTarget]),
        (23, &[N::CableRun, N::CableTie]),
        (26, &[N::OverlayNetwork]),
        (27, &[N::Lesson, N::LessonStep]),
        (28, &[N::Card]),
        (29, &[N::FloorPlan, N::Room, N::RoomCorner]),
        (30, &[N::Store, N::StockItem, N::StockLevel]),
        (39, &[N::NatPool]),
        (41, &[N::DhcpServer]),
        (43, &[N::VirtualServer, N::LbPool, N::LbPoolMember]),
        (47, &[N::WifiNetwork, N::Hostname, N::DnsServer, N::DnsZone]),
        (48, &[N::ArrangementPin]),
        (49, &[N::Guest, N::GuestNic]),
        (50, &[N::FaceMark]),
        (
            57,
            &[
                N::OverlayGroup,
                N::OverlayPolicy,
                N::OverlayResource,
                N::OverlayService,
            ],
        ),
    ];
    let edges: &[(u32, &[E])] = &[
        (
            11,
            &[
                E::HasContainerNetwork,
                E::HasContainer,
                E::HasPublishedPort,
                E::AttachedTo,
                E::ParentUnit,
            ],
        ),
        (12, &[E::HasTag, E::TaggedWith]),
        (13, &[E::HasLabel, E::HasLine, E::LineEnd]),
        (14, &[E::HasDoc, E::DocOn, E::HasDocLink, E::HasDocFile]),
        (15, &[E::HasPlan, E::HasStep]),
        (16, &[E::HasFieldValue]),
        (18, &[E::HasIssue, E::HasIssueStep]),
        (19, &[E::HasFirmwareTarget]),
        (23, &[E::HasCableRun, E::HasCableTie, E::Ties]),
        (26, &[E::HasOverlay, E::OverlayMember]),
        (27, &[E::HasLesson, E::HasLessonStep]),
        (28, &[E::HasCard, E::OnCard]),
        (29, &[E::HasFloorPlan, E::HasRoom, E::HasRoomCorner]),
        (
            30,
            &[
                E::HasStore,
                E::HasStock,
                E::HasStockLevel,
                E::InStore,
                E::ReservedFor,
                E::ForIssue,
            ],
        ),
        (39, &[E::HasNatPool]),
        (41, &[E::HasDhcpServer, E::ServesDhcpOn]),
        (
            43,
            &[
                E::HasVirtualServer,
                E::HasLbPool,
                E::HasPoolMember,
                E::UsesPool,
                E::SnatFrom,
            ],
        ),
        (
            47,
            &[
                E::HasWifiNetwork,
                E::Broadcasts,
                E::HasHostname,
                E::ServedBy,
                E::RoutedVia,
                E::HasDnsServer,
                E::HasDnsZone,
                E::Serves,
                E::Forwards,
            ],
        ),
        (48, &[E::HasArrangementPin]),
        (49, &[E::HasGuest, E::HasGuestNic, E::VNicOn, E::BridgePort]),
        (50, &[E::HasMark]),
        (54, &[E::FloatsIn, E::OfUnit]),
        (
            57,
            &[
                E::HasOverlayGroup,
                E::HasOverlayPolicy,
                E::HasOverlayResource,
                E::HasOverlayService,
                E::InOverlayGroup,
                E::PolicyFrom,
                E::PolicyTo,
                E::RoutedBy,
                E::ServiceTarget,
            ],
        ),
    ];
    for k in N::ALL.iter().filter(|k| k.layer() != Layer::Plan) {
        let want = nodes.iter().find(|(_, ks)| ks.contains(k)).map(|(m, _)| *m);
        assert_eq!(k.since_minor(), want, "{}", k.name());
    }
    for k in &E::ALL {
        let want = edges.iter().find(|(_, ks)| ks.contains(k)).map(|(m, _)| *m);
        assert_eq!(k.since_minor(), want, "{}", k.name());
    }
}
