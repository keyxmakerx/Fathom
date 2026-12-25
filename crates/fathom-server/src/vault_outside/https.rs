//! **The server's one outbound HTTPS client** (ADR-0071 part four): HTTP/1.1 over rustls, to an
//! outside vault and nowhere else.
//!
//! **C7's one exception lives here.** rustls's `ring` provider carries C and assembly; the owner
//! allowed it on 2026-10-26 (sign-off card r34-vault-ring, A) only underneath `rustls` and only
//! for this. `deny.toml` keeps `ring` banned for every other parent, and nothing outside this
//! module and `outbound_tls.rs` names `rustls` or `tokio_rustls`. The second use, SMTP to the
//! operator's relay (approved 2026-11-02), reaches rustls through `lettre` in `mail/smtp.rs`; the
//! third, an organisation's own log server (sign-off d49, 11 Dec 2026), is `outbound_tls.rs`.
//!
//! What it does, so a reviewer need not read rustls to know:
//! - **Certificates are checked** against Mozilla's roots (`webpki-roots`), plus the operator's
//!   own CA when `FATHOM_OUTSIDE_VAULT_CA` names a PEM file, for a vault on a home network with
//!   a private CA. There is no "skip verification" switch, by design.
//! - TLS 1.2 and 1.3 with rustls's safe defaults; no ALPN, so the server speaks HTTP/1.1.
//! - One request per connection (`Connection: close`), no redirects followed (a 3xx is answered
//!   in words), at most [`super::MAX_ANSWER_BYTES`] read, and [`TIMEOUT`] for the whole round.
//! - **Where it may connect** ([`choose`]): a host the operator listed in
//!   `FATHOM_OUTSIDE_VAULT_HOSTS`, wherever it resolves; any other host only when every address
//!   it resolves to is a public one ([`internal`]). The name is resolved once and the connection
//!   goes to the address that was checked, so a name cannot answer one address for the check and
//!   another for the connection.
//!
//! It is ~200 lines rather than a client crate because the job is two requests, and hyper's
//! client feature would add crates the owner did not approve.

use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{HttpAnswer, HttpRequest, Net, NetError, NetFuture, MAX_ANSWER_BYTES};

/// Connect, TLS, request and answer, all of it.
pub const TIMEOUT: Duration = Duration::from_secs(20);

pub struct Https {
    connector: tokio_rustls::TlsConnector,
    /// The hosts the operator listed: the only ones reached at a private address.
    listed: Vec<String>,
    /// Which rules say where a connection may go: an outside vault's, or Fathom's own AI's.
    reach: Reach,
    /// The whole round: connect, TLS, request and answer.
    timeout: Duration,
    /// The most of an answer that is read.
    max_answer: usize,
}

/// Fathom's own AI: the whole round, and the most of an answer read (ADR-0109).
pub const AI_TIMEOUT: Duration = Duration::from_secs(120);
pub const AI_MAX_ANSWER_BYTES: usize = 1024 * 1024;

/// The protocol versions every outbound client here offers: TLS 1.3, and 1.2 with the suites below.
/// Nothing older is offered.
pub const PINNED_VERSIONS: &[&rustls::SupportedProtocolVersion] =
    &[&rustls::version::TLS13, &rustls::version::TLS12];

/// The suites offered, by name, pinned in code and tested (ADR-0109): TLS 1.3's three, and TLS 1.2's
/// ECDHE with an AEAD, the same six `ring` ships. A suite rustls adds later is not offered until
/// this list and its test say so.
pub fn pinned_provider() -> Arc<rustls::crypto::CryptoProvider> {
    use rustls::crypto::ring::cipher_suite as cs;
    let mut p = rustls::crypto::ring::default_provider();
    p.cipher_suites = vec![
        cs::TLS13_AES_256_GCM_SHA384,
        cs::TLS13_AES_128_GCM_SHA256,
        cs::TLS13_CHACHA20_POLY1305_SHA256,
        cs::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
        cs::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
        cs::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
        cs::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
        cs::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
        cs::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
    ];
    Arc::new(p)
}

