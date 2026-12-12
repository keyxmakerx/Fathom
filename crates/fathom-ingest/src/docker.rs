//! The Docker front end: `docker ps --format json` output and compose files in,
//! containers with their networks and published ports out (MOD-8, ADR-0058).
//!
//! # An allowlist, not a gate over a dictionary
//!
//! Every other front end binds statements through the dictionary and lets the
//! gate destroy what looks secret. A compose file keeps passwords in
//! `environment`, and a real image takes a 16-character one, so this reader
//! goes the other way: **it reads three things and destroys the rest unread.**
//!
//! * `docker ps`: `Names`, `Ports`, `Networks`.
//! * compose: `container_name`, `ports`, `networks` and `network_mode` under a
//!   service; `name`, `driver`, `external` and `ipam.config[].subnet|gateway`
//!   under a top-level network; the top-level `name:`.
//!
//! Everything else is counted by label (`environment`, `labels`, `command`,
//! `other`) and never leaves this module: not the values, and for
//! `environment` not the variable names either, because `Container` has no
//! field for them (ADR-0058 decision 5). A name that survives the allowlist and
//! still [`looks_like_credential`] is dropped and counted too. Nothing echoes
//! pasted text into a message without that same check.
//!
//! # Docker's own facts, read 2026-12-11
//!
//! * `docker ps` prints ports through `DisplayablePorts`
//!   (docker/cli `cli/command/formatter/container.go`, raw.githubusercontent.com
//!   master, read 2026-12-11): consecutive ports with the same host and
//!   container number are grouped (`0.0.0.0:8000-8002->8000-8002/tcp`), a port
//!   whose host number differs is printed alone (`0.0.0.0:8080->80/tcp`), an
//!   IPv6 bind is `[::]:8096->8096/tcp` (older clients printed `:::8096->8096/tcp`),
//!   and a port that is exposed but not published is printed bare
//!   (`9988/tcp`).
//! * Compose (compose-spec `spec.md` and `container_spec.md`, raw.githubusercontent.com
//!   main, read 2026-12-11): `ports` short syntax is
//!   `[HOST:]CONTAINER[/PROTOCOL]` with `HOST` = `[IP:](port | range)`, an IPv6
//!   address may be bracketed, a lone container port lets the runtime pick the
//!   host port, and the protocol defaults to `tcp`; the long syntax is
//!   `target`, `published`, `host_ip`, `protocol`. A top-level network's `name:`
//!   "is used as is and is not scoped with the project name". A service with no
//!   `networks` joins the implicit `default` network. `network_mode` is `none`,
//!   `host`, `service:NAME` or `container:NAME`, and then `networks` is not
//!   allowed. `ipam.config` carries `subnet` and `gateway`.
//!
//! # What this reader says it does not do
//!
//! * YAML anchors (`&x`), aliases (`*x`) and merge keys (`<<:`) are **not
//!   followed.** Each one met is listed, because what it brings in (often
//!   `networks` or `ports`) is not read.
//! * `${VAR}` interpolation is not expanded. A port or name written with one is
//!   skipped and listed, not guessed.
//! * Only the first YAML document is read, only one-key-per-line block style
//!   plus flow collections, and no `?` complex keys.
//! * IPv6 subnets, gateways and specific IPv6 binds are listed and not kept
//!   (ADR-0058 decision 8: IPv4 first).
//! * A port range wider than [`MAX_RANGE`] is listed, not expanded.
//!
//! The JSON and the YAML readers are hand-written, depth-capped and lenient (a
//! bad line is listed and the rest still read). This crate has no external
//! dependencies and keeps it so.

use std::collections::{BTreeMap, BTreeSet};

use crate::redact::{is_unsafe_char, looks_like_credential};
use crate::{MAX_PASTE_BYTES, MAX_PASTE_LINES};
use fathom_canon::outside::{self, Fractions, Options};
use fathom_canon::Json;
use fathom_ir::scalar::{IpAddr, L4Port, Scalar};

/// Nesting deeper than this is not read, in both the JSON and the YAML readers.
pub const MAX_DEPTH: usize = 40;
/// A port range wider than this is listed rather than expanded one port at a time.
pub const MAX_RANGE: usize = 256;
/// Most entries kept in [`DockerRead::skipped`] and [`DockerRead::notes`] each.
const MAX_NOTES: usize = 200;
/// Most nodes a value tree may hold before the reader stops growing it.
const MAX_NODES: usize = 400_000;
/// The longest piece of pasted text a message may repeat.
const ECHO: usize = 48;
/// The longest a flow collection or quoted value may run on over continuation lines. Compose
/// values are short; this bounds the work a hostile paste can ask for.
const MAX_CONTINUATION: usize = 64 * 1024;

// ---------------------------------------------------------------------------
// The result

/// Where the containers came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockerSource {
    /// `docker ps --format json`: what is running.
    Ps,
    /// A compose file: what is declared.
    Compose,
}

impl DockerSource {
    pub fn word(self) -> &'static str {
        match self {
            DockerSource::Ps => "ps",
            DockerSource::Compose => "compose",
        }
    }
}

/// One published port, as `docker run -p` states it (ADR-0058 decision 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerPort {
    /// `tcp`, `udp` or `sctp`.
    pub protocol: String,
    pub container_port: u16,
    /// Absent: Docker chooses the host port.
    pub host_port: Option<u16>,
    /// An IPv4 bind. Absent: the daemon's default (every host address).
    pub host_address: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerContainer {
    pub name: String,
    /// Network names, in the order read.
    pub networks: Vec<String>,
    pub ports: Vec<DockerPort>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerNetwork {
    pub name: String,
    /// One of the schema's seven: bridge, host, none, macvlan, ipvlan, overlay, other.
    pub driver: String,
    /// The paste did not say; `bridge` is Docker's default and is a guess.
    pub driver_assumed: bool,
    pub subnets: Vec<String>,
    pub gateways: Vec<String>,
}

/// Values the reader destroyed unread, by label.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Destroyed {
    pub environment: u32,
    pub labels: u32,
    pub command: u32,
    pub other: u32,
    /// Names the reader would have kept, dropped because they look like a credential.
    pub credential_names: u32,
}

impl Destroyed {
    pub fn total(&self) -> u32 {
        self.environment + self.labels + self.command + self.other + self.credential_names
    }
}

/// Something left out, or kept on an assumption, and why. Never carries pasted
/// text that looks like a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerNote {
    pub what: String,
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerRead {
    pub source: DockerSource,
    pub containers: Vec<DockerContainer>,
    pub networks: Vec<DockerNetwork>,
    pub destroyed: Destroyed,
    /// Left out: the item is not in `containers` or `networks`.
    pub skipped: Vec<DockerNote>,
    /// Kept on an assumption the person should see.
    pub notes: Vec<DockerNote>,
    /// Ports exposed but not published, counted and left out.
    pub exposed_only: u32,
}

// ---------------------------------------------------------------------------
// Detection

/// Does this paste look like `docker ps --format json` output or a compose
/// file? Exact enough to run before platform detection: a JSON object with a
/// `Names` or a `services` key, or a YAML line that is exactly `services:`.
pub fn looks_like_docker(paste: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(paste) else {
        return false;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first = text.trim_start();
    if first.starts_with('{') || first.starts_with('[') {
        return first_json(first).is_some_and(|v| is_docker_root(&v));
    }
    text.lines().take(MAX_PASTE_LINES).any(|l| {
        let l = strip_comment(l).trim_end();
        l == "services:"
    })
}

fn is_docker_root(v: &Yv) -> bool {
    match v {
        Yv::Map(m) => m.iter().any(|(k, _)| k == "Names" || k == "services"),
        Yv::Seq(s) => s.first().is_some_and(is_docker_root),
        _ => false,
    }
}

/// What [`read_docker`] refuses, decided before anything is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockerRefusal {
    /// Not UTF-8; the offset of the first bad byte.
    Undecodable {
        offset: usize,
    },
    TooLarge {
        bytes: usize,
        lines: usize,
    },
    /// Neither `docker ps` JSON lines nor a compose file.
    NotDocker,
}

/// Reads a paste. Refuses what is too large, not UTF-8, or neither shape.
pub fn read_docker(paste: &[u8]) -> Result<DockerRead, DockerRefusal> {
    let text = std::str::from_utf8(paste).map_err(|e| DockerRefusal::Undecodable {
        offset: e.valid_up_to(),
    })?;
    let lines = text.lines().count();
    if paste.len() > MAX_PASTE_BYTES || lines > MAX_PASTE_LINES {
        return Err(DockerRefusal::TooLarge {
            bytes: paste.len(),
            lines,
        });
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut acc = Acc::default();
    let trimmed = text.trim_start();
    let roots: Vec<Yv> = if trimmed.starts_with('{') || trimmed.starts_with('[') {
        json_stream(trimmed, &mut acc)
    } else {
        let (root, warns) = Yaml::parse(text);
        for w in warns {
            acc.skip(w.0, w.1);
        }
        root.into_iter().collect()
    };

    let mut source: Option<DockerSource> = None;
    for root in &roots {
        read_root(root, &mut acc, &mut source);
    }
    let Some(source) = source else {
        return Err(DockerRefusal::NotDocker);
    };
    Ok(acc.finish(source))
}

// ---------------------------------------------------------------------------
// Accumulator

#[derive(Default)]
struct Acc {
    containers: Vec<DockerContainer>,
    networks: BTreeMap<String, DockerNetwork>,
    network_order: Vec<String>,
    destroyed: Destroyed,
    skipped: Vec<DockerNote>,
    notes: Vec<DockerNote>,
    seen_notes: BTreeSet<(bool, String, String)>,
    dropped_notes: u32,
    exposed_only: u32,
}

impl Acc {
    fn skip(&mut self, what: impl Into<String>, why: impl Into<String>) {
        self.push_note(true, what.into(), why.into());
    }

    fn note(&mut self, what: impl Into<String>, why: impl Into<String>) {
        self.push_note(false, what.into(), why.into());
    }

    fn push_note(&mut self, skipped: bool, what: String, why: String) {
        if !self.seen_notes.insert((skipped, what.clone(), why.clone())) {
            return;
        }
        let list = if skipped {
            &mut self.skipped
        } else {
            &mut self.notes
        };
        if list.len() >= MAX_NOTES {
            self.dropped_notes += 1;
            return;
        }
        list.push(DockerNote { what, why });
    }

    fn network(&mut self, net: DockerNetwork) {
        if let Some(existing) = self.networks.get_mut(&net.name) {
            // The richer record wins: a compose declaration over a bare mention.
            if existing.driver_assumed && !net.driver_assumed {
                existing.driver = net.driver;
                existing.driver_assumed = false;
            }
            for s in net.subnets {
                if !existing.subnets.contains(&s) {
                    existing.subnets.push(s);
                }
            }
            for g in net.gateways {
                if !existing.gateways.contains(&g) {
                    existing.gateways.push(g);
                }
            }
            return;
        }
        self.network_order.push(net.name.clone());
        self.networks.insert(net.name.clone(), net);
    }

    /// A network named only because a container is on it.
    fn mention_network(&mut self, name: &str) {
        if self.networks.contains_key(name) {
            return;
        }
        let (driver, assumed) = match name {
            "bridge" | "host" | "none" => (name.to_owned(), false),
            _ => ("bridge".to_owned(), true),
        };
        self.network(DockerNetwork {
            name: name.to_owned(),
            driver,
            driver_assumed: assumed,
            subnets: Vec::new(),
            gateways: Vec::new(),
        });
    }

    fn container(&mut self, c: DockerContainer) {
        if self.containers.iter().any(|x| x.name == c.name) {
            self.skip(
                format!("container {}", echo_name(&c.name)),
                "a container of that name was already read from this paste",
            );
            return;
        }
        self.containers.push(c);
    }

    fn finish(mut self, source: DockerSource) -> DockerRead {
        // The last gate: any name still standing that looks like a credential goes.
        let mut kept = Vec::new();
        for c in std::mem::take(&mut self.containers) {
            if !echo_safe(&c.name) || !docker_name(&c.name) {
                self.destroyed.credential_names += 1;
                self.skip(
                    "a container",
                    "its name was not one word or looked like a credential, so it was dropped with its ports",
                );
                continue;
            }
            kept.push(c);
        }
        let mut nets: Vec<DockerNetwork> = Vec::new();
        let order = std::mem::take(&mut self.network_order);
        let mut map = std::mem::take(&mut self.networks);
        let mut dropped_nets: BTreeSet<String> = BTreeSet::new();
        for name in order {
            let Some(n) = map.remove(&name) else { continue };
            if !echo_safe(&n.name) || !docker_name(&n.name) {
                self.destroyed.credential_names += 1;
                dropped_nets.insert(n.name);
                self.skip(
                    "a network",
                    "its name was not one word or looked like a credential, so it was dropped",
                );
                continue;
            }
            nets.push(n);
        }
        for c in &mut kept {
            c.networks.retain(|n| !dropped_nets.contains(n));
        }
        if self.dropped_notes > 0 {
            let n = self.dropped_notes;
            self.skipped.push(DockerNote {
                what: format!("{n} more"),
                why: "the list is capped; the rest are counted nowhere else".to_owned(),
            });
        }
        DockerRead {
            source,
            containers: kept,
            networks: nets,
            destroyed: self.destroyed,
            skipped: self.skipped,
            notes: self.notes,
            exposed_only: self.exposed_only,
        }
    }
}

/// Pasted text a message may repeat: short, and not credential-shaped.
/// A port as written, echoed only when it is made of what a port spec is made of (digits, `.`,
/// `:`, `-`, `[`, `]`, and a `/tcp`, `/udp` or `/sctp` at the end); else "a port". A skipped
/// note never quotes other pasted text: only names that are kept, through [`echo`].
fn echo_port(s: &str) -> String {
    let body = ["/tcp", "/udp", "/sctp"]
        .iter()
        .find_map(|p| s.strip_suffix(p))
        .unwrap_or(s);
    let shaped = !body.is_empty()
        && body
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ':' | '-' | '[' | ']'));
    if shaped {
        echo(s)
    } else {
        "a port".to_owned()
    }
}

