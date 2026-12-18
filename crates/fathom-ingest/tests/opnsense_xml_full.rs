//! MOD-9 (#413): the rest of an OPNsense `config.xml`, read from the sanitised
//! sample `corpus/dict/opnsense/samples/config-xml-full.xml` (interface
//! addresses, static routes, port forwards, outbound NAT, legacy and MVC filter
//! rules) and the credentials that sample carries at the lengths a real box
//! writes them (CLAUDE.md rule 2).
//!
//! No secret is typed in this file. Each is pulled out of the sample by its tag,
//! its length is checked (an 80-character API key, a 44-character WireGuard key,
//! a 2048-bit OpenVPN static key block, a base64 PEM private key, an 8-character
//! PSK), and then every bytes-bearing line of it must be absent from everything
//! the reader returns: the stored capture, the fragment, the ledger, the residue,
//! the drop manifest and its counts (`{:?}` of the whole output).

use std::path::{Path, PathBuf};

use fathom_ingest::bind::{FragNode, Fragment};
use fathom_ingest::dict::Dictionary;
use fathom_ir::generated::ir_types::NodeKind;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate lives two levels under the repo root")
        .to_path_buf()
}

fn sample() -> String {
    std::fs::read_to_string(repo_root().join("corpus/dict/opnsense/samples/config-xml-full.xml"))
        .expect("the sample is checked in")
}

fn run(paste: &str) -> fathom_ingest::IngestOutput {
    let dict =
        Dictionary::load_platform(&repo_root(), "opnsense").expect("opnsense dictionary loads");
    fathom_ingest::xml::ingest_xml(paste.as_bytes(), &dict).expect("within the caps")
}

fn nodes_of(f: &Fragment, kind: NodeKind) -> Vec<&FragNode> {
    f.nodes.iter().filter(|n| n.kind == kind).collect()
}

/// What a node's fields are, as text: `"IpPrefix(IpPrefix { addr: ..."`.
fn shown(n: &FragNode) -> String {
    n.fields
        .iter()
        .map(|f| format!("{:?}", f.value))
        .collect::<Vec<_>>()
        .join(" | ")
}

fn any_shows(f: &Fragment, kind: NodeKind, needle: &str) -> bool {
    nodes_of(f, kind).iter().any(|n| shown(n).contains(needle))
}

/// Every text content of `<tag>...</tag>` in the sample, untrimmed lines kept.
fn texts(xml: &str, tag: &str) -> Vec<String> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some(at) = rest.find(&open) {
        let body = &rest[at + open.len()..];
        let Some(end) = body.find(&close) else { break };
        let text = body[..end].trim();
        if !text.is_empty() && !text.contains('<') {
            found.push(text.to_owned());
        }
        rest = &body[end + close.len()..];
    }
    found
}

/// The pieces of a secret that must not appear: the whole value, each of its
/// lines, and each `|`-separated field of an API key blob, those of eight
/// characters or more (a shorter piece is not unique enough to search for, and
/// the eight-character PSK is checked whole).
fn pieces(value: &str) -> Vec<String> {
    let mut out = vec![value.to_owned()];
    for line in value.lines() {
        for part in line.split('|') {
            if part.len() >= 8 && !part.starts_with('#') && !part.starts_with("-----") {
                out.push(part.to_owned());
            }
        }
    }
    out
}

/// Every tag that carries a credential in the sample, with the label the gate
/// gives it. The tags are the ones `secrets-xml.yaml` lists, with the file and
/// date beside each there.
const SECRET_TAGS: [(&str, &str); 20] = [
    ("password", "password"),
    ("apikeys", "password"),
    ("key", "password"),
    ("secret", "password"),
    ("otp_seed", "psk"),
    ("ldap_bindpw", "password"),
    ("radius_secret", "password"),
    ("prv", "cert-key"),
    ("privkey", "cert-key"),
    ("psk", "psk"),
    ("pre-shared-key", "psk"),
    ("Key", "psk"),
    ("privateKey", "cert-key"),
    ("community", "snmp-community"),
    ("enckey", "psk"),
    ("tls", "psk"),
    ("shared_key", "psk"),
    ("auth_pass", "password"),
    ("proxy_passwd", "password"),
    ("auth-gen-token-secret", "psk"),
];

fn secrets_in(xml: &str) -> Vec<(String, String, String)> {
    let mut all = Vec::new();
    for (tag, label) in SECRET_TAGS {
        for v in texts(xml, tag) {
            all.push((tag.to_owned(), label.to_owned(), v));
        }
    }
    all
}

