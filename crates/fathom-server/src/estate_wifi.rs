//! Wi-Fi networks in the estate index (MOD-10): one row for each `WifiNetwork` in a design, so
//! the IP plan's Wi-Fi tab can list every design's networks without opening each design.
//!
//! The row is sealed and indexed like every other (`crate::estate`): the SSID is the name, the
//! access points that broadcast it are the `device` words, and `kind` is `wifi` in the clear.
//! There is no passphrase to carry (the schema has no such field, ADR-0042), and the network's
//! free-text note is left out on purpose: the tab does not show it, so the index need not hold it.

use std::collections::{BTreeMap, HashMap};

use fathom_ir::bag::FieldKey;

use fathom_canon::Json;
use fathom_graph::snap::Snapshot;
use fathom_ir::generated::ir_types::{DeviceField, EdgeKind, NodeKind, WifiNetworkField};

use crate::estate::{text, Row};

/// What the Wi-Fi tab shows of one network, beyond the row's common columns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wifi {
    /// The VLAN its clients land on, as the schema's canonical text; empty when not stated.
    pub vlan: String,
    /// `ghz24`, `ghz5`, `ghz6`, in the order the design holds them.
    pub bands: Vec<String>,
    /// The mode only (`wpa3_personal`); empty when not stated.
    pub security: String,
    pub hidden: bool,
    /// How many live devices broadcast it.
    pub aps: i64,
}

impl Wifi {
    /// The keys this adds to a row's sealed JSON.
    pub fn put(&self, m: &mut BTreeMap<String, Json>) {
        let s = |v: &str| Json::Str(v.to_string());
        let mut o = BTreeMap::new();
        o.insert("vlan".into(), s(&self.vlan));
        o.insert(
            "bands".into(),
            Json::Arr(self.bands.iter().map(|b| s(b)).collect()),
        );
        o.insert("security".into(), s(&self.security));
        o.insert("hidden".into(), Json::Bool(self.hidden));
        o.insert("aps".into(), Json::Int(self.aps));
        m.insert("wifi".into(), Json::Obj(o));
    }
}

