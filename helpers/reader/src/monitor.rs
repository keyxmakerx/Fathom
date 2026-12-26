//! Reading Prometheus and Alertmanager (ADR-0115). HTTPS GET only, to a fixed list of paths built
//! here and never named by a job; the reader has no POST, PUT, PATCH or DELETE, and sends no
//! PromQL that a person typed.
//!
//! - **Where it connects.** An address inside a range a Steward listed, in no never-read block;
//!   no name is looked up, no redirect is followed, no plain HTTP.
//! - **Which certificate.** One pinned certificate ([`Site::pinned_at`], ADR-0114's Exact mode).
//!   With nothing confirmed the reader only learns what the host shows and sends no credential.
//! - **What it copies.** Every answer is read through a [`Shape`] that names the keys to keep;
//!   anything else is skipped as it is parsed and never held. Every text passes the redaction
//!   gate whole, then is cut, and what was dropped or cut is counted.
//!
//! Facts, read on 2026-12-26 (prometheus.io/docs/prometheus/latest/querying/api/, the Alertmanager
//! `api/v2/openapi.yaml`): `GET /api/v1/targets` gives `data.activeTargets[]` with `labels`,
//! `discoveredLabels`, `health`, `lastError`, `lastScrape`; `GET /api/v2/alerts` and
//! `GET /api/v2/silences` give arrays as the constants below list them. Prometheus has no bearer
//! token of its own (its web config has basic auth, bcrypt, and TLS client certificates, both
//! marked experimental); a bearer token is for a reverse proxy in front.

use std::net::IpAddr;
use std::time::Instant;

use serde_json::{json, Map, Value};

use crate::netbird::{Got, Seen, Shape, Site};
use crate::proxmox::{fail, wipe, Failure};

/// The systems a monitor source can be.
pub const SYSTEMS: [&str; 2] = ["prometheus", "alertmanager"];
/// What a job may ask for: Prometheus `jobs` and `status`, Alertmanager `alerts`.
pub const PURPOSES: [&str; 3] = ["jobs", "status", "alerts"];
pub const MAX_TARGETS: usize = 3000;
pub const MAX_ALERTS: usize = 500;
pub const MAX_SILENCES: usize = 200;
pub const MAX_JOBS: usize = 200;
/// The most jobs a Steward may count as "reachable".
pub const MAX_COUNTED: usize = 20;
const MAX_MATCHERS: usize = 10;
const TEXT: usize = 160;

// ---------------------------------------------------------------------------
// The credential
// ---------------------------------------------------------------------------

/// How the request is authorised, for one job only. The header's value is wiped when dropped.
pub struct Cred {
    header: Option<String>,
}

impl Drop for Cred {
    fn drop(&mut self) {
        if let Some(h) = self.header.as_mut() {
            wipe(h);
        }
    }
}

fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for c in input.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(char::from(T[(n >> 18) as usize & 63]));
        out.push(char::from(T[(n >> 12) as usize & 63]));
        out.push(if c.len() > 1 {
            char::from(T[(n >> 6) as usize & 63])
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            char::from(T[n as usize & 63])
        } else {
            '='
        });
    }
    out
}

impl Cred {
    pub fn none() -> Cred {
        Cred { header: None }
    }

    /// A token as a proxy in front takes it: printable characters, no space, so nothing a vault
    /// entry holds can add a line to the request.
    pub fn bearer(token: &str) -> Result<Cred, Failure> {
        if token.is_empty()
            || token.len() > 2048
            || !token.bytes().all(|b| (0x21..=0x7e).contains(&b))
        {
            return Err(fail(
                "login_malformed",
                "the login's secret is not a token the reader can send (printable characters, no spaces)",
            ));
        }
        Ok(Cred {
            header: Some(format!("Bearer {token}")),
        })
    }

