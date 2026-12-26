//! A design with dated things in it, for the warranty tests (ADR-0110). Every value is made up.

use fathom_graph::{
    Actor, BatchId, Confidence, Graph, NodeId, Origin, ProvenanceId, ProvenanceRecord, Timestamp,
    UserId,
};
use fathom_id::Ulid;
use fathom_ir::generated::ir_types::{
    CardField, ChassisField, DeviceField, EdgeKind, NodeKind, PowerSupplyField, StockItemField,
    StockItemPart, StockItemState, StoreField,
};
use fathom_ir::scalar::{self, Scalar};

/// A design being drawn, ids counted from its seed.
pub struct Drawing {
    pub g: Graph,
    next: u128,
    prov: ProvenanceRecord,
    store: Option<NodeId>,
}

impl Drawing {
    pub fn new(seed: u128) -> Self {
        let base = seed * 1_000_000;
        let prov = ProvenanceRecord {
            id: ProvenanceId(Ulid(base + 1)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(Ulid(base + 2))),
            confidence: Confidence::Asserted,
            supersedes: None,
        };
        let mut g = Graph::new();
        g.begin_batch(BatchId(Ulid(base + 3)), "warranty fixture")
            .expect("open batch");
        Self {
            g,
            next: base + 10,
            prov,
            store: None,
        }
    }

    pub fn id(&mut self) -> Ulid {
        self.next += 1;
        Ulid(self.next)
    }

    pub fn node(&mut self, kind: NodeKind) -> NodeId {
        let id = self.id();
        self.g
            .insert_node(kind, id, self.prov.clone())
            .expect("node")
    }

    pub fn set<T: std::any::Any>(&mut self, node: NodeId, key: fathom_ir::bag::FieldKey, value: T) {
        self.g
            .set_field(node.into(), key, value, self.prov.clone())
            .expect("field");
    }

    pub fn link(&mut self, kind: EdgeKind, from: NodeId, to: NodeId) {
        let id = self.id();
        self.g
            .insert_edge(kind, id, from, to, self.prov.clone())
            .expect("edge");
    }

    pub fn date(&mut self, node: NodeId, key: fathom_ir::bag::FieldKey, day: &str) {
        self.set(node, key, scalar::Date::parse(day).expect("a date"));
    }

    pub fn spare(&mut self, name: &str, state: StockItemState, end: &str) -> NodeId {
        let store = match self.store {
            Some(s) => s,
            None => {
                let s = self.node(NodeKind::Store);
                self.set(
                    s,
                    StoreField::Name.key(),
                    scalar::Text("Basement cage".into()),
                );
                self.store = Some(s);
                s
            }
        };
        let item = self.node(NodeKind::StockItem);
        self.set(item, StockItemField::Part.key(), StockItemPart::Other);
        self.set(item, StockItemField::State.key(), state);
        self.set(item, StockItemField::Name.key(), scalar::Text(name.into()));
        self.date(item, StockItemField::WarrantyEnd.key(), end);
        self.link(EdgeKind::InStore, item, store);
        item
    }

    pub fn device(&mut self, hostname: &str) -> NodeId {
        let device = self.node(NodeKind::Device);
        self.set(
            device,
            DeviceField::Hostname.key(),
            scalar::Identifier(hostname.into()),
        );
        device
    }

    pub fn chassis(&mut self, device: NodeId, end: &str) -> NodeId {
        let chassis = self.node(NodeKind::Chassis);
        self.date(chassis, ChassisField::WarrantyEnd.key(), end);
        self.link(EdgeKind::HasChassis, device, chassis);
        chassis
    }

    pub fn card(&mut self, chassis: NodeId, end: &str) -> NodeId {
        let card = self.node(NodeKind::Card);
        self.set(card, CardField::Slot.key(), scalar::Text("1".into()));
        self.date(card, CardField::WarrantyEnd.key(), end);
        self.link(EdgeKind::HasCard, chassis, card);
        card
    }

    pub fn supply(&mut self, chassis: NodeId, end: &str) -> NodeId {
        let psu = self.node(NodeKind::PowerSupply);
        self.set(
            psu,
            PowerSupplyField::Slot.key(),
            scalar::Text("PSU 0".into()),
        );
        self.date(psu, PowerSupplyField::WarrantyEnd.key(), end);
        self.link(EdgeKind::FittedIn, chassis, psu);
        psu
    }

    pub fn bytes(mut self) -> Vec<u8> {
        self.g.end_batch().expect("close batch");
        fathom_workspace::write_plain(&self.g).expect("writes")
    }
}
