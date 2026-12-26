//! The shipped tree is the first conformance fixture: it must load, parse,
//! and pass every implemented failure gate. The warning set is pinned exactly —
//! a new warning is a change somebody must look at, not noise.

use fathom_schema::{check, Severity};
use std::path::PathBuf;

fn schema_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schema")
}

#[test]
fn shipped_tree_has_zero_failures() {
    let (_, findings) = check(&schema_root()).expect("tree loads");
    let failures: Vec<String> = findings
        .iter()
        .filter(|f| f.severity == Severity::Failure)
        .map(|f| format!("{} {}:{} {}", f.code, f.file.display(), f.line, f.message))
        .collect();
    assert!(
        failures.is_empty(),
        "shipped tree fails its own gates:\n{}",
        failures.join("\n")
    );
}

#[test]
fn shipped_tree_known_warnings_are_pinned() {
    let (_, findings) = check(&schema_root()).expect("tree loads");
    let warnings: Vec<&str> = findings
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .map(|f| f.code.as_str())
        .collect();
    // Empty since 2026-08-09. It was two `schema.identity.unexercised` for the
    // whole of this tree's life: the `SiteList` scope claimed tiers 1 and 2 of
    // `Site`, which declared no identity tuple because no source had stated one.
    // `Site` and `Device` now declare theirs, so the mismatch is gone rather
    // than suppressed — the gate is unchanged and it simply has nothing to say.
    //
    // An empty vector is a real assertion here and not a vacuous one: the next
    // warning of any code fails this test, which is the point.
    assert_eq!(
        warnings,
        Vec::<&str>::new(),
        "warning set changed — look before re-pinning"
    );
}

