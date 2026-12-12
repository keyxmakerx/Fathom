//! Guards: the rules that refuse a write, in one place, for the server and the browser alike.
//!
//! A guard looks at one thing a new change does (a field it sets, or an edge it adds) and says
//! no in plain words. It is not a finding: a finding is a declarative rule over a design that
//! already exists; a guard stops a value from being written at all. M9 of the code-structure
//! review put new rules of this kind in the Rust engine, reached through WASM, and said a rule
//! exists once. `fathom-server` runs [`guard_change`] where a change is applied (before it is
//! stored, for a person's and for an AI proposal's); `fathom-wasm` runs the same function for
//! `OP_GUARD_CHECK`, so the editor can warn before sending. The first rules to move here are
//! `docker.ts`'s naming rules and `networks.ts`'s; they stay in TypeScript until they do.
//!
//! **Adding a guard is one row and one function.** Put a row in [`FIELD_GUARDS`] (keyed by node
//! kind and field key), [`EDGE_GUARDS`] (keyed by edge kind) or [`NODE_GUARDS`] (keyed by node
//! kind) and write the function it names. [`guard_change`] reads the tables; nothing else
//! changes.
//!
//! **A node guard judges a node as the design will hold it.** Some rules are not about one
//! field or one edge but about the design after the change: a hostname needs something that
//! answers it or routes it (an edge), and a Site holds one hostname of a name (its siblings). A
//! [`NodeGuard`] is given the design *after* the change, with the node, and says what it
//! watches ([`Watch`]): a node is judged only when the change or save creates it, revives it,
//! sets a watched field of it, or adds a watched edge of it, so an old node that breaks a rule
//! is still loaded, replayed and saved, and still passes a change to something else of it.
//! [`guard_change`] makes the after-state itself, by applying the change to a copy of `before`,
//! and only when the change reaches a watched thing, so a caller gives the same two arguments
//! as before. A change that does not apply earns no node refusal here: its own refusal says why.
//!
//! **Taking something away is not touching what stood on it.** A tombstoned edge touches its
//! owner only when the other end is left standing: that is a person unlinking, and it must
//! still leave a hostname anchored. When the other end goes too, in the same change or before
//! (a removed container or device: the editor's cascade takes the edges with it and leaves
//! the hostnames), the hostname is not judged, so removing a thing is never blocked by the
//! names that pointed at it.
//!
//! **A value that cannot be stored is refused here too.** A field with a guard row whose new
//! value does not decode to the field's type (a hostname with an accent in it, a label of 64
//! characters) is refused with `value-not-valid` and the reason in plain words, so the editor
//! can say so before it sends. A field with no guard row is left to the change's own refusal.
//! A whole saved design cannot hold such a value: it is read through the same decode, and a
//! payload that does not decode is refused as invalid before [`guard_save`] sees it.
//!
//! **Old data keeps working.** A guard sees only what the change in hand writes: a field value
//! it sets, an edge it adds. It never reads a value the design already holds, so a design saved
//! before a guard existed (a WifiNetwork whose ssid is 40 octets) still loads, replays and
//! saves, and a change to some other field of that node passes. Stored changes are replayed
//! through `apply_change_in_place` without this module, as `refuse_retired_kinds` is. The price:
//! setting a bad old value again, even to the same text, is refused.
//!
//! Every guard answers every time: [`guard_change`] returns all the refusals of a change, not the
//! first, so a person fixes them in one go.
//!
//! **A whole saved design is held to the same rows.** A save of the whole design (the version
//! route, which the floor plan and the live fallback use) carries no change, so
//! [`guard_save`] compares it with the version it replaces and runs each row on what is new or
//! different: a guarded field whose value is not the one already stored, a guarded edge that
//! was not there. An unchanged old value passes, as it does for a change.

use std::any::Any;
use std::collections::BTreeSet;

use fathom_canon::Json;
use fathom_graph::{Actor, EdgeId, ElementId, Graph, Node, NodeId, Op, StoredPresence};
use fathom_ingest::redact::is_unsafe_char;
use fathom_ir::bag::FieldKey;
use fathom_ir::canon::CanonError;
use fathom_ir::generated::accessors::{slot_from_canon, slot_to_canon};
use fathom_ir::generated::ir_types::{
    DnsServerField, DnsServerSoftware, DnsZoneField, EdgeKind, ForwardsField, HostnameField,
    NodeKind, WifiNetworkField,
};
use fathom_ir::scalar::{Fqdn, IpAddr, Scalar, ScalarParseErrorKind, Text};

use crate::change::{apply_change_in_place, Change};

/// One refusal: which guard, on what, and what to tell the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// Stable, kebab-case, named for the rule (`ssid-too-long`).
    pub code: &'static str,
    /// The node or edge the change writes.
    pub element: ElementId,
    /// The field the value was set on; empty for a guard on an edge as a whole.
    pub field: &'static str,
    /// Plain English, as `docker.ts` words a refusal.
    pub words: String,
}

/// A field value a change sets: what a field guard is given.
pub struct FieldWrite<'a> {
    pub element: ElementId,
    pub field: &'static str,
    /// The value, decoded to the field's declared type.
    pub value: &'a dyn Any,
}

