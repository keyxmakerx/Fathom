//! Work that clashes across designs (sign-off r105 part 2, ADR-0107).
//!
//! Inside one design the engine answers (`fathom_inventory::plan_clashes`). Across designs the
//! server compares the reach the engine gave each piece of open work, kept sealed in the estate
//! index (`estate::Touch`), by the same rule: the same device, with a shared port named. A device
//! is the same across designs when it is the far end of a link between sites (ADR-0079 decision 5)
//! or carries the same serial number. Work is found through keyed terms ([`reach_terms`]), so a
//! question opens only the rows that share something with it.
//!
//! Who sees what: work in a design the caller may read is named in full. Work in one they can't
//! read is said only as "other work you can't open is on <their own device> then" (r105 "unseen"
//! A), and only when it meets them through a device or link of their own design, never through a
//! serial number alone: anyone with Draw can type a serial, and that would tell them whether it
//! exists in a design they can't read.
//!
//! Times. Inside one design, and between designs whose sites name the same time zone, windows are
//! compared as `work.rs` compares them. Between sites in different (or unnamed) zones, a window
//! with no offset cannot be placed without the time zone database, which the server does not
//! carry; such windows clash when they come within a day of each other, and the line says they
//! may overlap (r105: an unclear window clashes rather than hides).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use deadpool_postgres::Transaction;
use fathom_canon::Json;
use fathom_inventory::{plan_span, window_is_zoned, Span};

use crate::estate::{self, IndexKeys, Row};

/// The widest two time zones are apart (UTC−12 to UTC+14), in minutes.
const ZONE_PAD: i64 = 26 * 60;
/// The most rows one question reads as candidates.
const CANDIDATES: i64 = 2000;

fn dev_key(design: &str, device: &str) -> String {
    format!("reach/dev/{design}/{device}")
}

fn port_key(design: &str, port: &str) -> String {
    format!("reach/port/{design}/{port}")
}

fn serial_key(serial: &str) -> String {
    format!("reach/serial/{serial}")
}

/// A serial number as it is compared: lowercased, and only one that could identify a device (four
/// characters or more, with a digit, nothing but letters, digits, `-`, `.` and `/`).
fn serials(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split_whitespace().map(str::to_lowercase).filter(|s| {
        s.chars().count() >= 4
            && s.chars().any(|c| c.is_ascii_digit())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '/'))
    })
}

/// The terms an open plan's or issue's row is found by. The `/` keeps them out of reach of a
/// search box, which splits words on it.
pub fn reach_terms(design: &str, row: &Row) -> Vec<String> {
    let (Some(work), Some(t)) = (&row.work, &row.touch) else {
        return Vec::new();
    };
    if !work.open {
        return Vec::new();
    }
    let mut out = BTreeSet::new();
    for (id, _, serial) in &t.devices {
        out.insert(dev_key(design, id));
        out.extend(serials(serial).map(|s| serial_key(&s)));
    }
    for (id, _) in &t.ports {
        out.insert(port_key(design, id));
    }
    for (_, far_design, far_port) in &t.far {
        out.insert(port_key(far_design, far_port));
    }
    out.into_iter().collect()
}

/// One piece of open work as the check reads it: a plan, an issue, or a thing an order holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub design: String,
    pub element: String,
    /// `plan`, `issue` or `hold`.
    pub kind: String,
    pub number: Option<i64>,
    pub title: String,
    pub stage: String,
    pub start: String,
    pub end: String,
    pub zone: String,
    pub assigned: String,
    pub team: String,
    pub author: String,
    /// Id, name, serial.
    pub devices: Vec<(String, String, String)>,
    /// Id, name.
    pub ports: Vec<(String, String)>,
    /// Own port, far design, far port.
    pub far: Vec<(String, String, String)>,
}

fn s(m: &BTreeMap<String, Json>, k: &str) -> String {
    match m.get(k) {
        Some(Json::Str(v)) => v.clone(),
        _ => String::new(),
    }
}

