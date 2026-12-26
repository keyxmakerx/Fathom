//! Reading NetBird over its API (ADR-0114). HTTPS GET only, to a fixed list of paths built here,
//! never named by a job; the reader has no POST, PUT, PATCH or DELETE.
//!
//! Three things differ from the Proxmox reader (ADR-0103), each for a reason in the ADR:
//!
//! - **Where it connects.** A self-hosted NetBird is an address inside a range a Steward listed,
//!   as for any device. NetBird Cloud is a public name: the name is resolved **once**
//!   ([`resolve_public`]), every answer must be a public address, and the connection goes to the
//!   first only, with the name used for the handshake. A second lookup is never made, so an
//!   answer that changes between lookups cannot steer it (the director's rebind test).
//! - **Which certificate.** [`Kind::Exact`] is ADR-0103's pin. [`Kind::PublicCa`] is for a
//!   certificate that renews: the chain must verify to a root list **shipped in Fathom**, the leaf
//!   must name the host, and the key that signed the leaf must be one of up to four a Steward
//!   confirmed (Let's Encrypt rotates among four, and its backups may start "without warning").
//!   With none confirmed the reader learns what it was shown and sends nothing.
//! - **What it copies.** Every answer is read through [`pick`]ed fields only. A sign-in is a
//!   boolean (`enabled`) and no password, PIN or header value is ever read into a variable. See
//!   ADR-0114 §3.

use std::io::Write;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use serde_json::{json, Map, Value};

use crate::address;
use crate::proxmox::{fail, fingerprint, remaining, wipe, Failure, Timed};

/// The most one API answer may be.
pub const MAX_ANSWER: usize = 4 * 1024 * 1024;
/// The most networks one read covers; a 51st is counted and said.
pub const MAX_NETWORKS: usize = 50;
/// The most issuing keys a Steward may confirm for one host.
pub const MAX_KEYS: usize = 4;
/// The most items kept from any one list.
pub const MAX_ITEMS: usize = 5000;
/// Between calls: 600 ms keeps a full read of 50 networks (about 110 calls) under Cloud's 120 a minute.
pub const PACE: Duration = Duration::from_millis(600);
/// How long the reader waits for the connection and the handshake.
pub const CONNECT: Duration = Duration::from_secs(15);
/// The only port. Self-hosted instances answer on 443 as well; a range may not change it.
pub const PORT: u16 = 443;

// ---------------------------------------------------------------------------
// The login
// ---------------------------------------------------------------------------

/// A personal access token of an Auditor service user, for one job only. Wiped when dropped.
pub struct Login {
    token: String,
}

impl Drop for Login {
    fn drop(&mut self) {
        wipe(&mut self.token);
    }
}

impl Login {
    /// Refused unless shaped as NetBird makes one (`nbp_` and letters and digits), so nothing a
    /// vault entry holds can add a line to the request.
    pub fn new(token: &str) -> Result<Login, Failure> {
        if !token_ok(token) {
            return Err(fail(
                "login_malformed",
                "the login's secret is not a NetBird personal access token (it starts nbp_)",
            ));
        }
        Ok(Login {
            token: token.to_string(),
        })
    }
}

/// `nbp_` and at least 20 letters and digits, nothing else (the shape the redaction gate also
/// stops, `fathom_ingest::redact::netbird_token`).
pub fn token_ok(t: &str) -> bool {
    t.len() <= 128
        && t.strip_prefix("nbp_")
            .is_some_and(|r| r.len() >= 20 && r.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// A DNS name a Steward may enter: letters, digits, `-` and `.`, at least two labels, none empty,
/// not an IP address. Lower case.
pub fn host_ok(h: &str) -> bool {
    h.len() <= 253
        && h.contains('.')
        && h.parse::<IpAddr>().is_err()
        && h.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// A network id as it goes into a path.
pub fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// ---------------------------------------------------------------------------
// Where it may connect
// ---------------------------------------------------------------------------

/// Looks a name up. The system's resolver in a read; a stand-in in the tests.
pub trait Resolver {
    fn lookup(&self, host: &str) -> std::io::Result<Vec<IpAddr>>;
}

/// The operating system's resolver.
pub struct System;

impl Resolver for System {
    fn lookup(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        Ok((host, PORT).to_socket_addrs()?.map(|a| a.ip()).collect())
    }
}

/// Why this address is not a public one, or `None` when it is. Everything [`address::refused`]
/// refuses, and the blocks that are not routed on the public internet: private, shared (CGNAT),
/// documentation, benchmarking and unique local. IANA special-purpose registries (IPv4 and IPv6),
/// the list `address.rs` already follows, read 2026-11-02.
pub fn not_public(ip: IpAddr) -> Option<&'static str> {
    if let Some(why) = address::refused(ip) {
        return Some(why);
    }
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            match (o[0], o[1], o[2]) {
                (10, _, _) => Some("a private address"),
                (172, 16..=31, _) => Some("a private address"),
                (192, 168, _) => Some("a private address"),
                (100, 64..=127, _) => Some("a shared (carrier-grade NAT) address"),
                (192, 0, 0) => Some("a reserved protocol address"),
                (192, 0, 2) | (198, 51, 100) | (203, 0, 113) => Some("a documentation address"),
                (198, 18..=19, _) => Some("a benchmarking address"),
                _ => None,
            }
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return not_public(IpAddr::V4(v4));
            }
            let s = v6.segments();
            if s[0] & 0xfe00 == 0xfc00 {
                Some("a unique local address")
            } else if s[0] == 0x2001 && s[1] == 0x0db8 {
                Some("a documentation address")
            } else if s[0] == 0x0064 && s[1] == 0xff9b {
                Some("a translation-prefix address")
            } else {
                None
            }
        }
    }
}

