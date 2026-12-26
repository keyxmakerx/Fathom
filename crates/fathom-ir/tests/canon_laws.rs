//! The canonical wire's laws (WO-05 §4.5).
//!
//! The headline is `from_canon(to_canon(v)?)? == v`, exercised once per live
//! family of WO-05 §4.2's table and — for rule 13, whose whole content is
//! that the `Scalar` trait decides — once per implementor, all thirty-five.
//! The refusal tests are the second half: each names one way a second
//! spelling, a lost field or a silently reordered set could get onto disk.

use std::collections::{BTreeMap, BTreeSet};

use fathom_canon::Json;
use fathom_ir::canon::{CanonError, CanonKey, CanonicalValue};
use fathom_ir::generated::accessors::{slot_from_canon, slot_to_canon};
use fathom_ir::generated::ir_types::{
    ConformanceState, Family, HostProtocol, FIELD_KEYS, SCHEMA_VERSION,
};
use fathom_ir::scalar::{self, Scalar, SecretHint, SecretLabel, SecretPlaceholder};
use fathom_ir::value;

/// `from_canon(to_canon(v)?)? == v`, the law every implementor owes.
fn law<T: CanonicalValue + PartialEq + core::fmt::Debug>(v: T) {
    let j = v
        .to_canon()
        .unwrap_or_else(|e| panic!("{v:?} must write: {e:?}"));
    let back = T::from_canon(&j).unwrap_or_else(|e| panic!("{v:?} must read back: {e:?}"));
    assert_eq!(back, v, "round trip through {j:?}");
}

/// The same law over a value built the only way a scalar admits: by parsing
/// its canonical text, which is what makes it parse-reachable.
fn scalar_law<T: Scalar + CanonicalValue + core::fmt::Debug>(text: &str) {
    let v = T::parse(text).unwrap_or_else(|e| panic!("{}: {text:?} must parse: {e:?}", T::NAME));
    let j = v
        .to_canon()
        .unwrap_or_else(|e| panic!("{}: must write: {e:?}", T::NAME));
    assert_eq!(
        j,
        Json::Str(text.to_owned()),
        "{}: the wire is canonical() verbatim",
        T::NAME
    );
    law(v);
}

fn ulid(n: u128) -> fathom_id::Ulid {
    fathom_id::Ulid(n)
}

