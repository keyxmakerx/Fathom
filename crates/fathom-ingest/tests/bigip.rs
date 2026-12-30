//! `corpus/dict/bigip/` through `crates/fathom-ingest/src/bigip.rs`: an F5 BIG-IP's `tmsh list`
//! output in, interfaces, VLANs, self IPs, static routes, pools, members and virtual servers out,
//! and no credential anywhere in what comes back.
//!
//! The paste is SYNTHETIC (`tests/fixtures/bigip-synthetic.conf`): no real BIG-IP config could be
//! shared (F5-4, 2026-12-19), so it is written from F5's tmsh reference 17.0.0, and its shape is
//! unreviewed (corpus/dict/README-bigip.md). CLAUDE.md rule 2: the credentials in it come twice,
//! as tmsh prints them encrypted (`$M$…`, `$6$…`) and, below, as short clear values a person types
//! at a prompt or a device takes, which trip no shape detector, so only the keyword catches them.

use std::path::{Path, PathBuf};

use fathom_ingest::bigip::{ingest_bigip, looks_like_bigip};
use fathom_ingest::blockcfg::{looks_like_eos, looks_like_tplink, looks_like_unifi};
use fathom_ingest::dict::Dictionary;
use fathom_ingest::frame::LineOutcome;
use fathom_ingest::IngestOutput;
use fathom_ir::generated::ir_types::{EdgeKind, NodeKind};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate lives two levels under the repo root")
        .to_path_buf()
}

fn config() -> String {
    std::fs::read_to_string(
        repo_root().join("crates/fathom-ingest/tests/fixtures/bigip-synthetic.conf"),
    )
    .expect("the sample ships")
}

fn read(paste: &str) -> IngestOutput {
    let dict =
        Dictionary::load_platform(&repo_root(), "bigip").expect("the bigip dictionary loads");
    ingest_bigip(paste.as_bytes(), &dict).expect("within the caps")
}

/// Whether any piece of `secret` was stored: in the capture or in the graph.
fn holds(out: &IngestOutput, secret: &str) -> bool {
    out.capture.text().contains(secret) || format!("{:?}", out.fragment).contains(secret)
}

/// Every credential in the sample, by a piece of it no marker or kept word contains.
const SECRETS: [&str; 20] = [
    "Qm9ndXNSYWRpdXNTZWNyZXQ", // auth radius-server secret
    "U3ludGhldGljVGFjYWNz",    // auth tacacs secret
    "U3ludGhMZGFwQmluZA",      // auth ldap bind-pw
    "Rk3vQm1x",                // auth user admin: the hash's salt
    "Y2l0aGlzaXNub3Rh",        // and its hash
    "pQ7wN2zA",
    "c2Vjb25kZmFrZWhh",
    "U3ludGhNb25pdG9y",         // ltm monitor http password
    "U3ludGhQYXNzcGhyYXNl",     // client-ssl cert-key-chain passphrase
    "YWRtaW46cGFzc3dvcmQ",      // inside an iRule
    "U3ludGhQc2tFbmNyeXB0ZWQ",  // ike-peer preshared-key-encrypted
    "K3yFtpPw",                 // a password inside a key's source-path URL
    "U3ludGhLZXlQYXNzcGhyYXNl", // ssl-key passphrase
    "U3ludGhTbXRwUGFzcw",       // smtp-server password
    "Lab-RO-2026",              // snmp community-name
    "U3ludGhUcmFwQXV0aA",       // snmp v3 trap auth-password
    "U3ludGhUcmFwUHJpdg",       // and privacy-password
    "Trap-C0mm",                // snmp v2c trap community
    "U3ludGhVc2VyQXV0aA",       // snmp user auth-password
    "U3ludGhVc2VyUHJpdg",       // and privacy-password
];

fn names(out: &IngestOutput, kind: NodeKind) -> Vec<String> {
    out.fragment
        .nodes
        .iter()
        .filter(|n| n.kind == kind)
        .map(|n| format!("{:?}", n.fields))
        .collect()
}

fn index_of(out: &IngestOutput, kind: NodeKind, has: &str) -> u32 {
    out.fragment
        .nodes
        .iter()
        .position(|n| n.kind == kind && format!("{:?}", n.fields).contains(has))
        .unwrap_or_else(|| panic!("no {kind:?} with {has}")) as u32
}

fn edge(out: &IngestOutput, kind: EdgeKind, from: u32, to: u32) -> bool {
    out.fragment
        .edges
        .iter()
        .any(|e| e.kind == kind && e.from.0 == from && e.to.0 == to)
}

/// The unit a node owns.
fn unit_of(out: &IngestOutput, owner: u32) -> u32 {
    out.fragment
        .nodes
        .iter()
        .position(|n| n.kind == NodeKind::LogicalUnit && n.owner.map(|o| o.0) == Some(owner))
        .unwrap_or_else(|| panic!("node {owner} has no unit")) as u32
}

#[test]
fn the_sniff_takes_bigip_and_nothing_else() {
    let paste = config();
    assert!(looks_like_bigip(paste.as_bytes()));
    assert!(!looks_like_eos(paste.as_bytes()));
    assert!(!looks_like_tplink(paste.as_bytes()));
    assert!(!looks_like_unifi(paste.as_bytes()));
    // One object is enough, with no version line: what `list ltm virtual` prints.
    assert!(looks_like_bigip(
        b"ltm virtual vs_web {\n    destination 203.0.113.10:80\n}\n"
    ));
    // Junos in curly-brace form opens blocks with one word; an EOS config has no braces.
    let junos =
        "system {\n    host-name r1;\n}\ninterfaces {\n    ge-0/0/0 {\n        unit 0;\n    }\n}\n";
    assert!(!looks_like_bigip(junos.as_bytes()));
    let eos = "hostname leaf1\n!\ninterface Ethernet1\n   ip address 10.0.0.1/31\n!\n";
    assert!(!looks_like_bigip(eos.as_bytes()));
    // An indented object is a property of something else, not a BIG-IP object.
    assert!(!looks_like_bigip(b"    ltm pool p {\n"));
}

#[test]
fn every_credential_in_the_sample_is_destroyed() {
    let out = read(&config());
    let text = out.capture.text();
    let all = format!("{text}\n{:?}", out.fragment);
    for secret in SECRETS {
        assert!(!all.contains(secret), "{secret:?} survived:\n{text}");
    }
    assert!(
        !text.contains("$M$"),
        "an encrypted value survived:\n{text}"
    );
    assert!(!text.contains("$6$"), "a password hash survived:\n{text}");
    // What is read, and what is merely not secret, stays.
    for kept in [
        "hostname bigip-r4600-a.example.net",
        "destination /Common/203.0.113.10:80",
        "address 10.1.20.11",
        "/Common/web2:http",
        "gw 203.0.113.1",
        "tag 4093",
    ] {
        assert!(text.contains(kept), "{kept} was destroyed:\n{text}");
    }
}

/// CLAUDE.md rule 2: each property F5 names a credential, holding a short clear value of the kind
/// a person types (`modify … password X` at the prompt, a two-letter community), in the nesting
/// the sample uses. None trips a shape detector, so only the keyword can catch it.
#[test]
fn short_clear_credentials_are_destroyed_by_their_keyword() {
    let cases: [(&str, &str); 22] = [
        ("auth user u1 {\n    encrypted-password Ab12\n}\n", "Ab12"),
        ("auth user u1 {\n    password Ab12\n}\n", "Ab12"),
        ("auth radius-server r1 {\n    secret Ab12\n    server 10.9.0.20\n}\n", "Ab12"),
        ("auth tacacs t1 {\n    secret Ab12\n}\n", "Ab12"),
        ("auth ldap l1 {\n    bind-pw Ab12\n}\n", "Ab12"),
        ("sys snmp {\n    communities {\n        c1 {\n            community-name pb\n        }\n    }\n}\n", "pb"),
        ("sys snmp {\n    users {\n        u1 {\n            auth-password Au12cd34\n            privacy-password Pr12cd34\n        }\n    }\n}\n", "12cd34"),
        ("sys snmp {\n    users {\n        u1 {\n            auth-password-encrypted Au12\n            privacy-password-encrypted Pr12\n        }\n    }\n}\n", "12"),
        ("sys snmp {\n    traps {\n        t1 {\n            community pb\n            host 10.9.0.31\n        }\n    }\n}\n", "pb"),
        ("sys snmp {\n    v2-traps {\n        t1 {\n            community pb\n        }\n    }\n}\n", "pb"),
        ("sys snmp {\n    trap-community pb\n}\n", "pb"),
        ("sys smtp-server s1 {\n    password Ab12\n}\n", "Ab12"),
        ("sys file ssl-key k.key {\n    passphrase Ab12\n}\n", "Ab12"),
        ("ltm profile client-ssl p1 {\n    cert-key-chain {\n        c1 {\n            passphrase Ab12\n        }\n    }\n}\n", "Ab12"),
        ("ltm profile client-ssl p1 {\n    proxy-ca-passphrase Ab12\n}\n", "Ab12"),
        ("ltm profile server-ssl p1 {\n    passphrase Ab12\n    c3d-ca-passphrase Cd34\n}\n", "Ab12"),
        ("ltm monitor http m1 {\n    password Ab12\n    username probe\n}\n", "Ab12"),
        ("ltm monitor radius m1 {\n    secret Ab12\n}\n", "Ab12"),
        ("net ipsec ike-peer p1 {\n    preshared-key Ab12\n}\n", "Ab12"),
        ("net ipsec ike-peer p1 {\n    my-cert-key-passphrase Ab12\n}\n", "Ab12"),
        // Typed at the prompt, and a quoted value with a space and a brace in it.
        ("root@(bigip1)(cfg-sync Standalone)(Active)(/Common)(tmos)# modify auth user ops1 password Ab12\n", "Ab12"),
        ("auth user u1 {\n    password \"Ab 1} 2\"\n}\n", "Ab 1"),
    ];
    for (paste, secret) in cases {
        let text = read(paste).capture.text().to_owned();
        assert!(!text.contains(secret), "{secret:?} survived:\n{text}");
    }
    let out = read("ltm profile server-ssl p1 {\n    c3d-ca-passphrase Cd34\n}\n");
    assert!(!out.capture.text().contains("Cd34"));
}

/// A value that runs past its line, a long credential line a terminal may have wrapped, and the
/// body of an iRule: each is destroyed whole, and the blocks after it still read.
#[test]
fn what_cannot_be_read_line_by_line_is_destroyed_and_the_rest_still_reads() {
    let paste = "\
auth user u1 {
    password \"Ab12
cd34\"
    shell none
}
sys snmp {
    users {
        u1 {
            auth-password Au12cd34Au12cd34Au12cd34Au12cd34Au12cd34Au12cd34Au12cd34Au
12cd34Wrapped
        }
    }
}
ltm rule r1 {
    when HTTP_REQUEST {
        set p \"Pw12\\}\"
    }
}
ltm pool after {
    members {
        10.1.20.11:80 {
            address 10.1.20.11
        }
    }
}
";
    let out = read(paste);
    let text = out.capture.text();
    for secret in ["Ab12", "cd34\"", "Au12cd34", "Wrapped", "Pw12"] {
        assert!(!text.contains(secret), "{secret:?} survived:\n{text}");
    }
    assert!(
        names(&out, NodeKind::LbPoolMember)
            .iter()
            .any(|m| m.contains("10.1.20.11")),
        "the pool after them reads:\n{text}"
    );
}

#[test]
fn the_device_its_interfaces_vlans_and_self_ips_are_read() {
    let out = read(&config());
    assert!(format!("{:?}", names(&out, NodeKind::Device)).contains("bigip-r4600-a.example.net"));
    let ifaces = names(&out, NodeKind::Interface).join(" ");
    for want in ["\"1.1\"", "\"1.2\"", "\"1.3\"", "self_internal"] {
        assert!(ifaces.contains(want), "{want} not read: {ifaces}");
    }
    // No description is kept from a BIG-IP paste (#524's ninth round).
    assert!(!ifaces.contains("uplink to edge"), "{ifaces}");
    assert!(!out.capture.text().contains("uplink to edge"));
    let disabled = index_of(&out, NodeKind::Interface, "\"1.3\"");
    assert!(format!("{:?}", out.fragment.nodes[disabled as usize].fields).contains("Bool(false)"));

    // 1.2 carries VLAN internal (tag 20); the self IP's unit routes it and holds 10.1.20.2/24.
    let internal = index_of(&out, NodeKind::Vlan, "\"internal\"");
    assert!(format!("{:?}", out.fragment.nodes[internal as usize].fields).contains("VlanId(20)"));
    let port = index_of(&out, NodeKind::Interface, "\"1.2\"");
    assert!(edge(
        &out,
        EdgeKind::VlanMember,
        unit_of(&out, port),
        internal
    ));
    let selfip = index_of(&out, NodeKind::Interface, "self_internal");
    let unit = unit_of(&out, selfip);
    assert!(edge(&out, EdgeKind::L3Interface, internal, unit));
    let addr = out
        .fragment
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Address && n.owner.map(|o| o.0) == Some(unit))
        .expect("the self IP's address");
    let fields = format!("{:?}", addr.fields);
    assert!(
        fields.contains("10.1.20.2") && fields.contains("Inet"),
        "{fields}"
    );
}

#[test]
fn an_ipv6_self_ip_is_an_inet6_address() {
    let out = read("net self s6 {\n    address 2001:db8:20::2/64\n    vlan internal\n}\n");
    let addr = names(&out, NodeKind::Address).join(" ");
    assert!(addr.contains("Inet6"), "{addr}");
}

#[test]
fn static_routes_are_read_by_name_and_a_default_is_every_address() {
    let out = read(&config());
    let routes = names(&out, NodeKind::StaticRoute).join("\n");
    assert!(
        routes.contains("addr: 0.0.0.0, len: 0") && routes.contains("203.0.113.1"),
        "{routes}"
    );
    assert!(
        routes.contains("addr: 10.50.0.0, len: 16") && routes.contains("10.1.20.1"),
        "{routes}"
    );
    assert_eq!(names(&out, NodeKind::StaticRoute).len(), 2);
}