    /// Basic auth as Prometheus's own web config takes it (RFC 7617): a user with no colon.
    pub fn basic(user: &str, password: &str) -> Result<Cred, Failure> {
        let clean = |s: &str| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control);
        if !clean(user) || user.contains(':') || !clean(password) {
            return Err(fail(
                "login_malformed",
                "the login's user or password is not one the reader can send (no colon in the user, no control characters)",
            ));
        }
        let mut raw = format!("{user}:{password}").into_bytes();
        let encoded = base64(&raw);
        raw.iter_mut().for_each(|b| *b = 0);
        Ok(Cred {
            header: Some(format!("Basic {encoded}")),
        })
    }

    fn headers(&self) -> Vec<(&str, &str)> {
        self.header
            .iter()
            .map(|h| ("Authorization", h.as_str()))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Named fields only
// ---------------------------------------------------------------------------

const L: Shape = Shape::Leaf;

/// `GET /api/v1/targets?state=active`.
pub const TARGETS: Shape = Shape::Obj(&[
    ("status", L),
    (
        "data",
        Shape::Obj(&[(
            "activeTargets",
            Shape::Arr(&Shape::Obj(&[
                ("labels", Shape::Obj(&[("instance", L), ("job", L)])),
                (
                    "discoveredLabels",
                    Shape::Obj(&[("__address__", L), ("__param_target", L)]),
                ),
                ("health", L),
                ("lastError", L),
                ("lastScrape", L),
            ])),
        )]),
    ),
]);

/// `GET /api/v2/alerts`.
pub const ALERTS: Shape = Shape::Arr(&Shape::Obj(&[
    (
        "labels",
        Shape::Obj(&[
            ("alertname", L),
            ("severity", L),
            ("instance", L),
            ("hostname", L),
            ("device", L),
        ]),
    ),
    ("startsAt", L),
    (
        "status",
        Shape::Obj(&[("state", L), ("silencedBy", Shape::Arr(&Shape::Id))]),
    ),
]));

/// `GET /api/v2/silences`.
pub const SILENCES: Shape = Shape::Arr(&Shape::Obj(&[
    ("id", L),
    ("status", Shape::Obj(&[("state", L)])),
    ("startsAt", L),
    ("endsAt", L),
    ("createdBy", L),
    (
        "matchers",
        Shape::Arr(&Shape::Obj(&[
            ("name", L),
            ("value", L),
            ("isRegex", L),
            ("isEqual", L),
        ])),
    ),
]));

/// What the targets of one answer may weigh, leaving room in the 1 MiB frame for the rest.
const FRAME_BUDGET: usize = 900 * 1024;

#[derive(Default)]
struct Cut {
    incomplete: Vec<String>,
    drops: usize,
    notes: Map<String, Value>,
}

impl Cut {
    fn count(&mut self, what: &str) {
        let n = self.notes.get(what).and_then(Value::as_u64).unwrap_or(0);
        self.notes.insert(what.to_string(), json!(n + 1));
    }
    fn mark(&mut self, what: &str) {
        if !self.incomplete.iter().any(|w| w == what) {
            self.incomplete.push(what.to_string());
        }
    }
}

/// Whether the text, or any word in it, reads as a credential to the redaction gate's detector.
/// A comment or an error is prose, and a token in the middle of a sentence is still a token.
fn secret_in(s: &str) -> bool {
    use fathom_ingest::redact::looks_like_credential_bare as bare;
    bare(s)
        || s.split(|c: char| c.is_whitespace() || "\"',;()[]{}<>".contains(c))
            .filter(|w| !w.is_empty())
            .any(bare)
}

/// A string the gate lets through, control characters gone, [`TEXT`] characters at most. The gate
/// reads the whole text before it is cut. `null`, counted, when the gate stops it.
fn text(v: Option<&Value>, cut: &mut Cut) -> Value {
    let Some(s) = v.and_then(Value::as_str) else {
        return Value::Null;
    };
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    if s.trim().is_empty() {
        return Value::Null;
    }
    if secret_in(&s) {
        cut.drops += 1;
        return Value::Null;
    }
    if s.chars().count() > TEXT {
        cut.count("texts cut to 160 characters");
        return Value::String(s.chars().take(TEXT).collect());
    }
    Value::String(s)
}

/// A job name or an id as it goes into a list: letters, digits and `_ - . : /`, 64 at most.
fn word(v: Option<&Value>, cut: &mut Cut) -> Value {
    match v.and_then(Value::as_str) {
        Some(s)
            if !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.:/".contains(&b)) =>
        {
            if fathom_ingest::redact::looks_like_credential_bare(s) {
                cut.drops += 1;
                Value::Null
            } else {
                Value::String(s.to_string())
            }
        }
        Some(_) => {
            cut.drops += 1;
            Value::Null
        }
        None => Value::Null,
    }
}

/// A time as the APIs write it (RFC 3339): digits and `T Z : . + -` only.
fn when(v: Option<&Value>) -> Value {
    match v.and_then(Value::as_str) {
        Some(s)
            if s.len() <= 40
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || b"TZ:.+-".contains(&b)) =>
        {
            Value::String(s.to_string())
        }
        _ => Value::Null,
    }
}

/// The host part of a scrape address (`10.0.0.5:9100`, `[2001:db8::1]:9100`, `sw1.lab:9116`), or
/// the text as it is when it has no port.
fn host_of(s: &str) -> String {
    if let Some(rest) = s.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("").to_string();
    }
    if s.parse::<IpAddr>().is_ok() {
        return s.to_string();
    }
    match s.rsplit_once(':') {
        Some((h, p))
            if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && !h.contains(':') =>
        {
            h.to_string()
        }
        _ => s.to_string(),
    }
}

