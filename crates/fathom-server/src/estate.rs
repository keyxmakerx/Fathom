//! The estate index: search and Inventory across every design (ADR-0079
//! decisions 2 to 4).
//!
//! A design is one encrypted document and the browser holds one at a time, so
//! nothing could find a serial number across a thousand sites. This keeps, per
//! organisation, one row for each device, card, optic, power supply and spare
//! in every design, rebuilt by the server from its own copy of the design after
//! each accepted save or change ([`Scheduler`]).
//!
//! # What is stored, and what the database can learn
//!
//! A row's contents (name, model, serial, owning device, place, addresses) are
//! one canonical JSON object sealed under a key derived from the tenant key for
//! this index alone ([`IndexKeys`]). Search terms are keyed hashes of normalised
//! words and of every prefix of three characters or more ([`terms_of`]). So the
//! database never holds a name, an address or a serial in the clear; what it
//! can learn is which rows share a term, how often a term occurs, and each
//! row's kind, which is in the clear so Inventory can filter by it. ADR-0079
//! decision 3 records that as the price of not decrypting the estate on every
//! keystroke. A row with a warranty date also carries one shared term, so which
//! rows have a date can be learned; the date itself is in the sealed body
//! (ADR-0110).
//!
//! # Who sees a row
//!
//! Nothing here decides it. [`search`] and [`page`] take the designs the caller
//! may read, which the route works out from the person's grants at the time of
//! the question (decision 4).
//!
//! # Not `Send`
//!
//! [`rows_of`] parses a design into a `Graph`, which is not `Send`; it is
//! synchronous and returns plain rows, and the scheduler runs it under
//! `spawn_blocking`.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use deadpool_postgres::Transaction;
use fathom_canon::Json;
use fathom_graph::snap::Snapshot;
use fathom_ir::bag::FieldKey;
use fathom_ir::generated::ir_types::{
    AddressField, CardField, ChassisField, DeviceField, EdgeKind, ExternalPeerField, IssueField,
    MaintenancePlanField, MountedInField, NatPoolField, NodeKind, OverlayNetworkField,
    PassiveNodeField, PhysicalPortField, PlanStepField, PowerSupplyField, RackField, SiteField,
    StockItemField, StoreField,
};
use fathom_ir::{scalar, value};

use crate::crypto::{self, Key32, NONCE_LEN};
use crate::keys::DataKey;

/// The longest prefix kept as a term. A longer word is still a term whole.
const MAX_PREFIX: usize = 32;
/// The shortest prefix kept as a term (decision 3: "core" finds "core-sw-01",
/// "co" does not).
const MIN_PREFIX: usize = 3;
/// A cap on terms per row, so one long free-text field cannot cost a thousand
/// rows.
const MAX_TERMS: usize = 256;
/// Rows on one page of Inventory's Everywhere view.
pub const PAGE: i64 = 100;

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

/// The two keys of one organisation's index, derived from its tenant key.
pub struct IndexKeys {
    seal: Key32,
    term: Key32,
}

impl IndexKeys {
    /// HKDF-Expand from the tenant key with this index's own label, so the
    /// index key opens nothing else and nothing else opens the index.
    pub fn derive(tenant_key: &DataKey, organisation: &str) -> Self {
        let mut info = b"fathom estate index 1|".to_vec();
        info.extend_from_slice(organisation.as_bytes());
        let root = crypto::hkdf_expand(&tenant_key.key, &info);
        Self {
            seal: crypto::hkdf_expand(&root, b"seal"),
            term: crypto::hkdf_expand(&root, b"term"),
        }
    }

    /// A block of addresses as [`replace_design`] stores it and [`drawing`] looks for it.
    fn block_hash(&self, (first, len): Block) -> Vec<u8> {
        self.term_hash(&format!("addresses:{first:032x}/{len}"))
    }

    pub(crate) fn term_hash(&self, term: &str) -> Vec<u8> {
        crypto::mac(self.term.expose(), term.as_bytes()).to_vec()
    }
}

fn row_aad(organisation: &str, design: &str, element: &str, kind: &str) -> Vec<u8> {
    let mut aad = b"fathom estate row 1".to_vec();
    for part in [organisation, design, element, kind] {
        crypto::lp(&mut aad, part.as_bytes());
    }
    aad
}

// ---------------------------------------------------------------------------
// Rows, from a design
// ---------------------------------------------------------------------------

/// One thing in the estate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The node's id; for an optic, the port's.
    pub element: String,
    /// `device`, `card`, `optic`, `power_supply`, `spare`, `plan`, `issue` or `wifi`.
    pub kind: &'static str,
    /// What opening the row shows, as a label's link names it (ADR-0075): a device's,
    /// card's or power supply's chassis, an optic's port, a spare's store.
    pub open: String,
    pub name: String,
    pub model: String,
    pub serial: String,
    /// The device it belongs to, by name; empty for a device itself and a spare.
    pub device: String,
    /// Rack and U, or a spare's store and bin.
    pub place: String,
    /// A device's management address and interface addresses, without their
    /// prefix lengths.
    pub addresses: Vec<String>,
    /// A device's ports, so a link between sites can pick one (ADR-0079 decision 5).
    /// Not search terms: port names repeat on every device and would crowd out the rest.
    pub ports: Vec<Port>,
    /// What the Work tab shows of a plan, an issue or a spare that is out (sign-off r74).
    pub work: Option<Work>,
    /// The dates warranties end on what this row holds (ADR-0110): one for a spare, card or
    /// power supply, one for each dated chassis of a device. Never for what is written off or
    /// not found.
    pub warranty: Vec<Warranty>,
    /// What the IP plan's Wi-Fi tab shows of a Wi-Fi network (MOD-10).
    pub wifi: Option<crate::estate_wifi::Wifi>,
    /// A connection point's mark and far end (ADR-0095 decision 8); only on a `connection` row.
    pub point: Option<Point>,
    /// What an open plan or issue could touch, for the clash check across designs (r105 part 2).
    /// Sealed with the rest; never answered to a browser ([`strip_reach`]).
    pub touch: Option<Touch>,
}

/// Where one network meets another at a port (ADR-0095 decision 8): a row of kind
/// `connection`, whose `name` is the port's and `device` its device's or passive's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Point {
    /// `PhysicalPort.connection_point`'s word, or empty for an unmarked link to another design.
    pub meets: String,
    pub circuit: String,
    pub carrier: String,
    /// The far end as this design names it: an outside peer's label, or the device and port at
    /// the cable's other end. Never read from another design.
    pub their: String,
    /// The far design and port, when the cable is a link to another design (ADR-0079).
    pub far: Option<(String, String)>,
}

/// One open plan's or issue's reach, as `fathom_inventory::open_reach` gives it, with what the
/// clash check needs beside it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Touch {
    /// Devices: id, name and serial (serials of its chassis, space-separated).
    pub devices: Vec<(String, String, String)>,
    /// Ports: id and name (`core-sw1 Gi1/0/48`).
    pub ports: Vec<(String, String)>,
    /// Ports of its own whose cable is a link to another design: port id, far design, far port.
    pub far: Vec<(String, String, String)>,
    /// A plan's window end as typed; empty for an issue.
    pub end: String,
    pub team: String,
    pub author: String,
    /// The time zone the design's site names, or empty.
    pub zone: String,
}

/// An object of text values.
fn obj(pairs: Vec<(&str, &str)>) -> Json {
    Json::Obj(
        pairs
            .into_iter()
            .map(|(k, v)| (k.to_string(), Json::Str(v.to_string())))
            .collect(),
    )
}

impl Touch {
    fn to_json(&self) -> Json {
        let s = |v: &str| Json::Str(v.to_string());
        let mut m = BTreeMap::new();
        m.insert(
            "devices".into(),
            Json::Arr(
                self.devices
                    .iter()
                    .map(|(id, name, serial)| {
                        obj(vec![("id", id), ("name", name), ("serial", serial)])
                    })
                    .collect(),
            ),
        );
        m.insert(
            "ports".into(),
            Json::Arr(
                self.ports
                    .iter()
                    .map(|(id, name)| obj(vec![("id", id), ("name", name)]))
                    .collect(),
            ),
        );
        m.insert(
            "far".into(),
            Json::Arr(
                self.far
                    .iter()
                    .map(|(port, design, element)| {
                        obj(vec![
                            ("port", port),
                            ("design", design),
                            ("element", element),
                        ])
                    })
                    .collect(),
            ),
        );
        m.insert("end".into(), s(&self.end));
        m.insert("team".into(), s(&self.team));
        m.insert("author".into(), s(&self.author));
        m.insert("zone".into(), s(&self.zone));
        Json::Obj(m)
    }
}

/// A row as a browser may see it: without the reach the clash check keeps.
pub fn strip_reach(row: Json) -> Json {
    match row {
        Json::Obj(mut m) => {
            m.remove("touch");
            Json::Obj(m)
        }
        other => other,
    }
}

/// A plan is still going on until it is recorded, or called off before any work (schema 0.37).
fn plan_is_open(stage: &str) -> bool {
    stage != "recorded" && stage != "called_off"
}

/// A piece of work, as the Work tab lists it. The status is each kind's own (r74: "nothing is
/// said twice"): a plan's stage, an issue's stage, a spare's state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// Still going on: a plan planned or doing, an open issue, a spare on order, in transit, away or lent.
    pub open: bool,
    /// The kind's own status word: `planned`, `doing`, `recorded`, `called_off`, `open`, `closed`,
    /// `on_order`, `in_transit`, `in_repair` or `lent`.
    pub state: String,
    /// When: a plan's window start, an issue's or a spare's due date, as typed.
    pub when: String,
    /// The account it is assigned to, by id; empty for nobody.
    pub assigned: String,
    /// The same work in an outside tool: a link or a number.
    pub ticket: String,
    /// A plan's main-line steps, and how many of them are marked.
    pub steps: i64,
    pub steps_done: i64,
    /// A plan's steps that went differently.
    pub steps_differently: i64,
    /// Comments: notes on the plan, issue or spare.
    pub comments: i64,
}

/// One dated warranty, as the reminder and the Work tab list show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warranty {
    /// What opening it shows, as [`Row::open`] does.
    pub open: String,
    pub name: String,
    pub model: String,
    pub place: String,
    /// The last day of the warranty, `YYYY-MM-DD`.
    pub end: String,
}

/// The one term every row with a warranty date carries. It holds a space, which no word a
/// search makes can ([`query_terms`]), so a typed search never reaches it.
const WARRANTY_DATED: &str = "warranty dated";

/// The term every row of open work carries, and the one every finished one does.
pub const WORK_OPEN: &str = "work:open";
pub const WORK_DONE: &str = "work:done";

/// How a Fathom number is written: `W-42`.
pub fn number_word(n: i64) -> String {
    format!("W-{n}")
}

/// One port on a device's row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Port {
    pub id: String,
    pub name: String,
    /// Where this port's cable lands when it is a link to another design: that
    /// design's id and the port's id there.
    pub far: Option<(String, String)>,
}

