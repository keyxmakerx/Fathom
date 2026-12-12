//! MOD-4 over what MOD-9 reads: a real OPNsense `config.xml` pasted through the
//! reader and welded into a graph, then read the way an AI app reads it, at every
//! subset of the three levels. Firewall rules, NAT and static routes bring a great
//! deal of the estate with them, so none of their names, descriptions, addresses
//! or ports may be in any reading. No database: `reading` is a function of the
//! graph and the levels.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use fathom_graph::{Actor, BatchId, Graph, Timestamp, UserId};
use fathom_id::Ulid;
use fathom_ingest::dict::Dictionary;
use fathom_ir::generated::ir_types::NodeKind;
use fathom_ir::scalar::PlatformId;
use fathom_server::ai_reading::{reading, Tier, KEPT_FROM_AI};
use fathom_weld::{apply_new_device, Manifest};

const TS: u64 = 1_786_147_200_000;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate lives two levels under the repo root")
        .to_path_buf()
}

fn pasted() -> Graph {
    let root = repo_root();
    let dict = Dictionary::load_platform(&root, "opnsense").expect("opnsense dictionary loads");
    let xml = std::fs::read(root.join("corpus/dict/opnsense/samples/config-xml-full.xml"))
        .expect("the sample is checked in");
    let read = fathom_ingest::xml::ingest_xml(&xml, &dict).expect("within the caps");
    let mut graph = Graph::new();
    let manifest = Manifest {
        at: Timestamp(TS),
        entropy: 0x2026,
        actor: Actor::User(UserId(Ulid::from_parts(TS, 1).expect("in range"))),
        batch: BatchId(Ulid::from_parts(TS, 2).expect("in range")),
        label: "Paste opnsense config",
        platform: PlatformId("opnsense".to_owned()),
    };
    apply_new_device(&mut graph, &read, &manifest).expect("the paste welds");
    graph
}

fn count(graph: &Graph, kind: NodeKind) -> usize {
    graph
        .to_snapshot()
        .expect("a snapshot")
        .nodes
        .iter()
        .filter(|n| n.id.kind == kind && n.absent_since.is_none())
        .count()
}

/// Everything the paste read that the policy keeps from AI apps, by a value that
/// is only in it: each rule's name and words, the translated addresses and ports,
/// the route's destination and next hop, the sets' names.
const NEEDLES: [&str; 22] = [
    "5a17c0de",
    "Legacy: LAN to anywhere",
    "IoT cannot reach the LAN",
    "Default allow LAN to any rule",
    "WireGuard in",
    "switched off",
    "203.0.113.5",
    "203.0.113.6",
    "203.0.113.50",
    "192.168.1.10",
    "192.168.1.20",
    "2001:db8:abcd",
    "8443",
    "51820",
    "port-forward",
    "snatrules",
    "onetoone",
    "172.16.0.0",
    "198.51.100.1",
    "10.10.10.254",
    "2001:db8:77",
    "2001:db8:10::fe",
];

#[test]
fn the_paste_made_the_kinds_the_policy_keeps_from_ai_apps() {
    let graph = pasted();
    for kind in [
        NodeKind::PolicySet,
        NodeKind::SecurityPolicy,
        NodeKind::NatRuleSet,
        NodeKind::NatRule,
        NodeKind::NatPool,
        NodeKind::StaticRoute,
        NodeKind::Address,
    ] {
        assert!(count(&graph, kind) > 0, "the paste made no {kind:?}");
    }
    for kind in [
        NodeKind::PolicySet,
        NodeKind::SecurityPolicy,
        NodeKind::NatRuleSet,
        NodeKind::NatRule,
        NodeKind::NatPool,
    ] {
        assert!(KEPT_FROM_AI.contains(&kind), "{kind:?} is not kept from AI");
    }
}

#[test]
fn no_firewall_rule_nat_or_route_is_in_any_reading() {
    let graph = pasted();
    let tiers = Tier::ALL;
    let mut seen = 0;
    for mask in 0u8..8 {
        let set: BTreeSet<Tier> = tiers
            .iter()
            .enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, t)| *t)
            .collect();
        let out = reading(&graph, &set).expect("a reading");
        let text = String::from_utf8(out.document.to_canonical_bytes()).expect("utf-8");
        assert!(text.contains("granite"), "the device is the layout: {text}");
        for needle in NEEDLES {
            assert!(
                !text.contains(needle),
                "{needle:?} is in the reading at {set:?}"
            );
        }
        seen += 1;
    }
    assert_eq!(seen, 8, "every subset of the three levels");
}

/// The other half, so the test above cannot pass by reading nothing: at the
/// addresses level the interface addresses the paste made are in the reading.
#[test]
fn the_interface_addresses_are_read_at_the_addresses_level() {
    let graph = pasted();
    let set: BTreeSet<Tier> = [Tier::Layout, Tier::Addresses].into_iter().collect();
    let out = reading(&graph, &set).expect("a reading");
    let text = String::from_utf8(out.document.to_canonical_bytes()).expect("utf-8");
    assert!(text.contains("192.168.1.1/24"), "{text}");
    let layout: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
    let out = reading(&graph, &layout).expect("a reading");
    let text = String::from_utf8(out.document.to_canonical_bytes()).expect("utf-8");
    assert!(!text.contains("192.168.1.1/24"), "{text}");
}

/// MOD-12: the DNS servers the paste made (Unbound and dnsmasq on the firewall) and Unbound's
/// forwarders for every name are read at the addresses level, not at layout; the forwards for one
/// domain, which the paste does not read, are in no reading.
#[test]
fn the_dns_servers_and_forwarders_are_read_at_the_addresses_level() {
    let graph = pasted();
    assert_eq!(count(&graph, NodeKind::DnsServer), 2);
    let read = |tiers: &[Tier]| {
        let set: BTreeSet<Tier> = tiers.iter().copied().collect();
        let out = reading(&graph, &set).expect("a reading");
        String::from_utf8(out.document.to_canonical_bytes()).expect("utf-8")
    };
    let layout = read(&[Tier::Layout]);
    for word in ["unbound", "dnsmasq", "1.1.1.1", "9.9.9.9", "HasDnsServer"] {
        assert!(!layout.contains(word), "{word} is in the layout reading");
    }
    let addresses = read(&[Tier::Layout, Tier::Addresses]);
    for word in [
        "\"software\":\"unbound\"",
        "\"software\":\"dnsmasq\"",
        "\"forwarders\":[\"1.1.1.1\",\"9.9.9.9\"]",
        "\"HasDnsServer\"",
    ] {
        assert!(addresses.contains(word), "{word} missing: {addresses}");
    }
    for tiers in [
        &[Tier::Layout][..],
        &[Tier::Layout, Tier::Addresses],
        &[Tier::Layout, Tier::Addresses, Tier::Notes],
    ] {
        let text = read(tiers);
        for gone in [
            "192.0.2.53",
            "192.0.2.54",
            "203.0.113.77",
            "corp.example",
            "lab.example",
            "cloudflare-dns.com",
        ] {
            assert!(!text.contains(gone), "{gone} is in a reading at {tiers:?}");
        }
    }
}