fn list<'a>(m: &'a BTreeMap<String, Json>, k: &str) -> Vec<&'a BTreeMap<String, Json>> {
    match m.get(k) {
        Some(Json::Arr(items)) => items
            .iter()
            .filter_map(|i| match i {
                Json::Obj(o) => Some(o),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

impl Entry {
    /// An index row as open work, or `None` when it is not an open plan or issue with a reach.
    pub fn from_row(design: &str, row: &Json) -> Option<Entry> {
        let Json::Obj(m) = row else { return None };
        let kind = s(m, "kind");
        if kind != "plan" && kind != "issue" {
            return None;
        }
        let Some(Json::Obj(w)) = m.get("work") else {
            return None;
        };
        if w.get("open") != Some(&Json::Bool(true)) {
            return None;
        }
        let Some(Json::Obj(t)) = m.get("touch") else {
            return None;
        };
        Some(Entry {
            design: design.to_string(),
            element: s(m, "element"),
            number: match m.get("number") {
                Some(Json::Int(n)) => Some(*n),
                _ => None,
            },
            title: s(m, "name"),
            stage: s(w, "state"),
            start: if kind == "plan" {
                s(w, "when")
            } else {
                String::new()
            },
            end: s(t, "end"),
            zone: s(t, "zone"),
            assigned: s(w, "assigned"),
            team: s(t, "team"),
            author: s(t, "author"),
            devices: list(t, "devices")
                .into_iter()
                .map(|d| (s(d, "id"), s(d, "name"), s(d, "serial")))
                .collect(),
            ports: list(t, "ports")
                .into_iter()
                .map(|p| (s(p, "id"), s(p, "name")))
                .collect(),
            far: list(t, "far")
                .into_iter()
                .map(|f| (s(f, "port"), s(f, "design"), s(f, "element")))
                .collect(),
            kind,
        })
    }

    /// A thing an open order holds (ADR-0084 decision 18): no window, so like an open issue it
    /// meets any. Names and serials are filled from the index by [`check`].
    pub fn held(design: &str, device: &str, port: Option<&str>) -> Entry {
        Entry {
            design: design.to_string(),
            kind: "hold".into(),
            devices: vec![(device.to_string(), String::new(), String::new())],
            ports: port
                .map(|p| vec![(p.to_string(), String::new())])
                .unwrap_or_default(),
            ..Entry::default()
        }
    }

    fn span(&self) -> Span {
        if self.kind == "plan" {
            plan_span(&self.start, &self.end)
        } else {
            Span::ALWAYS
        }
    }

    fn zoned(&self) -> bool {
        self.kind == "plan" && window_is_zoned(&self.start, &self.end)
    }
}

/// When two pieces of work meet in time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Their windows overlap.
    Overlap,
    /// Their sites keep different (or unnamed) time zones and the windows come within a day of
    /// each other: they may overlap.
    Maybe,
}

/// Whether `a` and `b` are busy at the same time, on whose clock.
pub fn when(a: &Entry, b: &Entry) -> Option<When> {
    let (sa, sb) = (a.span(), b.span());
    let one_clock = a.design == b.design || a.zone == b.zone || (a.zoned() && b.zoned());
    if one_clock || sa == Span::ALWAYS || sb == Span::ALWAYS {
        return sa.overlaps(sb).then_some(When::Overlap);
    }
    let padded = Span {
        from: sa.from.saturating_sub(ZONE_PAD),
        to: sa.to.saturating_add(ZONE_PAD),
    };
    padded.overlaps(sb).then_some(When::Maybe)
}

/// What a piece of work reaches, as keys: every device, with what names it on this side.
#[derive(Clone, Debug, Default)]
struct Expanded {
    devices: BTreeMap<String, (String, String)>,
    /// Devices reached only through a serial number: serial to (device id, name).
    serials: BTreeMap<String, (String, String)>,
    ports: BTreeMap<String, (String, String)>,
}

/// Far ends as the index resolves them: (far design, far port) to the far device's id.
type FarDevices = HashMap<(String, String), String>;

fn expand(e: &Entry, far: &FarDevices) -> Expanded {
    let mut x = Expanded::default();
    for (id, name, serial) in &e.devices {
        x.devices
            .insert(dev_key(&e.design, id), (id.clone(), name.clone()));
        for sn in serials(serial) {
            x.serials.insert(sn, (id.clone(), name.clone()));
        }
    }
    let port_name = |p: &str| {
        e.ports
            .iter()
            .find(|(id, _)| id == p)
            .map(|(id, n)| (id.clone(), n.clone()))
            .unwrap_or_else(|| (p.to_string(), String::new()))
    };
    for (id, name) in &e.ports {
        x.ports
            .insert(port_key(&e.design, id), (id.clone(), name.clone()));
    }
    // A link between sites: the far port, and the device holding it, are reached through the
    // near port, and named by it.
    for (port, far_design, far_port) in &e.far {
        let near = port_name(port);
        x.ports.insert(port_key(far_design, far_port), near.clone());
        if let Some(device) = far.get(&(far_design.clone(), far_port.clone())) {
            x.devices.entry(dev_key(far_design, device)).or_insert(near);
        }
    }
    x
}

/// Where two pieces of work meet: the devices and ports both reach, named from `mine`'s side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meeting {
    pub devices: Vec<(String, String)>,
    /// Of `devices`, those met as the same device or through a link, not by serial number.
    pub linked: Vec<(String, String)>,
    pub ports: Vec<(String, String)>,
    /// Met only through a serial number.
    pub by_serial: bool,
    pub when: When,
}

fn meet(mine: &Entry, mx: &Expanded, other: &Entry, ox: &Expanded) -> Option<Meeting> {
    let linked: BTreeSet<(String, String)> = mx
        .devices
        .iter()
        .filter(|(k, _)| ox.devices.contains_key(*k))
        .map(|(_, v)| v.clone())
        .collect();
    let mut devices = linked.clone();
    devices.extend(
        mx.serials
            .iter()
            .filter(|(k, _)| ox.serials.contains_key(*k))
            .map(|(_, v)| v.clone()),
    );
    let ports: BTreeSet<(String, String)> = mx
        .ports
        .iter()
        .filter(|(k, _)| ox.ports.contains_key(*k))
        .map(|(_, v)| v.clone())
        .collect();
    if devices.is_empty() && ports.is_empty() {
        return None;
    }
    let when = when(mine, other)?;
    let by_name = |v: BTreeSet<(String, String)>| {
        let mut v: Vec<_> = v.into_iter().collect();
        v.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        v
    };
    Some(Meeting {
        by_serial: linked.is_empty() && ports.is_empty(),
        devices: by_name(devices),
        linked: by_name(linked),
        ports: by_name(ports),
        when,
    })
}

/// Another piece of work that clashes with one asked about.
#[derive(Clone, Debug)]
pub enum Found {
    /// In a design the caller may read: named in full.
    Named { other: Box<Entry>, meeting: Meeting },
    /// In a design they can't: only their own devices, and whether it may only overlap.
    Unseen { meeting: Meeting },
}

/// Fill a hold's device names and serials, and every device's ports, from the index.
async fn device_rows(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    pairs: &[(String, String)],
) -> Result<HashMap<(String, String), BTreeMap<String, Json>>, String> {
    let mut out = HashMap::new();
    for hit in estate::open_rows(tx, keys, organisation, pairs).await? {
        if let Json::Obj(m) = hit.row {
            out.insert((hit.design, s(&m, "element")), m);
        }
    }
    Ok(out)
}

/// The far device behind each far end named in `entries`.
async fn resolve_far(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    entries: &[Entry],
    into: &mut FarDevices,
) -> Result<(), String> {
    let mut ends: Vec<(String, String)> = entries
        .iter()
        .flat_map(|e| e.far.iter().map(|(_, d, p)| (d.clone(), p.clone())))
        .filter(|end| !into.contains_key(end))
        .collect();
    ends.sort();
    ends.dedup();
    if ends.is_empty() {
        return Ok(());
    }
    let wanted: BTreeSet<&(String, String)> = ends.iter().collect();
    for hit in estate::devices_holding(tx, keys, organisation, &ends).await? {
        let Json::Obj(m) = &hit.row else { continue };
        let device = s(m, "element");
        for p in list(m, "ports") {
            let end = (hit.design.clone(), s(p, "id"));
            if wanted.contains(&end) {
                into.insert(end, device.clone());
            }
        }
    }
    Ok(())
}

/// Other open work that clashes with each of `mine`, across every design in the organisation:
/// named when the caller may read its design (`readable`), said without detail when not. With
/// `other_designs_only`, work in `mine`'s own design is left to the engine, which already answers
/// it. The answer is in the order of `mine`.
pub async fn check(
    tx: &Transaction<'_>,
    keys: &IndexKeys,
    organisation: &str,
    mine: &mut [Entry],
    readable: &BTreeSet<String>,
    other_designs_only: bool,
) -> Result<Vec<Vec<Found>>, String> {
    // Every device of mine, opened: a hold's names and serials, and the ports another design's
    // link may land on.
    let mut pairs: Vec<(String, String)> = mine
        .iter()
        .flat_map(|e| {
            e.devices
                .iter()
                .map(|(d, _, _)| (e.design.clone(), d.clone()))
        })
        .collect();
    pairs.sort();
    pairs.dedup();
    let rows = device_rows(tx, keys, organisation, &pairs).await?;
    for e in mine.iter_mut() {
        for (id, name, serial) in &mut e.devices {
            if let Some(m) = rows.get(&(e.design.clone(), id.clone())) {
                if name.is_empty() {
                    *name = s(m, "name");
                }
                if serial.is_empty() {
                    *serial = s(m, "serial");
                }
            }
        }
        if e.kind == "hold" {
            let device = e.devices.first().map(|d| d.1.clone()).unwrap_or_default();
            for (id, name) in &mut e.ports {
                if name.is_empty() {
                    let port = rows
                        .get(&(e.design.clone(), e.devices[0].0.clone()))
                        .and_then(|m| {
                            list(m, "ports")
                                .into_iter()
                                .find(|p| s(p, "id") == *id)
                                .map(|p| s(p, "name"))
                        })
                        .unwrap_or_default();
                    *name = format!("{device} {port}").trim().to_string();
                }
            }
        }
        // A held port (or a starting plan's, read from its graph) on a link to another site
        // reaches that link too: the index knows where the link lands.
        if e.far.is_empty() {
            let far: Vec<(String, String, String)> = e
                .ports
                .iter()
                .filter_map(|(id, _)| {
                    e.devices.iter().find_map(|(d, _, _)| {
                        rows.get(&(e.design.clone(), d.clone())).and_then(|m| {
                            list(m, "ports")
                                .into_iter()
                                .find(|p| s(p, "id") == *id)
                                .and_then(|p| {
                                    let (d, f) = (s(p, "farDesign"), s(p, "farElement"));
                                    (!d.is_empty() && !f.is_empty()).then(|| (id.clone(), d, f))
                                })
                        })
                    })
                })
                .collect();
            e.far = far;
        }
    }

    let mut far = FarDevices::new();
    resolve_far(tx, keys, organisation, mine, &mut far).await?;
    let expanded: Vec<Expanded> = mine.iter().map(|e| expand(e, &far)).collect();

    // The terms to look for: what mine reach, and every port on their devices, which a link from
    // another design may name.
    let mut terms: BTreeSet<String> = BTreeSet::new();
    for (e, x) in mine.iter().zip(&expanded) {
        terms.extend(x.devices.keys().cloned());
        terms.extend(x.ports.keys().cloned());
        terms.extend(x.serials.keys().map(|sn| serial_key(sn)));
        for (id, _, _) in &e.devices {
            if let Some(m) = rows.get(&(e.design.clone(), id.clone())) {
                terms.extend(
                    list(m, "ports")
                        .into_iter()
                        .map(|p| port_key(&e.design, &s(p, "id"))),
                );
            }
        }
    }
    if terms.is_empty() {
        return Ok(vec![Vec::new(); mine.len()]);
    }
    let hashes: Vec<Vec<u8>> = terms.iter().map(|t| keys.term_hash(t)).collect();
    let found = tx
        .query(
            "SELECT DISTINCT design_id, element_id FROM estate_terms \
             WHERE organisation_id = $1 AND term = ANY($2) \
             ORDER BY design_id, element_id LIMIT $3",
            &[&organisation, &hashes, &CANDIDATES],
        )
        .await
        .map_err(|e| e.to_string())?;
    let own: BTreeSet<(String, String)> = mine
        .iter()
        .map(|e| (e.design.clone(), e.element.clone()))
        .collect();
    let candidates: Vec<(String, String)> = found
        .iter()
        .map(|r| (r.get::<_, String>(0), r.get::<_, String>(1)))
        .filter(|p| !own.contains(p))
        .collect();
    let mut others: Vec<Entry> = estate::open_rows(tx, keys, organisation, &candidates)
        .await?
        .iter()
        .filter_map(|h| Entry::from_row(&h.design, &h.row))
        .collect();
    resolve_far(tx, keys, organisation, &others, &mut far).await?;
    // Mine meet each other too (the Work tab asks about every open row at once); they are
    // already open, so they are not read again.
    others.extend(mine.iter().filter(|e| e.kind != "hold").cloned());

    let mut out = Vec::with_capacity(mine.len());
    for (e, x) in mine.iter().zip(&expanded) {
        let mut named = Vec::new();
        let mut unseen: Option<Meeting> = None;
        for other in &others {
            if other.design == e.design && (other_designs_only || other.element == e.element) {
                continue;
            }
            let ox = expand(other, &far);
            let Some(meeting) = meet(e, x, other, &ox) else {
                continue;
            };
            if readable.contains(&other.design) {
                named.push(Found::Named {
                    other: Box::new(other.clone()),
                    meeting,
                });
            } else if !meeting.by_serial {
                // One line for every piece of work they can't open: their own devices (or
                // ports, when that is all that is known), and "may" only when nothing surely
                // overlaps. Which port another site's work touches is its own detail.
                let mut things = meeting.linked.clone();
                if things.is_empty() {
                    things = meeting.ports.clone();
                }
                let u = unseen.get_or_insert(Meeting {
                    devices: Vec::new(),
                    linked: Vec::new(),
                    ports: Vec::new(),
                    by_serial: false,
                    when: When::Maybe,
                });
                for d in things {
                    if !u.devices.contains(&d) {
                        u.devices.push(d);
                    }
                }
                if meeting.when == When::Overlap {
                    u.when = When::Overlap;
                }
            }
        }
        let mut answer: Vec<Found> = named;
        if let Some(mut u) = unseen {
            u.devices.sort_by(|a, b| a.1.cmp(&b.1));
            answer.push(Found::Unseen { meeting: u });
        }
        out.push(answer);
    }
    Ok(out)
}

/// Plans of `entries` whose person is on another of them at the same time (r105 "people" A):
/// for each, the others. Only plans with a window: an issue or a plan with none says nothing
/// about when someone is busy.
pub fn same_person(entries: &[Entry]) -> Vec<Vec<(usize, When)>> {
    let mut by_person: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, e) in entries.iter().enumerate() {
        let span = e.span();
        if e.kind == "plan"
            && !e.assigned.is_empty()
            && span.from != i64::MIN
            && span.to != i64::MAX
        {
            by_person.entry(e.assigned.as_str()).or_default().push(i);
        }
    }
    let mut out = vec![Vec::new(); entries.len()];
    for list in by_person.values() {
        for &a in list {
            for &b in list {
                if a != b {
                    if let Some(w) = when(&entries[a], &entries[b]) {
                        out[a].push((b, w));
                    }
                }
            }
        }
    }
    out
}