impl Row {
    pub(crate) fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        let s = |v: &str| Json::Str(v.to_string());
        m.insert("element".into(), s(&self.element));
        m.insert("kind".into(), s(self.kind));
        m.insert("open".into(), s(&self.open));
        m.insert("name".into(), s(&self.name));
        m.insert("model".into(), s(&self.model));
        m.insert("serial".into(), s(&self.serial));
        m.insert("device".into(), s(&self.device));
        m.insert("place".into(), s(&self.place));
        m.insert(
            "addresses".into(),
            Json::Arr(self.addresses.iter().map(|a| s(a)).collect()),
        );
        if !self.ports.is_empty() {
            let ports = self
                .ports
                .iter()
                .map(|p| {
                    let mut o = BTreeMap::new();
                    o.insert("id".into(), s(&p.id));
                    o.insert("name".into(), s(&p.name));
                    if let Some((design, element)) = &p.far {
                        o.insert("farDesign".into(), s(design));
                        o.insert("farElement".into(), s(element));
                    }
                    Json::Obj(o)
                })
                .collect();
            m.insert("ports".into(), Json::Arr(ports));
        }
        if let Some(w) = &self.work {
            let mut o = BTreeMap::new();
            o.insert("open".into(), Json::Bool(w.open));
            o.insert("state".into(), s(&w.state));
            o.insert("when".into(), s(&w.when));
            o.insert("assigned".into(), s(&w.assigned));
            o.insert("ticket".into(), s(&w.ticket));
            o.insert("steps".into(), Json::Int(w.steps));
            o.insert("stepsDone".into(), Json::Int(w.steps_done));
            o.insert("stepsDifferently".into(), Json::Int(w.steps_differently));
            o.insert("comments".into(), Json::Int(w.comments));
            m.insert("work".into(), Json::Obj(o));
        }
        if let Some(p) = &self.point {
            let mut o = BTreeMap::new();
            o.insert("meets".into(), s(&p.meets));
            o.insert("circuit".into(), s(&p.circuit));
            o.insert("carrier".into(), s(&p.carrier));
            o.insert("their".into(), s(&p.their));
            if let Some((design, element)) = &p.far {
                o.insert("farDesign".into(), s(design));
                o.insert("farElement".into(), s(element));
            }
            m.insert("point".into(), Json::Obj(o));
        }
        if let Some(w) = &self.wifi {
            w.put(&mut m);
        }
        if let Some(t) = &self.touch {
            m.insert("touch".into(), t.to_json());
        }
        if !self.warranty.is_empty() {
            let list = self
                .warranty
                .iter()
                .map(|w| {
                    obj(vec![
                        ("open", w.open.as_str()),
                        ("name", w.name.as_str()),
                        ("model", w.model.as_str()),
                        ("place", w.place.as_str()),
                        ("end", w.end.as_str()),
                    ])
                })
                .collect();
            m.insert("warranty".into(), Json::Arr(list));
        }
        Json::Obj(m)
    }

    /// What a search matches on.
    fn searchable(&self) -> impl Iterator<Item = &str> {
        [
            self.name.as_str(),
            self.model.as_str(),
            self.serial.as_str(),
            self.device.as_str(),
        ]
        .into_iter()
        .chain(self.addresses.iter().map(String::as_str))
        .chain(
            self.point
                .iter()
                .flat_map(|p| [p.circuit.as_str(), p.carrier.as_str(), p.their.as_str()]),
        )
    }
}

pub(crate) fn text(value: &Option<Json>) -> String {
    match value {
        Some(Json::Str(s)) => s.clone(),
        Some(Json::Int(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// An element's fields as the snapshot carries them.
type Fields = Vec<(fathom_ir::bag::FieldKey, Option<Json>)>;

/// Every indexed thing in one design, and its tags, from its plain face.
pub fn rows_of(plain: &[u8]) -> Result<(Vec<Row>, DesignTags, DrawnAddresses), &'static str> {
    let graph = fathom_workspace::read_plain(plain).map_err(|_| "the design could not be read")?;
    let reach = fathom_inventory::open_reach(&graph);
    let snap = graph
        .to_snapshot()
        .map_err(|_| "the design could not be read")?;
    Ok((
        rows_of_snapshot(&snap, &reach),
        DesignTags::of(&graph),
        addresses_of(&snap),
    ))
}

/// The IP addresses a design carries, as address blocks: one address is a block of one, and a
/// range is the fewest blocks that make it up exactly. Blocks, so the index can hold a keyed hash
/// of each and still answer whether an address is inside a range of any length. Every block is
/// kept as IPv6, an IPv4 address as its IPv4-mapped one, so both spellings are one address.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawnAddresses(BTreeSet<Block>);

/// A block's first address, and how many of its leading bits all its addresses share.
type Block = (u128, u8);

fn as_v6(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(v4) => v4.to_ipv6_mapped().into(),
        IpAddr::V6(v6) => v6.into(),
    }
}

/// Every block that holds `ip`, one of each length.
fn blocks_holding(ip: IpAddr) -> impl Iterator<Item = Block> {
    let ip = as_v6(ip);
    (0..=128u8).map(move |len| {
        let mask = u128::MAX.checked_shl(128 - u32::from(len)).unwrap_or(0);
        (ip & mask, len)
    })
}

impl DrawnAddresses {
    pub fn contains(&self, ip: IpAddr) -> bool {
        blocks_holding(ip).any(|b| self.0.contains(&b))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn insert(&mut self, ip: IpAddr) {
        self.0.insert((as_v6(ip), 128));
    }

    /// Every address `p` covers.
    fn insert_prefix(&mut self, p: &scalar::IpPrefix) {
        let most = if p.addr.is_ipv4() { 32 } else { 128 };
        let len = 128 - (most - p.len.min(most));
        self.0.extend(blocks_holding(p.addr).filter(|b| b.1 == len));
    }

    /// Every address from `lo` to `hi`. Two ends that make no range count as two addresses.
    fn insert_range(&mut self, lo: IpAddr, hi: IpAddr) {
        if lo.is_ipv4() != hi.is_ipv4() || as_v6(lo) > as_v6(hi) {
            self.insert(lo);
            self.insert(hi);
            return;
        }
        let (mut lo, hi) = (as_v6(lo), as_v6(hi));
        while lo <= hi {
            // The largest block that starts at `lo` and does not pass `hi`.
            let mut free = lo.trailing_zeros();
            let last = loop {
                let last = lo | u128::MAX.checked_shr(128 - free).unwrap_or(0);
                if last <= hi {
                    break last;
                }
                free -= 1;
            };
            self.0.insert((lo, (128 - free) as u8));
            let Some(next) = last.checked_add(1) else {
                return;
            };
            lo = next;
        }
    }
}

/// Every IP address any live thing or link in a design carries, whatever its kind and field: a
/// device's, an interface's, a guest's NIC, an overlay or pool member, a next hop, a server a
/// config names. Told by the field's type in the schema and not from a list of fields, so a kind
/// added later is covered without anyone remembering to add it here. An address with a prefix
/// length gives the address, except where the prefix is the pool itself ([`WHOLE_PREFIX`]); a
/// range gives every address in it.
///
/// Not found: an address in a field that is not typed as one, such as a name, a note, a URL or a
/// captured config.
pub fn addresses_of(snap: &Snapshot) -> DrawnAddresses {
    let mut out = DrawnAddresses::default();
    for n in &snap.nodes {
        if n.absent_since.is_none() {
            put_fields(&n.fields, &mut out);
        }
    }
    for e in &snap.edges {
        if e.absent_since.is_none() {
            put_fields(&e.fields, &mut out);
        }
    }
    out
}

/// Prefix fields that hand out every address the prefix covers.
const WHOLE_PREFIX: [FieldKey; 2] = [
    NatPoolField::Address.key(),
    OverlayNetworkField::Range.key(),
];

fn put_fields(fields: &[fathom_graph::snap::FieldSnap], out: &mut DrawnAddresses) {
    let slot = |f: &fathom_graph::snap::FieldSnap| {
        let value = f.value.as_ref()?;
        fathom_ir::generated::accessors::slot_from_canon(f.key, value).ok()
    };
    // A NAT pool may write a range as two fields (`address A to B`).
    let pool_end = fields
        .iter()
        .find(|f| f.key == NatPoolField::AddressTo.key())
        .and_then(slot)
        .and_then(|s| s.downcast_ref::<scalar::IpPrefix>().map(|p| p.addr));
    for f in fields {
        let Some(slot) = slot(f) else { continue };
        match slot.downcast_ref::<scalar::IpPrefix>() {
            Some(first) if f.key == NatPoolField::Address.key() && pool_end.is_some() => {
                out.insert_range(first.addr, pool_end.unwrap_or(first.addr));
            }
            Some(p) if WHOLE_PREFIX.contains(&f.key) => out.insert_prefix(p),
            _ => put_slot(slot.as_ref(), out),
        }
    }
}

/// The addresses in one field's value, by its type. A type that can hold an address and is not
/// here fails `every_ip_field_in_the_schema_is_indexed_for_its_address`.
fn put_slot(slot: &dyn Any, out: &mut DrawnAddresses) {
    put_attributes(slot, out);
    put_typed::<scalar::IpAddr>(slot, out, |v, out| out.insert(v.0));
    put_typed::<scalar::Ip4Addr>(slot, out, |v, out| out.insert(v.0.into()));
    put_typed::<scalar::Ip6Addr>(slot, out, |v, out| out.insert(v.0.into()));
    put_typed::<scalar::InterfaceAddress>(slot, out, |v, out| out.insert(v.addr));
    put_typed::<scalar::IpPrefix>(slot, out, |v, out| out.insert(v.addr));
    put_typed::<scalar::IpRange>(slot, out, |v, out| out.insert_range(v.lo, v.hi));
    let hop = |v: &value::NextHop, out: &mut DrawnAddresses| {
        if let value::NextHop::Address(a) = v {
            out.insert(a.0);
        }
    };
    put_typed::<value::NextHop>(slot, out, hop);
    put_typed::<value::QualifiedNextHop>(slot, out, |v, out| hop(&v.next_hop, out));
    put_typed::<value::PeerSpec>(slot, out, |v, out| {
        if let value::PeerSpec::Address(a) = v {
            out.insert(a.0);
        }
    });
    put_typed::<value::SyslogHost>(slot, out, |v, out| {
        if let value::SyslogHost::Address(a) = v {
            out.insert(a.0);
        }
    });
    put_typed::<value::AddressValue>(slot, out, |v, out| match v {
        value::AddressValue::Prefix(p) => out.insert(p.addr),
        value::AddressValue::Range(r) => out.insert_range(r.lo, r.hi),
        value::AddressValue::Host(a) => out.insert(a.0),
        value::AddressValue::Fqdn(_) | value::AddressValue::Any => {}
    });
    put_typed::<value::NatAction>(slot, out, |v, out| {
        if let value::NatAction::Static(p) = v {
            out.insert(p.addr);
        }
    });
}

/// An address among a thing's attributes, typed as one (a pasted config's extra settings).
fn put_attributes(slot: &dyn Any, out: &mut DrawnAddresses) {
    let Some(all) = slot.downcast_ref::<BTreeMap<scalar::Identifier, value::AttrValue>>() else {
        return;
    };
    for v in all.values() {
        match v {
            value::AttrValue::IpPrefix(p) => out.insert(p.addr),
            value::AttrValue::InterfaceAddress(a) => out.insert(a.addr),
            _ => {}
        }
    }
}

/// `put` for a slot of one `T` or a list of them; nothing for any other type.
fn put_typed<T: 'static>(
    slot: &dyn Any,
    out: &mut DrawnAddresses,
    put: impl Fn(&T, &mut DrawnAddresses),
) {
    if let Some(v) = slot.downcast_ref::<T>() {
        put(v, out);
    } else if let Some(items) = slot.downcast_ref::<Vec<T>>() {
        items.iter().for_each(|v| put(v, out));
    }
}

/// An address as one value: an IPv4-mapped IPv6 address is the IPv4 one.
pub fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

/// One tag in a design, as Steward › Tags counts it (sign-off d86).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagUse {
    pub name: String,
    pub things: i64,
}

/// A design's tags: each one with how many things carry it, and the tags on each thing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesignTags {
    pub uses: Vec<TagUse>,
    pub by_element: BTreeMap<String, Vec<String>>,
}

impl DesignTags {
    pub fn of(graph: &fathom_graph::Graph) -> Self {
        let groups = fathom_workspace::tags::tag_groups(graph);
        Self {
            uses: groups
                .values()
                .map(|g| TagUse {
                    name: g.name.clone(),
                    things: g.things.len() as i64,
                })
                .collect(),
            by_element: fathom_workspace::tags::tags_by_object(&groups)
                .into_iter()
                .map(|(id, names)| (id.to_string(), names))
                .collect(),
        }
    }

    /// The tags on a row: a device's own. A port's tags never reach its optic's row.
    fn on(&self, row: &Row) -> &[String] {
        match (row.kind, self.by_element.get(&row.element)) {
            ("device", Some(names)) => names,
            _ => &[],
        }
    }

    fn to_json(&self) -> Json {
        Json::Arr(
            self.uses
                .iter()
                .map(|u| {
                    let mut m = BTreeMap::new();
                    m.insert("name".into(), Json::Str(u.name.clone()));
                    m.insert("things".into(), Json::Int(u.things));
                    Json::Obj(m)
                })
                .collect(),
        )
    }

