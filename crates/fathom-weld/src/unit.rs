//! A second unit of an HA pair, pasted into the pair's device (#444 P2).
//!
//! A BIG-IP pair is one `Device` whose units each print their own config, and a sync-failover
//! device group keeps the two in step ("A Sync-Failover device group contains devices that
//! synchronize configuration data", DSC 11.6). So the second unit's paste is mostly a second
//! reading of what the first already gave, and is not written again: each of its nodes is
//! matched to the pair's node of the same kind, under the same matched owner, by its naming
//! field, and a match writes nothing, so the first unit's reading and its provenance stand.
//! What the second reading says differently is reported, never written over the first.
//!
//! What is the unit's own, and written: its `Chassis` (named by the unit's hostname), its
//! capture, and its non-floating self IPs, each tied to its unit's chassis by `OfUnit`. "The
//! system does not synchronize non-floating self IP addresses" (DSC Administration 14.1.0,
//! "Managing Configuration Synchronization", read 2026-12-22). Nothing else is taken to be the
//! unit's own: F5's full list of what is not synced could not be established (K21259300, which
//! the forums cite, was not readable), so anything only this unit holds is reported as only
//! here and not written.
//!
//! Which unit is active is never written: it is state, not config (#444 option A).

use fathom_canon::Json;
use fathom_graph::{CaptureId, EdgeId, ElementId, Graph, NodeId};
use fathom_ingest::IngestOutput;
use fathom_ir::bag::{FieldBag, FieldKey};
use fathom_ir::generated::accessors::slot_to_canon;
use fathom_ir::generated::ir_types::{EdgeKind, NodeKind};

use crate::apply::{
    attach_capture, derived_owner, field_error, field_key, span_of, whole_capture, Unresolved,
    WeldError, WeldOutput,
};
use crate::mint::Mint;
use crate::{containment_edge, plan, prov, Manifest};

/// How one of the paste's objects (a node the root holds directly, with everything under it)
/// stands against the pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinOutcome {
    /// The pair holds it, and it reads the same.
    Agrees,
    /// The pair holds it and this unit reads it differently; the pair keeps its reading.
    Differs,
    /// This unit's own (a non-floating self IP): written, tied to this unit's chassis.
    Own,
    /// Only this unit holds it; not written.
    OnlyHere,
}

impl JoinOutcome {
    pub fn word(self) -> &'static str {
        match self {
            JoinOutcome::Agrees => "agrees",
            JoinOutcome::Differs => "differs",
            JoinOutcome::Own => "own",
            JoinOutcome::OnlyHere => "only",
        }
    }
}

/// One row of the join's report: an object the paste's root holds directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinRow {
    pub outcome: JoinOutcome,
    pub kind: NodeKind,
    /// Its naming field as the gated text gave it; empty when it has none.
    pub name: String,
    /// The pair's node it is (matched or written); `None` for `OnlyHere`.
    pub node: Option<NodeId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitJoin {
    /// The unit's new chassis.
    pub chassis: NodeId,
    /// One row per object the root holds directly, in fragment order.
    pub rows: Vec<JoinRow>,
}

/// The fields that name a node, in the order tried: the first the fragment asserts is the one
/// it is matched by. A node with none is matched by every field it asserts.
const NAMING: [&str; 4] = ["name", "value", "index", "number"];

fn naming_key(kind: NodeKind, node: &fathom_ingest::bind::FragNode) -> Option<FieldKey> {
    NAMING.iter().find_map(|f| {
        let key = field_key(&format!("{}.{f}", kind.name()));
        node.fields.iter().any(|a| a.key == key).then_some(key)
    })
}

fn canon_of(key: FieldKey, value: &dyn core::any::Any) -> Option<Json> {
    slot_to_canon(key, value).ok()
}