impl FieldWrite<'_> {
    fn refuse(&self, code: &'static str, words: impl Into<String>) -> Option<Refusal> {
        Some(Refusal {
            code,
            element: self.element,
            field: self.field,
            words: words.into(),
        })
    }

    /// The value as text, when its type is text-shaped.
    fn text(&self) -> Option<&str> {
        self.value
            .downcast_ref::<Text>()
            .map(|t| t.0.as_str())
            .or_else(|| self.value.downcast_ref::<Fqdn>().map(|f| f.0.as_str()))
    }
}

/// An edge a change adds: what an edge guard is given.
pub struct EdgeAdd {
    pub edge: EdgeId,
    pub from: NodeId,
    pub to: NodeId,
}

impl EdgeAdd {
    fn refuse(&self, code: &'static str, words: impl Into<String>) -> Option<Refusal> {
        Some(Refusal {
            code,
            element: ElementId::Edge(self.edge),
            field: "",
            words: words.into(),
        })
    }
}

type FieldGuardFn = fn(&FieldWrite) -> Option<Refusal>;
type EdgeGuardFn = fn(&Graph, &EdgeAdd) -> Option<Refusal>;
type NodeGuardFn = fn(&Graph, &Node) -> Option<Refusal>;
type UnreadableFn = fn(&Json) -> Option<String>;

/// A guard on one field of one kind of node.
pub struct FieldGuard {
    pub kind: NodeKind,
    pub key: FieldKey,
    pub name: &'static str,
    pub guard: FieldGuardFn,
    /// Why a value that does not decode cannot be stored, when this field can say more than
    /// "wrong form". `None` falls back to the general words.
    pub unreadable: UnreadableFn,
}

/// A guard on every new edge of one kind. It is given the design as it was before the change.
pub struct EdgeGuard {
    pub kind: EdgeKind,
    pub guard: EdgeGuardFn,
}

/// What makes a node guard look at a node. See the module doc.
#[derive(Debug, Clone, Copy)]
pub enum Watch {
    /// The node is added, or comes back from absent.
    Born,
    /// A change sets (or clears) this field of the node; a save holds a different value.
    Field(FieldKey),
    /// An edge of this kind leaves the node and is added or comes back; or one is dropped while
    /// the node it pointed at is left standing.
    OwnEdge(EdgeKind),
    /// An edge of this kind arrives at the node, added or come back.
    EdgeIn(EdgeKind),
}

/// A guard on a node of one kind, given the design after the change. It runs on a node a
/// [`Watch`] of its row names, and on no other.
pub struct NodeGuard {
    pub kind: NodeKind,
    pub watches: &'static [Watch],
    pub guard: NodeGuardFn,
}

/// The field guards. One row each.
pub static FIELD_GUARDS: &[FieldGuard] = &[
    FieldGuard {
        kind: NodeKind::WifiNetwork,
        key: WifiNetworkField::Ssid.key(),
        name: WifiNetworkField::Ssid.name(),
        guard: ssid_fits,
        unreadable: no_more_to_say,
    },
    FieldGuard {
        kind: NodeKind::Hostname,
        key: HostnameField::Name.key(),
        name: HostnameField::Name.name(),
        guard: hostname_has_a_domain,
        unreadable: why_not_a_hostname,
    },
    FieldGuard {
        kind: NodeKind::DnsZone,
        key: DnsZoneField::Name.key(),
        name: DnsZoneField::Name.name(),
        guard: nothing_more_than_the_type,
        unreadable: why_not_a_zone_name,
    },
    FieldGuard {
        kind: NodeKind::DnsServer,
        key: DnsServerField::Forwarders.key(),
        name: DnsServerField::Forwarders.name(),
        guard: nothing_more_than_the_type,
        unreadable: why_not_a_forwarder,
    },
];

/// A guard on one field of one kind of edge. Only a change that sets the field is judged (a
/// whole saved design cannot hold a value that does not decode: see the module doc).
pub struct EdgeFieldGuard {
    pub kind: EdgeKind,
    pub key: FieldKey,
    pub name: &'static str,
    pub guard: FieldGuardFn,
    pub unreadable: UnreadableFn,
}

/// The edge field guards. One row each.
pub static EDGE_FIELD_GUARDS: &[EdgeFieldGuard] = &[EdgeFieldGuard {
    kind: EdgeKind::Forwards,
    key: ForwardsField::Domain.key(),
    name: ForwardsField::Domain.name(),
    guard: nothing_more_than_the_type,
    unreadable: why_not_a_domain,
}];

/// The edge guards. One row each.
pub static EDGE_GUARDS: &[EdgeGuard] = &[EdgeGuard {
    kind: EdgeKind::Forwards,
    guard: server_does_not_forward_to_itself,
}];

