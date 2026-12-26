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
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use serde_json::{json, Map, Value};
use std::cell::RefCell;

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
            // Only global unicast, 2000::/3, can be a public host; the rest of the space is
            // refused whatever it is called (loopback, `::a.b.c.d`, link-local, `fec0::` site-local,
            // unique local, multicast, translation prefixes). Inside 2000::/3 the ranges that wrap
            // or stand for something else are refused too: 6to4 2002::/16 (it wraps any IPv4
            // address, including 127.0.0.1 and 169.254.169.254), the IETF protocol block
            // 2001::/23 (Teredo 2001::/32 among it), documentation 2001:db8::/32 and
            // documentation 3fff::/20 (RFC 9637). IANA IPv6 special-purpose registry.
            let s = v6.segments();
            if s[0] & 0xe000 != 0x2000 {
                Some("not a global unicast address")
            } else if s[0] == 0x2002 {
                Some("a 6to4 address, which wraps an IPv4 one")
            } else if s[0] == 0x2001 && s[1] < 0x0200 {
                Some("an IETF protocol address (Teredo and the like)")
            } else if (s[0] == 0x2001 && s[1] == 0x0db8) || (s[0] == 0x3fff && s[1] < 0x1000) {
                Some("a documentation address")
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

/// The key that signed the leaf on the path webpki **verified** to a shipped root: the first
/// intermediate's SubjectPublicKeyInfo, or the root's when the leaf was issued straight from it.
/// A certificate the server merely appended to its chain is never looked at (the director's
/// round-2 probe), so only a key on a real path to a shipped root can be confirmed.
fn path_issuer(path: &webpki::VerifiedPath<'_>) -> Issuer {
    if let Some(c) = path.intermediate_certificates().next() {
        let spki = c.subject_public_key_info();
        return Issuer {
            key: fingerprint(spki.as_ref()),
            name: common_name(c.subject()),
        };
    }
    // A trust anchor holds the key as the content of its SEQUENCE; hash it as a whole one.
    let a = path.anchor();
    let content = a.subject_public_key_info.as_ref();
    let mut whole = vec![0x30];
    whole.extend(der_len(content.len()));
    whole.extend_from_slice(content);
    Issuer {
        key: fingerprint(&whole),
        name: common_name(a.subject.as_ref()),
    }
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
        _ocsp: &[u8],
        now: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let leaf = fingerprint(end_entity.as_ref());
        {
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            seen.certificate = Some(leaf.clone());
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
                let bad = |e: webpki::Error| rustls::Error::General(format!("{e:?}"));
                let ee = webpki::EndEntityCert::try_from(end_entity).map_err(bad)?;
                // The path is built by webpki to a shipped root; the callback sees each path that
                // reaches one and may refuse it, so another path is tried (cross-signing).
                let found: RefCell<Option<Issuer>> = RefCell::new(None);
                let confirmed = |p: &webpki::VerifiedPath<'_>| {
                    let who = path_issuer(p);
                    let ok = learning || self.trust.confirmed.contains(&who.key);
                    found.borrow_mut().get_or_insert(who);
                    if ok {
                        Ok(())
                    } else {
                        Err(webpki::Error::UnknownIssuer)
                    }
                };
                let built = ee.verify_for_usage(
                    self.provider.signature_verification_algorithms.all,
                    &self.roots.roots,
                    intermediates,
                    now,
                    webpki::KeyUsage::server_auth(),
                    None,
                    Some(&confirmed),
                );
                {
                    let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
                    seen.issuers = found.borrow().iter().cloned().collect();
                }
                if let Err(e) = built {
                    if found.borrow().is_some() {
                        // A path to a shipped root exists, but not under a confirmed key.
                        return Err(rustls::Error::General("issuer_not_confirmed".into()));
                    }
                    let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
                    seen.untrusted = Some(format!("{e:?}"));
                    return Err(bad(e));
                }
                if let Err(e) = ee.verify_is_valid_for_subject_name(server_name) {
                    let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
                    seen.untrusted = Some(format!("{e:?}"));
                    return Err(bad(e));
                }
                Ok(rustls::client::danger::ServerCertVerified::assertion())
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
    /// The DNS name (or address): for the Host header.
    pub host: String,
    /// The one address the connection goes to.
    pub addr: SocketAddr,
    /// What the handshake names.
    name: ServerName<'static>,
    /// What this system is called in a failure's words.
    what: &'static str,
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
        if roots.roots.is_empty() {
            return Err(fail(
                "tls_failed",
                "the reader has no roots to check against",
            ));
        }
        let name = ServerName::try_from(host.to_string())
            .map_err(|_| fail("refused", "the host is not a DNS name"))?;
        Ok(Site {
            host: host.to_string(),
            addr,
            name,
            what: "NetBird",
            check: Arc::new(Check {
                trust,
                roots,
                seen: Mutex::new(Seen::default()),
                provider,
            }),
        })
    }

    /// A system at a listed address, trusted by one pinned certificate (ADR-0115 §3). The name
    /// the handshake carries is `tls_name` when there is one, else the address; with a pin it is
    /// not what decides. `what` names the system in a failure's words.
    pub fn pinned_at(
        addr: SocketAddr,
        tls_name: Option<&str>,
        confirmed: Vec<String>,
        what: &'static str,
    ) -> Result<Site, Failure> {
        if confirmed.len() > 1 {
            return Err(fail("refused", "a pinned certificate is one certificate"));
        }
        let (host, name) = match tls_name {
            Some(n) if host_ok(n) => (
                n.to_string(),
                ServerName::try_from(n.to_string())
                    .map_err(|_| fail("refused", "the name is not a DNS name"))?,
            ),
            Some(_) => return Err(fail("refused", "the name is not a DNS name")),
            None => (
                match addr.ip() {
                    IpAddr::V4(a) => format!("{a}:{}", addr.port()),
                    IpAddr::V6(a) => format!("[{a}]:{}", addr.port()),
                },
                ServerName::IpAddress(addr.ip().into()),
            ),
        };
        Ok(Site {
            host,
            addr,
            name,
            what,
            check: Arc::new(Check {
                trust: Trust {
                    kind: Kind::Exact,
                    confirmed,
                },
                roots: Arc::new(RootCertStore::empty()),
                seen: Mutex::new(Seen::default()),
                provider: Arc::new(rustls::crypto::ring::default_provider()),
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
        let conn = ClientConnection::new(Arc::new(config), self.name.clone())
            .map_err(|_| fail("tls_failed", "the reader could not start TLS"))?;
        let mut tls = rustls::StreamOwned::new(conn, Timed::new(tcp, deadline));
        while tls.conn.is_handshaking() {
            if let Err(e) = tls.conn.complete_io(&mut tls.sock) {
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) {
                    return Err(fail(
                        "timeout",
                        format!("{} took too long to answer", self.what),
                    ));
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
    fn get(
        &self,
        path: &str,
        shape: &Shape,
        authorization: &str,
        deadline: Instant,
    ) -> Result<Got, Failure> {
        self.get_with(path, shape, &[("Authorization", authorization)], deadline)
    }

    /// One GET with the headers given (none for an open API): the answer's JSON, or its status.
    pub fn get_with(
        &self,
        path: &str,
        shape: &Shape,
        headers: &[(&str, &str)],
        deadline: Instant,
    ) -> Result<Got, Failure> {
        let mut tls = self.connect(deadline)?;
        let mut out = fathom_http1::request("GET", &self.host, path, headers, &[])
            .map_err(|_| fail("refused", "the request held a line break"))?;
        let wrote = tls.write_all(&out).and_then(|()| tls.flush());
        out.iter_mut().for_each(|b| *b = 0);
        wrote.map_err(|_| fail("answer_bad", "the connection to the host broke"))?;
        let what = self.what;
        let raw = fathom_http1::read_to_close(&mut tls, MAX_ANSWER).map_err(|e| match e {
            fathom_http1::ReadFailed::TooLarge => fail(
                "too_large",
                format!("{what} answered more than the reader reads"),
            ),
            fathom_http1::ReadFailed::TimedOut => {
                fail("timeout", format!("{what} took too long to answer"))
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
            fathom_http1::Refusal::TooLarge => fail(
                "too_large",
                format!("{what} answered more than the reader reads"),
            ),
            _ => fail(
                "answer_bad",
                "the host's answer was not HTTP the reader reads",
            ),
        })?;
        if answer.status != 200 {
            return Ok(Got::Status(answer.status));
        }
        let v = project(&answer.body, shape)
            .map_err(|_| fail("answer_bad", "the host's answer was not JSON"))?;
        Ok(Got::Data(v))
    }
}

pub enum Got {
    Data(Value),
    Status(u16),
}

// ---------------------------------------------------------------------------
// Reading only the fields named
// ---------------------------------------------------------------------------

/// What one endpoint's answer may yield. The answer is parsed **through** this: a key that is not
/// named is skipped by the parser and never becomes a value, so a password, a PIN, a header's
/// value or a setup key that shares an object with a kept field is never held (the director's
/// round-2 check, ADR-0114 §8.2).
#[derive(Debug)]
pub enum Shape {
    /// A string, number or bool, kept as it is; an object or array here yields `null`.
    Leaf,
    /// Only the listed keys of an object.
    Obj(&'static [(&'static str, Shape)]),
    /// An array of one shape.
    Arr(&'static Shape),
    /// A string id, or an object of which only `id` is kept.
    Id,
    /// An array's length; its elements are skipped.
    Count,
}

const L: Shape = Shape::Leaf;
const NAME: Shape = Shape::Obj(&[("name", L)]);
const NAMES: Shape = Shape::Arr(&NAME);
const IDS: Shape = Shape::Arr(&Shape::Id);
const ENABLED: Shape = Shape::Obj(&[("enabled", L)]);

/// `/api/peers`.
pub const PEERS: Shape = Shape::Arr(&Shape::Obj(&[
    ("id", L),
    ("name", L),
    ("hostname", L),
    ("ip", L),
    ("groups", NAMES),
]));
/// `/api/groups`.
pub const GROUPS: Shape = Shape::Arr(&Shape::Obj(&[
    ("id", L),
    ("name", L),
    ("peers", IDS),
    ("resources", IDS),
]));
/// `/api/policies`.
pub const POLICIES: Shape = Shape::Arr(&Shape::Obj(&[
    ("name", L),
    ("enabled", L),
    (
        "rules",
        Shape::Arr(&Shape::Obj(&[
            ("action", L),
            ("protocol", L),
            ("enabled", L),
            ("bidirectional", L),
            ("ports", Shape::Arr(&L)),
            (
                "port_ranges",
                Shape::Arr(&Shape::Obj(&[("start", L), ("end", L)])),
            ),
            ("sources", NAMES),
            ("destinations", NAMES),
            ("sourceResource", Shape::Obj(&[("id", L)])),
            ("destinationResource", Shape::Obj(&[("id", L)])),
        ])),
    ),
]));
/// `/api/networks`.
pub const NETWORKS: Shape = Shape::Arr(&Shape::Obj(&[("id", L), ("name", L)]));
/// `/api/networks/{id}/resources`.
pub const RESOURCES: Shape = Shape::Arr(&Shape::Obj(&[
    ("id", L),
    ("name", L),
    ("type", L),
    ("address", L),
    ("enabled", L),
    ("groups", NAMES),
]));
/// `/api/networks/{id}/routers`.
pub const ROUTERS: Shape = Shape::Arr(&Shape::Obj(&[
    ("peer", L),
    ("peer_groups", IDS),
    ("metric", L),
    ("masquerade", L),
    ("enabled", L),
]));
/// `/api/reverse-proxies/services`. `targets[].host` is the upstream a service forwards to; it is
/// the one text NetBird lets an operator type there, it passes the gate like every text, and the
/// design needs it to draw where the service ends (ADR-0114 §3).
pub const SERVICES: Shape = Shape::Arr(&Shape::Obj(&[
    ("domain", L),
    ("mode", L),
    ("enabled", L),
    ("private", L),
    (
        "auth",
        Shape::Obj(&[
            ("password_auth", ENABLED),
            ("pin_auth", ENABLED),
            ("bearer_auth", ENABLED),
            ("link_auth", ENABLED),
            ("header_auths", Shape::Arr(&ENABLED)),
        ]),
    ),
    (
        "access_restrictions",
        Shape::Obj(&[
            ("allowed_cidrs", Shape::Count),
            ("blocked_cidrs", Shape::Count),
            ("allowed_countries", Shape::Count),
            ("blocked_countries", Shape::Count),
            ("crowdsec_mode", L),
        ]),
    ),
    (
        "targets",
        Shape::Arr(&Shape::Obj(&[
            ("target_id", L),
            ("target_type", L),
            ("host", L),
            ("port", L),
            ("enabled", L),
            ("access_action", L),
        ])),
    ),
]));
/// `/api/routes`.
pub const ROUTES: Shape = Shape::Arr(&Shape::Obj(&[
    ("network", L),
    ("network_id", L),
    ("peer", L),
    ("metric", L),
    ("masquerade", L),
    ("enabled", L),
    ("access_control_groups", Shape::Count),
]));

struct Project<'s>(&'s Shape);

impl<'de> serde::de::DeserializeSeed<'de> for Project<'_> {
    type Value = Value;
    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Project<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JSON")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(match self.0 {
            Shape::Leaf => Value::Bool(v),
            _ => Value::Null,
        })
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(match self.0 {
            Shape::Leaf => json!(v),
            _ => Value::Null,
        })
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(match self.0 {
            Shape::Leaf => json!(v),
            _ => Value::Null,
        })
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(match self.0 {
            Shape::Leaf => json!(v),
            _ => Value::Null,
        })
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(match self.0 {
            Shape::Leaf | Shape::Id => Value::String(v.to_string()),
            _ => Value::Null,
        })
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Value, A::Error> {
        use serde::de::IgnoredAny;
        let keep: &[(&str, Shape)] = match self.0 {
            Shape::Obj(k) => k,
            Shape::Id => &[("id", L)],
            _ => &[],
        };
        let mut out = Map::new();
        while let Some(k) = m.next_key::<String>()? {
            match keep.iter().find(|(name, _)| *name == k) {
                Some((name, shape)) => {
                    out.insert((*name).to_string(), m.next_value_seed(Project(shape))?);
                }
                None => {
                    m.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(match self.0 {
            Shape::Obj(_) | Shape::Id => Value::Object(out),
            _ => Value::Null,
        })
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut s: A) -> Result<Value, A::Error> {
        use serde::de::IgnoredAny;
        match self.0 {
            Shape::Arr(inner) => {
                let mut out = Vec::new();
                while let Some(v) = s.next_element_seed(Project(inner))? {
                    out.push(v);
                }
                Ok(Value::Array(out))
            }
            Shape::Count => {
                let mut n = 0u64;
                while s.next_element::<IgnoredAny>()?.is_some() {
                    n += 1;
                }
                Ok(json!(n))
            }
            _ => {
                while s.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Value::Null)
            }
        }
    }
}

/// Parses `body` keeping only what `shape` names. Nothing else is ever a value in memory.
pub fn project(body: &[u8], shape: &Shape) -> Result<Value, serde_json::Error> {
    use serde::de::DeserializeSeed;
    let mut de = serde_json::Deserializer::from_slice(body);
    let v = Project(shape).deserialize(&mut de)?;
    de.end()?;
    Ok(v)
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
    fn get(&mut self, path: &str, shape: &Shape) -> Result<Got, Failure> {
        if !self.first {
            let wait = self.pace.min(remaining(self.deadline)?);
            std::thread::sleep(wait);
        }
        self.first = false;
        self.site
            .get(path, shape, self.authorization, self.deadline)
    }

    /// A call that must answer: 401 is the token refused, 403 the role lacking.
    fn must(&mut self, path: &str, shape: &Shape, what: &str) -> Result<Value, Failure> {
        match self.get(path, shape)? {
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
    fn may(
        &mut self,
        path: &str,
        shape: &Shape,
        key: &str,
        cut: &mut Cut,
    ) -> Result<Option<Value>, Failure> {
        match self.get(path, shape)? {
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
    let peers = api.must("/api/peers", &PEERS, "peers")?;
    let groups = api.must("/api/groups", &GROUPS, "groups")?;
    let policies = api.must("/api/policies", &POLICIES, "policies")?;
    let networks = api.must("/api/networks", &NETWORKS, "networks")?;

    let mut nets = Vec::new();
    let list = items(&networks, cut);
    if list.len() > MAX_NETWORKS {
        cut.mark("networks");
    }
    for n in list.iter().take(MAX_NETWORKS) {
        // Two calls a network under the pace: when the time left cannot hold them, say which part
        // is missing and return what was read, not nothing.
        if remaining(deadline).map_or(true, |left| left < 2 * (plan.pace + Duration::from_secs(2)))
        {
            cut.mark("networks");
            break;
        }
        let Some(id) = n.get("id").and_then(Value::as_str).filter(|i| {
            id_ok(i)
                && !fathom_ingest::redact::looks_like_credential_bare(i)
                && !fathom_ingest::redact::contains_uuid_shape(i)
        }) else {
            cut.mark("networks");
            continue;
        };
        let resources = api.may(
            &format!("/api/networks/{id}/resources"),
            &RESOURCES,
            &format!("resources of {id}"),
            cut,
        )?;
        let routers = api.may(
            &format!("/api/networks/{id}/routers"),
            &ROUTERS,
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

    let services = api.may("/api/reverse-proxies/services", &SERVICES, "services", cut)?;
    let routes = if plan.routes {
        api.may("/api/routes", &ROUTES, "routes", cut)?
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

fn items<'v>(v: &'v Value, cut: &mut Cut) -> Vec<&'v Value> {
    let all = v.as_array().map_or(&[][..], Vec::as_slice);
    if all.len() > MAX_ITEMS {
        cut.count("items past the first 5000 of a list");
    }
    all.iter().take(MAX_ITEMS).collect()
}

/// A string the gate lets through, with control characters gone and 128 characters at most;
/// `null`, counted, when the redaction gate stops it. Hidden and bidi characters are the
/// server's to stop (ADR-0103 §3.5): one rule in one place.
fn text(v: Option<&Value>, cut: &mut Cut) -> Value {
    let Some(s) = v.and_then(Value::as_str) else {
        return Value::Null;
    };
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    if s.trim().is_empty() {
        return Value::Null;
    }
    // The gate reads the whole string first and cuts after, so a secret's first 128 characters
    // cannot slip through as a harmless prefix (round-2 check, finding 2). A UUID anywhere in a
    // NetBird name is a setup key's shape, and the server refuses it in every NetBird field
    // (ADR-0113), so the reader drops it here and counts it.
    if fathom_ingest::redact::looks_like_credential_bare(&s)
        || fathom_ingest::redact::contains_uuid_shape(&s)
    {
        cut.drops += 1;
        return Value::Null;
    }
    if s.chars().count() > 128 {
        cut.count("texts cut to 128 characters");
        return Value::String(s.chars().take(128).collect());
    }
    Value::String(s)
}

/// An id NetBird made: letters, digits, `_` and `-`, so nothing in it can be read as a secret
/// shape or put a character into a path.
fn ident(v: Option<&Value>, cut: &mut Cut) -> Value {
    match v.and_then(Value::as_str) {
        Some(s) if id_ok(s) => {
            if fathom_ingest::redact::looks_like_credential_bare(s)
                || fathom_ingest::redact::contains_uuid_shape(s)
            {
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

fn flag(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true)))
}

/// The first `n` elements of an array, counting when more were there.
fn capped<'v>(v: Option<&'v Value>, n: usize, cut: &mut Cut) -> &'v [Value] {
    let all = v.and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    if all.len() > n {
        cut.count("lists cut short");
    }
    &all[..all.len().min(n)]
}

fn names_of(v: Option<&Value>, cut: &mut Cut) -> Value {
    let list: Vec<Value> = capped(v, MAX_ITEMS, cut)
        .iter()
        .map(|g| text(g.get("name"), cut))
        .collect();
    Value::Array(list.into_iter().filter(|n| !n.is_null()).collect())
}

fn ids_of(v: Option<&Value>, cut: &mut Cut) -> Value {
    let list: Vec<Value> = capped(v, MAX_ITEMS, cut)
        .iter()
        .map(|g| match g {
            Value::String(_) => ident(Some(g), cut),
            _ => ident(g.get("id"), cut),
        })
        .collect();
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
        items(v, cut)
            .into_iter()
            .map(|p| {
                json!({
                    "id": ident(p.get("id"), cut),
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
        items(v, cut)
            .into_iter()
            .map(|g| {
                json!({
                    "id": ident(g.get("id"), cut),
                    "name": text(g.get("name"), cut),
                    "peers": ids_of(g.get("peers"), cut),
                    "resources": ids_of(g.get("resources"), cut),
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
    for p in items(v, cut) {
        let name = text(p.get("name"), cut);
        if name.is_null() {
            continue;
        }
        let mut rules = Vec::new();
        for r in capped(p.get("rules"), MAX_ITEMS, cut) {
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
            let ports: Vec<Value> = capped(r.get("ports"), 64, cut)
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| s.len() <= 11 && s.bytes().all(|b| b.is_ascii_digit()))
                .map(|s| Value::String(s.to_string()))
                .collect();
            let ranges: Vec<Value> = capped(r.get("port_ranges"), 64, cut)
                .iter()
                .filter_map(|x| {
                    let s = x.get("start").and_then(Value::as_u64)?;
                    let e = x.get("end").and_then(Value::as_u64)?;
                    ((1..=65535).contains(&s) && (s..=65535).contains(&e)).then(|| json!([s, e]))
                })
                .collect();
            rules.push(json!({
                "enabled": flag(r.get("enabled")),
                "bidirectional": flag(r.get("bidirectional")),
                "protocol": proto,
                "ports": ports,
                "portRanges": ranges,
                "sources": names_of(r.get("sources"), cut),
                "destinations": names_of(r.get("destinations"), cut),
                "destinationResource": match r.get("destinationResource") { Some(x) => ident(x.get("id"), cut), None => Value::Null },
            }));
        }
        out.push(json!({"name": name, "enabled": flag(p.get("enabled")), "rules": rules}));
    }
    Value::Array(out)
}

fn resource_list(v: &Value, cut: &mut Cut) -> Value {
    Value::Array(
        items(v, cut)
            .into_iter()
            .map(|r| {
                json!({
                    "id": ident(r.get("id"), cut),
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
        items(v, cut)
            .into_iter()
            .map(|r| {
                json!({
                    "peer": ident(r.get("peer"), cut),
                    "peerGroups": ids_of(r.get("peer_groups"), cut),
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
    for s in items(v, cut) {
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
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 0)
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
        for t in capped(s.get("targets"), 64, cut) {
            if t.get("access_action").and_then(Value::as_str) == Some("bypass") {
                cut.count("service targets that bypass sign-in");
            }
            targets.push(json!({
                "id": ident(t.get("target_id"), cut),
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
        items(v, cut)
            .into_iter()
            .map(|r| {
                json!({
                    "network": text(r.get("network"), cut),
                    "networkId": text(r.get("network_id"), cut),
                    "peer": ident(r.get("peer"), cut),
                    "metric": r.get("metric").and_then(Value::as_u64).filter(|m| (1..=9999).contains(m)),
                    "masquerade": flag(r.get("masquerade")),
                    "enabled": flag(r.get("enabled")),
                    "aclGroups": r.get("access_control_groups").and_then(Value::as_u64).unwrap_or(0),
                })
            })
            .collect(),
    )
}

/// Whether `s` is a SHA-256 fingerprint as [`fingerprint`] writes one.
pub fn fingerprint_ok(s: &str) -> bool {
    crate::proxmox::fingerprint_ok(s)
}
