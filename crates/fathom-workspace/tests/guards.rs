//! The guards (`src/guards.rs`): what each refuses, that every refusal comes back, and that
//! data stored before a guard existed keeps opening and saving.

use fathom_canon::Json;
use fathom_graph::{
    Actor, BatchId, Confidence, ElementId, Graph, NodeId, Op, Origin, ProvenanceId,
    ProvenanceRecord, Timestamp, UserId,
};
use fathom_id::Ulid;
use fathom_ir::generated::ir_types::{
    DeviceField, DeviceRole, EdgeKind, HostnameField, NodeKind, WifiNetworkField,
};
use fathom_ir::scalar::{Fqdn, Text};
use fathom_workspace::{
    apply_change, guard_change, guard_save, guards_apply_to, read_plain, refusal_words,
    write_plain, Change, Refusal,
};

const AT: u64 = 1_700_000_000_000;

fn ulid(n: u128) -> Ulid {
    Ulid::from_parts(AT, n).expect("48-bit timestamp")
}

fn by() -> Actor {
    Actor::User(UserId(ulid(7)))
}

fn prov(n: u128) -> ProvenanceRecord {
    ProvenanceRecord {
        id: ProvenanceId(ulid(1_000_000 + n)),
        origin: Origin::Hand,
        asserted_at: Timestamp(AT),
        asserted_by: by(),
        confidence: Confidence::Asserted,
        supersedes: None,
    }
}

/// The last batch of `g` as a change, with `values` for its `set` ops in op order.
fn change_of(g: &Graph, values: Vec<Json>) -> Change {
    let batch = g.log().last().expect("a batch").clone();
    let mut provenance: Vec<ProvenanceRecord> = batch
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::AddNode { prov, .. } | Op::AddEdge { prov, .. } | Op::SetField { prov, .. } => {
                Some(g.provenance(*prov).expect("recorded").clone())
            }
            Op::Tombstone { .. } | Op::Revive { .. } => None,
        })
        .collect();
    provenance.sort_by_key(|r| r.id);
    provenance.dedup_by_key(|r| r.id);
    Change {
        batch,
        provenance,
        values,
    }
}

fn s(text: &str) -> Json {
    Json::Str(text.to_owned())
}

/// A design holding one Site-less WifiNetwork whose ssid is `ssid`, as an old build stored it.
fn with_network(ssid: &str) -> (Graph, NodeId) {
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(1)), "old").unwrap();
    let net = g
        .insert_node(NodeKind::WifiNetwork, ulid(10), prov(1))
        .unwrap();
    g.set_field(
        net.into(),
        WifiNetworkField::Ssid.key(),
        Text(ssid.into()),
        prov(2),
    )
    .unwrap();
    g.end_batch().unwrap();
    (g, net)
}

/// The refusals of one change that sets `ssid` on a new network.
fn set_ssid(ssid: &str) -> Vec<Refusal> {
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(2)), "new network").unwrap();
    let net = g
        .insert_node(NodeKind::WifiNetwork, ulid(11), prov(3))
        .unwrap();
    g.set_field(
        net.into(),
        WifiNetworkField::Ssid.key(),
        Text(ssid.into()),
        prov(4),
    )
    .unwrap();
    g.end_batch().unwrap();
    guard_change(&Graph::new(), &change_of(&g, vec![s(ssid)]))
}

fn codes(r: &[Refusal]) -> Vec<&'static str> {
    r.iter().map(|x| x.code).collect()
}

#[test]
fn an_ssid_is_one_to_thirty_two_octets_not_characters() {
    assert!(set_ssid("guest").is_empty());
    assert!(set_ssid(&"a".repeat(32)).is_empty());
    assert_eq!(codes(&set_ssid(&"a".repeat(33))), ["ssid-too-long"]);

    // 16 x "é" is 16 characters and 32 octets: kept. 17 is 34: refused.
    assert!(set_ssid(&"é".repeat(16)).is_empty());
    assert_eq!(codes(&set_ssid(&"é".repeat(17))), ["ssid-too-long"]);
    // 11 x "€" is 11 characters and 33 octets: refused, though it is short to the eye.
    let r = set_ssid(&"€".repeat(11));
    assert_eq!(codes(&r), ["ssid-too-long"]);
    assert!(r[0].words.contains("33"), "{}", r[0].words);
    assert_eq!(r[0].field, "ssid");
}

