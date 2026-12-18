//! WebAuthn verification, hand-written (admin design §15.4, ADR-0100).
//!
//! No crate passes this project's bar, and verification is not a primitive: a fixed-layout
//! parse, byte comparisons, one SHA-256 and one ES256 verification. The last two are crates.
//! Everything here is pure: no database, no clock, no randomness.
//!
//! Against W3C Web Authentication Level 3, Recommendation of 25 August 2026
//! (`https://www.w3.org/TR/2026/REC-webauthn-3-20260825/`): §7.1 registration, §7.2 assertion,
//! §5.8.1.2 the limited `clientDataJSON` check (no JSON parser), §6.1 authenticator data.
//!
//! * **ES256 (-7) only.** RS256 would bring `rsa` and its unfixed advisory (§15.4).
//! * **The COSE key is parsed by hand**, never taken from the browser's `getPublicKey()`.
//! * **The signature is strict DER, parsed by hand** into the fixed `r ‖ s` this workspace stores
//!   and verifies (§15.3), and **high-S is normalised, not refused**: an authenticator has no
//!   normalisation hook, and the challenge is single use, so malleability buys nothing here.
//! * **Attestation is not verified.** Fathom asks for none and keeps no trust anchors; whatever
//!   statement arrives is skipped, and the credential counts as one with no attestation (§7.1
//!   attestation steps' note).

use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::crypto;

/// COSE algorithm identifier for ES256 (RFC 9053 §2.1).
pub const ALG_ES256: i64 = -7;

/// §7.1, "credentialId is ≤ 1023 bytes": credential ids over this are refused.
pub const MAX_CREDENTIAL_ID: usize = 1023;

/// A SEC1 uncompressed P-256 point: `0x04 ‖ x ‖ y`.
pub const PUBLIC_KEY_LEN: usize = 65;

const FLAG_UP: u8 = 0x01;
const FLAG_UV: u8 = 0x04;
const FLAG_BE: u8 = 0x08;
const FLAG_BS: u8 = 0x10;
const FLAG_AT: u8 = 0x40;
const FLAG_ED: u8 = 0x80;

/// How deep a CBOR value this parser follows before giving up.
const CBOR_MAX_DEPTH: usize = 8;

/// The user handle Fathom gives an account: no address, no name (§14.6.1 privacy).
const TAG_USER_HANDLE: &[u8] = b"fathom/webauthn/user-handle/v1";
/// Derives a sign-in assertion's challenge from the session challenge (admin §4.2).
const TAG_SIGNIN_CHALLENGE: &[u8] = b"fathom/webauthn/signin/v1";

/// Every label this module introduces, for `docs/PHASE-2-STORAGE-DESIGN.md` §12.2.
pub const LABELS: &[(&str, &str)] = &[
    (
        "fathom/webauthn/user-handle/v1",
        "an account's WebAuthn user handle: H(LP(tag) ‖ LP(deployment) ‖ LP(account)). Stable \
         per account so a passkey manager keeps one entry, and carries no address (ADR-0100)",
    ),
    (
        "fathom/webauthn/signin/v1",
        "a sign-in assertion's challenge: H(LP(tag) ‖ LP(session_challenge)). Binds the passkey \
         to the same single-use nonce and session key the sign-in spends (ADR-0100)",
    ),
];

/// Why a ceremony was refused. The label goes on the sealed refusal; none reaches the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    ClientData,
    AuthDataShort,
    RpId,
    UserNotPresent,
    BackupFlags,
    NotAttested,
    UnexpectedAttested,
    CredentialId,
    PublicKey,
    Cbor,
    Trailing,
    AttestationObject,
    SignatureEncoding,
    Signature,
}

