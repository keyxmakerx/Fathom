//! Tags as the server reads and changes them (ADR-0059; organisation tags, sign-off d86).
//!
//! A design's tags are `Tag` nodes that objects point at through `TaggedWith`. Two nodes whose
//! names fold to the same [`tag_key`] are one tag (decision 5), so everything here works on a
//! group of nodes, never one. The browser's own fold (`client/src/document/tags.ts`) also folds
//! compatibility forms (NFKC); the server folds case only, which is what `schema/schema.yaml`
//! says a tag's identity is. A name that differs only in a compatibility form is a separate tag
//! here, and Steward › Tags offers to merge it.
//!
//! [`rename_tag`] and [`remove_tag`] build the one change an organisation tag's rename or
//! delete writes into a design, in the Steward's name, as the browser's own rename and remove
//! would: every node of the group takes the new name; a rename onto a tag the design already
//! holds moves each object to it and removes the old group; a remove takes the tag off every
//! object and removes its nodes.

use std::collections::{BTreeMap, BTreeSet};

use fathom_graph::{Actor, BatchId, Confidence, EdgeId, ElementId, Graph, NodeId, Timestamp};
use fathom_id::Ulid;
use fathom_ir::bag::typed;
use fathom_ir::generated::ir_types::{EdgeKind, NodeKind, TagField};
use fathom_ir::scalar::Text;

use crate::builder::ChangeBuilder;
use crate::change::{Change, ChangeError};

/// The batch label of an organisation tag's rename (a label is at most 60 bytes, so the names
/// go in the batch's comment).
pub const RENAME_LABEL: &str = "Organisation tag renamed";
/// The batch label of an organisation tag's delete.
pub const REMOVE_LABEL: &str = "Organisation tag deleted";

/// A tag's identity: trimmed, inner whitespace collapsed to one space, upper-cased then
/// lower-cased, so `ß`, `SS` and `ss` are one tag.
pub fn tag_key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
        .to_lowercase()
}

/// One tag in a design: every live node whose name folds to `key`, and the live objects that
/// carry any of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagGroup {
    pub key: String,
    /// The lowest-id node's name, as the browser shows the group.
    pub name: String,
    pub nodes: Vec<NodeId>,
    pub things: BTreeSet<NodeId>,
}

fn live(graph: &Graph, n: NodeId) -> bool {
    graph.node(n).is_some_and(|x| x.absent_since.is_none())
}

/// The live `TaggedWith` edges into `tag` from a live object.
fn links_into(graph: &Graph, tag: NodeId) -> impl Iterator<Item = (EdgeId, NodeId)> + '_ {
    graph
        .inn(tag, EdgeKind::TaggedWith)
        .filter(move |e| e.absent_since.is_none() && live(graph, e.from))
        .map(|e| (e.id, e.from))
}

/// The keys of the tags a change from `before` to `after` renames: a tag node live in both whose
/// name now folds to another key. A new tag, a removed one or an untagging is not a rename. The
/// server refuses a person's rename of an organisation tag inside one design with this (sign-off
/// d86): the organisation's list is renamed in Steward › Tags, in every design at once.
pub fn tags_renamed(before: &Graph, after: &Graph) -> BTreeSet<String> {
    let name = |g: &Graph, id: NodeId| {
        g.node(id)
            .filter(|n| n.absent_since.is_none())
            .and_then(|n| typed::<Text, _>(n, TagField::Name.key()).ok())
            .map(|t| tag_key(&t.0))
    };
    after
        .nodes_of_kind(NodeKind::Tag)
        .filter(|n| n.absent_since.is_none())
        .filter_map(|n| {
            let old = name(before, n.id)?;
            let new = name(after, n.id)?;
            (old != new && !old.is_empty()).then_some(old)
        })
        .collect()
}

