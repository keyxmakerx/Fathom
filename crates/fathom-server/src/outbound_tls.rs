//! **Outbound TLS to a pinned certificate** (sign-off d49): the server's connection to an
//! organisation's own log server, syslog over TLS (RFC 5425) or HTTPS with JSON.
//!
//! C7's one exception (rustls's `ring` provider, owner card r34-vault-ring) is reached from here
//! and from `vault_outside/https.rs`, and from nowhere else. The d49 card approved syslog over TLS
//! and HTTPS to a log server as a further use of the same rustls, provider and versions.
//!
//! What it does, so a reviewer need not read rustls to know:
//! - **The certificate is pinned**: the SHA-256 of the log server's end-entity certificate, as
//!   DER, which RFC 5425 §4.2.1 offers as "end-entity certificate matching" and §4.2.2 calls a
//!   fingerprint (read on rfc-editor.org, 11 Dec 2026). The handshake's signature is still
//!   checked against that certificate's key. Nothing else is trusted: a CA a pinned certificate
//!   chains to, its name and its dates are not consulted, because the pin is the decision the
//!   Steward made. A certificate that changes stops sending until a Steward accepts the new one.
//! - [`look`] fetches a certificate's fingerprint **and sends nothing**: the handshake is
//!   refused at the certificate, so not one byte of application data reaches an unpinned server.
//! - TLS 1.3, and TLS 1.2 with rustls's suites, every one of them ECDHE with an AEAD
//!   (`ring::ALL_CIPHER_SUITES`, rustls 0.23.46, read from its source 11 Dec 2026), which includes
//!   RFC 9662 §4's TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256 and nothing older. rustls prefers 1.3, as
//!   RFC 9662 §4 asks. Early data stays off (rustls's default; RFC 9662 §6 forbids it).
//! - Fathom presents no client certificate. RFC 5425 §4.2.1 asks both ends to implement one; a
//!   receiver set to accept a client without one (rsyslog's `anon` mode, for one) is what this
//!   reaches. Recorded as not built.
//! - Where it connects: a host the operator listed, resolved once, at the address checked.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;

/// Connect and handshake, all of it.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// The provider every outbound TLS connection uses: rustls on `ring`.
pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The SHA-256 of a certificate's DER bytes.
pub fn fingerprint(der: &[u8]) -> [u8; 32] {
    Sha256::digest(der).into()
}

/// "4F:1C:...:9A", as a log server's own tools print a fingerprint.
pub fn fingerprint_text(fp: &[u8; 32]) -> String {
    fp.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Read "4F:1C:..." or plain hex back into a fingerprint.
pub fn parse_fingerprint(text: &str) -> Option<[u8; 32]> {
    let hex: String = text.chars().filter(|c| *c != ':').collect();
    if hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// What went wrong, in words a Steward reads on the page. Never carries a token or an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsFailure(pub String);

impl std::fmt::Display for TlsFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug)]
enum Check {
    /// Accept only this certificate.
    Pinned([u8; 32]),
    /// Record the certificate and refuse it, so the handshake ends before anything is sent.
    Look(Mutex<Option<[u8; 32]>>),
}

