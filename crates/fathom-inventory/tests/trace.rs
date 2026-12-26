//! Path trace on a small estate with a known path, each hop asserted.
//!
//! host-a --- sw-1 (VLAN 20) --- fw-1 --- patch panel --- rtr-1
//! 10.1.0.10/24                  10.1.0.1/24 (lan)   203.0.113.2/30
//!                               203.0.113.1/30 (wan)  10.8.0.1/16
//!
//! fw-1 holds a static route 10.8.0.0/16 via 203.0.113.2 and the lan->wan set.

use std::net::{IpAddr, Ipv4Addr};

use fathom_graph::{
    Actor, Confidence, ElementId, Graph, NodeId, Origin, ProvenanceId, ProvenanceRecord, Timestamp,
    UserId,
};
use fathom_id::Ulid;
use fathom_inventory::{trace, trace_in, Flow, Trace};
use fathom_ir::generated::ir_types::{CableEnd, EdgeKind, NodeKind, PolicyAction, FIELD_KEYS};
use fathom_ir::scalar;
use fathom_ir::value::{AddressValue, L4Spec, NextHop, PolicyScope};

const TS0: u64 = 1_785_456_000_000;

struct B {
    g: Graph,
    next: u128,
}

fn fk(name: &str) -> fathom_ir::bag::FieldKey {
    let (_, k) = FIELD_KEYS
        .iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("`{name}` is not a declared field"));
    fathom_ir::bag::FieldKey(*k)
}

fn prov() -> ProvenanceRecord {
    ProvenanceRecord {
        id: ProvenanceId(Ulid::from_parts(TS0, 9001).unwrap()),
        origin: Origin::Hand,
        asserted_at: Timestamp(TS0),
        asserted_by: Actor::User(UserId(Ulid::from_parts(TS0, 9000).unwrap())),
        confidence: Confidence::Asserted,
        supersedes: None,
    }
}

fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
}

impl B {
    fn new() -> B {
        let mut g = Graph::new();
        g.begin_batch(
            fathom_graph::BatchId(Ulid::from_parts(TS0, 9002).unwrap()),
            "trace fixture",
        )
        .unwrap();
        B { g, next: 1 }
    }

    fn id(&mut self) -> Ulid {
        self.next += 1;
        Ulid::from_parts(TS0, self.next).unwrap()
    }

    fn node(&mut self, kind: NodeKind) -> NodeId {
        let u = self.id();
        self.g.insert_node(kind, u, prov()).unwrap()
    }

    fn set<T: core::any::Any>(&mut self, n: NodeId, field: &str, v: T) {
        self.g
            .set_field(ElementId::Node(n), fk(field), v, prov())
            .unwrap_or_else(|e| panic!("{field}: {e}"));
    }

    fn edge(&mut self, kind: EdgeKind, from: NodeId, to: NodeId) -> fathom_graph::EdgeId {
        let u = self.id();
        self.g
            .insert_edge(kind, u, from, to, prov())
            .unwrap_or_else(|e| panic!("{kind:?}: {e}"))
    }

    fn device(&mut self, name: &str) -> NodeId {
        let d = self.node(NodeKind::Device);
        self.set(d, "Device.hostname", scalar::Identifier(name.to_owned()));
        d
    }

    /// A port on a fresh chassis of `dev`.
    fn port(&mut self, chassis: NodeId, label: &str) -> NodeId {
        let p = self.node(NodeKind::PhysicalPort);
        self.set(p, "PhysicalPort.label", scalar::Text(label.to_owned()));
        self.edge(EdgeKind::HasPort, chassis, p);
        p
    }

    fn chassis(&mut self, dev: NodeId) -> NodeId {
        let c = self.node(NodeKind::Chassis);
        self.edge(EdgeKind::HasChassis, dev, c);
        c
    }

    /// An interface on `port` with one unit; `addr` is `(ip, prefix_len)`.
    fn unit(
        &mut self,
        dev: NodeId,
        port: NodeId,
        name: &str,
        addr: Option<(IpAddr, u8)>,
        vlan: Option<NodeId>,
    ) -> NodeId {
        let i = self.node(NodeKind::Interface);
        self.set(i, "Interface.name", scalar::InterfaceName(name.to_owned()));
        self.edge(EdgeKind::HasInterface, dev, i);
        self.edge(EdgeKind::Occupies, i, port);
        let u = self.node(NodeKind::LogicalUnit);
        self.set(u, "LogicalUnit.index", 0u32);
        self.edge(EdgeKind::HasUnit, i, u);
        if let Some((a, l)) = addr {
            let n = self.node(NodeKind::Address);
            self.set(
                n,
                "Address.value",
                scalar::InterfaceAddress {
                    addr: a,
                    prefix_len: l,
                },
            );
            self.edge(EdgeKind::HasAddress, u, n);
        }
        if let Some(v) = vlan {
            self.edge(EdgeKind::VlanMember, u, v);
        }
        u
    }

    fn cable(&mut self, a: NodeId, b: NodeId) -> NodeId {
        let c = self.node(NodeKind::Cable);
        let e1 = self.edge(EdgeKind::Terminates, c, a);
        let e2 = self.edge(EdgeKind::Terminates, c, b);
        for (e, end) in [(e1, CableEnd::A), (e2, CableEnd::B)] {
            self.g
                .set_field(ElementId::Edge(e), fk("Terminates.end"), end, prov())
                .unwrap();
        }
        c
    }

    fn route(&mut self, dev: NodeId, dest: (IpAddr, u8), hop: NextHop) -> NodeId {
        let ri = {
            let existing = self
                .g
                .out(dev, EdgeKind::HasRoutingInstance)
                .map(|e| e.to)
                .next();
            match existing {
                Some(r) => r,
                None => {
                    let r = self.node(NodeKind::RoutingInstance);
                    self.edge(EdgeKind::HasRoutingInstance, dev, r);
                    r
                }
            }
        };
        let r = self.node(NodeKind::StaticRoute);
        self.set(
            r,
            "StaticRoute.destination",
            scalar::IpPrefix {
                addr: dest.0,
                len: dest.1,
            },
        );
        self.set(r, "StaticRoute.next_hop", vec![hop]);
        self.edge(EdgeKind::HasStaticRoute, ri, r);
        r
    }

    fn object(&mut self, name: &str, v: Option<AddressValue>) -> NodeId {
        let o = self.node(NodeKind::AddressObject);
        self.set(o, "AddressObject.name", scalar::Identifier(name.to_owned()));
        if let Some(v) = v {
            self.set(o, "AddressObject.value", v);
        }
        o
    }

    #[allow(clippy::too_many_arguments)]
    fn policy(
        &mut self,
        set: NodeId,
        ordinal: u32,
        name: &str,
        action: PolicyAction,
        any_src: bool,
        dst: Option<NodeId>,
        app: Option<NodeId>,
    ) -> NodeId {
        let p = self.node(NodeKind::SecurityPolicy);
        self.set(
            p,
            "SecurityPolicy.name",
            scalar::Identifier(name.to_owned()),
        );
        self.set(p, "SecurityPolicy.ordinal", ordinal);
        self.set(p, "SecurityPolicy.action", action);
        if any_src {
            self.set(p, "SecurityPolicy.match_any_source", true);
        }
        self.edge(EdgeKind::HasPolicy, set, p);
        match dst {
            Some(d) => {
                self.edge(EdgeKind::MatchDestination, p, d);
            }
            None => self.set(p, "SecurityPolicy.match_any_destination", true),
        }
        if let Some(a) = app {
            self.edge(EdgeKind::MatchApplication, p, a);
        } else {
            self.set(p, "SecurityPolicy.match_any_application", true);
        }
        p
    }
}

struct Estate {
    g: Graph,
    host: NodeId,
    host_unit: NodeId,
    fw: NodeId,
    rtr: NodeId,
    rtr_lan_port: NodeId,
    policies: Vec<NodeId>,
}

/// The firewall's units and zones, for a test that adds to the estate before it is sealed.
struct FwIds {
    fw: NodeId,
    wan: NodeId,
    zl: NodeId,
    zw: NodeId,
}

fn estate() -> Estate {
    estate_with(|_, _| {})
}

fn estate_with(extra: impl FnOnce(&mut B, &FwIds)) -> Estate {
    let mut b = B::new();

    let host = b.device("host-a");
    let hc = b.chassis(host);
    let hp = b.port(hc, "eth0");
    let host_unit = b.unit(host, hp, "eth0", Some((v4(10, 1, 0, 10), 24)), None);
    b.route(
        host,
        (v4(0, 0, 0, 0), 0),
        NextHop::Address(scalar::IpAddr(v4(10, 1, 0, 1))),
    );

    let sw = b.device("sw-1");
    let sc = b.chassis(sw);
    let sp1 = b.port(sc, "ge-0/0/1");
    let sp2 = b.port(sc, "ge-0/0/2");
    let sp3 = b.port(sc, "ge-0/0/3");
    let vlan20 = b.node(NodeKind::Vlan);
    b.set(vlan20, "Vlan.vlan_id", scalar::VlanId(20));
    b.edge(EdgeKind::HasVlan, sw, vlan20);
    let vlan30 = b.node(NodeKind::Vlan);
    b.set(vlan30, "Vlan.vlan_id", scalar::VlanId(30));
    b.edge(EdgeKind::HasVlan, sw, vlan30);
    b.unit(sw, sp1, "ge-0/0/1", None, Some(vlan20));
    b.unit(sw, sp2, "ge-0/0/2", None, Some(vlan20));
    b.unit(sw, sp3, "ge-0/0/3", None, Some(vlan30));

    let fw = b.device("fw-1");
    let fc = b.chassis(fw);
    let f0 = b.port(fc, "ge-0/0/0");
    let f1 = b.port(fc, "ge-0/0/1");
    let lan = b.unit(fw, f0, "ge-0/0/0", Some((v4(10, 1, 0, 1), 24)), None);
    let wan = b.unit(fw, f1, "ge-0/0/1", Some((v4(203, 0, 113, 1), 30)), None);
    b.route(
        fw,
        (v4(10, 8, 0, 0), 16),
        NextHop::Address(scalar::IpAddr(v4(203, 0, 113, 2))),
    );

    let panel = b.node(NodeKind::PassiveNode);
    let front = b.node(NodeKind::PhysicalPort);
    b.set(
        front,
        "PhysicalPort.label",
        scalar::Text("front-1".to_owned()),
    );
    b.edge(EdgeKind::HasPort, panel, front);
    let rear = b.node(NodeKind::PhysicalPort);
    b.set(
        rear,
        "PhysicalPort.label",
        scalar::Text("rear-1".to_owned()),
    );
    b.edge(EdgeKind::HasPort, panel, rear);
    b.edge(EdgeKind::PassThrough, front, rear);

    let rtr = b.device("rtr-1");
    let rc = b.chassis(rtr);
    let r0 = b.port(rc, "ge-0/0/0");
    let r1 = b.port(rc, "ge-0/0/1");
    b.unit(rtr, r0, "ge-0/0/0", Some((v4(203, 0, 113, 2), 30)), None);
    b.unit(rtr, r1, "ge-0/0/1", Some((v4(10, 8, 0, 1), 16)), None);

    b.cable(hp, sp1);
    b.cable(sp2, f0);
    b.cable(f1, front);
    b.cable(rear, r0);

    // Zones and the lan -> wan set.
    let zl = b.node(NodeKind::Zone);
    b.set(zl, "Zone.name", scalar::Identifier("lan".to_owned()));
    b.edge(EdgeKind::HasZone, fw, zl);
    b.edge(EdgeKind::ZoneMember, zl, lan);
    let zw = b.node(NodeKind::Zone);
    b.set(zw, "Zone.name", scalar::Identifier("wan".to_owned()));
    b.edge(EdgeKind::HasZone, fw, zw);
    b.edge(EdgeKind::ZoneMember, zw, wan);
    let zd = b.node(NodeKind::Zone);
    b.set(zd, "Zone.name", scalar::Identifier("dmz".to_owned()));
    b.edge(EdgeKind::HasZone, fw, zd);

    let set = b.node(NodeKind::PolicySet);
    b.edge(EdgeKind::HasPolicySet, fw, set);
    b.set(
        set,
        "PolicySet.scope",
        PolicyScope::ZonePair {
            from: fathom_id::NodeId(zl.ulid),
            to: fathom_id::NodeId(zw.ulid),
        },
    );
    // A set for another pair: it must not be listed on this hop.
    let other = b.node(NodeKind::PolicySet);
    b.edge(EdgeKind::HasPolicySet, fw, other);
    b.set(
        other,
        "PolicySet.scope",
        PolicyScope::ZonePair {
            from: fathom_id::NodeId(zd.ulid),
            to: fathom_id::NodeId(zw.ulid),
        },
    );
    b.policy(other, 1, "dmz-out", PolicyAction::Permit, true, None, None);

    let net = b.object(
        "branch-net",
        Some(AddressValue::Prefix(scalar::IpPrefix {
            addr: v4(10, 8, 0, 0),
            len: 16,
        })),
    );
    let guests = b.object(
        "guests",
        Some(AddressValue::Prefix(scalar::IpPrefix {
            addr: v4(192, 168, 99, 0),
            len: 24,
        })),
    );
    let ghost = b.object("zone-book-name", None);
    let smb = b.node(NodeKind::Application);
    b.set(
        smb,
        "Application.name",
        scalar::Identifier("smb".to_owned()),
    );
    b.set(
        smb,
        "Application.l4",
        L4Spec::Protocol {
            protocol: scalar::IpProtocol(6),
            source_ports: vec![],
            destination_ports: vec![scalar::PortRange { lo: 445, hi: 445 }],
        },
    );
    let https = b.node(NodeKind::Application);
    b.set(
        https,
        "Application.name",
        scalar::Identifier("junos-https".to_owned()),
    );

    let p1 = b.policy(
        set,
        1,
        "block-smb",
        PolicyAction::Deny,
        true,
        Some(net),
        Some(smb),
    );
    let p2 = b.policy(
        set,
        2,
        "guests-out",
        PolicyAction::Permit,
        false,
        Some(net),
        None,
    );
    // A policy whose source is the guests object: the host is not in it.
    b.edge(EdgeKind::MatchSource, p2, guests);
    let p3 = b.policy(
        set,
        3,
        "web",
        PolicyAction::Permit,
        true,
        Some(net),
        Some(https),
    );
    let p4 = b.policy(
        set,
        4,
        "named-elsewhere",
        PolicyAction::Permit,
        true,
        Some(ghost),
        None,
    );
    let p5 = b.policy(set, 5, "any-any", PolicyAction::Deny, true, None, None);

    // An unscoped set (what an OPNsense paste makes).
    let unscoped = b.node(NodeKind::PolicySet);
    b.edge(EdgeKind::HasPolicySet, fw, unscoped);
    b.policy(
        unscoped,
        1,
        "lan-rule",
        PolicyAction::Permit,
        true,
        None,
        None,
    );

    extra(&mut b, &FwIds { fw, wan, zl, zw });
    b.g.end_batch().unwrap();
    Estate {
        g: b.g,
        host,
        host_unit,
        fw,
        rtr,
        rtr_lan_port: r1,
        policies: vec![p1, p2, p3, p4, p5],
    }
}