#[test]
fn pools_members_and_virtual_servers_are_read() {
    let out = read(&config());
    let pools = names(&out, NodeKind::LbPool).join(" ");
    assert!(
        pools.contains("web_pool") && pools.contains("api_pool"),
        "{pools}"
    );
    // Four members, each by its address line; a service name is its port.
    let members = names(&out, NodeKind::LbPoolMember);
    assert_eq!(members.len(), 4, "{members:?}");
    let web = index_of(&out, NodeKind::LbPool, "web_pool");
    let web2 = out
        .fragment
        .nodes
        .iter()
        .find(|n| {
            n.kind == NodeKind::LbPoolMember && format!("{:?}", n.fields).contains("10.1.20.12")
        })
        .expect("web2");
    assert_eq!(web2.owner.map(|o| o.0), Some(web));
    assert!(
        format!("{:?}", web2.fields).contains("L4Port(80)"),
        "`web2:http` is port 80"
    );
    assert!(members
        .iter()
        .any(|m| m.contains("10.1.30.21") && m.contains("L4Port(443)")));

    let vs = |name: &str| {
        let at = index_of(&out, NodeKind::VirtualServer, &format!("\"{name}\""));
        (at, format!("{:?}", out.fragment.nodes[at as usize].fields))
    };
    let (web_vs, f) = vs("vs_web");
    assert!(
        f.contains("203.0.113.10") && f.contains("L4Port(80)") && f.contains("IpProtocol(6)"),
        "{f}"
    );
    assert!(f.contains("Automap"), "{f}");
    assert!(edge(&out, EdgeKind::UsesPool, web_vs, web));
    let (api_vs, f) = vs("vs_api");
    assert!(f.contains("SnatPool"), "{f}");
    let snat = index_of(&out, NodeKind::NatPool, "snat_out");
    assert!(edge(&out, EdgeKind::SnatFrom, api_vs, snat));
    let (_, f) = vs("vs_dns");
    assert!(
        f.contains("L4Port(53)") && f.contains("IpProtocol(17)") && f.contains("Bool(false)"),
        "{f}"
    );
    // `:any` and `ip-protocol any` leave the port and the protocol unsaid.
    let (_, f) = vs("vs_any");
    assert!(
        f.contains("203.0.113.13") && !f.contains("L4Port") && !f.contains("IpProtocol"),
        "{f}"
    );
    assert!(
        out.fragment.pending.is_empty(),
        "{:?}",
        out.fragment.pending
    );
}

/// A route domain (`%2`) is not read yet (#445): the member is not made up from half its address.
/// #445: a route domain is a routing instance (an EOS VRF's shape), named by its block; a self IP
/// and a route whose addresses say `%ID` are in it; `%0` is the default table. Written from F5's
/// tmsh reference 17.0.0 (`net route-domain`, `net self`, `net route`) and TMOS Routing
/// Administration 14.1.0 ("About route domain IDs"), read 2026-12-21: synthetic, as the README says.
const ROUTE_DOMAINS: &str = "\
net route-domain /Common/0 {
    id 0
    vlans {
        external
    }
}
net route-domain /Common/tenant-a {
    description \"Tenant A\"
    id 2
    strict enabled
    vlans {
        v20
    }
}
net self /Common/self-ext {
    address 203.0.113.2%0/24
    vlan external
}
net self /Common/self-v20 {
    address 10.1.20.2%2/24
    vlan v20
}
net self /Common/self-v30 {
    address 10.1.30.2%3/24
    vlan v30
}
net route /Common/tenant-a-default {
    gw 10.1.20.1%2
    network 0.0.0.0%2/0
}
net route /Common/default {
    gw 203.0.113.1
    network default
}
";

fn instance(out: &IngestOutput, has: &str) -> u32 {
    index_of(out, NodeKind::RoutingInstance, has)
}

#[test]
fn a_route_domain_is_a_routing_instance_and_its_addresses_are_in_it() {
    let out = read(ROUTE_DOMAINS);
    let instances = names(&out, NodeKind::RoutingInstance);
    // The default table (route domain 0, and every route with no `%`) and tenant-a by its
    // block's name. Route domain 3 has no block, so the address that names it is destroyed
    // (#539's check: only an id a kept block defines is read).
    assert_eq!(instances.len(), 2, "{instances:#?}");
    let tenant = instance(&out, "tenant-a");
    assert!(
        !out.capture.text().contains("10.1.30.2"),
        "{}",
        out.capture.text()
    );
    assert!(
        !instances.iter().any(|i| i.contains("\"0\"")),
        "{instances:#?}"
    );

    let v20 = unit_of(&out, index_of(&out, NodeKind::Interface, "self-v20"));
    let ext = unit_of(&out, index_of(&out, NodeKind::Interface, "self-ext"));
    assert!(edge(&out, EdgeKind::InRoutingInstance, v20, tenant));
    assert!(!out
        .fragment
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::InRoutingInstance && e.from.0 == ext));

    // Every address is read without its `%ID`.
    let addresses = names(&out, NodeKind::Address).join("\n");
    for a in ["10.1.20.2", "203.0.113.2"] {
        assert!(addresses.contains(a), "{a} in {addresses}");
    }
    assert!(!addresses.contains('%'), "{addresses}");

    // Tenant A's default route is tenant A's; the other is the default table's.
    let routes: Vec<_> = out
        .fragment
        .nodes
        .iter()
        .filter(|n| n.kind == NodeKind::StaticRoute)
        .collect();
    assert_eq!(routes.len(), 2, "{routes:#?}");
    let in_tenant: Vec<_> = routes
        .iter()
        .filter(|n| n.owner.map(|o| o.0) == Some(tenant))
        .collect();
    assert_eq!(in_tenant.len(), 1, "{routes:#?}");
    let route = format!("{:?}", in_tenant[0].fields);
    assert!(
        route.contains("10.1.20.1") && route.contains("len: 0"),
        "{route}"
    );
}

/// A pool member or a virtual server in a route domain is not read: neither kind can say which
/// table it is in yet, and an address read without its route domain could meet another table's
/// same address. Route domain 0 is the default table, so `%0` reads as no `%` at all.
#[test]
fn a_member_in_a_route_domain_is_left_unread_and_route_domain_0_is_read() {
    let out = read("ltm pool p {\n    members {\n        10.1.20.11%2:80 {\n            address 10.1.20.11%2\n        }\n    }\n}\n");
    assert!(names(&out, NodeKind::LbPoolMember).is_empty());
    assert!(out.ledger.lines.iter().any(|l| !matches!(
        l.outcome,
        LineOutcome::Bound { .. } | LineOutcome::Header { .. } | LineOutcome::Blank
    )));
    let out = read("ltm virtual vs2 {\n    destination 203.0.113.10%2:443\n}\n");
    assert!(!names(&out, NodeKind::VirtualServer)
        .join("")
        .contains("203.0.113.10"));

    let out = read("ltm pool p {\n    members {\n        10.1.20.11%0:80 {\n            address 10.1.20.11%0\n        }\n    }\n}\nltm virtual vs0 {\n    destination 203.0.113.10%0:443\n}\n");
    let member = names(&out, NodeKind::LbPoolMember).join("");
    assert!(
        member.contains("10.1.20.11") && member.contains("80"),
        "{member}"
    );
    assert!(names(&out, NodeKind::VirtualServer)
        .join("")
        .contains("203.0.113.10"));
}

/// Only an IPv4 address and a short id are split: an IPv6 `%` is also a zone, and F5's pages
/// give the form for IPv4 alone.
#[test]
fn only_an_ipv4_address_with_a_short_id_takes_a_route_domain() {
    let out = read("net self s6 {\n    address 2001:db8::2%2/64\n    vlan v20\n}\nnet self s9 {\n    address 10.1.20.9%123456/24\n    vlan v20\n}\n");
    assert!(names(&out, NodeKind::RoutingInstance).is_empty());
    assert!(names(&out, NodeKind::Address).is_empty());
}

/// #444: one unit of an HA pair, as `list cm device-group`, `list cm traffic-group` and `list net
/// self` would print it. Synthetic, written from the tmsh reference 17.0.0 (`cm device-group`,
/// `cm traffic-group`, `net self`) and DSC 14.0 "Managing Failover", read 2026-12-21.
const HA_UNIT: &str = "\
sys global-settings {
    hostname bigip-a.example.net
}
cm device /Common/bigip-a.example.net {
    failover-state active
    self-device true
}
cm device-group /Common/device_trust_group {
    devices {
        /Common/bigip-a.example.net { }
    }
}
cm device-group /Common/lb-pair1 {
    devices {
        /Common/bigip-a.example.net { }
        /Common/bigip-b.example.net { }
    }
    network-failover enabled
    type sync-failover
}
cm traffic-group /Common/traffic-group-1 {
    auto-failback-enabled disabled
    ha-order { /Common/bigip-a.example.net /Common/bigip-b.example.net }
    unit-id 1
}
cm traffic-group /Common/traffic-group-local-only {
    unit-id 0
}
net vlan /Common/internal {
    tag 20
}
net self /Common/self_a {
    address 10.20.0.11/24
    traffic-group /Common/traffic-group-local-only
    vlan internal
}
net self /Common/self_float {
    address 10.20.0.10/24
    traffic-group /Common/traffic-group-1
    vlan internal
}
";

#[test]
fn a_traffic_group_is_a_redundancy_group_and_a_floating_self_ip_floats_in_it() {
    let out = read(HA_UNIT);
    // The sync-failover group names the device; the trust group, sync-only, does not.
    let device = names(&out, NodeKind::Device).join("\n");
    assert!(device.contains("lb-pair1"), "{device}");
    assert!(!device.contains("device_trust_group"), "{device}");

    // traffic-group-1 is a group, numbered by its unit-id; traffic-group-local-only is none.
    let groups = names(&out, NodeKind::RedundancyGroup);
    assert_eq!(groups.len(), 1, "{groups:#?}");
    let group = index_of(&out, NodeKind::RedundancyGroup, "traffic-group-1");
    assert!(groups[0].contains("U8(1)"), "{groups:#?}");
    assert!(
        groups[0].contains("Bool(false)"),
        "auto-failback disabled: {groups:#?}"
    );

    let floating = unit_of(&out, index_of(&out, NodeKind::Interface, "self_float"));
    let fixed = unit_of(&out, index_of(&out, NodeKind::Interface, "self_a"));
    assert!(edge(&out, EdgeKind::FloatsIn, floating, group));
    assert!(!out
        .fragment
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::FloatsIn && e.from.0 == fixed));
    // Which unit is active is state, not config: nothing reads it.
    let read_in = format!("{:?}", out.fragment.nodes);
    assert!(!read_in.contains("active"), "{read_in}");
    let addresses = names(&out, NodeKind::Address).join("\n");
    assert!(addresses.contains("10.20.0.10") && addresses.contains("10.20.0.11"));
}

/// The security round on #540: under traffic-group-local-only, whose lines bind no field, a value
/// was a bare capture kept as a name. Since #540's final check a line is kept only when the
/// binder used it, so these lines, which nothing reads, are destroyed whatever they say.
#[test]
fn local_only_values_are_kept_only_in_their_types() {
    let out = read("cm traffic-group /Common/traffic-group-local-only {\n    unit-id S3cretPw99\n    auto-failback-enabled S3cretPw99\n}\n");
    assert!(!holds(&out, "S3cretPw99"), "{}", out.capture.text());
    let out = read("cm traffic-group /Common/traffic-group-local-only {\n    unit-id 0\n    auto-failback-enabled disabled\n}\n");
    let text = out.capture.text();
    assert!(
        !text.contains("unit-id 0") && !text.contains("auto-failback-enabled disabled"),
        "{text}"
    );
    assert!(names(&out, NodeKind::RedundancyGroup).is_empty());
}

/// The security round on #540: a self IP that names two traffic groups gave its unit two
/// `FloatsIn` edges, where the schema allows one. The first stands. Since #540's final check a
/// key that takes one value, said again on a later line of the same object, is destroyed
/// whatever it names: tmsh prints a self IP's traffic group once.
#[test]
fn a_second_traffic_group_on_one_self_ip_gives_no_second_edge() {
    let out = read("cm traffic-group /Common/traffic-group-1 {\n    unit-id 1\n}\ncm traffic-group /Common/traffic-group-2 {\n    unit-id 2\n}\nnet self /Common/self_float {\n    address 10.20.0.10/24\n    traffic-group /Common/traffic-group-1\n    traffic-group /Common/traffic-group-2\n}\n");
    let floats = out
        .fragment
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::FloatsIn)
        .count();
    assert_eq!(floats, 1, "{:?}", out.fragment.edges);
    let unit = unit_of(&out, index_of(&out, NodeKind::Interface, "self_float"));
    let first = index_of(&out, NodeKind::RedundancyGroup, "traffic-group-1");
    assert!(edge(&out, EdgeKind::FloatsIn, unit, first));
    let text = out.capture.text();
    assert!(
        text.contains("traffic-group /Common/traffic-group-1\n"),
        "{text}"
    );
    assert!(!text.contains("traffic-group-2\n"), "{text}");
    // Whichever order: the undefined name is not kept, and the defined one, said second, is not
    // read either. The unit floats in no group rather than in one a hand-edited paste may have
    // put there.
    let out = read("cm traffic-group /Common/traffic-group-1 {\n    unit-id 1\n}\nnet self /Common/self_float {\n    traffic-group S3cretPw99\n    traffic-group /Common/traffic-group-1\n}\n");
    assert!(!holds(&out, "S3cretPw99"), "{}", out.capture.text());
    assert!(!out
        .fragment
        .edges
        .iter()
        .any(|e| e.kind == EdgeKind::FloatsIn));
    // Nor with more after the name, which its entry does not read: the whole line is destroyed,
    // the name too.
    let out = read("cm traffic-group /Common/traffic-group-1 {\n    unit-id 1\n}\nnet self /Common/self_float {\n    traffic-group traffic-group-1\n    traffic-group S3cretPw99 x\n}\n");
    assert!(!holds(&out, "S3cretPw99"), "{}", out.capture.text());
    // A second that names a group the paste never defines is not read either.
    let out = read("cm traffic-group /Common/traffic-group-1 {\n    unit-id 1\n}\nnet self /Common/self_float {\n    traffic-group /Common/traffic-group-1\n    traffic-group S3cretPw99\n}\n");
    assert!(!holds(&out, "S3cretPw99"), "{}", out.capture.text());
    assert!(
        out.fragment.pending.is_empty(),
        "{:?}",
        out.fragment.pending
    );
    // #540's final check: a first one not kept, for its quotes, still comes first, so the one
    // after it is not taken for the first and kept.
    for second in ["traffic-group S3cretPw99 x", "traffic-group S3cretPw99"] {
        let out = read(&format!("cm traffic-group /Common/traffic-group-1 {{\n    unit-id 1\n}}\nnet self /Common/self_float {{\n    traffic-group \"traffic-group-1\"\n    {second}\n}}\n"));
        assert!(
            !holds(&out, "S3cretPw99"),
            "{second}: {}",
            out.capture.text()
        );
    }
    // Nor a third that names the same group as the second.
    let out = read("net self /Common/self_float {\n    traffic-group g1\n    traffic-group S3cretPw99\n    traffic-group S3cretPw99\n}\n");
    assert!(!holds(&out, "S3cretPw99"), "{}", out.capture.text());
}