/// Looks `host` up **once** and answers the address the read connects to: the first one, after
/// every address in the answer has been found public. One that is not stops the read.
pub fn resolve_public(host: &str, resolver: &dyn Resolver) -> Result<IpAddr, Failure> {
    let found = resolver.lookup(host).map_err(|_| {
        fail(
            "unreachable",
            format!("the reader could not look up {host}"),
        )
    })?;
    let first = *found
        .first()
        .ok_or_else(|| fail("unreachable", format!("{host} has no address")))?;
    for ip in &found {
        if let Some(why) = not_public(*ip) {
            return Err(fail(
                "address_refused",
                format!("{host} answers {ip}, {why}; a public NetBird host must answer public addresses only"),
            ));
        }
    }
    Ok(first)
}

// ---------------------------------------------------------------------------
// Which certificate
// ---------------------------------------------------------------------------

/// How a host's certificate is trusted (ADR-0114 §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One certificate, by its SHA-256 (ADR-0103's rule).
    Exact,
    /// A chain to a root Fathom ships, signed by one of the confirmed issuing keys.
    PublicCa,
}

/// The trust a job carries. `confirmed` empty means learn: nothing is sent.
#[derive(Clone, Debug)]
pub struct Trust {
    pub kind: Kind,
    /// Exact: at most one certificate fingerprint. PublicCa: up to [`MAX_KEYS`] issuing-key
    /// fingerprints (SHA-256 of the key's SubjectPublicKeyInfo).
    pub confirmed: Vec<String>,
}

/// One DER element: its tag, the whole element, its content, and what follows it.
type Tlv<'a> = (u8, &'a [u8], &'a [u8], &'a [u8]);

fn tlv(b: &[u8]) -> Option<Tlv<'_>> {
    let tag = *b.first()?;
    let l0 = *b.get(1)?;
    let (head, len) = if l0 < 0x80 {
        (2, usize::from(l0))
    } else {
        let n = usize::from(l0 & 0x7f);
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for i in 0..n {
            len = (len << 8) | usize::from(*b.get(2 + i)?);
        }
        (2 + n, len)
    };
    let end = head.checked_add(len)?;
    Some((tag, b.get(..end)?, b.get(head..end)?, b.get(end..)?))
}

/// The parts of a certificate the issuing-key rule needs, each as a whole TLV.
struct Parts<'a> {
    issuer: &'a [u8],
    subject: &'a [u8],
    spki: &'a [u8],
}

fn parts(der: &[u8]) -> Option<Parts<'_>> {
    let (_, _, cert, _) = tlv(der)?;
    let (_, _, tbs, _) = tlv(cert)?;
    let mut rest = tbs;
    let (t, _, _, r) = tlv(rest)?;
    if t == 0xA0 {
        rest = r;
    }
    let (_, _, _, r) = tlv(rest)?; // serial
    let (_, _, _, r) = tlv(r)?; // signature algorithm
    let (_, issuer, _, r) = tlv(r)?;
    let (_, _, _, r) = tlv(r)?; // validity
    let (_, subject, _, r) = tlv(r)?;
    let (_, spki, _, _) = tlv(r)?;
    Some(Parts {
        issuer,
        subject,
        spki,
    })
}

