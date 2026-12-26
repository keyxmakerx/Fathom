//! Reading a Proxmox VE node over its API (ADR-0103; sign-off d57). HTTPS GET only, to a fixed
//! list of paths built here, never named by a job; the reader has no POST, PUT or DELETE.
//!
//! The certificate is Proxmox's version of the SSH host key:
//! - with no confirmed certificate in the job, the reader completes the TLS handshake, notes the
//!   SHA-256 of the certificate the node presented, and closes **before any token is sent**
//!   (`outcome: "certificate"`);
//! - with one, the handshake fails unless the node presents exactly that certificate and proves
//!   it holds its key (the handshake signature is checked as rustls always checks it). A
//!   different certificate stops the read before the token is sent (`certificate_changed`).
//!
//! What comes back is copied field by field from a fixed list ([`guest`], [`interfaces`]):
//! anything not on it, a guest's `description`, `cipassword`, `sshkeys`, `args` and the rest,
//! is dropped unread and only counted. Every copied string then passes the redaction gate's
//! bare detector, and one it flags is dropped too (CLAUDE.md rule 4). A token refused (401) is
//! answered, never retried.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// The most one API answer may be. A cluster's resource list for a thousand guests is well under.
pub const MAX_ANSWER: usize = 4 * 1024 * 1024;
/// The most nodes and guests one read covers; past them the reading says it is incomplete.
pub const MAX_NODES: usize = 64;
pub const MAX_GUESTS: usize = 1000;
/// The most addresses kept for one NIC, and options read from one `netN` or `ipconfigN`.
pub const MAX_ADDRESSES: usize = 16;
pub const MAX_OPTIONS: usize = 64;
/// How long the reader waits for the connection and the handshake.
pub const CONNECT: Duration = Duration::from_secs(15);

pub struct Failure {
    pub code: &'static str,
    pub message: String,
    /// The certificate the node presented, when it is not the confirmed one.
    pub certificate: Option<String>,
}

pub fn fail(code: &'static str, message: impl Into<String>) -> Failure {
    Failure {
        code,
        message: message.into(),
        certificate: None,
    }
}

/// An API token, for one job only: `USER@REALM!TOKENID` and its secret. Wiped when dropped.
pub struct Login {
    token: String,
    secret: String,
}

impl Drop for Login {
    fn drop(&mut self) {
        wipe(&mut self.token);
        wipe(&mut self.secret);
    }
}

pub(crate) fn wipe(s: &mut String) {
    let mut b = std::mem::take(s).into_bytes();
    b.iter_mut().for_each(|x| *x = 0);
}

impl Login {
    /// Refused unless both are shaped as `pveum user token add` makes them, so nothing a vault
    /// entry holds can add a line to the request.
    pub fn new(token: &str, secret: &str) -> Result<Login, Failure> {
        if !token_ok(token) {
            return Err(fail(
                "login_malformed",
                "the login's user is not a Proxmox token id, such as fathom@pve!reader",
            ));
        }
        if !secret_ok(secret) {
            return Err(fail(
                "login_malformed",
                "the login's secret is not a Proxmox token secret (a UUID)",
            ));
        }
        Ok(Login {
            token: token.to_string(),
            secret: secret.to_string(),
        })
    }
}

/// `USER@REALM!TOKENID`: a user as Proxmox accepts one (`[^\s:/]+`, pve-access-control
/// `PVE/Auth/Plugin.pm`, read 2026-12-11), here printable ASCII without the characters that
/// separate the parts or would end the header; a realm and a token id of letters, digits and
/// `.`, `_`, `-` starting with a letter.
pub fn token_ok(t: &str) -> bool {
    let Some((user_realm, id)) = t.split_once('!') else {
        return false;
    };
    let Some((user, realm)) = user_realm.rsplit_once('@') else {
        return false;
    };
    let word = |s: &str, max: usize| {
        !s.is_empty()
            && s.len() <= max
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    let user_ok = !user.is_empty()
        && user.len() <= 64
        && user
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b':' | b'/' | b'!' | b'=' | b'@' | b','));
    user_ok
        && word(realm, 32)
        && realm.as_bytes()[0].is_ascii_alphabetic()
        && word(id, 64)
        && id.as_bytes()[0].is_ascii_alphabetic()
        && !user.starts_with('-')
}