/// The generator on main at b2b5e592 (seed 1797971350735088162): the paste twice over, each copy
/// with a `net self` block repeated, its second copy naming a defined traffic group and then the
/// password. The second paste's second group repeated the first paste's, so it was folded into
/// that edge and its line kept. Past a bound of one, a repeat is not folded now: every line past
/// the first group is destroyed, in every copy.
#[test]
fn a_repeated_self_block_keeps_no_second_traffic_group() {
    let once = "cm traffic-group /Common/tg19 {\n    unit-id 5\n}\nnet self /Common/f19 {\n    address 10.4.19.2/24\n    traffic-group /Common/tg19\n}\nnet self /Common/f19 {\n    traffic-group /Common/tg19\n    traffic-group Sq7k.X6.AXBVyeZp4w\n}\n";
    for paste in [once.to_owned(), once.repeat(2), once.repeat(3)] {
        let out = read(&paste);
        assert!(!holds(&out, "Sq7k"), "{}", out.capture.text());
        let text = out.capture.text();
        assert!(text.contains("traffic-group /Common/tg19"), "{text}");
    }
}

/// #560, from the director's security round on #559: three hand-made shapes that still kept a
/// second traffic group. A repeat on the same line, a first line destroyed as a long line's
/// wrapped rest, and an object named once quoted and once not each count as the key said again.
#[test]
fn issue_560s_second_lines_are_destroyed() {
    let secret = "Pw9Z.k2vXq7";
    let long = "x".repeat(120);
    let pastes = [
        // 1. Both on one line.
        format!("net self /Common/s1 {{\n    address 10.0.0.2/24\n    traffic-group {{ }} traffic-group {secret}\n}}\n"),
        format!("net self /Common/s1 {{ address 10.0.0.2/24 traffic-group traffic-group-local-only traffic-group {secret} }}\n"),
        // 2. A long password line, whose next line is destroyed as its wrapped rest.
        format!("net self /Common/s1 {{\n    address 10.0.0.2/24\n    password {long}\n    traffic-group traffic-group-local-only\n    traffic-group {secret}\n}}\n"),
        format!("net self /Common/s1 {{\n    address 10.0.0.2/24\n    description \"{long}\"\ntraffic-group traffic-group-local-only\n    traffic-group {secret}\n}}\n"),
        // 3. The object named quoted, then not.
        format!("net self \"/Common/f\" {{\n    address 10.0.0.2/24\n    traffic-group traffic-group-local-only\n}}\nnet self /Common/f {{\n    traffic-group {secret}\n}}\n"),
        format!("net self /Common/f {{\n    address 10.0.0.2/24\n    traffic-group traffic-group-local-only\n}}\nnet self \"/Common/f\" {{\n    traffic-group {secret}\n}}\n"),
    ];
    for paste in &pastes {
        let out = read(paste);
        assert!(!holds(&out, secret), "{paste}---\n{}", out.capture.text());
    }
    // A device's own print still reads: one traffic group per self, its block on its own lines.
    let out = read("cm traffic-group /Common/tg1 {\n    unit-id 1\n}\nnet self /Common/s1 {\n    address 10.0.0.2/24\n    traffic-group /Common/tg1\n}\nnet self /Common/s2 {\n    address 10.0.0.3/24\n    traffic-group /Common/tg1\n}\n");
    let text = out.capture.text();
    assert_eq!(
        text.matches("    traffic-group /Common/tg1").count(),
        2,
        "{text}"
    );
    // A wrapped rest of any length is read in one pass: only its first words are kept to
    // compare, so 200,000 of them cost what a few do.
    let many = "w ".repeat(200_000);
    let out = read(&format!(
        "net self /Common/s1 {{\n    password {long}\n    {many}\n    traffic-group {secret}\n}}\n"
    ));
    assert!(!holds(&out, secret));
}

/// #540's final check: three second lines kept a secret on main, before and after #557. A line is
/// kept now only when the binder used it, and a key that takes one value, said again on a later
/// line of the same object, is destroyed whatever the first line said.
#[test]
fn the_final_checks_second_lines_are_destroyed() {
    let secret = "Pw9Z.k2vXq7";
    let defined = "net vlan /Common/v1 {\n    tag 10\n}\n";
    let mut pastes: Vec<String> = Vec::new();
    // 1. A second `vlan` on one self: the first defined or not, in one block or the block again.
    for vlans in [defined, ""] {
        pastes.push(format!(
            "{vlans}net self /Common/s1 {{\n    address 10.0.0.2/24\n    vlan /Common/v1\n    vlan {secret}\n}}\n"
        ));
        pastes.push(format!(
            "{vlans}net self /Common/s1 {{\n    address 10.0.0.2/24\n    vlan /Common/v1\n}}\nnet self /Common/s1 {{\n    vlan {secret}\n}}\n"
        ));
    }
    // 2. A first traffic group that claims no edge: the device's default, a quoted name with a
    //    space, an empty one, a block, a name outside ASCII, and no value at all.
    for first in [
        "traffic-group-local-only",
        "\"my group\"",
        "\"\"",
        "{ }",
        "tg-é",
        "",
    ] {
        pastes.push(format!(
            "net self /Common/s1 {{\n    address 10.0.0.2/24\n    traffic-group {first}\n    traffic-group {secret}\n}}\n"
        ));
    }
    // 3. A quoted hostname, then another: the second contradicts the first.
    for first in ["\"a.b\"", "\"\"", ""] {
        pastes.push(format!(
            "sys global-settings {{\n    hostname {first}\n    hostname {secret}\n}}\n"
        ));
    }
    for paste in &pastes {
        let out = read(paste);
        assert!(!holds(&out, secret), "{paste}---\n{}", out.capture.text());
    }
    // What a device prints is still read: one VLAN and one traffic group per self.
    let out = read(&format!(
        "{defined}cm traffic-group /Common/tg1 {{\n    unit-id 1\n}}\nnet self /Common/s1 {{\n    address 10.0.0.2/24\n    traffic-group /Common/tg1\n    vlan /Common/v1\n}}\n"
    ));
    let text = out.capture.text();
    assert!(
        text.contains("vlan /Common/v1") && text.contains("traffic-group /Common/tg1"),
        "{text}"
    );
}

/// `list` run inside `/Common` prints names without the partition; `bigip.conf` prints it. Both
/// read the same, and a name in another partition keeps its path.
#[test]
fn a_name_reads_the_same_with_or_without_common() {
    let bare = read("ltm pool web_pool {\n}\nltm virtual vs {\n    destination 203.0.113.10:80\n    pool web_pool\n}\n");
    let full = read("ltm pool /Common/web_pool {\n}\nltm virtual /Common/vs {\n    destination /Common/203.0.113.10:80\n    pool /Common/web_pool\n}\n");
    for out in [&bare, &full] {
        assert_eq!(names(out, NodeKind::LbPool).len(), 1);
        let pool = index_of(out, NodeKind::LbPool, "\"web_pool\"");
        let vs = index_of(out, NodeKind::VirtualServer, "\"vs\"");
        assert!(edge(out, EdgeKind::UsesPool, vs, pool));
    }
    let other = read("ltm pool /Tenant1/web_pool {\n}\n");
    assert!(names(&other, NodeKind::LbPool)
        .join(" ")
        .contains("/Tenant1/web_pool"));
}

/// The 2026-12-19 review, finding 1: a script's whole-block rule held only at the top level, so
/// after a block an earlier line left open (a cut-off paste) an iRule's TCL was stored as it
/// stood. Every script object is destroyed wherever it opens, and an unindented object line
/// ends whatever an earlier line left open: a block, or a quote.
#[test]
fn a_script_after_a_block_left_open_is_destroyed_whole() {
    let scripts = [
        "ltm rule",
        "gtm rule",
        "sys icall script",
        "cli script",
        "sys application template",
        "sys application apl-script",
    ];
    let left_open = [
        "",
        "ltm pool /Common/p1 {\n    members {\n",
        "ltm virtual /Common/vs1 {\n    description \"cut off here\n",
        "sys global-settings {\n    hostname bigip1.example.net\n    gui-banner-text \"Lab\n",
    ];
    for obj in scripts {
        for before in left_open {
            let paste = format!(
                "{before}{obj} /Common/s1 {{\nwhen HTTP_REQUEST {{\n    set tok \"TokR3Pw99\"\n    HTTP::header insert X-Key Hk9vQ2xh\n}}\n}}\nnet vlan /Common/v20 {{\n    tag 20\n}}\n"
            );
            let out = read(&paste);
            let text = out.capture.text();
            for k in ["TokR3Pw99", "Hk9vQ2xh", "HTTP::header"] {
                assert!(
                    !text.contains(k),
                    "`{k}` survives `{obj}` after {before:?}\n{text}"
                );
            }
            // After a block or a quote the paste cut off, the script is inside it as far as any
            // reading can tell, and so is the VLAN: since #524's ninth round an object opening
            // inside an open block stops the reading, so it is lost, not read.
            assert_eq!(
                names(&out, NodeKind::Vlan).len(),
                usize::from(before.is_empty()),
                "the VLAN after `{obj}` is not read as it should be after {before:?}"
            );
        }
    }
}

/// Finding 2: the containers tmsh fills with whatever an administrator or an iApp put there.
/// Their values are destroyed and their names kept (the director's call, 2026-12-19, open to
/// Key Maker). Shapes from the tmsh reference 17.0.0 pages the README cites.
#[test]
fn values_in_containers_are_destroyed_and_their_names_kept() {
    let paste = r#"sys application service /Common/app1.app/app1 {
    tables {
        basic__snatpool_members {
            column-names { addr secret }
            encrypted-columns { secret }
            rows {
                {
                    row { 10.1.20.5 TblS3cr3t }
                }
            }
        }
    }
    template /Common/f5.http
    variables {
        pool__pw {
            encrypted yes
            value $M$Ti$Jh/EsK9GLFOp02s5m8kgjg==
        }
        pool__note {
            encrypted no
            value VarPl41n
        }
        pool__inline { encrypted yes value VarInl1ne }
    }
}
ltm data-group internal /Common/dg1 {
    records {
        alice {
            data DgD4t4v
        }
        bob { data DgInl1ne }
    }
    type string
}
ltm monitor external /Common/ext1 {
    defaults-from /Common/external
    run /Common/check.sh
    args "-u probe -k ArgK3y99"
    user-defined API_TOKEN ExtT0k3n
}
apm policy agent variable-assign /Common/va1 {
    variables {
        {
            expression "return {ApmEx9r}"
            varname session.custom.x
        }
    }
}
apm sso form-based /Common/sso1 {
    form-field "password=FfV4lu3"
}
apm aaa http /Common/h1 {
    headers {
        { hname X-Api-Key hvalue HvV4lu3 }
    }
}
net vlan /Common/v20 {
    tag 20
}
"#;
    let out = read(paste);
    let text = out.capture.text();
    for k in [
        "TblS3cr3t",
        "Jh/EsK9GLFOp02s5m8kgjg",
        "VarPl41n",
        "VarInl1ne",
        "DgD4t4v",
        "DgInl1ne",
        "ExtT0k3n",
        "ArgK3y99",
        "ApmEx9r",
        "FfV4lu3",
        "HvV4lu3",
    ] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
    // #524's eighth round: none of these objects is one the reader understands, so each is
    // destroyed whole, its names with it.
    for name in ["pool__pw", "pool__note", "alice"] {
        assert!(!text.contains(name), "the name `{name}` was kept\n{text}");
    }
    assert_eq!(names(&out, NodeKind::Vlan).len(), 1);
}

/// Finding 2, the bare cryptogram: a Secure Vault value (`$M$`) under a keyword nothing names is
/// destroyed by the shared detector, so the browser's gate and the server's refusal both catch
/// it.
#[test]
fn a_bare_secure_vault_cryptogram_is_destroyed() {
    let line = "    opaque-blob $M$Ti$Jh/EsK9GLFOp02s5m8kgjg==";
    let out = read(&format!("ltm profile http /Common/h1 {{\n{line}\n}}\n"));
    assert!(!out.capture.text().contains("Jh/EsK9GLFOp02s5m8kgjg"));
    assert!(fathom_ingest::redact::looks_like_credential_bare(line));
}