#[test]
fn the_sample_carries_every_credential_at_a_real_length() {
    let xml = sample();
    let all = secrets_in(&xml);
    let by = |tag: &str| -> Vec<&String> {
        all.iter()
            .filter(|(t, _, _)| t == tag)
            .map(|(_, _, v)| v)
            .collect()
    };
    // User password hashes: bcrypt, 60 characters.
    assert!(by("password")
        .iter()
        .any(|v| v.len() == 60 && v.starts_with("$2y$")));
    // API key: 80 characters; the secret is 80 (legacy item) or a 106-character
    // crypt hash (the stored form of the model's `apikeys` blob).
    assert!(by("key").iter().any(|v| v.len() == 80));
    assert!(by("secret").iter().any(|v| v.len() == 80));
    assert!(by("apikeys")
        .iter()
        .any(|v| v.split('|').next().is_some_and(|k| k.len() == 80)));
    assert!(by("apikeys")
        .iter()
        .any(|v| v.split('|').nth(1).is_some_and(|s| s.len() == 106)));
    // WireGuard private and pre-shared keys: 44 characters of base64.
    assert!(by("privkey").iter().all(|v| v.len() == 44));
    assert!(by("psk").iter().any(|v| v.len() == 44));
    // IPsec pre-shared key, short.
    assert!(by("Key").iter().any(|v| v.len() == 8));
    // Certificate and CA private keys: base64 of a PEM, 2 kB.
    assert!(by("prv").iter().all(|v| v.len() > 2000));
    // OpenVPN static key: the block a box writes, sixteen lines of 32 hex digits.
    let block = by("key")
        .into_iter()
        .find(|v| v.contains("BEGIN OpenVPN Static key V1"))
        .expect("an OpenVPN static key block");
    let hex: Vec<&str> = block
        .lines()
        .filter(|l| l.len() == 32 && l.bytes().all(|b| b.is_ascii_hexdigit()))
        .collect();
    assert_eq!(hex.len(), 16, "2048 bits are sixteen lines of 128");
}

#[test]
fn no_credential_survives_anywhere_in_what_the_reader_returns() {
    let xml = sample();
    let out = run(&xml);
    let everything = format!("{out:?}");
    let capture = out.capture.text();
    let all = secrets_in(&xml);
    assert!(
        all.len() >= 25,
        "the sample lost credentials: {}",
        all.len()
    );
    for (tag, _, value) in &all {
        for piece in pieces(value) {
            assert!(
                !capture.contains(&piece),
                "<{tag}> survived the gate: {}...",
                &piece[..piece.len().min(6)]
            );
            assert!(
                !everything.contains(&piece),
                "<{tag}> reached the output: {}...",
                &piece[..piece.len().min(6)]
            );
        }
    }
}

/// The label tells the reader what kind of secret was destroyed; every tag in
/// the table must have left a marker of its label.
#[test]
fn each_credential_tag_carries_its_label() {
    let xml = sample();
    let out = run(&xml);
    let capture = out.capture.text();
    for (tag, label, _) in secrets_in(&xml) {
        let marker = format!("<{tag}><REDACTED:{label}></{tag}>");
        assert!(capture.contains(&marker), "no {marker}");
    }
    // The OpenVPN model key spans lines; its tag still closes on a marker.
    assert!(!capture.contains("OpenVPN Static key"));
}

/// The same sample again, but every element renamed one level up: no entry
/// reads it, so the allowlist (not a name list) destroys the credential too.
#[test]
fn a_credential_under_a_tag_nobody_listed_is_destroyed_anyway() {
    let xml = sample()
        .replace("<privkey>", "<surprise>")
        .replace("</privkey>", "</surprise>");
    let out = run(&xml);
    for v in texts(&sample(), "privkey") {
        assert!(!out.capture.text().contains(&v));
        assert!(!format!("{out:?}").contains(&v));
    }
}

#[test]
fn addresses_bind_with_their_prefix_length() {
    let out = run(&sample());
    let f = &out.fragment;
    for want in [
        "addr: 192.168.1.1, prefix_len: 24",
        "addr: 10.10.10.1, prefix_len: 24",
        "addr: 2001:db8:10::1, prefix_len: 64",
        "addr: 198.51.100.2, prefix_len: 29",
    ] {
        assert!(any_shows(f, NodeKind::Address, want), "no Address {want}");
    }
    assert_eq!(
        nodes_of(f, NodeKind::Address).len(),
        4,
        "dhcp, dhcp6 and track6 are methods, not addresses"
    );
    // The WAN is `dhcp`/`dhcp6`: an interface with no unit and no address.
    let capture = out.capture.text();
    assert!(capture.contains("<ipaddr>dhcp</ipaddr>"));
    assert!(capture.contains("<subnet>24</subnet>"));
}