/// A name's common name, for the Steward to read, with only printable ASCII kept.
fn common_name(name: &[u8]) -> String {
    let oid = [0x55u8, 0x04, 0x03];
    let at = name.windows(3).position(|w| w == oid);
    let Some(at) = at else {
        return String::new();
    };
    let after = &name[at + 3..];
    match tlv(after) {
        Some((0x0c | 0x13 | 0x16, _, content, _)) => content
            .iter()
            .copied()
            .filter(|b| b.is_ascii_graphic() || *b == b' ')
            .take(64)
            .map(char::from)
            .collect(),
        _ => String::new(),
    }
}

/// An issuing key as a Steward sees it: its fingerprint and the issuer's common name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issuer {
    pub key: String,
    pub name: String,
}

/// The keys that signed `leaf`, from the certificates the server sent, and failing those from the
/// roots in `roots` (a certificate issued straight from a root, which the server does not send).
fn issuers(leaf: &[u8], sent: &[CertificateDer<'_>], roots: &RootCertStore) -> Vec<Issuer> {
    let Some(leaf) = parts(leaf) else {
        return Vec::new();
    };
    let mut out: Vec<Issuer> = sent
        .iter()
        .filter_map(|c| parts(c.as_ref()))
        .filter(|p| p.subject == leaf.issuer)
        .map(|p| Issuer {
            key: fingerprint(p.spki),
            name: common_name(p.subject),
        })
        .collect();
    if out.is_empty() {
        // A trust anchor holds the subject and key as the content of their SEQUENCEs; the issuer
        // is compared the same way, and the key is hashed as a whole SubjectPublicKeyInfo.
        let issuer_content = tlv(leaf.issuer).map(|t| t.2).unwrap_or_default();
        for a in &roots.roots {
            if a.subject.as_ref() == issuer_content {
                let content = a.subject_public_key_info.as_ref();
                let mut whole = vec![0x30];
                whole.extend(der_len(content.len()));
                whole.extend_from_slice(content);
                out.push(Issuer {
                    key: fingerprint(&whole),
                    name: common_name(leaf.issuer),
                });
            }
        }
    }
    out.dedup();
    out
}

fn der_len(n: usize) -> Vec<u8> {
    if n < 0x80 {
        vec![n as u8]
    } else {
        let b = n.to_be_bytes();
        let skip = b.iter().take_while(|x| **x == 0).count();
        let mut v = vec![0x80 | (b.len() - skip) as u8];
        v.extend_from_slice(&b[skip..]);
        v
    }
}

/// What the handshake showed, for the Steward and for the reading's record.
#[derive(Default, Clone, Debug)]
pub struct Seen {
    /// SHA-256 of the leaf certificate.
    pub certificate: Option<String>,
    /// The issuing keys of the chain.
    pub issuers: Vec<Issuer>,
    /// Why the chain did not verify to a root, when it did not.
    pub untrusted: Option<String>,
}

struct Check {
    trust: Trust,
    roots: Arc<RootCertStore>,
    webpki: Arc<WebPkiServerVerifier>,
    seen: Mutex<Seen>,
    provider: Arc<CryptoProvider>,
}

impl std::fmt::Debug for Check {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Check")
    }
}