/// Finding 4: an HTTP monitor's `send` string carries an `Authorization` header, or a `Basic`
/// or `Bearer` credential, glued to tmsh's `\r\n` escapes.
#[test]
fn an_http_credential_in_a_monitor_send_string_is_destroyed() {
    let paste = r#"ltm monitor http /Common/m1 {
    defaults-from /Common/http
    recv "200 OK"
    send "GET /health HTTP/1.1\r\nHost: app.example.net\r\nAuthorization: Basic YWRtaW46UzNjcjN0UHc=\r\n\r\n"
}
ltm monitor https /Common/m2 {
    defaults-from /Common/https
    send "GET / HTTP/1.1\r\nX-Probe: 1\r\nauthorization: bearer eyJhbGciOiJIUzI1NiJ9.QmVhcmVyVG9r\r\n\r\n"
}
ltm monitor http /Common/m3 {
    send "GET / HTTP/1.0\r\nX-Auth: Basic QmFzaWNPbmx5MDE=\r\n\r\n"
}
"#;
    let text = read(paste).capture.text().to_owned();
    for k in ["YWRtaW46UzNjcjN0UHc", "QmVhcmVyVG9r", "QmFzaWNPbmx5MDE"] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
}

/// Finding 6: a brace inside a quoted passphrase does not end a key block read whole, so the
/// lines after it are destroyed with it and the object after it still reads.
#[test]
fn a_brace_in_a_quoted_passphrase_does_not_end_a_key_block() {
    let paste = "sys file ssl-key /Common/k1.key {\n    passphrase \"Ab}12\"\n    checksum SHA1:1704:Zx9Qq7Lm4Kd\n    source-path file:///var/tmp/k1.key\n}\nsys crypto key /Common/k2.key {\n    passphrase \"Cd}{}}34\"\n    key-id Kk7Id99xx\n    security-type password\n}\nnet vlan /Common/v20 {\n    tag 20\n}\n";
    let out = read(paste);
    let text = out.capture.text();
    for k in ["Ab}12", "Zx9Qq7Lm4Kd", "Cd}{}}34", "Kk7Id99xx"] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
    assert_eq!(names(&out, NodeKind::Vlan).len(), 1);
}

/// The re-check at f4dd490, R1: a monitor's request and reply strings and an HTTP profile's
/// inserted header carry whatever the application wants, credentials included. Their values
/// are destroyed and their names kept.
#[test]
fn monitor_bodies_and_inserted_headers_are_destroyed() {
    let paste = r#"ltm monitor http /Common/m_json {
    defaults-from /Common/http
    send "POST /login HTTP/1.1\r\nContent-Type: application/json\r\n\r\n{\"user\":\"probe\",\"password\":\"JsPw0rd77\"}"
    recv "token\":\"RcvT0k3n\""
}
ltm monitor http /Common/m_form {
    send "POST /auth HTTP/1.0\r\n\r\nusername=probe&password=FormPw55"
    recv-disable "maint"
}
ltm monitor https /Common/m_key {
    send "GET /health?apikey=Ak9Qz7Lm2 HTTP/1.1\r\nCookie: sid=CkS1d0042\r\n\r\n"
}
ltm monitor https /Common/m_oauth {
    send "POST /token HTTP/1.1\r\n\r\ngrant_type=client_credentials&client_secret=CsX8w2Pq"
}
ltm profile http /Common/http_xff {
    defaults-from /Common/http
    header-insert "X-Api-Key: HdrK3y991"
}
net vlan /Common/v20 {
    tag 20
}
"#;
    let out = read(paste);
    let text = out.capture.text();
    for k in [
        "JsPw0rd77",
        "RcvT0k3n",
        "FormPw55",
        "Ak9Qz7Lm2",
        "CkS1d0042",
        "CsX8w2Pq",
        "HdrK3y991",
    ] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
    // The first monitor's body holds `\"`, so nothing after it is read, the VLAN included
    // (#524's eighth round).
    assert_eq!(names(&out, NodeKind::Vlan).len(), 0);
}

/// R3: with its indentation lost, `net {` inside a data-group's records is a record's name,
/// not a new object, so it does not end the container its value is destroyed in.
#[test]
fn a_short_module_word_inside_a_container_does_not_end_it() {
    let paste = "ltm data-group internal /Common/dg1 {\nrecords {\nnet {\ndata Secr3tD4ta\n}\nsecurity {\ndata Secr3tTw0\n}\n}\ntype string\n}\n";
    let text = read(paste).capture.text().to_owned();
    for k in ["Secr3tD4ta", "Secr3tTw0"] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
}

/// R4: inside a credential's quoted value that runs on over lines, a line that looks like an
/// object is still the credential: it does not end the quote (fail closed).
#[test]
fn an_object_line_inside_a_secret_quote_does_not_end_it() {
    let paste =
        "auth user /Common/u1 {\n    password \"Part1S3cr\nltm pool /Common/p1 {\nPart2S3cr\"\n}\n";
    let text = read(paste).capture.text().to_owned();
    for k in ["Part1S3cr", "Part2S3cr"] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
}

/// R5: an escaped quote earlier in a string does not hide a later `Authorization`. Since #524's
/// ninth round no description is kept, plain words included.
#[test]
fn an_escaped_quote_does_not_hide_a_credential_and_no_description_is_kept() {
    // The plain one first: after the line holding `\"` nothing more is read (#524's eighth round).
    let paste = "net vlan /Common/v30 {\n    description \"Basic connectivity to core\"\n    tag 30\n}\nnet vlan /Common/v20 {\n    description \"see \\\"wiki\\\" Authorization: Basic YWRtaW46UzNjcjN0\"\n    tag 20\n}\n";
    let text = read(paste).capture.text().to_owned();
    assert!(!text.contains("YWRtaW46UzNjcjN0"), "{text}");
    assert!(!text.contains("Basic connectivity to core"), "{text}");
    assert!(text.contains("tag 30"), "{text}");
}

/// R6: tmsh's `one-line` output (the `list` reference, 16.0.0, read 2026-12-19 by the review)
/// puts a script's whole body on its opening line, and a name can be written against its `{`.
/// A flattened monitor puts `user-defined` after other properties, a container can hold a word
/// alone, and a key block closed on its own line closes the block around it.
#[test]
fn one_line_scripts_and_flattened_values_are_destroyed() {
    let paste = "ltm rule /Common/r1 { when HTTP_REQUEST { set tok \"TokOne1ine\" } }\nltm rule /Common/r2{\nwhen HTTP_REQUEST {\n    set tok \"TokGlu3d\"\n}\n}\nltm monitor external /Common/e1 { defaults-from /Common/external user-defined KEY ExtM1dRun }\nsys application service /Common/a.app/a {\n    variables {\n        v1 {\n            LoneW0rd9\n        }\n    }\n}\n    sys file { ssl-key /Common/k1.key { passphrase \"Ab\" } }\n    net vlan /Common/v20 {\n        tag 20\n    }\n";
    let out = read(paste);
    let text = out.capture.text();
    for k in [
        "TokOne1ine",
        "HTTP_REQUEST",
        "TokGlu3d",
        "ExtM1dRun",
        "LoneW0rd9",
    ] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
    assert_eq!(
        names(&out, NodeKind::Vlan).len(),
        1,
        "the VLAN after a one-line key block is not read\n{text}"
    );
}

/// #519: an `ltm policy`'s free text (tmsh reference 17.0.0, `ltm policy`, read 2026-12-20): a
/// `tcl set-variable`'s `expression`, a `log write`'s `message`, an `http-reply redirect`'s
/// `location`, an `http-uri replace`'s `query-string`, and the `values` a condition matches,
/// printed nested (`tmsh list`) and flattened (`one-line`, or a `create` command's form). The
/// values are short, as a person writes them (CLAUDE.md rule 2); the names stay.
#[test]
fn an_ltm_policys_free_text_is_destroyed_and_its_names_kept() {
    let paste = r#"ltm policy /Common/p_nested {
    requires { http }
    rules {
        r1 {
            actions {
                0 {
                    http-reply
                    redirect
                    location "https://portal.example.net/Lc8q"
                }
                1 {
                    log
                    write
                    message "tcl:token=Ms7k [HTTP::uri]"
                }
                2 {
                    tcl
                    set-variable
                    expression "set k Ex4p"
                    name k
                }
                3 {
                    http-uri
                    replace
                    query-string "sig=Qs5w"
                }
            }
            conditions {
                0 {
                    http-uri
                    query-string
                    contains
                    values { apikey=Vq3z }
                }
                1 {
                    http-cookie
                    name session
                    values { Ck6r }
                }
            }
        }
    }
    strategy /Common/first-match
}
net vlan /Common/v20 {
    tag 20
}
ltm policy /Common/p_flat { rules { r1 { actions { 0 { http-reply redirect location "https://Lf2x.example.net/" } 1 { log write message "Mf9y" } } conditions { 0 { http-header name X-Key values { Hv1t } } } } } strategy /Common/first-match }
"#;
    let out = read(paste);
    let text = out.capture.text();
    for k in [
        "Lc8q", "Ms7k", "Ex4p", "Qs5w", "Vq3z", "Ck6r", "Lf2x", "Mf9y", "Hv1t",
    ] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
    // #524's eighth round: a policy is not an object the reader understands, so both are
    // destroyed whole, their names and keys with them.
    for gone in [
        "location",
        "message",
        "expression",
        "query-string",
        "p_nested",
    ] {
        assert!(!text.contains(gone), "`{gone}` was kept\n{text}");
    }
    assert_eq!(names(&out, NodeKind::Vlan).len(), 1);
}

/// #519: Basic credentials shorter than eight characters. RFC 7617 §2 (read 2026-12-20) builds
/// them as base64 of the user-id, a colon and the password, so `a:b` is `YTpi` and `op:Pw9`
/// is `b3A6UHc5` (`op:Pw` is `b3A6UHc`, its `=` left off). They are destroyed in a description
/// however short; since #524's ninth round the rest of every description goes too.
#[test]
fn short_basic_credentials_are_destroyed_and_so_is_basic_prose() {
    let paste = "net vlan /Common/v20 {\n    description \"probe uses Basic YTpi\"\n    tag 20\n}\nnet vlan /Common/v30 {\n    description \"Basic b3A6UHc5 for the lab\"\n    tag 30\n}\nnet vlan /Common/v35 {\n    description \"Basic b3A6UHc\"\n    tag 35\n}\nnet vlan /Common/v40 {\n    description \"Basic auth only\"\n    tag 40\n}\nnet vlan /Common/v50 {\n    description \"Basic connectivity to core\"\n    tag 50\n}\n";
    let out = read(paste);
    let text = out.capture.text();
    for k in ["YTpi", "b3A6UHc5", "b3A6UHc"] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
    for gone in ["Basic auth only", "Basic connectivity to core"] {
        assert!(!text.contains(gone), "`{gone}` was kept\n{text}");
    }
    assert_eq!(names(&out, NodeKind::Vlan).len(), 5);
}

/// #524's security round, 3: a block left open (a stray `{`, a pasted fragment) no longer
/// carries its words into the objects after it, so their place rules still hold. Each object
/// after it starts with a module word and three or more words before its `{`, indented or not,
/// one line or many. Repros from the round's report.
#[test]
fn place_rules_hold_after_a_block_left_open() {
    for (paste, secret) in [
        (
            "net vlan /Common/v10 {\n    tag 10\nltm policy /Common/p { rules { r1 { actions { 0 { log write message \"Mf9y\" } } } } }\n",
            "Mf9y",
        ),
        (
            "net vlan /Common/v10 {\n    tag 10\n    ltm policy /Common/p {\n        rules {\n            r1 {\n                actions {\n                    0 {\n                        log\n                        write\n                        message \"Mf9y\"\n                    }\n                }\n            }\n        }\n    }\n",
            "Mf9y",
        ),
        (
            "net vlan /Common/v10 {\n    tag 10\nltm monitor http /Common/m1 { send \"POST /l\\r\\n\\r\\nusername=ops&pass=Zq93Ap\" }\n",
            "Zq93Ap",
        ),
        (
            "net vlan /Common/v10 {\n    tag 10\nltm data-group internal /Common/dg { records { k1 { data Zq93Ap } } type string }\n",
            "Zq93Ap",
        ),
        (
            "net vlan /Common/v10 {\n    tag 10\nltm policy /Common/p { rules { r1 { conditions { 0 { http-cookie name s values { Zq93Ap } } } } } }\n",
            "Zq93Ap",
        ),
    ] {
        let text = read(paste).capture.text().to_owned();
        assert!(!text.contains(secret), "`{secret}` survives\n{text}");
    }
}

/// #524's security round, 3b: the object after a long one-line object is read whole as its
/// possible continuation, and a `}` inside one of its quoted values does not end that early and
/// leave the rest of it in clear.
#[test]
fn a_quoted_brace_after_a_one_line_object_does_not_end_the_continuation() {
    let paste = "ltm policy /Common/p { rules { r1 { actions { 0 { log write message \"Mf9y\" } } } } strategy /Common/first-match }\nltm monitor http /Common/m1 {\n    description \"a}b\"\n    send \"POST /l\\r\\n\\r\\nusername=ops&pass=Zq93Ap\"\n}\n";
    let text = read(paste).capture.text().to_owned();
    for k in ["Mf9y", "Zq93Ap"] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
}

/// #524's security round, L3 and L4: a policy's `path`, `domain` and persist `key` (TCLSTRING,
/// tmsh reference 17.0.0 `ltm policy`, read 2026-12-20) are destroyed, and an escaped quote
/// followed by a `}` inside a quoted value is part of the value, not a block's close.
#[test]
fn policy_tclstrings_and_an_escaped_quote_before_a_brace_are_read() {
    let paste = r#"ltm policy /Common/p {
    rules {
        r1 {
            actions {
                0 {
                    http-uri
                    replace
                    path "/x/Pt4h"
                }
                1 {
                    http-cookie
                    insert
                    name s
                    domain "Dm5n.example.net"
                }
                2 {
                    persist
                    universal
                    key "Ky6p"
                }
                3 {
                    log
                    write
                    message "a\" } Hunter22"
                }
            }
        }
    }
}
net vlan /Common/v20 {
    tag 20
}
"#;
    let out = read(paste);
    let text = out.capture.text();
    for k in ["Pt4h", "Dm5n", "Ky6p", "Hunter22"] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
    // The `\"` in the last action leaves the quote state uncertain, so the VLAN after it is not
    // read (#524's eighth round).
    assert_eq!(names(&out, NodeKind::Vlan).len(), 0, "{text}");
}