fn pairs_json(v: &[(String, String)]) -> Json {
    Json::Arr(
        v.iter()
            .map(|(id, name)| {
                let mut m = BTreeMap::new();
                m.insert("id".into(), Json::Str(id.clone()));
                m.insert("name".into(), Json::Str(name.clone()));
                Json::Obj(m)
            })
            .collect(),
    )
}

/// One finding as a browser reads it. `design_names` names the designs the caller may read.
pub fn found_json(f: &Found, design_names: &BTreeMap<String, Option<String>>) -> Json {
    let mut m = BTreeMap::new();
    let str = |v: &str| Json::Str(v.to_string());
    let meeting = match f {
        Found::Named { other, meeting } => {
            m.insert("kind".into(), str(&other.kind));
            m.insert("design".into(), str(&other.design));
            m.insert(
                "designName".into(),
                design_names
                    .get(&other.design)
                    .cloned()
                    .flatten()
                    .map_or(Json::Null, Json::Str),
            );
            m.insert("element".into(), str(&other.element));
            m.insert("number".into(), other.number.map_or(Json::Null, Json::Int));
            m.insert("title".into(), str(&other.title));
            m.insert("stage".into(), str(&other.stage));
            m.insert("windowStart".into(), str(&other.start));
            m.insert("windowEnd".into(), str(&other.end));
            m.insert("assignedTo".into(), str(&other.assigned));
            m.insert("team".into(), str(&other.team));
            m.insert("author".into(), str(&other.author));
            meeting
        }
        Found::Unseen { meeting } => {
            m.insert("kind".into(), str("unseen"));
            meeting
        }
    };
    m.insert("devices".into(), pairs_json(&meeting.devices));
    m.insert("ports".into(), pairs_json(&meeting.ports));
    m.insert("maybe".into(), Json::Bool(meeting.when == When::Maybe));
    Json::Obj(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(design: &str, element: &str, start: &str, end: &str, zone: &str) -> Entry {
        Entry {
            design: design.into(),
            element: element.into(),
            kind: "plan".into(),
            start: start.into(),
            end: end.into(),
            zone: zone.into(),
            ..Entry::default()
        }
    }

    #[test]
    fn one_clock_compares_exactly() {
        let a = plan("A", "p1", "2026-11-04T22:00", "2026-11-05T02:00", "");
        let b = plan("B", "p2", "2026-11-05T01:00", "2026-11-05T03:00", "");
        assert_eq!(when(&a, &b), Some(When::Overlap));
        let c = plan("B", "p3", "2026-11-05T02:00", "2026-11-05T03:00", "");
        assert_eq!(when(&a, &c), None, "end-exclusive, as inside one design");
    }

    #[test]
    fn two_zones_may_overlap_within_a_day() {
        let a = plan(
            "A",
            "p1",
            "2026-11-04T22:00",
            "2026-11-05T02:00",
            "America/Chicago",
        );
        let b = plan(
            "B",
            "p2",
            "2026-11-05T04:00",
            "2026-11-05T06:00",
            "Europe/London",
        );
        assert_eq!(when(&a, &b), Some(When::Maybe));
        let far = plan(
            "B",
            "p3",
            "2026-11-08T04:00",
            "2026-11-08T06:00",
            "Europe/London",
        );
        assert_eq!(when(&a, &far), None);
        let za = plan(
            "A",
            "p4",
            "2026-11-04T22:00-06:00",
            "2026-11-05T02:00-06:00",
            "America/Chicago",
        );
        let zb = plan(
            "B",
            "p5",
            "2026-11-05T09:00Z",
            "2026-11-05T10:00Z",
            "Europe/London",
        );
        assert_eq!(when(&za, &zb), None, "both windows carry offsets: exact");
    }

    #[test]
    fn an_issue_or_no_window_meets_anything() {
        let a = plan(
            "A",
            "p1",
            "2026-11-04T22:00",
            "2026-11-05T02:00",
            "America/Chicago",
        );
        let issue = Entry {
            design: "B".into(),
            kind: "issue".into(),
            zone: "Europe/London".into(),
            ..Entry::default()
        };
        assert_eq!(when(&a, &issue), Some(When::Overlap));
        assert_eq!(
            when(&a, &plan("B", "p", "", "", "Asia/Tokyo")),
            Some(When::Overlap)
        );
    }

    #[test]
    fn a_link_between_sites_is_the_same_device() {
        let mut mine = plan("A", "p1", "", "", "");
        mine.devices = vec![("device:1".into(), "edge-a".into(), String::new())];
        mine.ports = vec![("port:1".into(), "edge-a xe-0/0/1".into())];
        mine.far = vec![("port:1".into(), "B".into(), "port:9".into())];
        let mut theirs = plan("B", "p2", "", "", "");
        theirs.devices = vec![("device:9".into(), "edge-b".into(), String::new())];
        let mut far = FarDevices::new();
        far.insert(("B".into(), "port:9".into()), "device:9".into());
        let m = meet(&mine, &expand(&mine, &far), &theirs, &expand(&theirs, &far)).expect("meets");
        assert_eq!(m.devices, vec![("port:1".into(), "edge-a xe-0/0/1".into())]);
        assert!(!m.by_serial);
        // Without the link, nothing.
        assert!(meet(
            &mine,
            &expand(&mine, &FarDevices::new()),
            &theirs,
            &expand(&theirs, &far)
        )
        .is_none());
    }

    #[test]
    fn a_serial_is_the_same_device_and_says_so() {
        let mut mine = plan("A", "p1", "", "", "");
        mine.devices = vec![("device:1".into(), "core-1".into(), "JN11F2A3BAFC".into())];
        let mut theirs = plan("B", "p2", "", "", "");
        theirs.devices = vec![("device:7".into(), "dc-core".into(), "jn11f2a3bafc".into())];
        let far = FarDevices::new();
        let m = meet(&mine, &expand(&mine, &far), &theirs, &expand(&theirs, &far)).expect("meets");
        assert!(m.by_serial);
        assert_eq!(m.devices, vec![("device:1".into(), "core-1".into())]);
        // A serial that couldn't identify anything is not compared.
        mine.devices[0].2 = "n/a".into();
        theirs.devices[0].2 = "N/A".into();
        assert!(meet(&mine, &expand(&mine, &far), &theirs, &expand(&theirs, &far)).is_none());
    }

    #[test]
    fn a_person_on_two_plans_at_once() {
        let mut a = plan("A", "p1", "2026-11-04T22:00", "2026-11-05T02:00", "");
        let mut b = plan("B", "p2", "2026-11-05T01:00", "2026-11-05T03:00", "");
        let mut c = plan("B", "p3", "", "", "");
        for e in [&mut a, &mut b, &mut c] {
            e.assigned = "acct:sam".into();
        }
        let got = same_person(&[a, b, c]);
        assert_eq!(got[0], vec![(1, When::Overlap)]);
        assert_eq!(got[1], vec![(0, When::Overlap)]);
        assert!(
            got[2].is_empty(),
            "a plan with no window says nothing about when"
        );
    }
}