impl ServerCertVerifier for Check {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let leaf = fingerprint(end_entity.as_ref());
        let keys = issuers(end_entity.as_ref(), intermediates, &self.roots);
        {
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            seen.certificate = Some(leaf.clone());
            seen.issuers = keys.clone();
        }
        let learning = self.trust.confirmed.is_empty();
        match self.trust.kind {
            Kind::Exact => {
                if learning || self.trust.confirmed.contains(&leaf) {
                    Ok(rustls::client::danger::ServerCertVerified::assertion())
                } else {
                    Err(rustls::Error::General("certificate_changed".into()))
                }
            }
            Kind::PublicCa => {
                if let Err(e) = self.webpki.verify_server_cert(
                    end_entity,
                    intermediates,
                    server_name,
                    ocsp,
                    now,
                ) {
                    let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
                    seen.untrusted = Some(format!("{e:?}"));
                    return Err(e);
                }
                if learning || keys.iter().any(|k| self.trust.confirmed.contains(&k.key)) {
                    Ok(rustls::client::danger::ServerCertVerified::assertion())
                } else {
                    Err(rustls::Error::General("issuer_not_confirmed".into()))
                }
            }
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

/// The root list Fathom ships (Mozilla's, `webpki-roots`), never the host's own store.
pub fn shipped_roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots
}

// ---------------------------------------------------------------------------
// One GET over its own connection
// ---------------------------------------------------------------------------

/// Everything one read needs to open a connection.
pub struct Site {
    /// The DNS name: for the handshake and the Host header.
    pub host: String,
    /// The one address the connection goes to.
    pub addr: SocketAddr,
    check: Arc<Check>,
}

impl Site {
    pub fn new(
        host: &str,
        addr: SocketAddr,
        trust: Trust,
        roots: RootCertStore,
    ) -> Result<Site, Failure> {
        if !host_ok(host) {
            return Err(fail("refused", "the host is not a DNS name"));
        }
        if trust.confirmed.len() > MAX_KEYS
            || (trust.kind == Kind::Exact && trust.confirmed.len() > 1)
        {
            return Err(fail(
                "refused",
                "more keys are confirmed than a host may hold",
            ));
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let roots = Arc::new(roots);
        let webpki =
            WebPkiServerVerifier::builder_with_provider(Arc::clone(&roots), Arc::clone(&provider))
                .build()
                .map_err(|_| fail("tls_failed", "the reader could not set up TLS"))?;
        Ok(Site {
            host: host.to_string(),
            addr,
            check: Arc::new(Check {
                trust,
                roots,
                webpki,
                seen: Mutex::new(Seen::default()),
                provider,
            }),
        })
    }

    /// What the handshakes have shown so far.
    pub fn seen(&self) -> Seen {
        self.check
            .seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn connect(
        &self,
        deadline: Instant,
    ) -> Result<rustls::StreamOwned<ClientConnection, Timed>, Failure> {
        let config =
            ClientConfig::builder_with_provider(Arc::clone(&self.check.provider))
                .with_safe_default_protocol_versions()
                .map_err(|_| fail("tls_failed", "the reader could not set up TLS"))?
                .dangerous()
                .with_custom_certificate_verifier(
                    Arc::clone(&self.check) as Arc<dyn ServerCertVerifier>
                )
                .with_no_client_auth();
        let wait = remaining(deadline)?.min(CONNECT);
        let tcp = TcpStream::connect_timeout(&self.addr, wait).map_err(|_| {
            fail(
                "unreachable",
                format!("the reader could not reach {} at {}", self.host, self.addr),
            )
        })?;
        let name = ServerName::try_from(self.host.clone())
            .map_err(|_| fail("refused", "the host is not a DNS name"))?;
        let conn = ClientConnection::new(Arc::new(config), name)
            .map_err(|_| fail("tls_failed", "the reader could not start TLS"))?;
        let mut tls = rustls::StreamOwned::new(conn, Timed::new(tcp, deadline));
        while tls.conn.is_handshaking() {
            if let Err(e) = tls.conn.complete_io(&mut tls.sock) {
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) {
                    return Err(fail("timeout", "NetBird took too long to answer"));
                }
                return Err(self.handshake_failure(&e));
            }
        }
        Ok(tls)
    }

    fn handshake_failure(&self, e: &std::io::Error) -> Failure {
        let said = e.to_string();
        let seen = self.seen();
        let names = |s: &Seen| {
            s.issuers
                .iter()
                .map(|i| format!("{} ({})", i.name, i.key))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if said.contains("issuer_not_confirmed") {
            return Failure {
                code: "issuer_not_confirmed",
                message: format!(
                    "the certificate was signed by a key nobody confirmed: {}; a Steward must add it to the host's keys",
                    names(&seen)
                ),
                certificate: seen.certificate,
            };
        }
        if said.contains("certificate_changed") {
            return Failure {
                code: "certificate_changed",
                message: format!(
                    "the host's certificate is now {}; someone must confirm it again",
                    seen.certificate.clone().unwrap_or_default()
                ),
                certificate: seen.certificate,
            };
        }
        if seen.untrusted.is_some() {
            return fail(
                "certificate_untrusted",
                "the certificate does not verify to a root Fathom trusts for that name, or is out of date",
            );
        }
        fail("tls_failed", "TLS to the host failed")
    }

    /// Learns the certificate and the issuing keys, and closes before anything is sent.
    pub fn learn(&self, deadline: Instant) -> Result<Seen, Failure> {
        let mut tls = self.connect(deadline)?;
        tls.conn.send_close_notify();
        let _ = tls.conn.complete_io(&mut tls.sock);
        Ok(self.seen())
    }

    /// One GET: the answer's JSON, or the status it failed with.
    fn get(&self, path: &str, authorization: &str, deadline: Instant) -> Result<Got, Failure> {
        let mut tls = self.connect(deadline)?;
        let mut out = fathom_http1::request(
            "GET",
            &self.host,
            path,
            &[("Authorization", authorization)],
            &[],
        )
        .map_err(|_| fail("refused", "the request held a line break"))?;
        let wrote = tls.write_all(&out).and_then(|()| tls.flush());
        out.iter_mut().for_each(|b| *b = 0);
        wrote.map_err(|_| fail("answer_bad", "the connection to the host broke"))?;
        let raw = fathom_http1::read_to_close(&mut tls, MAX_ANSWER).map_err(|e| match e {
            fathom_http1::ReadFailed::TooLarge => {
                fail("too_large", "NetBird answered more than the reader reads")
            }
            fathom_http1::ReadFailed::TimedOut => {
                fail("timeout", "NetBird took too long to answer")
            }
            fathom_http1::ReadFailed::Broken => {
                fail("answer_bad", "the connection to the host broke")
            }
        })?;
        let answer = fathom_http1::parse_answer(&raw, MAX_ANSWER).map_err(|r| match r {
            fathom_http1::Refusal::Redirect => fail(
                "refused",
                "the host redirects; the reader follows no redirect",
            ),
            fathom_http1::Refusal::TooLarge => {
                fail("too_large", "NetBird answered more than the reader reads")
            }
            _ => fail(
                "answer_bad",
                "the host's answer was not HTTP the reader reads",
            ),
        })?;
        if answer.status != 200 {
            return Ok(Got::Status(answer.status));
        }
        let v: Value = serde_json::from_slice(&answer.body)
            .map_err(|_| fail("answer_bad", "the host's answer was not JSON"))?;
        Ok(Got::Data(v))
    }
}

enum Got {
    Data(Value),
    Status(u16),
}

// ---------------------------------------------------------------------------
// The read
// ---------------------------------------------------------------------------

pub enum Outcome {
    /// Nothing was confirmed: what the handshake showed. No token was sent.
    Learned(Seen),
    Read {
        seen: Seen,
        reading: Value,
        incomplete: Vec<String>,
        failed: Map<String, Value>,
        drops: usize,
        /// Policy rules and targets the model does not hold, counted, never copied.
        not_modelled: Map<String, Value>,
    },
}

#[derive(Default)]
struct Cut {
    incomplete: Vec<String>,
    failed: Map<String, Value>,
    drops: usize,
    not_modelled: Map<String, Value>,
}

impl Cut {
    fn mark(&mut self, what: &str) {
        if !self.incomplete.iter().any(|w| w == what) {
            self.incomplete.push(what.to_string());
        }
    }
    fn count(&mut self, what: &str) {
        let n = self
            .not_modelled
            .get(what)
            .and_then(Value::as_u64)
            .unwrap_or(0);
        self.not_modelled.insert(what.to_string(), json!(n + 1));
    }
}

/// What a read does: whether to read `/api/routes` too, and the pause between calls.
pub struct Plan {
    pub routes: bool,
    pub pace: Duration,
}

/// Reads NetBird. With nothing confirmed the certificate is learned and nothing is sent.
pub fn read(
    site: &Site,
    login: Option<Login>,
    plan: &Plan,
    deadline: Instant,
) -> Result<Outcome, Failure> {
    if site.check.trust.confirmed.is_empty() {
        return Ok(Outcome::Learned(site.learn(deadline)?));
    }
    let login = login.ok_or_else(|| fail("login_malformed", "the request has no login"))?;
    let mut authorization = format!("Token {}", login.token);
    drop(login);
    let mut cut = Cut::default();
    let result = walk(site, &authorization, plan, deadline, &mut cut);
    wipe(&mut authorization);
    let reading = result?;
    Ok(Outcome::Read {
        seen: site.seen(),
        reading,
        incomplete: cut.incomplete,
        failed: cut.failed,
        drops: cut.drops,
        not_modelled: cut.not_modelled,
    })
}

struct Caller<'a> {
    site: &'a Site,
    authorization: &'a str,
    pace: Duration,
    deadline: Instant,
    first: bool,
}

impl Caller<'_> {
    fn get(&mut self, path: &str) -> Result<Got, Failure> {
        if !self.first {
            let wait = self.pace.min(remaining(self.deadline)?);
            std::thread::sleep(wait);
        }
        self.first = false;
        self.site.get(path, self.authorization, self.deadline)
    }

