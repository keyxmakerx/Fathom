//! An organisation tag's rename or delete, as the one change it writes into a design (sign-off
//! d86): it does what the browser's own rename and remove do, and applies as the Steward.

use fathom_graph::{
    Actor, BatchId, Confidence, Graph, NodeId, Origin, ProvenanceId, ProvenanceRecord, Timestamp,
    UserId,
};
use fathom_id::Ulid;
use fathom_ir::generated::ir_types::{DeviceField, EdgeKind, NodeKind, TagField};
use fathom_ir::scalar::{Identifier, Text};
use fathom_workspace::tags::{
    remove_tag, rename_tag, tag_groups, tag_key, tags_by_object, tags_renamed, REMOVE_LABEL,
    RENAME_LABEL,
};
use fathom_workspace::{apply_change, read_change, write_change, Change};

const AT: u64 = 1_700_000_000_000;
const PERSON: u128 = 7;
const STEWARD: u128 = 8;

fn ulid(n: u128) -> Ulid {
    Ulid::from_parts(AT, n).expect("48-bit timestamp")
}

fn by(who: u128) -> Actor {
    Actor::User(UserId(ulid(who)))
}

struct Design {
    g: Graph,
    n: u128,
}

impl Design {
    fn new() -> Self {
        let mut g = Graph::new();
        g.begin_batch(BatchId(ulid(1)), "drawn by hand").unwrap();
        Design { g, n: 100 }
    }

    fn prov(&mut self) -> ProvenanceRecord {
        self.n += 1;
        ProvenanceRecord {
            id: ProvenanceId(ulid(1_000_000 + self.n)),
            origin: Origin::Hand,
            asserted_at: Timestamp(AT),
            asserted_by: by(PERSON),
            confidence: Confidence::Asserted,
            supersedes: None,
        }
    }

    fn id(&mut self) -> Ulid {
        self.n += 1;
        ulid(self.n)
    }

    fn device(&mut self, name: &str) -> NodeId {
        let (p, id) = (self.prov(), self.id());
        let d = self.g.insert_node(NodeKind::Device, id, p).unwrap();
        let p = self.prov();
        self.g
            .set_field(
                d.into(),
                DeviceField::Hostname.key(),
                Identifier(name.into()),
                p,
            )
            .unwrap();
        d
    }

    fn tag(&mut self, name: &str) -> NodeId {
        let (p, id) = (self.prov(), self.id());
        let t = self.g.insert_node(NodeKind::Tag, id, p).unwrap();
        let p = self.prov();
        self.g
            .set_field(t.into(), TagField::Name.key(), Text(name.into()), p)
            .unwrap();
        t
    }

    fn link(&mut self, thing: NodeId, tag: NodeId) {
        let (p, id) = (self.prov(), self.id());
        self.g
            .insert_edge(EdgeKind::TaggedWith, id, thing, tag, p)
            .unwrap();
    }

    fn done(mut self) -> Graph {
        self.g.end_batch().unwrap();
        self.g
    }
}

/// Write the change, read it back and apply it as the Steward.
fn apply(g: &Graph, change: Change) -> Graph {
    let wire = read_change(&write_change(&change)).expect("reads back");
    assert_eq!(wire, change, "the change survives its own format");
    let mut after = g.clone();
    apply_change(&mut after, &wire, by(STEWARD)).expect("applies as the Steward");
    after
}

fn ids() -> impl FnMut() -> Ulid {
    let mut n = 0u128;
    move || {
        n += 1;
        ulid(500_000 + n)
    }
}

fn names_on(g: &Graph, thing: NodeId) -> Vec<String> {
    tags_by_object(&tag_groups(g))
        .remove(&thing)
        .unwrap_or_default()
}

#[test]
fn the_key_folds_case_and_spaces_as_the_schema_says() {
    assert_eq!(tag_key("  PCI   Scope "), "pci scope");
    assert_eq!(tag_key("Straße"), tag_key("STRASSE"));
    assert_eq!(tag_key("   "), "");
}

#[test]
fn two_nodes_of_one_name_are_one_tag_counting_each_object_once() {
    let mut d = Design::new();
    let fw = d.device("fw-leeds");
    let sw = d.device("sw-leeds");
    let a = d.tag("pci");
    let b = d.tag("PCI");
    d.link(fw, a);
    d.link(fw, b);
    d.link(sw, b);
    let g = d.done();
    let groups = tag_groups(&g);
    assert_eq!(groups.len(), 1);
    let pci = &groups["pci"];
    assert_eq!(pci.name, "pci", "the lowest id names the group");
    assert_eq!(pci.nodes, vec![a, b]);
    assert_eq!(pci.things.len(), 2);
    assert_eq!(names_on(&g, fw), vec!["pci"]);
}