/// #524's security round, 2: Basic credentials anywhere in a quoted value: every occurrence,
/// past a double space (RFC 7235 §2.1, `1*SP`, read 2026-12-20), with punctuation or a literal
/// escape after them, after an escaped quote (R5), and on a later line of a value that runs on.
#[test]
fn every_basic_credential_in_a_quoted_value_is_destroyed() {
    let paste = "net vlan /Common/v20 {\n    description \"Basic auth only, probe uses Basic YTpi\"\n    tag 20\n}\nnet vlan /Common/v30 {\n    description \"probe: Basic  b3A6UHc5.\"\n    tag 30\n}\nnet vlan /Common/v40 {\n    description \"a \\\"b\\\" Basic Zq93Ap1abcdefg\"\n    tag 40\n}\nltm monitor http /Common/m1 {\n    send \"GET / HTTP/1.0\\r\\nX-Auth: Basic b3A6UHc\\r\\n\\r\\n\"\n}\nsys global-settings {\n    gui-security-banner-text \"Lab box.\nprobe: Basic YTpi\nthen Basic\ndGVzdDoxMjPCow==\nthanks\"\n}\nnet vlan /Common/v50 {\n    tag 50\n}\n";
    let out = read(paste);
    let text = out.capture.text();
    for k in [
        "YTpi",
        "b3A6UHc5",
        "Zq93Ap1abcdefg",
        "b3A6UHc",
        "dGVzdDoxMjPCow",
    ] {
        assert!(!text.contains(k), "`{k}` survives\n{text}");
    }
    // v40's description holds `\"`, so from that line to the end of the paste everything is
    // destroyed and neither v40 nor v50 is read (#524's eighth round: after a state that is not
    // certain, nothing more is read).
    assert_eq!(names(&out, NodeKind::Vlan).len(), 2, "{text}");
}

/// #524's second round, R2-1 and R2-2: a module line inside a multi-line quoted value is part of
/// the value, not a new object, so the object around it keeps its place rules; and a quoted
/// value that ends in a backslash (`"C:\dir\"`, a shape real devices print: F5 bug ID453256, read
/// by the round 2026-12-20) closes there when nothing later on the line closes it.
#[test]
fn a_module_line_in_a_quote_and_a_closing_backslash_do_not_hide_what_follows() {
    for (paste, secret) in [
        (
            "ltm data-group internal /Common/dg {\n    description \"Owner notes:\nsys ops team contact {\nend\"\n    records { k1 { data Zq93Ap } }\n    type string\n}\n",
            "Zq93Ap",
        ),
        (
            "ltm monitor external /Common/e1 {\n    description \"Owner notes:\n    sys ops team contact {\nend\"\n    args \"ops Zq93Ap\"\n}\n",
            "Zq93Ap",
        ),
        (
            "ltm policy /Common/p {\n    description \"notes:\nltm ops team contact {\nend\"\n    rules { r1 { conditions { 0 { http-cookie name s values { Zq93Ap } } } } }\n}\n",
            "Zq93Ap",
        ),
        (
            "ltm virtual /Common/vs1 {\n    description \"cut off here\nltm monitor http /Common/m1 {\n    send \"POST /l\\r\\n\\r\\nusername=ops&pass=Zq93Ap\"\n}\n",
            "Zq93Ap",
        ),
        (
            "ltm monitor http /Common/m1 {\n    description \"C:\\dir\\\"\n    send \"POST /l\\r\\n\\r\\nusername=ops&pass=Zq93Ap\"\n}\n",
            "Zq93Ap",
        ),
    ] {
        let text = read(paste).capture.text().to_owned();
        assert!(!text.contains(secret), "`{secret}` survives\n{text}");
    }
}

/// #524's third round. R3-1: a module-shaped line inside a quote that balances its own braces
/// leaves the place rules of the object around it standing. R3-2: a line whose escaped quotes
/// leave it unsettled whether a quote is open destroys every line to its object's close (a),
/// a value whose first line is all escaped quotes stays open to its real close (b), and an
/// escaped quote does not close a value that runs on (c). The clean object after each survives.
/// Every case was read in clear at c826a85d, and the fourth round's at 7f1dd192.
#[test]
fn quotes_that_cannot_be_settled_fail_closed_to_the_end_of_the_paste() {
    let clean = "ltm monitor http /Common/clean {\n    interval 7\n}\n";
    for (paste, secret) in [
        (
            "ltm data-group internal /Common/dg {\n    description \"Notes:\nnet admin on-call {bob}\nend\"\n    records { k1 { data Mf9y } }\n}\n",
            "Mf9y",
        ),
        (
            "ltm monitor external /Common/e0 {\n    description \"Notes:\nnet admin on-call {bob}\nend\"\n    args \"ops Mf9y\"\n}\n",
            "Mf9y",
        ),
        (
            "ltm monitor http /Common/m1 { description \"C:\\dir\\\" send \"GET /\\r\\nX-Tok: Mf9y\\r\\n\" interval 5 }\n",
            "Mf9y",
        ),
        (
            "ltm monitor external /Common/e1 {\n    description \"\\\"x\\\"\\r\\n\n\"\n    args \"ops Mf9y\"\n}\n",
            "Mf9y",
        ),
        (
            "ltm monitor external /Common/e2 {\n    description \"line one\nsay \\\"hi\\\" then\n\"\n    args \"ops Mf9y\"\n}\n",
            "Mf9y",
        ),
        // #524's fourth round. R4-1: a lone `"` after a module line in a quote reopened one.
        (
            "ltm monitor external /Common/e3 {\n    description \"Notes:\nnet admin on-call {bob}\n\"\n    args \"ops Mf9y\"\n}\n",
            "Mf9y",
        ),
        // R4-2: two escaped quotes on a line hid each other from a count of them.
        (
            "ltm monitor http /Common/m2 { description \"C:\\dir\\\" send \"GET /\\r\\nX-Tok: Mf9y\\r\\n\" interval 5 defaults-from \"a\\\"b\" }\n",
            "Mf9y",
        ),
        (
            "ltm monitor external /Common/e4 {\n    description \"a\\\"\\\"\\\n    args \"ops Mf9y\"\n}\n",
            "Mf9y",
        ),
        // R4-3: a `}` at the margin inside a quoted value is no close.
        (
            "ltm monitor external /Common/e5 {\n    description \"x \\\" y\n}\nz\"\n    args \"ops Mf9y\"\n}\n",
            "Mf9y",
        ),
        // The lows: Basic in Latin-1 (`a:£`), and `Bearer` at the end of a line with its token
        // on the next.
        (
            "net vlan /Common/v1 {\n    description \"probe Basic YTqj ok\"\n    tag 5\n}\n",
            "YTqj",
        ),
        (
            "sys global-settings {\n    gui-security-banner-text \"Lab box.\nprobe: Bearer\nopsToken99\nthanks\"\n}\n",
            "opsToken99",
        ),
    ] {
        let text = read(&format!("{paste}{clean}")).capture.text().to_owned();
        assert!(!text.contains(secret), "`{secret}` survives\n{text}");
        // #524's eighth round: after a state that is not certain nothing more is read, so the
        // object after it is destroyed too.
        assert!(!text.contains("/Common/clean"), "the object after was read\n{text}");
    }
}

/// The final check of #524, B1, and the check after it: inside a quoted value that runs on, any
/// number of module-shaped lines and lone `}`s keep the stretch unsettled. Every combination of
/// four objects with a place rule, two openings, two or three of seven such lines and two
/// closings (6,272 pastes). Opened plainly, the quote is tracked exactly, so nothing leaks and
/// the clean object after each survives. Opened on a line holding `\"`, no reading tells where
/// the quote is: nothing leaks unless a lone `}` and then a module line at the margin end the
/// stretch early, the residual this accepts (#525), held here to its count on 2026-12-20.
#[test]
fn module_lines_in_a_quote_never_end_an_unsettled_stretch() {
    let objects = [
        ("ltm monitor external /Common/e {", "    args \"ops Mf9y\""),
        (
            "ltm data-group internal /Common/dg {",
            "    records { k1 { data Mf9y } }",
        ),
        (
            "ltm monitor http /Common/m {",
            "    send \"GET /\\r\\nX-Tok: Mf9y\\r\\n\"",
        ),
        (
            "ltm policy /Common/p {",
            "    rules { r1 { conditions { 0 { http-cookie name s values { Mf9y } } } } }",
        ),
    ];
    let openings = [
        ("    description \"Notes:", true),
        ("    description \"a \\\" b", false),
    ];
    let inside = [
        "net admin on-call {bob}",
        "net admin off-call {bob}",
        "sys ops team contact {",
        "ltm ops team x {",
        "net vlan /Common/fake {",
        "    sys ops a b {",
        "}",
    ];
    let closings = ["end\"", "\""];
    let clean = "ltm monitor http /Common/clean {\n    interval 7\n}\n";
    let mut runs: Vec<Vec<&str>> = Vec::new();
    for a in inside {
        for b in inside {
            runs.push(vec![a, b]);
            for c in inside {
                runs.push(vec![a, b, c]);
            }
        }
    }
    // The dictionary is loaded once: `read` loads it for every paste.
    let dict =
        Dictionary::load_platform(&repo_root(), "bigip").expect("the bigip dictionary loads");
    let (mut read_count, mut residual) = (0, 0);
    for (head, secret) in objects {
        for (opening, plain) in openings {
            for run in &runs {
                for closing in closings {
                    let paste = format!(
                        "{head}\n{opening}\n{}\n{closing}\n{secret}\n}}\n{clean}",
                        run.join("\n")
                    );
                    let out = ingest_bigip(paste.as_bytes(), &dict).expect("within the caps");
                    let text = out.capture.text().to_owned();
                    read_count += 1;
                    let leaked = text.contains("Mf9y");
                    if plain || !run.contains(&"}") {
                        assert!(!leaked, "`Mf9y` survives\n{paste}\n---\n{text}");
                    } else if leaked {
                        residual += 1;
                    }
                    // #524's eighth round: nothing after the stretch is read, the clean object
                    // included.
                    assert!(
                        !text.contains("/Common/clean"),
                        "the object after was read\n{paste}\n---\n{text}"
                    );
                }
            }
        }
    }
    assert_eq!(read_count, 6_272);
    eprintln!("residual: {residual} of 1,120 pastes opened on `\\\"` with a lone `}}` inside");
    assert_eq!(residual, RESIDUAL, "the residual moved to {residual}");
}

/// #524's last check: a quote opened plainly is tracked through every line, a lone `}` read
/// outside it included (A), and a quote opens a value only at the start of a word, one in the
/// middle of a word holding the stretch to the end of the paste (B, and `\\"`). Every run of one
/// to four of six lines that move the quote, after a plain opening, in four objects with a place
/// rule and with two closings (12,432 pastes), then a monitor whose `args` is read in clear only
/// if a quote is wrongly left open or wrongly closed: none leaves `Mf9y`.
#[test]
fn a_plain_quote_is_tracked_through_every_line_of_a_stretch() {
    let objects = [
        ("ltm monitor external /Common/e {", "    args \"ops Mf9y\""),
        (
            "ltm data-group internal /Common/dg {",
            "    records { k1 { data Mf9y } }",
        ),
        (
            "ltm monitor http /Common/m {",
            "    send \"GET /\\r\\nX-Tok: Mf9y\\r\\n\"",
        ),
        (
            "ltm policy /Common/p {",
            "    rules { r1 { conditions { 0 { http-cookie name s values { Mf9y } } } } }",
        ),
    ];
    let moves = [
        "\"",
        "}",
        "net admin on-call {bob}",
        "end\" 5\" \"cont",
        "end\" {a\"b} \"cont",
        "a \\\\\" b",
    ];
    let mut runs: Vec<Vec<&str>> = vec![Vec::new()];
    let mut all: Vec<Vec<&str>> = Vec::new();
    for _ in 0..4 {
        runs = runs
            .iter()
            .flat_map(|r| {
                moves.iter().map(move |m| {
                    let mut r = r.clone();
                    r.push(*m);
                    r
                })
            })
            .collect();
        all.extend(runs.iter().cloned());
    }
    let dict =
        Dictionary::load_platform(&repo_root(), "bigip").expect("the bigip dictionary loads");
    // The check's own repros: A, B twice, and `\\"`; then A in a data group, where no quote
    // after the stretch's wrong end would unsettle a line of its own.
    for paste in [
        "ltm data-group internal /Common/dg {\n    description \"Notes:\nnet admin on-call {bob}\n\"\n    rules {\n}\n\"\n}\nnet admin on-call {bob}\n\"\n    records { k1 { data Mf9y } }\n}\n",
        "ltm monitor external /Common/e6 {\n    description \"Notes:\nnet admin on-call {bob}\n\"\n    rules {\n}\n\"\n}\nnet admin on-call {bob}\n\"\n    args \"ops Mf9y\"\n}\n",
        "ltm monitor external /Common/e7 {\n    description \"Notes:\nnet admin on-call {bob}\nend\" 5\" \"cont\n}\nsys ops team contact {\ndone\"\n    args \"ops Mf9y\"\n}\n",
        "ltm monitor external /Common/e8 {\n    description \"Notes:\nnet admin on-call {bob}\nend\" {a\"b} \"cont\n}\nsys ops team contact {\ndone\"\n    args \"ops Mf9y\"\n}\n",
        "ltm monitor external /Common/e9 {\n    description \"Notes:\nnet admin on-call {bob}\n\"\n    rules {\na \\\\\" b\n\"\n}\nnet admin on-call {bob}\n\"\n    args \"ops Mf9y\"\n}\n",
    ] {
        let out = ingest_bigip(paste.as_bytes(), &dict).expect("within the caps");
        let text = out.capture.text().to_owned();
        assert!(!text.contains("Mf9y"), "`Mf9y` survives\n{paste}\n---\n{text}");
    }
    let mut read_count = 0;
    for (head, secret) in objects {
        for run in &all {
            for closing in ["end\"", "\""] {
                let paste = format!(
                    "{head}\n    description \"Notes:\nnet admin on-call {{bob}}\n{}\n{closing}\n{secret}\n}}\nltm monitor external /Common/e2 {{\ndone\"\n    args \"ops Kq7z\"\n}}\n",
                    run.join("\n")
                );
                let out = ingest_bigip(paste.as_bytes(), &dict).expect("within the caps");
                let text = out.capture.text().to_owned();
                let lines: Vec<&str> = paste.lines().collect();
                let states = tmsh_reading(&lines);
                for (at, line) in lines.iter().enumerate() {
                    let Some(word) = ["Mf9y", "Kq7z"].into_iter().find(|w| line.contains(w)) else {
                        continue;
                    };
                    // Inside an object by tmsh's own reading, or where nothing is known: the
                    // place rule's value must not be read. Inside a quoted value it is that
                    // value's text, and after its object closed it belongs to none.
                    let owned = match states.get(at).copied().flatten() {
                        None => true,
                        Some((open, depth)) => !open && depth >= 1,
                    };
                    assert!(
                        !(owned && text.contains(word)),
                        "`{word}` survives\n{paste}\n---\n{text}"
                    );
                }
                read_count += 1;
            }
        }
    }
    assert_eq!(read_count, 12_432);
}

