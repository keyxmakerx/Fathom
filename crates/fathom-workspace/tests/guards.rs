//! The guards (`src/guards.rs`): what each refuses, that every refusal comes back, and that
//! data stored before a guard existed keeps opening and saving.

use fathom_canon::Json;
use fathom_graph::{
    Actor, BatchId, Confidence, ElementId, Graph, NodeId, Op, Origin, ProvenanceId,
    ProvenanceRecord, Timestamp, UserId,
};
use fathom_id::Ulid;
use fathom_ir::bag::FieldBag;
use fathom_ir::generated::accessors::slot_to_canon;
use fathom_ir::generated::ir_types::{
    DeviceField, DeviceRole, DnsServerField, DnsServerRole, DnsServerSoftware, DnsZoneField,
    EdgeKind, ForwardsField, HostnameField, NodeKind, SiteField, WifiNetworkField,
};
use fathom_ir::scalar::{Fqdn, IpAddr, Text};
use fathom_workspace::{
    apply_change, guard_change, guard_save, guards_apply_to, read_plain, refusal_words,
    write_plain, Change, Refusal,
};
use std::sync::atomic::{AtomicU64, Ordering};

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

/// The refusals of one change that adds a hostname called `name`, answered by a device added
/// in the same change (so it is anchored, and only the name is in question).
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
    let dev = g.insert_node(NodeKind::Device, ulid(51), prov(15)).unwrap();
    g.insert_edge(EdgeKind::ServedBy, ulid(52), h, dev, prov(16))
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
        // The refused text is not quoted back (it can be any length and hold anything); the
        // scalar's own spelling of a name it would take is, and is short.
        if !says.contains("lowercase") && !says.contains("no dot") && name.len() > 3 {
            assert!(!r[0].words.contains(name), "{name:?}: {}", r[0].words);
        }
        assert!(r[0].words.len() < 300, "{name:?}: {}", r[0].words);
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
        [
            "ssid-too-long",
            "hostname-one-label",
            "forwards-itself",
            // The design after the change: the hostname in it answers to nothing.
            "hostname-no-anchor"
        ]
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

// ---------------------------------------------------------------------------
// Unsafe text, and what a refusal quotes back

#[test]
fn an_ssid_with_an_invisible_or_direction_changing_or_control_character_is_refused() {
    for ssid in [
        "guest\u{200B}",
        "\u{202E}gro.liame",
        "a\u{202E}gro.liame",
        "a\0b",
        "a\nb",
        "a\tb",
        "a\u{2066}b",
        "a\u{E000}b",
    ] {
        let r = set_ssid(ssid);
        assert_eq!(codes(&r), ["ssid-unsafe-characters"], "{ssid:?}");
        assert_eq!(r[0].field, "ssid");
        // Not quoted back: the words cannot carry what they refuse.
        assert!(
            !r[0]
                .words
                .chars()
                .any(fathom_ingest::redact::is_unsafe_char),
            "{ssid:?}: {}",
            r[0].words
        );
    }
    // Ordinary letters of other alphabets, digits and symbols are not touched.
    assert!(set_ssid("Café ☕ 5G").is_empty());
    assert!(set_ssid("サイト").is_empty());
}

#[test]
fn an_old_ssid_with_such_a_character_still_saves_until_it_is_written_again() {
    let (base, net) = with_network("old\u{200B}name");
    let mut noted = base.clone();
    noted.begin_batch(BatchId(ulid(70)), "note").unwrap();
    noted
        .set_field(
            net.into(),
            WifiNetworkField::Note.key(),
            Text("x".into()),
            prov(70),
        )
        .unwrap();
    noted.end_batch().unwrap();
    assert!(guard_change(&base, &change_of(&noted, vec![s("x")])).is_empty());
    assert!(guard_save(&base, &noted).is_empty());
    assert_eq!(
        codes(&guard_save(&Graph::new(), &base)),
        ["ssid-unsafe-characters"]
    );
}

#[test]
fn a_hostname_with_such_a_character_is_refused_by_the_scalar_and_not_quoted_back() {
    for name in [
        "photos\u{202E}gro.example.net",
        "photos\u{200B}.example.net",
        "pho\0tos.example.net",
        "pho\ntos.example.net",
    ] {
        let r = set_hostname(name);
        assert_eq!(codes(&r), ["value-not-valid"], "{name:?}");
        assert!(r[0].words.contains("letters a to z"), "{}", r[0].words);
        assert!(!r[0]
            .words
            .chars()
            .any(fathom_ingest::redact::is_unsafe_char));
    }
}

#[test]
fn a_refused_hostname_is_not_echoed_whatever_its_length() {
    // 4000 characters in: what comes out is a sentence, not the 4000 characters, and the
    // direction-changing character in it does not come out at all.
    for name in [
        format!("{}\u{202E}{}", "a".repeat(2000), "b".repeat(2000)),
        "é".repeat(4000),
        format!("{}.net", "a".repeat(3990)),
    ] {
        let r = set_hostname(&name);
        assert_eq!(codes(&r), ["value-not-valid"]);
        assert!(r[0].words.len() < 300, "{}", r[0].words.len());
        assert!(!r[0]
            .words
            .chars()
            .any(fathom_ingest::redact::is_unsafe_char));
    }
    // A single label is quoted, and only so far: 63 letters in, 40 and a cut mark out.
    let r = set_hostname(&"a".repeat(63));
    assert_eq!(codes(&r), ["hostname-one-label"]);
    assert!(
        r[0].words.contains(&format!("\"{}…\"", "a".repeat(40))),
        "{}",
        r[0].words
    );
    assert!(!r[0].words.contains(&"a".repeat(41)));
    // A short one is quoted whole, as before.
    assert!(codes(&set_hostname("nas")) == ["hostname-one-label"]);
    assert!(set_hostname("nas")[0]
        .words
        .contains("\"nas\" is a single label"));
}