#[test]
fn a_method_is_not_an_address_even_with_a_number_beside_it() {
    let out = run(
        r#"<opnsense><hostname>x</hostname><interfaces><wan><if>igb0</if><ipaddr>dhcp</ipaddr><subnet>24</subnet><ipaddrv6>track6</ipaddrv6><subnetv6>64</subnetv6></wan></interfaces></opnsense>"#,
    );
    assert!(nodes_of(&out.fragment, NodeKind::Address).is_empty());
    assert!(nodes_of(&out.fragment, NodeKind::LogicalUnit).is_empty());
}

#[test]
fn static_routes_bind_with_the_gateways_address() {
    let out = run(&sample());
    let f = &out.fragment;
    let routes = nodes_of(f, NodeKind::StaticRoute);
    assert_eq!(routes.len(), 3, "on, with a gateway that has an address");
    for (dest, hop) in [
        ("addr: 172.16.0.0, len: 16", "10.10.10.254"),
        ("addr: 10.99.0.0, len: 24", "198.51.100.1"),
        ("addr: 2001:db8:77::, len: 48", "2001:db8:10::fe"),
    ] {
        assert!(
            routes.iter().any(|r| {
                let s = shown(r);
                s.contains(dest) && s.contains(hop)
            }),
            "no route {dest} via {hop}"
        );
    }
    // 192.0.2.0/24 goes through WAN_DHCP, a gateway with no address of its own;
    // 10.77.0.0/16 is switched off. Neither binds.
    assert!(!any_shows(f, NodeKind::StaticRoute, "192.0.2.0"));
    assert!(!any_shows(f, NodeKind::StaticRoute, "10.77.0.0"));
    assert_eq!(nodes_of(f, NodeKind::RoutingInstance).len(), 1);
}

#[test]
fn nat_binds_by_kind_and_leaves_off_rules_unread() {
    let out = run(&sample());
    let f = &out.fragment;
    // Outbound: one translation to a pool, one `nonat`. The rule with no
    // `uuid` has no name in the file and is not read.
    assert!(any_shows(f, NodeKind::NatPool, "203.0.113.5"));
    assert!(any_shows(f, NodeKind::NatRule, "Off"));
    // Port forwards: two to a pool with its port; `nordr` is `Off`; the
    // disabled one is not read at all.
    assert!(any_shows(f, NodeKind::NatPool, "192.168.1.10"));
    assert!(any_shows(f, NodeKind::NatPool, "L4Port(8443)"));
    assert!(any_shows(f, NodeKind::NatRule, "L4Port(443)"));
    assert!(any_shows(f, NodeKind::NatRule, "L4Port(80)"));
    assert!(any_shows(f, NodeKind::NatPool, "192.168.1.20"));
    // The MVC sections: source, 1:1 and NPTv6, each a set of its own.
    assert!(any_shows(f, NodeKind::NatPool, "203.0.113.6"));
    assert!(any_shows(
        f,
        NodeKind::NatRule,
        "Static(IpPrefix { addr: 203.0.113.50, len: 32 })"
    ));
    assert!(any_shows(
        f,
        NodeKind::NatRule,
        "Static(IpPrefix { addr: 2001:db8:abcd::, len: 64 })"
    ));
    let sets: Vec<String> = nodes_of(f, NodeKind::NatRuleSet)
        .iter()
        .map(|n| shown(n))
        .collect();
    for name in ["outbound", "port-forward", "snatrules", "onetoone", "npt"] {
        assert!(
            sets.iter().any(|s| s.contains(name)),
            "no set {name}: {sets:?}"
        );
    }
    assert_eq!(sets.len(), 5);
    // Four port forwards in the file, one disabled: three rules there (two
    // pools, one `Off`), two outbound, two source, one 1:1, one NPTv6.
    assert_eq!(nodes_of(f, NodeKind::NatRule).len(), 9);
}