    /// A call that must answer: 401 is the token refused, 403 the role lacking.
    fn must(&mut self, path: &str, what: &str) -> Result<Value, Failure> {
        match self.get(path)? {
            Got::Data(v) => Ok(v),
            Got::Status(401) => Err(fail(
                "login_refused",
                "NetBird refused the token; check it in the vault, and that it has not expired",
            )),
            Got::Status(403) => Err(fail(
                "not_allowed",
                format!("the token may not read {what}; use the token of a service user with the Auditor role"),
            )),
            Got::Status(s) => Err(fail("answer_bad", format!("NetBird answered {s} for {what}"))),
        }
    }

    /// A call that may fail on its own: noted in `failed`, the rest of the read goes on.
    fn may(&mut self, path: &str, key: &str, cut: &mut Cut) -> Result<Option<Value>, Failure> {
        match self.get(path)? {
            Got::Data(v) => Ok(Some(v)),
            Got::Status(401) => Err(fail(
                "login_refused",
                "NetBird refused the token part way through the read",
            )),
            Got::Status(s) => {
                cut.failed.insert(
                    key.to_string(),
                    json!({"code": if s == 403 {"not_allowed"} else {"answer_bad"}, "message": if s == 403 {"the token may not read this".to_string()} else {format!("NetBird answered {s}")}}),
                );
                cut.mark(key);
                Ok(None)
            }
        }
    }
}

fn walk(
    site: &Site,
    authorization: &str,
    plan: &Plan,
    deadline: Instant,
    cut: &mut Cut,
) -> Result<Value, Failure> {
    let mut api = Caller {
        site,
        authorization,
        pace: plan.pace,
        deadline,
        first: true,
    };
    let peers = api.must("/api/peers", "peers")?;
    let groups = api.must("/api/groups", "groups")?;
    let policies = api.must("/api/policies", "policies")?;
    let networks = api.must("/api/networks", "networks")?;

    let mut nets = Vec::new();
    let list = items(&networks);
    if list.len() > MAX_NETWORKS {
        cut.mark("networks");
    }
    for n in list.iter().take(MAX_NETWORKS) {
        let Some(id) = n.get("id").and_then(Value::as_str).filter(|i| id_ok(i)) else {
            cut.mark("networks");
            continue;
        };
        let resources = api.may(
            &format!("/api/networks/{id}/resources"),
            &format!("resources of {id}"),
            cut,
        )?;
        let routers = api.may(
            &format!("/api/networks/{id}/routers"),
            &format!("routers of {id}"),
            cut,
        )?;
        nets.push(json!({
            "id": id,
            "name": text(n.get("name"), cut),
            "resources": resources.as_ref().map(|r| resource_list(r, cut)).unwrap_or_else(|| json!([])),
            "routers": routers.as_ref().map(|r| router_list(r, cut)).unwrap_or_else(|| json!([])),
        }));
    }

    let services = api.may("/api/reverse-proxies/services", "services", cut)?;
    let routes = if plan.routes {
        api.may("/api/routes", "routes", cut)?
    } else {
        None
    };

    Ok(json!({
        "peers": peer_list(&peers, cut),
        "groups": group_list(&groups, cut),
        "policies": policy_list(&policies, cut),
        "networks": nets,
        "services": services.as_ref().map(|s| service_list(s, cut)).unwrap_or_else(|| json!([])),
        "routes": routes.as_ref().map(|r| route_list(r, cut)),
    }))
}

// ---------------------------------------------------------------------------
// Named fields only
// ---------------------------------------------------------------------------

fn items(v: &Value) -> Vec<&Value> {
    v.as_array()
        .map(|a| a.iter().take(MAX_ITEMS).collect())
        .unwrap_or_default()
}

/// A string the gate lets through, with control characters gone and 128 characters at most;
/// `null`, counted, when the redaction gate stops it. Hidden and bidi characters are the
/// server's to stop (ADR-0103 §3.5): one rule in one place.
fn text(v: Option<&Value>, cut: &mut Cut) -> Value {
    let Some(s) = v.and_then(Value::as_str) else {
        return Value::Null;
    };
    let s: String = s.chars().filter(|c| !c.is_control()).take(128).collect();
    if s.trim().is_empty() {
        return Value::Null;
    }
    // A UUID anywhere in a NetBird name is a setup key's shape, and the server refuses it in every
    // NetBird field (ADR-0113), so the reader drops it here and counts it rather than offer what
    // could not be accepted.
    if fathom_ingest::redact::looks_like_credential_bare(&s)
        || fathom_ingest::redact::contains_uuid_shape(&s)
    {
        cut.drops += 1;
        return Value::Null;
    }
    Value::String(s)
}

/// An id NetBird made: letters, digits, `_` and `-`, so nothing in it can be read as a secret
/// shape or put a character into a path.
fn ident(v: Option<&Value>) -> Value {
    match v.and_then(Value::as_str) {
        Some(s) if id_ok(s) => Value::String(s.to_string()),
        _ => Value::Null,
    }
}

fn flag(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true)))
}