/// tmsh's own reading of a paste, the truth the reader must not contradict: at the start of each
/// line, whether a quoted value is open and how many braces deep it is. A quote not escaped by a
/// backslash closes an open value, and opens one only at the start of a word; a brace counts only
/// outside a value. `None` from the first quote in the middle of a word on, where nothing is known.
fn tmsh_reading(lines: &[&str]) -> Vec<Option<(bool, i32)>> {
    let mut states = Vec::with_capacity(lines.len());
    let (mut open, mut depth, mut known) = (false, 0i32, true);
    for line in lines {
        states.push(known.then_some((open, depth)));
        let mut escaped = false;
        let mut word_start = true;
        for c in line.chars() {
            if !known {
                break;
            }
            if escaped {
                escaped = false;
                word_start = false;
                continue;
            }
            match c {
                '\\' => escaped = true,
                '"' if open => open = false,
                '"' if word_start => open = true,
                '"' => known = false,
                '{' if !open => depth += 1,
                '}' if !open => depth -= 1,
                _ => {}
            }
            word_start = c.is_whitespace();
        }
    }
    states
}

/// #524's re-check at 0c18fea8: a quote in the middle of a word on a line that opens no stretch
/// held as one (a plain quote left open by a description, then `end" 5"`) must hold the stretch
/// to the end of the paste too; the `}` heuristic let a lone `}` and a module line end it, and the
/// record after them was read in clear.
#[test]
fn a_mid_word_quote_outside_a_stretch_holds_it_too() {
    let paste = "ltm data-group internal /Common/dg {\n    description \"Notes:\nend\" 5\" \"cont\n}\nsys ops team contact {\n\"\n    records { k1 { data Mf9y } }\n}\n";
    let out = read(paste);
    let text = out.capture.text();
    assert!(!text.contains("Mf9y"), "{text}");
}

/// What the heuristic for a quote opened on a line holding `\"` reads in clear: 150 of the
/// 1,120 such pastes at 0c18fea8's re-check fix (2026-12-21), and none since #524's eighth round,
/// which reads nothing after a state that is not certain and keeps only what the allowlist
/// understands (read off the run, 2026-12-22). It may only shrink.
const RESIDUAL: usize = 0;

/// #525, L5: a paste nested far deeper than tmsh prints is read in linear time, and what is
/// past the depth cap is destroyed, not read. 16,000 levels took 31 s in a release build when
/// each level carried its whole path.
#[test]
fn a_paste_nested_past_any_real_depth_is_destroyed_and_read_quickly() {
    let mut paste = String::from("ltm virtual /Common/vs1 {\n");
    for _ in 0..40 {
        paste.push_str("    a {\n");
    }
    paste.push_str("    description \"Dp4q9z\"\n");
    for _ in 0..40 {
        paste.push_str("    }\n");
    }
    paste.push_str("}\nnet vlan /Common/v20 {\n    tag 20\n}\n");
    let out = read(&paste);
    let text = out.capture.text();
    assert!(
        !text.contains("Dp4q9z"),
        "a value past the depth cap is read\n{text}"
    );
    assert_eq!(names(&out, NodeKind::Vlan).len(), 1, "{text}");

    let mut deep = String::from("ltm virtual /Common/vs1 {\n");
    for _ in 0..16_000 {
        deep.push_str("a {\n");
    }
    let started = std::time::Instant::now();
    let _ = read(&deep);
    let took = started.elapsed();
    assert!(
        took < std::time::Duration::from_secs(10),
        "16,000 levels took {took:?}"
    );
}

/// #524's fifth security round (2026-12-21), each repro as the round wrote it: S is destroyed.
#[test]
fn the_fifth_rounds_repros_are_destroyed() {
    let long = "x".repeat(90);
    let cases: Vec<(String, &str)> = vec![
        // 1. A secret line long enough to have wrapped, then a quoted value over lines.
        (
            format!("ltm monitor external /Common/m {{\n    user-defined URL \"{long}\"\n    user-defined TOKENS \"first\nSq7k\n\"\n}}\n"),
            "Sq7k",
        ),
        (
            format!("ltm monitor http /Common/m {{\n    password {long}\n    recv \"first\nSq7k\n\"\n}}\n"),
            "Sq7k",
        ),
        // 2. A prompt inside a quoted value is not a prompt.
        (
            "ltm monitor external /Common/m {\n    description \"from (tmos)# list\"\n    args \"monitor Sq7k\"\n}\n".to_owned(),
            "Sq7k",
        ),
        (
            "ltm data-group internal /Common/dg {\n    description \"root@(b)(tmos)# list\"\n    records {\n        k1 {\n            data Sq7k\n        }\n    }\n}\n".to_owned(),
            "Sq7k",
        ),
        (
            "ltm policy /Common/p {\n    description \"(tmos)# x\"\n    rules {\n        r1 {\n            conditions {\n                0 {\n                    tcl\n                    expression Sq7k\n                }\n            }\n        }\n    }\n}\n".to_owned(),
            "Sq7k",
        ),
        // 3. sys snmp's and sys syslog's include text is net-snmp's and syslog-ng's own config.
        (
            "sys snmp {\n    include \"com2sec notConfigUser default Sq7k\"\n}\n".to_owned(),
            "Sq7k",
        ),
        (
            "sys snmp {\n    include \"createUser bob SHA Sq7k AES Sp2x\"\n}\n".to_owned(),
            "Sq7k",
        ),
        (
            "sys snmp {\n    include \"createUser bob SHA Sq7k AES Sp2x\"\n}\n".to_owned(),
            "Sp2x",
        ),
        (
            "sys snmp {\n    include \"view all included .1\nrocommunity Sq7k\n\"\n}\n".to_owned(),
            "Sq7k",
        ),
        (
            "sys syslog {\n    include \"destination d { network(\\\"10.0.0.1\\\" password('Sq7k')); };\"\n}\n".to_owned(),
            "Sq7k",
        ),
        // Lesser: a multi-line secret that closes with more after it on the line.
        (
            "ltm monitor http /Common/m {\n    password \"abc\n\" send \"Sq7k\"\n}\n".to_owned(),
            "Sq7k",
        ),
        (
            "auth user ops {\n    password \"abc\n\"\n    description Sq7k-kept\n}\n".to_owned(),
            "",
        ),
    ];
    let mut kept = Vec::new();
    for (at, (paste, secret)) in cases.iter().enumerate() {
        let out = read(paste);
        let text = out.capture.text();
        if !secret.is_empty() && text.contains(secret) {
            kept.push(format!(
                "case {at}: `{secret}` survives\n{paste}\n---\n{text}"
            ));
        }
    }
    assert!(kept.is_empty(), "{}", kept.join("\n=====\n"));

    // What is not a secret still reads: a VLAN after a quoted "prompt", and after a long line.
    let out = read("ltm monitor external /Common/m {\n    description \"from (tmos)# list\"\n}\nnet vlan /Common/v20 {\n    tag 20\n}\n");
    assert_eq!(names(&out, NodeKind::Vlan).len(), 1);
    let out = read(&format!("ltm monitor http /Common/m {{\n    password {long}\n    recv \"first\nSq7k\n\"\n}}\nnet vlan /Common/v20 {{\n    tag 20\n}}\n"));
    assert_eq!(
        names(&out, NodeKind::Vlan).len(),
        1,
        "{}",
        out.capture.text()
    );
}

/// #524's sixth security round (2026-12-22), each repro as the round wrote it, at the lengths it
/// named: Sq7k is destroyed. L is a line long enough to have wrapped.
#[test]
fn the_sixth_rounds_repros_are_destroyed() {
    let m = "ltm monitor http m {";
    let mut cases: Vec<String> = Vec::new();
    for n in [79, 80, 90] {
        let l = "x".repeat(n);
        // 1. A quote that a line read as a possible wrapped rest closes.
        cases.push(format!(
            "{m}\n    password \"{l}\nend\"\n    recv \"first\nSq7k\n\"\n}}\n"
        ));
        // 3. A `}` inside a quoted value does not end its block.
        cases.push(format!(
            "{m}\n    description \"Authorization: Bearer {l}\n}}\n\"\n    recv \"Sq7k\"\n}}\n"
        ));
        cases.push(format!("ltm data-group internal dg {{\n    description \"Authorization: Bearer {l}\n}}\n\"\n    records {{\n        k1 {{\n            data Sq7k\n        }}\n    }}\n}}\n"));
    }
    // 2. Plain prose, with no secret.
    let prose = "Restart the pool members one at a time and wait for each health check to pass before the next one";
    cases.push(format!("{m}\n    description \"Reset steps:\n{prose}\nend\"\n    user-defined U \"first\nSq7k\n\"\n}}\n"));
    cases.push(format!("ltm monitor external m {{\n    description \"Reset steps:\n{prose}\nend\"\n    user-defined U \"first\nSq7k\n\"\n}}\n"));
    // 4. A prompt's words in a value are not a prompt.
    cases.push("ltm monitor external m {\n    description (tmos)#\n    args Sq7k\n}\n".to_owned());
    let mut kept = Vec::new();
    for paste in &cases {
        let out = read(paste);
        let text = out.capture.text();
        if text.contains("Sq7k") {
            kept.push(format!("{paste}\n---\n{text}"));
        }
    }
    assert!(kept.is_empty(), "{}", kept.join("\n=====\n"));
}

/// A VLAN routes through one L3 interface (`L3Interface` is `0..1` from a `Vlan`), but a VLAN
/// often has several self IPs: an HA unit's own and the floating one, and an IPv6 one beside
/// them. The first gets the edge; every self keeps its own `vlan` line, read and stored, and
/// only the edge past the bound is not written, so the store takes the paste rather than
/// refusing it whole (the security round on #540: the later lines had been destroyed).
#[test]
fn a_vlan_with_several_self_ips_keeps_one_l3_interface_and_every_vlan_line() {
    let out = read(
        "net vlan /Common/internal {\n    tag 20\n}\n\
         net self /Common/self_a {\n    address 10.20.0.11/24\n    vlan internal\n}\n\
         net self /Common/self_float {\n    address 10.20.0.10/24\n    traffic-group traffic-group-1\n    vlan internal\n}\n\
         net self /Common/self_v6 {\n    address 2001:db8:20::11/64\n    vlan internal\n}\n",
    );
    let vlan = index_of(&out, NodeKind::Vlan, "internal");
    let routed = out
        .fragment
        .edges
        .iter()
        .filter(|e| e.kind == EdgeKind::L3Interface && e.from.0 == vlan)
        .count();
    assert_eq!(routed, 1, "{:?}", out.fragment.edges);
    let first = index_of(&out, NodeKind::Interface, "self_a");
    assert!(edge(
        &out,
        EdgeKind::L3Interface,
        vlan,
        unit_of(&out, first)
    ));
    let text = out.capture.text();
    assert_eq!(text.matches("    vlan internal\n").count(), 3, "{text}");
    assert!(!text.contains("REDACTED"), "{text}");
    let addresses = names(&out, NodeKind::Address).join("");
    for a in ["10.20.0.11", "10.20.0.10", "2001:db8:20::11"] {
        assert!(addresses.contains(a), "{a}: {addresses}");
    }
    // Every `vlan` line is read: none is left on the residue list.
    let vlan_lines: Vec<_> = out
        .ledger
        .lines
        .iter()
        .enumerate()
        .filter(|(at, _)| text.lines().nth(*at) == Some("    vlan internal"))
        .map(|(_, l)| &l.outcome)
        .collect();
    assert_eq!(vlan_lines.len(), 3, "{vlan_lines:?}");
    assert!(
        vlan_lines
            .iter()
            .all(|o| matches!(o, LineOutcome::Bound { .. })),
        "{vlan_lines:?}"
    );
}