#[test]
fn shipped_tree_declaration_counts_hold() {
    let (tree, _) = check(&schema_root()).expect("tree loads");
    // The writer's counts, verified by the workflow's checker and again here.
    // A drift is not necessarily wrong — but it is a diff someone must mean.
    // ADR-0036 (2026-08-15) moved four of these on top of ADR-0035's row: +1
    // kind (`Rack`, 49 -> 50), +2 edges (`HasRack`, `MountedIn`, 90 -> 92),
    // +6 field keys (301 -> 307), version 0.1 -> 0.2. Scalars, enum FILES and
    // import scopes are deliberately unmoved — `Rack.unit_numbering` and
    // `MountedIn.face` are INLINE enums (62 §7 rule 4: single-use and
    // platform-invariant, so no file and no spellings map), and `height_u` /
    // `position_u` are plain `u8` with a `range` constraint rather than a new
    // scalar. Both choices are byte decisions as much as modelling ones: a
    // scalar is a type plus parse plus format plus codegen in a module with a
    // hard ceiling, bought for a bound that 62 §3.2's per-field `constraints`
    // already expresses. The `Placeable` CLASS did move — it gained `Rack` —
    // and `every_kind_but_the_pin_itself_is_placeable` below is the noticer.
    // ADR-0053 (2026-09-19, schema 0.10) moved four: +1 kind (`Note`, 54 -> 55),
    // +1 edge (`HasNote`, 100 -> 101), +1 CLASS (`Notable`, the first new class
    // since the tree was pinned, 4 -> 5), +3 field keys (`Note.text`, `.how`,
    // `.line_count`, 329 -> 332). `how` is an INLINE enum, so the enum FILE
    // count does not move. The builder moved every other tripwire in the tree
    // before the container restarted under it; this block was the one left.
    // ADR-0059 (2026-09-26, schema 0.12) moved four: +1 kind (`Tag`, 58 -> 59),
    // +2 edges (`HasTag`, `TaggedWith`, 100 -> 102 declared), +1 CLASS
    // (`Taggable`, 5 -> 6), +1 field key (`Tag.name`, 342 -> 343).
    // ADR-0060 step 7 (2026-10-02, schema 0.13): +2 kinds (`Label`, `Line`, 59 -> 61), +3 edges
    // (`HasLabel`, `HasLine`, `LineEnd`, 102 -> 105 declared), +7 field keys (344-350).
    // ADR-0061 round 7 docs (schema 0.14): +3 kinds, +4 edges, +1 class, +13 field keys (351-363).
    // ADR-0061 round 7 plans (schema 0.15): +2 kinds (`MaintenancePlan`, `PlanStep`), +2 edges
    // (`HasPlan`, `HasStep`), +17 field keys (364-380).
    // ADR-0061 troubleshooting (schema 0.18): +2 kinds (`Issue`, `IssueStep`), +2 edges (`HasIssue`,
    // `HasIssueStep`), +15 field keys (390-404).
    // Firmware targets (schema 0.19): +1 kind (`FirmwareTarget`), +1 edge (`HasFirmwareTarget`), +7 keys (405-411).
    // Cable runs and ties (schema 0.23): +2 kinds (`CableRun`, `CableTie`), +3 edges (`HasCableRun`,
    // `HasCableTie`, `Ties`), +4 keys (414-417).
    // Mesh VPNs (schema 0.26): +1 kind (`OverlayNetwork`), +2 edges (`HasOverlay`,
    // `OverlayMember`), +7 keys (479-485).
    // The lesson builder (schema 0.27): +2 kinds (`Lesson`, `LessonStep`), +2 edges (`HasLesson`,
    // `HasLessonStep`), +22 keys (486-507).
    // Cards and optics (schema 0.28): +1 kind (`Card`), +2 edges (`HasCard`, `OnCard`), +1 class (`CardHost`),
    // +4 keys (508-511).
    // The room builder (schema 0.29): +3 kinds (`FloorPlan`, `Room`, `RoomCorner`), +3 edges
    // (`HasFloorPlan`, `HasRoom`, `HasRoomCorner`), +12 keys (512-523).
    // Available inventory (schema 0.30): +3 kinds (`Store`, `StockItem`, `StockLevel`), +6 edges
    // (`HasStore`, `HasStock`, `HasStockLevel`, `InStore`, `ReservedFor`, `ForIssue`).
    // The IP plan store (schema 0.36, ADR-0083): +11 `plan`-layer kinds, no edges, no class.
    // NAT on firewalls (schema 0.39): +1 kind (`NatPool`), +1 edge (`HasNatPool`), +6 keys (638-643).
    // DHCP servers (schema 0.41, sign-off r145): +1 kind (`DhcpServer`), +2 edges
    // (`HasDhcpServer`, `ServesDhcpOn`), +1 key (648).
    // Load balancers (schema 0.43, ADR-0093): +3 kinds, +5 edges, +9 keys (649-657).
    // Wi-Fi, hostnames and DNS (schema 0.47, MOD-10 to MOD-12): +4 kinds (`WifiNetwork`,
    // `Hostname`, `DnsServer`, `DnsZone`), +9 edges (`HasWifiNetwork`, `Broadcasts`,
    // `HasHostname`, `ServedBy`, `RoutedVia`, `HasDnsServer`, `HasDnsZone`, `Serves`,
    // `Forwards`), +1 class (`DnsHost`), +17 keys (680-696).
    // ADR-0095 (schema 0.48): +1 kind (ArrangementPin), +1 edge (HasArrangementPin), +6 keys.
    // Guests on a hypervisor (schema 0.49, ADR-0103): +2 kinds (`Guest`, `GuestNic`), +4 edges
    // (`HasGuest`, `HasGuestNic`, `VNicOn`, `BridgePort`), +10 keys (710-719).
    // Drawn faces (schema 0.50, ADR-0101): +1 kind (`FaceMark`), +1 edge (`HasMark`), +10 keys
    // (790-799).
    // BIG-IP HA pairs (schema 0.54, #444): +2 edges (`FloatsIn`, `OfUnit`), +3 keys (900-902).
    // Missing and written off (schema 0.55, ADR-0110): +9 keys (910-918); no kind, edge or class.
    // Warranty end (schema 0.56, ADR-0110): +4 keys (920-923); no kind, edge or class.
    assert_eq!(tree.kinds.len(), 106, "kind count");
    assert_eq!(tree.edges.len(), 164, "edge count (108 + 8 derived)");
    // Custom-field values (2026-10-02, schema 0.16): +1 kind (`FieldValue`), +1 edge
    // (`HasFieldValue`), +1 CLASS (`Fieldable`), +2 field keys (380 -> 382).
    assert_eq!(tree.scalars.len(), 61, "scalar count");
    assert_eq!(tree.enums.len(), 10, "enum file count");
    // 9 -> 10: `DnsHost` (Device, Container), the owners of a DnsServer (schema 0.47).
    assert_eq!(tree.classes.len(), 10, "class count");
    assert_eq!(tree.import_scopes.len(), 4, "import scope count");
    let fk = tree.field_keys.as_ref().expect("registry loads");
    // The owner's ticked ideas (schema 0.20): +2 field keys (`PhysicalPort.plate_x`, `.plate_y`,
    // 412-413). No kind, edge or class moves.
    // Round 15 quality-of-life (schema 0.21): +1 field key (`PhysicalPort.mac`, 462; 414-461 are held for the other round 15 threads).
    // Cable runs and ties (schema 0.23): +4 field keys (414-417).
    // Missing links (schema 0.24): +1 field key (`Cable.needs_finishing`, 478).
    // Mesh VPNs (schema 0.26): +7 field keys (479-485).
    // The lesson builder (schema 0.27): +22 field keys (486-507).
    // Cards and optics (schema 0.28): +4 field keys (508-511).
    // The room builder (schema 0.29): +12 field keys (512-523). Stock (0.30): +18 (524-541).
    // A device's own chosen version (schema 0.31): +1 (`Device.firmware_target`, 542).
    // Links between sites (schema 0.32): +2 field keys (543-544).
    // The plan-to-maintenance flow (schema 0.33): +7 field keys (545-551).
    // Termix in the work (schema 0.34): +3 field keys (552-554).
    // The Work tab's ticket parts (schema 0.35): +7 field keys (555-561).
    // The IP plan store (schema 0.36): +75 field keys (562-636).
    // A plan's team (schema 0.38): +1 field key (637).
    // 572 -> 578: NAT on firewalls (638-643, schema 0.39).
    // 578 -> 579: where a thing sits along a shelf (`SitsOn.x_mm`, 644, schema 0.40).
    // 580 -> 582: telnet and plain HTTP management (646, 647, schema 0.41).
    // 582 -> 583: DhcpServer.group_name (648, schema 0.41).
    // 583 -> 592: load balancers (649-657, schema 0.43).
    // 592 -> 597: shipments on spares, a spare's firmware and a doc's kind (770-773, 780).
    // 597 -> 614: Wi-Fi, hostnames and DNS (680-696, schema 0.47).
    // 614 -> 620: connection points and ArrangementPin (660-665, schema 0.48).
    // 620 -> 630: guests on a hypervisor (710-719, schema 0.49).
    // 630 -> 640: drawn equipment faces (790-799, schema 0.50).
    // 647 -> 656: missing and written off (910-918), schema 0.55.
    // 656 -> 660: warranty end (920-923), schema 0.56.
    // 644 -> 647: BIG-IP HA pairs (900-902), schema 0.54. 642 -> 644: `IpamPrefix.name` (890), `IpamRange.name` (891), schema 0.53. 641 -> 642: `LessonStep.walk` (870), schema 0.52. 640 -> 641: `VlanMember.native` (860), schema 0.51.
    assert_eq!(fk.entries.len(), 660, "field-key registry entries");
    // ADR-0037 (2026-08-16) moved exactly ONE of these: version 0.2 -> 0.3. Two
    // `Device.role` variants is not a kind, not an edge, not a field and not a
    // key — the registry is untouched at 307 — and `role` is an INLINE enum, so
    // `enums` (the FILE count) does not move either. That the only line to change
    // here is the version is itself the evidence that the change is as small as
    // ADR-0037 claims.
    //
    // 0.3 -> 0.4 (2026-08-28) is the same shape of evidence again: relaxing
    // `PhysicalPort.label` to `0..1` (the owner's answer to 57 §13.5's open
    // decision 8, 70 §18) moves no count in this function — same kinds, same
    // edges, same 307 keys, same files. A cardinality is not a declaration.
    //
    // 0.4 -> 0.5 (2026-08-29) is WO-10 and moves three of the counts above:
    // +1 kind (`DhcpRelay`, 50 -> 51), +3 edges (`HasDhcpRelay`, `RelaysFor`,
    // `RelayServerIn`, 92 -> 95 -- THREE, not the order's original two, because
    // the owner chose a real `RoutingInstance` edge over a string field,
    // 70 §18.5), +4 field keys (308-311, 307 -> 311). Scalars, enum files,
    // classes and scopes are unmoved: `server` is the existing `IpAddr`,
    // `group_name` the existing `Identifier`, the two limits plain `u32`. The
    // `Placeable` CLASS gained `DhcpRelay` and the noticer below still holds.
    //
    // 0.5 -> 0.6 (2026-09-16) is the cables session's schema half and moves
    // exactly one count: +1 field key (`Cable.sheath`, 311 -> 312). No kind,
    // no edge, no scalar, no enum FILE, no class, no import scope --
    // `Cable.sheath` and `PhysicalPort.connector`/`.service`'s new variants
    // are all INLINE enums, and the two variant additions land on already-
    // keyed fields, so only the registry and the version move.
    //
    // 0.6 -> 0.7 (2026-09-16) is ADR-0050 (the rear elevation) and moves four of the
    // counts above: +1 kind (`PowerSupply`, 51 -> 52), +1 edge (`FittedIn`, 95 -> 96),
    // +5 field keys (313-317, 312 -> 317, two on Rack and three on PowerSupply). Scalars,
    // enum FILE count and import scopes are unmoved: `row` is `Text`, `bay` and `slot`'s
    // siblings are `u16`/`Text`/`Identifier`, all pre-existing types. The `class` count
    // stays 4 -- no class added -- but two of the four existing classes widen their
    // membership (`Placeable` gains `PowerSupply`, `PortHost` gains `PowerSupply`), which
    // is why `every_kind_but_the_pin_itself_is_placeable` below is still the noticer for
    // the first and there is no equivalent noticer for the second, per PortHost's own doc.
    //
    // 0.7 -> 0.8 (2026-09-18) is ADR-0051 §1 (the shapes) and moves five of the counts
    // above: +1 kind (`Surface`, 52 -> 53), +3 edges (`SitsOn`, `HasSurface`, `FixedTo`,
    // 96 -> 99), +8 field keys (318-325, 317 -> 325). Scalars, enum FILE count, class
    // count and import scopes are unmoved: `PassiveNode.form`'s three new variants
    // (`shelf`, `outlet`, `board`) and `PhysicalPort.connector`'s two (`nema515r`,
    // `nema515p`) land on already-keyed, already-inline enums -- no new file, no new
    // key. The `Placeable` CLASS gained `Surface` and the noticer below still holds;
    // `PortHost` is untouched -- `Surface` hosts no ports.
    //
    // 0.8 -> 0.9 (2026-09-18) is ADR-0052 §3 (the config drawer) and moves three of the
    // counts above: +1 kind (`Capture`, 53 -> 54), +1 edge (`HasCapture`, 99 -> 100),
    // +4 field keys (326-329, 325 -> 329). Scalars, enum FILE count, class count and
    // import scopes are unmoved: `Capture.platform` is the existing `PlatformId`
    // (`Device.platform`'s own scalar), `line_count` is plain `u32`, `text` and `shape`
    // are the existing `Text`. The `class` count stays 4 -- no class added -- but
    // `Placeable` widens to include `Capture`, exactly as it widened for `Surface`, and
    // the noticer below still holds. `PortHost` is untouched -- a capture hosts no ports.
    //
    // 0.10 -> 0.11 is ADR-0058 (networks in Inventory; Docker on its host)
    // and moves five of the counts above: +3 kinds (`ContainerNetwork`, `Container`,
    // `PublishedPort`, 55 -> 58), +5 edges (`HasContainerNetwork`, `HasContainer`,
    // `HasPublishedPort`, `AttachedTo`, `ParentUnit`, 101 -> 106), +10 field keys
    // (333-342, 332 -> 342). Scalars, enum FILE count and import scopes are unmoved --
    // every field reuses an existing scalar or an inline enum (`driver`). The `class`
    // count stays 5 -- no class added -- but `Placeable` widens to include all three,
    // exactly as it widened for `Capture` and `Note`, and the noticer below still holds.
    //
    // 0.11 -> 0.12 is ADR-0059 (tags) and moves four of the counts above: +1 kind
    // (`Tag`, 58 -> 59), +2 edges (`HasTag`, `TaggedWith`, 106 -> 108), +1 class
    // (`Taggable`, 5 -> 6), +1 field key (`Tag.name`, 342 -> 343). Scalars, enum
    // FILE count and import scopes are unmoved -- `Tag.name` reuses `Text`.
    //
    // 0.15 -> 0.16 is custom-field values and moves the same four counts, as noted above.
    //
    // 0.19 -> 0.20 is the owner's ticked ideas: two optional PhysicalPort fields and one
    // `Label.form` variant; only the field-key count above moves.
    //
    // 0.20 -> 0.21 is round 15's quality-of-life items: one optional PhysicalPort field, `mac`.
    //
    // 0.21 -> 0.22 is the describe-a-model builder: three `PhysicalPort.face` variants
    // (left, right, top); none of the counts above moves.
    //
    // 0.22 -> 0.23 is cable runs and ties: two kinds, three edges, four field keys (414-417);
    // the counts above already carry them.
    // 0.23 -> 0.24 is missing links for cables: one optional `Cable` field, `needs_finishing` (478).
    // 0.24 -> 0.25 is the LAG plan step: one variant, `lag`, on `PlanStep.kind`.
    // 0.25 -> 0.26 is mesh VPNs: one kind, two edges, seven field keys (479-485).
    // 0.26 -> 0.27 is the lesson builder: two kinds, two edges, twenty-two field keys (486-507).
    // 0.27 -> 0.28 is cards and optics: one kind, two edges, one class, four field keys (508-511).
    // 0.28 -> 0.29 is the room builder: three kinds, three edges, twelve field keys (512-523).
    // 0.29 -> 0.30 is available inventory: three kinds, six edges, eighteen field keys (524-541).
    // 0.30 -> 0.31 is a device's own chosen version: one optional `Device` field (542).
    // 0.31 -> 0.32 is links between sites: two optional `ExternalPeer` fields (543-544).
    // 0.32 -> 0.33 is the plan-to-maintenance flow: seven optional plan, step and issue fields (545-551).
    // 0.33 -> 0.34 is Termix in the work: `PlanStep.seen`, `.compared` and `PhysicalPort.console_baud` (552-554).
    // 0.34 -> 0.35 is the Work tab's ticket parts: seven optional fields (555-561), Notable widened.
    // 0.35 -> 0.36 is the IP plan store: eleven `plan`-layer kinds no design holds (562-636).
    // 0.36 -> 0.37 is a plan called off: one variant, `called_off`, on `MaintenancePlan.stage`.
    // 0.37 -> 0.38 is a plan's team: one optional field, `MaintenancePlan.team` (637).
    // 0.38 -> 0.39 is NAT on firewalls: NatPool, HasNatPool, NatRule.match_destination_port.
    // 0.39 -> 0.40 is where a thing sits along a shelf: one optional field, `SitsOn.x_mm` (644).
    // 0.40 -> 0.41: two optional SystemSettings fields, telnet_enabled and http_enabled.
    // 0.41 -> 0.42 is `ups` and `pdu` on `Device.role` (MOD-7): two enum variants, no key.
    // 0.42 -> 0.43 is load balancers (ADR-0093): three kinds, five edges, keys 649-657.
    // 0.43 -> 0.44 is StockItem joining Docable (VER-5): a spare holds docs and a photo.
    // 0.44 -> 0.45 is shipments on spares (INV-3): `in_transit` on `StockItem.state`, two optional fields (770, 771);
    // and a spare's firmware (INV-4): `StockItem.version` and `.platform` (772, 773).
    // 0.45 -> 0.46 is a doc's kind: one optional field, `Doc.kind` (780).
    // 0.46 -> 0.47 is Wi-Fi networks, public hostnames, DNS servers and zones (MOD-10 to MOD-12).
    // 0.47 -> 0.48 is ADR-0095: three PhysicalPort fields, ArrangementPin, HasArrangementPin.
    // 0.48 -> 0.49 is guests on a hypervisor (ADR-0103): two kinds, four edges, a variant, a field.
    // 0.49 -> 0.50 is drawn equipment faces (ADR-0101): FaceMark, HasMark, Chassis.drawn_model
    // and drawn_version, `usb` on PhysicalPort.connector; field keys 790-799.
    // 0.52 -> 0.53: a name on prefixes and ranges (890, 891), optional text; MINOR.
    // 0.53 -> 0.54: BIG-IP HA pairs (#444): three optional fields and two reference edges; MINOR.
    // 0.54 -> 0.55: missing and written off (ADR-0110): nine optional fields and `missing` on
    // `StockItem.state`; MINOR.
    // 0.55 -> 0.56: warranty end (920-923), four optional dates; MINOR.
    // 0.51 -> 0.52: a lesson step's `walk` (870), an optional bool; MINOR.
    // 0.50 -> 0.51: a trunk's native VLAN, `VlanMember.native` (860), and `MountedIn.position_u` 1 -> 0..1.
    assert_eq!(tree.version.as_deref(), Some("0.56"));
}