#[test]
fn a_blank_ssid_is_refused() {
    assert_eq!(codes(&set_ssid("")), ["ssid-blank"]);
    assert_eq!(codes(&set_ssid("   \t")), ["ssid-blank"]);
    assert!(set_ssid(" cafe wifi ").is_empty());
}

#[test]
fn a_dns_server_may_not_forward_to_itself_but_may_forward_to_another() {
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(3)), "dns").unwrap();
    let a = g
        .insert_node(NodeKind::DnsServer, ulid(20), prov(5))
        .unwrap();
    let b = g
        .insert_node(NodeKind::DnsServer, ulid(21), prov(6))
        .unwrap();
    g.insert_edge(EdgeKind::Forwards, ulid(30), a, b, prov(7))
        .unwrap();
    g.insert_edge(EdgeKind::Forwards, ulid(31), a, a, prov(8))
        .unwrap();
    g.end_batch().unwrap();
    let r = guard_change(&Graph::new(), &change_of(&g, vec![]));
    assert_eq!(codes(&r), ["forwards-itself"]);
    assert_eq!(r[0].field, "");
    assert!(matches!(r[0].element, ElementId::Edge(e) if e.ulid == ulid(31)));
}

#[test]
fn any_device_may_broadcast_a_network() {
    // A server can run hostapd; the role is not a guard's business.
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(4)), "wifi").unwrap();
    let dev = g.insert_node(NodeKind::Device, ulid(40), prov(9)).unwrap();
    g.set_field(
        dev.into(),
        DeviceField::Role.key(),
        DeviceRole::Server,
        prov(10),
    )
    .unwrap();
    let net = g
        .insert_node(NodeKind::WifiNetwork, ulid(41), prov(11))
        .unwrap();
    g.insert_edge(EdgeKind::Broadcasts, ulid(42), dev, net, prov(12))
        .unwrap();
    g.end_batch().unwrap();
    assert!(guard_change(&Graph::new(), &change_of(&g, vec![s("server")])).is_empty());
}

fn set_hostname(name: &str) -> Vec<Refusal> {
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(5)), "name").unwrap();
    let h = g
        .insert_node(NodeKind::Hostname, ulid(50), prov(13))
        .unwrap();
    g.set_field(
        h.into(),
        HostnameField::Name.key(),
        Fqdn(name.into()),
        prov(14),
    )
    .unwrap();
    g.end_batch().unwrap();
    guard_change(&Graph::new(), &change_of(&g, vec![s(name)]))
}

#[test]
fn a_hostname_must_carry_its_domain() {
    assert_eq!(codes(&set_hostname("localhost")), ["hostname-one-label"]);
    assert!(set_hostname("nas.home.arpa").is_empty());
}

#[test]
fn a_hostname_the_scalar_refuses_is_refused_in_words_not_skipped() {
    let long_label = format!("{}.example.net", "a".repeat(64));
    let too_long = format!("{}.net", ["abcdefghi"; 28].join("."));
    assert!(too_long.len() > 253);
    for (name, says) in [
        ("café.example.net", "letters a to z"),
        ("photos..example.net", "no empty part"),
        (".example.net", "no empty part"),
        (long_label.as_str(), "at most 63"),
        ("-photos.example.net", "start or end with a hyphen"),
        ("photos-.example.net", "start or end with a hyphen"),
        (too_long.as_str(), "at most 253"),
        ("photos_1.example.net", "letters a to z"),
        ("Photos.Example.NET", "lowercase"),
        ("photos.example.net.", "no dot at the end"),
        ("", "no empty part"),
    ] {
        let r = set_hostname(name);
        assert_eq!(codes(&r), ["value-not-valid"], "{name:?}");
        assert_eq!(r[0].field, "name", "{name:?}");
        assert!(r[0].words.contains(says), "{name:?}: {}", r[0].words);
        assert!(
            r[0].words.contains(&format!("\"{name}\"")),
            "{}",
            r[0].words
        );
    }
    // What the scalar takes is still let through, and a single label is still its own refusal.
    assert!(set_hostname("photos.example.net").is_empty());
    assert!(set_hostname("a.b").is_empty());
    assert_eq!(codes(&set_hostname("nas")), ["hostname-one-label"]);
}