/// Where a connection may go. The vault's rules are [`choose`]; the AI's are [`choose_ai`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Vault,
    Ai,
}

/// What a person is told when a host the operator did not list could not be reached, whatever
/// the reason: one sentence, so the server's answers do not map the network around it.
const NOT_REACHED: &str = "Fathom could not reach a vault at that address. If the vault is on a private network, this server's operator lists its host in FATHOM_OUTSIDE_VAULT_HOSTS first";

/// Whether an address is one the public internet does not route: this machine, a private or
/// shared network, link-local (where cloud metadata services live), documentation, multicast or
/// reserved space. The blocks are IANA's special-purpose registries, IPv4 and IPv6, every entry
/// not marked globally reachable (both last updated 2025-10-09, read 2026-11-12), with multicast.
/// An IPv4 address written as IPv6 (mapped, or behind the NAT64 prefix 64:ff9b::/96) is judged
/// as the IPv4 address it carries, as OWASP's SSRF cheat sheet asks (read 2026-11-12). Teredo
/// and 6to4 carry an IPv4 address too and are refused whole.
pub fn internal(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            matches!(
                o,
                [0, ..]
                    | [10, ..]
                    | [100, 64..=127, ..]
                    | [127, ..]
                    | [169, 254, ..]
                    | [172, 16..=31, ..]
                    | [192, 0, 0, _]
                    | [192, 0, 2, _]
                    | [192, 88, 99, _]
                    | [192, 168, ..]
                    | [198, 18..=19, ..]
                    | [198, 51, 100, _]
                    | [203, 0, 113, _]
                    | [224..=255, ..]
            )
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return internal(IpAddr::V4(v4));
            }
            let s = v6.segments();
            if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                let [a, b] = s[6].to_be_bytes();
                let [c, d] = s[7].to_be_bytes();
                return internal(IpAddr::V4(std::net::Ipv4Addr::new(a, b, c, d)));
            }
            // Global unicast is 2000::/3; everything else is loopback, unspecified, unique-local,
            // link-local, multicast or reserved.
            s[0] & 0xe000 != 0x2000
                || (s[0] == 0x2001 && s[1] < 0x0200)
                || (s[0] == 0x2001 && s[1] == 0x0db8)
                || s[0] == 0x2002
                || s[0] & 0xfff0 == 0x3ff0
        }
    }
}

/// The address to connect to, from the ones a host resolved to. A host the operator listed is
/// reached at its first address. Any other is reached only when every address is public: a name
/// with one public and one private address is refused, not tried.
pub fn choose(
    addresses: &[std::net::SocketAddr],
    listed: bool,
) -> Result<std::net::SocketAddr, NetError> {
    let first = *addresses
        .first()
        .ok_or_else(|| NetError(NOT_REACHED.to_string()))?;
    if !listed && addresses.iter().any(|a| internal(a.ip())) {
        return Err(NetError(NOT_REACHED.to_string()));
    }
    Ok(first)
}