// ---------------------------------------------------------------------------
// The node guards: a hostname's anchor, and one name to a Site

static NEXT: AtomicU64 = AtomicU64::new(10_000);

fn next() -> u128 {
    u128::from(NEXT.fetch_add(1, Ordering::Relaxed))
}

fn fresh_prov() -> ProvenanceRecord {
    prov(next())
}

/// A design with one Site, one Device and one Container, as an earlier build would hold it.
struct World {
    g: Graph,
    site: NodeId,
    device: NodeId,
    container: NodeId,
}

fn world() -> World {
    let mut g = Graph::new();
    g.begin_batch(BatchId(ulid(next())), "world").unwrap();
    let site = g
        .insert_node(NodeKind::Site, ulid(next()), fresh_prov())
        .unwrap();
    g.set_field(
        site.into(),
        SiteField::Name.key(),
        Text("Home".into()),
        fresh_prov(),
    )
    .unwrap();
    let device = g
        .insert_node(NodeKind::Device, ulid(next()), fresh_prov())
        .unwrap();
    let container = g
        .insert_node(NodeKind::Container, ulid(next()), fresh_prov())
        .unwrap();
    g.end_batch().unwrap();
    World {
        g,
        site,
        device,
        container,
    }
}

/// `before` with one more batch, made by `f`, and that batch as the change a browser would send.
fn edit(before: &Graph, f: impl FnOnce(&mut Graph)) -> (Graph, Change) {
    let mut g = before.clone();
    g.begin_batch(BatchId(ulid(next())), "edit").unwrap();
    f(&mut g);
    g.end_batch().unwrap();
    let batch = g.log().last().expect("a batch");
    let mut values = Vec::new();
    for op in &batch.ops {
        if let Op::SetField {
            element,
            key,
            presence: fathom_graph::StoredPresence::Set,
            ..
        } = op
        {
            let held: &dyn std::any::Any = match element {
                ElementId::Node(n) => {
                    FieldBag::field(g.node(*n).expect("node"), *key).expect("set")
                }
                ElementId::Edge(e) => {
                    FieldBag::field(g.edge(*e).expect("edge"), *key).expect("set")
                }
            };
            values.push(slot_to_canon(*key, held).unwrap());
        }
    }
    let mut change = change_of(&g, values);
    // The store fills `supersedes` in its own copy; a change on the wire never carries it.
    for r in &mut change.provenance {
        r.supersedes = None;
    }
    (g, change)
}

/// Adds a hostname called `name` on `site` (when given) and answered by `served` (when given), in
/// the open batch.
fn put_hostname(
    g: &mut Graph,
    site: Option<NodeId>,
    name: &str,
    served: Option<NodeId>,
    routed: Option<NodeId>,
) -> NodeId {
    let h = g
        .insert_node(NodeKind::Hostname, ulid(next()), fresh_prov())
        .unwrap();
    g.set_field(
        h.into(),
        HostnameField::Name.key(),
        Fqdn(name.into()),
        fresh_prov(),
    )
    .unwrap();
    if let Some(site) = site {
        g.insert_edge(EdgeKind::HasHostname, ulid(next()), site, h, fresh_prov())
            .unwrap();
    }
    if let Some(to) = served {
        g.insert_edge(EdgeKind::ServedBy, ulid(next()), h, to, fresh_prov())
            .unwrap();
    }
    if let Some(to) = routed {
        g.insert_edge(EdgeKind::RoutedVia, ulid(next()), h, to, fresh_prov())
            .unwrap();
    }
    h
}

fn live_edge(g: &Graph, from: NodeId, kind: EdgeKind) -> fathom_graph::EdgeId {
    g.out(from, kind)
        .find(|e| e.absent_since.is_none())
        .expect("a live edge")
        .id
}

fn gone(g: &mut Graph, e: impl Into<ElementId>) {
    g.tombstone(e.into(), Timestamp(AT + 5), by()).unwrap();
}

#[test]
fn a_new_hostname_needs_something_to_answer_or_route_it() {
    let w = world();
    let (_, none) = edit(&w.g, |g| {
        put_hostname(g, Some(w.site), "a.example.net", None, None);
    });
    let r = guard_change(&w.g, &none);
    assert_eq!(codes(&r), ["hostname-no-anchor"]);
    assert!(matches!(r[0].element, ElementId::Node(n) if n.kind == NodeKind::Hostname));
    assert!(r[0].words.contains("Say what answers this name"));

    // A container, a device, or a proxy alone is each enough; and so is one added in the same change.
    for (served, routed) in [
        (Some(w.container), None),
        (Some(w.device), None),
        (None, Some(w.container)),
        (None, Some(w.device)),
        (Some(w.device), Some(w.container)),
    ] {
        let (_, ok) = edit(&w.g, |g| {
            put_hostname(g, Some(w.site), "a.example.net", served, routed);
        });
        assert!(guard_change(&w.g, &ok).is_empty(), "{served:?} {routed:?}");
    }
    let (_, with_new) = edit(&w.g, |g| {
        let d = g
            .insert_node(NodeKind::Device, ulid(next()), fresh_prov())
            .unwrap();
        put_hostname(g, Some(w.site), "a.example.net", Some(d), None);
    });
    assert!(guard_change(&w.g, &with_new).is_empty());

    // An edge to something already removed answers nothing.
    let mut dead = w.g.clone();
    dead.begin_batch(BatchId(ulid(next())), "remove").unwrap();
    gone(&mut dead, w.container);
    dead.end_batch().unwrap();
    let (_, to_dead) = edit(&dead, |g| {
        put_hostname(g, Some(w.site), "a.example.net", Some(w.container), None);
    });
    assert_eq!(
        codes(&guard_change(&dead, &to_dead)),
        ["hostname-no-anchor"]
    );
}