/// A UUID, as Proxmox gives a token's secret.
pub fn secret_ok(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// The SHA-256 of a certificate's DER bytes, as Proxmox shows it under a node's Certificates:
/// upper-case hex pairs joined by colons.
pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Whether `s` is a fingerprint as [`fingerprint`] writes one.
pub fn fingerprint_ok(s: &str) -> bool {
    s.len() == 95
        && s.bytes().enumerate().all(|(i, b)| {
            if i % 3 == 2 {
                b == b':'
            } else {
                b.is_ascii_digit() || (b'A'..=b'F').contains(&b)
            }
        })
}

// ---------------------------------------------------------------------------
// TLS with the certificate pinned
// ---------------------------------------------------------------------------

/// Accepts exactly one certificate (or, to learn it, any), and checks the handshake signature as
/// rustls's own verifier does, so presenting someone else's certificate without its key fails.
#[derive(Debug)]
struct Pin {
    expected: Option<String>,
    seen: Mutex<Option<String>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fp = fingerprint(end_entity.as_ref());
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(fp.clone());
        match &self.expected {
            // Learning it: nothing but the handshake happens, and the connection is closed.
            None => Ok(ServerCertVerified::assertion()),
            Some(want) if *want == fp => Ok(ServerCertVerified::assertion()),
            Some(_) => Err(rustls::Error::General("certificate_changed".into())),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

type Tls = rustls::StreamOwned<ClientConnection, Timed>;

/// The socket, held to the read's deadline on every read and write. rustls reads as often as it
/// needs to finish a record or a handshake, so a node that drips one byte at a time would
/// otherwise hold the reader past the deadline (attack round, card d57).
pub struct Timed {
    tcp: TcpStream,
    deadline: Instant,
}

impl Timed {
    pub(crate) fn new(tcp: TcpStream, deadline: Instant) -> Timed {
        Timed { tcp, deadline }
    }
}

impl Timed {
    fn left(&self) -> std::io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .map(|d| d.min(CONNECT))
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::TimedOut))
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.left()?;
        self.tcp.set_read_timeout(Some(left))?;
        self.tcp.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let left = self.left()?;
        self.tcp.set_write_timeout(Some(left))?;
        self.tcp.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.tcp.flush()
    }
}

pub(crate) fn remaining(deadline: Instant) -> Result<Duration, Failure> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| fail("timeout", "the node took too long to answer"))
}

/// Opens TLS to the node. Answers the stream, or the certificate it saw when it was refused.
fn connect(peer: SocketAddr, pin: &Arc<Pin>, deadline: Instant) -> Result<Tls, Failure> {
    let provider = Arc::clone(&pin.provider);
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| fail("tls_failed", "the reader could not set up TLS"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::clone(pin) as Arc<dyn ServerCertVerifier>)
        .with_no_client_auth();
    let wait = remaining(deadline)?.min(CONNECT);
    let tcp = TcpStream::connect_timeout(&peer, wait).map_err(|_| {
        fail(
            "unreachable",
            format!("the reader could not reach {peer}; check the address, the port (8006 unless the range says otherwise) and that the reader can reach it"),
        )
    })?;
    let name = ServerName::IpAddress(peer.ip().into());
    let conn = ClientConnection::new(Arc::new(config), name)
        .map_err(|_| fail("tls_failed", "the reader could not start TLS"))?;
    let mut tls = rustls::StreamOwned::new(conn, Timed { tcp, deadline });
    while tls.conn.is_handshaking() {
        if let Err(e) = tls.conn.complete_io(&mut tls.sock) {
            if matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) {
                return Err(fail("timeout", "the node took too long to answer"));
            }
            let seen = pin.seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let changed = e.to_string().contains("certificate_changed");
            return Err(match (changed, seen) {
                (true, Some(fp)) => Failure {
                    code: "certificate_changed",
                    message: format!(
                        "the node's certificate is now {fp}; someone must confirm it again"
                    ),
                    certificate: Some(fp),
                },
                _ => fail(
                    "tls_failed",
                    "TLS to the node failed; is it a Proxmox node on this port?",
                ),
            });
        }
    }
    Ok(tls)
}

// ---------------------------------------------------------------------------
// HTTP/1.1, kept alive, GET only
// ---------------------------------------------------------------------------

struct Api {
    tls: Tls,
    buf: Vec<u8>,
    peer: SocketAddr,
    pin: Arc<Pin>,
    deadline: Instant,
    /// `PVEAPIToken=USER@REALM!TOKENID=SECRET`, wiped when the reader is done.
    authorization: String,
}

impl Drop for Api {
    fn drop(&mut self) {
        wipe(&mut self.authorization);
    }
}

/// What one GET answered: the JSON's `data`, or the status it failed with.
enum Got {
    Data(Value),
    Status(u16),
}