/// The node guards. One row each.
pub static NODE_GUARDS: &[NodeGuard] = &[
    NodeGuard {
        kind: NodeKind::Hostname,
        watches: &[
            Watch::Born,
            Watch::OwnEdge(EdgeKind::ServedBy),
            Watch::OwnEdge(EdgeKind::RoutedVia),
        ],
        guard: hostname_has_an_anchor,
    },
    NodeGuard {
        kind: NodeKind::Hostname,
        watches: &[
            Watch::Born,
            Watch::Field(HostnameField::Name.key()),
            Watch::EdgeIn(EdgeKind::HasHostname),
        ],
        guard: hostname_is_alone_in_its_site,
    },
    NodeGuard {
        kind: NodeKind::DnsServer,
        watches: &[
            Watch::Born,
            Watch::Field(DnsServerField::Software.key()),
            Watch::EdgeIn(EdgeKind::HasDnsServer),
        ],
        guard: dns_server_is_alone_of_its_software,
    },
    NodeGuard {
        kind: NodeKind::DnsServer,
        watches: &[
            Watch::OwnEdge(EdgeKind::Forwards),
            Watch::OwnEdge(EdgeKind::Serves),
        ],
        guard: dns_server_links_are_not_repeated,
    },
    NodeGuard {
        kind: NodeKind::DnsZone,
        watches: &[
            Watch::Born,
            Watch::Field(DnsZoneField::Name.key()),
            Watch::EdgeIn(EdgeKind::HasDnsZone),
        ],
        guard: dns_zone_is_alone_in_its_site,
    },
];

/// Every refusal `change` earns against `before`, the design it is about to be applied to.
/// Empty means no guard objects. Only what the change writes is looked at; the node guards
/// look at the nodes it creates or touches, as the design will hold them.
pub fn guard_change(before: &Graph, change: &Change) -> Vec<Refusal> {
    let mut refusals = field_and_edge_refusals(before, change);
    refusals.extend(node_refusals_after(before, change));
    refusals
}

fn field_and_edge_refusals(before: &Graph, change: &Change) -> Vec<Refusal> {
    let mut refusals = Vec::new();
    // One value per `set_field` op whose presence is `set`, in op order (the change format).
    let mut values = change.values.iter();
    for op in &change.batch.ops {
        match op {
            Op::AddEdge { edge, from, to, .. } => {
                let add = EdgeAdd {
                    edge: *edge,
                    from: *from,
                    to: *to,
                };
                for row in EDGE_GUARDS.iter().filter(|r| r.kind == edge.kind) {
                    refusals.extend((row.guard)(before, &add));
                }
            }
            Op::SetField {
                element,
                key,
                presence: StoredPresence::Set,
                ..
            } => {
                let Some(json) = values.next() else { break };
                // A node's field, or an edge's: the same decode, from two tables.
                let rows: Vec<(&'static str, FieldGuardFn, UnreadableFn)> = match element {
                    ElementId::Node(node) => FIELD_GUARDS
                        .iter()
                        .filter(|r| r.kind == node.kind && r.key == *key)
                        .map(|r| (r.name, r.guard, r.unreadable))
                        .collect(),
                    ElementId::Edge(edge) => EDGE_FIELD_GUARDS
                        .iter()
                        .filter(|r| r.kind == edge.kind && r.key == *key)
                        .map(|r| (r.name, r.guard, r.unreadable))
                        .collect(),
                };
                let Some(&(first_name, _, first_unreadable)) = rows.first() else {
                    continue;
                };
                let value = match slot_from_canon(*key, json) {
                    Ok(value) => value,
                    Err(why) => {
                        // Not a value of the field's type: say so, once, whichever rows name it.
                        refusals.push(Refusal {
                            code: "value-not-valid",
                            element: *element,
                            field: first_name,
                            words: not_valid_words(first_name, first_unreadable, json, &why),
                        });
                        continue;
                    }
                };
                for (name, guard, _) in rows {
                    let write = FieldWrite {
                        element: *element,
                        field: name,
                        value: value.as_ref(),
                    };
                    refusals.extend(guard(&write));
                }
            }
            // A revive brings back what the design held while absent: held to the rows as if
            // it were new, since a tombstoned item was never this design's live value.
            Op::Revive { element, .. } => match element {
                ElementId::Node(id) => {
                    if let Some(node) = before.node(*id) {
                        refusals.extend(node_refusals(node));
                    }
                }
                ElementId::Edge(id) => {
                    if let Some(edge) = before.edge(*id) {
                        refusals.extend(edge_refusals(before, edge));
                    }
                }
            },
            _ => {}
        }
    }
    refusals
}

/// Every field row's refusals of `node`'s current values.
fn node_refusals(node: &fathom_graph::Node) -> Vec<Refusal> {
    let mut refusals = Vec::new();
    for row in FIELD_GUARDS.iter().filter(|r| r.kind == node.id.kind) {
        if let Some(value) = fathom_ir::bag::FieldBag::field(node, row.key) {
            refusals.extend(field_refusal(row, node.id, value));
        }
    }
    refusals
}

fn field_refusal(row: &FieldGuard, node: NodeId, value: &dyn Any) -> Option<Refusal> {
    (row.guard)(&FieldWrite {
        element: ElementId::Node(node),
        field: row.name,
        value,
    })
}

/// Every edge row's refusals of `edge` as it stands.
fn edge_refusals(before: &Graph, edge: &fathom_graph::Edge) -> Vec<Refusal> {
    let add = EdgeAdd {
        edge: edge.id,
        from: edge.from,
        to: edge.to,
    };
    EDGE_GUARDS
        .iter()
        .filter(|r| r.kind == edge.id.kind)
        .filter_map(|r| (r.guard)(before, &add))
        .collect()
}