fn names_of(v: Option<&Value>, cut: &mut Cut) -> Value {
    let list: Vec<Value> = v
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .take(MAX_ITEMS)
                .map(|g| text(g.get("name"), cut))
                .collect()
        })
        .unwrap_or_default();
    Value::Array(list.into_iter().filter(|n| !n.is_null()).collect())
}

fn ids_of(v: Option<&Value>) -> Value {
    let list: Vec<Value> = v
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .take(MAX_ITEMS)
                .map(|g| match g {
                    Value::String(_) => ident(Some(g)),
                    _ => ident(g.get("id")),
                })
                .collect()
        })
        .unwrap_or_default();
    Value::Array(list.into_iter().filter(|n| !n.is_null()).collect())
}

/// An IP address as text, nothing else.
fn address(v: Option<&Value>) -> Value {
    match v
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<IpAddr>().ok())
    {
        Some(ip) => Value::String(ip.to_string()),
        None => Value::Null,
    }
}

fn peer_list(v: &Value, cut: &mut Cut) -> Value {
    Value::Array(
        items(v)
            .into_iter()
            .map(|p| {
                json!({
                    "id": ident(p.get("id")),
                    "name": text(p.get("name"), cut),
                    "hostname": text(p.get("hostname"), cut),
                    "ip": address(p.get("ip")),
                    "groups": names_of(p.get("groups"), cut),
                })
            })
            .filter(|p| !p["id"].is_null())
            .collect(),
    )
}