#[test]
fn schema_version_is_the_trees() {
    // Generated from `schema/schema.yaml`'s `schema.version`, never
    // hand-written (ADR-0008). The plaintext face's header line 3 carries it.
    //
    // 0.1 -> 0.2 on 2026-08-15: physical placement (ADR-0035) — the `Rack`
    // kind, `HasRack`, `MountedIn`. Priced a MINOR bump against 62 §16.2 in
    // `schema.yaml`'s own version comment. This assertion exists so a schema
    // version can never move without someone typing the new number, which is
    // the whole point of pinning it; updating it is the deliberate act.
    //
    // 0.2 -> 0.3 on 2026-08-16: ADR-0037's two `Device.role` variants,
    // `server` and `access_point`. 62 §16.2 prices a new enum variant MINOR
    // because the old build reads the token into the generated unknown arm —
    // and `device_role_declares_the_home_lab_variants` below drives exactly
    // that path, so the compatibility claim in the version comment is tested
    // rather than asserted.
    //
    // 0.3 -> 0.4 on 2026-08-28: `PhysicalPort.label` relaxed `1` -> `0..1` —
    // the owner's answer to 57 §13.5's open decision 8 (70 §18), the hard
    // blocker on cabling mode. Under drag-then-annotate capture, "there is a
    // port and I do not know which" is the normal state of a fresh cable end,
    // and a schema that cannot say it cannot record the primary gesture.
    // 62 §16.2 prices a relaxed cardinality MINOR: every 0.3 export is a
    // valid 0.4 export. One bit cleared in FIELD_REQUIRED_BITS; no kind, no
    // edge, no retype, no tuple reordered.
    //
    // 0.4 -> 0.5 on 2026-08-29: WO-10's `DhcpRelay` kind, its three edges
    // (`HasDhcpRelay`, `RelaysFor`, and `RelayServerIn` -- the owner's route
    // (i) for the routing-instance qualifier, 70 §18.5), four fields on the new
    // declarer, keys 308-311. 62 §16.2 prices a new kind, a new edge kind and a
    // field on a new declarer all MINOR: an old build keeps the unknown kind in
    // `unknown` rather than refusing the file. Nothing existing moved.
    //
    // 0.5 -> 0.6 on 2026-09-16: the cables session's schema half. One new
    // optional field, `Cable.sheath` (key 312), and two enum variants each on
    // two already-keyed fields -- `PhysicalPort.connector` gains `c13`/`c14`,
    // `PhysicalPort.service` gains `power` (docs/UI-SPEC.md "Cables", "Power").
    // 62 §16.2 prices a new optional field and a new enum variant both MINOR;
    // an old build reads an unrecognised sheath or connector/service token
    // into the generated unknown arm, which `enum_tokens_round_trip_including_unknown`
    // below exercises. Nothing existing moved.
    //
    // 0.6 -> 0.7 on 2026-09-16: ADR-0050, the rear elevation. Two optional fields
    // on the existing declarer `Rack` (`row`, `bay`), one new kind `PowerSupply`
    // (joins the `PortHost` and `Placeable` classes), one new edge kind `FittedIn`
    // seating a `PowerSupply` in its `Chassis` -- CONTAINMENT, not a reference like
    // `MountedIn`, because `PowerSupply` has no competing containment parent the
    // way `Chassis` does, and its identity `[owner(Chassis), slot]` needs the same
    // containment convention `HasRack` and `HasPort` already use. Five new field
    // keys, 313-317. 62 §16.2 prices a new optional field, a new node kind and a
    // new edge kind all MINOR; an old build keeps the unrecognised kind in
    // `unknown` rather than refusing the file. Nothing existing moved.
    //
    // 0.7 -> 0.8 on 2026-09-18: ADR-0051 §1, the shapes. Three enum variants on
    // the existing declarer `PassiveNode.form` (`shelf`, `outlet`, `board`); one
    // new edge kind `SitsOn` (reference, `[Chassis, PassiveNode] -> PassiveNode`,
    // one field on its new declarer, `slot`) seating a box on a shelf's slot --
    // reference, not containment, for `MountedIn`'s own reason: the thing seated
    // already has a real containment parent. One new node kind `Surface` (joins
    // `Placeable`, `Rack`'s own precedent) and its containment edge `HasSurface`
    // (`Premises -> Surface`, `HasRack`'s own shape). One new edge kind `FixedTo`
    // (reference, `[Chassis, PassiveNode] -> [Surface, PassiveNode]`, two fields
    // on its new declarer, `x_mm`, `y_mm`) fixing a box to a surface or a board.
    // One new optional field on the existing declarer `PhysicalPort` (`face`).
    // Two enum variants on `PhysicalPort.connector` (`nema515r`, `nema515p`).
    // Eight new field keys, 318-325. 62 §16.2 prices a new optional field, a new
    // enum variant, a new node kind and a new edge kind all MINOR; an old build
    // keeps the unrecognised kind or token in `unknown` rather than refusing the
    // file. Nothing existing moved.
    //
    // 0.8 -> 0.9 on 2026-09-18: ADR-0052 §3, the config drawer. One new node kind
    // `Capture` (joins `Placeable`, `Surface`'s own precedent) holding what the
    // redaction gate let through -- `text`, `platform`, `line_count`, `shape`, four
    // fields all on the new declarer. Its node id IS the weld's `CaptureId`
    // (`crates/fathom-weld/src/apply.rs`), so every field's `Origin::Parsed` resolves
    // its capture by id with no join; the declared identity tuple
    // `[owner(Device), line_count, platform]` is 62 §4.2's required fallback, not
    // what anything actually re-identifies by. One new containment edge `HasCapture`
    // (`Device -> Capture`, `HasChassis`'s own shape). Four new field keys, 326-329.
    // 62 §16.2 prices a new node kind, fields on a new declarer and a new edge kind
    // all MINOR; an old build keeps the unrecognised kind in `unknown` rather than
    // refusing the file. Nothing existing moved.
    //
    // 0.9 -> 0.10 on 2026-09-19: ADR-0053 §5, notes. One new node kind `Note`
    // (joins `Placeable`, `Capture`'s own precedent) holding the text of a note on
    // a device, port or rack -- `text`, `how`, `line_count`, three fields all on
    // the new declarer. One new class `Notable` (`Device`, `PhysicalPort`, `Rack`),
    // the owners of a note; Rack gains no `notes` field of its own. One new
    // containment edge `HasNote` (`Notable -> Note`, `HasLayoutPin`'s own shape of
    // a class on the `from:` side rather than a single kind). Three new field
    // keys, 330-332. 62 §16.2 prices a new node kind, fields on a new declarer and
    // a new edge kind all MINOR; an old build keeps the unrecognised kind in
    // `unknown` rather than refusing the file. Nothing existing moved.
    //
    // 0.10 -> 0.11: ADR-0058, networks in Inventory; Docker on its
    // host. Three new node kinds `ContainerNetwork`, `Container`, `PublishedPort`
    // (all `emits: false`, join `Placeable`), nine fields all on their new
    // declarers. Five new edge kinds -- `HasContainerNetwork`, `HasContainer`,
    // `HasPublishedPort` (containment, `HasVlan`'s shape), `AttachedTo` and
    // `ParentUnit` (reference, `MountedIn`'s shape: both targets already have
    // a containment parent) -- one field, `AttachedTo.address`. Ten new field
    // keys, 333-342. 62 §16.2 prices a new node kind, fields on a new declarer and
    // a new edge kind all MINOR; an old build keeps the unrecognised kind in
    // `unknown` rather than refusing the file. Nothing existing moved. Decision 6:
    // the reader still opens a 0.10 payload and the writer always writes 0.11.
    //
    // 0.11 -> 0.12: ADR-0059, tags. One new node kind `Tag` (joins `Placeable`,
    // `Note`'s own precedent), one field `name`. One new class `Taggable`. Two new
    // edge kinds -- `HasTag` (containment, `HasTenant`'s shape, `root -> Tag`) and
    // `TaggedWith` (reference, `AttachedTo`'s shape, `Taggable -> Tag`, both ends
    // `0..n`). One new field key, 343. 62 §16.2 prices a new node kind, a field on
    // a new declarer and a new edge kind all MINOR; an old build keeps the
    // unrecognised kind in `unknown` rather than refusing the file. Nothing
    // existing moved. Decision 9: the reader still opens a 0.11 payload and the
    // writer always writes 0.12.
    //
    // 0.12 -> 0.13: ADR-0060 step 7. Two new node kinds (`Label`, `Line`), three new edge
    // kinds (`HasLabel`, `HasLine`, `LineEnd`), seven new field keys (344-350); all MINOR.
    //
    // 0.13 -> 0.14: ADR-0061 round 7. Two node kinds (`Doc`, `DocLink`), three edge kinds
    // (`HasDoc`, `DocOn`, `HasDocLink`), six field keys (351-356), then ADR-0061 round 10's `DocFile` (kind, `HasDocFile`, 357-363); all MINOR.
    //
    // 0.14 -> 0.15: ADR-0061 round 7, maintenance plans. Two node kinds (`MaintenancePlan`,
    // `PlanStep`), two edge kinds (`HasPlan`, `HasStep`), seventeen field keys (364-380); all MINOR.
    //
    // 0.15 -> 0.16: custom-field values. One new node kind, `FieldValue` (joins
    // `Placeable`), two fields, one new class `Fieldable`, `Notable` widened to Cable,
    // Vlan and ContainerNetwork, one new edge kind (`HasFieldValue`) and two new field
    // keys, 381-382. The definitions live on the server, not in the graph. All MINOR.
    //
    // 0.16 -> 0.17: ADR-0061 path trace, part 1. One field, `SecurityPolicy.match_any_application`
    // (383); five structured value types get shapes; all MINOR.
    //
    // 0.17 -> 0.18: ADR-0061 troubleshooting. Two node kinds (`Issue`, `IssueStep`), two edge kinds
    // (`HasIssue`, `HasIssueStep`), fifteen field keys (390-404); all MINOR.
    //
    // 0.18 -> 0.19: firmware targets. One node kind (`FirmwareTarget`), one edge kind
    // (`HasFirmwareTarget`), seven field keys (405-411); all MINOR.
    //
    // 0.19 -> 0.20: the owner's ticked ideas. Two optional fields, `PhysicalPort.plate_x` and
    // `.plate_y` (412-413), and a `note` variant on `Label.form`; all MINOR.
    //
    // 0.20 -> 0.21: round 15's quality-of-life items. One optional field, `PhysicalPort.mac`
    // (462); MINOR.
    //
    // 0.21 -> 0.22: the describe-a-model builder. Three variants on `PhysicalPort.face` (left,
    // right, top); MINOR.
    //
    // 0.22 -> 0.23: cable runs and ties. Two node kinds (`CableRun`, `CableTie`), three edge kinds
    // (`HasCableRun`, `HasCableTie`, `Ties`), four field keys (414-417); all MINOR.
    //
    // 0.23 -> 0.24: missing links for cables. One optional `Cable` field, `needs_finishing` (478); MINOR.
    //
    // 0.24 -> 0.25: the LAG plan step. One variant, `lag`, on `PlanStep.kind`; MINOR.
    //
    // 0.25 -> 0.26: mesh VPNs. One node kind (`OverlayNetwork`), two edge kinds (`HasOverlay`,
    // `OverlayMember`), seven field keys (479-485); all MINOR.
    //
    // 0.26 -> 0.27: the lesson builder. Two node kinds (`Lesson`, `LessonStep`), two edge kinds
    // (`HasLesson`, `HasLessonStep`), twenty-two field keys (486-507); all MINOR.
    //
    // 0.27 -> 0.28: cards and optics. One node kind (`Card`), two edge kinds (`HasCard`, `OnCard`), one class
    // (`CardHost`), four field keys (508-511), and `Transceiver` gains its shape; all MINOR.
    //
    // 0.28 -> 0.29: the room builder. Three node kinds (`FloorPlan`, `Room`, `RoomCorner`), three
    // edge kinds (`HasFloorPlan`, `HasRoom`, `HasRoomCorner`), twelve field keys (512-523); all MINOR.
    // 0.29 -> 0.30: available inventory. Three node kinds (`Store`, `StockItem`, `StockLevel`), six
    // edge kinds (`HasStore`, `HasStock`, `HasStockLevel`, `InStore`, `ReservedFor`, `ForIssue`),
    // eighteen field keys (524-541); all MINOR.
    // 0.30 -> 0.31: one optional `Device` field, `firmware_target` (542); MINOR.
    // 0.31 -> 0.32: links between sites. Two optional fields on `ExternalPeer` (`far_design`,
    // `far_element`), two field keys (543-544); MINOR.
    // 0.32 -> 0.33: the plan-to-maintenance flow. Seven optional fields on `MaintenancePlan`,
    // `PlanStep` and `Issue`, seven field keys (545-551); MINOR.
    // 0.33 -> 0.34: Termix in the work. `PlanStep.seen`, `PlanStep.compared` and
    // `PhysicalPort.console_baud`, three field keys (552-554); MINOR.
    // 0.34 -> 0.35: the Work tab's ticket parts. Seven optional fields on `MaintenancePlan`,
    // `Issue` and `StockItem` (555-561), and `Notable` widened; MINOR.
    // 0.35 -> 0.36: the IP plan store (ADR-0083). Eleven `plan`-layer kinds no design may hold,
    // seventy-five field keys (562-636); MINOR.
    // 0.36 -> 0.37: a plan called off. One variant, `called_off`, on `MaintenancePlan.stage`;
    // no field key; MINOR.
    // 0.37 -> 0.38: a plan's team. One optional field, `MaintenancePlan.team` (637); MINOR.
    // 0.38 -> 0.39: NAT on firewalls. One kind (NatPool), one edge (HasNatPool) and one
    // optional field (NatRule.match_destination_port); field keys 638-643; MINOR.
    // 0.39 -> 0.40: where a thing sits along a shelf. One optional field (SitsOn.x_mm),
    // field key 644; MINOR.
    // 0.40 -> 0.41: plaintext management services. Two optional fields on SystemSettings.
    // 0.41 -> 0.42: `ups` and `pdu` on `Device.role` (MOD-7); no field key; MINOR.
    // 0.42 -> 0.43: load balancers (ADR-0093). Three kinds, five edges, keys 649-657; MINOR.
    // 0.43 -> 0.44: StockItem joins the Docable class (VER-5); no field key; MINOR.
    // 0.44 -> 0.45: shipments on spares (INV-3). `in_transit` on StockItem.state and two optional
    // fields (StockItem.carrier, StockItem.tracking), field keys 770 and 771; and a spare's firmware (INV-4),
    // StockItem.version and .platform, 772 and 773; MINOR.
    // 0.45 -> 0.46: a doc's kind. One optional field (Doc.kind), field key 780; MINOR.
    // 0.46 -> 0.47: Wi-Fi networks, public hostnames, DNS servers and zones (MOD-10 to
    // MOD-12): four kinds, nine edges, seventeen field keys (680-696); MINOR. (Built at 0.44,
    // renumbered 0.47 in the merge of main.)
    // 0.47 -> 0.48: connection points on ports and ArrangementPin (ADR-0095): three optional
    // PhysicalPort fields, one kind, one edge, field keys 660-665; MINOR. (Built at 0.43,
    // renumbered 0.48 in combined PR 7.)
    // 0.48 -> 0.49: guests on a hypervisor (ADR-0103). Two kinds, four edges, `bridge` on
    // `Interface.form` and `Interface.vlan_aware`; field keys 710-719; MINOR. (Built at 0.45,
    // renumbered 0.49 in combined PR 7.)
    // 0.49 -> 0.50: drawn equipment faces (ADR-0101). One kind (FaceMark), one edge (HasMark),
    // two optional Chassis fields and `usb` on `PhysicalPort.connector`; field keys 790-799;
    // MINOR. (Built at 0.43, renumbered 0.50 in combined PR 7.)
    // 0.52 -> 0.53: IpamPrefix.name (890) and IpamRange.name (891), optional text; MINOR.
    // 0.53 -> 0.54: BIG-IP HA pairs (#444): RedundancyGroup.name (900), Chassis.hostname (901),
    // Device.ha_group (902), edges FloatsIn and OfUnit; MINOR.
    // 0.51 -> 0.52: LessonStep.walk (870), an optional bool (#446); MINOR.
    // 0.50 -> 0.51: VlanMember.native (860) and MountedIn.position_u relaxed to 0..1 (#86,
    // #295); MINOR. (Built at 0.47, renumbered 0.51 in combined PR 7.)
    // 0.54 -> 0.55: missing and written off (ADR-0110): nine optional fields (910-918), one enum
    // variant.
    // 0.55 -> 0.56: warranty end (920-923), optional dates; MINOR.
    assert_eq!(SCHEMA_VERSION, "0.56");
}