#[test]
fn unlinking_the_only_anchor_is_refused_and_removing_what_it_pointed_at_is_not() {
    let w = world();
    let (with_name, _) = edit(&w.g, |g| {
        put_hostname(g, Some(w.site), "a.example.net", Some(w.container), None);
    });
    let h = with_name
        .nodes_of_kind(NodeKind::Hostname)
        .next()
        .unwrap()
        .id;
    let served = live_edge(&with_name, h, EdgeKind::ServedBy);

    // A person clears what answers it: the target stands, the name has nowhere to be shown.
    let (_, unlink) = edit(&with_name, |g| gone(g, served));
    assert_eq!(
        codes(&guard_change(&with_name, &unlink)),
        ["hostname-no-anchor"]
    );

    // The editor's cascade for removing the container takes the edge with it, in one change:
    // the container goes too, so the hostname is not judged, and removing it is not blocked.
    let (_, cascade) = edit(&with_name, |g| {
        gone(g, served);
        gone(g, w.container);
    });
    assert!(guard_change(&with_name, &cascade).is_empty());
    // And the container alone, the edge left standing, as the engine's own tombstone does.
    let (_, container_only) = edit(&with_name, |g| gone(g, w.container));
    assert!(guard_change(&with_name, &container_only).is_empty());

    // The edge of an already removed container, taken away later, is not a person unlinking.
    let (removed, _) = edit(&with_name, |g| gone(g, w.container));
    let (_, tidy) = edit(&removed, |g| gone(g, served));
    assert!(guard_change(&removed, &tidy).is_empty());

    // Moving it is fine (the old edge goes and a new one comes in one change); so is removing
    // the hostname with its edges; and so is giving it a second anchor first.
    let (_, moved) = edit(&with_name, |g| {
        gone(g, served);
        g.insert_edge(EdgeKind::ServedBy, ulid(next()), h, w.device, fresh_prov())
            .unwrap();
    });
    assert!(guard_change(&with_name, &moved).is_empty());
    let (_, removed_name) = edit(&with_name, |g| {
        gone(g, served);
        gone(g, h);
    });
    assert!(guard_change(&with_name, &removed_name).is_empty());
    let mut two = with_name.clone();
    two.begin_batch(BatchId(ulid(next())), "proxy").unwrap();
    two.insert_edge(EdgeKind::RoutedVia, ulid(next()), h, w.device, fresh_prov())
        .unwrap();
    two.end_batch().unwrap();
    let (_, one_of_two) = edit(&two, |g| gone(g, served));
    assert!(guard_change(&two, &one_of_two).is_empty());
}

#[test]
fn a_hostname_that_an_old_build_stored_with_no_anchor_still_loads_and_saves() {
    let w = world();
    let (old, _) = edit(&w.g, |g| {
        put_hostname(g, Some(w.site), "a.example.net", None, None);
    });
    let h = old.nodes_of_kind(NodeKind::Hostname).next().unwrap().id;
    let reread = read_plain(&write_plain(&old).unwrap()).expect("an old design opens");
    assert!(guard_save(&reread, &reread.clone()).is_empty());

    // A change to its note, or its name, is not about its anchor.
    let (_, noted) = edit(&old, |g| {
        g.set_field(
            h.into(),
            HostnameField::Note.key(),
            Text("x".into()),
            fresh_prov(),
        )
        .unwrap();
    });
    assert!(guard_change(&old, &noted).is_empty());
    let (_, renamed) = edit(&old, |g| {
        g.set_field(
            h.into(),
            HostnameField::Name.key(),
            Fqdn("b.example.net".into()),
            fresh_prov(),
        )
        .unwrap();
    });
    assert!(guard_change(&old, &renamed).is_empty());
    // Unrelated changes pass, and the design saves: a new device, a whole save with a note.
    let (with_note, _) = edit(&old, |g| {
        g.set_field(
            h.into(),
            HostnameField::Note.key(),
            Text("x".into()),
            fresh_prov(),
        )
        .unwrap();
    });
    assert!(guard_save(&old, &with_note).is_empty());
    // But a new one added the same way is refused by a whole save: it is new.
    assert_eq!(
        codes(&guard_save(&Graph::new(), &old)),
        ["hostname-no-anchor"]
    );
    // And so is bringing one back: removed, then revived.
    let (gone_h, _) = edit(&old, |g| gone(g, h));
    let (_, revive) = edit(&gone_h, |g| {
        g.revive(h.into(), Timestamp(AT + 9), by()).unwrap()
    });
    assert_eq!(
        codes(&guard_change(&gone_h, &revive)),
        ["hostname-no-anchor"]
    );
}