impl Refused {
    pub fn label(self) -> &'static str {
        match self {
            Self::ClientData => "passkey_client_data",
            Self::AuthDataShort => "passkey_auth_data",
            Self::RpId => "passkey_rp_id",
            Self::UserNotPresent => "passkey_user_not_present",
            Self::BackupFlags => "passkey_backup_flags",
            Self::NotAttested => "passkey_not_attested",
            Self::UnexpectedAttested => "passkey_unexpected_attested",
            Self::CredentialId => "passkey_credential_id",
            Self::PublicKey => "passkey_public_key",
            Self::Cbor => "passkey_cbor",
            Self::Trailing => "passkey_trailing_bytes",
            Self::AttestationObject => "passkey_attestation_object",
            Self::SignatureEncoding => "passkey_signature_encoding",
            Self::Signature => "passkey_signature",
        }
    }
}

// ---------------------------------------------------------------------------
// The relying party
// ---------------------------------------------------------------------------

/// Where Fathom is opened, and the RP ID that follows from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelyingParty {
    /// The serialised origin a browser writes into `clientDataJSON`, e.g. `https://fathom.example`.
    pub origin: String,
    /// The origin's host: the RP ID, and what a passkey is scoped to.
    pub rp_id: String,
}

impl RelyingParty {
    /// From `FATHOM_PUBLIC_URL`. `https://` with a domain, or `http://localhost` (a secure
    /// context). No path, query, fragment or userinfo; an IP address is refused, because an RP
    /// ID must be a domain (§5.1.3 of the Recommendation, "valid domain").
    pub fn from_public_url(url: &str) -> Result<Self, &'static str> {
        // A browser serialises an origin lower-case and without its scheme's default port.
        let url = url.trim().trim_end_matches('/').to_ascii_lowercase();
        let (scheme, rest) = url.split_once("://").ok_or("no scheme")?;
        if rest.is_empty() || rest.contains(['/', '?', '#', '@', '\\']) {
            return Err("an origin only: no path, query, fragment or userinfo");
        }
        let (host, port) = match rest.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (rest, None),
        };
        if let Some(p) = port {
            if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err("port");
            }
            let n: u32 = p.parse().map_err(|_| "port")?;
            if n == 0 || n > 65535 || p.starts_with('0') {
                return Err("port");
            }
        }
        let host_ok = !host.is_empty()
            && host.len() <= 253
            && host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            });
        if !host_ok {
            return Err("host must be a domain name");
        }
        // The WHATWG URL Standard's "ends in a number" (read 2026-12-11): a host whose last
        // label is all digits, or `0x` and hex digits, is parsed as IPv4 by a browser
        // (`0x7f.0.0.1`, `0x7f000001`) or refused (`fathom.1`). Neither can be an RP ID.
        let last = host.rsplit('.').next().unwrap_or("");
        let ends_in_number = last.bytes().all(|b| b.is_ascii_digit())
            || (last.starts_with("0x") && last[2..].bytes().all(|b| b.is_ascii_hexdigit()));
        if ends_in_number {
            return Err("an IP address cannot be an RP ID");
        }
        match scheme {
            "https" => {}
            "http" if host == "localhost" => {}
            _ => return Err("https, or http://localhost"),
        }
        let origin = match (scheme, port) {
            ("https", Some("443")) | ("http", Some("80")) | (_, None) => {
                format!("{scheme}://{host}")
            }
            (_, Some(p)) => format!("{scheme}://{host}:{p}"),
        };
        Ok(Self {
            origin,
            rp_id: host.to_string(),
        })
    }

    pub fn rp_id_hash(&self) -> [u8; 32] {
        Sha256::digest(self.rp_id.as_bytes()).into()
    }
}

/// An account's user handle (§5.4.3): 32 bytes, stable, no personal data.
pub fn user_handle(deployment: &str, account: &str) -> [u8; 32] {
    let mut msg = Vec::with_capacity(96);
    crypto::lp(&mut msg, TAG_USER_HANDLE);
    crypto::lp(&mut msg, deployment.as_bytes());
    crypto::lp(&mut msg, account.as_bytes());
    Sha256::digest(&msg).into()
}