    fn uses_from_json(json: &Json) -> Option<Vec<TagUse>> {
        let Json::Arr(items) = json else {
            return None;
        };
        items
            .iter()
            .map(|item| match item {
                Json::Obj(m) => match (m.get("name"), m.get("things")) {
                    (Some(Json::Str(name)), Some(Json::Int(things))) => Some(TagUse {
                        name: name.clone(),
                        things: *things,
                    }),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }
}

/// The term a device carrying a tag is found by: `tag:` and the tag's key, whole, spaces and all.
pub fn tag_term(name: &str) -> String {
    format!("{TAG_PREFIX}{}", fathom_workspace::tags::tag_key(name))
}

const TAG_PREFIX: &str = "tag:";

fn tags_aad(organisation: &str, design: &str) -> Vec<u8> {
    let mut aad = b"fathom estate tags 1".to_vec();
    for part in [organisation, design] {
        crypto::lp(&mut aad, part.as_bytes());
    }
    aad
}

/// The one dated warranty of a card, power supply or spare; none without a date.
fn dated(end: Option<String>, open: &str, name: &str, model: &str, place: &str) -> Vec<Warranty> {
    end.filter(|e| !e.is_empty())
        .map(|end| Warranty {
            open: open.to_string(),
            name: name.to_string(),
            model: model.to_string(),
            place: place.to_string(),
            end,
        })
        .into_iter()
        .collect()
}

/// [`rows_of`] over a snapshot already in hand, with the engine's reach of its open work.
pub fn rows_of_snapshot(snap: &Snapshot, reach: &[fathom_inventory::Reach]) -> Vec<Row> {
    // Live nodes' fields by id, and live edges by kind.
    let mut fields: HashMap<String, (NodeKind, BTreeMap<fathom_ir::bag::FieldKey, Option<Json>>)> =
        HashMap::new();
    for node in &snap.nodes {
        if node.absent_since.is_some() {
            continue;
        }
        let map = node
            .fields
            .iter()
            .map(|f| (f.key, f.value.clone()))
            .collect();
        fields.insert(node.id.to_string(), (node.id.kind, map));
    }
    let field = |id: &str, key: fathom_ir::bag::FieldKey| -> String {
        fields
            .get(id)
            .and_then(|(_, m)| m.get(&key))
            .map(text)
            .unwrap_or_default()
    };

    // from -> [(to, edge fields)] for the edges this walks.
    let mut out_edges: HashMap<(EdgeKind, String), Vec<(String, Fields)>> = HashMap::new();
    for edge in &snap.edges {
        if edge.absent_since.is_some() {
            continue;
        }
        let (from, to) = (edge.from.to_string(), edge.to.to_string());
        if !fields.contains_key(&from) || !fields.contains_key(&to) {
            continue;
        }
        out_edges.entry((edge.id.kind, from)).or_default().push((
            to,
            edge.fields
                .iter()
                .map(|f| (f.key, f.value.clone()))
                .collect(),
        ));
    }
    // Whether a fitted thing is marked "not found since".
    let not_found = |id: &str, mark: FieldKey| !field(id, mark).is_empty();
    let targets = |kind: EdgeKind, from: &str| -> Vec<String> {
        out_edges
            .get(&(kind, from.to_string()))
            .map(|v| v.iter().map(|(t, _)| t.clone()).collect())
            .unwrap_or_default()
    };

    // A chassis's rack and U.
    let place_of_chassis = |chassis: &str| -> String {
        let Some(mounts) = out_edges.get(&(EdgeKind::MountedIn, chassis.to_string())) else {
            return String::new();
        };
        let Some((rack, edge_fields)) = mounts.first() else {
            return String::new();
        };
        let label = field(rack, RackField::Label.key());
        let u = edge_fields
            .iter()
            .find(|(k, _)| *k == MountedInField::PositionU.key())
            .map(|(_, v)| text(v))
            .unwrap_or_default();
        match (label.is_empty(), u.is_empty()) {
            (true, _) => String::new(),
            (false, true) => label,
            (false, false) => format!("{label} U{u}"),
        }
    };

    // A port's link to another design: port -> cable -> the cable's other end, an
    // ExternalPeer that names a far design and element.
    let mut far_of_port: HashMap<String, (String, String)> = HashMap::new();
    // Each port's cable's other end, a port or a peer (ADR-0095: a connection point's far side).
    let mut other_end: HashMap<String, String> = HashMap::new();
    for ((kind, _cable), ends) in &out_edges {
        if *kind != EdgeKind::Terminates {
            continue;
        }
        if let [(a, _), (b, _)] = ends.as_slice() {
            other_end.insert(a.clone(), b.clone());
            other_end.insert(b.clone(), a.clone());
        }
        let peer = ends
            .iter()
            .find(|(to, _)| matches!(fields.get(to), Some((NodeKind::ExternalPeer, _))));
        let Some((peer, _)) = peer else { continue };
        let design = field(peer, ExternalPeerField::FarDesign.key());
        let element = field(peer, ExternalPeerField::FarElement.key());
        if design.is_empty() || element.is_empty() {
            continue;
        }
        for (to, _) in ends {
            if matches!(fields.get(to), Some((NodeKind::PhysicalPort, _))) {
                far_of_port.insert(to.clone(), (design.clone(), element.clone()));
            }
        }
    }

    let mut rows = Vec::new();
    let mut chassis_owner: HashMap<String, String> = HashMap::new();

    let mut ids: Vec<&String> = fields.keys().collect();
    ids.sort();

    for id in &ids {
        let (kind, _) = &fields[*id];
        if *kind != NodeKind::Device {
            continue;
        }
        let name = field(id, DeviceField::Hostname.key());
        let chassis = targets(EdgeKind::HasChassis, id);
        for c in &chassis {
            chassis_owner.insert(c.clone(), name.clone());
        }
        let first = chassis.first().cloned().unwrap_or_default();
        let mut addresses = Vec::new();
        let management = field(id, DeviceField::ManagementAddress.key());
        if !management.is_empty() {
            addresses.push(management);
        }
        for interface in targets(EdgeKind::HasInterface, id) {
            for unit in targets(EdgeKind::HasUnit, &interface) {
                for address in targets(EdgeKind::HasAddress, &unit) {
                    let value = field(&address, AddressField::Value.key());
                    let bare = value.split('/').next().unwrap_or("").to_string();
                    if !bare.is_empty() && !addresses.contains(&bare) {
                        addresses.push(bare);
                    }
                }
            }
        }
        let mut port_ids: Vec<String> = chassis
            .iter()
            .flat_map(|c| targets(EdgeKind::HasPort, c))
            .collect();
        port_ids.sort();
        port_ids.dedup();
        let ports = port_ids
            .into_iter()
            .map(|port| Port {
                name: field(&port, PhysicalPortField::Label.key()),
                far: far_of_port.get(&port).cloned(),
                id: port,
            })
            .collect();
        let warranty = chassis
            .iter()
            .filter(|c| !not_found(c, ChassisField::MissingSince.key()))
            .filter_map(|c| {
                let end = field(c, ChassisField::WarrantyEnd.key());
                let unit = field(c, ChassisField::Hostname.key());
                (!end.is_empty()).then(|| Warranty {
                    open: c.clone(),
                    name: if unit.is_empty() { name.clone() } else { unit },
                    model: field(c, ChassisField::Model.key()),
                    place: place_of_chassis(c),
                    end,
                })
            })
            .collect();
        rows.push(Row {
            element: (*id).clone(),
            kind: "device",
            open: if first.is_empty() {
                (*id).clone()
            } else {
                first.clone()
            },
            name,
            model: chassis
                .iter()
                .map(|c| field(c, ChassisField::Model.key()))
                .find(|m| !m.is_empty())
                .unwrap_or_default(),
            serial: chassis
                .iter()
                .map(|c| field(c, ChassisField::Serial.key()))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
            device: String::new(),
            place: if first.is_empty() {
                String::new()
            } else {
                place_of_chassis(&first)
            },
            addresses,
            ports,
            warranty,
            work: None,
            point: None,
            wifi: None,
            touch: None,
        });
    }

    // Cards, at any depth under a chassis; power supplies; optics in ports.
    for id in &ids {
        let (kind, _) = &fields[*id];
        if *kind != NodeKind::Chassis {
            continue;
        }
        let device = chassis_owner.get(*id).cloned().unwrap_or_default();
        let place = place_of_chassis(id);
        // What is in a box that was not found was not found either.
        let box_gone = not_found(id, ChassisField::MissingSince.key());
        let mut stack: Vec<(String, bool)> = targets(EdgeKind::HasCard, id)
            .into_iter()
            .map(|card| (card, box_gone))
            .collect();
        let mut seen = BTreeSet::new();
        while let Some((card, inside_gone)) = stack.pop() {
            if !seen.insert(card.clone()) {
                continue;
            }
            let gone = inside_gone || not_found(&card, CardField::MissingSince.key());
            stack.extend(
                targets(EdgeKind::HasCard, &card)
                    .into_iter()
                    .map(|inner| (inner, gone)),
            );
            let slot = field(&card, CardField::Slot.key());
            let mut name = field(&card, CardField::Name.key());
            if name.is_empty() {
                name = slot.clone();
            }
            let warranty = dated(
                (!gone).then(|| field(&card, CardField::WarrantyEnd.key())),
                id,
                &name,
                &field(&card, CardField::Model.key()),
                &place,
            );
            rows.push(Row {
                element: card.clone(),
                kind: "card",
                open: (*id).clone(),
                name,
                model: field(&card, CardField::Model.key()),
                serial: field(&card, CardField::Serial.key()),
                device: device.clone(),
                place: place.clone(),
                addresses: Vec::new(),
                ports: Vec::new(),
                warranty,
                work: None,
                point: None,
                wifi: None,
                touch: None,
            });
        }
        let mut ports = targets(EdgeKind::HasPort, id);
        for psu in targets(EdgeKind::FittedIn, id) {
            ports.extend(targets(EdgeKind::HasPort, &psu));
            let gone = box_gone || not_found(&psu, PowerSupplyField::MissingSince.key());
            let warranty = dated(
                (!gone).then(|| field(&psu, PowerSupplyField::WarrantyEnd.key())),
                id,
                &field(&psu, PowerSupplyField::Slot.key()),
                &field(&psu, PowerSupplyField::Model.key()),
                &place,
            );
            rows.push(Row {
                element: psu.clone(),
                kind: "power_supply",
                open: (*id).clone(),
                name: field(&psu, PowerSupplyField::Slot.key()),
                model: field(&psu, PowerSupplyField::Model.key()),
                serial: field(&psu, PowerSupplyField::Serial.key()),
                device: device.clone(),
                place: place.clone(),
                addresses: Vec::new(),
                ports: Vec::new(),
                warranty,
                work: None,
                point: None,
                wifi: None,
                touch: None,
            });
        }
        ports.sort();
        for port in ports {
            let optic = fields
                .get(&port)
                .and_then(|(_, m)| m.get(&PhysicalPortField::Transceiver.key()))
                .cloned()
                .flatten();
            let Some(Json::Obj(t)) = optic else { continue };
            let get = |k: &str| match t.get(k) {
                Some(Json::Str(s)) => s.clone(),
                _ => String::new(),
            };
            rows.push(Row {
                element: port.clone(),
                kind: "optic",
                open: port.clone(),
                name: field(&port, PhysicalPortField::Label.key()),
                model: [get("vendor"), get("part"), get("type")]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
                serial: get("serial"),
                device: device.clone(),
                place: place.clone(),
                addresses: Vec::new(),
                ports: Vec::new(),
                warranty: Vec::new(),
                work: None,
                point: None,
                wifi: None,
                touch: None,
            });
        }
    }

    // Connection points (ADR-0095 decision 8): a port marked as one, or whose cable is a link to
    // another design. One row each, on a device's chassis or a passive.
    let mut port_owner: HashMap<String, (String, String)> = HashMap::new();
    for id in &ids {
        let (kind, _) = &fields[*id];
        let (name, place) = match kind {
            NodeKind::Chassis => (
                chassis_owner.get(*id).cloned().unwrap_or_default(),
                place_of_chassis(id),
            ),
            NodeKind::PassiveNode => (field(id, PassiveNodeField::Label.key()), String::new()),
            _ => continue,
        };
        for port in targets(EdgeKind::HasPort, id) {
            port_owner.insert(port, (name.clone(), place.clone()));
        }
    }
    let port_word = |port: &str| -> String {
        let (owner, _) = port_owner.get(port).cloned().unwrap_or_default();
        let label = field(port, PhysicalPortField::Label.key());
        [owner, label]
            .into_iter()
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    };
    for id in &ids {
        let (kind, _) = &fields[*id];
        if *kind != NodeKind::PhysicalPort {
            continue;
        }
        let meets = field(id, PhysicalPortField::ConnectionPoint.key());
        let far = far_of_port.get(*id).cloned();
        if meets.is_empty() && far.is_none() {
            continue;
        }
        let their = match other_end.get(*id) {
            Some(end) => match fields.get(end) {
                Some((NodeKind::ExternalPeer, _)) => field(end, ExternalPeerField::Label.key()),
                Some((NodeKind::PhysicalPort, _)) => port_word(end),
                _ => String::new(),
            },
            None => String::new(),
        };
        let (device, place) = port_owner.get(*id).cloned().unwrap_or_default();
        rows.push(Row {
            element: (*id).clone(),
            kind: "connection",
            open: (*id).clone(),
            name: field(id, PhysicalPortField::Label.key()),
            model: String::new(),
            serial: String::new(),
            device,
            place,
            addresses: Vec::new(),
            ports: Vec::new(),
            warranty: Vec::new(),
            work: None,
            touch: None,
            wifi: None,
            point: Some(Point {
                meets,
                circuit: field(id, PhysicalPortField::Circuit.key()),
                carrier: field(id, PhysicalPortField::Carrier.key()),
                their,
                far,
            }),
        });
    }

    for id in &ids {
        let (kind, _) = &fields[*id];
        if *kind != NodeKind::StockItem {
            continue;
        }
        let store_id = targets(EdgeKind::InStore, id).first().cloned();
        let store = store_id
            .as_ref()
            .map(|s| field(s, StoreField::Name.key()))
            .unwrap_or_default();
        let bin = field(id, StockItemField::Bin.key());
        let mut name = field(id, StockItemField::Name.key());
        if name.is_empty() {
            name = field(id, StockItemField::Part.key());
        }
        let state = field(id, StockItemField::State.key());
        let out = matches!(
            state.as_str(),
            "on_order" | "in_transit" | "in_repair" | "lent"
        );
        let work = out.then(|| Work {
            open: true,
            state: state.clone(),
            when: field(id, StockItemField::Due.key()),
            assigned: field(id, StockItemField::AssignedTo.key()),
            ticket: field(id, StockItemField::Ticket.key()),
            comments: targets(EdgeKind::HasNote, id).len() as i64,
            ..Work::default()
        });
        // A written-off or missing item is found by its serial and says so (ADR-0110).
        let gone = match state.as_str() {
            "retired" => "Written off",
            "missing" => "Missing",
            _ => "",
        };
        let open = store_id.unwrap_or_else(|| (*id).clone());
        let model = field(id, StockItemField::Model.key());
        let place = [gone.to_owned(), store, bin]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        // `gone` is set for a written-off or missing item, which has no reminder.
        let warranty = dated(
            gone.is_empty()
                .then(|| field(id, StockItemField::WarrantyEnd.key())),
            &open,
            &name,
            &model,
            &place,
        );
        rows.push(Row {
            element: (*id).clone(),
            kind: "spare",
            open,
            name,
            model,
            serial: field(id, StockItemField::Serial.key()),
            device: String::new(),
            place,
            addresses: Vec::new(),
            ports: Vec::new(),
            warranty,
            work,
            point: None,
            wifi: None,
            touch: None,
        });
    }

    // Maintenance plans and "It's down" issues (sign-off r74): the Work tab's own rows.
    let hostname_of = |device: &str| field(device, DeviceField::Hostname.key());
    // The site's time zone, when the design's sites name exactly one.
    let mut zones: BTreeSet<String> = fields
        .iter()
        .filter(|(_, (k, _))| *k == NodeKind::Site)
        .map(|(id, _)| field(id, SiteField::Timezone.key()))
        .filter(|z| !z.is_empty())
        .collect();
    let zone = if zones.len() == 1 {
        zones.pop_first().unwrap_or_default()
    } else {
        String::new()
    };
    let serial_of = |device: &str| {
        targets(EdgeKind::HasChassis, device)
            .iter()
            .map(|c| field(c, ChassisField::Serial.key()))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let reach_of: HashMap<String, &fathom_inventory::Reach> =
        reach.iter().map(|r| (r.work.to_string(), r)).collect();
    let touch_of = |id: &str, end: String, team: String, author: String| {
        reach_of.get(id).map(|r| Touch {
            devices: r
                .devices
                .iter()
                .map(|(d, name)| (d.clone(), name.clone(), serial_of(d)))
                .collect(),
            ports: r.ports.clone(),
            far: r
                .ports
                .iter()
                .filter_map(|(p, _)| {
                    far_of_port
                        .get(p)
                        .map(|(d, e)| (p.clone(), d.clone(), e.clone()))
                })
                .collect(),
            end,
            team,
            author,
            zone: zone.clone(),
        })
    };
    let place_of_device = |device: &str| {
        targets(EdgeKind::HasChassis, device)
            .first()
            .map(|c| place_of_chassis(c))
            .unwrap_or_default()
    };
    for id in &ids {
        let (kind, _) = &fields[*id];
        match kind {
            NodeKind::MaintenancePlan => {
                let stage = field(id, MaintenancePlanField::Stage.key());
                let mut steps = 0;
                let mut done = 0;
                let mut differently = 0;
                for step in targets(EdgeKind::HasStep, id) {
                    // A step on an If path is not on the line of work until it is taken.
                    if !field(&step, PlanStepField::BranchOf.key()).is_empty() {
                        continue;
                    }
                    steps += 1;
                    match field(&step, PlanStepField::State.key()).as_str() {
                        "done" => done += 1,
                        "went_differently" => {
                            done += 1;
                            differently += 1;
                        }
                        _ => {}
                    }
                }
                rows.push(Row {
                    element: (*id).clone(),
                    kind: "plan",
                    open: (*id).clone(),
                    name: field(id, MaintenancePlanField::Title.key()),
                    model: String::new(),
                    serial: String::new(),
                    device: String::new(),
                    place: String::new(),
                    addresses: Vec::new(),
                    ports: Vec::new(),
                    warranty: Vec::new(),
                    work: Some(Work {
                        open: plan_is_open(&stage),
                        state: stage,
                        when: field(id, MaintenancePlanField::WindowStart.key()),
                        assigned: field(id, MaintenancePlanField::AssignedTo.key()),
                        ticket: field(id, MaintenancePlanField::Ticket.key()),
                        steps,
                        steps_done: done,
                        steps_differently: differently,
                        comments: targets(EdgeKind::HasNote, id).len() as i64,
                    }),
                    point: None,
                    wifi: None,
                    touch: touch_of(
                        id,
                        field(id, MaintenancePlanField::WindowEnd.key()),
                        field(id, MaintenancePlanField::Team.key()),
                        field(id, MaintenancePlanField::Author.key()),
                    ),
                });
            }
            NodeKind::Issue => {
                let stage = field(id, IssueField::Stage.key());
                let device = field(id, IssueField::Device.key());
                rows.push(Row {
                    element: (*id).clone(),
                    kind: "issue",
                    open: (*id).clone(),
                    name: field(id, IssueField::Title.key()),
                    model: String::new(),
                    serial: String::new(),
                    device: hostname_of(&device),
                    place: place_of_device(&device),
                    addresses: Vec::new(),
                    ports: Vec::new(),
                    warranty: Vec::new(),
                    work: Some(Work {
                        open: stage != "closed",
                        state: stage,
                        when: field(id, IssueField::Due.key()),
                        assigned: field(id, IssueField::AssignedTo.key()),
                        ticket: field(id, IssueField::Ticket.key()),
                        comments: targets(EdgeKind::HasNote, id).len() as i64,
                        ..Work::default()
                    }),
                    point: None,
                    wifi: None,
                    touch: touch_of(
                        id,
                        String::new(),
                        String::new(),
                        field(id, IssueField::Author.key()),
                    ),
                });
            }
            _ => {}
        }
    }
    rows.extend(crate::estate_wifi::rows(snap));
    rows
}

// ---------------------------------------------------------------------------
// Terms
// ---------------------------------------------------------------------------

/// Lowercased words of a value, split on whitespace, `,` and `/`.
fn words(value: &str) -> impl Iterator<Item = String> + '_ {
    value
        .split(|c: char| c.is_whitespace() || c == ',' || c == '/')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
}

/// Every term a row is found by: each word whole, and each prefix of
/// [`MIN_PREFIX`] to [`MAX_PREFIX`] characters.
pub fn terms_of(row: &Row) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    out.insert(format!("kind:{}", row.kind));
    if let Some(work) = &row.work {
        out.insert(if work.open { WORK_OPEN } else { WORK_DONE }.to_string());
    }
    for value in row.searchable() {
        for word in words(value) {
            let chars: Vec<char> = word.chars().collect();
            for n in MIN_PREFIX..=chars.len().min(MAX_PREFIX) {
                out.insert(chars[..n].iter().collect());
            }
            out.insert(word);
            if out.len() >= MAX_TERMS {
                return out;
            }
        }
    }
    out
}

/// The terms that lead from a port to its device's row, so a link between sites opens only
/// the devices holding the ports it asks about (sign-off r61), not every device in each design.
/// Kept apart from [`terms_of`] so a device with many ports never crowds out its search words.
/// A search that types one finds only a row it could already read.
fn port_terms(row: &Row) -> impl Iterator<Item = String> + '_ {
    let marker = (!row.ports.is_empty()).then(|| PORTS_INDEXED.to_string());
    row.ports
        .iter()
        .map(|p| format!("port:{}", p.id))
        .chain(marker)
}

/// Carried by every device row indexed with [`port_terms`]: a design with none was indexed
/// before them, and [`devices_holding`] reads its devices whole until its next rebuild.
const PORTS_INDEXED: &str = "ports:indexed";

/// The terms a query asks for: each word, cut to [`MAX_PREFIX`] characters so a
/// long word still matches its longest stored prefix.
pub fn query_terms(query: &str) -> Vec<String> {
    // `tag:card payments` asks for one tag, by its key, spaces and all.
    let trimmed = query.trim();
    if trimmed.len() > TAG_PREFIX.len()
        && trimmed.is_char_boundary(TAG_PREFIX.len())
        && trimmed[..TAG_PREFIX.len()].eq_ignore_ascii_case(TAG_PREFIX)
    {
        let name = &trimmed[TAG_PREFIX.len()..];
        if !name.trim().is_empty() {
            return vec![tag_term(name)];
        }
    }
    let mut out: Vec<String> = words(query)
        .map(|w| w.chars().take(MAX_PREFIX).collect())
        .collect();
    out.sort();
    out.dedup();
    out
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

/// One rebuild of a design at a time across every server: the scheduler that coalesces
/// rebuilds is per process, and behind a load balancer two servers can rebuild one design at
/// once. Held to the end of the caller's transaction; taking it again in the same transaction
/// is free.
async fn lock_design(tx: &Transaction<'_>, organisation: &str, design: &str) -> Result<(), String> {
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
        &[&format!("fathom estate index|{organisation}|{design}")],
    )
    .await
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// The work rows the index holds for `design`, opened, and the version they were built at;
/// `None` when the design was never indexed. What a rebuild compares against (ADR-0106). Takes
/// the rebuild's lock first, so what it reads is what [`replace_design`] replaces.
pub async fn work_rows_of_design(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    design: &str,
) -> Result<Option<(i64, Vec<Json>)>, String> {
    lock_design(tx, organisation, design).await?;
    let built = tx
        .query_opt(
            "SELECT design_version FROM estate_built WHERE organisation_id = $1 AND design_id = $2",
            &[&organisation, &design],
        )
        .await
        .map_err(|e| e.to_string())?;
    let Some(built) = built.map(|r| r.get::<_, i64>(0)) else {
        return Ok(None);
    };
    let rows = tx
        .query(
            "SELECT element_id FROM estate_rows WHERE organisation_id = $1 AND design_id = $2 \
               AND kind IN ('plan', 'issue', 'spare')",
            &[&organisation, &design],
        )
        .await
        .map_err(|e| e.to_string())?;
    let pairs: Vec<(String, String)> = rows
        .iter()
        .map(|r| (design.to_string(), r.get(0)))
        .collect();
    let hits = open_rows(tx, keys, organisation, &pairs).await?;
    Ok(Some((built, hits.into_iter().map(|h| h.row).collect())))
}

/// Replace one design's rows with `rows`, built at `version`. In the caller's
/// tenant transaction. Answers false when a newer build was already there and nothing changed.
#[allow(clippy::too_many_arguments)]
pub async fn replace_design(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    design: &str,
    version: i64,
    rows: &[Row],
    tags: &DesignTags,
    addresses: &DrawnAddresses,
) -> Result<bool, String> {
    let db = |e: tokio_postgres::Error| e.to_string();
    lock_design(tx, organisation, design).await?;
    // A rebuild that read an older version than the one already indexed has nothing to add,
    // and replacing would put the older rows back.
    let built = tx
        .query_opt(
            "SELECT design_version FROM estate_built WHERE organisation_id = $1 AND design_id = $2",
            &[&organisation, &design],
        )
        .await
        .map_err(db)?
        .map(|r| r.get::<_, i64>(0));
    if built.is_some_and(|b| b > version) {
        return Ok(false);
    }
    tx.execute(
        "DELETE FROM estate_rows WHERE organisation_id = $1 AND design_id = $2",
        &[&organisation, &design],
    )
    .await
    .map_err(db)?;
    let work: Vec<&str> = rows
        .iter()
        .filter(|r| r.work.is_some())
        .map(|r| r.element.as_str())
        .collect();
    let numbers = give_numbers(tx, organisation, design, &work).await?;
    let mut elements = Vec::with_capacity(rows.len());
    let mut kinds = Vec::with_capacity(rows.len());
    let mut sealed = Vec::with_capacity(rows.len());
    let mut nonces = Vec::with_capacity(rows.len());
    let mut term_hashes: Vec<Vec<u8>> = Vec::new();
    let mut term_elements: Vec<String> = Vec::new();
    for row in rows {
        let nonce = crypto::random_nonce().map_err(|e| format!("{e:?}"))?;
        let aad = row_aad(organisation, design, &row.element, row.kind);
        let number = numbers.get(&row.element).copied();
        let mut json = row.to_json();
        let on = tags.on(row);
        if let Json::Obj(m) = &mut json {
            if let Some(n) = number {
                m.insert("number".into(), Json::Int(n));
            }
            if !on.is_empty() {
                m.insert(
                    "tags".into(),
                    Json::Arr(on.iter().map(|t| Json::Str(t.clone())).collect()),
                );
            }
        }
        let body = crypto::seal(&keys.seal, &nonce, &json.to_canonical_bytes(), &aad)
            .map_err(|e| format!("{e:?}"))?;
        elements.push(row.element.clone());
        kinds.push(row.kind.to_string());
        sealed.push(body);
        nonces.push(nonce.to_vec());
        let number_term = number.map(|n| number_word(n).to_lowercase());
        for term in terms_of(row)
            .into_iter()
            .chain(port_terms(row))
            .chain(on.iter().map(|t| tag_term(t)))
            .chain(number_term)
            .chain((!row.warranty.is_empty()).then(|| WARRANTY_DATED.to_string()))
            .chain(crate::work_clashes::reach_terms(design, row))
        {
            term_hashes.push(keys.term_hash(&term));
            term_elements.push(row.element.clone());
        }
    }
    tx.execute(
        "INSERT INTO estate_rows \
             (organisation_id, design_id, element_id, kind, design_version, sealed, nonce) \
         SELECT $1, $2, e, k, $3, s, n \
         FROM unnest($4::text[], $5::text[], $6::bytea[], $7::bytea[]) AS t(e, k, s, n)",
        &[
            &organisation,
            &design,
            &version,
            &elements,
            &kinds,
            &sealed,
            &nonces,
        ],
    )
    .await
    .map_err(db)?;
    tx.execute(
        "INSERT INTO estate_terms (organisation_id, term, design_id, element_id) \
         SELECT DISTINCT $1, t, $2, e FROM unnest($3::bytea[], $4::text[]) AS u(t, e)",
        &[&organisation, &design, &term_hashes, &term_elements],
    )
    .await
    .map_err(db)?;
    tx.execute(
        "DELETE FROM estate_tags WHERE organisation_id = $1 AND design_id = $2",
        &[&organisation, &design],
    )
    .await
    .map_err(db)?;
    let nonce = crypto::random_nonce().map_err(|e| format!("{e:?}"))?;
    let sealed_tags = crypto::seal(
        &keys.seal,
        &nonce,
        &tags.to_json().to_canonical_bytes(),
        &tags_aad(organisation, design),
    )
    .map_err(|e| format!("{e:?}"))?;
    tx.execute(
        "INSERT INTO estate_tags (organisation_id, design_id, design_version, sealed, nonce) \
         VALUES ($1, $2, $3, $4, $5)",
        &[
            &organisation,
            &design,
            &version,
            &sealed_tags,
            &nonce.to_vec(),
        ],
    )
    .await
    .map_err(db)?;
    tx.execute(
        "DELETE FROM estate_addresses WHERE organisation_id = $1 AND design_id = $2",
        &[&organisation, &design],
    )
    .await
    .map_err(db)?;
    let hashes: Vec<Vec<u8>> = addresses.0.iter().map(|b| keys.block_hash(*b)).collect();
    tx.execute(
        "INSERT INTO estate_addresses (organisation_id, design_id, design_version, addresses) \
         VALUES ($1, $2, $3, $4)",
        &[&organisation, &design, &version, &hashes],
    )
    .await
    .map_err(db)?;
    tx.execute(
        "INSERT INTO estate_built (organisation_id, design_id, design_version) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (organisation_id, design_id) DO UPDATE SET design_version = $3",
        &[&organisation, &design, &version],
    )
    .await
    .map_err(db)?;
    Ok(true)
}

/// The Fathom number of each of `elements` in `design`, giving the next numbers in the
/// organisation to any that has none yet (sign-off r74). A number is given once and kept: it
/// outlives the index rows, which are replaced whole, and goes only with its design. In the
/// caller's tenant transaction; the advisory lock keeps two rebuilds in one organisation from
/// reading the same highest number, and the unique key would refuse it if they did.
pub async fn give_numbers(
    tx: &Transaction<'_>,
    organisation: &str,
    design: &str,
    elements: &[&str],
) -> Result<BTreeMap<String, i64>, String> {
    let db = |e: tokio_postgres::Error| e.to_string();
    let mut out = numbers_in(tx, organisation, design).await?;
    let missing: Vec<&str> = elements
        .iter()
        .copied()
        .filter(|e| !out.contains_key(*e))
        .collect();
    if missing.is_empty() {
        return Ok(out);
    }
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended('fathom work numbers|' || $1, 0))",
        &[&organisation],
    )
    .await
    .map_err(db)?;
    let top: i64 = tx
        .query_one(
            "SELECT coalesce(max(number), 0) FROM work_numbers WHERE organisation_id = $1",
            &[&organisation],
        )
        .await
        .map_err(db)?
        .get(0);
    let mut sorted = missing;
    sorted.sort();
    for (i, element) in sorted.into_iter().enumerate() {
        let number = top + 1 + i as i64;
        tx.execute(
            "INSERT INTO work_numbers (organisation_id, design_id, element_id, number) \
             VALUES ($1, $2, $3, $4)",
            &[&organisation, &design, &element, &number],
        )
        .await
        .map_err(db)?;
        out.insert(element.to_string(), number);
    }
    Ok(out)
}