fn echo(s: &str) -> String {
    if !echo_safe(s) {
        return "(a value)".to_owned();
    }
    let mut out: String = s.chars().take(ECHO).collect();
    if s.chars().count() > ECHO {
        out.push('…');
    }
    out
}

/// A name is kept, or a value echoed, only when it is one word: no whitespace, no control,
/// invisible or bidi-override character (`is_unsafe_char`, the one list; U+202E would reverse
/// the text after it where a note is shown), no line run into it (a typo such as an unclosed
/// quote or bracket can run several lines together, and those lines may be `environment`), no
/// `=` (a `KEY=value` pair), and nothing the gate's one detector calls a credential. The
/// detector does not know every variable name (`WEBPASSWORD`, `PGPASSWORD`), so the shape
/// test comes first.
/// A name Docker would take: the compose-spec schema's pattern for service, network and volume
/// keys, `^[a-zA-Z0-9._-]+$` (compose-go `schema/compose-spec.json`, read 2026-12-12), which
/// also holds every `container_name` Compose takes (`[a-zA-Z0-9][a-zA-Z0-9_.-]+`) and moby's
/// `RestrictedNamePattern` (`daemon/names/names.go`, read 2026-12-12). A network's `name:` has
/// no pattern in the spec; it is held to the same one here, so anything else is dropped and
/// counted rather than kept. A text Docker would refuse was never a name, so it never arrives.
fn docker_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// A name as a note shows it: only one Docker would take, through [`echo`]; else "(a value)".
fn echo_name(s: &str) -> String {
    if docker_name(s) {
        echo(s)
    } else {
        "(a value)".to_owned()
    }
}

fn echo_safe(s: &str) -> bool {
    !s.chars()
        .any(|c| c.is_whitespace() || is_unsafe_char(c) || c == '=')
        && !looks_like_credential(s)
}

// ---------------------------------------------------------------------------
// The value tree both readers build

#[derive(Debug, Clone, PartialEq)]
enum Yv {
    Null,
    Str(String),
    Seq(Vec<Yv>),
    Map(Vec<(String, Yv)>),
    /// `*name`: not followed.
    Alias(String),
}

impl Yv {
    fn get(&self, key: &str) -> Option<&Yv> {
        match self {
            Yv::Map(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Yv::Str(s) => Some(s),
            _ => None,
        }
    }

    /// How many values this key held, for the counts: a collection's items, else one.
    fn weight(&self) -> u32 {
        let n = match self {
            Yv::Seq(s) => s.len(),
            Yv::Map(m) => m.len(),
            _ => 1,
        };
        n.max(1).min(u32::MAX as usize) as u32
    }
}

fn is_true(v: Option<&Yv>) -> bool {
    v.and_then(Yv::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("true"))
}

fn has_interp(s: &str) -> bool {
    s.contains('$')
}

// ---------------------------------------------------------------------------
// Roots: which shape is this value?

fn read_root(root: &Yv, acc: &mut Acc, source: &mut Option<DockerSource>) {
    match root {
        Yv::Seq(items) => {
            for i in items {
                read_root(i, acc, source);
            }
        }
        Yv::Map(_) if root.get("Names").is_some() => {
            source.get_or_insert(DockerSource::Ps);
            read_ps_record(root, acc);
        }
        Yv::Map(_) if root.get("services").is_some() => {
            if *source == Some(DockerSource::Ps) {
                acc.skip(
                    "a compose file",
                    "it came after docker ps lines; paste one kind at a time",
                );
                return;
            }
            source.get_or_insert(DockerSource::Compose);
            read_compose(root, acc);
        }
        _ => acc.skip(
            "a value",
            "it is neither a docker ps line nor a compose file",
        ),
    }
}

// ---------------------------------------------------------------------------
// docker ps

fn read_ps_record(rec: &Yv, acc: &mut Acc) {
    let Yv::Map(entries) = rec else { return };
    let mut names = String::new();
    let mut ports = String::new();
    let mut networks = String::new();
    for (k, v) in entries {
        match k.as_str() {
            "Names" => names = joined(v),
            "Ports" => ports = joined(v),
            "Networks" => networks = joined(v),
            "Labels" => {
                let text = joined(v);
                let n = text.split(',').filter(|p| !p.trim().is_empty()).count();
                acc.destroyed.labels += n.min(u32::MAX as usize) as u32;
            }
            "Command" => {
                if !joined(v).trim().is_empty() {
                    acc.destroyed.command += 1;
                }
            }
            _ => acc.destroyed.other += 1,
        }
    }
    // `Names` is a comma list; a legacy link adds `other/name` entries.
    let Some(name) = names
        .split(',')
        .map(str::trim)
        .find(|n| !n.is_empty() && !n.contains('/'))
    else {
        acc.skip(
            "a docker ps line",
            "it has no container name this reader can use",
        );
        return;
    };
    let name = name.trim_start_matches('/').to_owned();

    let mut out = DockerContainer {
        name,
        networks: Vec::new(),
        ports: Vec::new(),
    };
    for n in networks.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if !out.networks.iter().any(|x| x == n) {
            out.networks.push(n.to_owned());
        }
    }
    let label = format!("container {}", echo_name(&out.name));
    for entry in ports.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match ps_port(entry) {
            PsPort::Published(list) => {
                for p in list {
                    push_port(&mut out.ports, p);
                }
            }
            PsPort::Exposed(n) => acc.exposed_only += n,
            PsPort::Skip(why) => acc.skip(format!("{label}: port {}", echo_port(entry)), why),
        }
    }
    for n in &out.networks {
        acc.mention_network(n);
    }
    acc.container(out);
}

fn joined(v: &Yv) -> String {
    match v {
        Yv::Str(s) => s.clone(),
        Yv::Seq(items) => items
            .iter()
            .filter_map(Yv::as_str)
            .collect::<Vec<_>>()
            .join(","),
        _ => String::new(),
    }
}

fn push_port(list: &mut Vec<DockerPort>, p: DockerPort) {
    if !list.contains(&p) {
        list.push(p);
    }
}

enum PsPort {
    Published(Vec<DockerPort>),
    Exposed(u32),
    Skip(&'static str),
}

/// One entry of `DisplayablePorts`: `IP:HOST[-END]->CONT[-END]/proto`, or a bare `CONT[-END]/proto`.
fn ps_port(entry: &str) -> PsPort {
    let (mapping, proto) = split_proto(entry);
    let Some(proto) = proto else {
        return PsPort::Skip("its protocol is not tcp, udp or sctp");
    };
    let Some((left, right)) = mapping.split_once("->") else {
        return match port_range(mapping) {
            Some((a, b)) => PsPort::Exposed(u32::from(b - a) + 1),
            None => PsPort::Skip("not a port Docker prints"),
        };
    };
    let Some((c_first, c_last)) = port_range(right) else {
        return PsPort::Skip("the container side is not a port or range");
    };
    // The host side is `ip:ports`; an IPv6 ip is `[::]` (or bare `::` in older clients).
    let (ip, host) = match left.rsplit_once(':') {
        Some((ip, host)) => (Some(ip), host),
        None => (None, left),
    };
    let Some((h_first, h_last)) = port_range(host) else {
        return PsPort::Skip("the host side is not a port or range");
    };
    if h_last - h_first != c_last - c_first {
        return PsPort::Skip("the host and container ranges differ in length");
    }
    let address = match bind_address(ip.unwrap_or("")) {
        Ok(a) => a,
        Err(why) => return PsPort::Skip(why),
    };
    let width = usize::from(c_last - c_first) + 1;
    if width > MAX_RANGE {
        return PsPort::Skip("the range is too wide to list one port at a time");
    }
    let ports = (0..width)
        .filter_map(|i| {
            let i = u16::try_from(i).ok()?;
            Some(DockerPort {
                protocol: proto.to_owned(),
                container_port: c_first + i,
                host_port: Some(h_first + i),
                host_address: address.clone(),
            })
        })
        .collect();
    PsPort::Published(ports)
}

/// `80/tcp` to (`80`, tcp); no suffix is tcp; an unknown protocol is `None`.
fn split_proto(s: &str) -> (&str, Option<&'static str>) {
    match s.rsplit_once('/') {
        None => (s, Some("tcp")),
        Some((body, p)) => (
            body,
            match p.to_ascii_lowercase().as_str() {
                "tcp" => Some("tcp"),
                "udp" => Some("udp"),
                "sctp" => Some("sctp"),
                _ => None,
            },
        ),
    }
}

/// `80` or `80-90`, ports 1 to 65535, first not after last.
fn port_range(s: &str) -> Option<(u16, u16)> {
    let s = s.trim();
    let (a, b) = match s.split_once('-') {
        Some((a, b)) => (port(a)?, port(b)?),
        None => {
            let p = port(s)?;
            (p, p)
        }
    };
    (a <= b).then_some((a, b))
}

/// A port Docker can publish: the schema's own `L4Port` grammar, without 0.
fn port(s: &str) -> Option<u16> {
    L4Port::parse(s).ok().map(|p| p.0).filter(|p| *p != 0)
}

/// A bind address as the daemon default (`None`), a specific IPv4, or why not.
/// `0.0.0.0`, `::` and `[::]` all mean "every address": the daemon's default.
fn bind_address(ip: &str) -> Result<Option<String>, &'static str> {
    let ip = ip.trim().trim_start_matches('[').trim_end_matches(']');
    if ip.is_empty() || ip == "0.0.0.0" || ip == "::" {
        return Ok(None);
    }
    if ip.contains(':') {
        return Err("a specific IPv6 bind is not recorded yet (IPv4 first, ADR-0058 decision 8)");
    }
    if is_ipv4(ip) {
        Ok(Some(ip.to_owned()))
    } else {
        Err("the bind address is not an IPv4 address")
    }
}