/// A label that may be a URL or `user:pass@host:port`: the part before the last `@` in its
/// authority is dropped, so a login written into an instance never leaves the reader.
fn strip_userinfo(s: &str) -> String {
    let (scheme, rest) = match s.split_once("://") {
        Some((a, b)) => (Some(a), b),
        None => (None, s),
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (auth, tail) = rest.split_at(end);
    let auth = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    match scheme {
        Some(a) => format!("{a}://{auth}{tail}"),
        None => format!("{auth}{tail}"),
    }
}

/// An `instance` label: userinfo stripped first, then the usual gate.
fn instance_text(v: Option<&Value>, cut: &mut Cut) -> Value {
    match v.and_then(Value::as_str) {
        Some(s) => text(Some(&Value::String(strip_userinfo(s))), cut),
        None => Value::Null,
    }
}

fn health(v: Option<&Value>) -> &'static str {
    match v.and_then(Value::as_str) {
        Some("up") => "up",
        Some("down") => "down",
        _ => "unknown",
    }
}

// ---------------------------------------------------------------------------
// The read
// ---------------------------------------------------------------------------

pub enum Outcome {
    /// Nothing was confirmed: what the handshake showed. No credential was sent.
    Learned(Seen),
    Read {
        seen: Seen,
        reading: Value,
        incomplete: Vec<String>,
        drops: usize,
        notes: Map<String, Value>,
    },
}

fn status_failure(s: u16, what: &str) -> Failure {
    match s {
        401 => fail(
            "login_refused",
            "the monitor refused the credential; check it in the vault",
        ),
        403 => fail("not_allowed", format!("the credential may not read {what}")),
        404 => fail(
            "answer_bad",
            format!("that address does not serve the API for {what}"),
        ),
        s => fail("answer_bad", format!("the monitor answered {s} for {what}")),
    }
}

fn get(
    site: &Site,
    path: &str,
    shape: &Shape,
    cred: &Cred,
    what: &str,
    deadline: Instant,
) -> Result<Value, Failure> {
    match site.get_with(path, shape, &cred.headers(), deadline)? {
        Got::Data(v) => Ok(v),
        Got::Status(s) => Err(status_failure(s, what)),
    }
}

fn targets_of(v: &Value) -> Vec<Value> {
    if v.get("status").and_then(Value::as_str) != Some("success") {
        return Vec::new();
    }
    let all = v
        .pointer("/data/activeTargets")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    all.to_vec()
}

/// Reads one purpose. With nothing confirmed (`site`'s pin empty) it learns and sends nothing.
pub fn read(
    site: &Site,
    cred: Cred,
    system: &str,
    purpose: &str,
    jobs: &[String],
    confirmed: bool,
    deadline: Instant,
) -> Result<Outcome, Failure> {
    if !confirmed {
        return Ok(Outcome::Learned(site.learn(deadline)?));
    }
    let mut cut = Cut::default();
    let reading = match (system, purpose) {
        ("prometheus", "jobs") => {
            let v = get(
                site,
                "/api/v1/targets?state=active",
                &TARGETS,
                &cred,
                "targets",
                deadline,
            )?;
            job_list(&targets_of(&v), &mut cut)
        }
        ("prometheus", "status") => {
            if jobs.is_empty() || jobs.len() > MAX_COUNTED {
                return Err(fail("refused", "name between one and twenty jobs to read"));
            }
            let v = get(
                site,
                "/api/v1/targets?state=active",
                &TARGETS,
                &cred,
                "targets",
                deadline,
            )?;
            target_list(&targets_of(&v), jobs, &mut cut)
        }
        ("alertmanager", "alerts") => {
            let a = get(
                site,
                "/api/v2/alerts?active=true&silenced=true&inhibited=true&unprocessed=false",
                &ALERTS,
                &cred,
                "alerts",
                deadline,
            )?;
            let s = get(
                site,
                "/api/v2/silences?expired=false",
                &SILENCES,
                &cred,
                "silences",
                deadline,
            )?;
            json!({"alerts": alert_list(&a, &mut cut), "silences": silence_list(&s, &mut cut)})
        }
        _ => return Err(fail("refused", "that system has no such purpose")),
    };
    drop(cred);
    Ok(Outcome::Read {
        seen: site.seen(),
        reading,
        incomplete: cut.incomplete,
        drops: cut.drops,
        notes: cut.notes,
    })
}