// ---------------------------------------------------------------------------
// The node guards: what a change or a save does, and the design it leaves

/// What a change or a save writes, as far as a [`Watch`] can see it.
#[derive(Default)]
struct Delta {
    /// Nodes added, or come back from absent.
    born: BTreeSet<NodeId>,
    /// Fields set or cleared on a node (a save: whose value differs from the one before).
    fields: BTreeSet<(NodeId, FieldKey)>,
    /// Edges added or come back: kind, from, to.
    added: Vec<(EdgeKind, NodeId, NodeId)>,
    /// Edges tombstoned: kind, from, to.
    dropped: Vec<(EdgeKind, NodeId, NodeId)>,
}

fn is_live(node: &Node) -> bool {
    node.absent_since.is_none()
}

/// The delta of `change`, which is about to be applied to `before`.
fn delta_of_change(before: &Graph, change: &Change) -> Delta {
    let mut d = Delta::default();
    for op in &change.batch.ops {
        match op {
            Op::AddNode { node, .. } => {
                d.born.insert(*node);
            }
            Op::Revive {
                element: ElementId::Node(node),
                ..
            } => {
                d.born.insert(*node);
            }
            Op::SetField {
                element: ElementId::Node(node),
                key,
                ..
            } => {
                d.fields.insert((*node, *key));
            }
            Op::AddEdge { edge, from, to, .. } => d.added.push((edge.kind, *from, *to)),
            Op::Revive {
                element: ElementId::Edge(id),
                ..
            } => {
                if let Some(e) = before.edge(*id) {
                    d.added.push((id.kind, e.from, e.to));
                }
            }
            Op::Tombstone {
                element: ElementId::Edge(id),
                ..
            } => {
                if let Some(e) = before.edge(*id).filter(|e| e.absent_since.is_none()) {
                    d.dropped.push((id.kind, e.from, e.to));
                }
            }
            _ => {}
        }
    }
    d
}

/// The delta of a whole save `after` against the version `before` it replaces. Only what a
/// row of [`NODE_GUARDS`] watches is read.
fn delta_of_save(before: &Graph, after: &Graph) -> Delta {
    let mut d = Delta::default();
    for row in NODE_GUARDS {
        for node in after.nodes_of_kind(row.kind).filter(|n| is_live(n)) {
            let prior = before.node(node.id).filter(|n| is_live(n));
            let Some(prior) = prior else {
                d.born.insert(node.id);
                continue;
            };
            for w in row.watches {
                let Watch::Field(key) = w else { continue };
                let now = fathom_ir::bag::FieldBag::field(node, *key)
                    .and_then(|v| slot_to_canon(*key, v).ok());
                let was = fathom_ir::bag::FieldBag::field(prior, *key)
                    .and_then(|v| slot_to_canon(*key, v).ok());
                if now != was {
                    d.fields.insert((node.id, *key));
                }
            }
        }
        for w in row.watches {
            let (Watch::OwnEdge(kind) | Watch::EdgeIn(kind)) = w else {
                continue;
            };
            for edge in after.edges_of_kind(*kind) {
                let unchanged = edge.absent_since.is_some()
                    || before.edge(edge.id).is_some_and(|e| {
                        e.absent_since.is_none() && e.from == edge.from && e.to == edge.to
                    });
                if !unchanged {
                    d.added.push((*kind, edge.from, edge.to));
                }
            }
            for edge in before
                .edges_of_kind(*kind)
                .filter(|e| e.absent_since.is_none())
            {
                if after.edge(edge.id).is_none_or(|e| e.absent_since.is_some()) {
                    d.dropped.push((*kind, edge.from, edge.to));
                }
            }
        }
    }
    d
}

/// The nodes of `row.kind` that `delta` touches in what the row watches. With `after`, only the
/// ones live in it, and a dropped edge counts only when the node it pointed at stands; without
/// it, every candidate (to ask whether the row could be reached at all).
fn touched(row: &NodeGuard, delta: &Delta, after: Option<&Graph>) -> BTreeSet<NodeId> {
    let mut out = BTreeSet::new();
    for w in row.watches {
        match w {
            Watch::Born => out.extend(delta.born.iter().filter(|n| n.kind == row.kind)),
            Watch::Field(key) => out.extend(
                delta
                    .fields
                    .iter()
                    .filter(|(n, k)| n.kind == row.kind && k == key)
                    .map(|(n, _)| n),
            ),
            Watch::OwnEdge(kind) => {
                out.extend(
                    delta
                        .added
                        .iter()
                        .filter(|(k, from, _)| k == kind && from.kind == row.kind)
                        .map(|(_, from, _)| from),
                );
                out.extend(
                    delta
                        .dropped
                        .iter()
                        .filter(|(k, from, to)| {
                            k == kind
                                && from.kind == row.kind
                                && after.is_none_or(|g| g.node(*to).is_some_and(is_live))
                        })
                        .map(|(_, from, _)| from),
                );
            }
            Watch::EdgeIn(kind) => out.extend(
                delta
                    .added
                    .iter()
                    .filter(|(k, _, to)| k == kind && to.kind == row.kind)
                    .map(|(_, _, to)| to),
            ),
        }
    }
    if let Some(g) = after {
        out.retain(|id| g.node(*id).is_some_and(is_live));
    }
    out
}