/// The schema's own `IpAddr` grammar, IPv4 only (ADR-0058 decision 8).
fn is_ipv4(s: &str) -> bool {
    IpAddr::parse(s).is_ok_and(|a| a.0.is_ipv4())
}

// ---------------------------------------------------------------------------
// compose

/// The service keys whose items are counted under a label and never read.
fn service_label(key: &str) -> Option<Label> {
    match key {
        "environment" => Some(Label::Environment),
        "labels" => Some(Label::Labels),
        "command" | "entrypoint" => Some(Label::Command),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Label {
    Environment,
    Labels,
    Command,
    Other,
}

fn count(acc: &mut Acc, label: Label, n: u32) {
    match label {
        Label::Environment => acc.destroyed.environment += n,
        Label::Labels => acc.destroyed.labels += n,
        Label::Command => acc.destroyed.command += n,
        Label::Other => acc.destroyed.other += n,
    }
}

/// A compose network key resolved to the name Docker will give it.
enum NetName {
    Named(String),
    Unusable(String),
}

fn read_compose(root: &Yv, acc: &mut Acc) {
    let Yv::Map(top) = root else { return };

    // The project name, when the file gives one.
    let project = match root.get("name").and_then(Yv::as_str) {
        Some(p) if !has_interp(p) && !p.is_empty() => Some(p.to_owned()),
        Some(_) => {
            acc.skip(
                "the project name",
                "it is written with ${…} interpolation, which is not expanded",
            );
            None
        }
        None => None,
    };

    let mut keys: BTreeMap<String, NetName> = BTreeMap::new();
    let mut unscoped_note = false;
    for (k, v) in top {
        match k.as_str() {
            "services" | "name" => {}
            "networks" => {
                let Yv::Map(nets) = v else {
                    if !matches!(v, Yv::Null) {
                        acc.skip("networks", "it is not a map of networks");
                    }
                    continue;
                };
                for (key, def) in nets {
                    let resolved =
                        read_top_network(key, def, project.as_deref(), acc, &mut unscoped_note);
                    keys.insert(key.clone(), resolved);
                }
            }
            _ => count(acc, Label::Other, v.weight()),
        }
    }

    let implicit_default = project.as_ref().map(|p| format!("{p}_default"));
    let Some(Yv::Map(services)) = root.get("services") else {
        acc.skip("services", "it is not a map of services");
        return;
    };
    let mut default_unattached = 0u32;
    let mut unnamed = 0u32;
    for (svc, def) in services {
        // Not a map: often a service's `environment:` dedented to service level, so the key is
        // a variable's name (`PGPASSWORD`), and a name never leaves (module doc). Not echoed.
        let Yv::Map(fields) = def else {
            acc.skip("a service", "it is not a map of settings");
            continue;
        };
        let mut c = DockerContainer {
            name: svc.clone(),
            networks: Vec::new(),
            ports: Vec::new(),
        };
        let label = format!("service {}", echo_name(svc));
        let mut network_mode: Option<&str> = None;
        let mut declared: Option<&Yv> = None;
        for (k, v) in fields {
            match k.as_str() {
                "container_name" => match v.as_str() {
                    Some(n) if !n.is_empty() && !has_interp(n) => c.name = n.to_owned(),
                    _ => acc.note(
                        label.clone(),
                        "container_name is not a plain name here, so the service name is used",
                    ),
                },
                "ports" => read_compose_ports(v, &mut c, &label, acc),
                "expose" => {
                    let mut n = 0u32;
                    if let Yv::Seq(items) = v {
                        for i in items {
                            let w = i
                                .as_str()
                                .map(|s| split_proto(s).0)
                                .and_then(port_range)
                                .map_or(1, |(a, b)| u32::from(b - a) + 1);
                            n += w;
                        }
                    }
                    acc.exposed_only += n;
                }
                "networks" => declared = Some(v),
                "network_mode" => network_mode = v.as_str().or(Some("")),
                "<<" => acc.skip(
                    format!("{label}: a merge key (<<)"),
                    "merge keys are not followed, so what it brings in is not read",
                ),
                "extends" => {
                    acc.skip(
                        format!("{label}: extends"),
                        "extends is not followed, so what it brings in is not read",
                    );
                    count(acc, Label::Other, v.weight());
                }
                other => {
                    let w = v.weight();
                    if let Yv::Alias(_) = v {
                        acc.skip(
                            format!("{label}: a setting given as an alias"),
                            "aliases are not followed, so it is not read",
                        );
                    }
                    // A command is one value however many words it has.
                    match service_label(other) {
                        Some(Label::Command) => count(acc, Label::Command, 1),
                        Some(l) => count(acc, l, w),
                        None => count(acc, Label::Other, w),
                    }
                }
            }
        }

        match network_mode {
            Some(mode) if !mode.is_empty() => {
                let why = match mode {
                    "host" => {
                        "network_mode host: the container uses the host's own network".to_owned()
                    }
                    "none" => "network_mode none: the container has no network".to_owned(),
                    m if m.starts_with("service:") || m.starts_with("container:") => {
                        "network_mode shares another container's network".to_owned()
                    }
                    _ => "network_mode is not one this reader knows".to_owned(),
                };
                acc.note(format!("{label}: not attached to a network"), why);
                if declared.is_some() {
                    count(acc, Label::Other, declared.map_or(0, Yv::weight));
                }
            }
            _ => {
                let refs: Vec<&str> = match declared {
                    Some(Yv::Seq(items)) => items.iter().filter_map(Yv::as_str).collect(),
                    Some(Yv::Map(m)) => {
                        // Per-network settings (aliases, ipv4_address) are not read.
                        for (_, v) in m {
                            if matches!(v, Yv::Map(_)) {
                                count(acc, Label::Other, v.weight());
                            }
                        }
                        m.iter().map(|(k, _)| k.as_str()).collect()
                    }
                    Some(Yv::Alias(_)) => {
                        acc.skip(
                            format!("{label}: networks given as an alias"),
                            "aliases are not followed, so its networks are not read",
                        );
                        Vec::new()
                    }
                    _ => Vec::new(),
                };
                if refs.is_empty() && !matches!(declared, Some(Yv::Alias(_))) {
                    // The implicit default network (compose-spec container_spec.md).
                    match &implicit_default {
                        Some(name) => {
                            c.networks.push(name.clone());
                            acc.network(DockerNetwork {
                                name: name.clone(),
                                driver: "bridge".to_owned(),
                                driver_assumed: true,
                                subnets: Vec::new(),
                                gateways: Vec::new(),
                            });
                        }
                        None => default_unattached += 1,
                    }
                }
                for key in refs {
                    let name = match keys.get(key) {
                        Some(NetName::Named(n)) => n.clone(),
                        Some(NetName::Unusable(why)) => {
                            acc.skip(format!("{label}: a network"), why.clone());
                            continue;
                        }
                        None if key == "default" => match &implicit_default {
                            Some(n) => n.clone(),
                            None => {
                                default_unattached += 1;
                                continue;
                            }
                        },
                        None => {
                            acc.note(
                                format!("{label}: network {}", echo_name(key)),
                                "it is not declared under networks in this file; named as written",
                            );
                            key.to_owned()
                        }
                    };
                    if !c.networks.contains(&name) {
                        acc.mention_network(&name);
                        c.networks.push(name);
                    }
                }
            }
        }
        if c.name == *svc && fields.iter().all(|(k, _)| k != "container_name") {
            unnamed += 1;
        }
        acc.container(c);
    }
    if default_unattached > 0 {
        acc.note(
            format!("{default_unattached} service(s) with no networks"),
            "they join the project's default network, which is named after the project, and this file gives no project name; left unattached",
        );
    }
    if unnamed > 0 {
        acc.note(
            format!("{unnamed} service(s) with no container_name"),
            "named by their service; Compose names the running container after the project too",
        );
    }
}

fn read_top_network(
    key: &str,
    def: &Yv,
    project: Option<&str>,
    acc: &mut Acc,
    unscoped_note: &mut bool,
) -> NetName {
    let fields: &[(String, Yv)] = match def {
        Yv::Map(m) => m,
        _ => &[],
    };
    let mut name: Option<String> = None;
    let mut interp = false;
    let mut external = false;
    // The name and `external` first: what a note quotes is the name kept, which `name:` can
    // change, and the key is not quoted when it is not the name kept.
    for (k, v) in fields {
        match k.as_str() {
            "name" => match v.as_str() {
                Some(n) if has_interp(n) => interp = true,
                Some(n) if !n.is_empty() => name = Some(n.to_owned()),
                _ => {}
            },
            "external" => match v {
                // `external: {name: x}` is the older form.
                Yv::Map(_) => {
                    external = true;
                    if let Some(n) = v.get("name").and_then(Yv::as_str) {
                        if has_interp(n) {
                            interp = true;
                        } else if name.is_none() {
                            name = Some(n.to_owned());
                        }
                    }
                }
                other => external = is_true(Some(other)),
            },
            _ => {}
        }
    }
    let kept = match (&name, external, project) {
        (Some(n), _, _) => n.clone(),
        (None, true, _) | (None, false, None) => key.to_owned(),
        (None, false, Some(p)) => format!("{p}_{key}"),
    };
    let label = if interp {
        "a network".to_owned()
    } else {
        format!("network {}", echo_name(&kept))
    };
    let mut driver: Option<String> = None;
    let mut subnets = Vec::new();
    let mut gateways = Vec::new();
    for (k, v) in fields {
        match k.as_str() {
            "name" | "external" => {}
            "driver" => driver = v.as_str().map(str::to_owned),
            "ipam" => {
                if let Yv::Map(parts) = v {
                    for (pk, pv) in parts {
                        match (pk.as_str(), pv) {
                            ("config", Yv::Seq(cfg)) => {
                                for entry in cfg {
                                    read_ipam(entry, &label, &mut subnets, &mut gateways, acc);
                                }
                            }
                            _ => count(acc, Label::Other, pv.weight()),
                        }
                    }
                }
            }
            "<<" => acc.skip(
                format!("{label}: a merge key (<<)"),
                "merge keys are not followed, so what it brings in is not read",
            ),
            _ => count(acc, Label::Other, v.weight()),
        }
    }
    if interp {
        return NetName::Unusable(
            "its name is written with ${…} interpolation, which is not expanded".to_owned(),
        );
    }
    if name.is_none() && !external && project.is_none() && !*unscoped_note {
        *unscoped_note = true;
        acc.note(
            "network names",
            "this file gives no project name, so networks are named by their key; Docker adds the project's name in front",
        );
    }
    let resolved = kept;
    let (driver, assumed) = match driver.as_deref() {
        Some(d @ ("bridge" | "host" | "none" | "macvlan" | "ipvlan" | "overlay")) => {
            (d.to_owned(), false)
        }
        Some("") | None => ("bridge".to_owned(), true),
        Some(_) => ("other".to_owned(), false),
    };
    let (driver, assumed) = match resolved.as_str() {
        "host" | "none" if driver == "bridge" && assumed => (resolved.clone(), false),
        _ => (driver, assumed),
    };
    acc.network(DockerNetwork {
        name: resolved.clone(),
        driver,
        driver_assumed: assumed,
        subnets,
        gateways,
    });
    NetName::Named(resolved)
}

fn read_ipam(
    entry: &Yv,
    label: &str,
    subnets: &mut Vec<String>,
    gateways: &mut Vec<String>,
    acc: &mut Acc,
) {
    let Yv::Map(m) = entry else { return };
    for (k, v) in m {
        match k.as_str() {
            "subnet" | "gateway" => {
                let Some(text) = v.as_str() else { continue };
                let is_subnet = k == "subnet";
                if has_interp(text) {
                    acc.skip(
                        format!("{label}: {k}"),
                        "it is written with ${…} interpolation, which is not expanded",
                    );
                } else if text.contains(':') {
                    acc.skip(
                        format!("{label}: an IPv6 {k}"),
                        "IPv6 is not recorded yet (IPv4 first, ADR-0058 decision 8)",
                    );
                } else {
                    let ok = if is_subnet {
                        text.split_once('/').is_some_and(|(a, l)| {
                            is_ipv4(a) && l.parse::<u8>().is_ok_and(|l| l <= 32)
                        })
                    } else {
                        is_ipv4(text)
                    };
                    if !ok {
                        acc.skip(
                            format!("{label}: a {k}"),
                            "it is not an IPv4 address in the form Docker takes",
                        );
                    } else if is_subnet {
                        subnets.push(text.to_owned());
                    } else {
                        gateways.push(text.to_owned());
                    }
                }
            }
            _ => count(acc, Label::Other, v.weight()),
        }
    }
}

fn read_compose_ports(v: &Yv, c: &mut DockerContainer, label: &str, acc: &mut Acc) {
    let items = match v {
        Yv::Seq(items) => items.as_slice(),
        Yv::Alias(_) => {
            acc.skip(
                format!("{label}: ports given as an alias"),
                "aliases are not followed, so its ports are not read",
            );
            return;
        }
        Yv::Null => return,
        _ => {
            acc.skip(format!("{label}: ports"), "it is not a list of ports");
            return;
        }
    };
    for item in items {
        let result = match item {
            Yv::Str(s) => short_port(s),
            Yv::Map(_) => long_port(item, acc),
            Yv::Alias(_) => Err(PortProblem::Skip("an alias is not followed".to_owned())),
            _ => Err(PortProblem::Skip("not a port".to_owned())),
        };
        let shown = match item {
            Yv::Str(s) => echo_port(s),
            _ => "a long-form port".to_owned(),
        };
        match result {
            Ok((ports, assumption)) => {
                if let Some(a) = assumption {
                    acc.note(format!("{label}: port {shown}"), a);
                }
                for p in ports {
                    push_port(&mut c.ports, p);
                }
            }
            Err(PortProblem::Skip(why)) => acc.skip(format!("{label}: port {shown}"), why),
        }
    }
}

enum PortProblem {
    Skip(String),
}

type PortResult = Result<(Vec<DockerPort>, Option<String>), PortProblem>;

fn skip_port(why: &str) -> PortProblem {
    PortProblem::Skip(why.to_owned())
}

/// `[HOST_IP:][HOST:]CONTAINER[/PROTOCOL]`, each port a number or a range.
fn short_port(spec: &str) -> PortResult {
    let spec = spec.trim();
    if has_interp(spec) {
        return Err(skip_port(
            "it is written with ${…} interpolation, which is not expanded",
        ));
    }
    let (body, proto) = split_proto(spec);
    let Some(proto) = proto else {
        return Err(skip_port("its protocol is not tcp, udp or sctp"));
    };
    // Peel a bracketed IPv6 address off the front, else split from the right.
    let (ip, host, container): (&str, &str, &str) = if let Some(rest) = body.strip_prefix('[') {
        let Some((ip, after)) = rest.split_once(']') else {
            return Err(skip_port("an IPv6 address has no closing bracket"));
        };
        let Some(after) = after.strip_prefix(':') else {
            return Err(skip_port("nothing follows the bind address"));
        };
        match after.split_once(':') {
            Some((h, c)) => (ip, h, c),
            None => (ip, "", after),
        }
    } else {
        let colons = body.bytes().filter(|b| *b == b':').count();
        match colons {
            0 => ("", "", body),
            1 => {
                let (h, c) = body.split_once(':').unwrap_or(("", body));
                ("", h, c)
            }
            _ => {
                let mut it = body.rsplitn(3, ':');
                let c = it.next().unwrap_or("");
                let h = it.next().unwrap_or("");
                let ip = it.next().unwrap_or("");
                (ip, h, c)
            }
        }
    };
    ports_from(ip, host, container, proto)
}

fn ports_from(ip: &str, host: &str, container: &str, proto: &str) -> PortResult {
    let Some((c_first, c_last)) = port_range(container) else {
        return Err(skip_port("the container side is not a port or range"));
    };
    let address = bind_address(ip).map_err(skip_port)?;
    let c_width = usize::from(c_last - c_first) + 1;
    if c_width > MAX_RANGE {
        return Err(skip_port(
            "the range is too wide to list one port at a time",
        ));
    }
    let mut assumption = None;
    let hosts: Vec<Option<u16>> = if host.is_empty() {
        vec![None; c_width]
    } else {
        let Some((h_first, h_last)) = port_range(host) else {
            return Err(skip_port("the host side is not a port or range"));
        };
        let h_width = usize::from(h_last - h_first) + 1;
        if h_width == c_width {
            (0..c_width)
                .filter_map(|i| u16::try_from(i).ok().map(|i| Some(h_first + i)))
                .collect()
        } else if c_width == 1 {
            assumption =
                Some("Docker picks the host port from the range, so none is recorded".to_owned());
            vec![None]
        } else {
            return Err(skip_port("the host and container ranges differ in length"));
        }
    };
    let ports = hosts
        .into_iter()
        .enumerate()
        .filter_map(|(i, host_port)| {
            let i = u16::try_from(i).ok()?;
            Some(DockerPort {
                protocol: proto.to_owned(),
                container_port: c_first + i,
                host_port,
                host_address: address.clone(),
            })
        })
        .collect();
    Ok((ports, assumption))
}

/// The long form: `target`, `published`, `host_ip`, `protocol`. Other keys are counted.
fn long_port(item: &Yv, acc: &mut Acc) -> PortResult {
    let Yv::Map(fields) = item else {
        return Err(skip_port("not a port"));
    };
    let mut target = None;
    let mut published = None;
    let mut host_ip = None;
    let mut protocol = None;
    for (k, v) in fields {
        match k.as_str() {
            "target" => target = v.as_str(),
            "published" => published = v.as_str(),
            "host_ip" => host_ip = v.as_str(),
            "protocol" => protocol = v.as_str(),
            _ => acc.destroyed.other += 1,
        }
    }
    for t in [target, published, host_ip, protocol].into_iter().flatten() {
        if has_interp(t) {
            return Err(skip_port(
                "it is written with ${…} interpolation, which is not expanded",
            ));
        }
    }
    let Some(target) = target else {
        return Err(skip_port("it has no target"));
    };
    let (_, proto) = split_proto(protocol.unwrap_or("tcp"));
    let Some(proto) = proto else {
        return Err(skip_port("its protocol is not tcp, udp or sctp"));
    };
    ports_from(
        host_ip.unwrap_or(""),
        published.unwrap_or(""),
        target,
        proto,
    )
}

// ---------------------------------------------------------------------------
// JSON, through the one outside-JSON reader (`fathom_canon::outside`)

/// Duplicate keys, lone surrogates and control characters stay refused; a number with a
/// fraction (a compose file's `cpus: 0.5`) reads as null, because nothing here reads one.
const JSON_OPTIONS: Options = Options {
    max_depth: MAX_DEPTH,
    fractions: Fractions::AsNull,
};

fn json_value(text: &str) -> Result<Yv, &'static str> {
    outside::parse_with(text.as_bytes(), JSON_OPTIONS).map(yv_of)
}

/// The shared tree as this module's. A boolean or a number becomes its text, as YAML gives it.
fn yv_of(j: Json) -> Yv {
    match j {
        Json::Null | Json::Float(_) => Yv::Null,
        Json::Bool(b) => Yv::Str(if b { "true" } else { "false" }.to_owned()),
        Json::Int(i) => Yv::Str(i.to_string()),
        Json::Str(s) => Yv::Str(s),
        Json::Arr(items) => Yv::Seq(items.into_iter().map(yv_of).collect()),
        Json::Obj(m) => Yv::Map(m.into_iter().map(|(k, v)| (k, yv_of(v))).collect()),
    }
}

/// One JSON value (a compose file, an array), or `docker ps`'s one object per line. A line that
/// fails is listed and the rest are still read.
fn json_stream(text: &str, acc: &mut Acc) -> Vec<Yv> {
    if let Ok(v) = json_value(text) {
        return vec![v];
    }
    let mut out = Vec::new();
    let mut failures = 0;
    for (i, line) in text.lines().enumerate() {
        let line = line.trim().trim_end_matches(',');
        if line.is_empty() || line == "[" || line == "]" {
            continue;
        }
        match json_value(line) {
            Ok(v) => out.push(v),
            Err(why) => {
                failures += 1;
                acc.skip(format!("line {}", i + 1), format!("not valid JSON: {why}"));
                if failures >= 25 {
                    acc.skip("the rest of the paste", "too many lines that are not JSON");
                    break;
                }
            }
        }
    }
    out
}

/// The first JSON value of a paste: the whole text, else its first line.
fn first_json(text: &str) -> Option<Yv> {
    json_value(text).ok().or_else(|| {
        text.lines()
            .next()
            .and_then(|l| json_value(l.trim().trim_end_matches(',')).ok())
    })
}

// ---------------------------------------------------------------------------
// YAML: block maps and sequences, scalars, one-line flow collections, comments

struct Line {
    no: usize,
    indent: usize,
    /// Comment stripped and trimmed; empty for a blank or comment-only line.
    text: String,
}

struct Yaml<'a> {
    lines: Vec<Line>,
    raws: Vec<&'a str>,
    i: usize,
    warns: Vec<(String, String)>,
    nodes: usize,
}

