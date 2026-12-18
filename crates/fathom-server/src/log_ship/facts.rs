//! What one design change says, for a shipped trail entry (sign-off d49, "what a shipped entry
//! carries"). Read off the batch and the graph before and after it, inside the head that applied
//! it, so the server never parses a change twice.
//!
//! The kind of change comes from the operations, never from the batch's label, which the browser
//! writes. A name or value that the credential detector reads as a password is not sent, and free
//! text the credential check reads (note, doc, plan and capture text) is never a value.

use fathom_canon::Json;
use fathom_graph::{ElementId, Graph, NodeId, Op};
use fathom_workspace::Change;

/// The most values one entry carries at the "values" level.
pub const MAX_VALUES: usize = 16;
/// The most characters of one name or value.
pub const MAX_TEXT: usize = 200;

/// What is not sent in place of a name or value the credential detector flags.
pub const WITHHELD: &str = "(not sent: it looks like a password)";

/// One field written by the change, at the "values" level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueChange {
    /// The registry name, "Device.hostname".
    pub field: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// The facts of one applied change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeFacts {
    /// "Device added", "Device.hostname changed", "Cable removed".
    pub kind: String,
    /// The name of the thing the change is mainly about, when it has one.
    pub thing: Option<String>,
    /// How many operations the change holds.
    pub ops: usize,
    /// The batch this change reverses, when it is an undo, a redo or a put-back.
    pub reverses: Option<String>,
    pub values: Vec<ValueChange>,
}

fn clip(text: &str) -> String {
    text.chars().take(MAX_TEXT).collect()
}

/// `text` as it may leave Fathom: clipped, or withheld when it looks like a password.
pub fn shippable(text: &str) -> String {
    if fathom_ingest::redact::looks_like_credential_bare(text) {
        WITHHELD.to_string()
    } else {
        clip(text)
    }
}

fn as_text(value: Option<Json>) -> Option<String> {
    match value? {
        Json::Str(s) => Some(s),
        Json::Int(n) => Some(n.to_string()),
        Json::Bool(b) => Some(b.to_string()),
        // A compound value (an optic, a list) can carry a serial number inside it: only plain
        // values leave.
        _ => None,
    }
}

/// The node's own name, if its kind has one of the usual name fields.
pub fn node_name(graph: &Graph, id: NodeId) -> Option<String> {
    let kind = id.kind.name();
    ["name", "hostname", "label", "title"]
        .iter()
        .filter_map(|f| fathom_workspace::field_key(&format!("{kind}.{f}")))
        .filter(|key| !fathom_workspace::is_gated_text(id.kind, *key))
        .find_map(|key| as_text(graph.node_field(id, key)).filter(|s| !s.trim().is_empty()))
}

fn element_node(graph: &Graph, element: ElementId) -> Option<NodeId> {
    match element {
        ElementId::Node(n) => Some(n),
        ElementId::Edge(e) => graph.edge(e).map(|edge| edge.from),
    }
}

fn element_kind_name(element: ElementId) -> &'static str {
    match element {
        ElementId::Node(n) => n.kind.name(),
        ElementId::Edge(e) => e.kind.name(),
    }
}