/// Every tag in `graph`, by key.
pub fn tag_groups(graph: &Graph) -> BTreeMap<String, TagGroup> {
    let mut nodes: Vec<(NodeId, String)> = graph
        .nodes_of_kind(NodeKind::Tag)
        .filter(|n| n.absent_since.is_none())
        .filter_map(|n| {
            typed::<Text, _>(n, TagField::Name.key())
                .ok()
                .map(|t| (n.id, t.0.clone()))
        })
        .collect();
    nodes.sort_by_key(|(id, _)| *id);
    let mut out: BTreeMap<String, TagGroup> = BTreeMap::new();
    for (id, name) in nodes {
        let key = tag_key(&name);
        if key.is_empty() {
            continue;
        }
        let group = out.entry(key.clone()).or_insert_with(|| TagGroup {
            key,
            name,
            nodes: Vec::new(),
            things: BTreeSet::new(),
        });
        group.nodes.push(id);
        group
            .things
            .extend(links_into(graph, id).map(|(_, from)| from));
    }
    out
}

/// The tag names each object carries, one per group, in key order.
pub fn tags_by_object(groups: &BTreeMap<String, TagGroup>) -> BTreeMap<NodeId, Vec<String>> {
    let mut out: BTreeMap<NodeId, Vec<String>> = BTreeMap::new();
    for group in groups.values() {
        for thing in &group.things {
            out.entry(*thing).or_default().push(group.name.clone());
        }
    }
    out
}

/// Tombstone every live link into `group` and then its nodes.
fn drop_group<F: FnMut() -> Ulid>(
    b: &mut ChangeBuilder<F>,
    graph: &Graph,
    group: &TagGroup,
) -> Result<(), ChangeError> {
    for node in &group.nodes {
        for (edge, _) in links_into(graph, *node) {
            b.tombstone(ElementId::Edge(edge))?;
        }
    }
    for node in &group.nodes {
        b.tombstone(ElementId::Node(*node))?;
    }
    Ok(())
}

/// The change that renames the tag `key` to `new_name` in `graph`, or `None` when the design
/// has no such tag or already spells it so. `new_name` must already be a clean tag name.
#[allow(clippy::too_many_arguments)]
pub fn rename_tag(
    graph: &Graph,
    key: &str,
    new_name: &str,
    batch: BatchId,
    actor: Actor,
    at: Timestamp,
    note: &str,
    next_id: impl FnMut() -> Ulid,
) -> Result<Option<Change>, ChangeError> {
    let groups = tag_groups(graph);
    let Some(group) = groups.get(key) else {
        return Ok(None);
    };
    let new_key = tag_key(new_name);
    let target = (new_key != key).then(|| groups.get(&new_key)).flatten();
    let spelled: Vec<NodeId> = group
        .nodes
        .iter()
        .copied()
        .filter(|n| {
            graph
                .node(*n)
                .and_then(|x| typed::<Text, _>(x, TagField::Name.key()).ok())
                .is_none_or(|t| t.0 != new_name)
        })
        .collect();
    if target.is_none() && spelled.is_empty() {
        return Ok(None);
    }
    let mut b = ChangeBuilder::open(
        graph,
        batch,
        RENAME_LABEL,
        note,
        actor,
        at,
        Confidence::Asserted,
        next_id,
    )?;
    match target {
        // The design already holds the new name: each object moves to it, and the old tag goes.
        Some(target) => {
            let to = target.nodes[0];
            for thing in group.things.difference(&target.things) {
                let rec = b.record();
                let ulid = (b.next_id)();
                b.g.insert_edge(EdgeKind::TaggedWith, ulid, *thing, to, rec)?;
            }
            drop_group(&mut b, graph, group)?;
        }
        None => {
            for node in spelled {
                b.set(
                    ElementId::Node(node),
                    TagField::Name.key(),
                    Text(new_name.to_owned()),
                )?;
            }
        }
    }
    Ok(Some(b.finish()?))
}

/// The change that removes the tag `key` from `graph` and from every object carrying it, or
/// `None` when the design has no such tag.
pub fn remove_tag(
    graph: &Graph,
    key: &str,
    batch: BatchId,
    actor: Actor,
    at: Timestamp,
    note: &str,
    next_id: impl FnMut() -> Ulid,
) -> Result<Option<Change>, ChangeError> {
    let groups = tag_groups(graph);
    let Some(group) = groups.get(key) else {
        return Ok(None);
    };
    let mut b = ChangeBuilder::open(
        graph,
        batch,
        REMOVE_LABEL,
        note,
        actor,
        at,
        Confidence::Asserted,
        next_id,
    )?;
    drop_group(&mut b, graph, group)?;
    Ok(Some(b.finish()?))
}