/// A row for every live Wi-Fi network in `snap`.
pub fn rows(snap: &Snapshot) -> Vec<Row> {
    let mut networks: BTreeMap<String, BTreeMap<FieldKey, Option<Json>>> = BTreeMap::new();
    let mut devices: HashMap<String, String> = HashMap::new();
    for node in &snap.nodes {
        if node.absent_since.is_some() {
            continue;
        }
        match node.id.kind {
            NodeKind::WifiNetwork => {
                let fields = node.fields.iter().map(|f| (f.key, f.value.clone()));
                networks.insert(node.id.to_string(), fields.collect());
            }
            NodeKind::Device => {
                let name = node
                    .fields
                    .iter()
                    .find(|f| f.key == DeviceField::Hostname.key())
                    .map(|f| text(&f.value))
                    .unwrap_or_default();
                devices.insert(node.id.to_string(), name);
            }
            _ => {}
        }
    }
    if networks.is_empty() {
        return Vec::new();
    }
    // Network -> the devices that broadcast it, by id.
    let mut broadcasters: HashMap<String, Vec<String>> = HashMap::new();
    for edge in &snap.edges {
        if edge.absent_since.is_some() || edge.id.kind != EdgeKind::Broadcasts {
            continue;
        }
        let (from, to) = (edge.from.to_string(), edge.to.to_string());
        if devices.contains_key(&from) && networks.contains_key(&to) {
            broadcasters.entry(to).or_default().push(from);
        }
    }
    // A device's chassis, so a row opens the way a device's own row does.
    let mut chassis_of: HashMap<String, String> = HashMap::new();
    for edge in &snap.edges {
        if edge.absent_since.is_none() && edge.id.kind == EdgeKind::HasChassis {
            chassis_of
                .entry(edge.from.to_string())
                .or_insert_with(|| edge.to.to_string());
        }
    }

    networks
        .into_iter()
        .map(|(id, fields)| {
            let get = |key: FieldKey| fields.get(&key).unwrap_or(&None);
            let mut aps = broadcasters.remove(&id).unwrap_or_default();
            aps.sort();
            aps.dedup();
            let names: Vec<&str> = aps
                .iter()
                .map(|a| devices[a].as_str())
                .filter(|n| !n.is_empty())
                .collect();
            let bands = match get(WifiNetworkField::Bands.key()) {
                Some(Json::Arr(list)) => list
                    .iter()
                    .filter_map(|b| match b {
                        Json::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let open = aps
                .first()
                .map(|a| chassis_of.get(a).unwrap_or(a).clone())
                .unwrap_or_else(|| id.clone());
            Row {
                element: id.clone(),
                kind: "wifi",
                open,
                name: text(get(WifiNetworkField::Ssid.key())),
                model: String::new(),
                serial: String::new(),
                device: names.join(", "),
                place: String::new(),
                addresses: Vec::new(),
                ports: Vec::new(),
                warranty: Vec::new(),
                work: None,
                touch: None,
                point: None,
                wifi: Some(Wifi {
                    vlan: text(get(WifiNetworkField::VlanId.key())),
                    bands,
                    security: text(get(WifiNetworkField::Security.key())),
                    hidden: matches!(get(WifiNetworkField::Hidden.key()), Some(Json::Bool(true))),
                    aps: aps.len() as i64,
                }),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fathom_graph::{
        Actor, BatchId, Confidence, Graph, Origin, ProvenanceId, ProvenanceRecord, Timestamp,
        UserId,
    };
    use fathom_id::Ulid;
    use fathom_ir::generated::ir_types::{WifiNetworkBands, WifiNetworkSecurity};
    use fathom_ir::scalar;

    fn prov() -> ProvenanceRecord {
        ProvenanceRecord {
            id: ProvenanceId(Ulid(2)),
            origin: Origin::Hand,
            asserted_at: Timestamp(0),
            asserted_by: Actor::User(UserId(Ulid(3))),
            confidence: Confidence::Asserted,
            supersedes: None,
        }
    }

    /// Two access points broadcast `HomeNet`; a third device once did and is gone; `Guest` has
    /// no access point yet.
    fn design() -> Vec<u8> {
        let p = prov();
        let mut g = Graph::new();
        g.begin_batch(BatchId(Ulid(1)), "wifi rows").unwrap();
        let mut node = |kind, n: u128| g.insert_node(kind, Ulid(n), p.clone()).unwrap();
        let ap1 = node(NodeKind::Device, 10);
        let ap2 = node(NodeKind::Device, 11);
        let gone = node(NodeKind::Device, 12);
        let home = node(NodeKind::WifiNetwork, 20);
        let guest = node(NodeKind::WifiNetwork, 21);
        for (device, name) in [(ap1, "ap-hall"), (ap2, "ap-loft"), (gone, "ap-old")] {
            g.set_field(
                device.into(),
                DeviceField::Hostname.key(),
                scalar::Identifier(name.into()),
                p.clone(),
            )
            .unwrap();
        }
        let ssid = |g: &mut Graph, net, text: &str| {
            g.set_field(
                net,
                WifiNetworkField::Ssid.key(),
                scalar::Text(text.into()),
                p.clone(),
            )
            .unwrap();
        };
        ssid(&mut g, home.into(), "HomeNet");
        ssid(&mut g, guest.into(), "Guest");
        g.set_field(
            home.into(),
            WifiNetworkField::Bands.key(),
            vec![
                WifiNetworkBands::from_token("ghz5"),
                WifiNetworkBands::from_token("ghz6"),
            ],
            p.clone(),
        )
        .unwrap();
        g.set_field(
            home.into(),
            WifiNetworkField::VlanId.key(),
            scalar::VlanId(30),
            p.clone(),
        )
        .unwrap();
        g.set_field(
            home.into(),
            WifiNetworkField::Security.key(),
            WifiNetworkSecurity::from_token("wpa3_personal"),
            p.clone(),
        )
        .unwrap();
        g.set_field(home.into(), WifiNetworkField::Hidden.key(), true, p.clone())
            .unwrap();
        g.set_field(
            home.into(),
            WifiNetworkField::Note.key(),
            scalar::Text("a-note-the-index-does-not-keep".into()),
            p.clone(),
        )
        .unwrap();
        for (n, device) in [(30, ap1), (31, ap2), (32, gone)] {
            g.insert_edge(EdgeKind::Broadcasts, Ulid(n), device, home, p.clone())
                .unwrap();
        }
        g.end_batch().unwrap();
        g.begin_batch(BatchId(Ulid(4)), "one goes").unwrap();
        g.tombstone(gone.into(), Timestamp(5), Actor::User(UserId(Ulid(3))))
            .unwrap();
        g.end_batch().unwrap();
        fathom_workspace::write_plain(&g).unwrap()
    }

    #[test]
    fn a_network_is_a_row_with_its_vlan_bands_security_and_live_access_points() {
        let (rows, _, _) = crate::estate::rows_of(&design()).unwrap();
        let wifi: Vec<&Row> = rows.iter().filter(|r| r.kind == "wifi").collect();
        assert_eq!(wifi.len(), 2);
        let home = wifi.iter().find(|r| r.name == "HomeNet").unwrap();
        let details = home.wifi.as_ref().unwrap();
        assert_eq!(details.vlan, "30");
        assert_eq!(details.bands, ["ghz5", "ghz6"]);
        assert_eq!(details.security, "wpa3_personal");
        assert!(details.hidden);
        assert_eq!(details.aps, 2, "a removed device no longer broadcasts it");
        assert_eq!(home.device, "ap-hall, ap-loft");
        let guest = wifi.iter().find(|r| r.name == "Guest").unwrap();
        assert_eq!(guest.wifi.as_ref().unwrap().aps, 0);
        assert_eq!(
            guest.open, guest.element,
            "with no access point it opens itself"
        );
    }

    #[test]
    fn the_sealed_row_carries_no_note_and_is_found_by_ssid_and_access_point() {
        let (rows, _, _) = crate::estate::rows_of(&design()).unwrap();
        let home = rows.iter().find(|r| r.name == "HomeNet").unwrap();
        let json = String::from_utf8(home.to_json().to_canonical_bytes()).unwrap();
        assert!(json.contains("\"kind\":\"wifi\""), "{json}");
        assert!(json.contains("\"vlan\":\"30\""), "{json}");
        assert!(!json.contains("a-note-the-index"), "{json}");
        let terms = crate::estate::terms_of(home);
        assert!(
            terms.contains("homenet") && terms.contains("ap-hall") && terms.contains("kind:wifi")
        );
    }
}