impl Api {
    fn get(&mut self, path: &str) -> Result<Got, Failure> {
        let mut again = true;
        loop {
            match self.round(path) {
                // pveproxy closes an idle kept-alive connection; a fresh one is tried once.
                Err(f) if f.code == "closed" && again => {
                    again = false;
                    self.tls = connect(self.peer, &self.pin, self.deadline)?;
                    self.buf.clear();
                }
                Err(f) if f.code == "closed" => {
                    return Err(fail("answer_bad", "the node closed the connection"))
                }
                other => return other,
            }
        }
    }

    fn round(&mut self, path: &str) -> Result<Got, Failure> {
        let mut request = format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Fathom reader\r\nAccept: application/json\r\nAuthorization: {}\r\n\r\n",
            self.peer, self.authorization
        )
        .into_bytes();
        let sent = self.tls.write_all(&request).and_then(|_| self.tls.flush());
        request.iter_mut().for_each(|b| *b = 0);
        if sent.is_err() {
            return Err(fail("closed", ""));
        }
        let mut chunk = [0u8; 16 * 1024];
        loop {
            match fathom_http1::parse(&self.buf, MAX_ANSWER, false) {
                Ok(Some((answer, used))) => {
                    self.buf.drain(..used);
                    if answer.status != 200 {
                        return Ok(Got::Status(answer.status));
                    }
                    let v: Value = serde_json::from_slice(&answer.body)
                        .map_err(|_| fail("answer_bad", "the node's answer was not JSON"))?;
                    return Ok(Got::Data(v.get("data").cloned().unwrap_or(Value::Null)));
                }
                Ok(None) => {}
                Err(fathom_http1::Refusal::TooLarge) => {
                    return Err(fail(
                        "answer_bad",
                        "the node answered more than the reader reads",
                    ))
                }
                Err(_) => return Err(fail("answer_bad", "the node's answer was not HTTP")),
            }
            remaining(self.deadline)?;
            match self.tls.read(&mut chunk) {
                Ok(0) if self.buf.is_empty() => return Err(fail("closed", "")),
                Ok(0) => {
                    return match fathom_http1::parse(&self.buf, MAX_ANSWER, true) {
                        Ok(Some(_)) => Err(fail("answer_bad", "the node's answer was not framed")),
                        _ => Err(fail("answer_bad", "the node's answer was cut short")),
                    }
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if self.buf.is_empty() && e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Err(fail("closed", ""))
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return Err(fail("timeout", "the node took too long to answer"))
                }
                Err(_) => return Err(fail("answer_bad", "the connection to the node broke")),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The read
// ---------------------------------------------------------------------------

pub enum Outcome {
    Certificate {
        fingerprint: String,
    },
    Read {
        fingerprint: String,
        reading: Value,
        incomplete: Vec<String>,
        failed: Map<String, Value>,
        /// Strings the gate stopped, and keys dropped because they are not on the list.
        drops: usize,
        unread: usize,
    },
}

/// Reads the node at `peer`. Without `expected` only the certificate is learned and nothing is
/// sent. With it, `login` is required.
pub fn read(
    peer: SocketAddr,
    expected: Option<String>,
    login: Option<Login>,
    deadline: Instant,
) -> Result<Outcome, Failure> {
    let pin = Arc::new(Pin {
        expected: expected.clone(),
        seen: Mutex::new(None),
        provider: Arc::new(rustls::crypto::ring::default_provider()),
    });
    let mut tls = connect(peer, &pin, deadline)?;
    let seen = pin
        .seen
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| fail("tls_failed", "the node presented no certificate"))?;
    let Some(fingerprint) = expected else {
        tls.conn.send_close_notify();
        let _ = tls.conn.complete_io(&mut tls.sock);
        return Ok(Outcome::Certificate { fingerprint: seen });
    };
    let login = login.ok_or_else(|| fail("login_malformed", "the request has no login"))?;
    let mut api = Api {
        tls,
        buf: Vec::new(),
        peer,
        pin,
        deadline,
        authorization: format!("PVEAPIToken={}={}", login.token, login.secret),
    };
    drop(login);
    let mut cut = Cut::default();
    let reading = walk(&mut api, &mut cut)?;
    Ok(Outcome::Read {
        fingerprint,
        reading,
        incomplete: cut.incomplete,
        failed: cut.failed,
        drops: cut.drops,
        unread: cut.unread,
    })
}

#[derive(Default)]
struct Cut {
    incomplete: Vec<String>,
    failed: Map<String, Value>,
    drops: usize,
    unread: usize,
}

impl Cut {
    fn mark(&mut self, what: &str) {
        if !self.incomplete.iter().any(|w| w == what) {
            self.incomplete.push(what.to_string());
        }
    }
}

/// One call that must answer: a 401 is the token refused, a 403 the token lacking a privilege.
fn must(api: &mut Api, path: &str, what: &str) -> Result<Value, Failure> {
    match api.get(path)? {
        Got::Data(v) => Ok(v),
        Got::Status(401) => Err(fail(
            "login_refused",
            "the node refused the token; check it in the vault, and that it has not expired",
        )),
        Got::Status(403) => Err(fail(
            "not_allowed",
            format!("the token may not read {what}; give it the PVEAuditor role on / (pveum acl modify / --tokens ... --roles PVEAuditor)"),
        )),
        Got::Status(s) => Err(fail("answer_bad", format!("the node answered {s} for {what}"))),
    }
}

/// One call that may fail on its own: noted in `failed`, the rest of the read goes on.
fn may(api: &mut Api, path: &str, key: String, cut: &mut Cut) -> Result<Option<Value>, Failure> {
    match api.get(path)? {
        Got::Data(v) => Ok(Some(v)),
        Got::Status(401) => Err(fail(
            "login_refused",
            "the node refused the token part way through the read",
        )),
        Got::Status(s) => {
            let message = match s {
                403 => "the token may not read this".to_string(),
                _ => format!("the node answered {s}"),
            };
            cut.failed
                .insert(key, json!({"code": if s == 403 {"not_allowed"} else {"answer_bad"}, "message": message}));
            Ok(None)
        }
    }
}

fn walk(api: &mut Api, cut: &mut Cut) -> Result<Value, Failure> {
    let version = must(api, "/api2/json/version", "the version")?;
    let status = must(api, "/api2/json/cluster/status", "the cluster's status")?;
    let resources = must(
        api,
        "/api2/json/cluster/resources?type=vm",
        "the cluster's guests",
    )?;

    let mut cluster = Value::Null;
    let mut nodes: Vec<(String, bool, bool)> = Vec::new();
    for item in status.as_array().map(Vec::as_slice).unwrap_or(&[]) {
        match item.get("type").and_then(Value::as_str) {
            Some("cluster") => {
                if let Some(name) = item
                    .get("name")
                    .and_then(Value::as_str)
                    .and_then(|n| clean_name(n, cut))
                {
                    cluster = json!({"name": name});
                }
            }
            Some("node") => {
                let Some(name) = item
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|n| node_name_ok(n))
                else {
                    cut.unread += 1;
                    continue;
                };
                if nodes.len() >= MAX_NODES {
                    cut.mark("nodes");
                    continue;
                }
                nodes.push((
                    name.to_string(),
                    flag(item.get("online")),
                    flag(item.get("local")),
                ));
            }
            _ => {}
        }
    }

    let mut out_nodes = Vec::new();
    for (name, online, local) in &nodes {
        let mut node = json!({"name": name, "online": online, "local": local});
        if *online {
            let path = format!("/api2/json/nodes/{name}/network");
            if let Some(v) = may(api, &path, format!("network:{name}"), cut)? {
                node["interfaces"] = interfaces(&v, cut);
            }
        } else {
            cut.mark("offline");
        }
        out_nodes.push(node);
    }

    let mut guests = Vec::new();
    for item in resources.as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let kind = match item.get("type").and_then(Value::as_str) {
            Some(k @ ("qemu" | "lxc")) => k,
            _ => continue,
        };
        let Some(vmid) = item
            .get("vmid")
            .and_then(Value::as_u64)
            .filter(|v| (100..=999_999_999).contains(v))
        else {
            cut.unread += 1;
            continue;
        };
        let Some(node) = item
            .get("node")
            .and_then(Value::as_str)
            .filter(|n| node_name_ok(n))
        else {
            cut.unread += 1;
            continue;
        };
        if guests.len() >= MAX_GUESTS {
            cut.mark("guests");
            break;
        }
        let online = nodes.iter().any(|(n, on, _)| n == node && *on);
        let mut g = json!({
            "vmid": vmid,
            "node": node,
            "type": kind,
            "status": state(item.get("status").and_then(Value::as_str)),
            "template": flag(item.get("template")),
        });
        if let Some(name) = item
            .get("name")
            .and_then(Value::as_str)
            .and_then(|n| clean_name(n, cut))
        {
            g["name"] = json!(name);
        }
        g["tags"] = tags(item.get("tags").and_then(Value::as_str), cut);
        if online {
            let path = format!("/api2/json/nodes/{node}/{kind}/{vmid}/config");
            if let Some(cfg) = may(api, &path, format!("config:{vmid}"), cut)? {
                guest(&mut g, &cfg, kind, cut);
            }
        }
        guests.push(g);
    }