/// The `Placeable` class means *"every kind the diagram can draw as a box"*, and
/// today that is every declared kind but `LayoutPin` itself (ADR-0035). A class
/// is a list of names, so the sentence and the list can drift the moment a kind
/// is added — and the drift is silent and invisible in the worst direction: the
/// new kind simply cannot be placed, with nothing anywhere to say so.
///
/// This is the noticer. It is a test rather than a gate because the rule is
/// ADR-0035's, not `62`'s: a later record could decide that some kinds are
/// deliberately unplaceable, and then this test changes to say which, in one
/// place, with the reasoning beside it.
///
/// ADR-0083 (schema 0.36) is that later record: the `plan` layer's kinds are records
/// of the IP plan store on the server, never nodes in a design, so nothing places one.
/// ADR-0095 (schema 0.43) adds `ArrangementPin`, `LayoutPin`'s sibling, for the same reason.
#[test]
fn every_kind_but_the_pin_itself_is_placeable() {
    let (tree, _) = check(&schema_root()).expect("tree loads");
    let class = tree
        .classes
        .iter()
        .find(|c| c.name == "Placeable")
        .expect("the Placeable class is declared");
    let mut want: Vec<&str> = tree
        .kinds
        .iter()
        .filter(|k| k.layer.as_deref() != Some("plan"))
        .map(|k| k.name.as_str())
        .filter(|n| *n != "LayoutPin" && *n != "ArrangementPin")
        .collect();
    let mut have: Vec<&str> = class.members.iter().map(String::as_str).collect();
    want.sort_unstable();
    have.sort_unstable();
    assert_eq!(
        have, want,
        "Placeable and kinds: have drifted — a kind added to schema.yaml is not placeable, \
         or LayoutPin has been admitted to the class it is the target of"
    );
}