#[test]
fn a_rename_gives_every_node_of_the_tag_the_new_name_in_one_change() {
    let mut d = Design::new();
    let fw = d.device("fw-leeds");
    let a = d.tag("pci");
    let b = d.tag("PCI");
    d.link(fw, a);
    let g = d.done();
    let change = rename_tag(
        &g,
        "pci",
        "pci-dss",
        BatchId(ulid(400_000)),
        by(STEWARD),
        Timestamp(AT + 1),
        "pci to pci-dss",
        ids(),
    )
    .expect("builds")
    .expect("the design holds the tag");
    assert_eq!(change.batch.label, RENAME_LABEL);
    let after = apply(&g, change);
    let groups = tag_groups(&after);
    assert_eq!(groups.keys().collect::<Vec<_>>(), vec!["pci-dss"]);
    assert_eq!(groups["pci-dss"].nodes, vec![a, b]);
    assert_eq!(names_on(&after, fw), vec!["pci-dss"]);
}

#[test]
fn a_rename_onto_a_tag_the_design_holds_moves_each_object_and_drops_the_old_tag() {
    let mut d = Design::new();
    let fw = d.device("fw-leeds");
    let sw = d.device("sw-leeds");
    let old = d.tag("cardholder");
    let target = d.tag("pci");
    d.link(fw, old);
    d.link(sw, old);
    d.link(sw, target);
    let g = d.done();
    let change = rename_tag(
        &g,
        "cardholder",
        "pci",
        BatchId(ulid(400_000)),
        by(STEWARD),
        Timestamp(AT + 1),
        "",
        ids(),
    )
    .unwrap()
    .unwrap();
    let after = apply(&g, change);
    let groups = tag_groups(&after);
    assert_eq!(groups.keys().collect::<Vec<_>>(), vec!["pci"]);
    assert_eq!(groups["pci"].things.len(), 2);
    assert_eq!(names_on(&after, fw), vec!["pci"]);
    assert_eq!(names_on(&after, sw), vec!["pci"], "sw carries pci once");
    assert!(after.node(old).is_some_and(|n| n.absent_since.is_some()));
}

#[test]
fn a_rename_that_changes_nothing_or_finds_nothing_writes_nothing() {
    let mut d = Design::new();
    let fw = d.device("fw-leeds");
    let t = d.tag("pci");
    d.link(fw, t);
    let g = d.done();
    let none = |key: &str, name: &str| {
        rename_tag(
            &g,
            key,
            name,
            BatchId(ulid(400_000)),
            by(STEWARD),
            Timestamp(AT + 1),
            "",
            ids(),
        )
        .unwrap()
    };
    assert!(none("pci", "pci").is_none());
    assert!(none("edge", "internet").is_none());
    assert!(none("pci", "PCI").is_some(), "a change of case is a rename");
}

#[test]
fn a_delete_takes_the_tag_off_every_object_and_removes_its_nodes() {
    let mut d = Design::new();
    let fw = d.device("fw-leeds");
    let a = d.tag("pci");
    let keep = d.tag("edge");
    d.link(fw, a);
    d.link(fw, keep);
    let g = d.done();
    let change = remove_tag(
        &g,
        "pci",
        BatchId(ulid(400_000)),
        by(STEWARD),
        Timestamp(AT + 1),
        "",
        ids(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(change.batch.label, REMOVE_LABEL);
    let after = apply(&g, change);
    assert_eq!(names_on(&after, fw), vec!["edge"]);
    assert!(after.node(a).is_some_and(|n| n.absent_since.is_some()));
    assert!(remove_tag(
        &after,
        "pci",
        BatchId(ulid(400_001)),
        by(STEWARD),
        Timestamp(AT + 2),
        "",
        ids(),
    )
    .unwrap()
    .is_none());
}

#[test]
fn a_rename_is_named_by_its_old_key_and_a_delete_or_a_change_of_case_is_not_a_rename() {
    let mut d = Design::new();
    let fw = d.device("fw-leeds");
    let t = d.tag("pci");
    let keep = d.tag("edge");
    d.link(fw, t);
    d.link(fw, keep);
    let g = d.done();
    let renamed = |key: &str, name: &str| {
        let change = rename_tag(
            &g,
            key,
            name,
            BatchId(ulid(400_000)),
            by(STEWARD),
            Timestamp(AT + 1),
            "",
            ids(),
        )
        .expect("builds")
        .expect("the design holds the tag");
        tags_renamed(&g, &apply(&g, change))
    };
    assert_eq!(
        renamed("pci", "pci-dss").into_iter().collect::<Vec<_>>(),
        vec!["pci"]
    );
    assert!(renamed("pci", "PCI").is_empty(), "the same tag");
    let removed = remove_tag(
        &g,
        "pci",
        BatchId(ulid(400_001)),
        by(STEWARD),
        Timestamp(AT + 1),
        "",
        ids(),
    )
    .expect("builds")
    .expect("the design holds the tag");
    assert!(tags_renamed(&g, &apply(&g, removed)).is_empty());
    assert!(tags_renamed(&g, &g).is_empty());
}