fn kinds(t: &Trace) -> Vec<&'static str> {
    t.hops.iter().map(|h| h.kind).collect()
}

fn titles(t: &Trace) -> Vec<String> {
    t.hops.iter().map(|h| h.title.clone()).collect()
}

fn flow445() -> Option<Flow> {
    Some(Flow {
        protocol: 6,
        port: 445,
    })
}

#[test]
fn a_known_path_is_walked_hop_by_hop() {
    let e = estate();
    let t = trace(&e.g, &e.host.to_string(), "10.8.0.1", flow445());
    assert_eq!(t.stopped, "", "the path reaches the far end: {t:#?}");
    assert_eq!(
        kinds(&t),
        [
            "start",  // host-a
            "device", // host-a routes via 10.1.0.1
            "cable",  // host-a eth0 -> sw-1 ge-0/0/1
            "switch", // sw-1 VLAN 20
            "cable",  // sw-1 ge-0/0/2 -> fw-1 ge-0/0/0
            "device", // fw-1: the firewall
            "cable",  // fw-1 ge-0/0/1 -> panel front-1
            "cable",  // panel pass-through
            "cable",  // panel rear-1 -> rtr-1
            "end",    // rtr-1 holds 10.8.0.1
        ],
        "{:#?}",
        titles(&t)
    );
    assert_eq!(t.hops[0].title, "host-a");
    assert!(t.hops[1]
        .detail
        .iter()
        .any(|d| d.contains("static route 0.0.0.0/0 via 10.1.0.1")));
    assert!(t.hops[3].detail[0].contains("VLAN 20: in on ge-0/0/1, out on ge-0/0/2"));
    let fw = &t.hops[5];
    assert_eq!(fw.title, "fw-1");
    assert!(fw
        .detail
        .iter()
        .any(|d| d.contains("static route 10.8.0.0/16 via 203.0.113.2")));
    assert!(fw.detail.iter().any(|d| d.starts_with("out on ")));
    assert_eq!(fw.scope, "lan to wan");
    assert!(t.hops[7].detail[0].contains("passes through to rear-1"));
    assert_eq!(t.hops[9].title, "rtr-1");
}

#[test]
fn a_firewall_hop_lists_every_policy_in_order_with_its_match_state() {
    let e = estate();
    let t = trace(&e.g, &e.host.to_string(), "10.8.0.1", flow445());
    let fw = t
        .hops
        .iter()
        .find(|h| h.kind == "device" && h.title == "fw-1")
        .unwrap();
    let names: Vec<&str> = fw.policies.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "block-smb",
            "guests-out",
            "web",
            "named-elsewhere",
            "any-any"
        ],
        "the set between lan and wan only, in the device's order"
    );
    let state = |n: &str| fw.policies.iter().find(|p| p.name == n).unwrap();
    // block-smb: any source, 10.8.0.0/16, TCP 445 -- all three match.
    assert_eq!(state("block-smb").state, "matches");
    assert_eq!(state("block-smb").action, "deny");
    // guests-out: the host 10.1.0.10 is not in 192.168.99.0/24.
    assert_eq!(state("guests-out").state, "doesn't match");
    assert!(!state("guests-out").could_affect);
    assert!(state("guests-out").reason.contains("source"));
    // web: the application was named but its ports were never read.
    assert_eq!(state("web").state, "can't tell");
    assert!(state("web").reason.contains("application not read"));
    // named-elsewhere: the object has no value.
    assert_eq!(state("named-elsewhere").state, "can't tell");
    assert!(state("named-elsewhere")
        .reason
        .contains("address was not read"));
    assert_eq!(state("any-any").state, "matches");
    assert!(fw.policies.iter().filter(|p| p.could_affect).count() == 4);
    // The unscoped set is listed apart, never placed.
    assert_eq!(fw.unplaced.len(), 1);
    assert_eq!(fw.unplaced[0].state, "can't tell");
    assert!(fw.unplaced_why.contains("which interface and direction"));
    assert!(fw
        .detail
        .iter()
        .any(|d| d == "No NAT rules for this device are in the design"));
    assert_eq!(e.policies.len(), 5);
}

#[test]
fn without_a_port_the_application_can_only_be_unknown() {
    let e = estate();
    let t = trace(&e.g, &e.host.to_string(), "10.8.0.1", None);
    let fw = t
        .hops
        .iter()
        .find(|h| h.title == "fw-1" && h.kind == "device")
        .unwrap();
    let smb = fw.policies.iter().find(|p| p.name == "block-smb").unwrap();
    assert_eq!(smb.state, "can't tell");
    assert!(smb.reason.contains("no protocol or port"));
}

#[test]
fn another_port_does_not_match_the_smb_application() {
    let e = estate();
    let t = trace(
        &e.g,
        &e.host.to_string(),
        "10.8.0.1",
        Some(Flow {
            protocol: 6,
            port: 22,
        }),
    );
    let fw = t
        .hops
        .iter()
        .find(|h| h.title == "fw-1" && h.kind == "device")
        .unwrap();
    let smb = fw.policies.iter().find(|p| p.name == "block-smb").unwrap();
    assert_eq!(smb.state, "doesn't match");
}

#[test]
fn a_missing_route_stops_with_could_not_establish() {
    let e = estate();
    // fw-1 has no route for 10.9.9.9; host-a's default reaches it first.
    let t = trace(&e.g, &e.host.to_string(), "10.9.9.9", None);
    assert!(
        t.stopped.contains("could not be established") || t.stopped.contains("could not establish"),
        "{}",
        t.stopped
    );
    assert!(t.stopped.contains("fw-1"), "{}", t.stopped);
    let last = t.hops.last().unwrap();
    assert_eq!(last.kind, "stop");
    assert_eq!(last.title, "could not establish");
    // Everything before the stop is still there.
    assert!(t
        .hops
        .iter()
        .any(|h| h.kind == "device" && h.title == "fw-1"));
}

#[test]
fn a_port_with_no_cable_stops_at_that_port() {
    let e = estate();
    // 10.8.0.1/16 is connected on rtr-1 ge-0/0/1, which has no cable.
    let t = trace(&e.g, &e.host.to_string(), "10.8.9.9", None);
    assert!(
        t.stopped
            .contains("no cable is recorded on ge-0/0/1 of rtr-1"),
        "{}",
        t.stopped
    );
    let _ = e.rtr_lan_port;
}

#[test]
fn a_destination_the_design_does_not_hold_is_not_guessed() {
    let e = estate();
    let t = trace(&e.g, "not an id", "10.8.0.1", None);
    assert!(t.stopped.contains("could not read"));
    let t = trace(&e.g, &e.host.to_string(), "no.such.thing", None);
    assert!(t.stopped.contains("could not read"));
}

#[test]
fn a_trace_from_a_unit_knows_its_source_address() {
    let e = estate();
    let t = trace(&e.g, &e.host_unit.to_string(), "10.8.0.1", flow445());
    assert_eq!(t.stopped, "");
    assert_eq!(t.hops[0].detail[0], "from 10.1.0.10");
}

#[test]
fn a_destination_that_is_a_device_resolves_to_its_address() {
    let e = estate();
    let t = trace(&e.g, &e.host.to_string(), &e.rtr.to_string(), None);
    assert_eq!(t.stopped, "", "{t:#?}");
    assert_eq!(t.hops.last().unwrap().kind, "end");
}

#[test]
fn the_start_can_be_the_firewall_itself() {
    let e = estate();
    let t = trace(&e.g, &e.fw.to_string(), "10.8.0.1", None);
    assert_eq!(t.stopped, "");
    // No ingress interface: the zone is said, not invented.
    let fw = t.hops.iter().find(|h| h.kind == "device").unwrap();
    assert!(fw.scope.starts_with("no ingress interface"));
    // The sets that end in the egress zone are listed, each "can't tell": the zone entered from is the gap.
    assert!(fw.policies.is_empty());
    assert!(!fw.unplaced.is_empty());
    assert!(fw
        .unplaced
        .iter()
        .all(|p| p.state == "can't tell" && p.could_affect));
    assert!(fw.unplaced_why.starts_with("could not establish"));
}

#[test]
fn no_verdict_word_appears_in_any_hop_text() {
    let e = estate();
    let mut texts = Vec::new();
    for dest in ["10.8.0.1", "10.9.9.9", "10.8.9.9"] {
        for f in [None, flow445()] {
            let t = trace(&e.g, &e.host.to_string(), dest, f);
            for h in t.hops {
                texts.push(h.title);
                texts.push(h.why);
                texts.extend(h.detail);
                texts.push(h.unplaced_why);
                for p in h.policies.into_iter().chain(h.unplaced) {
                    texts.push(p.state.to_owned());
                    texts.push(p.reason);
                    texts.push(p.action);
                }
            }
            texts.push(t.stopped);
        }
    }
    let banned = [
        "allowed",
        "permitted",
        "denied",
        "blocked",
        "reachable",
        "unreachable",
    ];
    for t in &texts {
        let lower = t.to_lowercase();
        for b in banned {
            assert!(!lower.contains(b), "`{b}` appears in `{t}`");
        }
    }
}

/// One device with one addressed unit (10.1.1.1/24 on eth0) and nothing cabled.
fn lone() -> (B, NodeId) {
    let mut b = B::new();
    let d = b.device("r-lone");
    let c = b.chassis(d);
    let p = b.port(c, "eth0");
    b.unit(d, p, "eth0", Some((v4(10, 1, 1, 1), 24)), None);
    (b, d)
}

#[test]
fn a_shorter_discard_route_does_not_stop_a_longer_connected_one() {
    let (mut b, d) = lone();
    b.route(d, (v4(10, 0, 0, 0), 8), NextHop::Discard);
    let t = trace(&b.g, &d.to_string(), "10.1.1.5", None);
    assert!(
        !t.stopped.contains("discard"),
        "the /24 connected route wins: {}",
        t.stopped
    );
    assert!(t
        .hops
        .iter()
        .any(|h| h.detail.iter().any(|l| l.contains("connected"))));
}

#[test]
fn a_winning_discard_route_is_said_plainly() {
    let (mut b, d) = lone();
    b.route(d, (v4(10, 9, 0, 0), 16), NextHop::Discard);
    let t = trace(&b.g, &d.to_string(), "10.9.1.1", None);
    assert!(t.stopped.contains("discard"), "{}", t.stopped);
}

#[test]
fn two_routing_instances_stop_the_route_lookup() {
    let (mut b, d) = lone();
    for _ in 0..2 {
        let r = b.node(NodeKind::RoutingInstance);
        b.edge(EdgeKind::HasRoutingInstance, d, r);
    }
    let t = trace(&b.g, &d.to_string(), "10.1.1.5", None);
    assert!(
        t.stopped.contains("more than one routing instance"),
        "{}",
        t.stopped
    );
}

/// Arista's `vrf instance MGMT` on a switch with no default-table route: one
/// instance, but a VRF, so the switch's interfaces are not one table.
#[test]
fn a_lone_vrf_stops_the_route_lookup_too() {
    let (mut b, d) = lone();
    let r = b.node(NodeKind::RoutingInstance);
    b.set(
        r,
        "RoutingInstance.name",
        scalar::Identifier("MGMT".to_owned()),
    );
    b.edge(EdgeKind::HasRoutingInstance, d, r);
    let t = trace(&b.g, &d.to_string(), "10.1.1.5", None);
    assert!(
        t.stopped.contains("other than its default (MGMT)"),
        "{}",
        t.stopped
    );
    // The default table a person adds by hand is not a VRF.
    let (mut b, d) = lone();
    let r = b.node(NodeKind::RoutingInstance);
    b.set(
        r,
        "RoutingInstance.name",
        scalar::Identifier("default".to_owned()),
    );
    b.edge(EdgeKind::HasRoutingInstance, d, r);
    let t = trace(&b.g, &d.to_string(), "10.1.1.5", None);
    assert!(!t.stopped.contains("routing instance"), "{}", t.stopped);
}

#[test]
fn a_dual_stack_start_does_not_invent_a_source() {
    let (mut b, d) = lone();
    // A second IPv4 address on the same unit: no single source of that family.
    let u = b.g.nodes_of_kind(NodeKind::LogicalUnit).next().unwrap().id;
    let n = b.node(NodeKind::Address);
    b.set(
        n,
        "Address.value",
        scalar::InterfaceAddress {
            addr: v4(10, 1, 1, 2),
            prefix_len: 24,
        },
    );
    b.edge(EdgeKind::HasAddress, u, n);
    let t = trace(&b.g, &d.to_string(), "10.1.1.5", None);
    assert_eq!(t.hops[0].detail[0], "from this device");
}

// ---- the routing audit's fixes (2026-11-02) ------------------------------

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

fn via(s: &str) -> NextHop {
    NextHop::Address(scalar::IpAddr(ip(s)))
}

impl B {
    fn host(&mut self, name: &str, addr: &str) -> (NodeId, NodeId) {
        let h = self.device(name);
        let c = self.chassis(h);
        let p = self.port(c, "eth0");
        self.unit(h, p, "eth0", Some((ip(addr), 24)), None);
        (h, p)
    }

    /// A switch whose `n` ports all carry VLAN 10.
    fn vlan10_switch(&mut self, name: &str, n: usize) -> Vec<NodeId> {
        let d = self.device(name);
        let c = self.chassis(d);
        let v = self.node(NodeKind::Vlan);
        self.set(v, "Vlan.vlan_id", scalar::VlanId(10));
        self.edge(EdgeKind::HasVlan, d, v);
        (0..n)
            .map(|i| {
                let label = format!("Et{}", i + 1);
                let p = self.port(c, &label);
                self.unit(d, p, &label, None, Some(v));
                p
            })
            .collect()
    }
}