#[derive(Debug)]
struct Verifier {
    check: Check,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let seen = fingerprint(end_entity.as_ref());
        match &self.check {
            // A fingerprint is public, so the comparison need not be constant-time.
            Check::Pinned(pin) if *pin == seen => Ok(ServerCertVerified::assertion()),
            Check::Pinned(_) => Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            )),
            Check::Look(slot) => {
                if let Ok(mut s) = slot.lock() {
                    *s = Some(seen);
                }
                Err(rustls::Error::InvalidCertificate(
                    rustls::CertificateError::ApplicationVerificationFailure,
                ))
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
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
        rustls::crypto::verify_tls13_signature(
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

fn connector(check: Check) -> Result<(tokio_rustls::TlsConnector, Arc<Verifier>), TlsFailure> {
    let provider = provider();
    let verifier = Arc::new(Verifier {
        check,
        provider: provider.clone(),
    });
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| TlsFailure(format!("TLS could not be set up: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier.clone())
        .with_no_client_auth();
    // A resumed session skips the verifier, and so the pin: never resume (attack round, 11).
    config.resumption = rustls::client::Resumption::disabled();
    Ok((tokio_rustls::TlsConnector::from(Arc::new(config)), verifier))
}

/// Resolve `host` once, refuse it if any address it resolves to is one Fathom never connects to,
/// and connect to the address checked, never resolving again. The host is one the operator
/// listed, so private-use space is allowed; loopback, link-local (169.254.169.254 among it),
/// multicast, reserved and their IPv4-mapped forms are not, whoever controls the name's DNS
/// (`device_read::refused`, the same floor device reading keeps; director's check, finding 4).
/// `loopback` lets a test reach a log server on this machine; nothing sets it from the
/// environment ([`crate::log_ship::LogShipConfig::loopback`]).
async fn tcp(host: &str, port: u16, loopback: bool) -> Result<TcpStream, TlsFailure> {
    let unreached = || TlsFailure(format!("Fathom could not reach {host} on port {port}"));
    let addresses: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| unreached())?
        .collect();
    floor(host, &addresses, loopback)?;
    let address = crate::vault_outside::https::choose(&addresses, true).map_err(|_| unreached())?;
    TcpStream::connect(address).await.map_err(|_| unreached())
}

/// Refused when any of `addresses` is one Fathom never sends to: one bad answer among good ones
/// refuses the host, rather than trying the good one first.
fn floor(host: &str, addresses: &[std::net::SocketAddr], loopback: bool) -> Result<(), TlsFailure> {
    for a in addresses {
        let ip = a.ip();
        if loopback && ip.is_loopback() {
            continue;
        }
        if let Some(why) = crate::device_read::refused(ip) {
            return Err(TlsFailure(format!(
                "{host} resolves to {why}; Fathom sends nothing there"
            )));
        }
    }
    Ok(())
}

fn server_name(host: &str) -> Result<ServerName<'static>, TlsFailure> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    ServerName::try_from(bare.to_string())
        .map_err(|_| TlsFailure("that host is not a name or address TLS can use".to_string()))
}

/// The fingerprint of the certificate `host:port` presents. Sends no application data.
pub async fn look(host: &str, port: u16, loopback: bool) -> Result<[u8; 32], TlsFailure> {
    let (connector, verifier) = connector(Check::Look(Mutex::new(None)))?;
    let name = server_name(host)?;
    let round = async {
        let stream = tcp(host, port, loopback).await?;
        // The handshake fails by design once the certificate is recorded.
        let _ = connector.connect(name, stream).await;
        Ok::<(), TlsFailure>(())
    };
    tokio::time::timeout(CONNECT_TIMEOUT, round)
        .await
        .map_err(|_| TlsFailure(format!("{host} took too long to answer")))??;
    let seen = match &verifier.check {
        Check::Look(slot) => slot.lock().ok().and_then(|s| *s),
        Check::Pinned(_) => None,
    };
    seen.ok_or_else(|| TlsFailure(format!("{host} did not present a certificate over TLS")))
}

/// A TLS connection to `host:port` that completed only because its certificate is `pin`.
pub async fn connect_pinned(
    host: &str,
    port: u16,
    pin: [u8; 32],
    loopback: bool,
) -> Result<TlsStream<TcpStream>, TlsFailure> {
    let (connector, _) = connector(Check::Pinned(pin))?;
    let name = server_name(host)?;
    let round = async {
        let stream = tcp(host, port, loopback).await?;
        connector.connect(name, stream).await.map_err(|e| {
            if matches!(
                e.get_ref()
                    .and_then(|i| i.downcast_ref::<rustls::Error>()),
                Some(rustls::Error::InvalidCertificate(_))
            ) {
                TlsFailure(format!(
                    "{host} presented a certificate other than the one pinned; nothing was sent. A Steward checks it and accepts the new one"
                ))
            } else {
                tracing::info!(error = %e, "log server TLS failed");
                TlsFailure(format!("TLS with {host} failed; nothing was sent"))
            }
        })
    };
    tokio::time::timeout(CONNECT_TIMEOUT, round)
        .await
        .map_err(|_| TlsFailure(format!("{host} took too long to answer")))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fingerprint_reads_back_from_its_text_and_from_bare_hex() {
        let fp = fingerprint(b"a certificate");
        let text = fingerprint_text(&fp);
        assert_eq!(text.len(), 32 * 3 - 1);
        assert_eq!(parse_fingerprint(&text), Some(fp));
        assert_eq!(
            parse_fingerprint(&text.replace(':', "").to_lowercase()),
            Some(fp)
        );
        assert_eq!(parse_fingerprint("4F:1C"), None);
        assert_eq!(parse_fingerprint(&"zz".repeat(32)), None);
    }

    #[test]
    fn only_the_pinned_certificate_is_accepted() {
        let der = CertificateDer::from(b"the pinned one".to_vec());
        let other = CertificateDer::from(b"another one".to_vec());
        let name = ServerName::try_from("logs.example.org").unwrap();
        let v = Verifier {
            check: Check::Pinned(fingerprint(der.as_ref())),
            provider: provider(),
        };
        assert!(v
            .verify_server_cert(&der, &[], &name, &[], UnixTime::now())
            .is_ok());
        assert!(v
            .verify_server_cert(&other, &[], &name, &[], UnixTime::now())
            .is_err());
    }

    #[test]
    fn a_look_records_the_certificate_and_refuses_it() {
        let der = CertificateDer::from(b"seen".to_vec());
        let name = ServerName::try_from("logs.example.org").unwrap();
        let v = Verifier {
            check: Check::Look(Mutex::new(None)),
            provider: provider(),
        };
        assert!(v
            .verify_server_cert(&der, &[], &name, &[], UnixTime::now())
            .is_err());
        let Check::Look(slot) = &v.check else {
            unreachable!()
        };
        assert_eq!(*slot.lock().unwrap(), Some(fingerprint(der.as_ref())));
    }
}