fn group_list(v: &Value, cut: &mut Cut) -> Value {
    Value::Array(
        items(v)
            .into_iter()
            .map(|g| {
                json!({
                    "id": ident(g.get("id")),
                    "name": text(g.get("name"), cut),
                    "peers": ids_of(g.get("peers")),
                    "resources": ids_of(g.get("resources")),
                })
            })
            .filter(|g| !g["name"].is_null())
            .collect(),
    )
}

fn protocol(s: Option<&str>) -> Option<&'static str> {
    match s {
        Some("all") => Some("all"),
        Some("tcp") => Some("tcp"),
        Some("udp") => Some("udp"),
        Some("icmp") => Some("icmp"),
        _ => None,
    }
}

fn policy_list(v: &Value, cut: &mut Cut) -> Value {
    let mut out = Vec::new();
    for p in items(v) {
        let name = text(p.get("name"), cut);
        if name.is_null() {
            continue;
        }
        let mut rules = Vec::new();
        for r in p
            .get("rules")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(MAX_ITEMS)
        {
            // What the model holds: an accept rule between groups, or from groups to a resource,
            // over all, tcp, udp or icmp. Anything else is counted and left out; never guessed.
            if r.get("action").and_then(Value::as_str) != Some("accept") {
                cut.count("rules that are not accept");
                continue;
            }
            let Some(proto) = protocol(r.get("protocol").and_then(Value::as_str)) else {
                cut.count("rules for a protocol the design has no word for");
                continue;
            };
            if r.get("sourceResource").is_some_and(|x| !x.is_null()) {
                cut.count("rules from a resource");
                continue;
            }
            let ports: Vec<Value> = r
                .get("ports")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .take(64)
                        .filter_map(Value::as_str)
                        .filter(|s| s.len() <= 11 && s.bytes().all(|b| b.is_ascii_digit()))
                        .map(|s| Value::String(s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let ranges: Vec<Value> = r
                .get("port_ranges")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .take(64)
                        .filter_map(|x| {
                            let s = x.get("start").and_then(Value::as_u64)?;
                            let e = x.get("end").and_then(Value::as_u64)?;
                            ((1..=65535).contains(&s) && (s..=65535).contains(&e))
                                .then(|| json!([s, e]))
                        })
                        .collect()
                })
                .unwrap_or_default();
            rules.push(json!({
                "enabled": flag(r.get("enabled")),
                "bidirectional": flag(r.get("bidirectional")),
                "protocol": proto,
                "ports": ports,
                "portRanges": ranges,
                "sources": names_of(r.get("sources"), cut),
                "destinations": names_of(r.get("destinations"), cut),
                "destinationResource": r.get("destinationResource").map(|x| ident(x.get("id"))).unwrap_or(Value::Null),
            }));
        }
        out.push(json!({"name": name, "enabled": flag(p.get("enabled")), "rules": rules}));
    }
    Value::Array(out)
}