/// Addresses a self-hosted AI server may never be at, even when the operator listed its name:
/// this machine, the unspecified and "this network" block, link-local (where cloud metadata
/// lives: 169.254.169.254, the ECS credentials endpoint 169.254.170.2, EKS Pod Identity
/// 169.254.170.23, fd00:ec2::254), multicast and reserved space. OWASP's SSRF cheat sheet
/// (read 2026-12-25). Private networks (10/8, 172.16/12, 192.168/16, fc00::/7) are NOT here: a
/// self-hosted model server normally lives on one, and the operator listed that host on purpose.
/// An IPv4 address written as IPv6 (mapped, or behind 64:ff9b::/96) is judged as the IPv4 it
/// carries.
pub fn ai_refused(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            matches!(o, [0, ..] | [127, ..] | [169, 254, ..] | [224..=255, ..])
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return ai_refused(IpAddr::V4(v4));
            }
            let s = v6.segments();
            if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                let [a, b] = s[6].to_be_bytes();
                let [c, d] = s[7].to_be_bytes();
                return ai_refused(IpAddr::V4(std::net::Ipv4Addr::new(a, b, c, d)));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || s[0] & 0xffc0 == 0xfe80
                || s[0] & 0xff00 == 0xff00
                // Cloud metadata over IPv6: AWS fd00:ec2::254, EKS Pod Identity fd00:ec2::23, GCE
                // fd20:ce::254.
                || s == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254]
                || s == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0023]
                || s == [0xfd20, 0x00ce, 0, 0, 0, 0, 0, 0x0254]
                // The local-use NAT64 prefix 64:ff9b:1::/48 (RFC 8215) can carry any IPv4 address,
                // the metadata ones included: refused whole.
                || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
        }
    }
}

/// The address Fathom's own AI connects to. A hosted provider (`listed` false) is reached only
/// when every address its name resolves to is public. A host the operator listed in
/// `FATHOM_AI_HOSTS` is reached when none of its addresses is one [`ai_refused`] names. The first
/// address is used, and it is the one checked.
pub fn choose_ai(
    addresses: &[std::net::SocketAddr],
    listed: bool,
) -> Result<std::net::SocketAddr, NetError> {
    let first = *addresses
        .first()
        .ok_or_else(|| NetError(AI_NOT_REACHED.to_string()))?;
    let bad = if listed {
        addresses.iter().any(|a| ai_refused(a.ip()))
    } else {
        addresses.iter().any(|a| internal(a.ip()))
    };
    if bad {
        return Err(NetError(AI_NOT_REACHED.to_string()));
    }
    Ok(first)
}

/// One sentence, whatever the reason, so the answers do not map the network around the server.
const AI_NOT_REACHED: &str =
    "Fathom could not reach the AI server at that address, or the address is one Fathom does not call";