/// Every node row's refusals, on the nodes `delta` touches, in `after`.
fn node_guard_refusals(after: &Graph, delta: &Delta) -> Vec<Refusal> {
    let mut refusals = Vec::new();
    for row in NODE_GUARDS {
        for id in touched(row, delta, Some(after)) {
            if let Some(node) = after.node(id) {
                refusals.extend((row.guard)(after, node));
            }
        }
    }
    refusals
}

/// The author a change names for itself: the one every provenance record, removal and revival
/// in it must carry for it to apply. A change that names none is empty, and cannot apply.
fn author_of(change: &Change) -> Option<Actor> {
    change
        .provenance
        .first()
        .map(|r| r.asserted_by)
        .or_else(|| {
            change.batch.ops.iter().find_map(|op| match op {
                Op::Tombstone { by, .. } | Op::Revive { by, .. } => Some(*by),
                _ => None,
            })
        })
}

/// The node guards' refusals of `change`: the design after it is made here, when it reaches
/// anything a node row watches; nothing is stored or kept. A change that does not apply is
/// refused by its own error where it is applied, not here.
fn node_refusals_after(before: &Graph, change: &Change) -> Vec<Refusal> {
    let delta = delta_of_change(before, change);
    if NODE_GUARDS
        .iter()
        .all(|row| touched(row, &delta, None).is_empty())
    {
        return Vec::new();
    }
    let Some(author) = author_of(change) else {
        return Vec::new();
    };
    let mut after = before.clone();
    if apply_change_in_place(&mut after, change, author).is_err() {
        return Vec::new();
    }
    node_guard_refusals(&after, &delta)
}

/// Does `after` hold anything a guard looks at? When not, a save need not read the version it
/// replaces to run [`guard_save`]: it would find nothing.
pub fn guards_apply_to(after: &Graph) -> bool {
    FIELD_GUARDS
        .iter()
        .any(|r| after.nodes_of_kind(r.kind).next().is_some())
        || NODE_GUARDS
            .iter()
            .any(|r| after.nodes_of_kind(r.kind).next().is_some())
        || EDGE_GUARDS
            .iter()
            .any(|r| after.edges_of_kind(r.kind).next().is_some())
}

/// Every refusal a whole saved design `after` earns against `before`, the version it replaces
/// (an empty graph for a first version or a new design). A node's guarded value is judged when
/// it is new or differs from the one `before` holds, live or tombstoned; every guarded value of a
/// node that is live in `after` but was absent or missing in `before` (a revive) is judged. An
/// edge is judged when it is new, comes back from absent, or its ends differ from `before`'s.
/// A node guard judges the nodes `after` creates, revives or changes in what its row watches.
/// A value `before` already holds live is never looked at, so an old design saved again with
/// no edit to that value passes.
pub fn guard_save(before: &Graph, after: &Graph) -> Vec<Refusal> {
    let mut refusals = Vec::new();
    for row in FIELD_GUARDS {
        for node in after.nodes_of_kind(row.kind) {
            let Some(value) = fathom_ir::bag::FieldBag::field(node, row.key) else {
                continue;
            };
            let prior = before.node(node.id);
            let revived =
                node.absent_since.is_none() && prior.is_none_or(|n| n.absent_since.is_some());
            let was = prior.and_then(|n| fathom_ir::bag::FieldBag::field(n, row.key));
            if !revived {
                if let Some(was) = was {
                    // Same canonical value: stored before, not this save's to answer for.
                    if let (Ok(a), Ok(b)) =
                        (slot_to_canon(row.key, value), slot_to_canon(row.key, was))
                    {
                        if a == b {
                            continue;
                        }
                    }
                }
            }
            refusals.extend(field_refusal(row, node.id, value));
        }
    }
    for row in EDGE_GUARDS {
        for edge in after.edges_of_kind(row.kind) {
            let unchanged = before.edge(edge.id).is_some_and(|e| {
                e.from == edge.from
                    && e.to == edge.to
                    && (e.absent_since.is_none() || edge.absent_since.is_some())
            });
            if unchanged {
                continue;
            }
            let add = EdgeAdd {
                edge: edge.id,
                from: edge.from,
                to: edge.to,
            };
            refusals.extend((row.guard)(before, &add));
        }
    }
    refusals.extend(node_guard_refusals(after, &delta_of_save(before, after)));
    refusals
}