#[test]
fn a_site_holds_one_hostname_of_a_name_whatever_its_capitals() {
    let w = world();
    let (one, _) = edit(&w.g, |g| {
        put_hostname(
            g,
            Some(w.site),
            "photos.example.net",
            Some(w.container),
            None,
        );
    });
    // The same name on the same Site, twice over: new.
    let (_, dup) = edit(&one, |g| {
        put_hostname(g, Some(w.site), "photos.example.net", Some(w.device), None);
    });
    let r = guard_change(&one, &dup);
    assert_eq!(codes(&r), ["hostname-duplicate"]);
    assert_eq!(r[0].field, "name");
    assert!(
        r[0].words
            .contains("already has a hostname \"photos.example.net\""),
        "{}",
        r[0].words
    );
    // Another name is fine; the same name on another Site is fine.
    let (_, other) = edit(&one, |g| {
        put_hostname(g, Some(w.site), "nas.example.net", Some(w.device), None);
    });
    assert!(guard_change(&one, &other).is_empty());
    let (_, elsewhere) = edit(&one, |g| {
        let site2 = g
            .insert_node(NodeKind::Site, ulid(next()), fresh_prov())
            .unwrap();
        put_hostname(g, Some(site2), "photos.example.net", Some(w.device), None);
    });
    assert!(guard_change(&one, &elsewhere).is_empty());

    // A rename onto a name the Site holds.
    let (two, _) = edit(&one, |g| {
        put_hostname(g, Some(w.site), "nas.example.net", Some(w.device), None);
    });
    let nas = two
        .nodes_of_kind(NodeKind::Hostname)
        .find(|n| n.id != one.nodes_of_kind(NodeKind::Hostname).next().unwrap().id)
        .unwrap()
        .id;
    let (_, rename) = edit(&two, |g| {
        g.set_field(
            nas.into(),
            HostnameField::Name.key(),
            Fqdn("photos.example.net".into()),
            fresh_prov(),
        )
        .unwrap();
    });
    assert_eq!(codes(&guard_change(&two, &rename)), ["hostname-duplicate"]);

    // Both new in one change: each is judged against the design after it, and both are refused.
    let (_, both) = edit(&w.g, |g| {
        put_hostname(g, Some(w.site), "x.example.net", Some(w.device), None);
        put_hostname(g, Some(w.site), "x.example.net", Some(w.container), None);
    });
    assert_eq!(
        codes(&guard_change(&w.g, &both)),
        ["hostname-duplicate", "hostname-duplicate"]
    );

    // A hostname removed is no twin; bringing it back next to a new one of its name is refused.
    let first = one.nodes_of_kind(NodeKind::Hostname).next().unwrap().id;
    let (removed, _) = edit(&one, |g| gone(g, first));
    let (taken, _) = edit(&removed, |g| {
        put_hostname(g, Some(w.site), "photos.example.net", Some(w.device), None);
    });
    assert!(guard_change(
        &removed,
        &edit(&removed, |g| {
            put_hostname(g, Some(w.site), "photos.example.net", Some(w.device), None);
        })
        .1
    )
    .is_empty());
    let (_, revive) = edit(&taken, |g| {
        g.revive(first.into(), Timestamp(AT + 9), by()).unwrap()
    });
    assert_eq!(
        codes(&guard_change(&taken, &revive)),
        ["hostname-duplicate"]
    );
}

#[test]
fn old_duplicates_keep_working_until_a_change_touches_their_name() {
    let w = world();
    // Two of one name on a Site, as a build with no guard allowed.
    let (old, _) = edit(&w.g, |g| {
        put_hostname(g, Some(w.site), "dup.example.net", Some(w.container), None);
        put_hostname(g, Some(w.site), "dup.example.net", Some(w.device), None);
    });
    let both: Vec<NodeId> = old
        .nodes_of_kind(NodeKind::Hostname)
        .map(|n| n.id)
        .collect();
    let reread = read_plain(&write_plain(&old).unwrap()).expect("an old design opens");
    assert!(guard_save(&reread, &reread.clone()).is_empty());
    // A note on one of them, by change or by a whole save: not about its name.
    let (with_note, noted) = edit(&old, |g| {
        g.set_field(
            both[0].into(),
            HostnameField::Note.key(),
            Text("x".into()),
            fresh_prov(),
        )
        .unwrap();
    });
    assert!(guard_change(&old, &noted).is_empty());
    assert!(guard_save(&old, &with_note).is_empty());
    // Moving its anchor: not about its name either.
    let (_, moved) = edit(&old, |g| {
        let e = live_edge(g, both[0], EdgeKind::ServedBy);
        gone(g, e);
        g.insert_edge(
            EdgeKind::RoutedVia,
            ulid(next()),
            both[0],
            w.device,
            fresh_prov(),
        )
        .unwrap();
    });
    assert!(guard_change(&old, &moved).is_empty());
    // Writing the name again, even to the same text, is judged.
    let (_, again) = edit(&old, |g| {
        g.set_field(
            both[0].into(),
            HostnameField::Name.key(),
            Fqdn("dup.example.net".into()),
            fresh_prov(),
        )
        .unwrap();
    });
    assert_eq!(codes(&guard_change(&old, &again)), ["hostname-duplicate"]);
    // A new design holding them is refused, whole.
    assert_eq!(
        codes(&guard_save(&Graph::new(), &old)),
        ["hostname-duplicate", "hostname-duplicate"]
    );
}

#[test]
fn a_hostname_moved_to_a_site_that_holds_its_name_is_refused() {
    let w = world();
    let (base, _) = edit(&w.g, |g| {
        let site2 = g
            .insert_node(NodeKind::Site, ulid(next()), fresh_prov())
            .unwrap();
        put_hostname(
            g,
            Some(w.site),
            "photos.example.net",
            Some(w.container),
            None,
        );
        put_hostname(g, Some(site2), "photos.example.net", Some(w.device), None);
    });
    assert!(guard_save(&Graph::new(), &base).is_empty());
    let site2 = base
        .nodes_of_kind(NodeKind::Site)
        .map(|n| n.id)
        .find(|id| *id != w.site)
        .unwrap();
    let on_site2 = base.out(site2, EdgeKind::HasHostname).next().unwrap().to;
    let old_owner = live_edge(&base, w.site, EdgeKind::HasHostname);
    let moving = base.out(w.site, EdgeKind::HasHostname).next().unwrap().to;
    let (after, moved) = edit(&base, |g| {
        gone(g, old_owner);
        g.insert_edge(
            EdgeKind::HasHostname,
            ulid(next()),
            site2,
            moving,
            fresh_prov(),
        )
        .unwrap();
    });
    assert_ne!(moving, on_site2);
    assert_eq!(codes(&guard_change(&base, &moved)), ["hostname-duplicate"]);
    assert_eq!(codes(&guard_save(&base, &after)), ["hostname-duplicate"]);
}