#[test]
fn exemplar_round_trips_per_family() {
    // Rule 1 — bool.
    law(true);
    law(false);

    // Rule 2 — bare primitive integers.
    law(0u8);
    law(255u8);
    law(500u16);
    law(1500u32);
    law(1024u64);
    law(-5i32);
    law(i64::MIN);

    // Rule 13 — every `Scalar` implementor, all thirty-five, in `scalar.rs`'s
    // own row order. The trait decides membership, so the coverage is the
    // trait's population and not a shape survey.
    scalar_law::<scalar::Ip4Addr>("10.2.0.0");
    scalar_law::<scalar::Ip6Addr>("2001:db8::1");
    scalar_law::<scalar::IpAddr>("203.0.113.10");
    scalar_law::<scalar::IpPrefix>("10.2.0.0/16");
    scalar_law::<scalar::InterfaceAddress>("10.255.0.1/30");
    scalar_law::<scalar::IpRange>("10.0.0.1-10.0.0.9");
    scalar_law::<scalar::MacAddress>("aa:bb:cc:dd:ee:ff");
    scalar_law::<scalar::IpProtocol>("50");
    scalar_law::<scalar::L4Port>("500");
    scalar_law::<scalar::PortRange>("500-4500");
    scalar_law::<scalar::VlanId>("1");
    scalar_law::<scalar::Asn>("65000");
    scalar_law::<scalar::Seconds>("28800");
    scalar_law::<scalar::Kilobytes>("1024");
    scalar_law::<scalar::DhGroup>("14");
    scalar_law::<scalar::EncryptionAlgorithm>("aes-256-gcm");
    scalar_law::<scalar::IntegrityAlgorithm>("hmac-sha-256-128");
    scalar_law::<scalar::AuthMethod>("pre-shared-keys");
    scalar_law::<scalar::IkeVersion>("v2-only");
    scalar_law::<scalar::Identifier>("IKE-P1");
    scalar_law::<scalar::InterfaceName>("reth0.0");
    scalar_law::<scalar::OsVersion>("21.4R3-S4.9");
    scalar_law::<scalar::Timestamp>("1970-01-01T00:00:00.000Z");
    scalar_law::<scalar::Fqdn>("site-b.example.net");
    scalar_law::<scalar::RouteDistinguisher>("65000:100");
    scalar_law::<scalar::Text>("free prose, as written");
    scalar_law::<scalar::Date>("2026-08-01");
    scalar_law::<scalar::LatLon>("-274700000/1530280000");
    scalar_law::<scalar::Clli>("BRBNQLDA");
    scalar_law::<scalar::Bandwidth>("1000000000");
    scalar_law::<scalar::TzName>("Australia/Brisbane");
    scalar_law::<scalar::PlatformId>("junos-srx");
    scalar_law::<scalar::InferenceRuleId>("infer.route.next-hop-interface");
    scalar_law::<scalar::RouteTarget>("65000:100");
    scalar_law::<scalar::OspfAreaId>("0.0.0.0");

    // Rule 6 — the six multi-field structs in `value`, each with its
    // `Option` fields both present and absent (omission is the one spelling
    // of absence).
    law(value::Mtu { bytes: 1500 });
    law(value::PostalAddress {
        lines: vec![scalar::Text("1 Example St".to_owned())],
        locality: None,
        region: None,
        postcode: None,
        country: None,
    });
    law(value::PostalAddress {
        lines: vec![
            scalar::Text("1 Example St".to_owned()),
            scalar::Text("Level 2".to_owned()),
        ],
        locality: Some(scalar::Text("Brisbane".to_owned())),
        region: Some(scalar::Text("QLD".to_owned())),
        postcode: Some(scalar::Text("4000".to_owned())),
        country: Some(scalar::Text("AU".to_owned())),
    });
    law(value::NameConformance {
        state: ConformanceState::Conforming,
        reason: None,
    });
    law(value::NameConformance {
        state: ConformanceState::NonConforming,
        reason: Some(scalar::Text("no site code".to_owned())),
    });
    law(value::QualifiedNextHop {
        next_hop: value::NextHop::Discard,
        preference: None,
        metric: None,
    });
    law(value::QualifiedNextHop {
        next_hop: value::NextHop::Address(scalar::IpAddr::parse("203.0.113.1").expect("parses")),
        preference: Some(5),
        metric: Some(10),
    });
    law(value::NodePriority {
        member_index: 0,
        priority: 200,
    });
    law(value::EndpointCardinality { min: 1, max: None });
    law(value::EndpointCardinality {
        min: 2,
        max: Some(2),
    });

    // Rule 8 — the fourteen field-less structs in `value`.
    law(value::IkeId);
    law(value::Dpd);
    law(value::OspfArea);
    law(value::VpnMonitor);
    law(value::PortPosition);
    law(value::SplitRatio);
    law(value::AttributeDecl);
    law(value::FieldPath);
    law(value::Resolution);

    // Rule 6 — Transceiver (ADR-0073), empty and full.
    law(value::Transceiver::default());
    law(value::Transceiver {
        r#type: Some(scalar::Text("10GBASE-SR".into())),
        vendor: Some(scalar::Text("Acme".into())),
        part: Some(scalar::Identifier("SFP-10G-SR".into())),
        serial: Some(scalar::Identifier("AB123".into())),
        wavelength_nm: Some(850),
    });

    // Rule 9 — the four hand-written enums in `value`, every variant.
    law(value::PeerSpec::Address(
        scalar::IpAddr::parse("203.0.113.10").expect("parses"),
    ));
    law(value::PeerSpec::Dynamic(value::IkeId));
    law(value::AttrValue::Bool(true));
    law(value::AttrValue::Integer(-9));
    law(value::AttrValue::Text(scalar::Text("prose".to_owned())));
    law(value::AttrValue::Enum {
        enum_id: 3,
        variant_id: 7,
    });
    law(value::AttrValue::Bandwidth(scalar::Bandwidth(
        1_000_000_000,
    )));
    law(value::AttrValue::VlanId(scalar::VlanId(101)));
    law(value::AttrValue::IpPrefix(
        scalar::IpPrefix::parse("10.2.0.0/16").expect("parses"),
    ));
    law(value::AttrValue::InterfaceAddress(
        scalar::InterfaceAddress::parse("10.255.0.1/30").expect("parses"),
    ));
    law(value::AttrValue::Identifier(scalar::Identifier(
        "IKE-P1".to_owned(),
    )));
    law(value::AttrValue::Date(
        scalar::Date::parse("2026-08-01").expect("parses"),
    ));
    law(value::NextHop::Address(
        scalar::IpAddr::parse("203.0.113.1").expect("parses"),
    ));
    law(value::NextHop::Interface(fathom_id::NodeId(ulid(9))));
    law(value::NextHop::Discard);
    law(value::NextHop::Reject);
    law(value::NextHop::NextTable(scalar::Identifier(
        "inet.0".to_owned(),
    )));
    law(value::SyslogHost::Address(
        scalar::IpAddr::parse("203.0.113.5").expect("parses"),
    ));
    law(value::SyslogHost::Fqdn(
        scalar::Fqdn::parse("logs.example.net").expect("parses"),
    ));

    // Rule 10 — a generated schema enum, declared and unknown.
    law(Family::Inet);
    law(Family::from_token("something-new"));

    // Rule 11 — the field-embedded reference ids.
    law(fathom_id::NodeId(ulid(1)));
    law(fathom_id::EdgeId(ulid(u128::MAX >> 48)));

    // Rule 12 — the collections.
    law(Vec::<value::NodePriority>::new());
    law(vec![
        value::NodePriority {
            member_index: 0,
            priority: 200,
        },
        value::NodePriority {
            member_index: 1,
            priority: 100,
        },
    ]);
    law(BTreeSet::<Family>::new());
    law(BTreeSet::from([Family::Inet, Family::Mpls]));
    law(BTreeSet::from([HostProtocol::Ospf, HostProtocol::Bgp]));
    law(BTreeMap::<Family, value::Mtu>::from([(
        Family::Inet,
        value::Mtu { bytes: 1500 },
    )]));

    // Rule 14 — the one registered `Scalar` exemption.
    law(SecretPlaceholder::new(SecretLabel::Psk));
}