/// Every Fathom number given in `design`, by element.
pub async fn numbers_in(
    tx: &Transaction<'_>,
    organisation: &str,
    design: &str,
) -> Result<BTreeMap<String, i64>, String> {
    let rows = tx
        .query(
            "SELECT element_id, number FROM work_numbers \
             WHERE organisation_id = $1 AND design_id = $2",
            &[&organisation, &design],
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
}

/// Open work (or finished work, with `done`) in `designs`, at most `limit`, newest numbers
/// first: the Work tab (sign-off r74).
pub async fn work(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    designs: &[String],
    done: bool,
    limit: i64,
) -> Result<Vec<Hit>, String> {
    if designs.is_empty() {
        return Ok(Vec::new());
    }
    let term = keys.term_hash(if done { WORK_DONE } else { WORK_OPEN });
    let rows = tx
        .query(
            "SELECT t.design_id, t.element_id FROM estate_terms t \
             LEFT JOIN work_numbers n ON n.organisation_id = t.organisation_id \
                  AND n.design_id = t.design_id AND n.element_id = t.element_id \
             WHERE t.organisation_id = $1 AND t.term = $2 AND t.design_id = ANY($3) \
             ORDER BY n.number DESC NULLS LAST, t.design_id, t.element_id \
             LIMIT $4",
            &[&organisation, &term, &designs, &limit.clamp(1, 1000)],
        )
        .await
        .map_err(|e| e.to_string())?;
    let pairs: Vec<(String, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    open_rows(tx, keys, organisation, &pairs).await
}

/// How many dated rows [`dated_items`] reads at a time.
const WARRANTY_BATCH: i64 = 500;

/// One thing with a warranty date, out of its row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dated {
    pub design: String,
    pub element: String,
    pub kind: String,
    pub warranty: Warranty,
}

/// Every dated warranty in `designs`. Rows are found by their shared term and read in keyset
/// pages, so no size of estate is cut short.
pub async fn dated_items(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    designs: &[String],
) -> Result<Vec<Dated>, String> {
    let term = keys.term_hash(WARRANTY_DATED);
    let mut out = Vec::new();
    let mut after = (String::new(), String::new());
    loop {
        let rows = tx
            .query(
                "SELECT design_id, element_id FROM estate_terms \
                 WHERE organisation_id = $1 AND term = $2 AND design_id = ANY($3) \
                   AND (design_id, element_id) > ($4, $5) \
                 ORDER BY design_id, element_id LIMIT $6",
                &[
                    &organisation,
                    &term,
                    &designs,
                    &after.0,
                    &after.1,
                    &WARRANTY_BATCH,
                ],
            )
            .await
            .map_err(|e| e.to_string())?;
        let pairs: Vec<(String, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
        let Some(last) = pairs.last() else {
            return Ok(out);
        };
        after = last.clone();
        for hit in open_rows(tx, keys, organisation, &pairs).await? {
            out.extend(dated_of(&hit));
        }
    }
}

/// The dated warranties of one opened row.
fn dated_of(hit: &Hit) -> Vec<Dated> {
    let Json::Obj(row) = &hit.row else {
        return Vec::new();
    };
    let get = |m: &BTreeMap<String, Json>, k: &str| match m.get(k) {
        Some(Json::Str(v)) => v.clone(),
        _ => String::new(),
    };
    let Some(Json::Arr(list)) = row.get("warranty") else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|w| match w {
            Json::Obj(w) => Some(Dated {
                design: hit.design.clone(),
                element: get(row, "element"),
                kind: get(row, "kind"),
                warranty: Warranty {
                    open: get(w, "open"),
                    name: get(w, "name"),
                    model: get(w, "model"),
                    place: get(w, "place"),
                    end: get(w, "end"),
                },
            }),
            _ => None,
        })
        .collect()
}

/// One element's row, opened, or `None` when the index holds no such row (or it no longer opens).
/// An order's `makes: plan` job asks whether its plan is recorded (ADR-0084 piece 4).
pub async fn one_row(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    design: &str,
    element: &str,
) -> Result<Option<Json>, String> {
    let pairs = [(design.to_string(), element.to_string())];
    Ok(open_rows(tx, keys, organisation, &pairs)
        .await?
        .into_iter()
        .next()
        .map(|h| h.row))
}

/// One result, opened.
#[derive(Clone, Debug)]
pub struct Hit {
    pub design: String,
    pub row: Json,
}

pub(crate) async fn open_rows(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    pairs: &[(String, String)],
) -> Result<Vec<Hit>, String> {
    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    let designs: Vec<&str> = pairs.iter().map(|(d, _)| d.as_str()).collect();
    let elements: Vec<&str> = pairs.iter().map(|(_, e)| e.as_str()).collect();
    let rows = tx
        .query(
            "SELECT r.design_id, r.element_id, r.kind, r.sealed, r.nonce \
             FROM unnest($2::text[], $3::text[]) WITH ORDINALITY AS p(d, e, i) \
             JOIN estate_rows r ON r.organisation_id = $1 AND r.design_id = p.d \
                               AND r.element_id = p.e \
             ORDER BY p.i",
            &[&organisation, &designs, &elements],
        )
        .await
        .map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let design: String = row.get(0);
        let element: String = row.get(1);
        let kind: String = row.get(2);
        let sealed: Vec<u8> = row.get(3);
        let nonce: Vec<u8> = row.get(4);
        let Ok(nonce) = <[u8; NONCE_LEN]>::try_from(nonce.as_slice()) else {
            continue;
        };
        let aad = row_aad(organisation, &design, &element, &kind);
        // A row that does not open was written under a key this server no longer
        // derives; it is skipped and rebuilt on the design's next save.
        let Ok(plain) = crypto::open(&keys.seal, &nonce, &sealed, &aad) else {
            continue;
        };
        let Ok(json) = Json::parse_canonical(&plain) else {
            continue;
        };
        out.push(Hit { design, row: json });
    }
    Ok(out)
}