#[test]
fn a_value_of_the_wrong_shape_is_refused_in_general_words() {
    // An SSID sent as a number: no guard can read it, so it is not a pass.
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(12)), "ssid").unwrap();
    let net = g
        .insert_node(NodeKind::WifiNetwork, ulid(12), prov(30))
        .unwrap();
    g.set_field(
        net.into(),
        WifiNetworkField::Ssid.key(),
        Text("x".into()),
        prov(31),
    )
    .unwrap();
    g.end_batch().unwrap();
    let r = guard_change(&Graph::new(), &change_of(&g, vec![Json::Bool(true)]));
    assert_eq!(codes(&r), ["value-not-valid"]);
    assert_eq!(r[0].field, "ssid");
    assert!(r[0].words.contains("must be"), "{}", r[0].words);

    // A field with no guard row is left to the change's own refusal.
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(13)), "note").unwrap();
    let net = g
        .insert_node(NodeKind::WifiNetwork, ulid(13), prov(32))
        .unwrap();
    g.set_field(
        net.into(),
        WifiNetworkField::Note.key(),
        Text("x".into()),
        prov(33),
    )
    .unwrap();
    g.end_batch().unwrap();
    assert!(guard_change(&Graph::new(), &change_of(&g, vec![Json::Bool(true)])).is_empty());
}

#[test]
fn a_whole_saved_design_cannot_hold_a_value_the_field_does_not_decode() {
    // `guard_save` sees typed values only: a payload whose hostname does not decode is
    // refused when it is read, before any guard runs.
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(14)), "name").unwrap();
    let h = g
        .insert_node(NodeKind::Hostname, ulid(14), prov(34))
        .unwrap();
    g.set_field(
        h.into(),
        HostnameField::Name.key(),
        Fqdn("photos.example.net".into()),
        prov(35),
    )
    .unwrap();
    g.end_batch().unwrap();
    let bytes = write_plain(&g).expect("writes");
    let text = String::from_utf8(bytes.clone()).expect("the plain form is text");
    assert!(text.contains("photos.example.net"));
    // Control: another valid name of the same length reads, so a refusal below is the decode.
    let other = text.replace("photos.example.net", "photoz.example.net");
    assert!(read_plain(other.as_bytes()).is_ok());
    let bad = text.replace("photos.example.net", "Photos.Example.NET");
    assert!(read_plain(bad.as_bytes()).is_err());
    let accent = text.replace("photos.example.net", "photos.exämple.net");
    assert!(read_plain(accent.as_bytes()).is_err());
}

#[test]
fn every_refusal_comes_back_not_the_first() {
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(6)), "three mistakes").unwrap();
    let net = g
        .insert_node(NodeKind::WifiNetwork, ulid(60), prov(15))
        .unwrap();
    g.set_field(
        net.into(),
        WifiNetworkField::Ssid.key(),
        Text("x".repeat(40)),
        prov(16),
    )
    .unwrap();
    let host = g
        .insert_node(NodeKind::Hostname, ulid(61), prov(17))
        .unwrap();
    g.set_field(
        host.into(),
        HostnameField::Name.key(),
        Fqdn("localhost".into()),
        prov(18),
    )
    .unwrap();
    let d = g
        .insert_node(NodeKind::DnsServer, ulid(62), prov(19))
        .unwrap();
    g.insert_edge(EdgeKind::Forwards, ulid(63), d, d, prov(20))
        .unwrap();
    g.end_batch().unwrap();
    let change = change_of(&g, vec![s(&"x".repeat(40)), s("localhost")]);
    let r = guard_change(&Graph::new(), &change);
    assert_eq!(
        codes(&r),
        ["ssid-too-long", "hostname-one-label", "forwards-itself"]
    );
    let words = refusal_words(&r);
    assert!(words.contains("40") && words.contains("localhost") && words.contains("itself"));
}