#[test]
fn ip_noncanonical_spelling_refused() {
    // Refused by std's leading-zero rule, so `parse` never returns.
    assert_eq!(
        scalar::Ip4Addr::from_canon(&Json::Str("010.0.0.1".to_owned())),
        Err(CanonError::NonCanonicalSpelling)
    );
    // Parses, but re-renders as "::1" — a second spelling of one value.
    assert_eq!(
        scalar::Ip6Addr::from_canon(&Json::Str("0:0:0:0:0:0:0:1".to_owned())),
        Err(CanonError::NonCanonicalSpelling)
    );
}

#[test]
fn id_noncanonical_spelling_refused() {
    // `Ulid::decode` is Crockford-lenient: `O` aliases 0 and the alphabet is
    // case-insensitive. Both decode to a value whose own encoding differs.
    assert_eq!(
        fathom_id::NodeId::from_canon(&Json::Str("o0000000000000000000000001".to_owned())),
        Err(CanonError::NonCanonicalSpelling)
    );
    assert_eq!(
        fathom_id::NodeId::from_canon(&Json::Str("0000000000000000000000000a".to_owned())),
        Err(CanonError::NonCanonicalSpelling)
    );
    // The canonical spelling of the same two values is accepted.
    assert_eq!(
        fathom_id::NodeId::from_canon(&Json::Str("00000000000000000000000001".to_owned())),
        Ok(fathom_id::NodeId(ulid(1)))
    );
    assert_eq!(
        fathom_id::NodeId::from_canon(&Json::Str("0000000000000000000000000A".to_owned())),
        Ok(fathom_id::NodeId(ulid(10)))
    );
}

