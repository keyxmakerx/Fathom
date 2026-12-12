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
//! kind and field key) or [`EDGE_GUARDS`] (keyed by edge kind) and write the function it names.
//! [`guard_change`] reads the tables; nothing else changes.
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

use fathom_canon::Json;
use fathom_graph::{EdgeId, ElementId, Graph, NodeId, Op, StoredPresence};
use fathom_ir::bag::FieldKey;
use fathom_ir::canon::CanonError;
use fathom_ir::generated::accessors::{slot_from_canon, slot_to_canon};
use fathom_ir::generated::ir_types::{EdgeKind, HostnameField, NodeKind, WifiNetworkField};
use fathom_ir::scalar::{Fqdn, Scalar, ScalarParseErrorKind, Text};

use crate::change::Change;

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
];

/// The edge guards. One row each.
pub static EDGE_GUARDS: &[EdgeGuard] = &[EdgeGuard {
    kind: EdgeKind::Forwards,
    guard: server_does_not_forward_to_itself,
}];

/// Every refusal `change` earns against `before`, the design it is about to be applied to.
/// Empty means no guard objects. Only what the change writes is looked at.
pub fn guard_change(before: &Graph, change: &Change) -> Vec<Refusal> {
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
                let ElementId::Node(node) = element else {
                    continue;
                };
                let rows: Vec<&FieldGuard> = FIELD_GUARDS
                    .iter()
                    .filter(|r| r.kind == node.kind && r.key == *key)
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                let value = match slot_from_canon(*key, json) {
                    Ok(value) => value,
                    Err(why) => {
                        // Not a value of the field's type: say so, once, whichever rows name it.
                        let row = rows[0];
                        refusals.push(Refusal {
                            code: "value-not-valid",
                            element: *element,
                            field: row.name,
                            words: not_valid_words(row, json, &why),
                        });
                        continue;
                    }
                };
                for row in rows {
                    let write = FieldWrite {
                        element: *element,
                        field: row.name,
                        value: value.as_ref(),
                    };
                    refusals.extend((row.guard)(&write));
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

/// Does `after` hold anything a guard looks at? When not, a save need not read the version it
/// replaces to run [`guard_save`]: it would find nothing.
pub fn guards_apply_to(after: &Graph) -> bool {
    FIELD_GUARDS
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

/// `WifiNetwork.ssid`: not blank, at most 32 octets of UTF-8 (octets, not characters).
fn ssid_fits(w: &FieldWrite) -> Option<Refusal> {
    let ssid = w.text()?;
    if ssid.trim().is_empty() {
        return w.refuse(
            "ssid-blank",
            "A Wi-Fi network needs a name: the SSID must not be blank.",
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
            "A hostname needs its domain as well: \"{name}\" is a single label. \
             Write it in full, like nas.home.arpa or app.example.org."
        ),
    )
}

/// What to tell a person about a value the field cannot hold.
fn not_valid_words(row: &FieldGuard, json: &Json, why: &CanonError) -> String {
    if let Some(words) = (row.unreadable)(json) {
        return words;
    }
    let reason = match why {
        CanonError::Shape { expected } => format!("it must be {expected}"),
        CanonError::UnknownVariant { token } => format!("\"{token}\" is not one of the choices"),
        _ => "it is not written in the form this field stores".to_owned(),
    };
    format!("That value cannot be stored in \"{}\": {reason}.", row.name)
}

fn no_more_to_say(_: &Json) -> Option<String> {
    None
}

/// `Hostname.name`, said as the `Fqdn` scalar's own parse refuses it (`fathom_ir::scalar`),
/// so the rule is read from there and not written again. The scalar's canonical form is
/// lowercase with no dot at the end.
fn why_not_a_hostname(json: &Json) -> Option<String> {
    let Json::Str(text) = json else { return None };
    let reason = match Fqdn::parse(text) {
        Ok(parsed) => format!(
            "write it in lowercase with no dot at the end, as \"{}\"",
            parsed.0
        ),
        Err(e) => match e.kind {
            ScalarParseErrorKind::Charset { .. } => "a hostname can use only the letters a to z \
                (no accents or other alphabets), the digits 0 to 9 and hyphens, with dots \
                between its parts"
                .to_owned(),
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
    Some(format!(
        "\"{text}\" cannot be used as a hostname: {reason}."
    ))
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