#[test]
fn old_data_still_loads_and_an_unrelated_change_still_saves() {
    // Stored by a build with no guard: a 40-octet ssid.
    let (base, net) = with_network(&"w".repeat(40));
    let bytes = write_plain(&base).expect("writes");
    let mut loaded = read_plain(&bytes).expect("an old design opens");

    // An unrelated change to the same node: its note.
    loaded.begin_batch(BatchId(ulid(7)), "note").unwrap();
    loaded
        .set_field(
            net.into(),
            WifiNetworkField::Note.key(),
            Text("guest side".into()),
            prov(21),
        )
        .unwrap();
    loaded.end_batch().unwrap();
    let change = change_of(&loaded, vec![s("guest side")]);
    assert!(guard_change(&base, &change).is_empty());
    let mut next = read_plain(&bytes).unwrap();
    apply_change(&mut next, &change, by()).expect("the unrelated change applies");
    read_plain(&write_plain(&next).unwrap()).expect("and the design saves and reopens");

    // Writing a bad ssid again is a new write: refused, even to the same text.
    let mut again = read_plain(&bytes).unwrap();
    again.begin_batch(BatchId(ulid(8)), "ssid").unwrap();
    again
        .set_field(
            net.into(),
            WifiNetworkField::Ssid.key(),
            Text("w".repeat(40)),
            prov(22),
        )
        .unwrap();
    again.end_batch().unwrap();
    let r = guard_change(&base, &change_of(&again, vec![s(&"w".repeat(40))]));
    assert_eq!(codes(&r), ["ssid-too-long"]);
}

#[test]
fn a_whole_save_is_held_to_the_guards_on_what_is_new_or_different_only() {
    // New over an empty design: refused, as a change would be.
    let (old, net) = with_network(&"w".repeat(40));
    assert_eq!(codes(&guard_save(&Graph::new(), &old)), ["ssid-too-long"]);
    assert!(guards_apply_to(&old));
    assert!(!guards_apply_to(&Graph::new()));

    // Saved again with another field edited: the stored value is not this save's.
    let mut noted = old.clone();
    noted.begin_batch(BatchId(ulid(9)), "note").unwrap();
    noted
        .set_field(
            net.into(),
            WifiNetworkField::Note.key(),
            Text("guest side".into()),
            prov(23),
        )
        .unwrap();
    noted.end_batch().unwrap();
    assert!(guard_save(&old, &noted).is_empty());

    // A different bad value is new: refused.
    let mut renamed = noted.clone();
    renamed.begin_batch(BatchId(ulid(10)), "ssid").unwrap();
    renamed
        .set_field(
            net.into(),
            WifiNetworkField::Ssid.key(),
            Text("v".repeat(33)),
            prov(24),
        )
        .unwrap();
    renamed.end_batch().unwrap();
    assert_eq!(codes(&guard_save(&noted, &renamed)), ["ssid-too-long"]);

    // An edge: a new self-forward is refused; one already stored is not.
    let mut dns = Graph::new();
    dns.begin_batch(BatchId(ulid(11)), "dns").unwrap();
    let a = dns
        .insert_node(NodeKind::DnsServer, ulid(40), prov(25))
        .unwrap();
    dns.insert_edge(EdgeKind::Forwards, ulid(41), a, a, prov(26))
        .unwrap();
    dns.end_batch().unwrap();
    assert_eq!(codes(&guard_save(&Graph::new(), &dns)), ["forwards-itself"]);
    assert!(guard_save(&dns, &dns.clone()).is_empty());
}