#[test]
fn u64_above_i64_max_refused() {
    // No slot binds a bare `u64` today, so the guard is exercised against the
    // impl directly: it lands before the binding, not after it.
    let above = (i64::MAX as u64) + 1;
    assert_eq!(above.to_canon(), Err(CanonError::IntOutOfRange));
    assert_eq!(
        (i64::MAX as u64).to_canon(),
        Ok(Json::Int(i64::MAX)),
        "the boundary value still writes"
    );
}

#[test]
fn non_parse_reachable_scalar_refused_at_write() {
    // `canonical()` returns the empty string outside ENC_TABLE's eight
    // tokens; written unchecked, the file would save and refuse to load.
    let unreachable = scalar::EncryptionAlgorithm {
        family: scalar::EncFamily::Aes,
        key_bits: Some(512),
        mode: scalar::EncMode::Cbc,
        aead: false,
    };
    assert_eq!(
        unreachable.to_canon(),
        Err(CanonError::NonCanonicalSpelling)
    );
    // `Fqdn::parse` case-folds, so this value's own text reads back as a
    // different value.
    assert_eq!(
        scalar::Fqdn("EXAMPLE.COM".to_owned()).to_canon(),
        Err(CanonError::NonCanonicalSpelling)
    );
}

#[test]
fn secret_placeholder_round_trips_label_and_hint() {
    law(SecretPlaceholder::new(SecretLabel::TacacsKey));
    law(SecretPlaceholder::with_hint(
        SecretLabel::Psk,
        SecretHint::new("vault: net/psk/site-b").expect("within the cap"),
    ));
    // The label survives: a reloaded TACACS placeholder must not emit <PSK>.
    let j = SecretPlaceholder::new(SecretLabel::TacacsKey)
        .to_canon()
        .expect("writes");
    assert_eq!(
        SecretPlaceholder::from_canon(&j)
            .expect("reads")
            .placeholder(),
        "<TACACS-KEY>"
    );
    // The five wire tokens are this format's, pinned literally so a change to
    // `SecretLabel::token()` cannot move them.
    for (label, token) in [
        (SecretLabel::Psk, "psk"),
        (SecretLabel::CertKey, "cert-key"),
        (SecretLabel::SnmpCommunity, "snmp-community"),
        (SecretLabel::TacacsKey, "tacacs-key"),
        (SecretLabel::Password, "password"),
    ] {
        let mut want = BTreeMap::new();
        want.insert("label".to_owned(), Json::Str(token.to_owned()));
        assert_eq!(
            SecretPlaceholder::new(label).to_canon(),
            Ok(Json::Obj(want)),
            "{token} is the wire token"
        );
    }
    // An unknown label token is named, not guessed.
    let mut bad = BTreeMap::new();
    bad.insert("label".to_owned(), Json::Str("root-password".to_owned()));
    assert_eq!(
        SecretPlaceholder::from_canon(&Json::Obj(bad)),
        Err(CanonError::UnknownVariant {
            token: "root-password".to_owned()
        })
    );
}