/// #524's seventh round: the checker's cases, one file each under `tests/bigip-r7/`. A
/// second quote tracker in the tokenizer read words after a quote closed from the line's start
/// (`" recv S`, `" records {`), a `#` line's brace closed its block, a typed `create` at a prompt
/// had no place rule, and a terminal's wrap split a credential's or a block's word. Each case
/// plants `Sq7kHunter22Zp4w`; no piece of it may be stored.
#[test]
fn the_seventh_rounds_repros_are_destroyed() {
    let dir = repo_root().join("crates/fathom-ingest/tests/bigip-r7");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("the round's cases")
        .map(|e| e.expect("a case").path())
        .collect();
    files.sort();
    assert!(files.len() >= 40, "{} cases", files.len());
    let dict =
        Dictionary::load_platform(&repo_root(), "bigip").expect("the bigip dictionary loads");
    let mut kept = Vec::new();
    for file in &files {
        let paste = std::fs::read(file).expect("a case reads");
        let out = ingest_bigip(&paste, &dict).expect("within the caps");
        let text: String = out
            .capture
            .text()
            .chars()
            .filter(|c| *c != '\n' && *c != '\r')
            .collect();
        if ["Sq7kHunt", "Hunter22", "er22Zp4w"]
            .iter()
            .any(|p| text.contains(p))
        {
            kept.push(format!("{}\n{}", file.display(), out.capture.text()));
        }
    }
    assert!(kept.is_empty(), "{}", kept.join("\n=====\n"));
}

/// #524's eighth round, and the allowlist it brought: each case the checker read in clear at
/// a69817d7, and the shapes behind them. The reader now keeps only statements it understands,
/// so none of these objects keeps a byte.
#[test]
fn the_eighth_rounds_repros_are_destroyed() {
    let s = "Sq7kHunter22Zp4w";
    let to80 = |head: &str| format!("{head}{}", "n".repeat(80 - head.len()));
    let cases = [
        // 1. A wrap before a space: the rest is indented by one.
        format!(
            "{}\n {s}\n}}\n",
            to80("ltm monitor external /Common/m {\n    user-defined ")
                .split_once('\n')
                .map(|(a, b)| format!("{a}\n{b}"))
                .unwrap_or_default()
        ),
        format!(
            "{} {{ records\n {{ k1 {{ data \"{s}\" }} }} }}\n",
            to80("ltm data-group internal /Common/")
        ),
        format!(
            "{}\n {{\n args {s}\n}}\n",
            to80("ltm monitor external /Common/")
        ),
        // 2. A prompt's words or a comment's in wrapped text.
        format!(
            "ltm monitor external /Common/m {{\n    description x\n (tmos)#\n    args {s}\n}}\n"
        ),
        format!(
            "ltm monitor external /Common/m {{\n    description x\n [rack] #4\n    args {s}\n}}\n"
        ),
        // 3. A shell prompt and a backslash continuation.
        format!("[root@b:Active] config # tmsh modify auth user bob password \\\n{s}\n"),
        // 4. A typed command with no prompt.
        format!("modify ltm monitor external m args {s}\n"),
        format!("create ltm monitor http m send \"X-Api-Key: {s}\"\n"),
        // 5. A paste that starts inside an object.
        format!("\"\n user-defined HDR1 {s}\n}}\n"),
        // 6. A comment at the top level.
        format!("# user-defined HDR1 {s}\n"),
    ];
    let mut kept = Vec::new();
    for paste in &cases {
        let out = read(paste);
        let text: String = out
            .capture
            .text()
            .chars()
            .filter(|c| *c != '\n' && *c != '\r')
            .collect();
        if ["Sq7kHunt", "Hunter22", "er22Zp4w"]
            .iter()
            .any(|p| text.contains(p))
        {
            kept.push(format!("{paste}\n---\n{}", out.capture.text()));
        }
    }
    assert!(kept.is_empty(), "{}", kept.join("\n=====\n"));
}

/// #524's ninth round, from the checkers' report: free text is never kept, an object opening
/// inside an unread one is not read, a value that loses to an earlier one is not kept, and a
/// quoted name is not kept.
#[test]
fn the_ninth_rounds_repros_are_destroyed() {
    for (paste, gone) in [
        ("net vlan /Common/v {\n    description \"the root login is Winter2026x\"\n    tag 20\n}\n", "Winter2026x"),
        ("net vlan /Common/v {\n    description \"switch enable is Cisco123\"\n    tag 20\n}\n", "Cisco123"),
        ("net interface 1.1 {\n    description \"login netops Summer2024 for console\"\n}\n", "Summer2024"),
        ("net vlan /Common/v {\n    description \"Winter2026!abc\nis the password\"\n    tag 20\n}\n", "Winter2026!abc"),
        ("net vlan /Common/v {\n    description \"Winter2026!abc\nis the password\"\n    tag 20\n}\n", "the password"),
        ("ltm profile http /Common/p {\nnet vlan /Common/v {\n    description Hk9vQ2xh\n    tag 20\n}\n", "Hk9vQ2xh"),
        ("ltm profile http /Common/p {\nnet vlan /Common/Hk9vQ2xh {\n    tag 20\n}\n", "Hk9vQ2xh"),
        ("sys global-settings {\n    hostname a.example.net\n    hostname Winter2026x\n}\n", "Winter2026x"),
        ("sys global-settings {\n    hostname a.example.net\n}\nsys global-settings {\n    hostname Winter2026x\n}\n", "Winter2026x"),
        ("net vlan \"/Common/Winter2026x\" {\n    tag 20\n}\n", "Winter2026x"),
    ] {
        let text = read(paste).capture.text().to_owned();
        assert!(!text.contains(gone), "`{gone}` survives\n{paste}---\n{text}");
    }
    // What the reader reads still stands beside them.
    let out = read("sys global-settings {\n    hostname a.example.net\n    hostname Winter2026x\n}\nnet vlan /Common/v {\n    description \"notes\"\n    tag 20\n}\n");
    assert!(out.capture.text().contains("hostname a.example.net"));
    assert!(out.capture.text().contains("tag 20"));
    assert_eq!(names(&out, NodeKind::Vlan).len(), 1);
}

/// #524's ninth round: the sweep's filter was quadratic in the lines (80,000 VLAN descriptions
/// took 131 s). Four times the lines must take well under sixteen times as long.
#[test]
fn many_descriptions_read_in_linear_time() {
    let paste = |n: usize| {
        (0..n)
            .map(|i| {
                format!(
                    "net vlan /Common/v{i} {{\n    description \"rack {i}\"\n    tag {}\n}}\n",
                    1 + i % 4000
                )
            })
            .collect::<String>()
    };
    let time = |n: usize| {
        let p = paste(n);
        (0..3)
            .map(|_| {
                let t = std::time::Instant::now();
                let _ = read(&p);
                t.elapsed()
            })
            .min()
            .unwrap_or_default()
    };
    let (small, large) = (time(2_000), time(8_000));
    assert!(
        large < small * 8,
        "2,000 objects took {small:?} and 8,000 took {large:?}"
    );
}

/// #524's tenth round: a VLAN's member is kept only as an interface in its real shape or a trunk
/// the paste defines, and any object opening inside an open block, `sys global-settings {`
/// included, stops the reading.
#[test]
fn the_tenth_rounds_repros_are_destroyed() {
    for (paste, gone) in [
        (
            "net vlan /Common/v {\n    interfaces {\n        password \\\n        S3cretPw99\n    }\n    tag 20\n}\n",
            "S3cretPw99",
        ),
        (
            "net vlan /Common/v {\n    interfaces {\n        S3cretPw99 { }\n    }\n    tag 20\n}\n",
            "S3cretPw99",
        ),
        (
            "ltm profile http /Common/p {\nsys global-settings {\n    hostname Winter2026x\n}\n",
            "Winter2026x",
        ),
    ] {
        let text = read(paste).capture.text().to_owned();
        assert!(!text.contains(gone), "`{gone}` survives\n{paste}---\n{text}");
    }
    let out = read(
        "net trunk trunk1 {\n    interfaces {\n        1.3\n    }\n}\nnet vlan /Common/v {\n    interfaces {\n        1.1 { }\n        mgmt { }\n        trunk1 { }\n        trunk9 { }\n    }\n    tag 20\n}\n",
    );
    let text = out.capture.text();
    for kept in ["1.1 {", "mgmt {", "trunk1 {", "tag 20"] {
        assert!(text.contains(kept), "`{kept}` was lost\n{text}");
    }
    assert!(!text.contains("trunk9"), "{text}");
    // Nothing after `sys global-settings {` opening inside a block is read, even once the
    // braces balance again.
    let out = read(
        "ltm profile http /Common/p {\nsys global-settings {\n    hostname h1\n}\n}\nnet vlan /Common/v {\n    tag 20\n}\n",
    );
    assert_eq!(
        names(&out, NodeKind::Vlan).len(),
        0,
        "{}",
        out.capture.text()
    );
}

/// #539's check, 2026-12-22: a route domain's id is a number; a `%` is read only joined to its
/// address and only for an id a kept block defines; a route-domain line inside a script or a
/// quoted description names nothing; a quoted name makes no instance.
#[test]
fn route_domain_repros_from_the_check_are_destroyed() {
    let block = "net route-domain /Common/rd2 {\n    id 2\n}\n";
    for (paste, gone) in [
        ("net route-domain /Common/rd {\n    id hunter22\n}\n".to_owned(), "hunter22"),
        (format!("{block}net self /Common/s {{\n    address 10.1.20.2/24 % hunter22\n    vlan v20\n}}\n"), "hunter22"),
        (format!("{block}net route /Common/r {{\n    gw 10.1.20.1 % hunter22\n    network 0.0.0.0 % hunter22\n}}\n"), "hunter22"),
        (format!("{block}net self /Common/s {{\n    address 10.1.20.2/24 % 2\n    vlan v20\n}}\n"), "% 2"),
        (
            "ltm rule /Common/r1 {\nwhen HTTP_REQUEST {\nnet route-domain hunter22 {\n    id 7\n}\n}\n}\nnet self /Common/s {\n    address 10.1.20.2%7/24\n}\n".to_owned(),
            "hunter22",
        ),
        (
            "net vlan /Common/v {\n    description \"net route-domain hunter22 {\n    id 7\n}\"\n    tag 20\n}\nnet self /Common/s {\n    address 10.1.20.2%7/24\n}\n".to_owned(),
            "hunter22",
        ),
    ] {
        let out = read(&paste);
        let text = out.capture.text();
        assert!(!text.contains(gone), "`{gone}` survives\n{paste}---\n{text}");
        let instances = names(&out, NodeKind::RoutingInstance).join("\n");
        assert!(!instances.contains("hunter22"), "{instances}");
    }
    let out = read("net route-domain \"/Common/rd x\" {\n    id 2\n}\nnet self /Common/s {\n    address 10.1.20.2%2/24\n}\n");
    let instances = names(&out, NodeKind::RoutingInstance).join("\n");
    assert!(
        !instances.contains("\\\"") && !instances.contains("rd x"),
        "{instances}"
    );
    // Joined, with its block, it reads.
    let out = read(&format!(
        "{block}net self /Common/s {{\n    address 10.1.20.2%2/24\n    vlan v20\n}}\n"
    ));
    assert!(names(&out, NodeKind::RoutingInstance)
        .join("\n")
        .contains("rd2"));
    assert!(
        out.capture.text().contains("10.1.20.2%2/24"),
        "{}",
        out.capture.text()
    );
}

/// #539's check: a 150 KB paste with a 100,000-character name and 5,000 `%2` addresses took 44 s
/// and 1.47 GB. No word over 255 bytes is kept, and nothing resolves a `%ID` against the paste.
#[test]
fn a_long_name_and_many_route_domain_addresses_read_quickly() {
    let name = "a".repeat(100_000);
    let mut paste = format!("net route-domain /Common/{name} {{\n    id 2\n}}\nnet route-domain /Common/rd2 {{\n    id 2\n}}\nltm pool /Common/p {{\n    members {{\n");
    for i in 0..5_000 {
        paste += &format!(
            "        1.1.{}.{}%2:80 {{ address 1.1.1.1%2 }}\n",
            i / 250,
            i % 250
        );
    }
    paste += "    }\n}\n";
    let started = std::time::Instant::now();
    let out = read(&paste);
    let took = started.elapsed();
    assert!(!out.capture.text().contains(&name[..300]));
    assert!(took < std::time::Duration::from_secs(20), "took {took:?}");
}

/// #540's check: every line under a block is read with the block's whole path, so a long name cost
/// its length again on each line (a 100,000-character trunk name over 150 KB of lines took 165 s
/// and 2.47 GB). A block whose path holds a word over 255 bytes is read whole and destroyed;
/// nothing under it could be kept. The check's four shapes, each at its size.
#[test]
fn a_long_named_block_over_many_lines_reads_quickly() {
    let name = "a".repeat(100_000);
    let lines = |each: &str| each.repeat(150_000 / each.len());
    let shapes = [
        format!("net trunk {name} {{\n{}}}\n", lines("    a\n")),
        format!("ltm pool {name} {{\n{}}}\n", lines("    a\n")),
        format!("{name} {{\n{}}}\n", lines("    a { b }\n")),
        format!(
            "net trunk {name} {{\n    x {{ {}}}\n}}\n",
            "a ".repeat(75_000)
        ),
    ];
    for paste in &shapes {
        let started = std::time::Instant::now();
        let out = read(paste);
        let took = started.elapsed();
        assert!(!out.capture.text().contains(&name[..300]));
        assert!(took < std::time::Duration::from_secs(20), "took {took:?}");
    }
    // A trunk named in 255 bytes is read as before, and a VLAN keeps it as a member. (A name of
    // one letter repeated reads as a credential's shape and is destroyed whatever its length.)
    let short: String = "core-uplink-".repeat(22).chars().take(255).collect();
    let out = read(&format!("net trunk {short} {{\n    interfaces {{\n        1.1\n    }}\n}}\nnet vlan /Common/v {{\n    interfaces {{\n        {short} {{ }}\n    }}\n    tag 20\n}}\n"));
    let text = out.capture.text();
    assert!(text.contains("tag 20"), "{text}");
    assert!(
        text.contains(&format!("{short} {{ }}")),
        "the trunk is a member: {text}"
    );
}