/// A tombstoned item is no way round a guard: saving one with a refused value is refused, and
/// bringing one back (by a change's revive or by a whole save) is judged as if new.
#[test]
fn a_tombstone_then_revive_is_no_way_round_a_guard() {
    let long = "w".repeat(40);
    // Stored by an old build, then removed.
    let (mut old, net) = with_network(&long);
    old.begin_batch(BatchId(ulid(12)), "remove").unwrap();
    old.tombstone(net.into(), Timestamp(AT + 1), by()).unwrap();
    old.end_batch().unwrap();
    // Unchanged and still absent, it passes a save.
    assert!(guard_save(&old, &old.clone()).is_empty());
    // A new tombstoned network with a refused name is refused by a save.
    let (fresh, _) = with_network(&long);
    let mut absent_new = fresh.clone();
    absent_new.begin_batch(BatchId(ulid(13)), "remove").unwrap();
    absent_new
        .tombstone(net.into(), Timestamp(AT + 1), by())
        .unwrap();
    absent_new.end_batch().unwrap();
    assert_eq!(
        codes(&guard_save(&Graph::new(), &absent_new)),
        ["ssid-too-long"]
    );

    // Revived by a change: refused.
    let mut back = old.clone();
    back.begin_batch(BatchId(ulid(14)), "undo remove").unwrap();
    back.revive(net.into(), Timestamp(AT + 2), by()).unwrap();
    back.end_batch().unwrap();
    assert_eq!(
        codes(&guard_change(&old, &change_of(&back, vec![]))),
        ["ssid-too-long"]
    );
    // Revived by a whole save: refused.
    assert_eq!(codes(&guard_save(&old, &back)), ["ssid-too-long"]);

    // A self-forward edge, tombstoned, then revived: refused both ways.
    let mut dns = Graph::new();
    dns.begin_batch(BatchId(ulid(15)), "dns").unwrap();
    let a = dns
        .insert_node(NodeKind::DnsServer, ulid(50), prov(30))
        .unwrap();
    let e = dns
        .insert_edge(EdgeKind::Forwards, ulid(51), a, a, prov(31))
        .unwrap();
    dns.tombstone(e.into(), Timestamp(AT + 1), by()).unwrap();
    dns.end_batch().unwrap();
    let mut revived = dns.clone();
    revived.begin_batch(BatchId(ulid(16)), "undo").unwrap();
    revived.revive(e.into(), Timestamp(AT + 2), by()).unwrap();
    revived.end_batch().unwrap();
    assert_eq!(
        codes(&guard_change(&dns, &change_of(&revived, vec![]))),
        ["forwards-itself"]
    );
    assert_eq!(codes(&guard_save(&dns, &revived)), ["forwards-itself"]);
}

/// An edge kept under its id but given new ends is judged as new.
#[test]
fn an_edge_whose_ends_change_is_judged_again() {
    let mut before = Graph::new();
    before.begin_batch(BatchId(ulid(17)), "dns").unwrap();
    let a = before
        .insert_node(NodeKind::DnsServer, ulid(60), prov(40))
        .unwrap();
    let b = before
        .insert_node(NodeKind::DnsServer, ulid(61), prov(41))
        .unwrap();
    before
        .insert_edge(EdgeKind::Forwards, ulid(62), a, b, prov(42))
        .unwrap();
    before.end_batch().unwrap();
    // The same edge id from a to a, as a hostile payload could write it.
    let mut after = Graph::new();
    after.begin_batch(BatchId(ulid(17)), "dns").unwrap();
    for (n, p) in [(60, 40), (61, 41)] {
        after
            .insert_node(NodeKind::DnsServer, ulid(n), prov(p))
            .unwrap();
    }
    after
        .insert_edge(EdgeKind::Forwards, ulid(62), a, a, prov(42))
        .unwrap();
    after.end_batch().unwrap();
    assert!(guard_save(&before, &before.clone()).is_empty());
    assert_eq!(codes(&guard_save(&before, &after)), ["forwards-itself"]);
}