/// How many of a term's entries [`search`] counts when choosing which word to start from. Enough to
/// tell a rare word from a common one; counting further would cost what the choice saves.
const RARITY_CAP: i64 = 10_000;

/// Things matching every word of `query`, in the `designs` given, at most
/// `limit`, ordered by design and then element.
///
/// Measured at 1,000,000 devices (ADR-0089 §8.4, `docs/SCALE.md`): the rarest word drives and
/// stops at `limit`, each other word is one probe of the primary key, and `kind` is read from
/// `estate_rows`, where it is in the clear. Grouping every entry of every word, as this did
/// before, cost up to 15 s when a serial was asked for with the device filter, because every
/// device carries the `kind:device` term.
pub async fn search(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    designs: &[String],
    query: &str,
    kind: Option<&str>,
    limit: i64,
) -> Result<Vec<Hit>, String> {
    let limit = limit.clamp(1, 500);
    let terms = query_terms(query);
    if designs.is_empty() || (terms.is_empty() && kind.is_none()) {
        return Ok(Vec::new());
    }
    if terms.is_empty() {
        // A kind alone: the first page of that kind, in the same order.
        return page(tx, keys, organisation, designs, kind, None, limit).await;
    }
    let mut hashes: Vec<Vec<u8>> = terms.iter().map(|t| keys.term_hash(t)).collect();
    if hashes.len() > 1 {
        let mut counted = Vec::with_capacity(hashes.len());
        for hash in hashes.drain(..) {
            let n: i64 = tx
                .query_one(
                    "SELECT count(*) FROM (SELECT 1 FROM estate_terms \
                     WHERE organisation_id = $1 AND term = $2 LIMIT $3) AS s",
                    &[&organisation, &hash, &RARITY_CAP],
                )
                .await
                .map_err(|e| e.to_string())?
                .get(0);
            if n == 0 {
                return Ok(Vec::new());
            }
            counted.push((n, hash));
        }
        counted.sort_by_key(|(n, _)| *n);
        hashes = counted.into_iter().map(|(_, h)| h).collect();
    }
    let driver = hashes.remove(0);
    let rows = tx
        .query(
            "SELECT t.design_id, t.element_id FROM estate_terms t \
             WHERE t.organisation_id = $1 AND t.term = $2 AND t.design_id = ANY($3) \
               AND ($4::text IS NULL OR EXISTS ( \
                   SELECT 1 FROM estate_rows r WHERE r.organisation_id = t.organisation_id \
                      AND r.design_id = t.design_id AND r.element_id = t.element_id \
                      AND r.kind = $4)) \
               AND NOT EXISTS ( \
                   SELECT 1 FROM unnest($5::bytea[]) AS o(term) WHERE NOT EXISTS ( \
                       SELECT 1 FROM estate_terms u WHERE u.organisation_id = t.organisation_id \
                          AND u.term = o.term AND u.design_id = t.design_id \
                          AND u.element_id = t.element_id)) \
             ORDER BY t.design_id, t.element_id \
             LIMIT $6",
            &[&organisation, &driver, &designs, &kind, &hashes, &limit],
        )
        .await
        .map_err(|e| e.to_string())?;
    let pairs: Vec<(String, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    open_rows(tx, keys, organisation, &pairs).await
}

/// One page of the Everywhere view: every indexed thing in `designs`, of
/// `kind` when given, after `after` (a design id and element id), in order.
pub async fn page(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    designs: &[String],
    kind: Option<&str>,
    after: Option<(&str, &str)>,
    limit: i64,
) -> Result<Vec<Hit>, String> {
    if designs.is_empty() {
        return Ok(Vec::new());
    }
    let (after_design, after_element) = after.unwrap_or(("", ""));
    let rows = tx
        .query(
            "SELECT design_id, element_id FROM estate_rows \
             WHERE organisation_id = $1 AND design_id = ANY($2) \
               AND ($3::text IS NULL OR kind = $3) \
               AND (design_id, element_id) > ($4, $5) \
             ORDER BY design_id, element_id \
             LIMIT $6",
            &[
                &organisation,
                &designs,
                &kind,
                &after_design,
                &after_element,
                &limit.clamp(1, 500),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
    let pairs: Vec<(String, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    open_rows(tx, keys, organisation, &pairs).await
}

/// The most connection points one answer carries (ADR-0095 decision 11). The overview and its
/// list read every one the caller may see; past this the answer says it stopped.
pub const CONNECTIONS_MAX: i64 = 5_000;

/// Every connection point in `designs`, opened, at most [`CONNECTIONS_MAX`] (ADR-0095 decision
/// 11), in design and port order. `kind` is in the clear, so this reads only connection rows.
pub async fn connections(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    designs: &[String],
) -> Result<Vec<Hit>, String> {
    if designs.is_empty() {
        return Ok(Vec::new());
    }
    let rows = tx
        .query(
            "SELECT design_id, element_id FROM estate_rows \
             WHERE organisation_id = $1 AND design_id = ANY($2) AND kind = 'connection' \
             ORDER BY design_id, element_id \
             LIMIT $3",
            &[&organisation, &designs, &CONNECTIONS_MAX],
        )
        .await
        .map_err(|e| e.to_string())?;
    let pairs: Vec<(String, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    open_rows(tx, keys, organisation, &pairs).await
}

/// Every drawn address in the organisation's designs, as the index holds them (a device's
/// management and interface addresses, without their prefix lengths): what the IP plan
/// store's next free skips (ADR-0083 decision 4). Server-side only; nothing here is answered
/// to a person, so it reads every design, not just the ones the caller may open.
pub async fn all_addresses(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
) -> Result<Vec<String>, String> {
    let rows = tx
        .query(
            "SELECT design_id, element_id FROM estate_rows \
             WHERE organisation_id = $1 AND kind = 'device'",
            &[&organisation],
        )
        .await
        .map_err(|e| e.to_string())?;
    let pairs: Vec<(String, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    let mut out = Vec::new();
    for hit in open_rows(tx, keys, organisation, &pairs).await? {
        if let Json::Obj(m) = hit.row {
            if let Some(Json::Arr(addresses)) = m.get("addresses") {
                out.extend(addresses.iter().filter_map(|a| match a {
                    Json::Str(s) => Some(s.clone()),
                    _ => None,
                }));
            }
        }
    }
    Ok(out)
}

/// A device drawn in a design, with the addresses it holds.
pub struct Drawn {
    pub design: String,
    pub name: String,
    pub addresses: Vec<String>,
}

/// Every device in the organisation's designs that holds an address, opened once: what a release
/// idea checks so its card can say which devices still use the address. Server-side; the caller
/// keeps only the designs the person may read before anything is answered.
pub async fn drawn_devices(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
) -> Result<Vec<Drawn>, String> {
    let rows = tx
        .query(
            "SELECT design_id, element_id FROM estate_rows \
             WHERE organisation_id = $1 AND kind = 'device'",
            &[&organisation],
        )
        .await
        .map_err(|e| e.to_string())?;
    let pairs: Vec<(String, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    let mut out = Vec::new();
    for hit in open_rows(tx, keys, organisation, &pairs).await? {
        if let Json::Obj(m) = hit.row {
            let addresses: Vec<String> = match m.get("addresses") {
                Some(Json::Arr(items)) => items
                    .iter()
                    .filter_map(|a| match a {
                        Json::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            if addresses.is_empty() {
                continue;
            }
            let name = match m.get("name") {
                Some(Json::Str(n)) => n.clone(),
                _ => String::new(),
            };
            out.push(Drawn {
                design: hit.design,
                name,
                addresses,
            });
        }
    }
    Ok(out)
}

/// The device rows holding the far ports `ends` (design, port) name, opened: what a link
/// between sites reads to find its far port and whether that port links back (ADR-0079
/// decision 5). Found through [`port_terms`], so one request opens at most the devices it
/// asks about. A design indexed before port terms is read whole, as before, until its next
/// rebuild.
pub async fn devices_holding(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    ends: &[(String, String)],
) -> Result<Vec<Hit>, String> {
    if ends.is_empty() {
        return Ok(Vec::new());
    }
    let mut designs: Vec<String> = ends.iter().map(|(d, _)| d.clone()).collect();
    designs.sort();
    designs.dedup();
    let mut hashes: Vec<Vec<u8>> = ends
        .iter()
        .map(|(_, port)| keys.term_hash(&format!("port:{port}")))
        .collect();
    let marker = keys.term_hash(PORTS_INDEXED);
    hashes.push(marker.clone());
    let rows = tx
        .query(
            "SELECT DISTINCT design_id, element_id, term = $4 FROM estate_terms \
             WHERE organisation_id = $1 AND term = ANY($2) AND design_id = ANY($3) \
             ORDER BY design_id, element_id",
            &[&organisation, &hashes, &designs, &marker],
        )
        .await
        .map_err(|e| e.to_string())?;
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut indexed: BTreeSet<String> = BTreeSet::new();
    for row in &rows {
        let (design, element, is_marker): (String, String, bool) =
            (row.get(0), row.get(1), row.get(2));
        if is_marker {
            indexed.insert(design);
        } else {
            pairs.push((design, element));
        }
    }
    pairs.sort();
    pairs.dedup();
    let older: Vec<String> = designs
        .into_iter()
        .filter(|d| !indexed.contains(d))
        .collect();
    let mut out = open_rows(tx, keys, organisation, &pairs).await?;
    out.extend(devices_in(tx, keys, organisation, &older).await?);
    Ok(out)
}

/// Every device row in `designs`, opened: a design's whole list, for one indexed before
/// [`port_terms`].
async fn devices_in(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    designs: &[String],
) -> Result<Vec<Hit>, String> {
    if designs.is_empty() {
        return Ok(Vec::new());
    }
    let rows = tx
        .query(
            "SELECT design_id, element_id FROM estate_rows \
             WHERE organisation_id = $1 AND design_id = ANY($2) AND kind = 'device' \
             ORDER BY design_id, element_id",
            &[&organisation, &designs],
        )
        .await
        .map_err(|e| e.to_string())?;
    let pairs: Vec<(String, String)> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    open_rows(tx, keys, organisation, &pairs).await
}

/// The designs whose index holds `address` on anything drawn in them ([`addresses_of`]), a range
/// it falls in included. Always the same number of hashes looked for.
pub async fn drawing(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    address: IpAddr,
) -> Result<BTreeSet<String>, String> {
    let blocks: Vec<Vec<u8>> = blocks_holding(address)
        .map(|b| keys.block_hash(b))
        .collect();
    let rows = tx
        .query(
            "SELECT design_id FROM estate_addresses \
             WHERE organisation_id = $1 AND addresses && $2::bytea[]",
            &[&organisation, &blocks],
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

/// The version each of `designs` was last indexed at. A design indexed before its tags were
/// (migration 0160) has no `estate_tags` row and counts as never indexed, so every caller sees
/// it as behind: the catch-up rebuilds it, and a tag rename or delete still reaches it. So does
/// one indexed before its addresses were (`estate_addresses`, migration 0308).
pub async fn built_versions(
    tx: &Transaction<'_>,
    organisation: &str,
    designs: &[String],
) -> Result<HashMap<String, i64>, String> {
    let rows = tx
        .query(
            "SELECT b.design_id, LEAST(b.design_version, COALESCE(t.design_version, 0), \
                                         COALESCE(a.design_version, 0)) \
             FROM estate_built b \
             LEFT JOIN estate_addresses a \
               ON a.organisation_id = b.organisation_id AND a.design_id = b.design_id \
             LEFT JOIN estate_tags t \
               ON t.organisation_id = b.organisation_id AND t.design_id = b.design_id \
             WHERE b.organisation_id = $1 AND b.design_id = ANY($2)",
            &[&organisation, &designs],
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
}

/// Each of `designs`' tags as its last rebuild counted them, by design (sign-off d86). A design
/// never indexed, or whose row does not open, is left out.
pub async fn design_tags(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    designs: &[String],
) -> Result<BTreeMap<String, Vec<TagUse>>, String> {
    let rows = tx
        .query(
            "SELECT design_id, sealed, nonce FROM estate_tags \
             WHERE organisation_id = $1 AND design_id = ANY($2)",
            &[&organisation, &designs],
        )
        .await
        .map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    for row in rows {
        let design: String = row.get(0);
        let sealed: Vec<u8> = row.get(1);
        let nonce: Vec<u8> = row.get(2);
        let Ok(nonce) = <[u8; NONCE_LEN]>::try_from(nonce.as_slice()) else {
            continue;
        };
        let Ok(plain) = crypto::open(
            &keys.seal,
            &nonce,
            &sealed,
            &tags_aad(organisation, &design),
        ) else {
            continue;
        };
        let Some(uses) = Json::parse_canonical(&plain)
            .ok()
            .as_ref()
            .and_then(DesignTags::uses_from_json)
        else {
            continue;
        };
        out.insert(design, uses);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// When to rebuild
// ---------------------------------------------------------------------------

/// How long a design must be quiet before its rows are rebuilt, so a burst of
/// live changes costs one rebuild.
pub const QUIET: Duration = Duration::from_secs(5);

/// Which designs are waiting to be rebuilt. A design asked for again while it
/// waits is not queued twice; the rebuild reads the design as it is when it
/// runs, so it always catches up to the newest version.
#[derive(Clone, Default)]
pub struct Scheduler {
    waiting: Arc<Mutex<BTreeSet<String>>>,
}

impl Scheduler {
    /// Mark `design` as waiting. `true` when the caller should start the
    /// rebuild (it was not already waiting).
    pub fn claim(&self, design: &str) -> bool {
        self.waiting
            .lock()
            .map(|mut w| w.insert(design.to_string()))
            .unwrap_or(false)
    }

    /// The rebuild is about to read the design: anything later queues again.
    pub fn release(&self, design: &str) {
        if let Ok(mut w) = self.waiting.lock() {
            w.remove(design);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Every field in the schema that holds an IP address is indexed, on every kind of thing and
    /// link** (the check on finding 3 of the audit of 2026-12-21 got past an index of devices'
    /// own addresses through a guest's NIC). Read off the schema, so a kind added later fails
    /// here if it is not covered. Each field gets a graph of its own, written as a design is.
    #[test]
    fn every_ip_field_in_the_schema_is_indexed_for_its_address() {
        use fathom_graph::{
            Actor, BatchId, Confidence, Graph, Origin, ProvenanceId, ProvenanceRecord, Timestamp,
            UserId,
        };
        use fathom_id::Ulid;
        fn get<'a>(v: &'a Json, key: &str) -> &'a Json {
            match v {
                Json::Obj(m) => m.get(key).unwrap_or(&Json::Null),
                _ => &Json::Null,
            }
        }
        fn list(v: &Json) -> &[Json] {
            match v {
                Json::Arr(items) => items,
                _ => &[],
            }
        }
        fn text(v: &Json) -> &str {
            match v {
                Json::Str(s) => s,
                other => panic!("not a string: {other:?}"),
            }
        }
        let schema =
            crate::foreign_json::parse(include_bytes!("../../../schema/generated/schema.json"))
                .unwrap();
        let sample = |ty: &str| -> Option<Json> {
            let s = |v: &str| Json::Str(v.to_string());
            let address = || Json::Obj(BTreeMap::from([("address".to_string(), s("10.20.0.50"))]));
            Some(match ty {
                "IpAddr" | "Ip4Addr" => s("10.20.0.50"),
                "InterfaceAddress" => s("10.20.0.50/24"),
                "IpPrefix" => s("10.20.0.50/32"),
                "IpRange" => s("10.20.0.40-10.20.0.60"),
                "PeerSpec" | "SyslogHost" | "NextHop" => address(),
                "QualifiedNextHop" => Json::Obj(BTreeMap::from([
                    ("metric".to_string(), Json::Int(1)),
                    ("next_hop".to_string(), address()),
                    ("preference".to_string(), Json::Int(1)),
                ])),
                // A note or a name that is only a range draws nothing.
                "Text" => s("0.0.0.0-255.255.255.255"),
                "IpProtocol" => return None,
                other if other.contains("Ip") || other.contains("NextHop") => {
                    panic!("say what a {other} looks like, so this test covers it")
                }
                _ => return None,
            })
        };
        let prov = || ProvenanceRecord {
            id: ProvenanceId(Ulid(2)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(Ulid(3))),
            confidence: Confidence::Asserted,
            supersedes: None,
        };
        let mut covered = Vec::new();
        let mut words = 0;
        for part in ["kinds", "edges"] {
            for thing in list(get(&schema, part)) {
                for field in list(get(thing, "fields")) {
                    let ty = text(get(field, "type"));
                    let Some(value) = sample(ty) else {
                        continue;
                    };
                    let mut g = Graph::new();
                    g.begin_batch(BatchId(Ulid(1)), "one address").unwrap();
                    let node = |g: &mut Graph, kind: &str, id: u128| {
                        g.insert_node(NodeKind::from_name(kind).unwrap(), Ulid(id), prov())
                            .unwrap()
                    };
                    let (name, element) = if part == "kinds" {
                        let kind = text(get(thing, "kind"));
                        let id = node(&mut g, kind, 10);
                        (kind, id.into())
                    } else {
                        let from = node(&mut g, text(&list(get(thing, "from"))[0]), 10);
                        let to = node(&mut g, text(&list(get(thing, "to"))[0]), 11);
                        let edge = text(get(thing, "edge"));
                        let kind = EdgeKind::from_name(edge).unwrap();
                        let id = g.insert_edge(kind, Ulid(12), from, to, prov()).unwrap();
                        (edge, id.into())
                    };
                    let named = format!("{name}.{}", text(get(field, "name")));
                    let key = list(get(&schema, "field_keys"))
                        .iter()
                        .find(|k| text(get(k, "name")) == named)
                        .and_then(|k| match get(k, "key") {
                            Json::Int(n) => Some(*n),
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("{named} has no key"));
                    let key = fathom_ir::bag::FieldKey(key as _);
                    let many = text(get(field, "card")).ends_with('n');
                    let value = if many { Json::Arr(vec![value]) } else { value };
                    let boxed = fathom_ir::generated::accessors::slot_from_canon(key, &value)
                        .unwrap_or_else(|e| panic!("{named}: {e:?}"));
                    g.set_field_boxed(element, key, boxed, prov()).unwrap();
                    g.end_batch().unwrap();
                    let found = addresses_of(&g.to_snapshot().unwrap());
                    if ty == "Text" {
                        assert!(found.is_empty(), "{named} is words: {found:?}");
                        words += 1;
                        continue;
                    }
                    assert!(
                        found.contains("10.20.0.50".parse().unwrap()),
                        "{named}: {found:?}"
                    );
                    covered.push(named);
                }
            }
        }
        assert!(words > 50, "the words were tried: {words}");
        for wanted in [
            "Device.management_address",
            "Address.value",
            "GuestNic.address",
            "OverlayMember.address",
            "LbPoolMember.address",
            "VirtualServer.destination",
            "AttachedTo.address",
            "StaticRoute.next_hop",
        ] {
            assert!(covered.iter().any(|c| c == wanted), "{wanted}: {covered:?}");
        }
    }

    #[test]
    fn an_address_is_found_however_it_is_written_and_anywhere_in_a_range() {
        let drawn = |v: &str| {
            let mut out = DrawnAddresses::default();
            match v.split_once('-') {
                Some((lo, hi)) => out.insert_range(lo.parse().unwrap(), hi.parse().unwrap()),
                None => out.insert(v.parse().unwrap()),
            }
            out
        };
        let holds = |v: &str, ip: &str| drawn(v).contains(ip.parse().unwrap());
        assert!(holds("::ffff:10.20.0.9", "10.20.0.9"));
        assert!(holds("10.20.0.9", "::ffff:10.20.0.9"));
        assert!(holds("2001:db8:0::9", "2001:db8::9"));
        for (range, within, outside) in [
            ("10.20.0.8-10.20.0.10", "10.20.0.9", "10.20.0.11"),
            ("10.20.0.3-10.20.7.254", "10.20.3.9", "10.20.7.255"),
            ("10.20.0.3-10.20.7.254", "10.20.0.3", "10.20.0.2"),
            ("10.20.0.0-10.20.7.255", "10.20.7.255", "10.20.8.0"),
            ("0.0.0.0-255.255.255.255", "10.0.0.1", "2001:db8::1"),
            (
                "2001:db8::1-2001:db8:0:ff::",
                "2001:db8:0:9::7",
                "2001:db8:0:ff::1",
            ),
            (
                "::-ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
                "2001:db8::1",
                "",
            ),
        ] {
            assert!(holds(range, within), "{within} in {range}");
            assert!(outside.is_empty() || !holds(range, outside), "{outside}");
        }
        // Ends the wrong way round, or of two families, are two addresses.
        assert!(holds("10.20.0.9-10.20.0.1", "10.20.0.9"));
        assert!(!holds("10.20.0.9-10.20.0.1", "10.20.0.5"));
        assert!(!holds("10.20.0.9-2001:db8::1", "10.20.0.10"));
    }

    #[test]
    fn a_range_is_exactly_the_blocks_that_make_it_up() {
        // Every range in a small space, checked one address at a time.
        let ip = |n: u32| IpAddr::V4((0x0A14_0000 + n).into());
        for lo in 0..40 {
            for hi in lo..40 {
                let mut out = DrawnAddresses::default();
                out.insert_range(ip(lo), ip(hi));
                for n in 0..42 {
                    assert_eq!(
                        out.contains(ip(n)),
                        (lo..=hi).contains(&n),
                        "{lo}-{hi}: {n}"
                    );
                }
            }
        }
    }

    /// A called-off plan is finished work on the Work tab, as a recorded one is.
    #[test]
    fn a_plan_is_open_until_recorded_or_called_off() {
        assert!(plan_is_open("planned"));
        assert!(plan_is_open("doing"));
        assert!(!plan_is_open("recorded"));
        assert!(!plan_is_open("called_off"));
    }

    #[test]
    fn a_typed_search_never_reaches_the_warranty_term() {
        for q in [
            WARRANTY_DATED,
            "\"warranty dated\"",
            "Warranty Dated",
            "tag:warranty dated",
            "tag: warranty dated",
            "warranty,dated",
            "warranty/dated",
            "warranty\tdated",
            "warranty\u{a0}dated",
        ] {
            let terms = query_terms(q);
            assert!(
                !terms.iter().any(|t| t == WARRANTY_DATED),
                "{q:?}: {terms:?}"
            );
        }
        // Nor does a row's own words make it.
        let mut r = row();
        r.name = WARRANTY_DATED.into();
        assert!(!terms_of(&r).contains(WARRANTY_DATED));
    }

    fn row() -> Row {
        Row {
            element: "e1".into(),
            kind: "device",
            open: "e1".into(),
            name: "core-sw-01".into(),
            model: "EX4300-48T".into(),
            serial: "PE3714AF0123".into(),
            device: String::new(),
            place: "A-01 U12".into(),
            addresses: vec!["10.20.0.1".into()],
            ports: Vec::new(),
            warranty: Vec::new(),
            work: None,
            point: None,
            wifi: None,
            touch: None,
        }
    }

    /// A connection point is found by its circuit, its carrier and what the near design calls
    /// the far end (ADR-0095 decision 11: searchable by circuit, customer or port).
    #[test]
    fn a_connection_point_is_found_by_circuit_carrier_and_far_name() {
        let mut r = row();
        r.kind = "connection";
        r.name = "PON 1/4".into();
        r.point = Some(Point {
            meets: "customer_handoff".into(),
            circuit: "CUST-0193".into(),
            carrier: "FibreCo".into(),
            their: "Acme Bakery".into(),
            far: None,
        });
        let t = terms_of(&r);
        for found in [
            "cust-0193",
            "cus",
            "fibreco",
            "acme",
            "bakery",
            "kind:connection",
        ] {
            assert!(t.contains(found), "{found} missing from {t:?}");
        }
    }

    #[test]
    fn a_device_with_ports_is_found_by_each_port_and_says_it_was_indexed_so() {
        let mut r = row();
        let none: Vec<String> = port_terms(&r).collect();
        assert!(none.is_empty(), "no ports, no port terms: {none:?}");
        r.ports = vec![Port {
            id: "physical-port:p1".into(),
            name: "xe-0/0/1".into(),
            far: None,
        }];
        let terms: Vec<String> = port_terms(&r).collect();
        assert_eq!(terms, ["port:physical-port:p1", PORTS_INDEXED]);
        assert!(
            terms.iter().all(|t| !terms_of(&r).contains(t)),
            "port terms stay out of the search words"
        );
    }

    #[test]
    fn a_row_is_found_by_whole_words_and_prefixes_of_three_or_more() {
        let t = terms_of(&row());
        for found in [
            "core-sw-01",
            "cor",
            "core",
            "core-sw",
            "ex4300-48t",
            "ex4",
            "pe3714af0123",
            "10.20.0.1",
            "10.",
            "kind:device",
        ] {
            assert!(t.contains(found), "{found} missing from {t:?}");
        }
        for not in ["co", "sw-01", "48t", "a-01"] {
            assert!(!t.contains(not), "{not} should not be a term");
        }
    }

    #[test]
    fn a_query_is_lowercased_split_and_cut_to_the_longest_prefix() {
        assert_eq!(
            query_terms("  Core-SW  10.20.0.1 core-sw "),
            vec!["10.20.0.1", "core-sw"]
        );
        let long = "x".repeat(40);
        assert_eq!(query_terms(&long), vec!["x".repeat(MAX_PREFIX)]);
    }

    #[test]
    fn a_tag_query_asks_for_the_whole_tag_by_its_key() {
        assert_eq!(query_terms("tag:PCI"), vec!["tag:pci"]);
        assert_eq!(
            query_terms("  TAG:Card   Payments "),
            vec!["tag:card payments"]
        );
        assert_eq!(
            query_terms("tag:"),
            vec!["tag:"],
            "no name: an ordinary word"
        );
        assert_eq!(tag_term("Card  payments"), "tag:card payments");
    }

    #[test]
    fn a_devices_tags_reach_its_row_and_a_ports_never_reach_an_optic() {
        let mut tags = DesignTags::default();
        tags.by_element.insert("e1".into(), vec!["pci".into()]);
        let device = row();
        assert_eq!(tags.on(&device), ["pci".to_string()]);
        let mut optic = row();
        optic.kind = "optic";
        assert!(tags.on(&optic).is_empty());
        let json = DesignTags {
            uses: vec![TagUse {
                name: "pci".into(),
                things: 3,
            }],
            by_element: BTreeMap::new(),
        }
        .to_json();
        assert_eq!(
            DesignTags::uses_from_json(&json),
            Some(vec![TagUse {
                name: "pci".into(),
                things: 3
            }])
        );
    }

    #[test]
    fn the_keys_differ_by_organisation_and_from_each_other() {
        let tenant = DataKey {
            key: Key32::from_bytes([7; 32]),
            epoch: 1,
            id: Key32::from_bytes([7; 32]).id(),
        };
        let a = IndexKeys::derive(&tenant, "org-a");
        let b = IndexKeys::derive(&tenant, "org-b");
        assert_ne!(a.term_hash("core"), b.term_hash("core"));
        assert_ne!(a.seal.expose(), a.term.expose());
    }

    #[test]
    fn the_scheduler_queues_a_design_once_until_released() {
        let s = Scheduler::default();
        assert!(s.claim("d1"));
        assert!(!s.claim("d1"));
        s.release("d1");
        assert!(s.claim("d1"));
    }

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

    #[test]
    fn a_design_gives_its_device_card_power_supply_and_optic() {
        use fathom_graph::{BatchId, Graph};
        use fathom_id::Ulid;
        use fathom_ir::{scalar, value};
        let mut g = Graph::new();
        g.begin_batch(BatchId(Ulid(1)), "estate fixture").unwrap();
        let p = prov(1);
        let device = g
            .insert_node(NodeKind::Device, Ulid(10), p.clone())
            .unwrap();
        g.set_field(
            device.into(),
            DeviceField::Hostname.key(),
            scalar::Identifier("core-sw-01".into()),
            p.clone(),
        )
        .unwrap();
        let chassis = g
            .insert_node(NodeKind::Chassis, Ulid(11), p.clone())
            .unwrap();
        g.set_field(
            chassis.into(),
            ChassisField::Model.key(),
            scalar::Identifier("EX4300-48T".into()),
            p.clone(),
        )
        .unwrap();
        g.set_field(
            chassis.into(),
            ChassisField::Serial.key(),
            scalar::Identifier("PE3714AF0123".into()),
            p.clone(),
        )
        .unwrap();
        g.insert_edge(EdgeKind::HasChassis, Ulid(12), device, chassis, p.clone())
            .unwrap();
        let card = g.insert_node(NodeKind::Card, Ulid(13), p.clone()).unwrap();
        g.set_field(
            card.into(),
            CardField::Model.key(),
            scalar::Identifier("EX-UM-4X4SFP".into()),
            p.clone(),
        )
        .unwrap();
        g.insert_edge(EdgeKind::HasCard, Ulid(14), chassis, card, p.clone())
            .unwrap();
        let psu = g
            .insert_node(NodeKind::PowerSupply, Ulid(15), p.clone())
            .unwrap();
        g.set_field(
            psu.into(),
            PowerSupplyField::Slot.key(),
            scalar::Text("PSU 0".into()),
            p.clone(),
        )
        .unwrap();
        g.insert_edge(EdgeKind::FittedIn, Ulid(16), chassis, psu, p.clone())
            .unwrap();
        let port = g
            .insert_node(NodeKind::PhysicalPort, Ulid(17), p.clone())
            .unwrap();
        g.set_field(
            port.into(),
            PhysicalPortField::Label.key(),
            scalar::Text("xe-0/2/0".into()),
            p.clone(),
        )
        .unwrap();
        g.set_field(
            port.into(),
            PhysicalPortField::Transceiver.key(),
            value::Transceiver {
                r#type: Some(scalar::Text("10GBASE-LR".into())),
                vendor: Some(scalar::Text("Juniper".into())),
                part: Some(scalar::Identifier("EX-SFP-10GE-LR".into())),
                serial: Some(scalar::Identifier("ABC123".into())),
                wavelength_nm: None,
            },
            p.clone(),
        )
        .unwrap();
        g.insert_edge(EdgeKind::HasPort, Ulid(18), chassis, port, p.clone())
            .unwrap();
        // A link to another site: the port's cable ends on an ExternalPeer naming the
        // far design and port.
        let peer = g
            .insert_node(NodeKind::ExternalPeer, Ulid(19), p.clone())
            .unwrap();
        g.set_field(
            peer.into(),
            ExternalPeerField::Label.key(),
            scalar::Text("DC East · core-sw-02".into()),
            p.clone(),
        )
        .unwrap();
        g.set_field(
            peer.into(),
            ExternalPeerField::FarDesign.key(),
            scalar::Identifier("design-east".into()),
            p.clone(),
        )
        .unwrap();
        g.set_field(
            peer.into(),
            ExternalPeerField::FarElement.key(),
            scalar::Identifier("physical-port:far".into()),
            p.clone(),
        )
        .unwrap();
        let cable = g.insert_node(NodeKind::Cable, Ulid(20), p.clone()).unwrap();
        g.insert_edge(EdgeKind::Terminates, Ulid(21), cable, port, p.clone())
            .unwrap();
        g.insert_edge(EdgeKind::Terminates, Ulid(22), cable, peer, p.clone())
            .unwrap();
        g.end_batch().unwrap();

        let rows = rows_of_snapshot(&g.to_snapshot().unwrap(), &[]);
        let kinds: Vec<&str> = rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            vec!["device", "card", "power_supply", "optic", "connection"],
            "{rows:#?}"
        );
        // The link to another site is a connection point even unmarked (ADR-0095 decision 8).
        assert_eq!(rows[4].element, port.to_string());
        assert_eq!(rows[4].device, "core-sw-01");
        assert_eq!(
            rows[4].point,
            Some(Point {
                meets: String::new(),
                circuit: String::new(),
                carrier: String::new(),
                their: "DC East · core-sw-02".into(),
                far: Some(("design-east".into(), "physical-port:far".into())),
            })
        );
        assert_eq!(rows[0].model, "EX4300-48T");
        assert_eq!(rows[0].serial, "PE3714AF0123");
        assert!(rows[1..].iter().all(|r| r.device == "core-sw-01"));
        assert_eq!(rows[3].serial, "ABC123");
        assert!(rows[3].model.contains("EX-SFP-10GE-LR"));
        assert_eq!(
            rows[0].ports,
            vec![Port {
                id: port.to_string(),
                name: "xe-0/2/0".into(),
                far: Some(("design-east".into(), "physical-port:far".into())),
            }]
        );
    }

    /// A marked port on a passive is a connection point with its kind, circuit and carrier, and
    /// names the device and port at its cable's other end. An unmarked port with no far design
    /// gives no connection row.
    #[test]
    fn a_marked_splice_port_is_a_connection_point_naming_its_far_port() {
        use fathom_graph::{BatchId, Graph};
        use fathom_id::Ulid;
        use fathom_ir::generated::ir_types::PhysicalPortConnectionPoint;
        use fathom_ir::scalar;
        let mut g = Graph::new();
        g.begin_batch(BatchId(Ulid(1)), "splice fixture").unwrap();
        let p = prov(1);
        let tray = g
            .insert_node(NodeKind::PassiveNode, Ulid(10), p.clone())
            .unwrap();
        g.set_field(
            tray.into(),
            PassiveNodeField::Label.key(),
            scalar::Text("splice tray 3".into()),
            p.clone(),
        )
        .unwrap();
        let cabinet = g
            .insert_node(NodeKind::PassiveNode, Ulid(11), p.clone())
            .unwrap();
        g.set_field(
            cabinet.into(),
            PassiveNodeField::Label.key(),
            scalar::Text("Street cabinet 14".into()),
            p.clone(),
        )
        .unwrap();
        let fibre = g
            .insert_node(NodeKind::PhysicalPort, Ulid(12), p.clone())
            .unwrap();
        g.set_field(
            fibre.into(),
            PhysicalPortField::Label.key(),
            scalar::Text("fibre 7".into()),
            p.clone(),
        )
        .unwrap();
        g.set_field(
            fibre.into(),
            PhysicalPortField::ConnectionPoint.key(),
            PhysicalPortConnectionPoint::Splice,
            p.clone(),
        )
        .unwrap();
        g.set_field(
            fibre.into(),
            PhysicalPortField::Circuit.key(),
            scalar::Text("SPL-0007".into()),
            p.clone(),
        )
        .unwrap();
        g.insert_edge(EdgeKind::HasPort, Ulid(13), tray, fibre, p.clone())
            .unwrap();
        let far = g
            .insert_node(NodeKind::PhysicalPort, Ulid(14), p.clone())
            .unwrap();
        g.set_field(
            far.into(),
            PhysicalPortField::Label.key(),
            scalar::Text("in 2".into()),
            p.clone(),
        )
        .unwrap();
        g.insert_edge(EdgeKind::HasPort, Ulid(15), cabinet, far, p.clone())
            .unwrap();
        let cable = g.insert_node(NodeKind::Cable, Ulid(16), p.clone()).unwrap();
        g.insert_edge(EdgeKind::Terminates, Ulid(17), cable, fibre, p.clone())
            .unwrap();
        g.insert_edge(EdgeKind::Terminates, Ulid(18), cable, far, p.clone())
            .unwrap();
        g.end_batch().unwrap();

        let rows = rows_of_snapshot(&g.to_snapshot().unwrap(), &[]);
        let points: Vec<&Row> = rows.iter().filter(|r| r.kind == "connection").collect();
        assert_eq!(points.len(), 1, "only the marked port: {rows:#?}");
        let r = points[0];
        assert_eq!(
            (r.name.as_str(), r.device.as_str()),
            ("fibre 7", "splice tray 3")
        );
        let point = r.point.as_ref().unwrap();
        assert_eq!(point.meets, "splice");
        assert_eq!(point.circuit, "SPL-0007");
        assert_eq!(point.their, "Street cabinet 14 · in 2");
        assert_eq!(point.far, None);
    }
}