/// What a misread after a limit would keep: a secret on a line inside a quoted description, read
/// as the virtual server's pool if the quote is lost.
const AFTER_A_LIMIT: &str = "ltm virtual /Common/v {\n    description \"w w w w w w w w w w w w w w w w w w w w\n    pool S3cretPw99\n    \"\n}\n";

/// The security round on #540: a limit that skipped a line and then read the next ones again lost
/// that line's braces and quotes, and kept the secret after it. Every limit fails closed: past it,
/// the secret in [`AFTER_A_LIMIT`] is in neither the capture nor the graph.
#[test]
fn past_every_limit_the_secret_after_it_is_destroyed() {
    let long = "a".repeat(300);
    let nested: String = (0..40)
        .map(|i| format!("{}b{i} {{\n", "    ".repeat(i + 1)))
        .collect();
    let closes: String = (0..41).map(|_| "}\n").collect();
    let limits = [
        // The statement cap, reached on the description's line, which opens the quote; the lines
        // after it are short enough to be read again were the cap not to latch.
        format!("x {{ {}}}\n", "a ".repeat(249_985)),
        // The word cap, reached on the same line.
        format!("{}\n", "a ".repeat(999_985)),
        // Both caps again, with the words split by a control character, NBSP or VT, which the
        // tokenizer splits at as it does at a space.
        format!("x {{ {}}}\n", "a\u{1}".repeat(249_985)),
        format!("{}\n", "a\u{a0}".repeat(999_985)),
        format!("{}\n", "a\u{b}".repeat(999_985)),
        // And with quotes glued together: `""` is a word, and `"a"b` two.
        format!("x {{ {}}}\n", "\"\"".repeat(249_985)),
        format!("x {{ {}}}\n", "\"a\"b".repeat(125_000)),
        format!("{}\n", "\"\"".repeat(999_985)),
        // A word over 255 bytes in a block's path.
        format!("net trunk {long} {{\n    a {{ \"open\n}}\n}}\n"),
        // More than 2 KB of names in a block's path.
        format!(
            "ltm pool p {{\n{}{}",
            (0..10)
                .map(|i| format!("    {}{i} {{\n", "c".repeat(250)))
                .collect::<String>(),
            "}\n".repeat(11)
        ),
        // Deeper than any tmsh prints.
        format!("ltm pool p {{\n{nested}{closes}"),
    ];
    for (at, limit) in limits.iter().enumerate() {
        let out = read(&format!("{limit}{AFTER_A_LIMIT}"));
        assert!(!holds(&out, "S3cretPw99"), "limit {at}");
    }
    // With no limit before it, the quote is read and the secret is destroyed too.
    assert!(!holds(&read(AFTER_A_LIMIT), "S3cretPw99"));
}

/// The security round on #540: a self IP naming a traffic group the paste never defines looked
/// its group up by walking every node, so 20,000 of them took 46 s (3.4 s on main, which did not
/// read the line). The lookup is a range over an index by name now, so the cost is linear. The
/// ratio is the test, since the whole cost differs between machines and builds: 8,000 selves are
/// timed against 2,000, each twice and the faster kept. In a debug build that gives 4.1, and 10.1
/// with the walk put back, so the bound of 7 sits well clear of both (#540's final check: a bound
/// of 2.75 for twice the selves was too near the 1.6 to 2.5 it measured, and failed on main).
#[test]
fn self_ips_naming_undefined_traffic_groups_read_in_linear_time() {
    let time = |n: usize| {
        let paste: String = (0..n)
            .map(|i| format!("net self s{i} {{\n    traffic-group g{i}\n}}\n"))
            .collect();
        (0..2)
            .map(|_| {
                let started = std::time::Instant::now();
                let out = read(&paste);
                let took = started.elapsed();
                assert_eq!(out.fragment.pending.len(), n);
                took
            })
            .min()
            .unwrap_or_default()
    };
    let quarter = time(2_000);
    let full = time(8_000);
    let ratio = full.as_secs_f64() / quarter.as_secs_f64().max(1e-3);
    assert!(ratio < 7.0, "2,000 took {quarter:?}, 8,000 took {full:?}");
}

/// #540's final check: one self IP with many lines naming groups the paste never defines was
/// still quadratic, in the check for a duplicate pending edge, which walked every earlier one
/// from the same self (60,000 lines took 21 s, 240,000 took 435 s). It looks up the same target
/// alone now. In a debug build 40,000 lines take 4.1 times what 10,000 do, and 10.6 times with
/// the walk put back; each is timed twice and the faster kept. Only the first line is read;
/// every later one is destroyed.
#[test]
fn one_self_ip_naming_many_undefined_traffic_groups_reads_in_linear_time() {
    let time = |n: usize| {
        let body: String = (0..n)
            .map(|i| format!("    traffic-group g{i}\n"))
            .collect();
        let paste = format!("net self s {{\n{body}}}\n");
        (0..2)
            .map(|_| {
                let started = std::time::Instant::now();
                let out = read(&paste);
                let took = started.elapsed();
                assert_eq!(out.fragment.pending.len(), 1);
                took
            })
            .min()
            .unwrap_or_default()
    };
    let quarter = time(10_000);
    let full = time(40_000);
    let ratio = full.as_secs_f64() / quarter.as_secs_f64().max(1e-3);
    assert!(ratio < 7.0, "10,000 took {quarter:?}, 40,000 took {full:?}");
    let out =
        read("net self s {\n    traffic-group g1\n    traffic-group g2\n    traffic-group g3\n}\n");
    let text = out.capture.text();
    assert!(text.contains("traffic-group g1"), "{text}");
    assert!(!text.contains("g2") && !text.contains("g3"), "{text}");
}

/// #540's check: the line cap does not bound words, and a list on one line gives a statement per
/// word. Past a million words, nothing more is read and each line is destroyed before its words
/// are split.
#[test]
fn past_a_million_words_nothing_more_is_read() {
    // Words as the tokenizer splits them: spaces, a control character, and quotes glued together
    // (`""` is a word, `"a"b` two), which a count of its own once missed. The last two reach the
    // statement cap instead, on one line of a list.
    let lines = [
        "a ".repeat(1_000_001),
        "a\u{1}".repeat(1_000_001),
        "\"\"".repeat(1_000_001),
        format!("x {{ {}}}", "\"\"".repeat(250_001)),
        format!("x {{ {}}}", "\"a\"b".repeat(125_001)),
        // 16 million glued `""` words in 16 MB, inside a pool: the count is the tokenizer's own,
        // so the line is stopped before it is split.
        format!("ltm pool p {{\n    x {{ {}}}\n}}", "\"\"".repeat(8_000_000)),
    ];
    for (at, line) in lines.iter().enumerate() {
        let paste = format!(
            "net vlan /Common/v1 {{\n    tag 10\n}}\n{line}\nnet vlan /Common/v2 {{\n    tag 20\n}}\n"
        );
        let started = std::time::Instant::now();
        let out = read(&paste);
        let took = started.elapsed();
        let text = out.capture.text();
        assert!(
            text.contains("tag 10"),
            "{at}: the paste before the cap reads"
        );
        assert!(!text.contains("tag 20"), "{at}: nothing after it does");
        assert!(
            took < std::time::Duration::from_secs(20),
            "{at}: took {took:?}"
        );
    }
}

/// #566's security round 1 (2026-12-25): four inputs that kept a second value, or took
/// quadratic time, on 752f8b4f. Each is the round's own.
#[test]
fn round_one_of_566_keeps_no_second_value() {
    let s = "Pw9Z.k2vXq7";
    let x = "x".repeat(90);
    let mut pastes = Vec::new();
    // 1. A list or quote marker in front of every line: the wrapped rest is read past it.
    for mark in ["> ", "- ", "| ", "1. "] {
        for (key, first) in [
            ("traffic-group", "/Common/traffic-group-local-only"),
            ("vlan", "/Common/internal"),
        ] {
            pastes.push(format!(
                "{mark}net self /Common/s1 {{\n{mark}    address 10.0.0.2/24\n{mark}    description {x}\n{mark}    {key} {first}\n{mark}    {key} {s}\n{mark}}}\n"
            ));
        }
        pastes.push(format!(
            "{mark}sys global-settings {{\n{mark}    description {x}\n{mark}    hostname bigip1.example.com\n{mark}    hostname {s}\n{mark}}}\n"
        ));
    }
    // 2. An escape code or a control byte where a space was: the words split there.
    for gap in ["\x1b[7m", "\x01", "\x08", "\0", "\x7f"] {
        pastes.push(format!(
            "net self /Common/s1 {{\n    address 10.0.0.2/24\n    password {x}\n    {gap}traffic-group traffic-group-local-only\n    traffic-group {s}\n}}\n"
        ));
        pastes.push(format!(
            "net self /Common/s1 {{\n    address 10.0.0.2/24\n    password {x}\n    traffic-group{gap}traffic-group-local-only\n    traffic-group {s}\n}}\n"
        ));
    }
    // 3. A key said after other words on its line.
    pastes.push(format!(
        "net self /Common/s2 {{\n    address 10.0.0.3/24 traffic-group traffic-group-local-only\n    traffic-group {s}\n}}\n"
    ));
    pastes.push(format!(
        "net self /Common/s2 {{\n    address 10.0.0.3/24\n    password {x}\n    address 10.0.0.3/24 traffic-group traffic-group-local-only\n    traffic-group {s}\n}}\n"
    ));
    for paste in &pastes {
        let out = read(paste);
        assert!(!holds(&out, s), "{paste:?}---\n{}", out.capture.text());
    }
}

/// #566's round 1, item 4: a block path of thousands of words under which hundreds of lines
/// wrap, or are read, took 35 s (34 s on main for read lines): every line copied the whole path
/// as each of its prefixes. Four times the path now costs about four times the time, not
/// sixteen.
#[test]
fn a_long_block_path_costs_linear_time_per_line() {
    let time = |words: usize, wrapped: bool| {
        let mut p = format!(
            "net self {}{{\n    d {}\n",
            "a ".repeat(words),
            "x".repeat(90)
        );
        let line = "y".repeat(80);
        for _ in 0..400 {
            if wrapped {
                p.push_str(&line);
            } else {
                p.push_str("    ");
                p.push_str(&line);
            }
            p.push('\n');
        }
        p.push_str("}\n");
        let t = std::time::Instant::now();
        read(&p);
        t.elapsed().as_secs_f64()
    };
    for wrapped in [true, false] {
        time(250, wrapped);
        let small = time(500, wrapped);
        let big = time(2000, wrapped);
        assert!(
            big / small < 7.0,
            "wrapped {wrapped}: {big:.3} s at 2,000 words against {small:.3} s at 500"
        );
    }
}

/// #566's security round 2 (2026-12-25): four shapes where a second value stands. In each, the
/// value kept is the one value the binder read, bound as the field (the self's traffic group,
/// the device's hostname, the virtual's SNAT pool), and no earlier value reached the design: the
/// earlier one was destroyed unread. That is the class README-bigip.md names, a paste no worse
/// than one holding the single line. None is a value kept as unread text.
#[test]
fn round_two_of_566_keeps_only_a_value_it_read() {
    let s = "Pw9Z.k2vXq7";
    let x = "x".repeat(90);
    // (the paste, the line kept, an earlier value that must not be in the design, where it had one)
    let read_once = [
        // 1. A key after other words that opens braces.
        (format!("net self /Common/s1 {{\n    address 10.0.0.2/24 traffic-group {{ }}\n    traffic-group {s}\n}}\n"), format!("    traffic-group {s}"), None),
        (format!("net self /Common/s1 {{\n    address 10.0.0.2/24 traffic-group {{ traffic-group-local-only }}\n    traffic-group {s}\n}}\n"), format!("    traffic-group {s}"), Some("traffic-group-local-only")),
        (format!("sys global-settings {{\n    gui-setup disabled hostname {{ }}\n    hostname {s}\n}}\n"), format!("    hostname {s}"), None),
        // 2. The nested SNAT pool, after other words or as a wrapped rest.
        (format!("ltm virtual /Common/v {{\n    destination 10.0.0.9:80\n    mirror disabled source-address-translation {{ pool /Common/sp1 }}\n    source-address-translation {{\n        pool {s}\n    }}\n}}\n"), format!("        pool {s}"), Some("sp1")),
        (format!("ltm virtual /Common/v {{\n    description {x}\nsource-address-translation {{ type snat pool /Common/sp1 }}\n    source-address-translation {{\n        pool {s}\n    }}\n}}\n"), format!("        pool {s}"), Some("sp1")),
        // 3. A key inside a credential's destroyed tail.
        (format!("net self /Common/s1 {{\n    address 10.0.0.2/24\n    password x traffic-group traffic-group-local-only\n    traffic-group {s}\n}}\n"), format!("    traffic-group {s}"), Some("traffic-group-local-only")),
        // 4. A block holding only a comment.
        (format!("net self /Common/s1 {{\n    address 10.0.0.2/24\n    traffic-group {{\n    # c\n    }}\n    traffic-group {s}\n}}\n"), format!("    traffic-group {s}"), Some("# c")),
    ];
    for (paste, kept, earlier) in &read_once {
        let out = read(paste);
        let text = out.capture.text();
        let design = format!("{:?}", out.fragment);
        assert!(text.lines().any(|l| l == kept), "{paste:?}---\n{text}");
        assert!(
            design.contains(&format!("Identifier(\"{s}\")")),
            "{paste:?}: not read as a field"
        );
        assert!(
            earlier.is_none_or(|e| !design.contains(e)),
            "{paste:?}: an earlier value was read too"
        );
    }
    // The braces form said twice on one line is a value said again, and destroyed.
    let out = read(&format!(
        "net self /Common/s1 {{ address 10.0.0.2/24 traffic-group {{ }} traffic-group {s} }}\n"
    ));
    assert!(!holds(&out, s));
}