#[test]
fn filter_rules_bind_legacy_and_model_as_two_sets() {
    let out = run(&sample());
    let f = &out.fragment;
    assert_eq!(nodes_of(f, NodeKind::PolicySet).len(), 2);
    let rules = nodes_of(f, NodeKind::SecurityPolicy);
    // Legacy: two with a uuid (one switched off); a third has none and is not
    // read. Model: four.
    assert_eq!(rules.len(), 6);
    assert!(any_shows(
        f,
        NodeKind::SecurityPolicy,
        "Legacy: LAN to anywhere"
    ));
    assert!(any_shows(
        f,
        NodeKind::SecurityPolicy,
        "IoT cannot reach the LAN"
    ));
    assert!(any_shows(f, NodeKind::SecurityPolicy, "Deny"));
    assert!(any_shows(f, NodeKind::SecurityPolicy, "Permit"));
    // A rule switched off binds `enabled: false`.
    assert!(rules.iter().any(|r| {
        let s = shown(r);
        s.contains("Old rule, switched off") && s.contains("Bool(false)")
    }));
    // The rule with no `uuid` has no name to bind under.
    assert!(!any_shows(f, NodeKind::SecurityPolicy, "no uuid"));
    assert!(!out.capture.text().contains("Legacy, no uuid"));
}

/// MOD-12: Unbound and dnsmasq are DnsServers on the firewall, and the forwarders Unbound is given for
/// every name are bound. A forward for one domain has no edge to point at, a disabled forwarder is
/// off, and a dnsmasq domain override is a per-domain forward: none of those is read, and their
/// addresses and names are destroyed and counted.
#[test]
fn dns_servers_and_their_forwarders_are_bound() {
    let out = run(&sample());
    let f = &out.fragment;
    let servers = nodes_of(f, NodeKind::DnsServer);
    assert_eq!(servers.len(), 2, "one Unbound and one dnsmasq");
    let unbound = servers
        .iter()
        .find(|n| shown(n).contains("Unbound"))
        .expect("an Unbound");
    assert!(shown(unbound).contains("Resolver"), "{}", shown(unbound));
    // Both for every name, in the order the file lists them; not the one for corp.example, not the off one.
    let text = shown(unbound);
    assert!(
        text.contains("1.1.1.1") && text.contains("9.9.9.9"),
        "{text}"
    );
    assert!(text.find("1.1.1.1") < text.find("9.9.9.9"), "{text}");
    for not in ["192.0.2.53", "203.0.113.77"] {
        assert!(!text.contains(not), "{not} was bound: {text}");
    }
    let dnsmasq = servers
        .iter()
        .find(|n| shown(n).contains("Dnsmasq"))
        .expect("a dnsmasq");
    assert!(!shown(dnsmasq).contains("192.0.2.54"), "{}", shown(dnsmasq));
    // Both are the firewall's own: owned by the device the file is a configuration of.
    for s in &servers {
        assert_eq!(s.owner.map(|o| o.0), Some(0));
    }

    // What was not read is not kept: the per-domain forward and the override, their domains and the
    // address of the off forwarder.
    let capture = out.capture.text();
    for gone in [
        "192.0.2.53",
        "corp.example",
        "192.0.2.54",
        "lab.example",
        "203.0.113.77",
        "the lab's own resolver",
        "cloudflare-dns.com",
    ] {
        assert!(!capture.contains(gone), "{gone} was kept:\n{capture}");
    }
}