    let version = version
        .get("version")
        .and_then(Value::as_str)
        .filter(|v| {
            v.len() <= 32
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'~' | b'+'))
        })
        .map(|v| json!(v))
        .unwrap_or(Value::Null);
    let mut reading = json!({
        "version": version,
        "cluster": cluster,
        "nodes": out_nodes,
        "guests": guests,
    });
    gate_all(&mut reading, cut);
    Ok(reading)
}

/// The detector over every string the reading copied, whatever field it is in: one it flags
/// becomes null, or leaves its list, and is counted. Names were checked as they were copied;
/// this catches a bridge, port or model that only the shape checks had passed.
fn gate_all(v: &mut Value, cut: &mut Cut) {
    match v {
        Value::String(t) if fathom_ingest::redact::looks_like_credential_bare(t) => {
            cut.drops += 1;
            *v = Value::Null;
        }
        Value::Array(items) => {
            let before = items.len();
            items.retain(|i| {
                !matches!(i, Value::String(t) if fathom_ingest::redact::looks_like_credential_bare(t))
            });
            cut.drops += before - items.len();
            items.iter_mut().for_each(|i| gate_all(i, cut));
        }
        Value::Object(m) => m.values_mut().for_each(|i| gate_all(i, cut)),
        _ => {}
    }
}