/// Read the facts of `change`, applied to `before` to give `after`.
pub fn facts(before: &Graph, after: &Graph, change: &Change) -> ChangeFacts {
    let batch = &change.batch;
    // The first add or removal says what the change is; a change of fields only, its first field.
    let lead = batch
        .ops
        .iter()
        .find(|op| !matches!(op, Op::SetField { .. }))
        .or_else(|| batch.ops.first());
    let (kind, element) = match lead {
        Some(Op::AddNode { node, .. }) => (
            format!("{} added", node.kind.name()),
            Some(ElementId::Node(*node)),
        ),
        Some(Op::AddEdge { edge, from, .. }) => (
            format!("{} added", edge.kind.name()),
            Some(ElementId::Node(*from)),
        ),
        Some(Op::SetField { element, key, .. }) => (
            match fathom_workspace::field_name(*key) {
                Some(name) => format!("{name} changed"),
                None => format!("{} changed", element_kind_name(*element)),
            },
            Some(*element),
        ),
        Some(Op::Tombstone { element, .. }) => (
            format!("{} removed", element_kind_name(*element)),
            Some(*element),
        ),
        Some(Op::Revive { element, .. }) => (
            format!("{} brought back", element_kind_name(*element)),
            Some(*element),
        ),
        None => ("Nothing changed".to_string(), None),
    };
    // A removed thing is named as it stood before; anything else as it stands after.
    let thing = element.and_then(|el| {
        element_node(after, el)
            .and_then(|n| node_name(after, n))
            .or_else(|| element_node(before, el).and_then(|n| node_name(before, n)))
    });

    let mut values = Vec::new();
    for op in &batch.ops {
        let Op::SetField {
            element: ElementId::Node(node),
            key,
            ..
        } = op
        else {
            continue;
        };
        // Only a field on the AI reading's layout and address list leaves (sign-off d49): never
        // note or doc text, a serial number, a street address or a contact.
        if fathom_workspace::is_gated_text(node.kind, *key)
            || !crate::ai_reading::layout_or_address_field(node.kind, *key)
        {
            continue;
        }
        let Some(field) = fathom_workspace::field_name(*key) else {
            continue;
        };
        if values.len() == MAX_VALUES {
            break;
        }
        values.push(ValueChange {
            field: field.to_string(),
            old: as_text(before.node_field(*node, *key)).map(|v| shippable(&v)),
            new: as_text(after.node_field(*node, *key)).map(|v| shippable(&v)),
        });
    }

    ChangeFacts {
        kind,
        thing: thing.map(|t| shippable(&t)),
        ops: batch.ops.len(),
        reverses: batch.reverses.map(|b| b.0.encode()),
        values,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prov(seed: u128) -> fathom_graph::ProvenanceRecord {
        use fathom_graph::{
            Actor, Confidence, Origin, ProvenanceId, ProvenanceRecord, Timestamp, UserId,
        };
        ProvenanceRecord {
            id: ProvenanceId(fathom_id::Ulid(seed * 10 + 2)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(fathom_id::Ulid(seed * 10 + 3))),
            confidence: Confidence::Asserted,
            supersedes: None,
        }
    }

    /// The `values` level carries only fields on the AI reading's layout list: a spare's model
    /// and name leave; its serial, its optic (which holds a serial), who it is lent to and its
    /// note do not.
    #[test]
    fn only_listed_plain_fields_leave_as_values() {
        use fathom_graph::BatchId;
        use fathom_ir::generated::ir_types::{NodeKind, StockItemField as F};
        use fathom_ir::{scalar, value};
        let mut g = Graph::new();
        g.begin_batch(BatchId(fathom_id::Ulid(1)), "add").unwrap();
        let spare = g
            .insert_node(NodeKind::StockItem, fathom_id::Ulid(2), prov(1))
            .unwrap();
        g.end_batch().unwrap();
        let before = g.clone();
        g.begin_batch(BatchId(fathom_id::Ulid(3)), "fill in")
            .unwrap();
        g.set_field(
            spare.into(),
            F::Name.key(),
            scalar::Text("Spare optic 4".into()),
            prov(2),
        )
        .unwrap();
        g.set_field(
            spare.into(),
            F::Model.key(),
            scalar::Identifier("SFP-10G-SR".into()),
            prov(2),
        )
        .unwrap();
        g.set_field(
            spare.into(),
            F::Serial.key(),
            scalar::Identifier("AVP19230XYZ".into()),
            prov(2),
        )
        .unwrap();
        g.set_field(
            spare.into(),
            F::Optic.key(),
            value::Transceiver {
                serial: Some(scalar::Identifier("AVP19230XYZ".into())),
                ..Default::default()
            },
            prov(2),
        )
        .unwrap();
        g.set_field(
            spare.into(),
            F::LentTo.key(),
            scalar::Text("Sam Field".into()),
            prov(2),
        )
        .unwrap();
        g.set_field(
            spare.into(),
            F::Note.key(),
            scalar::Text("behind the door".into()),
            prov(2),
        )
        .unwrap();
        g.end_batch().unwrap();
        let change = Change {
            batch: g.log().last().unwrap().clone(),
            provenance: Vec::new(),
            values: Vec::new(),
        };
        let f = facts(&before, &g, &change);
        assert_eq!(f.thing.as_deref(), Some("Spare optic 4"));
        let fields: Vec<&str> = f.values.iter().map(|v| v.field.as_str()).collect();
        let all = format!("{:?}", f.values);
        assert!(fields.iter().any(|n| n.ends_with("model")), "{all}");
        assert!(!all.contains("AVP19230XYZ"), "{all}");
        assert!(!all.contains("Sam Field"), "{all}");
        assert!(!all.contains("behind the door"), "{all}");
    }

    #[test]
    fn a_password_shaped_name_is_withheld_and_a_long_one_clipped() {
        assert_eq!(shippable("sw-core-01"), "sw-core-01");
        // Rule 2: the forms real devices take, at the lengths they take.
        assert_eq!(shippable("password=Hunter2Hunter2!"), WITHHELD);
        assert_eq!(shippable("snmp-server community s3cr3tR0 RO"), WITHHELD);
        assert_eq!(shippable("enable secret cisco123"), WITHHELD);
        // A long, plainly descriptive name is clipped, not withheld.
        let long = "core switch in the north hall ".repeat(20);
        assert_eq!(shippable(&long).chars().count(), MAX_TEXT);
    }
}