#[test]
fn a_whole_save_is_held_to_the_node_guards_on_what_it_creates_or_changes() {
    let w = world();
    // A new design: an anchorless hostname is refused, an anchored one passes.
    let (bare, _) = edit(&w.g, |g| {
        put_hostname(g, Some(w.site), "a.example.net", None, None);
    });
    assert_eq!(
        codes(&guard_save(&Graph::new(), &bare)),
        ["hostname-no-anchor"]
    );
    let (anchored, _) = edit(&w.g, |g| {
        put_hostname(g, Some(w.site), "a.example.net", Some(w.container), None);
    });
    assert!(guard_save(&Graph::new(), &anchored).is_empty());
    assert!(guards_apply_to(&anchored));

    // A save over it that adds a duplicate, and one that adds a bare hostname.
    let (dup, _) = edit(&anchored, |g| {
        put_hostname(g, Some(w.site), "a.example.net", Some(w.device), None);
    });
    // Only the new one is judged: the one already stored is not this save's to answer for.
    assert_eq!(codes(&guard_save(&anchored, &dup)), ["hostname-duplicate"]);
    let (bare2, _) = edit(&anchored, |g| {
        put_hostname(g, Some(w.site), "b.example.net", None, None);
    });
    assert_eq!(
        codes(&guard_save(&anchored, &bare2)),
        ["hostname-no-anchor"]
    );

    // A save that removes a container and leaves the hostname's edge pointing at it: not judged.
    let (cascade, _) = edit(&anchored, |g| gone(g, w.container));
    assert!(guard_save(&anchored, &cascade).is_empty());
    // A save that unlinks the only anchor, the container left standing: refused.
    let h = anchored
        .nodes_of_kind(NodeKind::Hostname)
        .next()
        .unwrap()
        .id;
    let served = live_edge(&anchored, h, EdgeKind::ServedBy);
    let (unlinked, _) = edit(&anchored, |g| gone(g, served));
    assert_eq!(
        codes(&guard_save(&anchored, &unlinked)),
        ["hostname-no-anchor"]
    );
    // And the same save with the container gone too passes.
    let (both_gone, _) = edit(&anchored, |g| {
        gone(g, served);
        gone(g, w.container);
    });
    assert!(guard_save(&anchored, &both_gone).is_empty());
}

#[test]
fn a_change_that_does_not_apply_gets_no_node_refusal_from_a_copy() {
    // The change's own refusal says why; nothing is invented. Here the provenance is missing.
    let w = world();
    let (_, mut change) = edit(&w.g, |g| {
        put_hostname(g, Some(w.site), "a.example.net", None, None);
    });
    change.provenance.clear();
    assert!(guard_change(&w.g, &change).is_empty());
}

#[test]
fn names_are_compared_ignoring_capitals_even_when_a_save_holds_them_unfolded() {
    // The scalar folds a name down where it is read, so only a graph built in memory can hold
    // capitals; the rule does not lean on that.
    let w = world();
    let mut g = w.g.clone();
    g.begin_batch(BatchId(ulid(next())), "unfolded").unwrap();
    put_hostname(
        &mut g,
        Some(w.site),
        "Photos.Example.net",
        Some(w.device),
        None,
    );
    put_hostname(
        &mut g,
        Some(w.site),
        "photos.example.net",
        Some(w.container),
        None,
    );
    g.end_batch().unwrap();
    assert_eq!(
        codes(&guard_save(&Graph::new(), &g)),
        ["hostname-duplicate", "hostname-duplicate"]
    );
}

// ---------------------------------------------------------------------------
// MOD-12: DNS servers and zones

/// Adds a DNS server of `software` owned by `owner` (when given), in the open batch.
fn put_dns_server(g: &mut Graph, owner: Option<NodeId>, software: DnsServerSoftware) -> NodeId {
    let n = g
        .insert_node(NodeKind::DnsServer, ulid(next()), fresh_prov())
        .unwrap();
    g.set_field(
        n.into(),
        DnsServerField::Software.key(),
        software,
        fresh_prov(),
    )
    .unwrap();
    g.set_field(
        n.into(),
        DnsServerField::Role.key(),
        DnsServerRole::Resolver,
        fresh_prov(),
    )
    .unwrap();
    if let Some(owner) = owner {
        g.insert_edge(EdgeKind::HasDnsServer, ulid(next()), owner, n, fresh_prov())
            .unwrap();
    }
    n
}

/// Adds a zone called `name` on `site` (when given), in the open batch.
fn put_zone(g: &mut Graph, site: Option<NodeId>, name: &str) -> NodeId {
    let z = g
        .insert_node(NodeKind::DnsZone, ulid(next()), fresh_prov())
        .unwrap();
    g.set_field(
        z.into(),
        DnsZoneField::Name.key(),
        Fqdn(name.into()),
        fresh_prov(),
    )
    .unwrap();
    if let Some(site) = site {
        g.insert_edge(EdgeKind::HasDnsZone, ulid(next()), site, z, fresh_prov())
            .unwrap();
    }
    z
}

fn only_server(g: &Graph, software: DnsServerSoftware) -> NodeId {
    g.nodes_of_kind(NodeKind::DnsServer)
        .find(|n| {
            FieldBag::field(*n, DnsServerField::Software.key())
                .and_then(|v| v.downcast_ref::<DnsServerSoftware>())
                == Some(&software)
        })
        .expect("a server of that software")
        .id
}