/// The challenge a sign-in's assertion must sign: derived from the session challenge, so the
/// assertion is spent with the nonce and is worthless for any other session key.
pub fn signin_challenge(session_challenge: &[u8; 32]) -> [u8; 32] {
    let mut msg = Vec::with_capacity(64);
    crypto::lp(&mut msg, TAG_SIGNIN_CHALLENGE);
    crypto::lp(&mut msg, session_challenge);
    Sha256::digest(&msg).into()
}

// ---------------------------------------------------------------------------
// clientDataJSON: §5.8.1.2, the limited verification algorithm
// ---------------------------------------------------------------------------

/// §5.8.1.2's `CCDToString`.
fn ccd_to_string(out: &mut Vec<u8>, s: &str) {
    out.push(b'"');
    for c in s.chars() {
        match c {
            '\u{20}' | '\u{21}' | '\u{23}'..='\u{5b}' | '\u{5d}'..='\u{10ffff}' => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            other => out.extend_from_slice(format!("\\u{:04x}", other as u32).as_bytes()),
        }
    }
    out.push(b'"');
}

/// §5.8.1.2's byte-prefix check, widened by one case real browsers need, and never framed.
///
/// The prefix is `{"type":…,"challenge":…,"origin":…`. The Recommendation's template then
/// requires `,"crossOrigin":false`, but Safari 17 omits the field (WebKit bug 275357, open,
/// read 2026-12-11) and a Firefox commenter reports the same (Mozilla bug 1888851, read
/// 2026-12-11), and §7.2's `crossOrigin` step only refuses one that is present and true. So the
/// field may be `false` or absent. Fathom is never framed (`frame-ancestors 'none'`), so the
/// literal bytes `"crossOrigin"` or `"topOrigin"` after that point are refused. That scan is of
/// bytes, not JSON: a key written with escapes passes it. Only a browser the attacker controls
/// writes such a thing, and that browser could sign anything anyway.
pub fn check_client_data(
    client_data_json: &[u8],
    ty: &str,
    challenge: &[u8],
    origin: &str,
) -> Result<(), Refused> {
    let mut expected = Vec::with_capacity(160);
    expected.extend_from_slice(b"{\"type\":");
    ccd_to_string(&mut expected, ty);
    expected.extend_from_slice(b",\"challenge\":");
    ccd_to_string(&mut expected, &crate::oauth::b64url(challenge));
    expected.extend_from_slice(b",\"origin\":");
    ccd_to_string(&mut expected, origin);
    let rest = client_data_json
        .strip_prefix(expected.as_slice())
        .ok_or(Refused::ClientData)?;
    let rest = rest
        .strip_prefix(b",\"crossOrigin\":false".as_slice())
        .unwrap_or(rest);
    match rest.first() {
        Some(b'}') | Some(b',') => {}
        _ => return Err(Refused::ClientData),
    }
    let names_a_frame = |needle: &[u8]| rest.windows(needle.len()).any(|w| w == needle);
    if names_a_frame(b"\"crossOrigin\"") || names_a_frame(b"\"topOrigin\"") {
        return Err(Refused::ClientData);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// CBOR, the little Fathom needs (RFC 8949)
// ---------------------------------------------------------------------------

/// One CBOR head: major type, argument, and the offset after it. Indefinite lengths and the
/// reserved additional-information values are refused: CTAP2's canonical encoding uses neither.
fn cbor_head(bytes: &[u8], pos: usize) -> Result<(u8, u64, usize), Refused> {
    let first = *bytes.get(pos).ok_or(Refused::Cbor)?;
    let major = first >> 5;
    let info = first & 0x1f;
    let (arg, next) = match info {
        0..=23 => (info as u64, pos + 1),
        24 => (*bytes.get(pos + 1).ok_or(Refused::Cbor)? as u64, pos + 2),
        25 => {
            let b = bytes.get(pos + 1..pos + 3).ok_or(Refused::Cbor)?;
            (u16::from_be_bytes([b[0], b[1]]) as u64, pos + 3)
        }
        26 => {
            let b = bytes.get(pos + 1..pos + 5).ok_or(Refused::Cbor)?;
            (u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64, pos + 5)
        }
        27 => {
            let b = bytes.get(pos + 1..pos + 9).ok_or(Refused::Cbor)?;
            let mut a = [0u8; 8];
            a.copy_from_slice(b);
            (u64::from_be_bytes(a), pos + 9)
        }
        _ => return Err(Refused::Cbor),
    };
    Ok((major, arg, next))
}

/// The offset just past the CBOR item at `pos`.
fn cbor_skip(bytes: &[u8], pos: usize, depth: usize) -> Result<usize, Refused> {
    if depth > CBOR_MAX_DEPTH {
        return Err(Refused::Cbor);
    }
    let (major, arg, next) = cbor_head(bytes, pos)?;
    match major {
        0 | 1 | 7 => Ok(next),
        2 | 3 => {
            let len = usize::try_from(arg).map_err(|_| Refused::Cbor)?;
            let end = next.checked_add(len).ok_or(Refused::Cbor)?;
            if end > bytes.len() {
                return Err(Refused::Cbor);
            }
            Ok(end)
        }
        4 | 5 => {
            let per = if major == 5 { 2 } else { 1 };
            // Every item is at least one byte, so a count beyond what is left is a lie.
            let count = arg.checked_mul(per).ok_or(Refused::Cbor)?;
            if count > (bytes.len() - next) as u64 {
                return Err(Refused::Cbor);
            }
            let mut at = next;
            for _ in 0..count {
                at = cbor_skip(bytes, at, depth + 1)?;
            }
            Ok(at)
        }
        6 => cbor_skip(bytes, next, depth + 1),
        _ => Err(Refused::Cbor),
    }
}

/// A CBOR integer (major 0 or 1) at `pos`.
fn cbor_int(bytes: &[u8], pos: usize) -> Result<(i64, usize), Refused> {
    let (major, arg, next) = cbor_head(bytes, pos)?;
    let arg = i64::try_from(arg).map_err(|_| Refused::Cbor)?;
    match major {
        0 => Ok((arg, next)),
        1 => Ok((-1 - arg, next)),
        _ => Err(Refused::Cbor),
    }
}

/// A CBOR byte or text string's contents at `pos`.
fn cbor_str(bytes: &[u8], pos: usize, want_major: u8) -> Result<(&[u8], usize), Refused> {
    let (major, _, next) = cbor_head(bytes, pos)?;
    if major != want_major {
        return Err(Refused::Cbor);
    }
    let end = cbor_skip(bytes, pos, 0)?;
    Ok((&bytes[next..end], end))
}

/// The credential public key (§6.5.1, laid out as §6.5.1.1's EC2 example): a COSE_Key map holding exactly kty 2 (EC2), alg -7,
/// crv 1 (P-256), x and y, each once. Answers the SEC1 point and the offset after the map.
fn parse_cose_es256(bytes: &[u8], pos: usize) -> Result<([u8; PUBLIC_KEY_LEN], usize), Refused> {
    let (major, count, mut at) = cbor_head(bytes, pos).map_err(|_| Refused::PublicKey)?;
    if major != 5 || count != 5 {
        return Err(Refused::PublicKey);
    }
    let (mut kty, mut alg, mut crv) = (None, None, None);
    let (mut x, mut y): (Option<&[u8]>, Option<&[u8]>) = (None, None);
    for _ in 0..5 {
        let (label, next) = cbor_int(bytes, at).map_err(|_| Refused::PublicKey)?;
        at = next;
        match label {
            1 | 3 | -1 => {
                let (value, next) = cbor_int(bytes, at).map_err(|_| Refused::PublicKey)?;
                at = next;
                let slot = match label {
                    1 => &mut kty,
                    3 => &mut alg,
                    _ => &mut crv,
                };
                if slot.replace(value).is_some() {
                    return Err(Refused::PublicKey);
                }
            }
            -2 | -3 => {
                let (value, next) = cbor_str(bytes, at, 2).map_err(|_| Refused::PublicKey)?;
                at = next;
                let slot = if label == -2 { &mut x } else { &mut y };
                if value.len() != 32 || slot.replace(value).is_some() {
                    return Err(Refused::PublicKey);
                }
            }
            _ => return Err(Refused::PublicKey),
        }
    }
    if kty != Some(2) || alg != Some(ALG_ES256) || crv != Some(1) {
        return Err(Refused::PublicKey);
    }
    let (Some(x), Some(y)) = (x, y) else {
        return Err(Refused::PublicKey);
    };
    let mut point = [0u8; PUBLIC_KEY_LEN];
    point[0] = 0x04;
    point[1..33].copy_from_slice(x);
    point[33..].copy_from_slice(y);
    // On the curve, or no credential.
    VerifyingKey::from_sec1_bytes(&point).map_err(|_| Refused::PublicKey)?;
    Ok((point, at))
}

// ---------------------------------------------------------------------------
// Authenticator data (§6.1)
// ---------------------------------------------------------------------------

/// The parts of authenticator data Fathom decides on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthData {
    pub flags: u8,
    pub sign_count: u32,
    /// Present exactly when the AT flag is set (registration).
    pub attested: Option<Attested>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attested {
    pub credential_id: Vec<u8>,
    pub public_key: [u8; PUBLIC_KEY_LEN],
}

impl AuthData {
    pub fn user_present(&self) -> bool {
        self.flags & FLAG_UP != 0
    }
    pub fn user_verified(&self) -> bool {
        self.flags & FLAG_UV != 0
    }
    pub fn backup_eligible(&self) -> bool {
        self.flags & FLAG_BE != 0
    }
    pub fn backup_state(&self) -> bool {
        self.flags & FLAG_BS != 0
    }
}

/// Parse and check authenticator data against the RP ID. `registration` decides whether
/// attested credential data must be present (AT set) or absent. UP is required and BS without
/// BE refused (§7.1 and §7.2, their UP and BE/BS steps). Every byte must be accounted for.
pub fn parse_auth_data(
    bytes: &[u8],
    rp_id_hash: &[u8; 32],
    registration: bool,
) -> Result<AuthData, Refused> {
    if bytes.len() < 37 {
        return Err(Refused::AuthDataShort);
    }
    if !crypto::ct_eq(&bytes[..32], rp_id_hash) {
        return Err(Refused::RpId);
    }
    let flags = bytes[32];
    let sign_count = u32::from_be_bytes([bytes[33], bytes[34], bytes[35], bytes[36]]);
    if flags & FLAG_UP == 0 {
        return Err(Refused::UserNotPresent);
    }
    if flags & FLAG_BE == 0 && flags & FLAG_BS != 0 {
        return Err(Refused::BackupFlags);
    }
    let mut at = 37;
    let attested = if flags & FLAG_AT != 0 {
        if !registration {
            return Err(Refused::UnexpectedAttested);
        }
        // aaguid (16) ‖ credentialIdLength (2, big-endian) ‖ credentialId ‖ COSE key.
        let len_bytes = bytes.get(at + 16..at + 18).ok_or(Refused::AuthDataShort)?;
        let id_len = u16::from_be_bytes([len_bytes[0], len_bytes[1]]) as usize;
        if id_len == 0 || id_len > MAX_CREDENTIAL_ID {
            return Err(Refused::CredentialId);
        }
        at += 18;
        let credential_id = bytes
            .get(at..at + id_len)
            .ok_or(Refused::AuthDataShort)?
            .to_vec();
        at += id_len;
        let (public_key, next) = parse_cose_es256(bytes, at)?;
        at = next;
        Some(Attested {
            credential_id,
            public_key,
        })
    } else {
        if registration {
            return Err(Refused::NotAttested);
        }
        None
    };
    if flags & FLAG_ED != 0 {
        let (major, _, _) = cbor_head(bytes, at)?;
        if major != 5 {
            return Err(Refused::Cbor);
        }
        at = cbor_skip(bytes, at, 0)?;
    }
    if at != bytes.len() {
        return Err(Refused::Trailing);
    }
    Ok(AuthData {
        flags,
        sign_count,
        attested,
    })
}

/// §7.1, the CBOR-decoding step: the attestation object is a map of exactly `fmt`, `attStmt` and `authData`.
/// Answers `authData`; `fmt` and `attStmt` are read past, never trusted.
pub fn auth_data_of_attestation(attestation_object: &[u8]) -> Result<&[u8], Refused> {
    let refuse = |_| Refused::AttestationObject;
    let (major, count, mut at) = cbor_head(attestation_object, 0).map_err(refuse)?;
    if major != 5 || count != 3 {
        return Err(Refused::AttestationObject);
    }
    let (mut fmt, mut stmt, mut auth) = (false, false, None);
    for _ in 0..3 {
        let (key, next) = cbor_str(attestation_object, at, 3).map_err(refuse)?;
        at = next;
        match key {
            b"fmt" if !fmt => {
                let (value, next) = cbor_str(attestation_object, at, 3).map_err(refuse)?;
                if value.is_empty() || value.len() > 32 {
                    return Err(Refused::AttestationObject);
                }
                fmt = true;
                at = next;
            }
            b"attStmt" if !stmt => {
                let (major, _, _) = cbor_head(attestation_object, at).map_err(refuse)?;
                if major != 5 {
                    return Err(Refused::AttestationObject);
                }
                at = cbor_skip(attestation_object, at, 0).map_err(refuse)?;
                stmt = true;
            }
            b"authData" if auth.is_none() => {
                let (value, next) = cbor_str(attestation_object, at, 2).map_err(refuse)?;
                auth = Some(value);
                at = next;
            }
            _ => return Err(Refused::AttestationObject),
        }
    }
    if at != attestation_object.len() {
        return Err(Refused::Trailing);
    }
    auth.ok_or(Refused::AttestationObject)
}

// ---------------------------------------------------------------------------
// The signature
// ---------------------------------------------------------------------------

/// One DER INTEGER as a 32-byte big-endian value. Strict: minimal length, non-negative, no
/// redundant leading zero, at most 32 bytes of magnitude.
fn der_integer(bytes: &[u8], pos: usize) -> Result<([u8; 32], usize), Refused> {
    let refuse = Refused::SignatureEncoding;
    if bytes.get(pos) != Some(&0x02) {
        return Err(refuse);
    }
    let len = *bytes.get(pos + 1).ok_or(refuse)? as usize;
    if len == 0 || len > 33 {
        return Err(refuse);
    }
    let value = bytes.get(pos + 2..pos + 2 + len).ok_or(refuse)?;
    if value[0] & 0x80 != 0 {
        return Err(refuse);
    }
    let magnitude = if value[0] == 0 {
        if len == 1 || value[1] & 0x80 == 0 {
            return Err(refuse);
        }
        &value[1..]
    } else {
        value
    };
    if magnitude.len() > 32 {
        return Err(refuse);
    }
    let mut out = [0u8; 32];
    out[32 - magnitude.len()..].copy_from_slice(magnitude);
    Ok((out, pos + 2 + len))
}

/// An ES256 signature as WebAuthn sends it (DER `Ecdsa-Sig-Value`, §6.5.5) → `r ‖ s`.
pub fn der_signature_to_fixed(der: &[u8]) -> Result<[u8; 64], Refused> {
    let refuse = Refused::SignatureEncoding;
    // P-256's longest encoding is 72 bytes, so the short length form is the only one.
    if der.len() < 8 || der.len() > 72 || der[0] != 0x30 || der[1] as usize != der.len() - 2 {
        return Err(refuse);
    }
    let (r, at) = der_integer(der, 2)?;
    let (s, at) = der_integer(der, at)?;
    if at != der.len() {
        return Err(refuse);
    }
    let mut out = [0u8; 64];
    out[..32].copy_from_slice(&r);
    out[32..].copy_from_slice(&s);
    Ok(out)
}

/// §7.2, the hash and signature steps: the signature over `authData ‖ SHA-256(clientDataJSON)`, under the
/// stored key. High-S is normalised first (module note).
pub fn verify_assertion(
    public_key: &[u8],
    auth_data: &[u8],
    client_data_json: &[u8],
    der_signature: &[u8],
) -> Result<(), Refused> {
    let fixed = der_signature_to_fixed(der_signature)?;
    let signature = Signature::from_slice(&fixed).map_err(|_| Refused::SignatureEncoding)?;
    let signature = signature.normalize_s();
    let key = VerifyingKey::from_sec1_bytes(public_key).map_err(|_| Refused::PublicKey)?;
    let mut message = Vec::with_capacity(auth_data.len() + 32);
    message.extend_from_slice(auth_data);
    message.extend_from_slice(&Sha256::digest(client_data_json));
    key.verify(&message, &signature)
        .map_err(|_| Refused::Signature)
}

// ---------------------------------------------------------------------------
// Ceremonies
// ---------------------------------------------------------------------------

/// A registration that verified: what the credential record keeps (§7.1, its last step).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    pub credential_id: Vec<u8>,
    pub public_key: [u8; PUBLIC_KEY_LEN],
    pub sign_count: u32,
    pub user_verified: bool,
    pub backup_eligible: bool,
    pub backup_state: bool,
}

/// §7.1 from decoding `clientDataJSON` to the credential-id length, less attestation (module
/// note). "Not yet registered" is the caller's: it needs the database.
pub fn verify_registration(
    rp: &RelyingParty,
    challenge: &[u8],
    client_data_json: &[u8],
    attestation_object: &[u8],
) -> Result<Registered, Refused> {
    check_client_data(client_data_json, "webauthn.create", challenge, &rp.origin)?;
    let auth_bytes = auth_data_of_attestation(attestation_object)?;
    let auth = parse_auth_data(auth_bytes, &rp.rp_id_hash(), true)?;
    let attested = auth.attested.clone().ok_or(Refused::NotAttested)?;
    Ok(Registered {
        credential_id: attested.credential_id,
        public_key: attested.public_key,
        sign_count: auth.sign_count,
        user_verified: auth.user_verified(),
        backup_eligible: auth.backup_eligible(),
        backup_state: auth.backup_state(),
    })
}

/// The stored half of an assertion check.
pub struct StoredCredential<'a> {
    pub public_key: &'a [u8],
    pub rp_id: &'a str,
    pub backup_eligible: bool,
}

/// §7.2 from the client data to the signature. The credential id, user, counter and record update are the caller's.
/// `rp` is today's setting; the stored RP ID must match it, so moving Fathom to another
/// address retires every passkey rather than half-trusting it.
pub fn verify_assertion_ceremony(
    rp: &RelyingParty,
    stored: &StoredCredential<'_>,
    challenge: &[u8],
    client_data_json: &[u8],
    auth_data: &[u8],
    der_signature: &[u8],
) -> Result<AuthData, Refused> {
    if stored.rp_id != rp.rp_id {
        return Err(Refused::RpId);
    }
    check_client_data(client_data_json, "webauthn.get", challenge, &rp.origin)?;
    let auth = parse_auth_data(auth_data, &rp.rp_id_hash(), false)?;
    // §7.2, the BE step: backup eligibility is fixed at creation.
    if auth.backup_eligible() != stored.backup_eligible {
        return Err(Refused::BackupFlags);
    }
    verify_assertion(
        stored.public_key,
        auth_data,
        client_data_json,
        der_signature,
    )?;
    Ok(auth)
}

#[cfg(test)]
mod tests;