/// All the refusals as one sentence per line, for a place that carries only text.
pub fn refusal_words(refusals: &[Refusal]) -> String {
    refusals
        .iter()
        .map(|r| r.words.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------
// The guards

/// The longest Wi-Fi network name, in octets. IEEE 802.11-2016 section 9.4.2.2 gives the SSID
/// element 0 to 32 octets; Fuchsia's `fuchsia.wlan.ieee80211` `MAX_SSID_BYTE_LEN` and
/// Microsoft's `DOT11_SSID` both carry 32 (read 2026-12-11). A zero-length SSID is the
/// wildcard of a probe request, not a network a site offers, so the shortest kept is 1.
const SSID_MAX_OCTETS: usize = 32;

/// How many characters of a refused value a refusal may quote back.
const ECHO_CHARS: usize = 40;

/// `text` as a refusal may quote it: no control, invisible or direction-changing character
/// (`is_unsafe_char`, so a refused value cannot reverse the words around it), cut to
/// [`ECHO_CHARS`] characters. A value the person typed is not echoed in full.
fn quoted(text: &str) -> String {
    let mut shown: String = text
        .chars()
        .filter(|c| !is_unsafe_char(*c))
        .take(ECHO_CHARS + 1)
        .collect();
    if shown.chars().count() > ECHO_CHARS {
        shown = shown.chars().take(ECHO_CHARS).collect();
        shown.push('…');
    }
    shown
}

/// `WifiNetwork.ssid`: not blank, no control, invisible or direction-changing character, at most
/// 32 octets of UTF-8 (octets, not characters). The characters are the list every name in the
/// product is held to (`fathom_ingest::redact::is_unsafe_char`).
fn ssid_fits(w: &FieldWrite) -> Option<Refusal> {
    let ssid = w.text()?;
    if ssid.trim().is_empty() {
        return w.refuse(
            "ssid-blank",
            "A Wi-Fi network needs a name: the SSID must not be blank.",
        );
    }
    if ssid.chars().any(is_unsafe_char) {
        return w.refuse(
            "ssid-unsafe-characters",
            "A Wi-Fi network name (SSID) cannot hold a control character, a line break, or an \
             invisible or direction-changing character, which could make it show as something \
             else. Write it with ordinary letters, digits and symbols.",
        );
    }
    let octets = ssid.len();
    if octets > SSID_MAX_OCTETS {
        return w.refuse(
            "ssid-too-long",
            format!(
                "A Wi-Fi network name (SSID) can be at most {SSID_MAX_OCTETS} octets, and this one \
                 is {octets}. An accented or non-Latin letter takes two to four octets."
            ),
        );
    }
    None
}

/// `Hostname.name`: the `Fqdn` scalar already refuses what is not a name (non-ASCII, empty or
/// long labels, hyphens at an end, 253 octets over all) but accepts a single label, and a
/// single label such as `localhost` is not fully qualified: it names this machine to itself
/// or leans on a search domain, and means nothing to anything else on the network.
fn hostname_has_a_domain(w: &FieldWrite) -> Option<Refusal> {
    let name = w.text()?;
    if name.contains('.') {
        return None;
    }
    w.refuse(
        "hostname-one-label",
        format!(
            "A hostname needs its domain as well: \"{}\" is a single label. \
             Write it in full, like nas.home.arpa or app.example.org.",
            quoted(name)
        ),
    )
}

/// The hostname's text, when `node` holds a name.
fn name_of(node: &Node) -> Option<&str> {
    fathom_ir::bag::FieldBag::field(node, HostnameField::Name.key())
        .and_then(|v| v.downcast_ref::<Fqdn>())
        .map(|f| f.0.as_str())
}

/// `Hostname`, as the design will hold it: something answers the name or routes it, so it has a
/// place to be shown beside. An edge counts when it is live and the thing it points at is.
fn hostname_has_an_anchor(after: &Graph, node: &Node) -> Option<Refusal> {
    let anchored = [EdgeKind::ServedBy, EdgeKind::RoutedVia]
        .into_iter()
        .flat_map(|kind| after.out(node.id, kind))
        .any(|e| e.absent_since.is_none() && after.node(e.to).is_some_and(is_live));
    if anchored {
        return None;
    }
    Some(Refusal {
        code: "hostname-no-anchor",
        element: ElementId::Node(node.id),
        field: "",
        words: "Say what answers this name or which proxy routes it, so it can be shown beside \
                that."
            .to_owned(),
    })
}

/// `Hostname`, as the design will hold it: no other live hostname on its Site has the same name
/// (the schema's identity, `[owner(Site), name]`), compared as DNS does, ignoring capitals.
fn hostname_is_alone_in_its_site(after: &Graph, node: &Node) -> Option<Refusal> {
    let name = name_of(node)?;
    for owns in after
        .inn(node.id, EdgeKind::HasHostname)
        .filter(|e| e.absent_since.is_none())
    {
        let Some(site) = after.node(owns.from).filter(|s| is_live(s)) else {
            continue;
        };
        let twin = after
            .out(site.id, EdgeKind::HasHostname)
            .filter(|e| e.absent_since.is_none())
            .filter_map(|e| after.node(e.to))
            .filter(|other| other.id != node.id && is_live(other))
            .any(|other| name_of(other).is_some_and(|n| n.eq_ignore_ascii_case(name)));
        if twin {
            return Some(Refusal {
                code: "hostname-duplicate",
                element: ElementId::Node(node.id),
                field: HostnameField::Name.name(),
                words: format!(
                    "This design already has a hostname \"{}\". Names are the same whatever \
                     their capitals. Edit that one instead.",
                    quoted(name)
                ),
            });
        }
    }
    None
}

/// What to tell a person about a value the field cannot hold.
fn not_valid_words(name: &str, unreadable: UnreadableFn, json: &Json, why: &CanonError) -> String {
    if let Some(words) = unreadable(json) {
        return words;
    }
    let reason = match why {
        CanonError::Shape { expected } => format!("it must be {expected}"),
        CanonError::UnknownVariant { token } => {
            format!("\"{}\" is not one of the choices", quoted(token))
        }
        _ => "it is not written in the form this field stores".to_owned(),
    };
    format!("That value cannot be stored in \"{name}\": {reason}.")
}

fn no_more_to_say(_: &Json) -> Option<String> {
    None
}

/// `Hostname.name`, said as the `Fqdn` scalar's own parse refuses it (`fathom_ir::scalar`),
/// so the rule is read from there and not written again. The scalar's canonical form is
/// lowercase with no dot at the end. The refused text is not quoted back: it can be any length
/// and hold anything, and the person can see what they typed. Only the scalar's own spelling of
/// a name it accepts is shown, and cut short.
fn why_not_a_hostname(json: &Json) -> Option<String> {
    why_not_a_name(json, "a hostname")
}

/// `DnsZone.name`: the same scalar, the same words, for a zone.
fn why_not_a_zone_name(json: &Json) -> Option<String> {
    why_not_a_name(json, "a zone name")
}

/// `Forwards.domain`: the same scalar, the same words, for the domain of a forward.
fn why_not_a_domain(json: &Json) -> Option<String> {
    why_not_a_name(json, "a domain")
}

/// Why `json` is not an `Fqdn` the way the field stores one, in words for what it is `used_as`.
fn why_not_a_name(json: &Json, used_as: &str) -> Option<String> {
    let Json::Str(text) = json else { return None };
    let reason = match Fqdn::parse(text) {
        Ok(parsed) => format!(
            "write it in lowercase with no dot at the end, as \"{}\"",
            quoted(&parsed.0)
        ),
        Err(e) => match e.kind {
            ScalarParseErrorKind::Charset { .. } => format!(
                "{used_as} can use only the letters a to z (no accents or other alphabets), \
                 the digits 0 to 9 and hyphens, with dots between its parts"
            ),
            ScalarParseErrorKind::Range {
                what: "label length",
            } => "each part between dots can be at most 63 characters".to_owned(),
            ScalarParseErrorKind::Range { .. } => {
                "the whole name can be at most 253 characters".to_owned()
            }
            ScalarParseErrorKind::Syntax { expected } if expected.contains("hyphen") => {
                "a part between dots cannot start or end with a hyphen".to_owned()
            }
            ScalarParseErrorKind::Syntax { .. } | ScalarParseErrorKind::HostBits => {
                "it needs at least one part, and no empty part between dots".to_owned()
            }
        },
    };
    Some(format!("That cannot be used as {used_as}: {reason}."))
}

/// `DnsServer.forwarders`, said as the `IpAddr` scalar's own parse refuses it: the list is read
/// one address at a time and the first that does not read is named. As for a name, the refused
/// text is not quoted back; the scalar's own spelling of an address it accepts is.
fn why_not_a_forwarder(json: &Json) -> Option<String> {
    let Json::Arr(items) = json else { return None };
    for item in items {
        let Json::Str(text) = item else {
            return Some("A forwarder must be written as an address, like 1.1.1.1.".to_owned());
        };
        match IpAddr::parse(text) {
            Err(_) => {
                return Some(
                    "A forwarder must be an IPv4 or IPv6 address, like 1.1.1.1 or \
                     2606:4700:4700::1111. A name, a port or a prefix length is not one."
                        .to_owned(),
                )
            }
            Ok(parsed) if parsed.canonical() != *text => {
                return Some(format!(
                    "Write the forwarder as \"{}\", with no leading zeros and IPv6 in its short \
                     lowercase form.",
                    quoted(&parsed.canonical())
                ))
            }
            Ok(_) => {}
        }
    }
    None
}

/// A field whose only rule is the type it decodes to: the row is there so that a value which
/// does not decode is refused here, in words, before it is sent (the module doc).
fn nothing_more_than_the_type(_: &FieldWrite) -> Option<Refusal> {
    None
}

/// How a DNS server's software is named in a refusal. A token this build does not know is
/// quoted, filtered and cut like any other text.
fn software_words(software: &DnsServerSoftware) -> String {
    match software {
        DnsServerSoftware::Unbound => "Unbound".to_owned(),
        DnsServerSoftware::Dnsmasq => "dnsmasq".to_owned(),
        DnsServerSoftware::Bind => "BIND".to_owned(),
        DnsServerSoftware::Pihole => "Pi-hole".to_owned(),
        DnsServerSoftware::AdguardHome => "AdGuard Home".to_owned(),
        DnsServerSoftware::Coredns => "CoreDNS".to_owned(),
        DnsServerSoftware::Powerdns => "PowerDNS".to_owned(),
        DnsServerSoftware::Technitium => "Technitium".to_owned(),
        DnsServerSoftware::Windows => "Windows DNS".to_owned(),
        DnsServerSoftware::Other => "another DNS server".to_owned(),
        DnsServerSoftware::Unknown(token) => quoted(token),
    }
}

fn software_of(node: &Node) -> Option<&DnsServerSoftware> {
    fathom_ir::bag::FieldBag::field(node, DnsServerField::Software.key())
        .and_then(|v| v.downcast_ref::<DnsServerSoftware>())
}

/// `DnsServer`, as the design will hold it: its identity is the owner and the software
/// (`[owner(DnsHost), software]`), so no other live server of the same software has the same
/// device or container. A box runs one Unbound; the same Unbound read twice is one server.
fn dns_server_is_alone_of_its_software(after: &Graph, node: &Node) -> Option<Refusal> {
    let software = software_of(node)?;
    for owns in after
        .inn(node.id, EdgeKind::HasDnsServer)
        .filter(|e| e.absent_since.is_none())
    {
        let Some(owner) = after.node(owns.from).filter(|o| is_live(o)) else {
            continue;
        };
        let twin = after
            .out(owner.id, EdgeKind::HasDnsServer)
            .filter(|e| e.absent_since.is_none())
            .filter_map(|e| after.node(e.to))
            .filter(|other| other.id != node.id && is_live(other))
            .any(|other| software_of(other) == Some(software));
        if twin {
            let place = if owner.id.kind == NodeKind::Container {
                "container"
            } else {
                "device"
            };
            return Some(Refusal {
                code: "dns-server-duplicate",
                element: ElementId::Node(node.id),
                field: DnsServerField::Software.name(),
                words: format!(
                    "This {place} already runs {}. Edit that one instead; a second server of \
                     the same software on one {place} is not told apart from it.",
                    software_words(software)
                ),
            });
        }
    }
    None
}

/// `DnsServer`, as the design will hold it: it forwards to another server once for each domain
/// (or once for every name), and serves a zone once. A second of the same is the same fact
/// twice.
fn dns_server_links_are_not_repeated(after: &Graph, node: &Node) -> Option<Refusal> {
    let domain_of = |edge: &fathom_graph::Edge| -> Option<String> {
        fathom_ir::bag::FieldBag::field(edge, ForwardsField::Domain.key())
            .and_then(|v| v.downcast_ref::<Fqdn>())
            .map(|f| f.0.clone())
    };
    let live = |edge: &&fathom_graph::Edge| {
        edge.absent_since.is_none() && after.node(edge.to).is_some_and(is_live)
    };
    let forwards: Vec<&fathom_graph::Edge> = after
        .out(node.id, EdgeKind::Forwards)
        .filter(live)
        .collect();
    for (at, a) in forwards.iter().enumerate() {
        if forwards[..at]
            .iter()
            .any(|b| b.to == a.to && domain_of(b) == domain_of(a))
        {
            return Some(Refusal {
                code: "forwards-repeated",
                element: ElementId::Edge(a.id),
                field: "",
                words: match domain_of(a) {
                    Some(domain) => format!(
                        "This server already forwards \"{}\" to that server.",
                        quoted(&domain)
                    ),
                    None => "This server already forwards everything to that server.".to_owned(),
                },
            });
        }
    }
    let serves: Vec<&fathom_graph::Edge> =
        after.out(node.id, EdgeKind::Serves).filter(live).collect();
    for (at, a) in serves.iter().enumerate() {
        if serves[..at].iter().any(|b| b.to == a.to) {
            return Some(Refusal {
                code: "serves-repeated",
                element: ElementId::Edge(a.id),
                field: "",
                words: "This server already serves that zone.".to_owned(),
            });
        }
    }
    None
}

/// The zone's text, when `node` holds a name.
fn zone_name_of(node: &Node) -> Option<&str> {
    fathom_ir::bag::FieldBag::field(node, DnsZoneField::Name.key())
        .and_then(|v| v.downcast_ref::<Fqdn>())
        .map(|f| f.0.as_str())
}

/// `DnsZone`, as the design will hold it: no other live zone on its Site has the same name (the
/// schema's identity, `[owner(Site), name]`), compared as DNS does, ignoring capitals.
fn dns_zone_is_alone_in_its_site(after: &Graph, node: &Node) -> Option<Refusal> {
    let name = zone_name_of(node)?;
    for owns in after
        .inn(node.id, EdgeKind::HasDnsZone)
        .filter(|e| e.absent_since.is_none())
    {
        let Some(site) = after.node(owns.from).filter(|s| is_live(s)) else {
            continue;
        };
        let twin = after
            .out(site.id, EdgeKind::HasDnsZone)
            .filter(|e| e.absent_since.is_none())
            .filter_map(|e| after.node(e.to))
            .filter(|other| other.id != node.id && is_live(other))
            .any(|other| zone_name_of(other).is_some_and(|n| n.eq_ignore_ascii_case(name)));
        if twin {
            return Some(Refusal {
                code: "dns-zone-duplicate",
                element: ElementId::Node(node.id),
                field: DnsZoneField::Name.name(),
                words: format!(
                    "This design already has a zone \"{}\". Names are the same whatever their \
                     capitals. Pick that one instead.",
                    quoted(name)
                ),
            });
        }
    }
    None
}

/// `Forwards`: a DNS server that forwards to itself answers nothing.
fn server_does_not_forward_to_itself(_before: &Graph, e: &EdgeAdd) -> Option<Refusal> {
    if e.from != e.to {
        return None;
    }
    e.refuse(
        "forwards-itself",
        "A DNS server cannot forward to itself. Pick another server in the design, or list the \
         address as a forwarder on this one.",
    )
}