fn flag(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_u64() == Some(1),
        Some(Value::String(s)) => s == "1",
        _ => false,
    }
}

fn state(s: Option<&str>) -> &'static str {
    match s {
        Some("running") => "running",
        Some("stopped") => "stopped",
        Some("paused") | Some("suspended") => "paused",
        _ => "other",
    }
}

/// A node name as Proxmox allows it (a DNS label), and so safe in a path.
pub fn node_name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 63
        && n.as_bytes()[0].is_ascii_alphanumeric()
        && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A name or label the gate lets through, with control characters gone; `None`, counted, when
/// the gate stops it.
fn clean_name(s: &str, cut: &mut Cut) -> Option<String> {
    // A plain trim: controls out, 128 characters at most. The check for invisible and bidi
    // characters is the server's (`device_reading::refuse_hidden`, the rule a field write obeys),
    // one rule in one place; a second, weaker copy here would only look like a gate.
    let s: String = s.chars().filter(|c| !c.is_control()).take(128).collect();
    if s.trim().is_empty() {
        return None;
    }
    if fathom_ingest::redact::looks_like_credential_bare(&s) {
        cut.drops += 1;
        return None;
    }
    Some(s)
}

fn tags(s: Option<&str>, cut: &mut Cut) -> Value {
    let Some(s) = s else {
        return json!([]);
    };
    let out: Vec<String> = s
        .split([';', ',', ' '])
        .filter(|t| !t.is_empty() && t.len() <= 64)
        .filter(|t| {
            t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'.'))
        })
        .filter_map(|t| clean_name(t, cut))
        .take(32)
        .collect();
    json!(out)
}

fn iface_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b':'))
}

