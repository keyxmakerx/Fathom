//! The generated schema tables an L0-enforcing store reads (WO-02 §4.1):
//! endpoint kind sets, both L0 cardinality bounds, the symmetric flag, the
//! root-containment flag, and the slot-type registry.
//!
//! These tests pin the tables to the facts `schema/schema.yaml` states, so a
//! store never has to hand-copy one of them (ADR-0008) and a schema edit that
//! moves one of these facts shows up here rather than as a store that quietly
//! refuses the wrong writes.

use fathom_ir::generated::accessors::slot_type;
use fathom_ir::generated::ir_types::{EdgeCardBound, EdgeClass, EdgeKind, FIELD_KEYS};

/// The six `from: [root]` containment edges (`11` §7.2's *root*, as
/// transcribed in `schema/schema.yaml`'s containment section). ADR-0059
/// appended `HasTag`, `HasTenant`'s own shape.
const ROOT_EDGES: [EdgeKind; 17] = [
    EdgeKind::HasTunnel,
    EdgeKind::HasPremises,
    EdgeKind::HasCable,
    EdgeKind::HasTenant,
    EdgeKind::HasServiceType,
    EdgeKind::HasTag,
    EdgeKind::HasLabel,
    EdgeKind::HasLine,
    EdgeKind::HasPlan,
    EdgeKind::HasIssue,
    EdgeKind::HasDoc,
    EdgeKind::HasFirmwareTarget,
    EdgeKind::HasOverlay,
    EdgeKind::HasLesson,
    EdgeKind::HasStore,
    EdgeKind::HasStock,
    EdgeKind::HasStockLevel,
];

#[test]
fn containment_in_bounds_are_exactly_one() {
    // 11 §7.2: "Exactly one containment in-edge per node." Every containment
    // edge kind states it as `in: "1"`; the root five are excluded because
    // the workspace root is not a node and this store refuses their writes.
    for k in EdgeKind::ALL {
        if k.class() != EdgeClass::Containment || ROOT_EDGES.contains(&k) {
            continue;
        }
        assert_eq!(
            k.in_bound_l0(),
            EdgeCardBound {
                min: 1,
                max: Some(1)
            },
            "containment edge `{}` in-bound",
            k.name()
        );
    }
}

#[test]
fn symmetric_is_link_and_passthrough_only() {
    let symmetric: Vec<&'static str> = EdgeKind::ALL
        .iter()
        .filter(|k| k.symmetric())
        .map(|k| k.name())
        .collect();
    assert_eq!(symmetric, vec!["Link", "PassThrough"]);
}

#[test]
fn root_containment_is_the_seventeen_root_edges() {
    let root: Vec<&'static str> = EdgeKind::ALL
        .iter()
        .filter(|k| k.root_containment())
        .map(|k| k.name())
        .collect();
    let expected: Vec<&'static str> = ROOT_EDGES.iter().map(|k| k.name()).collect();
    assert_eq!(root, expected);
    for k in ROOT_EDGES {
        assert_eq!(k.class(), EdgeClass::Containment, "{}", k.name());
    }
}

#[test]
fn from_to_sets_nonempty_unless_root() {
    for k in EdgeKind::ALL {
        assert!(
            !k.to_kinds().is_empty(),
            "`{}` declares an empty to: set",
            k.name()
        );
        assert_eq!(
            k.from_kinds().is_empty(),
            k.root_containment(),
            "`{}`: an empty from: set is the root token and nothing else",
            k.name()
        );
    }
}