impl Https {
    /// `extra_ca`: a PEM file of certificates to trust beside Mozilla's roots. `listed`: the
    /// hosts in `FATHOM_OUTSIDE_VAULT_HOSTS`.
    pub fn new(extra_ca: Option<&std::path::Path>, listed: Vec<String>) -> Result<Self, String> {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        if let Some(path) = extra_ca {
            let mut added = 0;
            for cert in CertificateDer::pem_file_iter(path)
                .map_err(|e| format!("FATHOM_OUTSIDE_VAULT_CA: {e}"))?
            {
                let cert = cert.map_err(|e| format!("FATHOM_OUTSIDE_VAULT_CA: {e}"))?;
                roots
                    .add(cert)
                    .map_err(|e| format!("FATHOM_OUTSIDE_VAULT_CA: {e}"))?;
                added += 1;
            }
            if added == 0 {
                return Err("FATHOM_OUTSIDE_VAULT_CA holds no certificate".to_string());
            }
        }
        let config = rustls::ClientConfig::builder_with_provider(pinned_provider())
            .with_protocol_versions(PINNED_VERSIONS)
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            connector: tokio_rustls::TlsConnector::from(Arc::new(config)),
            listed,
            reach: Reach::Vault,
            timeout: TIMEOUT,
            max_answer: MAX_ANSWER_BYTES,
        })
    }

    /// The client Fathom's own AI uses: Mozilla's roots plus the operator's own CA when
    /// `FATHOM_AI_CA` names a PEM file (no skip switch), [`choose_ai`]'s rules, a 120 s round and a
    /// 1 MiB answer (ADR-0109). `listed`: the hosts in `FATHOM_AI_HOSTS`.
    pub fn for_ai(listed: Vec<String>, extra_ca: Option<&std::path::Path>) -> Result<Self, String> {
        let mut me = Self::new(extra_ca, listed)
            .map_err(|e| e.replace("FATHOM_OUTSIDE_VAULT_CA", "FATHOM_AI_CA"))?;
        me.reach = Reach::Ai;
        me.timeout = AI_TIMEOUT;
        me.max_answer = AI_MAX_ANSWER_BYTES;
        Ok(me)
    }

    async fn round(&self, req: HttpRequest) -> Result<HttpAnswer, NetError> {
        let say = |s: &str| NetError(s.to_string());
        let host = req.url.bare_host().to_string();
        let name = ServerName::try_from(host.clone())
            .map_err(|_| say("that address is not a name a certificate can carry"))?;
        let listed = self.listed.iter().any(|h| h == &req.url.host);
        let unreached = || {
            say(if listed {
                "Fathom could not reach that address; check it, and that this server can reach it"
            } else {
                NOT_REACHED
            })
        };
        // Resolved once; the connection goes to the address that was checked.
        let addresses: Vec<std::net::SocketAddr> =
            tokio::net::lookup_host((host.as_str(), req.url.port))
                .await
                .map_err(|_| unreached())?
                .collect();
        let address = match self.reach {
            Reach::Vault => choose(&addresses, listed)?,
            Reach::Ai => choose_ai(&addresses, listed)?,
        };
        let tcp = tokio::net::TcpStream::connect(address)
            .await
            .map_err(|_| unreached())?;
        let mut tls = self.connector.connect(name, tcp).await.map_err(|e| {
            tracing::info!(error = %e, "outside vault TLS failed");
            say(match self.reach {
                Reach::Vault => "the vault's certificate was not one Fathom trusts, or TLS failed; a vault with a private CA needs FATHOM_OUTSIDE_VAULT_CA",
                Reach::Ai => "the AI server's certificate was not one Fathom trusts, or TLS failed; a server with a private CA needs FATHOM_AI_CA",
            })
        })?;
        let mut out = request_bytes(&req)?;
        tls.write_all(&out)
            .await
            .map_err(|_| say("the vault closed the connection"))?;
        out.iter_mut().for_each(|b| *b = 0);
        let mut raw = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            match tls.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    raw.extend_from_slice(&buf[..n]);
                    if raw.len() > self.max_answer + 64 * 1024 {
                        return Err(say("the vault's answer was larger than Fathom reads"));
                    }
                }
                // A server that closes without close_notify after a complete answer is common;
                // the framing below decides whether the answer was complete.
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(_) => return Err(say("the connection to the vault broke")),
            }
        }
        parse_answer_max(&raw, self.max_answer)
    }
}

/// One HTTP/1.1 request as bytes, framed by the shared `fathom_http1::request`: one request per
/// connection, no redirects. Shared by the log shipper (`log_ship::worker`), which sends over
/// [`crate::outbound_tls`]. A path with a space is refused here as well as one with a line break.
pub fn request_bytes(req: &HttpRequest) -> Result<Vec<u8>, NetError> {
    let path = format!("{}{}", req.url.prefix, req.path);
    if path.contains(' ') {
        return Err(NetError(
            "a path carried a space or a line break".to_string(),
        ));
    }
    let headers: Vec<(&str, &str)> = req.headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    fathom_http1::request(
        req.method,
        &req.url.host_header(),
        &path,
        &headers,
        &req.body,
    )
    .map_err(|_| NetError("a path or a header carried a line break".to_string()))
}

impl Net for Https {
    fn send(&self, req: HttpRequest) -> NetFuture<'_> {
        Box::pin(async move {
            tokio::time::timeout(self.timeout, self.round(req))
                .await
                .unwrap_or_else(|_| Err(NetError("the vault took too long to answer".to_string())))
        })
    }
}

/// One HTTP/1.1 answer, framed by `fathom-http1`, in the vault's words.
pub fn parse_answer(raw: &[u8]) -> Result<HttpAnswer, NetError> {
    parse_answer_max(raw, MAX_ANSWER_BYTES)
}