fn mac_ok(s: &str) -> bool {
    s.len() == 17
        && s.bytes().enumerate().all(|(i, b)| {
            if i % 3 == 2 {
                b == b':'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

/// `10.0.10.31/24` or `2001:db8::5/64`, nothing else.
fn cidr_ok(s: &str) -> bool {
    let Some((a, p)) = s.split_once('/') else {
        return false;
    };
    let Ok(ip) = a.parse::<IpAddr>() else {
        return false;
    };
    let max = if ip.is_ipv4() { 32 } else { 128 };
    p.len() <= 3 && p.parse::<u8>().is_ok_and(|n| n <= max)
}

/// A node's network, from `GET /nodes/{node}/network`: name, type, bridge ports, bond members,
/// bond mode, VLAN awareness, addresses and whether it is up. `comments` and the rest are not
/// copied.
fn interfaces(v: &Value, cut: &mut Cut) -> Value {
    const KEEP: [&str; 10] = [
        "iface",
        "type",
        "bridge_ports",
        "bridge_vlan_aware",
        "slaves",
        "bond_mode",
        "cidr",
        "cidr6",
        "active",
        "families",
    ];
    let mut out = Vec::new();
    for i in v
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .take(512)
    {
        let Some(m) = i.as_object() else { continue };
        cut.unread += m.keys().filter(|k| !KEEP.contains(&k.as_str())).count();
        let Some(name) = m
            .get("iface")
            .and_then(Value::as_str)
            .filter(|n| iface_ok(n))
        else {
            continue;
        };
        const TYPES: [&str; 9] = [
            "bridge",
            "bond",
            "eth",
            "vlan",
            "OVSBridge",
            "OVSBond",
            "OVSPort",
            "OVSIntPort",
            "alias",
        ];
        let kind = m
            .get("type")
            .and_then(Value::as_str)
            .filter(|t| TYPES.contains(t))
            .unwrap_or("other");
        let words = |k: &str| -> Vec<String> {
            m.get(k)
                .and_then(Value::as_str)
                .map(|s| {
                    s.split_whitespace()
                        .filter(|w| iface_ok(w))
                        .take(32)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut addresses = Vec::new();
        for k in ["cidr", "cidr6"] {
            if let Some(a) = m.get(k).and_then(Value::as_str).filter(|a| cidr_ok(a)) {
                addresses.push(a.to_string());
            }
        }
        let bond_mode = match m.get("bond_mode").and_then(Value::as_str) {
            Some(
                b @ ("balance-rr" | "active-backup" | "balance-xor" | "broadcast" | "802.3ad"
                | "balance-tlb" | "balance-alb" | "balance-slb" | "lacp-balance-slb"
                | "lacp-balance-tcp"),
            ) => json!(b),
            _ => Value::Null,
        };
        out.push(json!({
            "name": name,
            "type": kind,
            "ports": words("bridge_ports"),
            "members": words("slaves"),
            "bondMode": bond_mode,
            "vlanAware": flag(m.get("bridge_vlan_aware")),
            "addresses": addresses,
            "active": flag(m.get("active")),
        }));
    }
    json!(out)
}

/// The keys of a guest config the reader copies. Everything else, `description`, `cipassword`,
/// `sshkeys`, `ciuser`, `args`, `hookscript`, mount points and the rest, is never read.
pub fn config_key_kept(k: &str) -> bool {
    let indexed = |prefix: &str| {
        k.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.len() <= 2 && n.bytes().all(|b| b.is_ascii_digit()))
    };
    matches!(k, "name" | "hostname" | "template" | "tags") || indexed("net") || indexed("ipconfig")
}

/// Fills a guest from its config, through [`config_key_kept`]'s list.
fn guest(g: &mut Value, cfg: &Value, kind: &str, cut: &mut Cut) {
    let Some(m) = cfg.as_object() else { return };
    cut.unread += m.keys().filter(|k| !config_key_kept(k)).count();
    let name_key = if kind == "lxc" { "hostname" } else { "name" };
    if let Some(n) = m
        .get(name_key)
        .and_then(Value::as_str)
        .and_then(|n| clean_name(n, cut))
    {
        g["name"] = json!(n);
    }
    let mut nics = Vec::new();
    let mut keys: Vec<&String> = m
        .keys()
        .filter(|k| k.starts_with("net") && config_key_kept(k))
        .collect();
    keys.sort_by_key(|k| k[3..].parse::<u32>().unwrap_or(0));
    for k in keys {
        let Some(spec) = m.get(k.as_str()).and_then(Value::as_str) else {
            continue;
        };
        let idx = &k[3..];
        let ipconfig = m.get(&format!("ipconfig{idx}")).and_then(Value::as_str);
        if let Some(nic) = nic(k, spec, ipconfig, kind, cut) {
            nics.push(nic);
        }
    }
    g["nics"] = json!(nics);
}

/// One `netN` value, and its `ipconfigN` for a VM: model and MAC, bridge, tag and the stated
/// address. Every other option (firewall, rate, queues, trunks, mtu) is dropped.
pub fn nic_fields(spec: &str, ipconfig: Option<&str>, kind: &str) -> (Map<String, Value>, usize) {
    let mut out = Map::new();
    let mut unread = 0;
    let mut addresses: Vec<String> = Vec::new();
    // A NIC states a handful of addresses; a list of thousands is an attack on the reader's time.
    let take_ip = |v: &str, out: &mut Vec<String>| {
        if out.len() < MAX_ADDRESSES && cidr_ok(v) && !out.iter().any(|a| a == v) {
            out.push(v.to_string());
        }
    };
    let parts = spec.split(',').count();
    unread += parts.saturating_sub(MAX_OPTIONS);
    for (n, part) in spec.split(',').take(MAX_OPTIONS).enumerate() {
        let Some((key, value)) = part.split_once('=') else {
            unread += 1;
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "bridge" if iface_ok(value) => {
                out.insert("bridge".into(), json!(value));
            }
            "tag" => match value.parse::<u16>() {
                Ok(t) if (1..=4094).contains(&t) => {
                    out.insert("tag".into(), json!(t));
                }
                _ => unread += 1,
            },
            "hwaddr" | "macaddr" if mac_ok(value) => {
                out.insert("mac".into(), json!(value.to_ascii_uppercase()));
            }
            "name" if kind == "lxc" && iface_ok(value) => {
                out.insert("guestName".into(), json!(value));
            }
            "ip" | "ip6" if kind == "lxc" => take_ip(value, &mut addresses),
            // A VM's first option is `model=MAC`.
            model
                if n == 0
                    && kind == "qemu"
                    && mac_ok(value)
                    && model.len() <= 16
                    && model
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
            {
                out.insert("model".into(), json!(model));
                out.insert("mac".into(), json!(value.to_ascii_uppercase()));
            }
            _ => unread += 1,
        }
    }
    if kind == "qemu" {
        for part in ipconfig.unwrap_or("").split(',').take(MAX_OPTIONS) {
            match part.split_once('=') {
                Some(("ip" | "ip6", v)) => take_ip(v.trim(), &mut addresses),
                Some(_) => unread += 1,
                None => {}
            }
        }
    }
    out.insert("addresses".into(), json!(addresses));
    (out, unread)
}

fn nic(name: &str, spec: &str, ipconfig: Option<&str>, kind: &str, cut: &mut Cut) -> Option<Value> {
    let (mut fields, unread) = nic_fields(spec, ipconfig, kind);
    cut.unread += unread;
    fields.insert("name".into(), json!(name));
    Some(Value::Object(fields))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_and_its_secret_are_only_what_pveum_makes() {
        assert!(token_ok("fathom@pve!reader"));
        assert!(token_ok("svc.read@pam!fathom-2026"));
        // Proxmox's user rule is wider than letters and digits (attack round, card d57).
        assert!(token_ok("ops+fathom@pve!reader"));
        for bad in [
            "fathom@pve",
            "fathom!reader",
            "@pve!reader",
            "fathom@pve!",
            "fathom@pve!1reader",
            "fathom@pve!reader\r\nX-Evil: 1",
            "fathom@pve!rea der",
            "fathom@pve!reader=x",
            "fat:hom@pve!reader",
            "fat/hom@pve!reader",
            "fathom@1pve!reader",
            "fathom@pve!reader\u{0}",
        ] {
            assert!(!token_ok(bad), "{bad:?}");
        }
        assert!(secret_ok("5b1e9c3a-0f4d-4b8e-9a71-2c6d8e0f1a23"));
        for bad in [
            "5b1e9c3a0f4d4b8e9a712c6d8e0f1a23",
            "5b1e9c3a-0f4d-4b8e-9a71-2c6d8e0f1a2",
            "5b1e9c3a-0f4d-4b8e-9a71-2c6d8e0f1a2\n",
            "zb1e9c3a-0f4d-4b8e-9a71-2c6d8e0f1a23",
        ] {
            assert!(!secret_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_fingerprint_is_proxmoxs_colon_hex() {
        let fp = fingerprint(b"a certificate");
        assert!(fingerprint_ok(&fp), "{fp}");
        assert!(!fingerprint_ok(&fp.to_lowercase()));
        assert!(!fingerprint_ok(&fp[3..]));
    }

    /// The config keys Proxmox writes secrets and free text under are never copied, whatever
    /// else changes (qm(1) and pct(1): cipassword, sshkeys, ciuser, description, args, hookscript).
    #[test]
    fn only_listed_config_keys_are_copied() {
        for kept in [
            "name",
            "hostname",
            "template",
            "tags",
            "net0",
            "net31",
            "ipconfig0",
        ] {
            assert!(config_key_kept(kept), "{kept}");
        }
        for dropped in [
            "description",
            "cipassword",
            "sshkeys",
            "ciuser",
            "args",
            "hookscript",
            "cicustom",
            "net",
            "netx",
            "net100",
            "ipconfig",
            "smbios1",
            "rootfs",
            "mp0",
            "lxc.environment",
            "password",
            "agent",
        ] {
            assert!(!config_key_kept(dropped), "{dropped}");
        }
    }

    #[test]
    fn a_vms_and_a_containers_nic_keep_bridge_tag_mac_and_stated_address() {
        let (m, unread) = nic_fields(
            "virtio=BC:24:11:aa:bb:3a,bridge=vmbr0,firewall=1,tag=10,rate=50",
            Some("ip=10.0.10.31/24,gw=10.0.10.1"),
            "qemu",
        );
        assert_eq!(m["model"], "virtio");
        assert_eq!(m["mac"], "BC:24:11:AA:BB:3A");
        assert_eq!(m["bridge"], "vmbr0");
        assert_eq!(m["tag"], 10);
        assert_eq!(m["addresses"], json!(["10.0.10.31/24"]));
        assert_eq!(unread, 3, "firewall, rate and gw are not copied");

        let (m, _) = nic_fields(
            "name=eth0,bridge=vmbr0,hwaddr=BC:24:11:00:00:53,ip=10.0.30.53/24,gw=10.0.30.1,tag=30,type=veth",
            None,
            "lxc",
        );
        assert_eq!(m["guestName"], "eth0");
        assert_eq!(m["mac"], "BC:24:11:00:00:53");
        assert_eq!(m["tag"], 30);
        assert_eq!(m["addresses"], json!(["10.0.30.53/24"]));

        let (m, _) = nic_fields(
            "virtio=BC:24:11:00:00:01,bridge=vmbr0",
            Some("ip=dhcp"),
            "qemu",
        );
        assert_eq!(m["addresses"], json!([]));
        let (m, _) = nic_fields("virtio=nope,bridge=vm br0,tag=5000", None, "qemu");
        assert!(m.get("mac").is_none() && m.get("bridge").is_none() && m.get("tag").is_none());
    }

    /// Rule 2: values Proxmox itself accepts. A VM name or an LXC hostname is a DNS name
    /// (qemu-server `PVE/QemuServer.pm` `name` is `dns-name`; pve-common `JSONSchema.pm`'s
    /// `dns-name`; pve-container `PVE/LXC/Config.pm` `hostname`; read 2026-12-11), so a secret
    /// can only arrive there DNS-shaped: a hash or a hex key pasted as the name.
    #[test]
    fn a_name_the_gate_reads_as_a_password_is_dropped() {
        let mut cut = Cut::default();
        assert_eq!(clean_name("gitea", &mut cut).as_deref(), Some("gitea"));
        assert_eq!(
            clean_name("5f4dcc3b5aa765d61d8327deb882cf99", &mut cut),
            None
        );
        assert_eq!(cut.drops, 1);
        // Controls are trimmed here. Marks that turn text around are left for the server, whose
        // check withholds the whole text (one rule in one place).
        assert_eq!(
            clean_name("gi\u{0007}tea", &mut cut).as_deref(),
            Some("gitea")
        );
        assert_eq!(
            clean_name("gitea\u{202E}exe.", &mut cut).as_deref(),
            Some("gitea\u{202E}exe.")
        );
    }

    /// The bridge a NIC names passes only the shape check as it is copied; the last pass gates
    /// every string, whatever its field.
    #[test]
    fn every_copied_string_is_gated_whatever_its_field() {
        let mut cut = Cut::default();
        let mut v = json!({"nics": [{"bridge": "5f4dcc3b5aa765d61d8327deb882cf99", "name": "net0"}], "ports": ["bond0", "5f4dcc3b5aa765d61d8327deb882cf99"]});
        gate_all(&mut v, &mut cut);
        assert_eq!(
            v,
            json!({"nics": [{"bridge": null, "name": "net0"}], "ports": ["bond0"]})
        );
        assert_eq!(cut.drops, 2);
    }

    /// A NIC with thousands of addresses costs no more than one with sixteen (attack round, card d57).
    #[test]
    fn a_nics_addresses_and_options_are_capped() {
        let spec: String = (0..5000)
            .map(|i| format!("ip=10.{}.{}.{}/24,", i / 65536, (i / 256) % 256, i % 256))
            .collect::<String>()
            + "bridge=vmbr0";
        let started = std::time::Instant::now();
        let (m, unread) = nic_fields(&spec, None, "lxc");
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
        assert!(m["addresses"].as_array().unwrap().len() <= MAX_ADDRESSES);
        assert!(unread >= 5000 - MAX_OPTIONS);
    }

    #[test]
    fn a_node_name_must_be_safe_in_a_path() {
        assert!(node_name_ok("pve-01"));
        for bad in ["", "-pve", "pve/../x", "pve 1", "pve%2f", "pve.local"] {
            assert!(!node_name_ok(bad), "{bad:?}");
        }
    }
}