#[test]
fn a_device_or_container_runs_one_dns_server_of_each_software() {
    let w = world();
    let (one, _) = edit(&w.g, |g| {
        put_dns_server(g, Some(w.device), DnsServerSoftware::Unbound);
    });
    // The same software on the same device, twice over: refused, in words.
    let (_, dup) = edit(&one, |g| {
        put_dns_server(g, Some(w.device), DnsServerSoftware::Unbound);
    });
    let r = guard_change(&one, &dup);
    assert_eq!(codes(&r), ["dns-server-duplicate"]);
    assert_eq!(r[0].field, "software");
    assert!(
        r[0].words.contains("This device already runs Unbound"),
        "{}",
        r[0].words
    );
    // Another software on it, the same software on a container or on another device: fine.
    for other in [
        (Some(w.device), DnsServerSoftware::Dnsmasq),
        (Some(w.container), DnsServerSoftware::Unbound),
    ] {
        let (_, ok) = edit(&one, |g| {
            put_dns_server(g, other.0, other.1.clone());
        });
        assert!(guard_change(&one, &ok).is_empty(), "{:?}", other.1);
    }
    let (_, elsewhere) = edit(&one, |g| {
        let dev2 = g
            .insert_node(NodeKind::Device, ulid(next()), fresh_prov())
            .unwrap();
        put_dns_server(g, Some(dev2), DnsServerSoftware::Unbound);
    });
    assert!(guard_change(&one, &elsewhere).is_empty());
    // A container says so.
    let (c, _) = edit(&w.g, |g| {
        put_dns_server(g, Some(w.container), DnsServerSoftware::Pihole);
    });
    let (_, cdup) = edit(&c, |g| {
        put_dns_server(g, Some(w.container), DnsServerSoftware::Pihole);
    });
    let r = guard_change(&c, &cdup);
    assert!(
        r[0].words.contains("This container already runs Pi-hole"),
        "{}",
        r[0].words
    );

    // Both new in one change: each is judged against the design after it, and both are refused.
    let (_, both) = edit(&w.g, |g| {
        put_dns_server(g, Some(w.device), DnsServerSoftware::Bind);
        put_dns_server(g, Some(w.device), DnsServerSoftware::Bind);
    });
    assert_eq!(
        codes(&guard_change(&w.g, &both)),
        ["dns-server-duplicate", "dns-server-duplicate"]
    );

    // Changing a server's software onto one its owner already runs is refused; onto a free one is not.
    let (two, _) = edit(&one, |g| {
        put_dns_server(g, Some(w.device), DnsServerSoftware::Dnsmasq);
    });
    let dnsmasq = only_server(&two, DnsServerSoftware::Dnsmasq);
    let (_, change_to) = edit(&two, |g| {
        g.set_field(
            dnsmasq.into(),
            DnsServerField::Software.key(),
            DnsServerSoftware::Unbound,
            fresh_prov(),
        )
        .unwrap();
    });
    assert_eq!(
        codes(&guard_change(&two, &change_to)),
        ["dns-server-duplicate"]
    );
    let (_, to_free) = edit(&two, |g| {
        g.set_field(
            dnsmasq.into(),
            DnsServerField::Software.key(),
            DnsServerSoftware::Coredns,
            fresh_prov(),
        )
        .unwrap();
    });
    assert!(guard_change(&two, &to_free).is_empty());

    // A removed server is no twin; bringing it back next to a new one of its software is refused.
    let first = only_server(&one, DnsServerSoftware::Unbound);
    let (removed, _) = edit(&one, |g| gone(g, first));
    let (_, again) = edit(&removed, |g| {
        put_dns_server(g, Some(w.device), DnsServerSoftware::Unbound);
    });
    assert!(guard_change(&removed, &again).is_empty());
    let (taken, _) = edit(&removed, |g| {
        put_dns_server(g, Some(w.device), DnsServerSoftware::Unbound);
    });
    let (_, revive) = edit(&taken, |g| {
        g.revive(first.into(), Timestamp(AT + 9), by()).unwrap()
    });
    assert_eq!(
        codes(&guard_change(&taken, &revive)),
        ["dns-server-duplicate"]
    );
}

#[test]
fn two_old_servers_of_one_software_keep_working_until_a_change_touches_the_software() {
    let w = world();
    let (old, _) = edit(&w.g, |g| {
        put_dns_server(g, Some(w.device), DnsServerSoftware::Other);
        put_dns_server(g, Some(w.device), DnsServerSoftware::Other);
    });
    let both: Vec<NodeId> = old
        .nodes_of_kind(NodeKind::DnsServer)
        .map(|n| n.id)
        .collect();
    let reread = read_plain(&write_plain(&old).unwrap()).expect("an old design opens");
    assert!(guard_save(&reread, &reread.clone()).is_empty());
    // A note on one of them, by change or by a whole save: not about its software.
    let (with_note, noted) = edit(&old, |g| {
        g.set_field(
            both[0].into(),
            DnsServerField::Note.key(),
            Text("x".into()),
            fresh_prov(),
        )
        .unwrap();
    });
    assert!(guard_change(&old, &noted).is_empty());
    assert!(guard_save(&old, &with_note).is_empty());
    // Writing the software again, even to the same value, is judged.
    let (_, again) = edit(&old, |g| {
        g.set_field(
            both[0].into(),
            DnsServerField::Software.key(),
            DnsServerSoftware::Other,
            fresh_prov(),
        )
        .unwrap();
    });
    assert_eq!(codes(&guard_change(&old, &again)), ["dns-server-duplicate"]);
    // A new design holding them is refused, whole.
    assert_eq!(
        codes(&guard_save(&Graph::new(), &old)),
        ["dns-server-duplicate", "dns-server-duplicate"]
    );
}

#[test]
fn a_refusal_names_software_it_does_not_know_filtered_and_cut() {
    let w = world();
    let token = format!("evil\u{202E}{}", "x".repeat(200));
    let (one, _) = edit(&w.g, |g| {
        put_dns_server(g, Some(w.device), DnsServerSoftware::Unknown(token.clone()));
    });
    let (_, dup) = edit(&one, |g| {
        put_dns_server(g, Some(w.device), DnsServerSoftware::Unknown(token.clone()));
    });
    let r = guard_change(&one, &dup);
    assert_eq!(codes(&r), ["dns-server-duplicate"]);
    assert!(!r[0].words.contains('\u{202E}'), "{}", r[0].words);
    assert!(!r[0].words.contains(&"x".repeat(60)), "{}", r[0].words);
    assert!(r[0].words.contains('…'), "{}", r[0].words);
}