/// [`parse_answer`] with a bound other than the vault's.
pub fn parse_answer_max(raw: &[u8], max: usize) -> Result<HttpAnswer, NetError> {
    use fathom_http1::Refusal;
    fathom_http1::parse_answer(raw, max)
        .map(|a| HttpAnswer {
            status: a.status,
            body: a.body,
        })
        .map_err(|r| {
            NetError(
                match r {
                    Refusal::CutShort => "the vault's answer was cut short",
                    Refusal::NotHttp | Refusal::LineBreak => "the vault's answer was not HTTP",
                    Refusal::NotHttp11 => "the vault's answer was not HTTP/1.1",
                    Refusal::Redirect => {
                        "the vault's address redirects; give Fathom the address it redirects to"
                    }
                    Refusal::Encoding => "the vault's answer used an encoding Fathom does not read",
                    Refusal::TooLarge => "the vault's answer was larger than Fathom reads",
                }
                .to_string(),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_a_length_a_chunked_body_and_a_close() {
        let a = parse_answer(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").unwrap();
        assert_eq!((a.status, a.body.as_slice()), (200, &b"{}"[..]));
        let a = parse_answer(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n4;x=y\r\n\":1}\r\n0\r\n\r\n",
        )
        .unwrap();
        assert_eq!(a.body, b"{\"a\":1}");
        let a = parse_answer(b"HTTP/1.0 401 Unauthorized\r\n\r\nno").unwrap();
        assert_eq!((a.status, a.body.as_slice()), (401, &b"no"[..]));
    }

    fn ip(s: &str) -> std::net::IpAddr {
        s.parse().unwrap()
    }

    /// The offered TLS suites are exactly this list: 1.3's AEADs, and 1.2's ECDHE with an AEAD.
    #[test]
    fn the_tls_suites_are_pinned_to_ecdhe_with_an_aead() {
        let names: Vec<String> = pinned_provider()
            .cipher_suites
            .iter()
            .map(|s| format!("{:?}", s.suite()))
            .collect();
        assert_eq!(
            names,
            [
                "TLS13_AES_256_GCM_SHA384",
                "TLS13_AES_128_GCM_SHA256",
                "TLS13_CHACHA20_POLY1305_SHA256",
                "TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384",
                "TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256",
                "TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256",
                "TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384",
                "TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256",
                "TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256",
            ]
        );
        // Only 1.3 and 1.2 are offered, and a config builds with them.
        let versions: Vec<_> = PINNED_VERSIONS.iter().map(|v| v.version).collect();
        assert_eq!(
            versions,
            [
                rustls::ProtocolVersion::TLSv1_3,
                rustls::ProtocolVersion::TLSv1_2
            ]
        );
        assert!(Https::for_ai(vec![], None).is_ok());
    }

    /// The AI client's bounds are the ADR's: 120 seconds and 1 MiB.
    #[test]
    fn the_ai_client_reads_at_most_a_mebibyte_and_waits_at_most_two_minutes() {
        let ai = Https::for_ai(vec![], None).unwrap();
        assert_eq!(
            (ai.timeout, ai.max_answer),
            (Duration::from_secs(120), 1024 * 1024)
        );
        let big = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
            2 * 1024 * 1024,
            "x".repeat(2 * 1024 * 1024)
        );
        assert!(parse_answer_max(big.as_bytes(), AI_MAX_ANSWER_BYTES).is_err());
        assert!(parse_answer(big.as_bytes()).is_ok());
    }

    fn sock(s: &str) -> std::net::SocketAddr {
        std::net::SocketAddr::new(ip(s), 443)
    }

    /// OWASP's list, each also written as IPv6, for a host the operator listed: refused. A
    /// private address, which is where a self-hosted server lives, is not.
    #[test]
    fn a_listed_ai_host_is_never_loopback_link_local_or_metadata_but_may_be_private() {
        for refused in [
            "127.0.0.1",
            "127.1.2.3",
            "0.0.0.0",
            "169.254.169.254",
            "169.254.170.2",
            "169.254.170.23",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "ff02::1",
            "fd00:ec2::254",
            "fd00:ec2::23",
            "fd20:ce::254",
            "64:ff9b:1::a9fe:a9fe",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::a9fe:a9fe",
        ] {
            assert!(choose_ai(&[sock(refused)], true).is_err(), "{refused}");
        }
        for allowed in [
            "10.0.0.5",
            "172.16.4.1",
            "192.168.1.20",
            "fd12:3456::7",
            "203.0.114.9",
        ] {
            assert!(choose_ai(&[sock(allowed)], true).is_ok(), "{allowed}");
        }
        // One bad address among good ones refuses the name.
        assert!(choose_ai(&[sock("10.0.0.5"), sock("169.254.169.254")], true).is_err());
        assert!(choose_ai(&[], true).is_err());
    }

    /// A hosted provider's name must resolve only to public addresses: a private one is refused.
    #[test]
    fn a_hosted_ai_provider_is_reached_only_at_public_addresses() {
        assert!(choose_ai(&[sock("203.0.114.9")], false).is_ok());
        for inside in [
            "10.0.0.5",
            "192.168.1.1",
            "127.0.0.1",
            "169.254.169.254",
            "fd12:3456::7",
        ] {
            assert!(choose_ai(&[sock(inside)], false).is_err(), "{inside}");
        }
        assert!(choose_ai(&[sock("203.0.114.9"), sock("10.0.0.5")], false).is_err());
    }

    /// The addresses a member could type, or point a name of their own at, to make the server
    /// call something beside it: itself, the private networks, a cloud's metadata service, and
    /// each of those written as IPv6.
    #[test]
    fn only_a_public_address_is_reached_unless_the_operator_listed_the_host() {
        for inside in [
            "127.0.0.1",
            "0.0.0.0",
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.1.10",
            "100.64.0.1",
            "169.254.169.254",
            "192.0.2.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.5",
            "64:ff9b::a00:5",
            "64:ff9b::7f00:1",
            "fe80::1",
            "fd00:ec2::254",
            "fc00::1",
            "ff02::1",
            "2001:db8::1",
            "2001::1",
            "2002:7f00:1::",
            "3fff::1",
            "5f00::1",
        ] {
            assert!(internal(ip(inside)), "{inside}");
        }
        for public in [
            "1.1.1.1",
            "8.8.8.8",
            "172.32.0.1",
            "100.128.0.1",
            "192.0.1.1",
            "198.20.0.1",
            "223.255.255.254",
            "2606:4700:4700::1111",
            "2a00:1450:4001:81b::200e",
            "64:ff9b::808:808",
        ] {
            assert!(!internal(ip(public)), "{public}");
        }

        let at = |a: &str| std::net::SocketAddr::new(ip(a), 443);
        assert_eq!(choose(&[at("1.1.1.1")], false).unwrap(), at("1.1.1.1"));
        assert!(choose(&[at("192.168.1.10")], false).is_err());
        // One public and one private address: a name set up to pass the check and then
        // connect inside. Refused whole.
        assert!(choose(&[at("1.1.1.1"), at("127.0.0.1")], false).is_err());
        assert!(choose(&[], false).is_err());
        // The operator's list is how a vault on a private network is reached.
        assert_eq!(
            choose(&[at("192.168.1.10")], true).unwrap(),
            at("192.168.1.10")
        );
    }

    #[test]
    fn it_refuses_what_it_cannot_frame() {
        for bad in [
            &b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n{}"[..],
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n{}",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n{}",
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{}",
            b"HTTP/1.1 302 Found\r\nLocation: http://x\r\n\r\n",
            b"HTTP/2 200\r\n\r\n",
            b"garbage",
        ] {
            assert!(
                parse_answer(bad).is_err(),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }
}