#[test]
fn secret_placeholder_hint_cap_reenforced_on_read() {
    let mut m = BTreeMap::new();
    m.insert("label".to_owned(), Json::Str("psk".to_owned()));
    m.insert("hint".to_owned(), Json::Str("x".repeat(121)));
    assert_eq!(
        SecretPlaceholder::from_canon(&Json::Obj(m)),
        Err(CanonError::Shape {
            expected: "a hint of at most 120 bytes"
        })
    );
    // 120 is inside the cap.
    let mut ok = BTreeMap::new();
    ok.insert("label".to_owned(), Json::Str("psk".to_owned()));
    ok.insert("hint".to_owned(), Json::Str("x".repeat(120)));
    assert!(SecretPlaceholder::from_canon(&Json::Obj(ok)).is_ok());
}

#[test]
fn set_members_out_of_order_refused() {
    // `Family` orders by declaration: inet < inet6 < iso < mpls.
    let descending = Json::Arr(vec![
        Json::Str("mpls".to_owned()),
        Json::Str("inet".to_owned()),
    ]);
    assert_eq!(
        BTreeSet::<Family>::from_canon(&descending),
        Err(CanonError::NonCanonicalOrder)
    );
    let repeated = Json::Arr(vec![
        Json::Str("inet".to_owned()),
        Json::Str("inet".to_owned()),
    ]);
    assert_eq!(
        BTreeSet::<Family>::from_canon(&repeated),
        Err(CanonError::NonCanonicalOrder)
    );
    let ascending = Json::Arr(vec![
        Json::Str("inet".to_owned()),
        Json::Str("mpls".to_owned()),
    ]);
    assert_eq!(
        BTreeSet::<Family>::from_canon(&ascending),
        Ok(BTreeSet::from([Family::Inet, Family::Mpls]))
    );
}

#[test]
fn map_keys_round_trip() {
    // The only two `BTreeMap` key types the registry binds.
    let ident: BTreeMap<scalar::Identifier, value::AttrValue> = BTreeMap::from([
        (
            scalar::Identifier("bandwidth".to_owned()),
            value::AttrValue::Bandwidth(scalar::Bandwidth(100_000_000)),
        ),
        (
            scalar::Identifier("vlan".to_owned()),
            value::AttrValue::VlanId(scalar::VlanId(7)),
        ),
    ]);
    law(ident);
    let fam: BTreeMap<Family, value::Mtu> = BTreeMap::from([
        (Family::Inet, value::Mtu { bytes: 1500 }),
        (Family::Mpls, value::Mtu { bytes: 1508 }),
    ]);
    law(fam);
    // An `Identifier` key goes through the same `Scalar` pair as its value
    // form, so the two spellings cannot diverge.
    assert_eq!(
        scalar::Identifier("IKE-P1".to_owned()).to_key(),
        Ok("IKE-P1".to_owned())
    );
    assert_eq!(
        <scalar::Identifier as CanonKey>::from_key("two words"),
        Err(CanonError::NonCanonicalSpelling)
    );
    assert_eq!(<Family as CanonKey>::from_key("inet"), Ok(Family::Inet));
}

#[test]
fn enum_tokens_round_trip_including_unknown() {
    for token in Family::DECLARED {
        let v = Family::from_token(token);
        assert_eq!(v.to_canon(), Ok(Json::Str(token.to_owned())));
        law(v);
    }
    // An undeclared token survives verbatim inside the generated arm — what
    // makes a new schema token a minor bump an old build can still read.
    let unknown = Family::from_canon(&Json::Str("gre".to_owned())).expect("total");
    assert_eq!(unknown, Family::Unknown("gre".to_owned()));
    assert_eq!(unknown.to_canon(), Ok(Json::Str("gre".to_owned())));
    // A non-string is still a shape error.
    assert_eq!(
        Family::from_canon(&Json::Int(1)),
        Err(CanonError::Shape {
            expected: "a schema enum token"
        })
    );
}