/// Unbound's own switch is read as OPNsense reads it, and nothing the file does not say is made up.
#[test]
fn a_dns_server_is_there_only_when_it_is_switched_on() {
    let servers = |xml: &str| -> Vec<String> {
        nodes_of(&run(xml).fragment, NodeKind::DnsServer)
            .iter()
            .map(|n| shown(n))
            .collect()
    };
    let dot = |domain: &str, enabled: &str, kind: &str, server: &str| {
        format!(
            r#"<dot uuid="5a17c0de-0000-4024-b746-ccca3dd05f7{kind:.1}"><enabled>{enabled}</enabled><type>{kind}</type>{domain}<server>{server}</server></dot>"#
        )
    };
    let model = |general: &str, dots: &str| {
        format!(
            "<opnsense><OPNsense><unboundplus>{general}<dots>{dots}</dots></unboundplus></OPNsense></opnsense>"
        )
    };
    // On, with a forwarder.
    let on = servers(&model(
        "<general><enabled>1</enabled></general>",
        &dot("<domain/>", "1", "forward", "9.9.9.9"),
    ));
    assert_eq!(on.len(), 1);
    assert!(on[0].contains("9.9.9.9"), "{on:?}");
    // Off: forwarders configured on an Unbound that is not running make no server.
    assert!(servers(&model(
        "<general><enabled>0</enabled></general>",
        &dot("<domain/>", "1", "forward", "9.9.9.9"),
    ))
    .is_empty());
    assert!(servers(&model("", &dot("<domain/>", "1", "forward", "9.9.9.9"))).is_empty());
    // A forwarder with a domain, or off, or with no address, or no `type`: the server is there, with none.
    for dots in [
        dot("<domain>corp.example</domain>", "1", "forward", "9.9.9.9"),
        dot("<domain/>", "0", "forward", "9.9.9.9"),
        dot("<domain/>", "1", "forward", "dns.example"),
        dot("<domain/>", "1", "dot", "not-an-address"),
        r#"<dot uuid="5a17c0de-0000-4024-b746-ccca3dd05f79"><enabled>1</enabled><server>9.9.9.9</server></dot>"#
            .to_owned(),
    ] {
        let s = servers(&model("<general><enabled>1</enabled></general>", &dots));
        assert_eq!(s.len(), 1, "{dots}");
        assert!(!s[0].contains("9.9.9.9"), "{dots}: {s:?}");
    }
    // The legacy switch, as Migrations/M1_0_5.php reads it: there at all.
    for legacy in [
        "<unbound><enable>1</enable></unbound>",
        "<unbound><enable/></unbound>",
    ] {
        let s = servers(&format!("<opnsense>{legacy}</opnsense>"));
        assert_eq!(s.len(), 1, "{legacy}");
    }
    assert!(
        servers("<opnsense><unbound><forwarding>1</forwarding></unbound></opnsense>").is_empty()
    );
    // Where the model has `general`, it decides.
    assert!(servers(
        "<opnsense><unbound><enable/></unbound><OPNsense><unboundplus><general><enabled>0</enabled></general><dots>\
         <dot uuid=\"u1\"><enabled>1</enabled><type>forward</type><server>9.9.9.9</server></dot></dots>\
         </unboundplus></OPNsense></opnsense>"
    )
    .iter()
    .all(|s| !s.contains("9.9.9.9")));
    // dnsmasq: on at `1`; a box that has the section and not the switch has no server.
    assert_eq!(
        servers("<opnsense><dnsmasq><enable>1</enable></dnsmasq></opnsense>").len(),
        1
    );
    assert!(servers("<opnsense><dnsmasq><enable>0</enable></dnsmasq></opnsense>").is_empty());
    assert!(servers("<opnsense><dnsmasq><port>53053</port></dnsmasq></opnsense>").is_empty());
}

/// The output is a function of the paste alone.
#[test]
fn the_same_paste_reads_the_same_way_twice() {
    let a = format!("{:?}", run(&sample()));
    let b = format!("{:?}", run(&sample()));
    assert_eq!(a, b);
}

/// An echoed value (the counts, the residue, the ledger) never carries pasted
/// text other than kept names: nothing in the output has the descriptions of
/// the sample's rules that the reader did not bind, such as a route's `descr`.
#[test]
fn what_is_not_read_is_not_kept() {
    let out = run(&sample());
    let capture = out.capture.text();
    for gone in ["through a dynamic gateway", "remote office"] {
        assert!(!capture.contains(gone), "{gone} was kept");
    }
}

/// A prefix length that is not one, or past the family's width, binds no
/// address; nor does text where an address belongs.
#[test]
fn a_bad_prefix_or_address_binds_nothing() {
    for (a, p) in [
        ("10.0.0.1", "99"),
        ("10.0.0.1", "abc"),
        ("10.0.0.1", "-1"),
        ("not-an-address", "24"),
        ("10.0.0.1/24", "24"),
    ] {
        let out = run(&format!(
            "<opnsense><interfaces><lan><if>igb1</if><ipaddr>{a}</ipaddr><subnet>{p}</subnet></lan></interfaces></opnsense>"
        ));
        assert!(
            nodes_of(&out.fragment, NodeKind::Address).is_empty(),
            "{a}/{p} bound an Address"
        );
    }
}

/// A route whose network is not a prefix binds no route: the join is made only
/// from values that parse.
#[test]
fn a_route_with_a_bad_network_binds_nothing() {
    for net in ["172.16.0.0/99", "lab-net", "172.16.0.0/16/1"] {
        let out = run(&format!(
            r#"<opnsense><OPNsense><Gateways><gateway_item uuid="a1"><name>GW</name><gateway>10.0.0.254</gateway></gateway_item></Gateways></OPNsense>
<staticroutes><route uuid="b2"><network>{net}</network><gateway>GW</gateway><enabled>1</enabled></route></staticroutes></opnsense>"#
        ));
        assert!(
            nodes_of(&out.fragment, NodeKind::StaticRoute).is_empty(),
            "{net} bound a route"
        );
    }
}