fn words(j: &Json) -> String {
    match j {
        Json::Str(s) => s.clone(),
        Json::Int(i) => i.to_string(),
        Json::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

/// The sync-failover group a device or the paste's root names.
fn group_of(fields: Option<Json>) -> Option<String> {
    match fields {
        Some(Json::Str(s)) if !s.is_empty() => Some(s),
        _ => None,
    }
}

/// Paste a second unit's config into the HA pair `device` (#444 P2). Refused unless `device`
/// is a live `Device` that already carries a capture and names the same sync-failover group
/// (`Device.ha_group`) as the paste. See the module doc for what is written.
pub fn apply_as_unit(
    graph: &mut Graph,
    ingest: &IngestOutput,
    manifest: &Manifest<'_>,
    device: NodeId,
) -> Result<(WeldOutput, UnitJoin), WeldError> {
    let fragment = &ingest.fragment;
    plan::validate(fragment)?;
    if device.kind != NodeKind::Device {
        return Err(WeldError::TargetNotDevice);
    }
    let Some(target) = graph.node(device).filter(|n| n.absent_since.is_none()) else {
        return Err(WeldError::TargetNotDevice);
    };
    let captured = graph
        .out(device, EdgeKind::HasCapture)
        .any(|e| e.absent_since.is_none());
    let ha = field_key("Device.ha_group");
    let theirs = group_of(target.field(ha).and_then(|v| canon_of(ha, v)));
    let root = fragment.nodes.first().ok_or(WeldError::NotDeviceRooted)?;
    let placeholder: Vec<NodeId> = vec![device; fragment.nodes.len()];
    let ours = root
        .fields
        .iter()
        .find(|a| a.key == ha)
        .and_then(|a| plan::bound_any(ElementId::Node(device), a, &placeholder).ok())
        .and_then(|v| group_of(canon_of(ha, v.as_ref())));
    match (&theirs, &ours) {
        (Some(t), Some(o)) if captured && t == o => {}
        _ => return Err(WeldError::NotSameGroup),
    }

    // Owners: declared, or the one the schema allows (`apply`'s own rule).
    let n = fragment.nodes.len();
    let mut owner_of = vec![usize::MAX; n];
    for (i, node) in fragment.nodes.iter().enumerate().skip(1) {
        put(
            &mut owner_of,
            i,
            match node.owner {
                Some(o) => usize::try_from(o.0).unwrap_or(usize::MAX),
                None => derived_owner(root.kind, node.kind)?,
            },
        );
    }
    let kind_of = |i: usize| fragment.nodes.get(i).map(|n| n.kind);
    let top = |mut i: usize| {
        while i != 0 && at(&owner_of, i, 0) != 0 {
            i = at(&owner_of, i, 0);
        }
        i
    };

    // The unit's own: an interface one of whose units holds an address and none floats.
    let floats: Vec<usize> = fragment
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::FloatsIn)
        .map(|e| e.from.0 as usize)
        .collect();
    let mut own = vec![false; n];
    for (i, node) in fragment.nodes.iter().enumerate().skip(1) {
        if node.kind != NodeKind::Address {
            continue;
        }
        let mut up = at(&owner_of, i, usize::MAX);
        while up != 0 && up != usize::MAX {
            if kind_of(up) == Some(NodeKind::Interface) {
                put(&mut own, up, true);
                break;
            }
            up = at(&owner_of, up, usize::MAX);
        }
    }
    for &u in &floats {
        if let Some(&o) = owner_of.get(u) {
            if let Some(slot) = own.get_mut(o) {
                *slot = false;
            }
        }
    }
    let in_own = |mut i: usize| {
        while i != 0 && i != usize::MAX {
            if at(&own, i, false) {
                return true;
            }
            i = at(&owner_of, i, usize::MAX);
        }
        false
    };

    // Match every other node to the pair's, in fragment order (owners come first).
    let mut bound: Vec<Option<NodeId>> = vec![None; n];
    put(&mut bound, 0, Some(device));
    for (i, node) in fragment.nodes.iter().enumerate().skip(1) {
        if in_own(i) {
            continue;
        }
        let owner = at(&owner_of, i, usize::MAX);
        let (Some(parent), Some(owner_kind)) = (at(&bound, owner, None), kind_of(owner)) else {
            continue;
        };
        let Some(edge) = containment_edge(owner_kind, node.kind) else {
            continue;
        };
        let children: Vec<NodeId> = graph
            .out(parent, edge)
            .filter(|e| e.absent_since.is_none() && e.to.kind == node.kind)
            .map(|e| e.to)
            .filter(|c| graph.node(*c).is_some_and(|c| c.absent_since.is_none()))
            .collect();
        let found = match naming_key(node.kind, node) {
            Some(key) => {
                let want = node
                    .fields
                    .iter()
                    .find(|a| a.key == key)
                    .and_then(|a| plan::bound_any(ElementId::Node(device), a, &placeholder).ok())
                    .and_then(|v| canon_of(key, v.as_ref()));
                children.into_iter().find(|c| {
                    let have = graph
                        .node(*c)
                        .and_then(|c| c.field(key))
                        .and_then(|v| canon_of(key, v));
                    want.is_some() && have == want
                })
            }
            // A node with no naming field (a pool member: its address and port) is the pair's
            // one whose every field the paste asserts reads the same.
            None => {
                let same: Vec<NodeId> = children
                    .into_iter()
                    .filter(|c| {
                        let held = graph.node(*c);
                        node.fields.iter().all(|a| {
                            let want = plan::bound_any(ElementId::Node(device), a, &placeholder)
                                .ok()
                                .and_then(|v| canon_of(a.key, v.as_ref()));
                            let have = held
                                .and_then(|n| n.field(a.key))
                                .and_then(|v| canon_of(a.key, v));
                            want.is_some() && want == have
                        })
                    })
                    .collect();
                match same.as_slice() {
                    [one] => Some(*one),
                    _ => None,
                }
            }
        };
        put(&mut bound, i, found);
    }

    // What differs: a matched node's asserted field the pair reads otherwise, or a fragment
    // edge between matched nodes the pair does not hold.
    let ids: Vec<NodeId> = bound.iter().map(|b| b.unwrap_or(device)).collect();
    let mut differs = vec![false; n];
    let skip = [field_key("Device.hostname"), field_key("Device.os_version")];
    for (i, frag) in fragment.nodes.iter().enumerate().skip(1) {
        let Some(id) = at(&bound, i, None) else {
            continue;
        };
        let node = graph.node(id);
        for a in &frag.fields {
            if skip.contains(&a.key) {
                continue;
            }
            let want = plan::bound_any(ElementId::Node(id), a, &ids)
                .ok()
                .and_then(|v| canon_of(a.key, v.as_ref()));
            let have = node
                .and_then(|n| n.field(a.key))
                .and_then(|v| canon_of(a.key, v));
            if want.is_none() || want != have {
                put(&mut differs, i, true);
            }
        }
    }
    for e in &fragment.edges {
        let (f, t) = (e.from.0 as usize, e.to.0 as usize);
        if let (Some(Some(from)), Some(Some(to))) = (bound.get(f), bound.get(t)) {
            let held = graph
                .out(*from, e.kind)
                .any(|x| x.absent_since.is_none() && x.to == *to);
            if !held && f != 0 {
                put(&mut differs, f, true);
            }
        }
    }

    // The report, one row per object the root holds directly.
    let mut rows: Vec<(usize, JoinOutcome)> = (1..n)
        .filter(|&i| at(&owner_of, i, usize::MAX) == 0)
        .map(|t| {
            let outcome = if at(&own, t, false) {
                JoinOutcome::Own
            } else if at(&bound, t, None).is_none() {
                JoinOutcome::OnlyHere
            } else {
                JoinOutcome::Agrees
            };
            (t, outcome)
        })
        .collect();
    for i in 1..n {
        let t = top(i);
        let bad = at(&differs, i, false) || (at(&bound, i, None).is_none() && !in_own(i));
        if !bad {
            continue;
        }
        if let Some((_, o)) = rows.iter_mut().find(|(r, _)| *r == t) {
            if *o == JoinOutcome::Agrees {
                *o = JoinOutcome::Differs;
            }
        }
    }

    // ---- writes ----------------------------------------------------------------------
    let mut mint = Mint::new(manifest.at, manifest.entropy)?;
    let whole = whole_capture(ingest.capture.text());
    let capture = CaptureId(mint.next()?);
    graph
        .begin_batch(manifest.batch, manifest.label)
        .map_err(WeldError::Store)?;

    // The first unit's chassis is named, at the join, by the device's hostname, which its own
    // paste gave; its self IPs that do not float are tied to it.
    let hostname = field_key("Device.hostname");
    let chassis_name = field_key("Chassis.hostname");
    let mut first: Vec<NodeId> = graph
        .out(device, EdgeKind::HasChassis)
        .filter(|e| e.absent_since.is_none())
        .map(|e| e.to)
        .collect();
    let mut containment: Vec<EdgeId> = Vec::new();
    if first.is_empty() {
        // A device placed with no box of its own (a bare device, not a drawn one): the first
        // unit gets one now, so each unit has its chassis.
        let record = prov::derived(&mut mint, manifest, capture, whole)?;
        let ulid = mint.next()?;
        let made = graph
            .insert_node(NodeKind::Chassis, ulid, record)
            .map_err(WeldError::Store)?;
        let record = prov::derived(&mut mint, manifest, capture, whole)?;
        let ulid = mint.next()?;
        containment.push(
            graph
                .insert_edge(EdgeKind::HasChassis, ulid, device, made, record)
                .map_err(WeldError::Store)?,
        );
        first.push(made);
    }
    if let [first] = first.as_slice() {
        let named = graph
            .node(*first)
            .and_then(|c| c.field(chassis_name))
            .is_some();
        let pair_name = graph
            .node(device)
            .and_then(|d| {
                fathom_ir::bag::typed::<fathom_ir::scalar::Identifier, _>(d, hostname).ok()
            })
            .cloned();
        if let (false, Some(name)) = (named, pair_name) {
            let record = prov::derived(&mut mint, manifest, capture, whole)?;
            graph
                .set_field(ElementId::Node(*first), chassis_name, name, record)
                .map_err(field_error)?;
        }
        for iface in first_units_own(graph, device) {
            if graph
                .out(iface, EdgeKind::OfUnit)
                .any(|e| e.absent_since.is_none())
            {
                continue;
            }
            let record = prov::derived(&mut mint, manifest, capture, whole)?;
            let ulid = mint.next()?;
            graph
                .insert_edge(EdgeKind::OfUnit, ulid, iface, *first, record)
                .map_err(WeldError::Store)?;
        }
    }

    // This unit's chassis, named by its own hostname.
    let record = prov::existence(&mut mint, manifest, capture, whole)?;
    let ulid = mint.next()?;
    let chassis = graph
        .insert_node(NodeKind::Chassis, ulid, record)
        .map_err(WeldError::Store)?;
    let record = prov::existence(&mut mint, manifest, capture, whole)?;
    let ulid = mint.next()?;
    containment.push(
        graph
            .insert_edge(EdgeKind::HasChassis, ulid, device, chassis, record)
            .map_err(WeldError::Store)?,
    );
    if let Some(a) = root.fields.iter().find(|a| a.key == hostname) {
        let value = plan::bound_any(ElementId::Node(chassis), a, &ids).map_err(field_error)?;
        let record = prov::field(&mut mint, manifest, capture, span_of(a.prov.span))?;
        graph
            .set_field_boxed(ElementId::Node(chassis), chassis_name, value, record)
            .map_err(field_error)?;
    }

    // The unit's own nodes, written as `apply` writes any.
    let mut nodes = ids;
    for (i, node) in fragment.nodes.iter().enumerate().skip(1) {
        if !in_own(i) {
            continue;
        }
        let span = node.fields.first().map_or(whole, |a| span_of(a.prov.span));
        let record = prov::existence(&mut mint, manifest, capture, span)?;
        let ulid = mint.next()?;
        let id = graph
            .insert_node(node.kind, ulid, record)
            .map_err(WeldError::Store)?;
        put(&mut nodes, i, id);
        put(&mut bound, i, Some(id));
        let up = at(&owner_of, i, usize::MAX);
        let owner = at(&nodes, up, device);
        let owner_kind = kind_of(up).unwrap_or(root.kind);
        let kind = containment_edge(owner_kind, node.kind).ok_or(WeldError::NoContainmentEdge {
            owner: owner_kind,
            child: node.kind,
        })?;
        let record = prov::existence(&mut mint, manifest, capture, span)?;
        let ulid = mint.next()?;
        containment.push(
            graph
                .insert_edge(kind, ulid, owner, id, record)
                .map_err(WeldError::Store)?,
        );
        if at(&own, i, false) {
            let record = prov::existence(&mut mint, manifest, capture, span)?;
            let ulid = mint.next()?;
            graph
                .insert_edge(EdgeKind::OfUnit, ulid, id, chassis, record)
                .map_err(WeldError::Store)?;
        }
    }
    for (i, node) in fragment.nodes.iter().enumerate().skip(1) {
        if !in_own(i) {
            continue;
        }
        let id = at(&nodes, i, device);
        for a in &node.fields {
            let record = prov::field(&mut mint, manifest, capture, span_of(a.prov.span))?;
            plan::write_field(graph, ElementId::Node(id), a, record, &nodes)
                .map_err(field_error)?;
        }
    }

    // Edges from the unit's own nodes, to the pair's or to its own; nothing else is written.
    let mut edges: Vec<EdgeId> = Vec::new();
    for e in &fragment.edges {
        let (f, t) = (e.from.0 as usize, e.to.0 as usize);
        if !in_own(f) {
            continue;
        }
        let (Some(Some(from)), Some(Some(to))) = (bound.get(f), bound.get(t)) else {
            continue;
        };
        // An edge the pair's own end already holds as many of as it may (a VLAN routes through
        // one L3 interface, and the pair's floating self IP is it) is not written: the pair's
        // reading stands.
        let full = |held: usize, max: Option<u32>| max.is_some_and(|m| held >= m as usize);
        let out = graph
            .out(*from, e.kind)
            .filter(|x| x.absent_since.is_none())
            .count();
        let inn = graph
            .inn(*to, e.kind)
            .filter(|x| x.absent_since.is_none())
            .count();
        if full(out, e.kind.out_bound_l0().max) || full(inn, e.kind.in_bound_l0().max) {
            continue;
        }
        let record = prov::existence(&mut mint, manifest, capture, span_of(e.prov.span))?;
        let ulid = mint.next()?;
        let id = graph
            .insert_edge(e.kind, ulid, *from, *to, record)
            .map_err(WeldError::Store)?;
        edges.push(id);
        for a in &e.fields {
            let record = prov::field(&mut mint, manifest, capture, span_of(a.prov.span))?;
            plan::write_field(graph, ElementId::Edge(id), a, record, &nodes)
                .map_err(field_error)?;
        }
    }
    let mut unresolved: Vec<Unresolved> = Vec::new();
    for p in &fragment.pending {
        let f = p.from.0 as usize;
        if !in_own(f) {
            continue;
        }
        unresolved.push(Unresolved {
            from: at(&nodes, f, device),
            kind: p.kind,
            target: p.target.clone(),
            line: p.prov.line,
            span: span_of(p.prov.span),
        });
    }

    let capture_node = Some(attach_capture(
        graph,
        &mut mint,
        manifest,
        capture,
        device,
        ingest.capture.text(),
    )?);
    let batch = graph.end_batch().map_err(WeldError::Store)?;

    let rows = rows
        .into_iter()
        .filter_map(|(i, outcome)| Some((i, outcome, fragment.nodes.get(i)?)))
        .map(|(i, outcome, node)| {
            let name = naming_key(node.kind, node)
                .and_then(|key| {
                    let a = node.fields.iter().find(|a| a.key == key)?;
                    let v = plan::bound_any(ElementId::Node(device), a, &nodes).ok()?;
                    canon_of(key, v.as_ref())
                })
                .map(|j| words(&j))
                .unwrap_or_default();
            JoinRow {
                outcome,
                kind: node.kind,
                name,
                node: if outcome == JoinOutcome::OnlyHere {
                    None
                } else {
                    at(&bound, i, None)
                },
            }
        })
        .collect();

    Ok((
        WeldOutput {
            batch,
            capture,
            capture_node,
            device,
            nodes,
            edges,
            containment,
            unresolved,
            minted: mint.issued(),
        },
        UnitJoin { chassis, rows },
    ))
}

/// The pair's interfaces that are the first unit's own: one of their units holds an address
/// and none floats in a group.
fn first_units_own(graph: &Graph, device: NodeId) -> Vec<NodeId> {
    graph
        .out(device, EdgeKind::HasInterface)
        .filter(|e| e.absent_since.is_none())
        .map(|e| e.to)
        .filter(|iface| {
            let units: Vec<NodeId> = graph
                .out(*iface, EdgeKind::HasUnit)
                .filter(|e| e.absent_since.is_none())
                .map(|e| e.to)
                .collect();
            let addressed = units.iter().any(|u| {
                graph
                    .out(*u, EdgeKind::HasAddress)
                    .any(|e| e.absent_since.is_none())
            });
            let floating = units.iter().any(|u| {
                graph
                    .out(*u, EdgeKind::FloatsIn)
                    .any(|e| e.absent_since.is_none())
            });
            addressed && !floating
        })
        .collect()
}

/// Reads one slot of a per-node table; a fragment's own indexes always land, so a miss (a
/// malformed fragment) reads as `or`, never a panic.
fn at<T: Copy>(v: &[T], i: usize, or: T) -> T {
    v.get(i).copied().unwrap_or(or)
}

/// Writes one slot of a per-node table; a miss writes nothing.
fn put<T>(v: &mut [T], i: usize, x: T) {
    if let Some(slot) = v.get_mut(i) {
        *slot = x;
    }
}