/// ADR-0037. Two claims, both of which the version comment in `schema.yaml`
/// makes and neither of which was checked anywhere before this test.
///
/// **Claim 1 — the variants exist and canonicalise to their tokens.** The
/// canonical form of a schema enum is `Json::Str(token)` and *not* the
/// variant's ordinal (62 §7). That is the whole reason `server` and
/// `access_point` could be declared BEFORE `other` instead of appended after
/// it, which is what keeps `other` reading last in the generated `DECLARED`
/// array, in `schema.json`, in the equipment form's dropdown and in the
/// refusal message. If someone later makes an ordinal load-bearing — a
/// discriminant on the wire, a sort that means something — this assertion is
/// what has to be deleted first, deliberately, rather than a reordering
/// silently rewriting what an old export meant.
///
/// **Claim 2 — an old build survives a 0.3 export.** 62 §16.2 prices a new
/// enum variant as a MINOR bump *because* an old build reads the token into
/// `Variant::Unknown(token)` and keeps it verbatim. `DeviceRole` is where that
/// promise is now load-bearing for a hand-drawn estate: a home lab whose boxes
/// are all `server` opened by a 0.2 build must show `server`, not a blank.
/// Nothing round-tripped that path for `DeviceRole` before, so it is driven
/// here — the undeclared token stands in for "a token this build does not
/// know", which is exactly what `server` was to a 0.2 build yesterday.
#[test]
fn device_role_declares_the_home_lab_variants() {
    use fathom_ir::generated::ir_types::DeviceRole;

    assert_eq!(
        DeviceRole::DECLARED,
        [
            "firewall",
            "router",
            "switch",
            "load_balancer",
            "server",
            "access_point",
            "ups",
            "pdu",
            "other",
        ],
        "the declared roles, in declaration order, with `other` last"
    );

    for token in DeviceRole::DECLARED {
        let v = DeviceRole::from_token(token);
        assert!(
            !matches!(v, DeviceRole::Unknown(_)),
            "{token} fell into the unknown arm"
        );
        assert_eq!(v.to_canon(), Ok(Json::Str(token.to_owned())));
        law(v);
    }

    // Claim 2, driven: the arm an old build lands in, and what it keeps.
    let old = DeviceRole::from_canon(&Json::Str("server".to_owned())).expect("total");
    assert_eq!(DeviceRole::from_token("server"), DeviceRole::Server);
    assert_eq!(old, DeviceRole::Server);
    let unknown = DeviceRole::from_canon(&Json::Str("quantum_gateway".to_owned())).expect("total");
    assert_eq!(unknown, DeviceRole::Unknown("quantum_gateway".to_owned()));
    assert_eq!(
        unknown.to_canon(),
        Ok(Json::Str("quantum_gateway".to_owned())),
        "an unrecognised role must survive a round trip verbatim, or a newer \
         build's estate loses a field on every save an older build makes"
    );
}

#[test]
fn dispatch_names_every_registry_key() {
    // 301 -> 307 on 2026-08-15: ADR-0036's six placement keys (Rack.label,
    // .height_u, .unit_numbering; MountedIn.position_u, .height_u, .face),
    // appended after ADR-0035's LayoutPin.x/.y at 300/301. The registry is
    // append-only and a key is never reused, so this number only ever grows —
    // a SHRINK here is a retired key being recycled, which silently
    // reinterprets stored bytes, and that is the defect this guards.
    //
    // 307 -> 311 on 2026-08-29: WO-10's four `DhcpRelay` keys (server,
    // group_name, maximum_hop_count, minimum_wait_time) at 308-311, appended
    // after `MountedIn.face`. Grew, never shrank; the loop below proves each
    // new key reaches a generated arm.
    //
    // 311 -> 312 on 2026-09-16: the cables session's one new field key,
    // `Cable.sheath` at 312, appended after `DhcpRelay.minimum_wait_time`.
    // `PhysicalPort.connector`/`.service` gained enum variants on their
    // existing keys (210, 211) -- no new key, an enum variant is not a field.
    //
    // 312 -> 317 on 2026-09-16: ADR-0050's five keys -- `Rack.row`, `Rack.bay`
    // (313-314), `PowerSupply.slot`, `.serial`, `.model` (315-317) -- appended
    // after `Cable.sheath`.
    //
    // 317 -> 325 on 2026-09-18: ADR-0051 §1's eight keys -- `SitsOn.slot` (318),
    // `Surface.label`, `.form`, `.width_mm`, `.height_mm` (319-322), `FixedTo.x_mm`,
    // `.y_mm` (323-324), `PhysicalPort.face` (325) -- appended after
    // `PowerSupply.model`. `PassiveNode.form` and `PhysicalPort.connector`'s new
    // variants land on already-keyed fields -- no new key, an enum variant is not
    // a field.
    //
    // 325 -> 329 on 2026-09-18: ADR-0052 §3's four keys -- `Capture.text`,
    // `.platform`, `.line_count`, `.shape` (326-329) -- appended after
    // `PhysicalPort.face`.
    //
    // 329 -> 332 on 2026-09-19: ADR-0053 §5's three keys -- `Note.text`, `.how`,
    // `.line_count` (330-332) -- appended after `Capture.shape`.
    //
    // 332 -> 342: ADR-0058's ten keys -- `ContainerNetwork.name`,
    // `.driver`, `.subnet`, `.gateway` (333-336), `Container.name` (337),
    // `PublishedPort.protocol`, `.container_port`, `.host_port`, `.host_address`
    // (338-341), `AttachedTo.address` (342) -- appended after `Note.line_count`.
    //
    // 342 -> 343: ADR-0059's one key -- `Tag.name` (343) -- appended after
    // `AttachedTo.address`.
    //
    // 380 -> 382: custom-field values' two keys -- `FieldValue.value` (381) and
    // `FieldValue.definition` (382).
    //
    // 382 -> 383: path trace's `SecurityPolicy.match_any_application` (383).
    //
    // 404 -> 411: firmware targets' seven keys (405-411).
    // 411 -> 413: the ticked ideas' `PhysicalPort.plate_x` and `.plate_y` (412-413).
    // One more: round 15's `PhysicalPort.mac` (462; 414-461 held for the other round 15 threads).
    // 413 -> 417: cable runs and ties (414-417).
    // One more: missing links' `Cable.needs_finishing` (478, schema 0.24).
    // 413 -> 420: mesh VPNs (479-485).
    // 420 -> 442: the lesson builder (486-507, schema 0.27).
    // 442 -> 446: cards (508-511, schema 0.28).
    // 446 -> 458: the room builder (512-523, schema 0.29).
    // 458 -> 476: stock (524-541, schema 0.30).
    // 476 -> 477: `Device.firmware_target` (542, schema 0.31).
    // 477 -> 479: links between sites (543-544, schema 0.32).
    // 479 -> 486: the plan-to-maintenance flow (545-551, schema 0.33).
    // 486 -> 489: Termix in the work (552-554, schema 0.34).
    // 489 -> 496: the Work tab's ticket parts (555-561, schema 0.35).
    // 496 -> 571: the IP plan store (562-636, schema 0.36).
    // 571 -> 572: a plan's team (637, schema 0.38).
    // 572 -> 578: NAT on firewalls (638-643, schema 0.39).
    // 578 -> 579: where a thing sits along a shelf (`SitsOn.x_mm`, 644, schema 0.40).
    // 580 -> 582: telnet and plain HTTP management (646, 647, schema 0.41).
    // 582 -> 583: DhcpServer.group_name (648, schema 0.41).
    // 583 -> 592: load balancers (649-657, schema 0.43).
    // 597 -> 614: Wi-Fi networks, hostnames, DNS servers and zones (680-696, schema 0.47).
    // 614 -> 620: connection points and ArrangementPin (660-665, schema 0.48).
    // 620 -> 630: guests on a hypervisor (710-719, schema 0.49).
    // 630 -> 640: drawn equipment faces (790-799, schema 0.50).
    // 647 -> 656: missing and written off (910-918), schema 0.55.
    // 656 -> 660: warranty end (920-923), schema 0.56.
    // 644 -> 647: BIG-IP HA pairs (900-902), schema 0.54. 642 -> 644: `IpamPrefix.name` (890), `IpamRange.name` (891), schema 0.53. 641 -> 642: `LessonStep.walk` (870), schema 0.52. 640 -> 641: `VlanMember.native` (860), schema 0.51.
    assert_eq!(FIELD_KEYS.len(), 660, "the registry grew or shrank");
    // `()` is no slot type, so every key must reach an arm and refuse on the
    // type — which proves the arm exists. A missing arm would answer
    // `UnknownKey` instead.
    for (name, key) in FIELD_KEYS {
        let err =
            slot_to_canon(fathom_ir::bag::FieldKey(key), &()).expect_err("() is no slot type");
        assert!(
            matches!(err, CanonError::WrongType { key: k, .. } if k == key),
            "{name} (key {key}) has no dispatch arm: {err:?}"
        );
    }
    // A key outside the registry is named as such, in both directions.
    let absent = fathom_ir::bag::FieldKey(u32::MAX);
    assert_eq!(
        slot_to_canon(absent, &()),
        Err(CanonError::UnknownKey { key: u32::MAX })
    );
    assert!(matches!(
        slot_from_canon(absent, &Json::Null),
        Err(CanonError::UnknownKey { key: u32::MAX })
    ));
    // And one worked pair through both halves, so the dispatch is exercised
    // and not only counted: `Device.hostname` is key 6, an `Identifier`.
    let key = fathom_ir::bag::FieldKey(6);
    let j = slot_to_canon(key, &scalar::Identifier("srx-b".to_owned())).expect("writes");
    assert_eq!(j, Json::Str("srx-b".to_owned()));
    let back = slot_from_canon(key, &j).expect("reads");
    assert_eq!(
        back.downcast_ref::<scalar::Identifier>(),
        Some(&scalar::Identifier("srx-b".to_owned()))
    );
}