/// The refusals of one change that adds a zone whose name is the text `name`.
fn set_zone(name: &str) -> Vec<Refusal> {
    let w = world();
    let (_, mut change) = edit(&w.g, |g| {
        put_zone(g, Some(w.site), "placeholder.example");
    });
    // What the browser sent: a spelling the scalar may refuse, so it cannot be built as a value.
    change.values = vec![s(name)];
    guard_change(&w.g, &change)
}

#[test]
fn a_zone_name_the_scalar_refuses_is_refused_in_words_and_not_quoted() {
    assert!(set_zone("home.arpa").is_empty());
    // A single label is a real zone (a private top-level name), unlike a hostname.
    assert!(set_zone("lan").is_empty());
    for (name, says) in [
        ("Home.Arpa", "lowercase"),
        ("home.arpa.", "no dot at the end"),
        ("caf\u{e9}.example", "no accents"),
        ("a..b", "no empty part"),
        ("-a.example", "cannot start or end with a hyphen"),
    ] {
        let r = set_zone(name);
        assert_eq!(codes(&r), ["value-not-valid"], "{name}");
        assert_eq!(r[0].field, "name");
        assert!(r[0].words.contains("a zone name"), "{}", r[0].words);
        assert!(r[0].words.contains(says), "{name}: {}", r[0].words);
    }
    let long = format!("{}.example", "a".repeat(64));
    let r = set_zone(&long);
    assert!(r[0].words.contains("63"), "{}", r[0].words);
    assert!(!r[0].words.contains(&"a".repeat(40)), "{}", r[0].words);
}

#[test]
fn a_site_holds_one_zone_of_a_name_whatever_its_capitals() {
    let w = world();
    let (one, _) = edit(&w.g, |g| {
        put_zone(g, Some(w.site), "home.arpa");
    });
    let (_, dup) = edit(&one, |g| {
        put_zone(g, Some(w.site), "home.arpa");
    });
    let r = guard_change(&one, &dup);
    assert_eq!(codes(&r), ["dns-zone-duplicate"]);
    assert_eq!(r[0].field, "name");
    assert!(
        r[0].words.contains("already has a zone \"home.arpa\""),
        "{}",
        r[0].words
    );
    let (_, other) = edit(&one, |g| {
        put_zone(g, Some(w.site), "lab.internal");
    });
    assert!(guard_change(&one, &other).is_empty());
    let (_, elsewhere) = edit(&one, |g| {
        let site2 = g
            .insert_node(NodeKind::Site, ulid(next()), fresh_prov())
            .unwrap();
        put_zone(g, Some(site2), "home.arpa");
    });
    assert!(guard_change(&one, &elsewhere).is_empty());
    // A rename onto a name the Site holds.
    let (two, _) = edit(&one, |g| {
        put_zone(g, Some(w.site), "lab.internal");
    });
    let lab = two
        .nodes_of_kind(NodeKind::DnsZone)
        .find(|n| zone_text(n) == "lab.internal")
        .unwrap()
        .id;
    let (_, rename) = edit(&two, |g| {
        g.set_field(
            lab.into(),
            DnsZoneField::Name.key(),
            Fqdn("home.arpa".into()),
            fresh_prov(),
        )
        .unwrap();
    });
    assert_eq!(codes(&guard_change(&two, &rename)), ["dns-zone-duplicate"]);
}

fn zone_text(n: &fathom_graph::Node) -> String {
    FieldBag::field(n, DnsZoneField::Name.key())
        .and_then(|v| v.downcast_ref::<Fqdn>())
        .map(|f| f.0.clone())
        .unwrap_or_default()
}

/// The refusals of one change that sets the forwarders of a new server to `list`, as the JSON the
/// browser would send (so a spelling the scalar refuses can be sent).
fn set_forwarders(list: &[&str]) -> Vec<Refusal> {
    let w = world();
    let (_, mut change) = edit(&w.g, |g| {
        let n = put_dns_server(g, Some(w.device), DnsServerSoftware::Unbound);
        g.set_field(
            n.into(),
            DnsServerField::Forwarders.key(),
            vec![IpAddr("1.1.1.1".parse().unwrap())],
            fresh_prov(),
        )
        .unwrap();
    });
    // The last value is the forwarders'; replace it with what the browser sent.
    *change.values.last_mut().expect("a value") = Json::Arr(list.iter().map(|t| s(t)).collect());
    guard_change(&w.g, &change)
}

#[test]
fn forwarders_are_addresses_in_the_form_the_scalar_stores() {
    assert!(set_forwarders(&["1.1.1.1", "9.9.9.9"]).is_empty());
    assert!(set_forwarders(&["2606:4700:4700::1111"]).is_empty());
    assert!(set_forwarders(&[]).is_empty());
    for bad in ["1.1.1.1:53", "dns.google", "10.0.0.0/8", "256.1.1.1", ""] {
        let r = set_forwarders(&["9.9.9.9", bad]);
        assert_eq!(codes(&r), ["value-not-valid"], "{bad:?}");
        assert_eq!(r[0].field, "forwarders");
        assert!(
            r[0].words.contains("must be an IPv4 or IPv6 address"),
            "{}",
            r[0].words
        );
        assert!(
            !r[0].words.contains(bad) || bad.is_empty(),
            "{}",
            r[0].words
        );
    }
    let r = set_forwarders(&["2606:4700:4700:0:0:0:0:1111"]);
    assert!(
        r[0].words.contains("\"2606:4700:4700::1111\""),
        "{}",
        r[0].words
    );
    let r = set_forwarders(&["01.1.1.1"]);
    assert_eq!(codes(&r), ["value-not-valid"]);
}

