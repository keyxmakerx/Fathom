//! A software WebAuthn authenticator for tests: the bytes a browser and an authenticator send,
//! built from their published layouts (WebAuthn Level 3 §6.1, §6.5; RFC 8949; RFC 9053).
//!
//! Shared by `src/webauthn/tests.rs` (by `#[path]`) and `tests/credentials.rs`, so the encoders
//! exist once. Uses only crates the server already depends on. A challenge goes in already
//! base64url-encoded, because the two callers reach the server's encoder by different paths.
#![allow(dead_code)]

use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use sha2::{Digest, Sha256};

pub const UP: u8 = 0x01;
pub const UV: u8 = 0x04;
pub const BE: u8 = 0x08;
pub const BS: u8 = 0x10;
pub const AT: u8 = 0x40;
pub const ED: u8 = 0x80;

pub fn cbor_head_bytes(major: u8, arg: u64) -> Vec<u8> {
    let m = major << 5;
    match arg {
        0..=23 => vec![m | arg as u8],
        24..=0xff => vec![m | 24, arg as u8],
        0x100..=0xffff => {
            let mut v = vec![m | 25];
            v.extend_from_slice(&(arg as u16).to_be_bytes());
            v
        }
        _ => {
            let mut v = vec![m | 26];
            v.extend_from_slice(&(arg as u32).to_be_bytes());
            v
        }
    }
}

pub fn cint(n: i64) -> Vec<u8> {
    if n >= 0 {
        cbor_head_bytes(0, n as u64)
    } else {
        cbor_head_bytes(1, (-1 - n) as u64)
    }
}

pub fn cbytes(b: &[u8]) -> Vec<u8> {
    let mut v = cbor_head_bytes(2, b.len() as u64);
    v.extend_from_slice(b);
    v
}

pub fn ctext(t: &str) -> Vec<u8> {
    let mut v = cbor_head_bytes(3, t.len() as u64);
    v.extend_from_slice(t.as_bytes());
    v
}

/// The SEC1 uncompressed point of a key.
pub fn point(key: &SigningKey) -> [u8; 65] {
    let encoded = key.verifying_key().to_sec1_point(false);
    let mut out = [0u8; 65];
    out.copy_from_slice(encoded.as_bytes());
    out
}

/// A COSE_Key for ES256, in CTAP2's canonical order.
pub fn cose(point: &[u8; 65]) -> Vec<u8> {
    let mut v = cbor_head_bytes(5, 5);
    for part in [
        cint(1),
        cint(2),
        cint(3),
        cint(-7),
        cint(-1),
        cint(1),
        cint(-2),
        cbytes(&point[1..33]),
        cint(-3),
        cbytes(&point[33..]),
    ] {
        v.extend(part);
    }
    v
}

pub fn auth_data(
    rp_id: &str,
    flags: u8,
    count: u32,
    attested: Option<(&[u8], Vec<u8>)>,
) -> Vec<u8> {
    let mut v = Sha256::digest(rp_id.as_bytes()).to_vec();
    v.push(flags);
    v.extend_from_slice(&count.to_be_bytes());
    if let Some((id, key)) = attested {
        v.extend_from_slice(&[0u8; 16]);
        v.extend_from_slice(&(id.len() as u16).to_be_bytes());
        v.extend_from_slice(id);
        v.extend(key);
    }
    v
}

pub fn attestation(auth: &[u8]) -> Vec<u8> {
    let mut v = cbor_head_bytes(5, 3);
    v.extend(ctext("fmt"));
    v.extend(ctext("none"));
    v.extend(ctext("attStmt"));
    v.extend(cbor_head_bytes(5, 0));
    v.extend(ctext("authData"));
    v.extend(cbytes(auth));
    v
}

/// `clientDataJSON` as Chromium writes it.
pub fn client_data(ty: &str, challenge_b64: &str, origin: &str) -> Vec<u8> {
    format!(
        "{{\"type\":\"{ty}\",\"challenge\":\"{challenge_b64}\",\"origin\":\"{origin}\",\"crossOrigin\":false}}"
    )
    .into_bytes()
}

fn der_int(v: &[u8]) -> Vec<u8> {
    let mut m: &[u8] = v;
    while m.len() > 1 && m[0] == 0 {
        m = &m[1..];
    }
    let mut out = vec![0x02];
    if m[0] & 0x80 != 0 {
        out.push(m.len() as u8 + 1);
        out.push(0);
    } else {
        out.push(m.len() as u8);
    }
    out.extend_from_slice(m);
    out
}

/// `r ‖ s` → DER `Ecdsa-Sig-Value`, minimal.
pub fn der(fixed: &[u8; 64]) -> Vec<u8> {
    let mut body = der_int(&fixed[..32]);
    body.extend(der_int(&fixed[32..]));
    let mut out = vec![0x30, body.len() as u8];
    out.extend(body);
    out
}

/// An ES256 signature over `authData ‖ SHA-256(clientDataJSON)`, as `r ‖ s`.
pub fn sign(key: &SigningKey, auth: &[u8], cdj: &[u8]) -> [u8; 64] {
    let mut msg = auth.to_vec();
    msg.extend_from_slice(&Sha256::digest(cdj));
    let sig: Signature = key.sign(&msg);
    let mut out = [0u8; 64];
    out.copy_from_slice(&sig.to_bytes());
    out
}

/// The high-S twin of a signature: (r, n - s).
pub fn high_s(fixed: &[u8; 64]) -> [u8; 64] {
    let sig = Signature::from_slice(fixed).unwrap().normalize_s();
    let (r, s) = sig.split_scalars();
    let neg = -*s;
    let mut out = [0u8; 64];
    out[..32].copy_from_slice(&r.to_bytes());
    out[32..].copy_from_slice(&neg.to_bytes());
    out
}

/// One credential on a software authenticator.
pub struct SoftAuthenticator {
    pub key: SigningKey,
    pub credential_id: Vec<u8>,
    pub sign_count: u32,
    /// Extra flags on every answer (UV, BE, BS); UP is always set.
    pub flags: u8,
}

impl SoftAuthenticator {
    pub fn new(seed: u8, credential_id: &[u8], flags: u8) -> Self {
        Self {
            key: SigningKey::from_slice(&[seed; 32]).expect("a valid scalar"),
            credential_id: credential_id.to_vec(),
            sign_count: 0,
            flags,
        }
    }

    /// `navigator.credentials.create()`: `(clientDataJSON, attestationObject)`.
    pub fn register(&self, rp_id: &str, origin: &str, challenge_b64: &str) -> (Vec<u8>, Vec<u8>) {
        let auth = auth_data(
            rp_id,
            UP | AT | self.flags,
            self.sign_count,
            Some((&self.credential_id, cose(&point(&self.key)))),
        );
        (
            client_data("webauthn.create", challenge_b64, origin),
            attestation(&auth),
        )
    }

    /// `navigator.credentials.get()`: `(clientDataJSON, authenticatorData, DER signature)`.
    /// Counts up first when `counting`, as a security key does; a synced passkey stays at 0.
    pub fn assert(
        &mut self,
        rp_id: &str,
        origin: &str,
        challenge_b64: &str,
        counting: bool,
    ) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        if counting {
            self.sign_count += 1;
        }
        let auth = auth_data(rp_id, UP | self.flags, self.sign_count, None);
        let cdj = client_data("webauthn.get", challenge_b64, origin);
        let sig = der(&sign(&self.key, &auth, &cdj));
        (cdj, auth, sig)
    }
}