impl<'a> Yaml<'a> {
    /// The first document's root, and what could not be read.
    fn parse(text: &'a str) -> (Option<Yv>, Vec<(String, String)>) {
        let mut raws: Vec<&str> = text.lines().collect();
        let mut warns = Vec::new();
        let mut lines = Vec::with_capacity(raws.len());
        let mut seen_content = false;
        let mut cut = None;
        for (n, raw) in raws.iter().enumerate() {
            let lead = raw.len() - raw.trim_start_matches(' ').len();
            let rest = raw.get(lead..).unwrap_or("");
            let tabbed = rest.starts_with('\t');
            let mut body = strip_comment(rest).trim().to_owned();
            if lead == 0 && (body == "---" || body.starts_with("--- ") || body == "...") {
                if body == "..." || seen_content {
                    cut = Some(n);
                    break;
                }
                body = body.strip_prefix("---").unwrap_or("").trim().to_owned();
            }
            if tabbed && !body.is_empty() {
                warns.push((
                    format!("line {}", n + 1),
                    "indented with a tab, which YAML does not allow".to_owned(),
                ));
                body.clear();
            }
            if !body.is_empty() {
                seen_content = true;
            }
            lines.push(Line {
                no: n + 1,
                indent: lead,
                text: body,
            });
        }
        if let Some(n) = cut {
            raws.truncate(n);
            warns.push((
                "a second YAML document".to_owned(),
                "only the first document is read".to_owned(),
            ));
        }
        let mut y = Yaml {
            lines,
            raws,
            i: 0,
            warns,
            nodes: 0,
        };
        y.skip_blank();
        let root = match y.lines.get(y.i) {
            None => None,
            Some(l) => {
                let indent = l.indent;
                Some(y.block(indent, 0))
            }
        };
        y.skip_blank();
        if let Some(l) = y.lines.get(y.i) {
            let no = l.no;
            let left = y
                .lines
                .iter()
                .skip(y.i)
                .filter(|l| !l.text.is_empty())
                .count();
            y.warns.push((
                format!("line {no}"),
                format!("{left} line(s) from here are not part of the structure the reader could follow"),
            ));
        }
        let mut warns = y.warns;
        if warns.len() > 30 {
            let extra = warns.len() - 30;
            warns.truncate(30);
            warns.push((format!("{extra} more lines"), "not understood".to_owned()));
        }
        (root, warns)
    }