#[test]
fn a_forward_is_for_a_domain_or_for_everything_and_a_domain_is_a_name() {
    let w = world();
    let (base, _) = edit(&w.g, |g| {
        put_dns_server(g, Some(w.device), DnsServerSoftware::Unbound);
        put_dns_server(g, Some(w.container), DnsServerSoftware::Pihole);
    });
    let a = only_server(&base, DnsServerSoftware::Unbound);
    let b = only_server(&base, DnsServerSoftware::Pihole);
    let forward = |domain: Option<&str>| {
        let (_, mut change) = edit(&base, |g| {
            let e = g
                .insert_edge(EdgeKind::Forwards, ulid(next()), a, b, fresh_prov())
                .unwrap();
            if domain.is_some() {
                g.set_field(
                    e.into(),
                    ForwardsField::Domain.key(),
                    Fqdn("placeholder.example".into()),
                    fresh_prov(),
                )
                .unwrap();
            }
        });
        // What the browser sent: a spelling the scalar may refuse, so it cannot be built as a value.
        if let Some(d) = domain {
            change.values = vec![s(d)];
        }
        guard_change(&base, &change)
    };
    assert!(forward(None).is_empty());
    assert!(forward(Some("lab.internal")).is_empty());
    for bad in ["Lab.Internal", "lab..internal", "caf\u{e9}.example"] {
        let r = forward(Some(bad));
        assert_eq!(codes(&r), ["value-not-valid"], "{bad}");
        assert_eq!(r[0].field, "domain");
        assert!(r[0].words.contains("a domain"), "{}", r[0].words);
    }

    // The same forward twice is the same fact twice; another domain, or another target, is not.
    let (one, _) = edit(&base, |g| {
        let e = g
            .insert_edge(EdgeKind::Forwards, ulid(next()), a, b, fresh_prov())
            .unwrap();
        g.set_field(
            e.into(),
            ForwardsField::Domain.key(),
            Fqdn("lab.internal".into()),
            fresh_prov(),
        )
        .unwrap();
    });
    let again = |domain: Option<&str>| {
        let (_, change) = edit(&one, |g| {
            let e = g
                .insert_edge(EdgeKind::Forwards, ulid(next()), a, b, fresh_prov())
                .unwrap();
            if let Some(d) = domain {
                g.set_field(
                    e.into(),
                    ForwardsField::Domain.key(),
                    Fqdn(d.into()),
                    fresh_prov(),
                )
                .unwrap();
            }
        });
        guard_change(&one, &change)
    };
    let r = again(Some("lab.internal"));
    assert_eq!(codes(&r), ["forwards-repeated"]);
    assert!(
        r[0].words
            .contains("forwards \"lab.internal\" to that server"),
        "{}",
        r[0].words
    );
    assert!(again(None).is_empty());
    assert!(again(Some("other.internal")).is_empty());
    // Everything, twice.
    let (every, _) = edit(&base, |g| {
        g.insert_edge(EdgeKind::Forwards, ulid(next()), a, b, fresh_prov())
            .unwrap();
    });
    let (_, twice) = edit(&every, |g| {
        g.insert_edge(EdgeKind::Forwards, ulid(next()), a, b, fresh_prov())
            .unwrap();
    });
    let r = guard_change(&every, &twice);
    assert_eq!(codes(&r), ["forwards-repeated"]);
    assert!(r[0].words.contains("forwards everything"), "{}", r[0].words);
}

#[test]
fn a_server_serves_a_zone_once() {
    let w = world();
    let (base, _) = edit(&w.g, |g| {
        put_dns_server(g, Some(w.device), DnsServerSoftware::Bind);
        put_zone(g, Some(w.site), "home.arpa");
        put_zone(g, Some(w.site), "lab.internal");
    });
    let srv = only_server(&base, DnsServerSoftware::Bind);
    let zones: Vec<NodeId> = base
        .nodes_of_kind(NodeKind::DnsZone)
        .map(|n| n.id)
        .collect();
    let (one, _) = edit(&base, |g| {
        g.insert_edge(EdgeKind::Serves, ulid(next()), srv, zones[0], fresh_prov())
            .unwrap();
    });
    let (_, other) = edit(&one, |g| {
        g.insert_edge(EdgeKind::Serves, ulid(next()), srv, zones[1], fresh_prov())
            .unwrap();
    });
    assert!(guard_change(&one, &other).is_empty());
    let (_, dup) = edit(&one, |g| {
        g.insert_edge(EdgeKind::Serves, ulid(next()), srv, zones[0], fresh_prov())
            .unwrap();
    });
    let r = guard_change(&one, &dup);
    assert_eq!(codes(&r), ["serves-repeated"]);
    assert!(
        r[0].words.contains("already serves that zone"),
        "{}",
        r[0].words
    );
    // A tombstoned Serves is not a twin.
    let old = live_edge(&one, srv, EdgeKind::Serves);
    let (gone_one, _) = edit(&one, |g| gone(g, old));
    let (_, back) = edit(&gone_one, |g| {
        g.insert_edge(EdgeKind::Serves, ulid(next()), srv, zones[0], fresh_prov())
            .unwrap();
    });
    assert!(guard_change(&gone_one, &back).is_empty());
}

#[test]
fn removing_a_device_with_its_dns_server_is_not_blocked_by_the_servers_links() {
    // The editor's cascade tombstones the owner, its server and the edges together: nothing judged.
    let w = world();
    let (base, _) = edit(&w.g, |g| {
        let srv = put_dns_server(g, Some(w.device), DnsServerSoftware::Unbound);
        let other = put_dns_server(g, Some(w.container), DnsServerSoftware::Pihole);
        g.insert_edge(EdgeKind::Forwards, ulid(next()), srv, other, fresh_prov())
            .unwrap();
        g.insert_edge(EdgeKind::Forwards, ulid(next()), srv, other, fresh_prov())
            .unwrap();
    });
    // `base` holds an old repeated forward; taking the server away is no judgement of it.
    let srv = only_server(&base, DnsServerSoftware::Unbound);
    let (_, removal) = edit(&base, |g| {
        let edges: Vec<_> = g.out(srv, EdgeKind::Forwards).map(|e| e.id).collect();
        for e in edges {
            gone(g, e);
        }
        gone(g, srv);
    });
    assert!(guard_change(&base, &removal).is_empty());
}