#[test]
fn slot_type_covers_every_registry_key() {
    // 299 -> 306 on 2026-08-15: ADR-0035's seven placement keys. See the twin
    // assertion in `canon_laws.rs` — both pin the same registry from opposite
    // sides (canon dispatch and slot typing), so both move together or one of
    // the two tables has silently lost a key.
    // 307 -> 311 on 2026-08-29: WO-10's four `DhcpRelay` keys at 308-311;
    // the loop below is what proves each reaches a slot type.
    // 311 -> 312 on 2026-09-16: the cables session's `Cable.sheath` key at
    // 312; `PhysicalPort.connector`/`.service` gained enum variants on their
    // existing keys, not new ones.
    // 312 -> 317 on 2026-09-16: ADR-0050's five keys -- `Rack.row`, `.bay`
    // (313-314), `PowerSupply.slot`, `.serial`, `.model` (315-317).
    // 317 -> 325 on 2026-09-18: ADR-0051 §1's eight keys -- `SitsOn.slot` (318),
    // `Surface.label`, `.form`, `.width_mm`, `.height_mm` (319-322), `FixedTo.x_mm`,
    // `.y_mm` (323-324), `PhysicalPort.face` (325).
    // 325 -> 329 on 2026-09-18: ADR-0052 §3's four `Capture` keys -- `.text`,
    // `.platform`, `.line_count`, `.shape` (326-329).
    // 329 -> 332 on 2026-09-19: ADR-0053 §5's three `Note` keys -- `.text`,
    // `.how`, `.line_count` (330-332).
    // 332 -> 342: ADR-0058's ten keys -- `ContainerNetwork.name`,
    // `.driver`, `.subnet`, `.gateway` (333-336), `Container.name` (337),
    // `PublishedPort.protocol`, `.container_port`, `.host_port`,
    // `.host_address` (338-341), `AttachedTo.address` (342).
    // 342 -> 343: ADR-0059's one key -- `Tag.name` (343).
    // 343 -> 350: ADR-0060 step 7's seven keys (344-350).
    // 380 -> 382: custom-field values' two keys, `FieldValue.value` and `.definition` (381-382).
    // 404 -> 411: firmware targets' seven keys (405-411).
    // 411 -> 413: `PhysicalPort.plate_x` and `.plate_y` (412-413, schema 0.20).
    // One more key: `PhysicalPort.mac` (462, schema 0.21; 414-461 held for the other round 15 threads).
    // 413 -> 417: cable runs and ties (414-417, schema 0.23).
    // One more key: `Cable.needs_finishing` (478, schema 0.24).
    // 413 -> 420: mesh VPNs (479-485, schema 0.26).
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
    assert_eq!(
        FIELD_KEYS.len(),
        // 597 -> 614: Wi-Fi, hostnames and DNS (680-696), schema 0.47.
        // 614 -> 620: connection points (660-662) and ArrangementPin (663-665), schema 0.48.
        // 620 -> 630: guests on a hypervisor (710-719), schema 0.49.
        // 630 -> 640: drawn equipment faces (790-799), schema 0.50.
        // 640 -> 641: `VlanMember.native` (860), schema 0.51.
        660, // 656 -> 660: warranty end (920-923), schema 0.56. 647 -> 656: missing and written off (910-918), schema 0.55. 644 -> 647: BIG-IP HA pairs (900-902), schema 0.54. 642 -> 644: `IpamPrefix.name` (890) and `IpamRange.name` (891), schema 0.53. 641 -> 642: `LessonStep.walk` (870), schema 0.52. 580 -> 583: plaintext management (646, 647) and DhcpServer (648), schema 0.41; 583 -> 592: load balancers (649-657, schema 0.43); 592 -> 596: shipments on spares (770, 771) and a spare's version and platform (772, 773), schema 0.45; 596 -> 597: `Doc.kind` (780), schema 0.46.
        "the registry the tables are cut from"
    );
    for (name, key) in FIELD_KEYS {
        let slot = slot_type(fathom_ir::bag::FieldKey(key));
        let (_, path) = slot.unwrap_or_else(|| panic!("no slot type for `{name}` (key {key})"));
        assert!(!path.is_empty(), "`{name}` declares an empty type path");
    }
    // A key outside the registry has no slot type — retired keys are never
    // reused (62 §2.3), so `None` is the honest answer, not a panic.
    assert!(slot_type(fathom_ir::bag::FieldKey(0)).is_none());
    assert!(slot_type(fathom_ir::bag::FieldKey(u32::MAX)).is_none());
}