fn resource_list(v: &Value, cut: &mut Cut) -> Value {
    Value::Array(
        items(v)
            .into_iter()
            .map(|r| {
                json!({
                    "id": ident(r.get("id")),
                    "name": text(r.get("name"), cut),
                    "type": match r.get("type").and_then(Value::as_str) {
                        Some("host") => "host", Some("subnet") => "subnet", Some("domain") => "domain",
                        _ => "other",
                    },
                    "address": text(r.get("address"), cut),
                    "enabled": flag(r.get("enabled")),
                    "groups": names_of(r.get("groups"), cut),
                })
            })
            .filter(|r| !r["id"].is_null())
            .collect(),
    )
}

fn router_list(v: &Value, cut: &mut Cut) -> Value {
    let _ = cut;
    Value::Array(
        items(v)
            .into_iter()
            .map(|r| {
                json!({
                    "peer": ident(r.get("peer")),
                    "peerGroups": ids_of(r.get("peer_groups")),
                    "metric": r.get("metric").and_then(Value::as_u64).filter(|m| (1..=9999).contains(m)),
                    "masquerade": flag(r.get("masquerade")),
                    "enabled": flag(r.get("enabled")),
                })
            })
            .collect(),
    )
}

/// A service's sign-in is read as booleans only: whether each kind is **on**. The secrets that
/// share these objects (`password`, `pin`, a header's `value`) are never indexed.
fn service_list(v: &Value, cut: &mut Cut) -> Value {
    let mut out = Vec::new();
    for s in items(v) {
        let on = |kind: &str| {
            flag(
                s.get("auth")
                    .and_then(|a| a.get(kind))
                    .and_then(|k| k.get("enabled")),
            )
        };
        let header_on = s
            .get("auth")
            .and_then(|a| a.get("header_auths"))
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|h| flag(h.get("enabled"))));
        let r = s.get("access_restrictions");
        let listed = |k: &str| {
            r.and_then(|r| r.get(k))
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
        };
        let restricted = listed("allowed_cidrs")
            || listed("blocked_cidrs")
            || listed("allowed_countries")
            || listed("blocked_countries")
            || matches!(
                r.and_then(|r| r.get("crowdsec_mode"))
                    .and_then(Value::as_str),
                Some("enforce" | "observe")
            )
            || flag(s.get("private"));
        let mode = match s.get("mode").and_then(Value::as_str) {
            Some("http") | None => "http",
            Some("tcp") => "tcp",
            Some("udp") => "udp",
            Some("tls") => "tls",
            _ => "other",
        };
        let mut targets = Vec::new();
        for t in s
            .get("targets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(64)
        {
            if t.get("access_action").and_then(Value::as_str) == Some("bypass") {
                cut.count("service targets that bypass sign-in");
            }
            targets.push(json!({
                "id": ident(t.get("target_id")),
                "type": match t.get("target_type").and_then(Value::as_str) {
                    Some("peer") => "peer", Some("host") => "host", Some("domain") => "domain",
                    Some("subnet") => "subnet", Some("cluster") => "cluster", _ => "other",
                },
                "host": text(t.get("host"), cut),
                "port": t.get("port").and_then(Value::as_u64).filter(|p| (1..=65535).contains(p)),
                "enabled": flag(t.get("enabled")),
            }));
        }
        let domain = text(s.get("domain"), cut);
        if domain.is_null() {
            continue;
        }
        out.push(json!({
            "domain": domain,
            "mode": mode,
            "enabled": flag(s.get("enabled")),
            "ssoOn": on("bearer_auth"),
            "passwordOn": on("password_auth"),
            "pinOn": on("pin_auth"),
            "linkOn": on("link_auth"),
            "headerOn": header_on,
            "restrictedOn": restricted,
            "targets": targets,
        }));
    }
    Value::Array(out)
}

fn route_list(v: &Value, cut: &mut Cut) -> Value {
    Value::Array(
        items(v)
            .into_iter()
            .map(|r| {
                json!({
                    "network": text(r.get("network"), cut),
                    "networkId": text(r.get("network_id"), cut),
                    "peer": ident(r.get("peer")),
                    "metric": r.get("metric").and_then(Value::as_u64).filter(|m| (1..=9999).contains(m)),
                    "masquerade": flag(r.get("masquerade")),
                    "enabled": flag(r.get("enabled")),
                    "aclGroups": r.get("access_control_groups").and_then(Value::as_array).map_or(0, Vec::len),
                })
            })
            .collect(),
    )
}

/// Whether `s` is a SHA-256 fingerprint as [`fingerprint`] writes one.
pub fn fingerprint_ok(s: &str) -> bool {
    crate::proxmox::fingerprint_ok(s)
}