/// ADR-0061 path trace: the shapes that were unit structs round trip, and the
/// wire spellings are pinned (a stored design holds these bytes).
#[test]
fn policy_address_and_l4_shapes_round_trip() {
    let a = fathom_id::NodeId(ulid(1));
    let b = fathom_id::NodeId(ulid(2));
    law(value::PolicyScope::ZonePair { from: a, to: b });
    law(value::PolicyScope::InterfaceDirection {
        unit: a,
        direction: value::PolicyDirection::In,
    });
    law(value::PolicyScope::InterfaceDirection {
        unit: b,
        direction: value::PolicyDirection::Out,
    });
    law(value::PolicyScope::Global);
    assert_eq!(
        value::PolicyScope::Global.to_canon().expect("writes"),
        Json::Str("global".to_owned())
    );

    let ip = |t: &str| scalar::IpAddr::parse(t).expect("parses");
    law(value::AddressValue::Prefix(
        scalar::IpPrefix::parse("192.168.2.0/24").expect("parses"),
    ));
    law(value::AddressValue::Range(
        scalar::IpRange::parse("192.168.20.10-192.168.20.100").expect("parses"),
    ));
    law(value::AddressValue::Host(ip("2001:db8::1")));
    law(value::AddressValue::Fqdn(scalar::Fqdn(
        "ntp.example.com".to_owned(),
    )));
    law(value::AddressValue::Any);

    law(value::L4Spec::Any);
    law(value::L4Spec::Protocol {
        protocol: scalar::IpProtocol::parse("6").expect("parses"),
        source_ports: vec![],
        destination_ports: vec![
            scalar::PortRange::parse("445-445").expect("parses"),
            scalar::PortRange::parse("8000-8080").expect("parses"),
        ],
    });

    law(value::NatScope::Zone(a));
    law(value::NatScope::Interface(a));
    law(value::NatScope::RoutingInstance(b));
    law(value::NatAction::Interface);
    law(value::NatAction::Off);
    law(value::NatAction::Pool(scalar::Identifier(
        "pool-1".to_owned(),
    )));
    law(value::NatAction::Static(
        scalar::IpPrefix::parse("203.0.113.0/24").expect("parses"),
    ));
}

#[test]
fn unknown_tags_are_refused() {
    assert!(value::PolicyScope::from_canon(&Json::Str("vsys".to_owned())).is_err());
    assert!(value::PolicyScope::from_canon(&Json::Obj(BTreeMap::new())).is_err());
    assert!(value::L4Spec::from_canon(&Json::Str("tcp".to_owned())).is_err());
    assert!(value::AddressValue::from_canon(&Json::Str("everything".to_owned())).is_err());
}