/// Distinct job names with how many targets each has and how many are down, most first.
fn job_list(targets: &[Value], cut: &mut Cut) -> Value {
    let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut by: Vec<(String, u64, u64)> = Vec::new();
    for t in targets {
        let Value::String(name) = word(t.pointer("/labels/job"), cut) else {
            continue;
        };
        let down = u64::from(health(t.get("health")) == "down");
        match at.get(&name) {
            Some(&i) => {
                by[i].1 += 1;
                by[i].2 += down;
            }
            None => {
                at.insert(name.clone(), by.len());
                by.push((name, 1, down));
            }
        }
    }
    by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    if by.len() > MAX_JOBS {
        cut.count("jobs past the first 200");
        cut.mark("jobs");
        by.truncate(MAX_JOBS);
    }
    json!({"jobs": by.iter().map(|(n, t, d)| json!({"name": n, "targets": t, "down": d})).collect::<Vec<_>>()})
}

/// The counted jobs' targets: their job, scrape address host, health and what it last said.
fn target_list(targets: &[Value], jobs: &[String], cut: &mut Cut) -> Value {
    let mut out = Vec::new();
    let mut bytes = 0usize;
    for t in targets {
        let Value::String(job) = word(t.pointer("/labels/job"), cut) else {
            continue;
        };
        if !jobs.contains(&job) {
            continue;
        }
        // The answer must fit the 1 MiB frame whatever the monitor sent: stop short, and say so.
        if out.len() >= MAX_TARGETS || bytes > FRAME_BUDGET {
            cut.count("targets past the first 3000");
            cut.mark("targets");
            continue;
        }
        let instance = instance_text(t.pointer("/labels/instance"), cut);
        let probed = t
            .pointer("/discoveredLabels/__param_target")
            .and_then(Value::as_str);
        let scraped = t
            .pointer("/discoveredLabels/__address__")
            .and_then(Value::as_str);
        let host = probed
            .or(scraped)
            .map(host_of)
            .map_or(Value::Null, |h| text(Some(&Value::String(h)), cut));
        let one = json!({
            "job": job,
            "instance": instance,
            "host": host,
            "health": health(t.get("health")),
            "error": text(t.get("lastError"), cut),
            "scrapedAt": when(t.get("lastScrape")),
        });
        bytes += one.to_string().len() + 1;
        out.push(one);
    }
    json!({"targets": out})
}

fn alert_list(v: &Value, cut: &mut Cut) -> Vec<Value> {
    let all = v.as_array().map_or(&[][..], Vec::as_slice);
    if all.len() > MAX_ALERTS {
        cut.count("alerts past the first 500");
        cut.mark("alerts");
    }
    all.iter()
        .take(MAX_ALERTS)
        .map(|a| {
            let silenced: Vec<Value> = a
                .pointer("/status/silencedBy")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .take(5)
                .map(|i| word(Some(i), cut))
                .filter(|i| !i.is_null())
                .collect();
            json!({
                "name": text(a.pointer("/labels/alertname"), cut),
                "severity": text(a.pointer("/labels/severity"), cut),
                "instance": instance_text(a.pointer("/labels/instance"), cut),
                "hostname": text(a.pointer("/labels/hostname"), cut),
                "device": text(a.pointer("/labels/device"), cut),
                "since": when(a.get("startsAt")),
                "state": match a.pointer("/status/state").and_then(Value::as_str) {
                    Some("active") => "active",
                    Some("suppressed") => "suppressed",
                    _ => "unprocessed",
                },
                "silencedBy": silenced,
            })
        })
        .collect()
}

fn silence_list(v: &Value, cut: &mut Cut) -> Vec<Value> {
    let all = v.as_array().map_or(&[][..], Vec::as_slice);
    if all.len() > MAX_SILENCES {
        cut.count("silences past the first 200");
        cut.mark("silences");
    }
    all.iter()
        .take(MAX_SILENCES)
        .map(|s| {
            let raw = s
                .get("matchers")
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            if raw.len() > MAX_MATCHERS {
                cut.mark("silences");
            }
            let matchers: Vec<Value> = raw
                .iter()
                .take(MAX_MATCHERS)
                .map(|m| {
                    // A matcher that was cut or stopped cannot be read as written.
                    let long = m
                        .get("value")
                        .and_then(Value::as_str)
                        .is_some_and(|v| v.chars().count() > TEXT);
                    let value = text(m.get("value"), cut);
                    let name = word(m.get("name"), cut);
                    if long || value.is_null() || name.is_null() {
                        cut.mark("silences");
                    }
                    json!({
                        "name": name,
                        "value": value,
                        "regex": matches!(m.get("isRegex"), Some(Value::Bool(true))),
                        "equal": !matches!(m.get("isEqual"), Some(Value::Bool(false))),
                    })
                })
                .collect();
            json!({
                "id": word(s.get("id"), cut),
                "state": match s.pointer("/status/state").and_then(Value::as_str) {
                    Some("active") => "active",
                    Some("pending") => "pending",
                    _ => "expired",
                },
                "startsAt": when(s.get("startsAt")),
                "endsAt": when(s.get("endsAt")),
                "by": text(s.get("createdBy"), cut),
                "matchers": matchers,
            })
        })
        .collect()
}