    fn skip_blank(&mut self) {
        while self.lines.get(self.i).is_some_and(|l| l.text.is_empty()) {
            self.i += 1;
        }
    }

    fn warn(&mut self, line: usize, why: &str) {
        self.warns.push((format!("line {line}"), why.to_owned()));
    }

    /// A node whose first line is `self.i`, at `indent`.
    fn block(&mut self, indent: usize, depth: usize) -> Yv {
        self.nodes += 1;
        let Some(line) = self.lines.get(self.i) else {
            return Yv::Null;
        };
        let (no, text) = (line.no, line.text.clone());
        if depth > MAX_DEPTH || self.nodes > MAX_NODES {
            self.warn(
                no,
                "nested too deeply or too large; the rest of it is not read",
            );
            while self
                .lines
                .get(self.i)
                .is_some_and(|l| l.text.is_empty() || l.indent >= indent)
            {
                self.i += 1;
            }
            return Yv::Null;
        }
        if is_seq_item(&text) {
            self.seq(indent, depth)
        } else if find_key(&text).is_some() {
            self.map(indent, depth)
        } else {
            let at = self.i;
            self.value_after(&text, at, indent.saturating_sub(1), false, depth)
        }
    }

    fn seq(&mut self, n: usize, depth: usize) -> Yv {
        let mut items = Vec::new();
        loop {
            self.skip_blank();
            let Some(l) = self.lines.get(self.i) else {
                break;
            };
            if l.indent != n || !is_seq_item(&l.text) {
                break;
            }
            let content = l.text.get(1..).unwrap_or("").trim_start().to_owned();
            let gap = l.text.len() - 1 - l.text.get(1..).unwrap_or("").trim_start().len();
            let content_indent = n + 1 + gap;
            let at = self.i;
            if content.is_empty() {
                items.push(self.value_after("", at, n, false, depth + 1));
            } else {
                // The item's first line is read as if it began at its own column.
                if let Some(l) = self.lines.get_mut(at) {
                    l.indent = content_indent;
                    l.text = content;
                }
                items.push(self.block(content_indent, depth + 1));
            }
        }
        Yv::Seq(items)
    }

    fn map(&mut self, n: usize, depth: usize) -> Yv {
        let mut entries = Vec::new();
        loop {
            self.skip_blank();
            let Some(l) = self.lines.get(self.i) else {
                break;
            };
            if l.indent < n {
                break;
            }
            let (no, indent, text) = (l.no, l.indent, l.text.clone());
            if indent > n {
                self.warn(no, "unexpected indentation; the line is not read");
                self.i += 1;
                continue;
            }
            if is_seq_item(&text) {
                break;
            }
            let Some((key, rest)) = find_key(&text) else {
                self.warn(no, "not a `key: value` line; it is not read");
                self.i += 1;
                continue;
            };
            let at = self.i;
            let v = self.value_after(&rest, at, n, true, depth + 1);
            entries.push((key, v));
        }
        Yv::Map(entries)
    }

    /// The value written after `key:` or `-` on line `at`, or the block under it.
    /// Always leaves `self.i` past `at`.
    fn value_after(
        &mut self,
        rest: &str,
        at: usize,
        parent_indent: usize,
        same_indent_seq: bool,
        depth: usize,
    ) -> Yv {
        let rest = strip_props(rest);
        let no = self.lines.get(at).map_or(0, |l| l.no);
        self.i = at + 1;
        if rest.is_empty() {
            self.skip_blank();
            let Some(next) = self.lines.get(self.i) else {
                return Yv::Null;
            };
            let deeper = next.indent > parent_indent;
            let seq_here =
                same_indent_seq && next.indent == parent_indent && is_seq_item(&next.text);
            if deeper || seq_here {
                let ind = next.indent;
                return self.block(ind, depth + 1);
            }
            return Yv::Null;
        }
        let first = rest.chars().next().unwrap_or(' ');
        match first {
            '|' | '>' => {
                let mut body: Vec<&str> = Vec::new();
                while let Some(raw) = self.raws.get(self.i) {
                    let lead = raw.len() - raw.trim_start_matches(' ').len();
                    if raw.trim().is_empty() || lead > parent_indent {
                        body.push(raw.trim());
                        self.i += 1;
                    } else {
                        break;
                    }
                }
                Yv::Str(body.join("\n"))
            }
            '[' | '{' => {
                let mut acc = rest.to_owned();
                let mut scan = FlowScan::default();
                scan.feed(&acc);
                // A flow collection continues only on lines indented deeper than its key. A line
                // at or above that indent ends it, closed or not: a missing `]` must never pull
                // the next keys (often `environment`) into the value.
                while !scan.balanced() {
                    let Some(l) = self.lines.get(self.i) else {
                        break;
                    };
                    if !l.text.is_empty() {
                        // The closing bracket alone may sit at the key's own indent.
                        let closer = l.indent == parent_indent
                            && (l.text.starts_with(']') || l.text.starts_with('}'));
                        if (l.indent <= parent_indent && !closer) || acc.len() > MAX_CONTINUATION {
                            break;
                        }
                        acc.push(' ');
                        acc.push_str(&l.text);
                        scan.feed(" ");
                        scan.feed(&l.text);
                    }
                    self.i += 1;
                }
                if !scan.balanced() {
                    self.warn(no, "a flow collection is not closed; it is not read");
                    return Yv::Null;
                }
                let mut f = Flow::new(&acc);
                match f.value(0) {
                    Ok(v) => v,
                    Err(why) => {
                        self.warn(no, why);
                        Yv::Null
                    }
                }
            }
            '"' | '\'' => {
                let mut acc = rest.to_owned();
                let mut extra = 0;
                // Likewise a quoted value continues only on blank or deeper lines.
                while quoted_end(&acc).is_none() && extra < 200 && acc.len() <= MAX_CONTINUATION {
                    let Some(raw) = self.raws.get(self.i) else {
                        break;
                    };
                    let lead = raw.len() - raw.trim_start_matches(' ').len();
                    if !raw.trim().is_empty() && lead <= parent_indent {
                        break;
                    }
                    acc.push(' ');
                    acc.push_str(raw.trim());
                    self.i += 1;
                    extra += 1;
                }
                match quoted_end(&acc) {
                    Some((value, _)) => Yv::Str(value),
                    None => {
                        self.warn(no, "a quoted value is not closed");
                        Yv::Null
                    }
                }
            }
            '*' => {
                let name: String = rest
                    .chars()
                    .skip(1)
                    .take_while(|c| !c.is_whitespace() && *c != ',' && *c != ']' && *c != '}')
                    .collect();
                Yv::Alias(name)
            }
            _ => {
                let mut value = rest.to_owned();
                // A plain scalar may run on over deeper lines that are not keys or items.
                loop {
                    let mut j = self.i;
                    while self.lines.get(j).is_some_and(|l| l.text.is_empty()) {
                        j += 1;
                    }
                    let Some(l) = self.lines.get(j) else { break };
                    if l.indent > parent_indent
                        && !is_seq_item(&l.text)
                        && find_key(&l.text).is_none()
                    {
                        value.push(' ');
                        value.push_str(&l.text);
                        self.i = j + 1;
                    } else {
                        break;
                    }
                }
                if matches!(value.as_str(), "~" | "null" | "Null" | "NULL") {
                    Yv::Null
                } else {
                    Yv::Str(value)
                }
            }
        }
    }
}

fn is_seq_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// Drops anchors (`&x`) and tags (`!x`, `!!str`, compose's `!reset`) from the front.
fn strip_props(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if s.starts_with('&') || s.starts_with('!') {
            match s.find(char::is_whitespace) {
                Some(end) => s = s.get(end..).unwrap_or(""),
                None => return "",
            }
        } else {
            return s;
        }
    }
}

/// Cuts a trailing `# comment`. A `#` starts one only at the start or after
/// whitespace, and a quote opens a quoted scalar only where a scalar can begin.
fn strip_comment(s: &str) -> &str {
    let mut in_s = false;
    let mut in_d = false;
    let mut prev: Option<char> = None;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        let boundary = prev.is_none_or(|p| p.is_whitespace() || matches!(p, '[' | '{' | ','));
        if in_d {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_d = false;
            }
        } else if in_s {
            if c == '\'' {
                in_s = false;
            }
        } else if c == '"' && boundary {
            in_d = true;
        } else if c == '\'' && boundary {
            in_s = true;
        } else if c == '#' && boundary {
            return s.get(..i).unwrap_or(s);
        }
        prev = Some(c);
    }
    s
}

/// The value of a quoted scalar starting at `s[0]`, and the byte just past it;
/// `None` while the closing quote is missing.
fn quoted_end(s: &str) -> Option<(String, usize)> {
    let mut chars = s.char_indices();
    let (_, q) = chars.next()?;
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        if q == '"' && c == '\\' {
            match chars.next() {
                Some((_, 'n')) => out.push('\n'),
                Some((_, 't')) => out.push('\t'),
                Some((_, 'r')) => out.push('\r'),
                Some((_, '0')) => out.push('\0'),
                Some((_, e)) => out.push(e),
                None => return None,
            }
        } else if c == q {
            if q == '\'' && s.get(i + 1..).is_some_and(|r| r.starts_with('\'')) {
                out.push('\'');
                chars.next();
                continue;
            }
            return Some((out, i + 1));
        } else {
            out.push(c);
        }
    }
    None
}

/// `key: rest` of a block-map line: the key (unquoted) and what follows the colon.
fn find_key(text: &str) -> Option<(String, String)> {
    let first = text.chars().next()?;
    if matches!(
        first,
        '[' | '{' | '|' | '>' | '*' | '&' | '!' | '%' | '@' | '`'
    ) || is_seq_item(text)
    {
        return None;
    }
    if first == '"' || first == '\'' {
        let (key, end) = quoted_end(text)?;
        let after = text.get(end..)?.trim_start();
        let rest = after.strip_prefix(':')?;
        if rest.is_empty() || rest.starts_with(' ') {
            return Some((key, rest.trim().to_owned()));
        }
        return None;
    }
    let bytes = text.as_bytes();
    let mut at = 0;
    while let Some(off) = text.get(at..)?.find(':') {
        let c = at + off;
        let next = bytes.get(c + 1);
        if next.is_none() || next == Some(&b' ') {
            let key = text.get(..c)?.trim_end().to_owned();
            if key.is_empty() {
                return None;
            }
            return Some((key, text.get(c + 1..)?.trim().to_owned()));
        }
        at = c + 1;
    }
    None
}

/// Whether the brackets of a flow collection are closed, outside quotes, fed as it grows so a
/// long continuation is scanned once.
#[derive(Default)]
struct FlowScan {
    depth: i64,
    quote: Option<char>,
    escaped: bool,
}

impl FlowScan {
    fn feed(&mut self, s: &str) {
        for c in s.chars() {
            match self.quote {
                Some(q) => {
                    if self.escaped {
                        self.escaped = false;
                    } else if c == '\\' && q == '"' {
                        self.escaped = true;
                    } else if c == q {
                        self.quote = None;
                    }
                }
                None => match c {
                    '"' | '\'' => self.quote = Some(c),
                    '[' | '{' => self.depth += 1,
                    ']' | '}' => self.depth -= 1,
                    _ => {}
                },
            }
        }
    }

    fn balanced(&self) -> bool {
        self.depth <= 0 && self.quote.is_none()
    }
}

/// A one-line (or joined) flow collection: `[a, "b"]`, `{a: b, c: [d]}`.
struct Flow {
    chars: Vec<char>,
    pos: usize,
    nodes: usize,
}