#[test]
fn a_connected_route_beats_an_equally_specific_static_one() {
    // A pasted static route carries no preference; a connected route always outranks it.
    let mut b = B::new();
    let r = b.device("r1");
    let c = b.chassis(r);
    let lan = b.port(c, "ge0");
    let wan = b.port(c, "ge1");
    b.unit(r, lan, "ge0", Some((ip("10.1.1.1"), 24)), None);
    b.unit(r, wan, "ge1", Some((ip("192.0.2.1"), 30)), None);
    b.route(r, (ip("10.1.1.0"), 24), via("192.0.2.2"));
    let (_, hp) = b.host("h", "10.1.1.5");
    b.cable(lan, hp);
    let t = trace(&b.g, &r.to_string(), "10.1.1.5", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert!(t.hops[1].detail.iter().any(|l| l.starts_with("connected")));
}

#[test]
fn a_next_hop_resolves_through_the_longest_prefix_that_is_up() {
    let mut b = B::new();
    let r = b.device("r1");
    let c = b.chassis(r);
    let p0 = b.port(c, "ge0");
    let p1 = b.port(c, "ge1");
    let down = b.unit(r, p0, "ge0", Some((ip("192.0.2.1"), 24)), None);
    b.set(down, "LogicalUnit.admin_up", false);
    b.unit(r, p1, "ge1", Some((ip("192.0.2.129"), 25)), None);
    b.route(r, (ip("0.0.0.0"), 0), via("192.0.2.130"));
    let isp = b.device("isp");
    let ic = b.chassis(isp);
    let q = b.port(ic, "x");
    b.unit(isp, q, "x", Some((ip("192.0.2.130"), 25)), None);
    b.cable(p1, q);
    let t = trace(&b.g, &r.to_string(), "8.8.8.8", None);
    assert!(
        t.hops[1].detail.iter().any(|l| l == "out on ge1.0"),
        "{:?}",
        t.hops[1].detail
    );
    assert!(titles(&t).contains(&"isp".to_owned()), "{:?}", titles(&t));
}

#[test]
fn an_address_two_devices_hold_is_not_a_start() {
    // One private range at two sites: the trace does not pick a site.
    let mut b = B::new();
    b.host("site-a-nas", "192.168.1.10");
    b.host("site-b-nas", "192.168.1.10");
    let t = trace(&b.g, "192.168.1.10", "192.168.1.20", None);
    assert!(
        t.stopped.contains("more than one device") && t.stopped.contains("site-b-nas"),
        "{}",
        t.stopped
    );
}

#[test]
fn two_uplinks_in_one_vlan_are_two_paths_not_none() {
    let mut b = B::new();
    let (a, pa) = b.host("pc-a", "10.10.0.11");
    let (_, pb) = b.host("pc-b", "10.10.0.12");
    let acc = b.vlan10_switch("acc", 3);
    let dist = b.vlan10_switch("dist", 3);
    b.cable(pa, acc[0]);
    b.cable(acc[1], dist[0]);
    b.cable(acc[2], dist[1]);
    b.cable(dist[2], pb);
    let t = trace(&b.g, &a.to_string(), "10.10.0.12", None);
    assert!(
        t.stopped.contains("more than one path from acc"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_vlan_stretched_across_a_three_tier_campus_is_followed() {
    // access, distribution, core, distribution, access, and one more: six switches in a line.
    let mut b = B::new();
    let (a, pa) = b.host("pc-a", "10.10.0.11");
    let (_, pb) = b.host("pc-b", "10.10.0.12");
    let mut prev = pa;
    for i in 0..6 {
        let ps = b.vlan10_switch(&format!("sw-{i}"), 2);
        b.cable(prev, ps[0]);
        prev = ps[1];
    }
    b.cable(prev, pb);
    let t = trace(&b.g, &a.to_string(), "10.10.0.12", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert_eq!(kinds(&t).iter().filter(|k| **k == "switch").count(), 6);
}

// ---- round 1: SVIs and irb, and LAGs (r96, 2026-11-02) ------------------------

impl B {
    fn vlan(&mut self, dev: NodeId, id: u16) -> NodeId {
        let v = self.node(NodeKind::Vlan);
        self.set(v, "Vlan.vlan_id", scalar::VlanId(id));
        self.edge(EdgeKind::HasVlan, dev, v);
        v
    }

    /// An SVI (`Vlan20`) or irb unit: an interface with no port, the gateway of `vlan`.
    fn svi(&mut self, dev: NodeId, vlan: NodeId, name: &str, addr: &str, len: u8) -> NodeId {
        let i = self.node(NodeKind::Interface);
        self.set(i, "Interface.name", scalar::InterfaceName(name.to_owned()));
        self.edge(EdgeKind::HasInterface, dev, i);
        let u = self.node(NodeKind::LogicalUnit);
        self.set(u, "LogicalUnit.index", 0u32);
        self.edge(EdgeKind::HasUnit, i, u);
        let n = self.node(NodeKind::Address);
        self.set(
            n,
            "Address.value",
            scalar::InterfaceAddress {
                addr: ip(addr),
                prefix_len: len,
            },
        );
        self.edge(EdgeKind::HasAddress, u, n);
        self.edge(EdgeKind::L3Interface, vlan, u);
        u
    }

    /// A LAG `name` on `dev` over `ports`: member interfaces on each port, and one unit on
    /// the aggregate, in `vlan` or holding `addr`.
    fn lag(
        &mut self,
        dev: NodeId,
        name: &str,
        ports: &[NodeId],
        vlan: Option<NodeId>,
        addr: Option<(&str, u8)>,
    ) -> NodeId {
        let agg = self.node(NodeKind::AggregateInterface);
        self.set(
            agg,
            "AggregateInterface.name",
            scalar::InterfaceName(name.to_owned()),
        );
        self.edge(EdgeKind::HasInterface, dev, agg);
        for (k, p) in ports.iter().enumerate() {
            let i = self.node(NodeKind::Interface);
            self.set(
                i,
                "Interface.name",
                scalar::InterfaceName(format!("{name}-m{k}")),
            );
            self.edge(EdgeKind::HasInterface, dev, i);
            self.edge(EdgeKind::Occupies, i, *p);
            self.edge(EdgeKind::MemberOfAggregate, i, agg);
        }
        let u = self.node(NodeKind::LogicalUnit);
        self.set(u, "LogicalUnit.index", 0u32);
        self.edge(EdgeKind::HasUnit, agg, u);
        if let Some(v) = vlan {
            self.edge(EdgeKind::VlanMember, u, v);
        }
        if let Some((a, l)) = addr {
            let n = self.node(NodeKind::Address);
            self.set(
                n,
                "Address.value",
                scalar::InterfaceAddress {
                    addr: ip(a),
                    prefix_len: l,
                },
            );
            self.edge(EdgeKind::HasAddress, u, n);
        }
        u
    }

    /// A switch with one VLAN, `access` access ports and a LAG `ae0` over `links` ports.
    /// Returns (switch, vlan, access ports, LAG ports).
    fn lag_switch(
        &mut self,
        name: &str,
        access: usize,
        links: usize,
    ) -> (NodeId, NodeId, Vec<NodeId>, Vec<NodeId>) {
        let d = self.device(name);
        let c = self.chassis(d);
        let v = self.vlan(d, 10);
        let acc: Vec<NodeId> = (0..access)
            .map(|i| {
                let label = format!("Et{}", i + 1);
                let p = self.port(c, &label);
                self.unit(d, p, &label, None, Some(v));
                p
            })
            .collect();
        let lp: Vec<NodeId> = (0..links)
            .map(|i| self.port(c, &format!("Et{}", 40 + i)))
            .collect();
        self.lag(d, "ae0", &lp, Some(v), None);
        (d, v, acc, lp)
    }
}

#[test]
fn an_l3_switch_routes_between_vlans_through_its_svis() {
    // pc-a (VLAN 10) to pc-b (VLAN 20) through core's Vlan10 and Vlan20 SVIs.
    let mut b = B::new();
    let core = b.device("core");
    let cc = b.chassis(core);
    let v10 = b.vlan(core, 10);
    let v20 = b.vlan(core, 20);
    let p1 = b.port(cc, "Et1");
    let p2 = b.port(cc, "Et2");
    b.unit(core, p1, "Et1", None, Some(v10));
    b.unit(core, p2, "Et2", None, Some(v20));
    b.svi(core, v10, "Vlan10", "10.10.0.1", 24);
    b.svi(core, v20, "Vlan20", "10.20.0.1", 24);
    let (a, pa) = b.host("pc-a", "10.10.0.11");
    b.route(a, (ip("0.0.0.0"), 0), via("10.10.0.1"));
    let (_, pb) = b.host("pc-b", "10.20.0.12");
    b.cable(pa, p1);
    b.cable(p2, pb);
    let t = trace(&b.g, &a.to_string(), "10.20.0.12", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    let at_core = t
        .hops
        .iter()
        .find(|h| h.kind == "device" && h.title == "core")
        .expect("core routes");
    assert!(
        at_core.detail.contains(&"in on Vlan10.0".to_owned()),
        "{:?}",
        at_core.detail
    );
    assert!(
        at_core.detail.contains(&"out on Vlan20.0".to_owned()),
        "{:?}",
        at_core.detail
    );
    let sw = t
        .hops
        .iter()
        .find(|h| h.kind == "switch" && h.title == "core")
        .expect("core switches into VLAN 20");
    assert_eq!(sw.detail[0], "VLAN 20: from Vlan20.0, out on Et2");
    assert_eq!(t.hops.last().unwrap().title, "pc-b");
}

#[test]
fn an_svi_with_no_port_in_its_vlan_says_so() {
    let mut b = B::new();
    let core = b.device("core");
    let v20 = b.vlan(core, 20);
    b.svi(core, v20, "irb.20", "10.20.0.1", 24);
    let t = trace(&b.g, &core.to_string(), "10.20.0.12", None);
    assert!(
        t.stopped
            .contains("irb.20.0 is the gateway of VLAN 20, and no port of core"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_lag_between_two_switches_is_one_path_not_two() {
    let mut b = B::new();
    let (a, pa) = b.host("pc-a", "10.10.0.11");
    let (_, pb) = b.host("pc-b", "10.10.0.12");
    let (_, _, acc_a, lag_a) = b.lag_switch("acc", 1, 2);
    let (_, _, acc_b, lag_b) = b.lag_switch("dist", 1, 2);
    b.cable(pa, acc_a[0]);
    b.cable(lag_a[0], lag_b[0]);
    b.cable(lag_a[1], lag_b[1]);
    b.cable(acc_b[0], pb);
    let t = trace(&b.g, &a.to_string(), "10.10.0.12", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    let sw = t
        .hops
        .iter()
        .find(|h| h.kind == "switch" && h.title == "acc")
        .expect("acc");
    assert!(
        sw.detail
            .iter()
            .any(|l| l.starts_with("ae0 bundles 2 links to dist")),
        "{:?}",
        sw.detail
    );
    assert_eq!(kinds(&t).iter().filter(|k| **k == "switch").count(), 2);
}

#[test]
fn lag_links_to_two_different_switches_are_still_two_paths() {
    // MLAG: acc's ae0 goes to dist-1 and dist-2, both of which reach pc-b. Not ranked yet.
    let mut b = B::new();
    let (a, pa) = b.host("pc-a", "10.10.0.11");
    let (_, pb) = b.host("pc-b", "10.10.0.12");
    let (_, _, acc, lag) = b.lag_switch("acc", 1, 2);
    let d1 = b.vlan10_switch("dist-1", 2);
    let d2 = b.vlan10_switch("dist-2", 2);
    let core = b.vlan10_switch("core", 3);
    b.cable(pa, acc[0]);
    b.cable(lag[0], d1[0]);
    b.cable(lag[1], d2[0]);
    b.cable(d1[1], core[0]);
    b.cable(d2[1], core[1]);
    b.cable(core[2], pb);
    let t = trace(&b.g, &a.to_string(), "10.10.0.12", None);
    assert!(
        t.stopped.contains("more than one path from acc in VLAN 10"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_routed_lag_leaves_by_its_links() {
    // r1's ae0.0 holds 10.1.1.1/24 over two links to acc's ae0; the host is on acc.
    let mut b = B::new();
    let r = b.device("r1");
    let rc = b.chassis(r);
    let rl: Vec<NodeId> = (0..2).map(|i| b.port(rc, &format!("xe-0/0/{i}"))).collect();
    b.lag(r, "ae0", &rl, None, Some(("10.1.1.1", 24)));
    let (_, _, acc, lag) = b.lag_switch("acc", 1, 2);
    b.cable(rl[0], lag[0]);
    b.cable(rl[1], lag[1]);
    let (_, hp) = b.host("h", "10.1.1.5");
    b.cable(acc[0], hp);
    let t = trace(&b.g, &r.to_string(), "10.1.1.5", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert!(
        t.hops[1].detail.contains(&"out on ae0.0".to_owned()),
        "{:?}",
        t.hops[1].detail
    );
    assert!(
        t.hops.iter().any(|h| h
            .detail
            .iter()
            .any(|l| l.starts_with("ae0 bundles 2 links to acc"))),
        "{:?}",
        t.hops
    );
}

#[test]
fn a_reply_comes_back_into_a_routed_lag() {
    // The host answers r1: its default route reaches ae0.0 over acc's LAG.
    let mut b = B::new();
    let r = b.device("r1");
    let rc = b.chassis(r);
    let rl: Vec<NodeId> = (0..2).map(|i| b.port(rc, &format!("xe-0/0/{i}"))).collect();
    b.lag(r, "ae0", &rl, None, Some(("10.1.1.1", 24)));
    let lo = b.port(rc, "lo");
    b.unit(r, lo, "lo0", Some((ip("192.0.2.1"), 32)), None);
    let (_, _, acc, lag) = b.lag_switch("acc", 1, 2);
    b.cable(rl[0], lag[0]);
    b.cable(rl[1], lag[1]);
    let (h, hp) = b.host("h", "10.1.1.5");
    b.route(h, (ip("0.0.0.0"), 0), via("10.1.1.1"));
    b.cable(acc[0], hp);
    let t = trace(&b.g, &h.to_string(), "192.0.2.1", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    let end = t.hops.last().unwrap();
    assert_eq!(end.title, "r1");
}

impl B {
    /// A 1:`n` splitter: its common port and its branch ports.
    fn splitter(&mut self, name: &str, n: usize) -> (NodeId, Vec<NodeId>) {
        let s = self.node(NodeKind::PassiveNode);
        self.set(s, "PassiveNode.label", scalar::Text(name.to_owned()));
        let common = self.node(NodeKind::PhysicalPort);
        self.set(common, "PhysicalPort.label", scalar::Text("COM".to_owned()));
        self.edge(EdgeKind::HasPort, s, common);
        let outs = (0..n)
            .map(|i| {
                let o = self.node(NodeKind::PhysicalPort);
                self.set(o, "PhysicalPort.label", scalar::Text(format!("{}", i + 1)));
                self.edge(EdgeKind::HasPort, s, o);
                self.edge(EdgeKind::PassThrough, common, o);
                o
            })
            .collect();
        (common, outs)
    }
}

#[test]
fn a_pon_splitter_is_followed_down_to_the_ont_the_flow_is_for() {
    let mut b = B::new();
    let olt = b.device("e7");
    let oc = b.chassis(olt);
    let pon = b.port(oc, "PON 1/1");
    b.unit(olt, pon, "pon1", Some((ip("100.64.0.1"), 24)), None);
    let (common, outs) = b.splitter("spl", 4);
    b.cable(pon, common);
    let mut onts = Vec::new();
    for (i, o) in outs.iter().enumerate() {
        let (ont, op) = b.host(&format!("ont-{i}"), &format!("100.64.0.{}", 10 + i));
        b.cable(*o, op);
        onts.push(ont);
    }
    let t = trace(&b.g, &olt.to_string(), "100.64.0.12", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    let spl = t
        .hops
        .iter()
        .find(|h| h.title == "splitter")
        .expect("a splitter hop");
    assert!(
        spl.detail[0] == "spl COM splits to 4 ports; the flow is for the branch on 3",
        "{:?}",
        spl.detail
    );
    assert_eq!(t.hops.last().unwrap().title, "ont-2");
    // And back up: one way through the splitter.
    let up = trace(&b.g, &onts[2].to_string(), "100.64.0.1", None);
    assert!(up.stopped.is_empty(), "{}", up.stopped);
}

#[test]
fn a_splitter_whose_branches_hold_no_such_address_says_so() {
    let mut b = B::new();
    let olt = b.device("e7");
    let oc = b.chassis(olt);
    let pon = b.port(oc, "PON 1/1");
    b.unit(olt, pon, "pon1", Some((ip("100.64.0.1"), 24)), None);
    let (common, outs) = b.splitter("spl", 2);
    b.cable(pon, common);
    for (i, o) in outs.iter().enumerate() {
        let (_, op) = b.host(&format!("ont-{i}"), &format!("100.64.0.{}", 10 + i));
        b.cable(*o, op);
    }
    let t = trace(&b.g, &olt.to_string(), "100.64.0.99", None);
    assert!(
        t.stopped
            .contains("splits to 2 ports and no device on them holds 100.64.0.99"),
        "{}",
        t.stopped
    );
}

// ---- round 2: VRFs (r96) ------------------------------------------------------

impl B {
    fn vrf(&mut self, dev: NodeId, name: &str) -> NodeId {
        let r = self.node(NodeKind::RoutingInstance);
        self.set(
            r,
            "RoutingInstance.name",
            scalar::Identifier(name.to_owned()),
        );
        self.edge(EdgeKind::HasRoutingInstance, dev, r);
        r
    }

    fn vrf_route(&mut self, ri: NodeId, dest: (IpAddr, u8), hop: NextHop) -> NodeId {
        let r = self.node(NodeKind::StaticRoute);
        self.set(
            r,
            "StaticRoute.destination",
            scalar::IpPrefix {
                addr: dest.0,
                len: dest.1,
            },
        );
        self.set(r, "StaticRoute.next_hop", vec![hop]);
        self.edge(EdgeKind::HasStaticRoute, ri, r);
        r
    }

    /// A routed port on `dev` in `vrf`, cabled to a fresh host at `host_addr` whose
    /// default route points back at `gw`.
    #[allow(clippy::too_many_arguments)]
    fn vrf_leg(
        &mut self,
        dev: NodeId,
        chassis: NodeId,
        vrf: Option<NodeId>,
        port: &str,
        gw: &str,
        host: &str,
        host_addr: &str,
    ) -> (NodeId, NodeId) {
        let p = self.port(chassis, port);
        let u = self.unit(dev, p, port, Some((ip(gw), 24)), None);
        if let Some(v) = vrf {
            self.edge(EdgeKind::InRoutingInstance, u, v);
        }
        let (h, hp) = self.host(host, host_addr);
        self.cable(p, hp);
        self.route(h, (ip("0.0.0.0"), 0), via(gw));
        (u, h)
    }
}

/// pe-1 has two VRFs using the same space: RED and BLUE each hold 10.0.0.0/24 and one
/// client network of their own.
struct Vrfs {
    b: B,
    red: NodeId,
    blue: NodeId,
    red_client: NodeId,
    blue_client: NodeId,
    pe: NodeId,
}

fn two_vrfs() -> Vrfs {
    let mut b = B::new();
    let pe = b.device("pe-1");
    let c = b.chassis(pe);
    let red = b.vrf(pe, "RED");
    let blue = b.vrf(pe, "BLUE");
    b.vrf_leg(
        pe,
        c,
        Some(red),
        "ge-0/0/1",
        "10.0.0.1",
        "red-srv",
        "10.0.0.10",
    );
    b.vrf_leg(
        pe,
        c,
        Some(blue),
        "ge-0/0/2",
        "10.0.0.1",
        "blue-srv",
        "10.0.0.10",
    );
    let (_, red_client) = b.vrf_leg(
        pe,
        c,
        Some(red),
        "ge-0/0/3",
        "10.1.0.1",
        "red-pc",
        "10.1.0.10",
    );
    let (_, blue_client) = b.vrf_leg(
        pe,
        c,
        Some(blue),
        "ge-0/0/4",
        "10.2.0.1",
        "blue-pc",
        "10.2.0.10",
    );
    Vrfs {
        b,
        red,
        blue,
        red_client,
        blue_client,
        pe,
    }
}

#[test]
fn a_table_picked_on_the_routing_lens_settles_where_a_device_start_does_not() {
    let v = two_vrfs();
    let pe = v.pe.to_string();
    // From the device itself, with no table picked: which table is not established.
    let t = trace(&v.b.g, &pe, "10.0.0.10", None);
    assert!(
        t.stopped
            .contains("which table this flow uses could not be established"),
        "{}",
        t.stopped
    );
    // The same start, in each picked table, reaches that table's copy of the network.
    let t = trace_in(&v.b.g, &pe, "10.0.0.10", None, Some("BLUE"));
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert_eq!(t.hops.last().unwrap().title, "blue-srv");
    let t = trace_in(&v.b.g, &pe, "10.0.0.10", None, Some("RED"));
    assert_eq!(t.hops.last().unwrap().title, "red-srv");
    // A table the start device does not have is said, not guessed.
    let t = trace_in(&v.b.g, &pe, "10.0.0.10", None, Some("GREEN"));
    assert!(
        t.stopped.contains("pe-1 has no routing table named GREEN"),
        "{}",
        t.stopped
    );
    // A start with only a default table (red-pc) needs no pick, and the pick does not change it.
    let t = trace_in(
        &v.b.g,
        &v.red_client.to_string(),
        "10.0.0.10",
        None,
        Some("BLUE"),
    );
    assert_eq!(t.hops.last().unwrap().title, "red-srv");
}

#[test]
fn each_vrf_reaches_its_own_copy_of_an_overlapping_network() {
    let v = two_vrfs();
    let t = trace(&v.b.g, &v.red_client.to_string(), "10.0.0.10", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert_eq!(t.hops.last().unwrap().title, "red-srv");
    let pe = t.hops.iter().find(|h| h.title == "pe-1").unwrap();
    assert!(
        pe.detail.contains(&"in VRF RED".to_owned()),
        "{:?}",
        pe.detail
    );

    let t = trace(&v.b.g, &v.blue_client.to_string(), "10.0.0.10", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert_eq!(t.hops.last().unwrap().title, "blue-srv");
}

#[test]
fn a_vrf_does_not_see_another_vrfs_networks() {
    let v = two_vrfs();
    // BLUE's client network is not in RED, and nothing leaks it.
    let t = trace(&v.b.g, &v.red_client.to_string(), "10.2.0.10", None);
    assert!(
        t.stopped
            .contains("no connected or static route on pe-1 in VRF RED covers 10.2.0.10"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_static_route_in_one_vrf_is_not_used_by_another() {
    let mut v = two_vrfs();
    v.b.vrf_route(v.blue, (ip("192.0.2.0"), 24), via("10.0.0.10"));
    let t = trace(&v.b.g, &v.red_client.to_string(), "192.0.2.5", None);
    assert!(t.stopped.contains("in VRF RED covers"), "{}", t.stopped);
    let t = trace(&v.b.g, &v.blue_client.to_string(), "192.0.2.5", None);
    // BLUE's route is followed to blue-srv, which holds no route of its own past its default.
    let pe = t.hops.iter().find(|h| h.title == "pe-1").unwrap();
    assert!(
        pe.detail
            .iter()
            .any(|l| l.contains("static route 192.0.2.0/24 via 10.0.0.10")),
        "{:?}",
        pe.detail
    );
    assert!(t.hops.iter().any(|h| h.title == "blue-srv"), "{:?}", t.hops);
}

#[test]
fn a_leak_the_config_states_crosses_into_the_other_vrf() {
    let mut v = two_vrfs();
    // RED reaches BLUE's client network through a next-table route, Junos style.
    v.b.vrf_route(
        v.red,
        (ip("10.2.0.0"), 24),
        NextHop::NextTable(scalar::Identifier("BLUE.inet.0".to_owned())),
    );
    let t = trace(&v.b.g, &v.red_client.to_string(), "10.2.0.10", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert_eq!(t.hops.last().unwrap().title, "blue-pc");
    let pe = t.hops.iter().find(|h| h.title == "pe-1").unwrap();
    assert!(
        pe.detail
            .iter()
            .any(|l| l.contains("hands it to BLUE, then connected: 10.2.0.10 is on 10.2.0.0/24")),
        "{:?}",
        pe.detail
    );
}

#[test]
fn a_leak_to_a_table_not_in_the_design_says_so() {
    let mut v = two_vrfs();
    v.b.vrf_route(
        v.red,
        (ip("10.2.0.0"), 24),
        NextHop::NextTable(scalar::Identifier("GREEN.inet.0".to_owned())),
    );
    let t = trace(&v.b.g, &v.red_client.to_string(), "10.2.0.10", None);
    assert!(
        t.stopped
            .contains("hands the flow to table GREEN.inet.0, which is not in this design"),
        "{}",
        t.stopped
    );
}

#[test]
fn two_vrfs_that_hand_a_flow_back_and_forth_end_in_could_not_establish() {
    let mut v = two_vrfs();
    let to = |n: &str| NextHop::NextTable(scalar::Identifier(format!("{n}.inet.0")));
    v.b.vrf_route(v.red, (ip("198.51.100.0"), 24), to("BLUE"));
    v.b.vrf_route(v.blue, (ip("198.51.100.0"), 24), to("RED"));
    let t = trace(&v.b.g, &v.red_client.to_string(), "198.51.100.1", None);
    assert!(t.stopped.contains("more than three times"), "{}", t.stopped);
}

#[test]
fn starting_on_a_device_with_vrfs_asks_for_an_interface() {
    let v = two_vrfs();
    let pe =
        v.b.g
            .nodes_of_kind(NodeKind::Device)
            .map(|n| n.id)
            .find(|d| fathom_inventory::display_name(&v.b.g, *d) == "pe-1")
            .unwrap();
    let t = trace(&v.b.g, &pe.to_string(), "10.1.0.10", None);
    assert!(
        t.stopped.contains("start from one of its interfaces"),
        "{}",
        t.stopped
    );
    // From an address the router holds, the table is known.
    let t = trace(&v.b.g, "10.1.0.1", "10.1.0.10", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
}

// ---- round 2: route-based IPsec (r96) -----------------------------------------
//
// host-a 10.1.0.10 --- srx-a ===== VPN ===== srx-b --- host-b 10.2.0.10
//                      wan 198.51.100.1/30   wan 203.0.113.1/30
//                      st0.0                 st0.0
//
// srx-a: 10.2.0.0/16 out st0.0; srx-b: 10.1.0.0/16 out st0.0. The WANs are not cabled to
// anything: the tunnel hop does not trace the path between the gateways.

impl B {
    /// `st0` with unit 0 on `dev`, optionally numbered.
    fn st0(&mut self, dev: NodeId, addr: Option<(IpAddr, u8)>) -> NodeId {
        let i = self.node(NodeKind::TunnelInterface);
        self.set(
            i,
            "TunnelInterface.name",
            scalar::InterfaceName("st0".to_owned()),
        );
        self.edge(EdgeKind::HasInterface, dev, i);
        let u = self.node(NodeKind::LogicalUnit);
        self.set(u, "LogicalUnit.index", 0u32);
        self.edge(EdgeKind::HasUnit, i, u);
        if let Some((a, l)) = addr {
            let n = self.node(NodeKind::Address);
            self.set(
                n,
                "Address.value",
                scalar::InterfaceAddress {
                    addr: a,
                    prefix_len: l,
                },
            );
            self.edge(EdgeKind::HasAddress, u, n);
        }
        u
    }

    /// An IKE gateway to `peer` (None: dynamic) leaving by `ext`, and a route-based VPN using it
    /// bound to `st0`.
    fn vpn(
        &mut self,
        dev: NodeId,
        name: &str,
        peer: Option<&str>,
        ext: NodeId,
        st0: Option<NodeId>,
    ) -> (NodeId, NodeId) {
        let gw = self.node(NodeKind::IkeGateway);
        self.set(
            gw,
            "IkeGateway.name",
            scalar::Identifier(format!("GW-{name}")),
        );
        let spec = match peer {
            Some(p) => fathom_ir::value::PeerSpec::Address(scalar::IpAddr(ip(p))),
            None => fathom_ir::value::PeerSpec::Dynamic(fathom_ir::value::IkeId),
        };
        self.set(gw, "IkeGateway.peer", spec);
        self.edge(EdgeKind::HasIkeGateway, dev, gw);
        self.edge(EdgeKind::ExternalInterface, gw, ext);
        let v = self.node(NodeKind::IpsecVpn);
        self.set(v, "IpsecVpn.name", scalar::Identifier(name.to_owned()));
        self.set(
            v,
            "IpsecVpn.mode",
            fathom_ir::generated::ir_types::VpnMode::RouteBased,
        );
        self.edge(EdgeKind::HasIpsecVpn, dev, v);
        self.edge(EdgeKind::UsesIkeGateway, v, gw);
        if let Some(u) = st0 {
            self.edge(EdgeKind::BindsInterface, v, u);
        }
        (v, gw)
    }
}

fn out_of(u: NodeId) -> NextHop {
    NextHop::Interface(fathom_id::NodeId(u.ulid))
}

struct Ipsec {
    b: B,
    srx_a: NodeId,
    srx_b: NodeId,
    st0_a: NodeId,
    st0_b: NodeId,
    wan_a: NodeId,
    wan_b: NodeId,
    vpn_a: NodeId,
    vpn_b: NodeId,
    gw_b: NodeId,
}

/// The two sites, routes in place, but no VPN objects yet.
fn two_sites() -> Ipsec {
    let mut b = B::new();
    let site = |b: &mut B, name: &str, lan: &str, wan: &str, host: &str, host_addr: &str| {
        let d = b.device(name);
        let c = b.chassis(d);
        let lp = b.port(c, "ge-0/0/1");
        b.unit(d, lp, "ge-0/0/1", Some((ip(lan), 24)), None);
        let wp = b.port(c, "ge-0/0/0");
        let w = b.unit(d, wp, "ge-0/0/0", Some((ip(wan), 30)), None);
        let (h, hp) = b.host(host, host_addr);
        b.cable(lp, hp);
        b.route(h, (ip("0.0.0.0"), 0), via(lan));
        let st = b.st0(d, None);
        (d, w, st)
    };
    let (srx_a, wan_a, st0_a) = site(
        &mut b,
        "srx-a",
        "10.1.0.1",
        "198.51.100.1",
        "host-a",
        "10.1.0.10",
    );
    let (srx_b, wan_b, st0_b) = site(
        &mut b,
        "srx-b",
        "10.2.0.1",
        "203.0.113.1",
        "host-b",
        "10.2.0.10",
    );
    b.route(srx_a, (ip("10.2.0.0"), 16), out_of(st0_a));
    b.route(srx_b, (ip("10.1.0.0"), 16), out_of(st0_b));
    let placeholder = srx_a;
    Ipsec {
        b,
        srx_a,
        srx_b,
        st0_a,
        st0_b,
        wan_a,
        wan_b,
        vpn_a: placeholder,
        vpn_b: placeholder,
        gw_b: placeholder,
    }
}

/// Both sites with a VPN each, their gateways naming each other's WAN address.
fn site_to_site() -> Ipsec {
    let mut s = two_sites();
    let (vpn_a, _) =
        s.b.vpn(s.srx_a, "TO-B", Some("203.0.113.1"), s.wan_a, Some(s.st0_a));
    let (vpn_b, gw_b) = s.b.vpn(
        s.srx_b,
        "TO-A",
        Some("198.51.100.1"),
        s.wan_b,
        Some(s.st0_b),
    );
    s.vpn_a = vpn_a;
    s.vpn_b = vpn_b;
    s.gw_b = gw_b;
    s
}

#[test]
fn a_route_out_of_st0_crosses_to_the_far_end_of_its_vpn() {
    let s = site_to_site();
    let t = trace(&s.b.g, "10.1.0.10", "10.2.0.10", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert_eq!(t.hops.last().unwrap().title, "host-b");
    let tun = t
        .hops
        .iter()
        .find(|h| h.kind == "tunnel")
        .expect("a tunnel hop");
    assert_eq!(tun.title, "IPsec TO-B");
    assert!(
        tun.detail
            .iter()
            .any(|d| d.contains("srx-b") && d.contains("TO-A")),
        "{:?}",
        tun.detail
    );
    assert!(
        tun.detail
            .iter()
            .any(|d| d
                .contains("names 203.0.113.1, which srx-b holds; srx-b names 198.51.100.1 back")),
        "{:?}",
        tun.detail
    );
    assert!(tun
        .detail
        .contains(&"whether the tunnel is up is not read".to_owned()));
    // srx-b is entered on its st0.0, then routes to its LAN.
    let b = t.hops.iter().find(|h| h.title == "srx-b").unwrap();
    assert!(b.detail[0].starts_with("in on st0"), "{:?}", b.detail);

    // And back the other way.
    let t = trace(&s.b.g, "10.2.0.10", "10.1.0.10", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert_eq!(t.hops.last().unwrap().title, "host-a");
}

#[test]
fn a_numbered_st0_is_reached_by_its_next_hop_address() {
    let mut s = two_sites();
    // Re-point srx-a at a numbered st0: 10.255.0.1/30 to 10.255.0.2/30 on srx-b.
    let st_a = s.b.st0(s.srx_a, Some((ip("10.255.0.1"), 30)));
    let st_b = s.b.st0(s.srx_b, Some((ip("10.255.0.2"), 30)));
    s.b.vpn(s.srx_a, "TO-B", Some("203.0.113.1"), s.wan_a, Some(st_a));
    s.b.vpn(s.srx_b, "TO-A", Some("198.51.100.1"), s.wan_b, Some(st_b));
    s.b.route(s.srx_a, (ip("10.2.0.0"), 24), via("10.255.0.2"));
    let t = trace(&s.b.g, "10.1.0.10", "10.2.0.10", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert_eq!(t.hops.last().unwrap().title, "host-b");
    // The far st0's own address is reachable too.
    let t = trace(&s.b.g, "10.1.0.10", "10.255.0.2", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert_eq!(t.hops.last().unwrap().title, "srx-b");
}

#[test]
fn st0_with_no_vpn_bound_says_so() {
    let s = two_sites();
    let t = trace(&s.b.g, "10.1.0.10", "10.2.0.10", None);
    assert!(
        t.stopped
            .contains("is a tunnel interface that no IPsec VPN in the design is bound to"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_peer_no_device_holds_ends_in_could_not_establish() {
    let mut s = two_sites();
    // The far site is behind NAT: srx-a names its public address, which nothing holds.
    s.b.vpn(s.srx_a, "TO-B", Some("192.0.2.77"), s.wan_a, Some(s.st0_a));
    let t = trace(&s.b.g, "10.1.0.10", "10.2.0.10", None);
    assert!(
        t.stopped
            .contains("names peer 192.0.2.77, which no device in this design holds"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_peer_named_as_an_external_peer_says_where_it_leads() {
    let mut s = two_sites();
    let (_, gw) = s.b.vpn(
        s.srx_a,
        "TO-AWS",
        Some("192.0.2.77"),
        s.wan_a,
        Some(s.st0_a),
    );
    let p = s.b.node(NodeKind::ExternalPeer);
    s.b.set(
        p,
        "ExternalPeer.label",
        scalar::Text("AWS eu-west-1 VGW".to_owned()),
    );
    s.b.edge(EdgeKind::PeerIs, gw, p);
    let t = trace(&s.b.g, "10.1.0.10", "10.2.0.10", None);
    assert!(
        t.stopped
            .contains("TO-AWS on srx-a leads to 192.0.2.77: AWS eu-west-1 VGW, which this design names but does not hold"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_far_end_with_no_gateway_back_is_not_guessed() {
    let mut s = two_sites();
    s.b.vpn(s.srx_a, "TO-B", Some("203.0.113.1"), s.wan_a, Some(s.st0_a));
    // srx-b's gateway names some other address, not srx-a's.
    s.b.vpn(s.srx_b, "TO-C", Some("192.0.2.9"), s.wan_b, Some(s.st0_b));
    let t = trace(&s.b.g, "10.1.0.10", "10.2.0.10", None);
    assert!(
        t.stopped
            .contains("no IPsec VPN on srx-b has a gateway back to srx-a"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_hub_with_a_dynamic_peer_is_the_far_end_of_its_spoke() {
    let mut s = two_sites();
    s.b.vpn(
        s.srx_a,
        "TO-HUB",
        Some("203.0.113.1"),
        s.wan_a,
        Some(s.st0_a),
    );
    s.b.vpn(s.srx_b, "SPOKES", None, s.wan_b, Some(s.st0_b));
    let t = trace(&s.b.g, "10.1.0.10", "10.2.0.10", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    let tun = t.hops.iter().find(|h| h.kind == "tunnel").unwrap();
    assert!(
        tun.detail
            .iter()
            .any(|d| d.contains("srx-b takes a dynamic peer")),
        "{:?}",
        tun.detail
    );
    // From the hub, which spoke is at the far end is not stated.
    let t = trace(&s.b.g, "10.2.0.10", "10.1.0.10", None);
    assert!(
        t.stopped
            .contains("takes a dynamic peer, so which device is at the far end"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_tunnel_drawn_in_the_design_states_both_ends() {
    let mut s = two_sites();
    // srx-b's gateway names nothing srx-a holds, yet a drawn tunnel joins the two VPNs.
    let (va, _) =
        s.b.vpn(s.srx_a, "TO-B", Some("203.0.113.1"), s.wan_a, Some(s.st0_a));
    let (vb, _) =
        s.b.vpn(s.srx_b, "TO-A", Some("192.0.2.9"), s.wan_b, Some(s.st0_b));
    let tun = s.b.node(NodeKind::Tunnel);
    s.b.set(tun, "Tunnel.name", scalar::Text("HQ to branch".to_owned()));
    s.b.edge(EdgeKind::TunnelEndpoint, tun, va);
    s.b.edge(EdgeKind::TunnelEndpoint, tun, vb);
    let t = trace(&s.b.g, "10.1.0.10", "10.2.0.10", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    let hop = t.hops.iter().find(|h| h.kind == "tunnel").unwrap();
    assert!(
        hop.detail
            .iter()
            .any(|d| d.starts_with("the design draws this tunnel")),
        "{:?}",
        hop.detail
    );
}

#[test]
fn a_far_vpn_that_is_policy_based_is_not_followed() {
    let mut s = two_sites();
    s.b.vpn(s.srx_a, "TO-B", Some("203.0.113.1"), s.wan_a, Some(s.st0_a));
    s.b.vpn(s.srx_b, "TO-A", Some("198.51.100.1"), s.wan_b, None);
    let t = trace(&s.b.g, "10.1.0.10", "10.2.0.10", None);
    assert!(
        t.stopped
            .contains("is bound to no tunnel interface (a policy-based VPN)"),
        "{}",
        t.stopped
    );
}

// ---- round 2: VPNs entered by hand (r96) --------------------------------------
//
// laptop 10.0.0.5/24 (default via 10.0.0.1), 100.64.0.2 on the tailnet
// pi     192.168.1.5/24 cabled to nas 192.168.1.20, 100.64.0.1 on the tailnet,
//        offering 192.168.1.0/24

impl B {
    fn overlay(&mut self, name: &str, provider: &str, range: Option<(&str, u8)>) -> NodeId {
        use fathom_ir::generated::ir_types::OverlayNetworkProvider as P;
        let o = self.node(NodeKind::OverlayNetwork);
        self.set(o, "OverlayNetwork.name", scalar::Text(name.to_owned()));
        let p = match provider {
            "tailscale" => P::Tailscale,
            "netbird" => P::Netbird,
            "wireguard" => P::Wireguard,
            _ => P::Other,
        };
        self.set(o, "OverlayNetwork.provider", p);
        if let Some((a, l)) = range {
            self.set(
                o,
                "OverlayNetwork.range",
                scalar::IpPrefix {
                    addr: ip(a),
                    len: l,
                },
            );
        }
        o
    }

    fn member(&mut self, vpn: NodeId, dev: NodeId, addr: Option<&str>, routes: &str) {
        let e = self.edge(EdgeKind::OverlayMember, vpn, dev);
        if let Some(a) = addr {
            self.g
                .set_field(
                    ElementId::Edge(e),
                    fk("OverlayMember.address"),
                    scalar::IpAddr(ip(a)),
                    prov(),
                )
                .unwrap();
        }
        if !routes.is_empty() {
            self.g
                .set_field(
                    ElementId::Edge(e),
                    fk("OverlayMember.routes"),
                    scalar::Text(routes.to_owned()),
                    prov(),
                )
                .unwrap();
        }
    }
}

struct Tailnet {
    b: B,
    vpn: NodeId,
    laptop: NodeId,
    pi: NodeId,
}

fn tailnet(provider: &str) -> Tailnet {
    tailnet_routes(provider, "192.168.1.0/24")
}

fn tailnet_routes(provider: &str, pi_routes: &str) -> Tailnet {
    let mut b = B::new();
    let (laptop, _) = b.host("laptop", "10.0.0.5");
    b.route(laptop, (ip("0.0.0.0"), 0), via("10.0.0.1"));
    let pi = b.device("pi");
    let c = b.chassis(pi);
    let p = b.port(c, "eth0");
    b.unit(pi, p, "eth0", Some((ip("192.168.1.5"), 24)), None);
    let (_, nas_port) = b.host("nas", "192.168.1.20");
    b.cable(p, nas_port);
    let vpn = b.overlay("home", provider, Some(("100.64.0.0", 10)));
    b.member(vpn, laptop, Some("100.64.0.2"), "");
    b.member(vpn, pi, Some("100.64.0.1"), pi_routes);
    Tailnet { b, vpn, laptop, pi }
}

#[test]
fn a_subnet_a_vpn_member_offers_is_reached_through_the_vpn() {
    let t0 = tailnet("tailscale");
    let t = trace(&t0.b.g, &t0.laptop.to_string(), "192.168.1.20", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    let kinds: Vec<&str> = t.hops.iter().map(|h| h.kind).collect();
    assert_eq!(
        kinds,
        ["start", "device", "tunnel", "device", "cable", "end"],
        "{t:#?}"
    );
    let vpn = &t.hops[2];
    assert_eq!(vpn.title, "Tailscale home");
    assert!(
        vpn.detail[0].contains("from laptop (100.64.0.2) to pi (100.64.0.1)"),
        "{:?}",
        vpn.detail
    );
    assert!(
        vpn.detail.iter().any(|d| d.contains("--accept-routes")),
        "{:?}",
        vpn.detail
    );
    assert!(t.hops[1]
        .detail
        .contains(&"pi offers 192.168.1.0/24 on home".to_owned()));
    assert_eq!(t.hops.last().unwrap().title, "nas");
}

#[test]
fn a_members_vpn_address_ends_at_that_member() {
    let t0 = tailnet("tailscale");
    let t = trace(&t0.b.g, &t0.laptop.to_string(), "100.64.0.1", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert_eq!(t.hops.last().unwrap().title, "pi");
    // A member's own address is not a subnet route: no accept-routes note.
    let vpn = t.hops.iter().find(|h| h.kind == "tunnel").unwrap();
    assert!(!vpn.detail.iter().any(|d| d.contains("--accept-routes")));
}

#[test]
fn a_wireguard_tunnel_carries_no_tailscale_note() {
    let t0 = tailnet("wireguard");
    let t = trace(&t0.b.g, &t0.laptop.to_string(), "192.168.1.20", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    let vpn = t.hops.iter().find(|h| h.kind == "tunnel").unwrap();
    assert_eq!(vpn.title, "WireGuard home");
    assert!(!vpn.detail.iter().any(|d| d.contains("--accept-routes")));
}

#[test]
fn an_address_in_the_vpn_range_no_member_holds_says_so() {
    let t0 = tailnet("tailscale");
    let t = trace(&t0.b.g, &t0.laptop.to_string(), "100.64.0.99", None);
    assert!(
        t.stopped
            .contains("100.64.0.99 is in the range of home (100.64.0.0/10), which laptop is a member of, but no member in the design holds it"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_route_of_the_devices_own_beside_the_vpn_is_not_guessed() {
    let mut t0 = tailnet("tailscale");
    // The laptop also has a static route of its own for the pi's LAN.
    t0.b.route(t0.laptop, (ip("192.168.0.0"), 16), via("10.0.0.1"));
    let t = trace(&t0.b.g, &t0.laptop.to_string(), "192.168.1.20", None);
    assert!(
        t.stopped.contains(
            "laptop has a route of its own for 192.168.1.20 (a /16), and home offers it too"
        ),
        "{}",
        t.stopped
    );
}

#[test]
fn two_members_offering_one_subnet_is_not_guessed() {
    let mut t0 = tailnet("tailscale");
    let pi2 = t0.b.device("pi-2");
    let vpn = t0.vpn;
    t0.b.member(vpn, pi2, Some("100.64.0.3"), "192.168.1.0/24");
    let t = trace(&t0.b.g, &t0.laptop.to_string(), "192.168.1.20", None);
    assert!(
        t.stopped
            .contains("more than one VPN member offers 192.168.1.20 to laptop"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_device_outside_the_vpn_routes_as_before() {
    let t0 = tailnet("tailscale");
    // The pi is a member, but the laptop's 10.0.0.0/24 is no member's: the pi has no route there.
    let t = trace(&t0.b.g, &t0.pi.to_string(), "10.0.0.5", None);
    assert!(
        t.stopped.contains("no connected or static route on pi"),
        "{}",
        t.stopped
    );
}

#[test]
fn a_trace_can_start_from_a_vpn_address() {
    let t0 = tailnet("tailscale");
    let t = trace(&t0.b.g, "100.64.0.2", "192.168.1.20", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    assert_eq!(t.hops[0].title, "laptop");
    assert_eq!(t.hops[0].detail, ["from 100.64.0.2"]);
    assert_eq!(t.hops.last().unwrap().title, "nas");
}

// ---- NAT (schema 0.39, sign-off r104) ---------------------------------------------------------
//
// Juniper's order (NAT overview, read 2026-11-02): static NAT, destination NAT, route lookup,
// policy lookup, reverse static NAT, source NAT; static takes precedence over destination, and an
// interface-scoped rule set is more specific than a zone-scoped one (Destination NAT topic, same
// day).

fn pfx(s: &str) -> scalar::IpPrefix {
    use fathom_ir::scalar::Scalar;
    scalar::IpPrefix::parse(s).unwrap()
}

fn id_of(n: NodeId) -> fathom_id::NodeId {
    fathom_id::NodeId(n.ulid)
}

impl B {
    fn nat_set(
        &mut self,
        dev: NodeId,
        name: &str,
        kind: fathom_ir::generated::ir_types::NatRuleSetNatType,
        from: fathom_ir::value::NatScope,
        to: Option<fathom_ir::value::NatScope>,
    ) -> NodeId {
        let s = self.node(NodeKind::NatRuleSet);
        self.set(s, "NatRuleSet.name", scalar::Identifier(name.to_owned()));
        self.set(s, "NatRuleSet.nat_type", kind);
        self.set(s, "NatRuleSet.from", from);
        if let Some(t) = to {
            self.set(s, "NatRuleSet.to", t);
        }
        self.edge(EdgeKind::HasNatRuleSet, dev, s);
        s
    }

    #[allow(clippy::too_many_arguments)]
    fn nat_rule(
        &mut self,
        set: NodeId,
        ordinal: u32,
        name: &str,
        src: &[&str],
        dst: &[&str],
        ports: &[u16],
        then: fathom_ir::value::NatAction,
    ) -> NodeId {
        let r = self.node(NodeKind::NatRule);
        self.set(r, "NatRule.name", scalar::Identifier(name.to_owned()));
        self.set(r, "NatRule.ordinal", ordinal);
        if !src.is_empty() {
            self.set(
                r,
                "NatRule.match_source",
                src.iter().map(|s| pfx(s)).collect::<Vec<_>>(),
            );
        }
        if !dst.is_empty() {
            self.set(
                r,
                "NatRule.match_destination",
                dst.iter().map(|s| pfx(s)).collect::<Vec<_>>(),
            );
        }
        if !ports.is_empty() {
            self.set(
                r,
                "NatRule.match_destination_port",
                ports.iter().map(|p| scalar::L4Port(*p)).collect::<Vec<_>>(),
            );
        }
        self.set(r, "NatRule.then", then);
        self.edge(EdgeKind::HasNatRule, set, r);
        r
    }

    fn nat_pool(
        &mut self,
        dev: NodeId,
        name: &str,
        kind: fathom_ir::generated::ir_types::NatPoolNatType,
        addr: &str,
        to: Option<&str>,
        port: Option<u16>,
    ) {
        let p = self.node(NodeKind::NatPool);
        self.set(p, "NatPool.name", scalar::Identifier(name.to_owned()));
        self.set(p, "NatPool.nat_type", kind);
        self.set(p, "NatPool.address", pfx(addr));
        if let Some(t) = to {
            self.set(p, "NatPool.address_to", pfx(t));
        }
        if let Some(port) = port {
            self.set(p, "NatPool.port", scalar::L4Port(port));
        }
        self.edge(EdgeKind::HasNatPool, dev, p);
    }
}

mod nat {
    use super::*;
    use fathom_ir::generated::ir_types::{NatPoolNatType as P, NatRuleSetNatType as K};
    use fathom_ir::value::{NatAction as A, NatScope as S};

    fn pool(n: &str) -> A {
        A::Pool(scalar::Identifier(n.to_owned()))
    }

    fn fw_hop(t: &Trace) -> &fathom_inventory::Hop {
        t.hops
            .iter()
            .find(|h| h.kind == "device" && h.title == "fw-1")
            .unwrap_or_else(|| panic!("no fw-1 hop: {:?}", t.hops))
    }

    fn says(t: &Trace, words: &str) -> bool {
        t.hops
            .iter()
            .any(|h| h.detail.iter().any(|d| d.contains(words)))
    }

    /// From rtr-1 to the firewall's own outside address, which a destination NAT rule sends on
    /// to host-a.
    fn inbound(e: &Estate, flow: Option<Flow>) -> Trace {
        trace(&e.g, "10.8.0.1", "203.0.113.1", flow)
    }

    #[test]
    fn source_nat_interface_changes_the_source_after_the_policies() {
        let e = estate_with(|b, ids| {
            let s = b.nat_set(
                ids.fw,
                "lan-out",
                K::Source,
                S::Zone(id_of(ids.zl)),
                Some(S::Zone(id_of(ids.zw))),
            );
            b.nat_rule(s, 0, "hide", &["10.1.0.0/24"], &[], &[], A::Interface);
        });
        let t = trace(&e.g, &e.host_unit.to_string(), "10.8.0.1", None);
        assert_eq!(t.stopped, "", "{:?}", t.hops);
        let hop = fw_hop(&t);
        assert!(
            hop.detail.iter().any(|d| d == "source NAT: source 10.1.0.10 becomes 203.0.113.1 (rule set lan-out, rule hide)"),
            "{:?}",
            hop.detail
        );
        assert!(!says(&t, "No NAT rules"), "{:?}", hop.detail);
    }

    #[test]
    fn a_firewall_without_nat_rules_says_so() {
        let e = estate();
        let t = trace(&e.g, &e.host_unit.to_string(), "10.8.0.1", None);
        assert!(fw_hop(&t)
            .detail
            .iter()
            .any(|d| d == "No NAT rules for this device are in the design"));
        assert!(!says(&t, "NAT is not read"));
    }

    #[test]
    fn destination_nat_happens_before_the_route_and_the_walk_follows_it() {
        let e = estate_with(|b, ids| {
            b.nat_pool(ids.fw, "web", P::Destination, "10.1.0.10/32", None, None);
            let s = b.nat_set(
                ids.fw,
                "from-internet",
                K::Destination,
                S::Zone(id_of(ids.zw)),
                None,
            );
            b.nat_rule(s, 0, "web", &[], &["203.0.113.1/32"], &[], pool("web"));
        });
        let t = inbound(&e, None);
        assert_eq!(t.stopped, "", "{:?}", t.hops);
        let hop = fw_hop(&t);
        assert_eq!(
            hop.detail[1],
            "destination NAT: 203.0.113.1 becomes 10.1.0.10 (rule set from-internet, rule web)"
        );
        let end = t.hops.last().unwrap();
        assert_eq!(end.title, "host-a");
        assert_eq!(end.detail, ["holds 10.1.0.10 (sent to 203.0.113.1)"]);
    }

    #[test]
    fn a_pool_port_changes_the_flow_port() {
        let e = estate_with(|b, ids| {
            b.nat_pool(
                ids.fw,
                "web",
                P::Destination,
                "10.1.0.10/32",
                None,
                Some(8080),
            );
            let s = b.nat_set(
                ids.fw,
                "from-internet",
                K::Destination,
                S::Zone(id_of(ids.zw)),
                None,
            );
            b.nat_rule(s, 0, "web", &[], &["203.0.113.1/32"], &[80], pool("web"));
        });
        let t = inbound(
            &e,
            Some(Flow {
                protocol: 6,
                port: 80,
            }),
        );
        assert!(
            says(&t, "203.0.113.1 becomes 10.1.0.10, port 80 becomes 8080"),
            "{:?}",
            t.hops
        );
        // Another port does not match the rule: the address stays the firewall's own.
        let t = inbound(
            &e,
            Some(Flow {
                protocol: 6,
                port: 443,
            }),
        );
        assert_eq!(t.hops.last().unwrap().title, "fw-1");
        assert!(!says(&t, "becomes"));
    }

    #[test]
    fn a_port_rule_with_no_port_given_stops_rather_than_guess() {
        let e = estate_with(|b, ids| {
            b.nat_pool(ids.fw, "web", P::Destination, "10.1.0.10/32", None, None);
            let s = b.nat_set(
                ids.fw,
                "from-internet",
                K::Destination,
                S::Zone(id_of(ids.zw)),
                None,
            );
            b.nat_rule(s, 0, "web", &[], &["203.0.113.1/32"], &[80], pool("web"));
        });
        let t = inbound(&e, None);
        assert!(
            t.stopped
                .contains("destination NAT rule web in rule set from-internet may apply"),
            "{}",
            t.stopped
        );
    }

    #[test]
    fn static_nat_beats_destination_nat_and_reverses_on_the_way_out() {
        let e = estate_with(|b, ids| {
            b.nat_pool(
                ids.fw,
                "elsewhere",
                P::Destination,
                "10.1.0.99/32",
                None,
                None,
            );
            let d = b.nat_set(ids.fw, "dnat", K::Destination, S::Zone(id_of(ids.zw)), None);
            b.nat_rule(
                d,
                0,
                "other",
                &[],
                &["203.0.113.1/32"],
                &[],
                pool("elsewhere"),
            );
            let s = b.nat_set(
                ids.fw,
                "one-to-one",
                K::Static,
                S::Zone(id_of(ids.zw)),
                None,
            );
            b.nat_rule(
                s,
                0,
                "host",
                &[],
                &["203.0.113.1/32"],
                &[],
                A::Static(pfx("10.1.0.10/32")),
            );
        });
        let t = inbound(&e, None);
        assert_eq!(t.stopped, "", "{:?}", t.hops);
        assert!(says(
            &t,
            "static NAT: 203.0.113.1 becomes 10.1.0.10 (rule set one-to-one, rule host)"
        ));
        assert_eq!(t.hops.last().unwrap().title, "host-a");

        // The host's own flow out to the wan takes the outside address on the way.
        let t = trace(&e.g, &e.host_unit.to_string(), "10.8.0.1", None);
        assert!(
            fw_hop(&t).detail.iter().any(|d| d == "static NAT, return direction: source 10.1.0.10 becomes 203.0.113.1 (rule set one-to-one, rule host)"),
            "{:?}",
            fw_hop(&t).detail
        );
    }

    #[test]
    fn an_interface_rule_set_outranks_a_zone_rule_set() {
        let e = estate_with(|b, ids| {
            b.nat_pool(ids.fw, "a", P::Destination, "10.1.0.10/32", None, None);
            b.nat_pool(ids.fw, "b", P::Destination, "10.1.0.99/32", None, None);
            let z = b.nat_set(
                ids.fw,
                "by-zone",
                K::Destination,
                S::Zone(id_of(ids.zw)),
                None,
            );
            b.nat_rule(z, 0, "z", &[], &["203.0.113.1/32"], &[], pool("b"));
            let i = b.nat_set(
                ids.fw,
                "by-interface",
                K::Destination,
                S::Interface(id_of(ids.wan)),
                None,
            );
            b.nat_rule(i, 0, "i", &[], &["203.0.113.1/32"], &[], pool("a"));
        });
        let t = inbound(&e, None);
        assert!(
            says(
                &t,
                "203.0.113.1 becomes 10.1.0.10 (rule set by-interface, rule i)"
            ),
            "{:?}",
            t.hops
        );
    }

    #[test]
    fn two_equal_rules_that_disagree_stop_the_trace() {
        let e = estate_with(|b, ids| {
            b.nat_pool(ids.fw, "a", P::Destination, "10.1.0.10/32", None, None);
            b.nat_pool(ids.fw, "b", P::Destination, "10.1.0.99/32", None, None);
            let z = b.nat_set(ids.fw, "one", K::Destination, S::Zone(id_of(ids.zw)), None);
            b.nat_rule(z, 0, "x", &[], &["203.0.113.1/32"], &[], pool("a"));
            let y = b.nat_set(ids.fw, "two", K::Destination, S::Zone(id_of(ids.zw)), None);
            b.nat_rule(y, 0, "y", &[], &["203.0.0.0/16"], &[], pool("b"));
        });
        let t = inbound(&e, None);
        assert!(
            t.stopped
                .contains("both match this flow and translate it differently"),
            "{}",
            t.stopped
        );
    }

    #[test]
    fn a_pool_of_many_addresses_stops_a_destination_but_not_a_source() {
        let e = estate_with(|b, ids| {
            b.nat_pool(
                ids.fw,
                "farm",
                P::Destination,
                "10.1.0.10/32",
                Some("10.1.0.20/32"),
                None,
            );
            let d = b.nat_set(ids.fw, "in", K::Destination, S::Zone(id_of(ids.zw)), None);
            b.nat_rule(d, 0, "farm", &[], &["203.0.113.1/32"], &[], pool("farm"));
            b.nat_pool(
                ids.fw,
                "out",
                P::Source,
                "203.0.113.1/32",
                Some("203.0.113.2/32"),
                None,
            );
            let s = b.nat_set(
                ids.fw,
                "lan-out",
                K::Source,
                S::Zone(id_of(ids.zl)),
                Some(S::Zone(id_of(ids.zw))),
            );
            b.nat_rule(s, 0, "pool", &["10.1.0.0/24"], &[], &[], pool("out"));
        });
        let t = inbound(&e, None);
        assert!(
            t.stopped
                .contains("one of 10.1.0.10 to 10.1.0.20 (pool farm)"),
            "{}",
            t.stopped
        );
        let t = trace(&e.g, &e.host_unit.to_string(), "10.8.0.1", None);
        assert_eq!(t.stopped, "", "{:?}", t.hops);
        assert!(says(&t, "source NAT: source 10.1.0.10 becomes one of 203.0.113.1 to 203.0.113.2 (pool out); which one is not read"));
    }

    #[test]
    fn a_pool_the_design_does_not_hold_stops_the_trace() {
        let e = estate_with(|b, ids| {
            let d = b.nat_set(ids.fw, "in", K::Destination, S::Zone(id_of(ids.zw)), None);
            b.nat_rule(d, 0, "web", &[], &["203.0.113.1/32"], &[], pool("missing"));
        });
        let t = inbound(&e, None);
        assert!(
            t.stopped.contains("NAT pool missing is not in the design"),
            "{}",
            t.stopped
        );
    }

    #[test]
    fn destination_nat_off_leaves_the_address() {
        let e = estate_with(|b, ids| {
            let d = b.nat_set(ids.fw, "in", K::Destination, S::Zone(id_of(ids.zw)), None);
            b.nat_rule(d, 0, "keep", &[], &["203.0.113.1/32"], &[], A::Off);
        });
        let t = inbound(&e, None);
        assert!(
            says(
                &t,
                "destination NAT: off, 203.0.113.1 is not translated (rule set in, rule keep)"
            ),
            "{:?}",
            t.hops
        );
        assert_eq!(t.hops.last().unwrap().title, "fw-1");
    }
}

// ---- two load balancers, one internal and one DMZ, to one server (2026-11-30) ----

/// A device with the load_balancer role and one addressed port.
fn lb(b: &mut B, name: &str, addr: &str, len: u8) -> (NodeId, NodeId) {
    let d = b.device(name);
    b.set(
        d,
        "Device.role",
        fathom_ir::generated::ir_types::DeviceRole::LoadBalancer,
    );
    let c = b.chassis(d);
    let p = b.port(c, "1.1");
    b.unit(d, p, "1.1", Some((ip(addr), len)), None);
    (d, p)
}

/// One server address, two separate routes to it:
/// f5-int --- sw-srv --- srv (10.50.0.20)            (same subnet, direct)
/// f5-dmz --- rtr-dmz --- sw-srv                     (172.16.0.0/24, routed in)
#[test]
fn two_load_balancers_reach_one_server_address_by_separate_routes() {
    let mut b = B::new();
    let sw = b.vlan10_switch("sw-srv", 3);
    let (srv, sp) = b.host("srv", "10.50.0.20");
    b.cable(sw[2], sp);
    let (f5i, ip_) = lb(&mut b, "f5-int", "10.50.0.5", 24);
    b.cable(ip_, sw[0]);
    let (f5d, dp) = lb(&mut b, "f5-dmz", "172.16.0.5", 24);
    let r = b.device("rtr-dmz");
    let rc = b.chassis(r);
    let rd = b.port(rc, "dmz");
    let ri = b.port(rc, "in");
    b.unit(r, rd, "dmz", Some((ip("172.16.0.1"), 24)), None);
    b.unit(r, ri, "in", Some((ip("10.50.0.1"), 24)), None);
    b.cable(dp, rd);
    b.cable(ri, sw[1]);
    b.route(f5d, (ip("10.50.0.0"), 24), via("172.16.0.1"));
    let ti = trace(&b.g, &f5i.to_string(), &srv.to_string(), None);
    let td = trace(&b.g, &f5d.to_string(), &srv.to_string(), None);
    assert!(ti.stopped.is_empty(), "{}", ti.stopped);
    assert!(td.stopped.is_empty(), "{}", td.stopped);
    assert!(titles(&td).iter().any(|t| t.contains("rtr-dmz")));
    assert!(!titles(&ti).iter().any(|t| t.contains("rtr-dmz")));
}

/// A dual-homed server: eth0 10.50.0.20 inside, eth1 172.16.0.20 in the DMZ.
fn dual_homed() -> (B, NodeId, NodeId, NodeId, NodeId) {
    let mut b = B::new();
    let swi = b.vlan10_switch("sw-int", 2);
    let swd = b.vlan10_switch("sw-dmz", 2);
    let srv = b.device("srv");
    let c = b.chassis(srv);
    let e0 = b.port(c, "eth0");
    let e1 = b.port(c, "eth1");
    b.unit(srv, e0, "eth0", Some((ip("10.50.0.20"), 24)), None);
    b.unit(srv, e1, "eth1", Some((ip("172.16.0.20"), 24)), None);
    b.cable(swi[1], e0);
    b.cable(swd[1], e1);
    let (f5i, pi) = lb(&mut b, "f5-int", "10.50.0.5", 24);
    let (f5d, pd) = lb(&mut b, "f5-dmz", "172.16.0.5", 24);
    b.cable(pi, swi[0]);
    b.cable(pd, swd[0]);
    (b, srv, e1, f5i, f5d)
}

#[test]
fn a_dual_homed_server_is_reached_by_each_address_from_its_own_side() {
    let (b, _srv, _e1, f5i, f5d) = dual_homed();
    let ti = trace(&b.g, &f5i.to_string(), "10.50.0.20", None);
    let td = trace(&b.g, &f5d.to_string(), "172.16.0.20", None);
    assert!(ti.stopped.is_empty(), "{}", ti.stopped);
    assert!(td.stopped.is_empty(), "{}", td.stopped);
}

#[test]
fn a_dual_homed_server_picked_by_its_dmz_port_is_reached() {
    let (b, _srv, e1, _f5i, f5d) = dual_homed();
    let td = trace(&b.g, &f5d.to_string(), &e1.to_string(), None);
    assert!(td.stopped.is_empty(), "{}", td.stopped);
}

/// Picked by name, the far end holds two addresses; each load balancer is walked to the one it
/// reaches, and the end hop names it. Before 2026-11-30 the lowest address was always taken,
/// so the DMZ side stopped at "no route covers 10.50.0.20".
#[test]
fn a_dual_homed_server_picked_by_name_is_reached_from_both_sides() {
    let (b, srv, _e1, f5i, f5d) = dual_homed();
    let ti = trace(&b.g, &f5i.to_string(), &srv.to_string(), None);
    let td = trace(&b.g, &f5d.to_string(), &srv.to_string(), None);
    assert!(ti.stopped.is_empty(), "INT: {}", ti.stopped);
    assert!(td.stopped.is_empty(), "DMZ: {}", td.stopped);
    let end = |t: &Trace| t.hops.last().unwrap().detail.last().unwrap().clone();
    assert_eq!(end(&ti), "holds 10.50.0.20");
    assert_eq!(end(&td), "holds 172.16.0.20");
    assert!(titles(&td).iter().any(|t| t == "sw-dmz"));
}

#[test]
fn when_no_address_is_reached_the_walk_to_the_first_says_where_it_stopped() {
    let (mut b, srv, _e1, _f5i, _f5d) = dual_homed();
    // A third balancer on a network of its own, cabled to nothing.
    let (f5x, _) = lb(&mut b, "f5-lab", "192.168.9.5", 24);
    let t = trace(&b.g, &f5x.to_string(), &srv.to_string(), None);
    assert!(t.stopped.contains("10.50.0.20"), "{}", t.stopped);
}

// ---- a virtual address and its pool (ADR-0093, F5-3) ----

/// client (172.16.0.50) --- f5-dmz ext 172.16.0.5 | int 10.50.0.5 --- sw-srv --- web-1, web-2
/// Virtual address 172.16.0.10 port 443 (tcp), pool web: 10.50.0.21:443 and 10.50.0.22:443.
struct Lb {
    b: B,
    client: NodeId,
    f5: NodeId,
    vs: NodeId,
    pool: NodeId,
    webs: Vec<NodeId>,
    sw: Vec<NodeId>,
}

fn vip_estate(translation: fathom_ir::generated::ir_types::VirtualServerSourceTranslation) -> Lb {
    let mut b = B::new();
    let sw = b.vlan10_switch("sw-srv", 4);
    let (web1, p1) = b.host("web-1", "10.50.0.21");
    let (web2, p2) = b.host("web-2", "10.50.0.22");
    b.cable(sw[1], p1);
    b.cable(sw[2], p2);
    let f5 = b.device("f5-dmz");
    b.set(
        f5,
        "Device.role",
        fathom_ir::generated::ir_types::DeviceRole::LoadBalancer,
    );
    let c = b.chassis(f5);
    let ext = b.port(c, "1.1");
    let int = b.port(c, "1.2");
    b.unit(f5, ext, "1.1", Some((ip("172.16.0.5"), 24)), None);
    b.unit(f5, int, "1.2", Some((ip("10.50.0.5"), 24)), None);
    b.cable(int, sw[0]);
    let (client, cp) = b.host("client", "172.16.0.50");
    b.cable(cp, ext);
    let vs = b.node(NodeKind::VirtualServer);
    b.set(
        vs,
        "VirtualServer.name",
        scalar::Identifier("web-443".into()),
    );
    b.set(
        vs,
        "VirtualServer.destination",
        scalar::IpAddr(ip("172.16.0.10")),
    );
    b.set(vs, "VirtualServer.port", scalar::L4Port(443));
    b.set(vs, "VirtualServer.protocol", scalar::IpProtocol(6));
    b.set(vs, "VirtualServer.source_translation", translation);
    b.edge(EdgeKind::HasVirtualServer, f5, vs);
    let pool = b.node(NodeKind::LbPool);
    b.set(pool, "LbPool.name", scalar::Identifier("web".into()));
    b.edge(EdgeKind::HasLbPool, f5, pool);
    b.edge(EdgeKind::UsesPool, vs, pool);
    let mut lb = Lb {
        b,
        client,
        f5,
        vs,
        pool,
        webs: vec![web1, web2],
        sw,
    };
    lb.member("10.50.0.21");
    lb.member("10.50.0.22");
    lb
}

impl Lb {
    fn member(&mut self, addr: &str) {
        let m = self.b.node(NodeKind::LbPoolMember);
        self.b
            .set(m, "LbPoolMember.address", scalar::IpAddr(ip(addr)));
        self.b.set(m, "LbPoolMember.port", scalar::L4Port(443));
        self.b.edge(EdgeKind::HasPoolMember, self.pool, m);
    }
    fn trace(&self) -> Trace {
        trace(
            &self.b.g,
            &self.client.to_string(),
            "172.16.0.10",
            Some(Flow {
                protocol: 6,
                port: 443,
            }),
        )
    }
}

use fathom_ir::generated::ir_types::VirtualServerSourceTranslation as St;

#[test]
fn a_flow_to_a_virtual_address_walks_each_member_of_its_pool() {
    let lb = vip_estate(St::Automap);
    let t = lb.trace();
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    let pool_hop = t.hops.last().unwrap();
    assert_eq!(pool_hop.kind, "pool");
    assert_eq!(pool_hop.title, "f5-dmz");
    assert!(pool_hop
        .detail
        .contains(&"virtual address 172.16.0.10 port 443 (TCP)".to_owned()));
    assert!(pool_hop.detail.contains(&"pool web (2 members)".to_owned()));
    assert!(pool_hop
        .detail
        .contains(&fathom_inventory::NOT_RECORDED.to_owned()));
    assert_eq!(t.members.len(), 2);
    for (m, want) in t.members.iter().zip(["10.50.0.21", "10.50.0.22"]) {
        assert!(m.to.stopped.is_empty(), "{}: {}", m.label, m.to.stopped);
        assert!(
            m.label.starts_with(&format!("{want}:443 · web-")),
            "{}",
            m.label
        );
        let end = m.to.hops.last().unwrap();
        assert_eq!(end.detail.last().unwrap(), &format!("holds {want}"));
        assert_eq!(m.to.hops[0].title, "f5-dmz");
    }
}

#[test]
fn with_automap_the_server_replies_to_the_load_balancers_own_address() {
    let lb = vip_estate(St::Automap);
    let t = lb.trace();
    let m = &t.members[0];
    assert_eq!(m.to.hops[0].detail, vec!["from 10.50.0.5".to_owned()]);
    assert!(m.back.stopped.is_empty(), "{}", m.back.stopped);
    assert_eq!(m.back.hops.last().unwrap().title, "f5-dmz");
    assert_eq!(
        m.back.hops.last().unwrap().detail.last().unwrap(),
        "holds 10.50.0.5"
    );
    assert!(m.back_note.contains("automap"), "{}", m.back_note);
}

#[test]
fn without_source_translation_and_no_way_back_through_the_balancer_the_reply_is_not_established() {
    let lb = vip_estate(St::None);
    let t = lb.trace();
    let m = &t.members[0];
    assert!(m.to.stopped.is_empty(), "{}", m.to.stopped);
    assert_eq!(m.to.hops[0].detail, vec!["from 172.16.0.50".to_owned()]);
    assert!(!m.back.stopped.is_empty());
    assert_eq!(m.back.hops.last().unwrap().kind, "stop");
}

#[test]
fn without_source_translation_a_route_back_through_the_balancer_arrives() {
    let mut lb = vip_estate(St::None);
    for w in lb.webs.clone() {
        lb.b.route(w, (ip("0.0.0.0"), 0), via("10.50.0.5"));
    }
    let t = lb.trace();
    for m in &t.members {
        assert!(m.back.stopped.is_empty(), "{}: {}", m.label, m.back.stopped);
        assert!(titles(&m.back).iter().any(|x| x == "f5-dmz"));
        assert_eq!(m.back.hops.last().unwrap().title, "client");
    }
}

#[test]
fn a_reply_that_goes_round_the_balancer_says_so() {
    // web-1's default route goes to a router that also reaches the client, not to the F5.
    let mut lb = vip_estate(St::None);
    let sw_port = lb.sw[3];
    let r = lb.b.device("rtr");
    let rc = lb.b.chassis(r);
    let rin = lb.b.port(rc, "in");
    let rout = lb.b.port(rc, "out");
    lb.b.unit(r, rin, "in", Some((ip("10.50.0.1"), 24)), None);
    lb.b.unit(r, rout, "out", Some((ip("172.16.0.1"), 24)), None);
    lb.b.cable(rin, sw_port);
    // The client sits on a second network port of its own towards the router.
    let cc = lb.b.chassis(lb.client);
    let c2 = lb.b.port(cc, "eth1");
    lb.b.cable(c2, rout);
    let web1 = lb.webs[0];
    lb.b.route(web1, (ip("0.0.0.0"), 0), via("10.50.0.1"));
    let t = lb.trace();
    let m = &t.members[0];
    assert!(
        m.back.stopped.contains("does not pass through f5-dmz"),
        "{}",
        m.back.stopped
    );
}

#[test]
fn a_disabled_virtual_server_says_so_and_does_not_branch() {
    let mut lb = vip_estate(St::Automap);
    lb.b.set(lb.vs, "VirtualServer.enabled", false);
    let t = lb.trace();
    assert!(
        t.stopped.contains("disabled in the design"),
        "{}",
        t.stopped
    );
    assert!(t.members.is_empty());
}

#[test]
fn a_member_no_route_reaches_stops_and_the_others_still_arrive() {
    let mut lb = vip_estate(St::Automap);
    lb.member("10.99.0.9");
    let t = lb.trace();
    assert_eq!(t.members.len(), 3);
    let lost = t
        .members
        .iter()
        .find(|m| m.label.starts_with("10.99.0.9"))
        .unwrap();
    assert!(lost.to.stopped.contains("10.99.0.9"), "{}", lost.to.stopped);
    for m in t
        .members
        .iter()
        .filter(|m| !m.label.starts_with("10.99.0.9"))
    {
        assert!(m.to.stopped.is_empty(), "{}: {}", m.label, m.to.stopped);
    }
}

#[test]
fn a_flow_to_another_port_of_a_virtual_address_is_not_handed_to_the_pool() {
    let lb = vip_estate(St::Automap);
    let t = trace(
        &lb.b.g,
        &lb.client.to_string(),
        "172.16.0.10",
        Some(Flow {
            protocol: 6,
            port: 80,
        }),
    );
    assert!(
        t.stopped
            .contains("none of its virtual servers there takes"),
        "{}",
        t.stopped
    );
    assert!(t.members.is_empty());
}

#[test]
fn a_virtual_server_with_no_pool_says_where_it_stops() {
    let mut lb = vip_estate(St::Automap);
    let bare = lb.b.node(NodeKind::VirtualServer);
    lb.b.set(
        bare,
        "VirtualServer.name",
        scalar::Identifier("bare".into()),
    );
    lb.b.set(
        bare,
        "VirtualServer.destination",
        scalar::IpAddr(ip("172.16.0.11")),
    );
    lb.b.edge(EdgeKind::HasVirtualServer, lb.f5, bare);
    let t = trace(&lb.b.g, &lb.client.to_string(), "172.16.0.11", None);
    assert!(t.stopped.contains("names no pool"), "{}", t.stopped);
}

#[test]
fn a_load_balancer_behind_another_stops_its_member_walk_and_says_so() {
    let mut lb = vip_estate(St::Automap);
    // f5-inner on the server switch answers for 10.50.0.40:443 with a pool of its own.
    let inner = lb.b.device("f5-inner");
    lb.b.set(
        inner,
        "Device.role",
        fathom_ir::generated::ir_types::DeviceRole::LoadBalancer,
    );
    let c = lb.b.chassis(inner);
    let p = lb.b.port(c, "1.1");
    lb.b.unit(inner, p, "1.1", Some((ip("10.50.0.30"), 24)), None);
    lb.b.cable(p, lb.sw[3]);
    let vs = lb.b.node(NodeKind::VirtualServer);
    lb.b.set(
        vs,
        "VirtualServer.name",
        scalar::Identifier("inner-443".into()),
    );
    lb.b.set(
        vs,
        "VirtualServer.destination",
        scalar::IpAddr(ip("10.50.0.40")),
    );
    lb.b.set(vs, "VirtualServer.port", scalar::L4Port(443));
    lb.b.edge(EdgeKind::HasVirtualServer, inner, vs);
    let pool = lb.b.node(NodeKind::LbPool);
    lb.b.set(pool, "LbPool.name", scalar::Identifier("inner".into()));
    lb.b.edge(EdgeKind::HasLbPool, inner, pool);
    lb.b.edge(EdgeKind::UsesPool, vs, pool);
    let m = lb.b.node(NodeKind::LbPoolMember);
    lb.b.set(m, "LbPoolMember.address", scalar::IpAddr(ip("10.50.0.22")));
    lb.b.edge(EdgeKind::HasPoolMember, pool, m);
    lb.member("10.50.0.40");

    let t = lb.trace();
    assert_eq!(t.members.len(), 3);
    let chained = t
        .members
        .iter()
        .find(|m| m.label.starts_with("10.50.0.40"))
        .expect("the inner virtual address is a member");
    assert!(
        chained.to.stopped.contains("behind another"),
        "{}",
        chained.to.stopped
    );
    assert!(
        chained.to.hops.iter().any(|h| h.title == "f5-inner"),
        "the walk reaches f5-inner before it stops"
    );
    for m in &t.members {
        assert!(
            m.to.members.is_empty() && m.back.members.is_empty(),
            "{}",
            m.label
        );
    }
}

#[test]
fn a_large_pool_walks_each_member_once() {
    let mut lb = vip_estate(St::Automap);
    for i in 1..=198u32 {
        lb.member(&format!("10.60.{}.{}", i / 250, i % 250 + 1));
    }
    let t = lb.trace();
    assert_eq!(t.members.len(), 200);
    assert!(t
        .members
        .iter()
        .all(|m| m.to.members.is_empty() && m.back.members.is_empty()));
    let arrived = t.members.iter().filter(|m| m.to.stopped.is_empty()).count();
    assert_eq!(
        arrived, 2,
        "web-1 and web-2 arrive; the rest are not in the design"
    );
}

// ---- NetBird: groups, policies, resources, routing peers and proxy services (ADR-0113) ----
//
// laptop (group staff) -> nas 192.168.1.20, a resource `lan` 192.168.1.0/24 (group servers)
// reached through the routing peer pi. A policy staff -> servers allows TCP 22.

struct Nb {
    t: Tailnet,
    staff: NodeId,
    servers: NodeId,
    lan: NodeId,
}

impl B {
    fn nb_node(&mut self, kind: NodeKind, f: &[(&str, scalar::Text)]) -> NodeId {
        let n = self.node(kind);
        for (k, v) in f {
            self.set(n, k, v.clone());
        }
        n
    }

    fn nb_link(&mut self, kind: EdgeKind, from: NodeId, to: NodeId) -> fathom_graph::EdgeId {
        self.edge(kind, from, to)
    }
}

fn txt(s: &str) -> scalar::Text {
    scalar::Text(s.to_owned())
}

fn netbird() -> Nb {
    netbird_with(true, true)
}

fn netbird_with(laptop_grouped: bool, masquerade: bool) -> Nb {
    // A NetBird network offers the subnet as a resource, not by hand on the member.
    let mut t = tailnet_routes("netbird", "");
    let vpn = t.vpn;
    let (laptop, pi) = (t.laptop, t.pi);
    let b = &mut t.b;
    let staff = b.nb_node(
        NodeKind::OverlayGroup,
        &[("OverlayGroup.name", txt("staff"))],
    );
    let servers = b.nb_node(
        NodeKind::OverlayGroup,
        &[("OverlayGroup.name", txt("servers"))],
    );
    let lan = b.nb_node(
        NodeKind::OverlayResource,
        &[
            ("OverlayResource.name", txt("lan")),
            ("OverlayResource.address", txt("192.168.1.0/24")),
        ],
    );
    for g in [staff, servers] {
        b.nb_link(EdgeKind::HasOverlayGroup, vpn, g);
    }
    b.nb_link(EdgeKind::HasOverlayResource, vpn, lan);
    if laptop_grouped {
        b.nb_link(EdgeKind::InOverlayGroup, staff, laptop);
    }
    b.nb_link(EdgeKind::InOverlayGroup, servers, lan);
    let e = b.nb_link(EdgeKind::RoutedBy, lan, pi);
    b.g.set_field(ElementId::Edge(e), fk("RoutedBy.metric"), 100u16, prov())
        .unwrap();
    b.g.set_field(
        ElementId::Edge(e),
        fk("RoutedBy.masquerade"),
        masquerade,
        prov2(),
    )
    .unwrap();
    let pol = b.nb_node(
        NodeKind::OverlayPolicy,
        &[("OverlayPolicy.name", txt("staff-ssh"))],
    );
    b.set(
        pol,
        "OverlayPolicy.protocol",
        fathom_ir::generated::ir_types::OverlayPolicyProtocol::Tcp,
    );
    b.set(pol, "OverlayPolicy.ports", txt("22\n8000-8100"));
    b.nb_link(EdgeKind::HasOverlayPolicy, vpn, pol);
    b.nb_link(EdgeKind::PolicyFrom, pol, staff);
    b.nb_link(EdgeKind::PolicyTo, pol, servers);
    Nb {
        t,
        staff,
        servers,
        lan,
    }
}

fn prov2() -> ProvenanceRecord {
    ProvenanceRecord {
        id: ProvenanceId(Ulid::from_parts(TS0, 9003).unwrap()),
        ..prov()
    }
}

fn tcp(port: u16) -> Option<Flow> {
    Some(Flow { protocol: 6, port })
}

#[test]
fn a_netbird_policy_that_allows_the_flow_is_named_with_the_routing_peer_and_masquerade() {
    let n = netbird();
    let t = trace(&n.t.b.g, &n.t.laptop.to_string(), "192.168.1.20", tcp(22));
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    let vpn = t.hops.iter().find(|h| h.kind == "tunnel").unwrap();
    let all = vpn.detail.join(" | ");
    assert!(
        all.contains("policy staff-ssh allows TCP 22, 8000-8100 from staff to servers"),
        "{all}"
    );
    assert!(all.contains("routing peer pi, metric 100"), "{all}");
    assert!(
        all.contains("masquerade is on: the target sees pi's LAN address instead of 100.64.0.2"),
        "{all}"
    );
    assert_eq!(t.hops.last().unwrap().title, "nas");
}

#[test]
fn a_port_range_in_a_netbird_policy_matches() {
    let n = netbird();
    let t = trace(&n.t.b.g, &n.t.laptop.to_string(), "192.168.1.20", tcp(8050));
    assert!(t.stopped.is_empty(), "{}", t.stopped);
}

#[test]
fn a_flow_no_netbird_policy_allows_stops_and_says_one_may_be_missing() {
    let n = netbird();
    let t = trace(&n.t.b.g, &n.t.laptop.to_string(), "192.168.1.20", tcp(443));
    assert!(
        t.stopped.contains(
            "no policy in the design allows staff to servers for this flow; NetBird allows nothing until a policy does, so either one is missing from the design or the flow is blocked"
        ),
        "{}",
        t.stopped
    );
}

#[test]
fn a_source_in_no_group_is_not_guessed() {
    let n = netbird_with(false, true);
    let t = trace(&n.t.b.g, &n.t.laptop.to_string(), "192.168.1.20", tcp(22));
    assert!(
        t.stopped
            .contains("laptop is in no group of home in the design"),
        "{}",
        t.stopped
    );
}

#[test]
fn masquerade_off_says_the_target_needs_a_return_route() {
    let n = netbird_with(true, false);
    let t = trace(&n.t.b.g, &n.t.laptop.to_string(), "192.168.1.20", tcp(22));
    let vpn = t.hops.iter().find(|h| h.kind == "tunnel").unwrap();
    assert!(
        vpn.detail.iter().any(|d| d.contains(
            "masquerade is off: the target sees 100.64.0.2, so its network needs a return route for 100.64.0.0/10"
        )),
        "{:?}",
        vpn.detail
    );
}

#[test]
fn the_lower_metric_routing_peer_carries_the_flow() {
    let mut n = netbird();
    let pi2 = n.t.b.device("pi-2");
    let vpn = n.t.vpn;
    n.t.b.member(vpn, pi2, Some("100.64.0.3"), "");
    let e = n.t.b.edge(EdgeKind::RoutedBy, n.lan, pi2);
    n.t.b
        .g
        .set_field(ElementId::Edge(e), fk("RoutedBy.metric"), 50u16, prov())
        .unwrap();
    let t = trace(&n.t.b.g, &n.t.laptop.to_string(), "192.168.1.20", tcp(22));
    // pi-2 has the lower metric but no route to the nas, so the trace stops there, not at pi.
    let vpn_hop = t.hops.iter().find(|h| h.kind == "tunnel").unwrap();
    assert!(
        vpn_hop
            .detail
            .iter()
            .any(|d| d.contains("routing peer pi-2, metric 50 (lowest of 2)")),
        "{:?}",
        vpn_hop.detail
    );
}

#[test]
fn a_service_with_no_sign_in_is_said_to_be_public() {
    let mut n = netbird();
    let vpn = n.t.vpn;
    let svc = n.t.b.nb_node(
        NodeKind::OverlayService,
        &[
            ("OverlayService.name", txt("wiki")),
            ("OverlayService.domain", txt("wiki.example.test")),
        ],
    );
    n.t.b.set(
        svc,
        "OverlayService.mode",
        fathom_ir::generated::ir_types::OverlayServiceMode::Http,
    );
    n.t.b.nb_link(EdgeKind::HasOverlayService, vpn, svc);
    n.t.b.nb_link(EdgeKind::ServiceTarget, svc, n.lan);
    let t = trace(&n.t.b.g, &n.t.laptop.to_string(), "192.168.1.20", tcp(22));
    let vpn_hop = t.hops.iter().find(|h| h.kind == "tunnel").unwrap();
    assert!(
        vpn_hop.detail.iter().any(|d| d.contains(
            "published by NetBird's reverse proxy as wiki.example.test (http: TLS ends at the proxy); no sign-in is on: the service is public"
        )),
        "{:?}",
        vpn_hop.detail
    );
    let _ = (n.staff, n.servers);
}

#[test]
fn a_link_a_header_or_a_restriction_keeps_a_service_from_being_called_public() {
    // Schema 0.58 (ADR-0114): what a read of NetBird sets besides SSO, a password and a PIN.
    for (flag, expect) in [
        ("OverlayService.link_on", "sign-in on: a shared link"),
        ("OverlayService.header_on", "sign-in on: a header value"),
        (
            "OverlayService.restricted_on",
            "no sign-in is on, but access is restricted (to addresses or countries, or to NetBird only)",
        ),
    ] {
        let mut n = netbird();
        let vpn = n.t.vpn;
        let svc = n.t.b.nb_node(
            NodeKind::OverlayService,
            &[
                ("OverlayService.name", txt("wiki")),
                ("OverlayService.domain", txt("wiki.example.test")),
            ],
        );
        n.t.b.set(
            svc,
            "OverlayService.mode",
            fathom_ir::generated::ir_types::OverlayServiceMode::Http,
        );
        n.t.b.set(svc, flag, true);
        n.t.b.nb_link(EdgeKind::HasOverlayService, vpn, svc);
        n.t.b.nb_link(EdgeKind::ServiceTarget, svc, n.lan);
        let t = trace(&n.t.b.g, &n.t.laptop.to_string(), "192.168.1.20", tcp(22));
        let vpn_hop = t.hops.iter().find(|h| h.kind == "tunnel").unwrap();
        assert!(
            vpn_hop.detail.iter().any(|d| d.contains(expect)),
            "{flag}: {:?}",
            vpn_hop.detail
        );
        assert!(
            !vpn_hop.detail.iter().any(|d| d.contains("the service is public")),
            "{flag}: {:?}",
            vpn_hop.detail
        );
    }
}

#[test]
fn a_netbird_network_with_no_policy_is_traced_as_before() {
    let t0 = tailnet("netbird");
    let t = trace(&t0.b.g, &t0.laptop.to_string(), "192.168.1.20", None);
    assert!(t.stopped.is_empty(), "{}", t.stopped);
    let vpn = t.hops.iter().find(|h| h.kind == "tunnel").unwrap();
    assert_eq!(vpn.title, "NetBird home");
    assert!(!vpn.detail.iter().any(|d| d.contains("policy")));
}