impl Flow {
    fn new(s: &str) -> Self {
        Flow {
            chars: s.chars().collect(),
            pos: 0,
            nodes: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
    }

    /// A quoted scalar at `pos`, read in place: the same escapes as [`quoted_end`].
    fn quoted(&mut self, q: char) -> Result<String, &'static str> {
        self.pos += 1;
        let mut out = String::new();
        while let Some(c) = self.peek() {
            self.pos += 1;
            if q == '"' && c == '\\' {
                let e = self.peek().ok_or("a quoted value is not closed")?;
                self.pos += 1;
                out.push(match e {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    '0' => '\0',
                    other => other,
                });
            } else if c == q {
                if q == '\'' && self.peek() == Some('\'') {
                    out.push('\'');
                    self.pos += 1;
                    continue;
                }
                return Ok(out);
            } else {
                out.push(c);
            }
        }
        Err("a quoted value is not closed")
    }

    fn value(&mut self, depth: usize) -> Result<Yv, &'static str> {
        if depth > MAX_DEPTH {
            return Err("a flow collection is nested too deeply");
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err("a flow collection is too large");
        }
        self.skip_ws();
        match self.peek() {
            Some('[') => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_ws();
                    match self.peek() {
                        Some(']') => {
                            self.pos += 1;
                            return Ok(Yv::Seq(items));
                        }
                        Some(',') => self.pos += 1,
                        None => return Err("a flow list is not closed"),
                        _ => items.push(self.value(depth + 1)?),
                    }
                }
            }
            Some('{') => {
                self.pos += 1;
                let mut entries = Vec::new();
                loop {
                    self.skip_ws();
                    match self.peek() {
                        Some('}') => {
                            self.pos += 1;
                            return Ok(Yv::Map(entries));
                        }
                        Some(',') => self.pos += 1,
                        None => return Err("a flow map is not closed"),
                        _ => {
                            let key = match self.scalar(true)? {
                                Yv::Str(k) => k,
                                _ => String::new(),
                            };
                            self.skip_ws();
                            if self.peek() == Some(':') {
                                self.pos += 1;
                                let v = self.value(depth + 1)?;
                                entries.push((key, v));
                            } else {
                                entries.push((key, Yv::Null));
                            }
                        }
                    }
                }
            }
            _ => self.scalar(false),
        }
    }

    fn scalar(&mut self, key: bool) -> Result<Yv, &'static str> {
        self.skip_ws();
        match self.peek() {
            Some(q @ ('"' | '\'')) => self.quoted(q).map(Yv::Str),
            Some('*') => {
                self.pos += 1;
                let mut name = String::new();
                while let Some(c) = self.peek() {
                    if c.is_whitespace() || matches!(c, ',' | ']' | '}') {
                        break;
                    }
                    name.push(c);
                    self.pos += 1;
                }
                Ok(Yv::Alias(name))
            }
            _ => {
                let mut out = String::new();
                while let Some(c) = self.peek() {
                    let next = self.chars.get(self.pos + 1).copied();
                    if matches!(c, ',' | ']' | '}') {
                        break;
                    }
                    if key
                        && c == ':'
                        && next.is_none_or(|n| n.is_whitespace() || matches!(n, ',' | ']' | '}'))
                    {
                        break;
                    }
                    out.push(c);
                    self.pos += 1;
                }
                let out = out.trim().to_owned();
                if !key && matches!(out.as_str(), "~" | "null" | "Null" | "NULL") {
                    Ok(Yv::Null)
                } else {
                    Ok(Yv::Str(out))
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn read(text: &str) -> DockerRead {
        read_docker(text.as_bytes()).expect("reads")
    }

    fn port(proto: &str, c: u16, h: Option<u16>, a: Option<&str>) -> DockerPort {
        DockerPort {
            protocol: proto.to_owned(),
            container_port: c,
            host_port: h,
            host_address: a.map(str::to_owned),
        }
    }

    fn container<'a>(r: &'a DockerRead, name: &str) -> &'a DockerContainer {
        r.containers
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("no container {name}: {:?}", r.containers))
    }

    // --- docker ps -------------------------------------------------------

    /// Real `docker ps --format json` lines (docker 27): every field Docker prints, the
    /// command and labels carrying secret-looking values.
    const PS: &str = r#"{"Command":"\"/entrypoint.sh --api-key=Zk9mQ2xS8pLw4VnR7tYb\"","CreatedAt":"2026-11-02 09:14:03 +0000 UTC","ID":"a1b2c3d4e5f6","Image":"jellyfin/jellyfin:10.9","Labels":"com.example.token=Zk9mQ2xS8pLw4VnR7tYb,org.opencontainers.image.title=jellyfin","LocalVolumes":"1","Mounts":"/srv/media","Names":"jellyfin","Networks":"media_default","Ports":"0.0.0.0:8096->8096/tcp, [::]:8096->8096/tcp, 8920/tcp","RunningFor":"3 weeks ago","Size":"0B","State":"running","Status":"Up 3 weeks"}
{"Command":"\"docker-entrypoint.s…\"","CreatedAt":"2026-11-02 09:14:01 +0000 UTC","ID":"b2c3d4e5f6a7","Image":"postgres:16","Labels":"","LocalVolumes":"1","Mounts":"pgdata","Names":"postgres","Networks":"media_default,backend","Ports":"5432/tcp","RunningFor":"3 weeks ago","Size":"0B","State":"running","Status":"Up 3 weeks"}
{"Command":"\"/init\"","CreatedAt":"2026-11-02 09:14:05 +0000 UTC","ID":"c3d4e5f6a7b8","Image":"linuxserver/plex","Labels":"build_version=1.40","LocalVolumes":"0","Mounts":"","Names":"plex","Networks":"host","Ports":"","RunningFor":"3 weeks ago","Size":"0B","State":"running","Status":"Up 3 weeks"}
{"Command":"\"/app\"","CreatedAt":"x","ID":"d4e5f6a7b8c9","Image":"x","Labels":"","LocalVolumes":"0","Mounts":"","Names":"web","Networks":"bridge","Ports":"0.0.0.0:8000-8002->8000-8002/tcp, 127.0.0.1:8080->80/tcp, 0.0.0.0:5353->53/udp, :::9000->9000/tcp","RunningFor":"1 day ago","Size":"0B","State":"running","Status":"Up 1 day"}
"#;

    #[test]
    fn ps_reads_names_networks_and_ports() {
        let r = read(PS);
        assert_eq!(r.source, DockerSource::Ps);
        assert_eq!(r.containers.len(), 4);
        let j = container(&r, "jellyfin");
        assert_eq!(j.networks, vec!["media_default"]);
        // The 0.0.0.0 and [::] pair is one port with no address; 8920/tcp is exposed only.
        assert_eq!(j.ports, vec![port("tcp", 8096, Some(8096), None)]);
        assert_eq!(r.exposed_only, 2); // 8920/tcp and postgres's 5432/tcp
        assert!(container(&r, "postgres").ports.is_empty());
        assert_eq!(
            container(&r, "postgres").networks,
            vec!["media_default", "backend"]
        );
    }

    #[test]
    fn ps_expands_ranges_remaps_and_older_ipv6() {
        let r = read(PS);
        let w = container(&r, "web");
        assert_eq!(
            w.ports,
            vec![
                port("tcp", 8000, Some(8000), None),
                port("tcp", 8001, Some(8001), None),
                port("tcp", 8002, Some(8002), None),
                port("tcp", 80, Some(8080), Some("127.0.0.1")),
                port("udp", 53, Some(5353), None),
                port("tcp", 9000, Some(9000), None),
            ]
        );
    }

    #[test]
    fn ps_networks_builtins_map_to_themselves_and_others_are_assumed() {
        let r = read(PS);
        let net = |n: &str| r.networks.iter().find(|x| x.name == n).expect("network");
        assert_eq!(
            (net("host").driver.as_str(), net("host").driver_assumed),
            ("host", false)
        );
        assert_eq!(
            (net("bridge").driver.as_str(), net("bridge").driver_assumed),
            ("bridge", false)
        );
        assert_eq!(
            (
                net("backend").driver.as_str(),
                net("backend").driver_assumed
            ),
            ("bridge", true)
        );
    }

    #[test]
    fn ps_skips_a_specific_ipv6_bind_with_a_note_and_keeps_the_ipv4_one() {
        let r = read(
            r#"{"Names":"a","Networks":"bridge","Ports":"127.0.0.1:8080->80/tcp, [::1]:8080->80/tcp"}"#,
        );
        assert_eq!(
            container(&r, "a").ports,
            vec![port("tcp", 80, Some(8080), Some("127.0.0.1"))]
        );
        assert_eq!(r.skipped.len(), 1);
        assert!(r.skipped[0].why.contains("IPv6"));
    }

    #[test]
    fn ps_counts_what_it_destroys_and_keeps_none_of_it() {
        let r = read(PS);
        // Labels: 2 + 1; commands: 4; other: ID, Image, Mounts, ... on every line.
        assert_eq!(r.destroyed.labels, 3);
        assert_eq!(r.destroyed.command, 4);
        assert!(r.destroyed.other >= 4 * 8);
        let all = format!("{r:?}");
        for secret in [
            "Zk9mQ2xS8pLw4VnR7tYb",
            "api-key",
            "entrypoint",
            "a1b2c3d4e5f6",
            "jellyfin/jellyfin",
            "10.9",
            "/srv/media",
        ] {
            assert!(!all.contains(secret), "{secret} reached the output");
        }
    }

    #[test]
    fn ps_names_with_legacy_links_use_the_plain_name() {
        let r = read(r#"{"Names":"db,web/db","Networks":"bridge","Ports":""}"#);
        assert_eq!(r.containers[0].name, "db");
        let r = read(r#"{"Names":"web/db","Networks":"bridge","Ports":""}"#);
        assert!(r.containers.is_empty());
        assert_eq!(r.skipped.len(), 1);
    }

    #[test]
    fn ps_a_bad_line_is_listed_and_the_rest_still_read() {
        let r = read("{\"Names\":\"a\",\"Networks\":\"bridge\",\"Ports\":\"\"}\n{\"Names\": oops\n{\"Names\":\"b\",\"Networks\":\"bridge\",\"Ports\":\"\"}\n");
        assert_eq!(r.containers.len(), 2);
        assert!(r
            .skipped
            .iter()
            .any(|s| s.why.starts_with("not valid JSON")));
    }

    #[test]
    fn ps_exposed_ranges_are_counted_by_port() {
        let r = read(r#"{"Names":"a","Networks":"bridge","Ports":"9988/tcp, 7000-7003/udp"}"#);
        assert_eq!(r.exposed_only, 5);
        assert!(r.containers[0].ports.is_empty());
    }

    #[test]
    fn ps_a_wide_published_range_is_listed_not_expanded() {
        let r = read(
            r#"{"Names":"a","Networks":"bridge","Ports":"0.0.0.0:10000-20000->10000-20000/udp"}"#,
        );
        assert!(r.containers[0].ports.is_empty());
        assert!(r.skipped[0].why.contains("too wide"));
    }

    #[test]
    fn a_credential_shaped_name_is_dropped_and_counted_not_echoed() {
        let secret = "Zk9mQ2xS8pLw4VnR7tYbQ3dF";
        let r = read(&format!(
            r#"{{"Names":"{secret}","Networks":"bridge","Ports":"80/tcp"}}"#
        ));
        assert!(r.containers.is_empty());
        assert_eq!(r.destroyed.credential_names, 1);
        assert!(!format!("{r:?}").contains(secret));
    }

    #[test]
    fn ordinary_names_are_not_mistaken_for_credentials() {
        for name in [
            "nginx-proxy-manager",
            "homeassistant",
            "postgres_db_1",
            "watchtower-containrrr",
            "linuxserver-plex-media-server",
            "pihole",
            "ghcr.io-immich-server",
            "vaultwarden",
            "mosquitto",
            "qbittorrent-vpn",
            "home_assistant_core_2024",
            "my-app-prod-web-1",
        ] {
            let r = read(&format!(
                r#"{{"Names":"{name}","Networks":"bridge","Ports":""}}"#
            ));
            assert_eq!(r.containers.len(), 1, "{name} was dropped");
        }
    }

    #[test]
    fn json_array_and_pretty_printed_objects_are_read() {
        let r = read("[\n {\"Names\": \"a\", \"Networks\": \"bridge\", \"Ports\": \"80/tcp\"},\n {\"Names\": \"b\", \"Networks\": \"bridge\", \"Ports\": \"\"}\n]");
        assert_eq!(r.containers.len(), 2);
    }

    #[test]
    fn json_escapes_and_depth_cap() {
        let r = read(r#"{"Names":"caf\u0065-\u0031","Networks":"bridge","Ports":""}"#);
        assert_eq!(r.containers[0].name, "cafe-1");
        // A name the engine would refuse (not ASCII) is dropped, escapes or not.
        let r = read(r#"{"Names":"caf\u00e9-\ud83d\ude00","Networks":"bridge","Ports":""}"#);
        assert!(r.containers.is_empty());
        let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
        assert!(read_docker(deep.as_bytes()).is_err());
    }

    // --- compose ---------------------------------------------------------

    /// A compose file as a person writes it, with real-length secrets in `environment` in
    /// both forms, a label, a command and an extension block.
    const COMPOSE: &str = r#"
name: media
# the stack
x-common: &common
  restart: unless-stopped

services:
  db:
    image: postgres:16
    container_name: media-db
    environment:
      POSTGRES_PASSWORD: Tr0ub4dor&3xKq9Zm
      POSTGRES_USER: app
    networks:
      - backend
    volumes:
      - pgdata:/var/lib/postgresql/data
  web:
    <<: *common
    image: "ghcr.io/example/web:1.2"
    environment:
      - SECRET_KEY=Zk9mQ2xS8pLw4VnR7tYbQ3dF
      - DATABASE_URL=postgres://app:Tr0ub4dor&3xKq9Zm@db/app
      - DEBUG
    labels:
      traefik.http.routers.web.rule: "Host(`web.example.net`)"
    command: ["serve", "--token", "s3cr3tT0kenValue99"]
    ports:
      - "8080:80"
      - "127.0.0.1:8443:443/tcp"
      - "9090-9091:8080-8081"
      - "53:53/udp"
      - "3000"
      - "${METRICS_PORT}:9100"
      - "[::1]:6001:6001"
      - target: 22
        published: "2222"
        host_ip: 10.0.0.5
        protocol: tcp
        mode: host
    expose: ["8000", "8001-8002"]
    networks:
      backend: {}
      front:
  worker:
    image: x
    network_mode: host
  proxy:
    image: caddy
    ports: [ "80:80", "443:443" ]
    networks: [front]

networks:
  backend:
    driver: bridge
    ipam:
      config:
        - subnet: 172.28.0.0/16
          gateway: 172.28.0.1
          ip_range: 172.28.5.0/24
  front:
    name: front-net
    external: true
volumes:
  pgdata:
"#;

    #[test]
    fn compose_reads_names_ports_and_networks() {
        let r = read(COMPOSE);
        assert_eq!(r.source, DockerSource::Compose);
        let names: Vec<&str> = r.containers.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["media-db", "web", "worker", "proxy"]);
        let db = container(&r, "media-db");
        assert_eq!(db.networks, vec!["media_backend"]);
        let web = container(&r, "web");
        assert_eq!(web.networks, vec!["media_backend", "front-net"]);
        assert_eq!(
            web.ports,
            vec![
                port("tcp", 80, Some(8080), None),
                port("tcp", 443, Some(8443), Some("127.0.0.1")),
                port("tcp", 8080, Some(9090), None),
                port("tcp", 8081, Some(9091), None),
                port("udp", 53, Some(53), None),
                port("tcp", 3000, None, None),
                port("tcp", 22, Some(2222), Some("10.0.0.5")),
            ]
        );
        assert_eq!(r.exposed_only, 3);
        assert!(container(&r, "worker").networks.is_empty());
        assert_eq!(container(&r, "proxy").networks, vec!["front-net"]);
        assert_eq!(container(&r, "proxy").ports.len(), 2);
    }

    #[test]
    fn compose_networks_resolve_names_drivers_and_ipam() {
        let r = read(COMPOSE);
        let net = |n: &str| {
            r.networks
                .iter()
                .find(|x| x.name == n)
                .unwrap_or_else(|| panic!("{n}"))
        };
        let b = net("media_backend");
        assert_eq!((b.driver.as_str(), b.driver_assumed), ("bridge", false));
        assert_eq!(b.subnets, vec!["172.28.0.0/16"]);
        assert_eq!(b.gateways, vec!["172.28.0.1"]);
        let f = net("front-net");
        assert!(f.driver_assumed);
    }

    #[test]
    fn compose_lists_what_it_does_not_guess_or_follow() {
        let r = read(COMPOSE);
        let whys: Vec<String> = r
            .skipped
            .iter()
            .map(|s| format!("{}: {}", s.what, s.why))
            .collect();
        let joined = whys.join("\n");
        assert!(joined.contains("interpolation"), "{joined}");
        assert!(joined.contains("merge key"), "{joined}");
        assert!(joined.contains("IPv6"), "{joined}");
        assert!(r.notes.iter().any(|n| n.why.contains("host's own network")));
    }

    #[test]
    fn compose_environment_labels_and_commands_never_arrive() {
        let r = read(COMPOSE);
        assert_eq!(r.destroyed.environment, 5); // two in db, three in web
        assert_eq!(r.destroyed.labels, 1);
        assert_eq!(r.destroyed.command, 1);
        let all = format!("{r:?}");
        for secret in [
            "Tr0ub4dor",
            "Zk9mQ2xS8pLw4VnR7tYbQ3dF",
            "s3cr3tT0kenValue99",
            "POSTGRES_PASSWORD",
            "POSTGRES_USER",
            "SECRET_KEY",
            "DATABASE_URL",
            "DEBUG",
            "traefik",
            "web.example.net",
            "postgres://",
            "ghcr.io",
            "pgdata",
            "restart",
        ] {
            assert!(!all.contains(secret), "{secret} reached the output");
        }
    }

    #[test]
    fn a_bidi_override_in_a_service_key_is_never_quoted() {
        // U+202E would reverse the text after it where a note is shown; it is not a control
        // character, so `is_control` let it through. A key with one is named "(a value)".
        let paste = "services:\n  web\u{202e}gnp:\n    image: x\n    container_name: ${NAME}\n";
        let r = read(paste);
        let all = format!("{} {}", r.notes.len(), r.skipped.len());
        let shown: Vec<&str> = r
            .notes
            .iter()
            .chain(r.skipped.iter())
            .flat_map(|n| [n.what.as_str(), n.why.as_str()])
            .collect();
        assert!(
            shown.iter().all(|t| !t.contains('\u{202e}')),
            "{shown:?} ({all})"
        );
        assert!(
            shown.iter().any(|t| t.contains("service (a value)")),
            "{shown:?}"
        );
        // And a name that carries one is not kept at all.
        assert!(r.containers.iter().all(|c| !c.name.contains('\u{202e}')));
    }

    #[test]
    fn a_network_is_quoted_by_the_name_kept_not_by_its_key() {
        let paste = "services:\n  app:\n    image: x\nnetworks:\n  front:\n    name: real-net\n    ipam:\n      config:\n        - subnet: \"fd00::/64\"\n";
        let r = read(paste);
        let what: Vec<&str> = r.skipped.iter().map(|n| n.what.as_str()).collect();
        assert!(
            what.contains(&"network real-net: an IPv6 subnet"),
            "{what:?}"
        );
        assert!(
            what.iter().all(|w| !w.contains("front")),
            "the key was quoted: {what:?}"
        );
        // With no `name:`, the name kept is the key (no project name here), and that is quoted.
        let paste = "services:\n  app:\n    image: x\nnetworks:\n  back:\n    ipam:\n      config:\n        - subnet: \"fd00::/64\"\n";
        let what: Vec<String> = read(paste).skipped.iter().map(|n| n.what.clone()).collect();
        assert!(
            what.contains(&"network back: an IPv6 subnet".to_owned()),
            "{what:?}"
        );
        // A key that is a bidi override is not shown even when it is the kept name.
        let paste = "services:\n  app:\n    image: x\nnetworks:\n  \"b\u{202e}k\":\n    ipam:\n      config:\n        - subnet: \"fd00::/64\"\n";
        let what: Vec<String> = read(paste).skipped.iter().map(|n| n.what.clone()).collect();
        assert!(what.iter().all(|w| !w.contains('\u{202e}')), "{what:?}");
    }

    #[test]
    fn compose_json_from_docker_compose_config() {
        let r = read(
            r#"{
  "name": "shop",
  "services": {
    "api": {
      "image": "x",
      "environment": {"DB_PASSWORD": "hunter2hunter2hu"},
      "networks": {"default": null},
      "ports": [{"mode": "ingress", "host_ip": "127.0.0.1", "target": 8080, "published": "8080", "protocol": "tcp"}]
    }
  },
  "networks": {"default": {"name": "shop_default", "ipam": {}}}
}"#,
        );
        let api = container(&r, "api");
        assert_eq!(api.networks, vec!["shop_default"]);
        assert_eq!(
            api.ports,
            vec![port("tcp", 8080, Some(8080), Some("127.0.0.1"))]
        );
        assert_eq!(r.destroyed.environment, 1);
        assert!(!format!("{r:?}").contains("hunter2"));
    }

    #[test]
    fn compose_without_networks_joins_project_default_only_when_named() {
        let named = read("name: lab\nservices:\n  a:\n    image: x\n");
        assert_eq!(named.containers[0].networks, vec!["lab_default"]);
        assert_eq!(named.networks[0].name, "lab_default");
        let unnamed = read("services:\n  a:\n    image: x\n");
        assert!(unnamed.containers[0].networks.is_empty());
        assert!(unnamed
            .notes
            .iter()
            .any(|n| n.why.contains("no project name")));
    }

    #[test]
    fn compose_unnamed_project_names_networks_by_key_and_says_so() {
        let r =
            read("services:\n  a:\n    networks: [lan]\nnetworks:\n  lan:\n    driver: macvlan\n");
        assert_eq!(r.containers[0].networks, vec!["lan"]);
        assert_eq!(r.networks[0].driver, "macvlan");
        assert!(r.notes.iter().any(|n| n.what == "network names"));
    }

    #[test]
    fn compose_port_forms() {
        let ok = |s: &str| short_port(s).ok().map(|(p, _)| p);
        assert_eq!(ok("3000").unwrap(), vec![port("tcp", 3000, None, None)]);
        assert_eq!(ok("3000-3002").unwrap().len(), 3);
        assert!(
            ok("::1:6000:6000").is_none(),
            "a specific IPv6 bind is not recorded"
        );
        assert_eq!(
            ok("0.0.0.0:80:80").unwrap(),
            vec![port("tcp", 80, Some(80), None)]
        );
        assert_eq!(
            ok("6060:6060/udp").unwrap(),
            vec![port("udp", 6060, Some(6060), None)]
        );
        assert_eq!(
            ok("127.0.0.1::80").unwrap(),
            vec![port("tcp", 80, None, Some("127.0.0.1"))]
        );
        let (p, note) = short_port("8000-9000:80").ok().unwrap();
        assert_eq!(p, vec![port("tcp", 80, None, None)]);
        assert!(note.is_some());
        assert!(ok("9090-9092:8080-8081").is_none());
        assert!(ok("${P}:80").is_none());
        assert!(ok("$P").is_none());
        assert!(ok("80/icmp").is_none());
        assert!(ok("0:80").is_none());
        assert!(ok("70000:80").is_none());
    }

    #[test]
    fn compose_yaml_odds_and_ends() {
        let r = read(
            "---\n# comment\nservices:\n  'odd-name':   # trailing\n    ports:\n    - \"80:80\"   # same indent as key\n    - '81:81'\n    networks:\n    - a\n  other:\n    container_name: \"two words ok?\"\n    ports: []\n---\nservices:\n  second: {}\n",
        );
        assert_eq!(container(&r, "odd-name").ports.len(), 2);
        assert_eq!(container(&r, "odd-name").networks.len(), 1);
        assert!(r
            .skipped
            .iter()
            .any(|s| s.what.contains("second YAML document")));
        assert!(r.containers.iter().all(|c| c.name != "second"));
    }

    #[test]
    fn compose_block_scalars_and_multiline_flow() {
        let r = read(
            "services:\n  a:\n    command: |\n      sh -c 'echo secret=hunter2hunter2'\n      more\n    ports: [\n      \"80:80\",\n      \"443:443\"\n    ]\n    healthcheck:\n      test: >\n        curl -f http://x\n      interval: 30s\n  b:\n    image: x\n",
        );
        assert_eq!(container(&r, "a").ports.len(), 2);
        assert!(r.containers.iter().any(|c| c.name == "b"));
        assert_eq!(r.destroyed.command, 1);
        assert!(!format!("{r:?}").contains("hunter2"));
    }

    #[test]
    fn compose_aliases_are_not_followed_and_say_so() {
        let r = read("services:\n  a:\n    ports: *p\n    environment: *env\n    networks: *n\n");
        let joined: String = r
            .skipped
            .iter()
            .map(|s| s.why.clone())
            .collect::<Vec<_>>()
            .join("|");
        assert!(joined.contains("aliases are not followed"));
        assert!(container(&r, "a").ports.is_empty());
    }

    #[test]
    fn compose_deep_nesting_is_capped_not_followed() {
        let mut text = String::from("services:\n  a:\n    x:\n");
        for i in 0..80 {
            text.push_str(&format!("{}k{i}:\n", "  ".repeat(i + 3)));
        }
        let r = read(&text);
        assert_eq!(r.containers.len(), 1);
        assert!(r.skipped.iter().any(|s| s.why.contains("too deeply")));
    }

    #[test]
    fn compose_secrets_survive_no_form_of_environment() {
        // Quoted values, a value with a colon and hash, a block scalar and a flow map.
        let r = read(
            "services:\n  a:\n    environment:\n      A: \"Pw:with#hash-9f8e7d6c5b4a\"\n      B: 'it''s-9f8e7d6c5b4a3210'\n      C: |\n        multi\n        9f8e7d6c5b4a3210ffee\n    labels: {k: \"9f8e7d6c5b4a3210ffee\"}\n  b:\n    environment: [\"X=9f8e7d6c5b4a3210ffee\", Y]\n",
        );
        assert_eq!(r.containers.len(), 2);
        assert_eq!(r.destroyed.environment, 5);
        let all = format!("{r:?}");
        assert!(!all.contains("9f8e7d6c5b4a3210"), "{all}");
        assert!(!all.contains("Pw:"), "{all}");
    }

    #[test]
    fn short_real_passwords_tokens_keys_and_compose_secrets_never_arrive() {
        // Rule 2: values at the lengths real images take. Postgres takes an 8-character
        // POSTGRES_PASSWORD; Redis, MariaDB and Gitea tokens and keys are as short as people make
        // them. Every one sits where a compose file really puts it.
        let r = read(
            "name: lab\nservices:\n  db:\n    image: postgres:16\n    environment:\n      POSTGRES_PASSWORD: hunter22\n      GITEA__security__SECRET_KEY: k3yk3y\n    env_file: [.env, db.env]\n    secrets: [db_pw]\n    healthcheck:\n      test: [\"CMD\", \"pg_isready\", \"--password=pw9x\"]\n  app:\n    build:\n      context: .\n      args:\n        API_TOKEN: tok7q\n    environment:\n      - REDIS_PASSWORD=r3d1s\n      - CF_API_KEY=cfk9\n    entrypoint: [\"/run\", \"--key=ent9k\"]\n    ports: [\"8080:80\"]\nsecrets:\n  db_pw:\n    environment: DB_PW_SRC\n  other:\n    file: ./pw.txt\nconfigs:\n  app_cfg:\n    content: \"password=cfgpw1\"\n",
        );
        assert_eq!(r.containers.len(), 2);
        let all = format!("{r:?}");
        for secret in [
            "hunter22",
            "k3yk3y",
            "pw9x",
            "tok7q",
            "r3d1s",
            "cfk9",
            "ent9k",
            "cfgpw1",
            "POSTGRES_PASSWORD",
            "SECRET_KEY",
            "API_TOKEN",
            "REDIS_PASSWORD",
            "CF_API_KEY",
            "DB_PW_SRC",
            "pw.txt",
            "db.env",
            ".env",
        ] {
            assert!(!all.contains(secret), "{secret} reached the output: {all}");
        }
    }

    #[test]
    fn docker_inspect_output_is_not_read_and_leaks_nothing() {
        // `docker inspect` carries Config.Env with every value. It is not one of the two shapes,
        // so the reader refuses it whole and the paste goes to the ordinary path and its gate.
        let inspect = br#"[{"Id":"4f2a","Name":"/db","Config":{"Env":["POSTGRES_PASSWORD=hunter22","PATH=/usr/bin"],"Labels":{"com.docker.compose.project":"lab"}},"NetworkSettings":{"Networks":{"lab_default":{"IPAddress":"172.18.0.2"}}}}]"#;
        assert!(!looks_like_docker(inspect));
        assert!(matches!(
            read_docker(inspect),
            Err(DockerRefusal::NotDocker)
        ));
    }

    #[test]
    fn a_typo_never_pulls_the_next_lines_into_a_kept_name() {
        // An unclosed `[` or quote must not run on into `environment`. The values are the
        // lengths real images take, under names the credential detector does not know.
        let cases = [
            "services:\n  db:\n    networks: [front\n    environment:\n      WEBPASSWORD: hunter22\n    ports: [\"8080:80\"]\n",
            "services:\n  db:\n    networks:\n      - \"front\n    environment:\n      PGPASSWORD: hunter22\n    ports: [\"8080:80\"]\n",
            "services:\n  db:\n    container_name: \"db\n    environment:\n      - DB_PASS=hunter22\n      - ADMIN_PASS=hunter22\n",
            "services:\n  db:\n    networks: {front: null\n    command: --password hunter22\n    entrypoint: curl -u admin:hunter22 http://x\n",
            "services:\n  vpn:\n    networks: [\"front\n    environment: [VPN_PASS=hunter22, APIKEY=k3yk3y, PW=pw9x]\nnetworks:\n  front: {}\n",
        ];
        for text in cases {
            let r = read(text);
            let all = format!("{r:?}");
            for secret in [
                "hunter22",
                "k3yk3y",
                "pw9x",
                "WEBPASSWORD",
                "PGPASSWORD",
                "DB_PASS",
                "ADMIN_PASS",
                "VPN_PASS",
                "APIKEY",
                "--password",
                "admin:",
            ] {
                assert!(
                    !all.contains(secret),
                    "{secret} reached the output of {text:?}: {all}"
                );
            }
            for c in &r.containers {
                assert!(!c.name.contains(char::is_whitespace), "{c:?}");
                for n in &c.networks {
                    assert!(!n.contains(char::is_whitespace), "{c:?}");
                }
            }
        }
        // The first case still reads the container and its port, and says what it could not read.
        let r = read(cases[0]);
        assert_eq!(container(&r, "db").ports.len(), 1);
        assert!(
            r.skipped.iter().any(|s| s.why.contains("not closed")),
            "{:?}",
            r.skipped
        );
    }

    #[test]
    fn a_name_that_is_not_one_word_is_dropped_and_not_echoed() {
        let r = read("services:\n  db:\n    container_name: \"db WEBPASSWORD hunter22\"\n    networks: [\"a b\"]\nnetworks:\n  \"a b\": {}\n");
        let all = format!("{r:?}");
        assert!(
            !all.contains("hunter22") && !all.contains("WEBPASSWORD"),
            "{all}"
        );
        assert!(r.containers.iter().all(|c| !c.name.contains(' ')));
        assert!(r.networks.iter().all(|n| !n.name.contains(' ')));
    }

    #[test]
    fn an_environment_dedented_to_service_level_names_no_variable() {
        // `environment:` lost its indent, so its variables read as services with a scalar value.
        let r = read("services:\n  db:\n    image: postgres\n    environment:\n  PGPASSWORD: hunter22\n  POSTGRES_USER: app\n");
        let all = format!("{r:?}");
        assert!(
            !all.contains("PGPASSWORD")
                && !all.contains("POSTGRES_USER")
                && !all.contains("hunter22"),
            "{all}"
        );
        assert!(r
            .skipped
            .iter()
            .any(|s| s.why.contains("not a map of settings")));
        assert_eq!(container(&r, "db").name, "db");
    }

    #[test]
    fn a_skipped_note_quotes_no_pasted_text_but_a_kept_name() {
        // `environment:` dedented one level: its variables read as the service's own settings,
        // one of them an alias. Nor does a port, a subnet or an alias name come back.
        let r = read("x-db: &dbpass hunter22\nservices:\n  db:\n    image: postgres\n    environment:\n    PGPASSWORD: *dbpass\n    ports: [\"k3yk3y\", *dbpass]\n    networks: *dbpass\nnetworks:\n  n:\n    ipam:\n      config:\n        - subnet: tok7q\n          gateway: \"fd00::1\"\n");
        let all = format!("{r:?}");
        for secret in [
            "PGPASSWORD",
            "dbpass",
            "hunter22",
            "k3yk3y",
            "tok7q",
            "fd00",
        ] {
            assert!(!all.contains(secret), "{secret} in {all}");
        }
        assert!(all.contains("service db"), "{all}");
    }

    #[test]
    fn a_name_docker_would_refuse_never_arrives_and_is_never_quoted() {
        // compose-spec: service and network keys match ^[a-zA-Z0-9._-]+$, so a colon is refused.
        let r = read("services:\n  \"wifi:Wq3zKEY\":\n    image: x\n  db:\n    container_name: \"wifi:Wq3zKEY\"\n    networks: [\"wifi:Wq3zKEY\"]\nnetworks:\n  \"wifi:Wq3zKEY\": {}\n");
        let all = format!("{r:?}");
        assert!(!all.contains("Wq3zKEY"), "{all}");
        assert!(r.containers.iter().all(|c| docker_name(&c.name)));
        assert!(r.networks.iter().all(|n| docker_name(&n.name)));
    }

    #[test]
    fn a_long_unclosed_flow_is_read_once_not_per_line() {
        // 20 000 deeper lines of an unclosed list: bounded by MAX_CONTINUATION, read in one pass.
        let mut text = String::from("services:\n  a:\n    ports: [\n");
        for _ in 0..20_000 {
            text.push_str("      \"80:80\",\n");
        }
        let r = read(&text);
        assert!(
            r.skipped.iter().any(|s| s.why.contains("not closed")),
            "{:?}",
            r.skipped
        );
    }

    #[test]
    fn not_docker_is_refused() {
        assert!(read_docker(b"set system host-name fw1\n").is_err());
        assert!(!looks_like_docker(b"set system host-name fw1\n"));
        assert!(looks_like_docker(b"services:\n  a: {}\n"));
        assert!(looks_like_docker(br#"{"Names":"a"}"#));
        assert!(!looks_like_docker(br#"{"other":1}"#));
        assert!(read_docker(&[0xff, 0xfe]).is_err());
    }

    #[test]
    fn a_service_name_that_is_not_a_docker_name_is_kept_for_the_editor_to_refuse() {
        // The reader does not duplicate Docker's name rules; the editor's commands do.
        let r = read("services:\n  x:\n    image: y\n");
        assert_eq!(r.containers[0].name, "x");
    }
}
