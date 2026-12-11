//! Byte-level tests for `webauthn.rs`, and a seeded fuzz over every parser (admin §15.4: "a DER
//! parse of attacker-supplied bytes sits on the verification path: fuzz it").

use super::*;
use p256::ecdsa::SigningKey;

#[path = "../../tests/support/authenticator.rs"]
mod authenticator;
use authenticator::{
    attestation, auth_data, cbor_head_bytes, cbytes, cint, cose, ctext, der, high_s, point, sign,
};

const ORIGIN: &str = "https://fathom.example";

fn rp() -> RelyingParty {
    RelyingParty::from_public_url(ORIGIN).expect("a valid origin")
}

fn key() -> SigningKey {
    SigningKey::from_slice(&[9u8; 32]).expect("a valid scalar")
}

fn client_data(ty: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
    authenticator::client_data(ty, &crate::oauth::b64url(challenge), origin)
}

// ---- the relying party ----

#[test]
fn the_public_url_decides_the_origin_and_rp_id() {
    let rp = RelyingParty::from_public_url("https://fathom.example:8443/").unwrap();
    assert_eq!(rp.origin, "https://fathom.example:8443");
    assert_eq!(rp.rp_id, "fathom.example");
    let upper = RelyingParty::from_public_url("HTTPS://Fathom.Example:443").unwrap();
    assert_eq!(upper.origin, "https://fathom.example");
    assert_eq!(upper.rp_id, "fathom.example");
    let local = RelyingParty::from_public_url("http://localhost:8080").unwrap();
    assert_eq!(local.rp_id, "localhost");
    for bad in [
        "http://fathom.example",
        "https://10.0.0.1",
        "http://127.0.0.1:8080",
        "https://fathom.example/path",
        "https://user@fathom.example",
        "https://fathom.example:0",
        "https://fathom.example:99999",
        "ftp://fathom.example",
        "fathom.example",
        "https://",
        "https://[::1]",
        "https://-bad.example",
    ] {
        assert!(
            RelyingParty::from_public_url(bad).is_err(),
            "{bad} was accepted"
        );
    }
}

// ---- clientDataJSON ----

#[test]
fn client_data_as_chromium_writes_it_passes() {
    let c = [7u8; 32];
    let mut cdj = client_data("webauthn.get", &c, ORIGIN);
    assert_eq!(check_client_data(&cdj, "webauthn.get", &c, ORIGIN), Ok(()));
    // Chromium sometimes appends a key; the prefix still decides.
    cdj.pop();
    cdj.extend_from_slice(b",\"other_keys_can_be_added_here\":\"do not compare\"}");
    assert_eq!(check_client_data(&cdj, "webauthn.get", &c, ORIGIN), Ok(()));
}

#[test]
fn client_data_without_cross_origin_passes_as_safari_17_writes_it() {
    let c = [7u8; 32];
    let cdj = format!(
        "{{\"type\":\"webauthn.get\",\"challenge\":\"{}\",\"origin\":\"{ORIGIN}\"}}",
        crate::oauth::b64url(&c)
    );
    assert_eq!(
        check_client_data(cdj.as_bytes(), "webauthn.get", &c, ORIGIN),
        Ok(())
    );
}

#[test]
fn client_data_refusals() {
    let c = [7u8; 32];
    let good = String::from_utf8(client_data("webauthn.get", &c, ORIGIN)).unwrap();
    let cases = [
        good.replace("webauthn.get", "webauthn.create"),
        good.replace(ORIGIN, "https://fathom.example.evil"),
        good.replace(ORIGIN, "https://evil.example"),
        good.replace("\"crossOrigin\":false", "\"crossOrigin\":true"),
        good.replace("false}", "false,\"topOrigin\":\"https://evil.example\"}"),
        good.replace(",\"crossOrigin\":false", ",\"x\":1,\"crossOrigin\":true"),
        good.replace(&crate::oauth::b64url(&c), &crate::oauth::b64url(&[8u8; 32])),
        good.trim_end_matches('}').to_string(),
        format!("\u{feff}{good}"),
        good.replace(",\"crossOrigin\":false}", ",\"crossOrigin\":falsey}"),
    ];
    for case in cases {
        assert_eq!(
            check_client_data(case.as_bytes(), "webauthn.get", &c, ORIGIN),
            Err(Refused::ClientData),
            "accepted: {case}"
        );
    }
}

#[test]
fn ccd_to_string_escapes_as_the_recommendation_says() {
    let mut out = Vec::new();
    ccd_to_string(&mut out, "a\"b\\c\u{1}d\u{e9}");
    assert_eq!(out, b"\"a\\\"b\\\\c\\u0001d\xc3\xa9\"".to_vec());
}

// ---- registration ----

fn registration(flags: u8, id: &[u8], key_bytes: Vec<u8>) -> (Vec<u8>, Vec<u8>, [u8; 32]) {
    let c = [3u8; 32];
    let auth = auth_data("fathom.example", flags, 0, Some((id, key_bytes)));
    (
        client_data("webauthn.create", &c, ORIGIN),
        attestation(&auth),
        c,
    )
}

#[test]
fn a_registration_verifies_and_keeps_the_hand_parsed_key() {
    let k = key();
    let (cdj, att, c) = registration(0x45 | 0x08 | 0x10, b"cred-1", cose(&point(&k)));
    let reg = verify_registration(&rp(), &c, &cdj, &att).unwrap();
    assert_eq!(reg.credential_id, b"cred-1");
    assert_eq!(reg.public_key, point(&k));
    assert!(reg.user_verified && reg.backup_eligible && reg.backup_state);
}

#[test]
fn registration_refusals() {
    let k = key();
    let p = point(&k);
    let rp = rp();
    let check = |flags: u8, id: &[u8], cose_bytes: Vec<u8>, want: Refused| {
        let (cdj, att, c) = registration(flags, id, cose_bytes);
        assert_eq!(verify_registration(&rp, &c, &cdj, &att), Err(want));
    };
    check(0x40, b"id", cose(&p), Refused::UserNotPresent);
    check(0x41 | 0x10, b"id", cose(&p), Refused::BackupFlags);
    check(0x01, b"id", cose(&p), Refused::NotAttested);
    check(0x41, b"", cose(&p), Refused::CredentialId);
    check(0x41, &[1u8; 1024], cose(&p), Refused::CredentialId);

    // RS256 (-257) is refused by name (§15.4).
    let mut rs = cose(&p);
    let at = rs.iter().position(|&b| b == 0x26).unwrap(); // -7
    rs.splice(at..at + 1, cint(-257));
    check(0x41, b"id", rs, Refused::PublicKey);

    // A sixth label, a repeated label, a short x, a point off the curve.
    let mut six = cose(&p);
    six[0] = 0xa6;
    six.extend(cint(-4));
    six.extend(cbytes(&[0u8; 32]));
    check(0x41, b"id", six, Refused::PublicKey);
    let mut twice = cbor_head_bytes(5, 5);
    for part in [cint(1), cint(2), cint(1), cint(2), cint(-1), cint(1)] {
        twice.extend(part);
    }
    twice.extend(cint(-2));
    twice.extend(cbytes(&p[1..33]));
    twice.extend(cint(-3));
    twice.extend(cbytes(&p[33..]));
    check(0x41, b"id", twice, Refused::PublicKey);
    let mut off = p;
    off[64] ^= 1;
    check(0x41, b"id", cose(&off), Refused::PublicKey);

    // The wrong RP ID and a trailing byte.
    let c = [3u8; 32];
    let auth = auth_data("evil.example", 0x41, 0, Some((b"id", cose(&p))));
    let cdj = client_data("webauthn.create", &c, ORIGIN);
    assert_eq!(
        verify_registration(&rp, &c, &cdj, &attestation(&auth)),
        Err(Refused::RpId)
    );
    let mut auth = auth_data("fathom.example", 0x41, 0, Some((b"id", cose(&p))));
    auth.push(0);
    assert_eq!(
        verify_registration(&rp, &c, &cdj, &attestation(&auth)),
        Err(Refused::Trailing)
    );
    // An assertion's client data is not a registration's.
    let get = client_data("webauthn.get", &c, ORIGIN);
    let auth = auth_data("fathom.example", 0x41, 0, Some((b"id", cose(&p))));
    assert_eq!(
        verify_registration(&rp, &c, &get, &attestation(&auth)),
        Err(Refused::ClientData)
    );
}

#[test]
fn an_attestation_object_is_exactly_three_known_keys() {
    let auth = auth_data(
        "fathom.example",
        0x41,
        0,
        Some((b"id", cose(&point(&key())))),
    );
    assert!(auth_data_of_attestation(&attestation(&auth)).is_ok());
    let mut four = attestation(&auth);
    four[0] = 0xa4;
    four.extend(ctext("x"));
    four.extend(cint(1));
    assert_eq!(
        auth_data_of_attestation(&four),
        Err(Refused::AttestationObject)
    );
    let mut trailing = attestation(&auth);
    trailing.push(0);
    assert_eq!(auth_data_of_attestation(&trailing), Err(Refused::Trailing));
    // An indefinite-length map is refused, not followed.
    let mut indefinite = attestation(&auth);
    indefinite[0] = 0xbf;
    assert!(auth_data_of_attestation(&indefinite).is_err());
}

// ---- assertions ----

fn stored<'a>(p: &'a [u8], be: bool) -> StoredCredential<'a> {
    StoredCredential {
        public_key: p,
        rp_id: "fathom.example",
        backup_eligible: be,
    }
}

#[test]
fn an_assertion_verifies_and_its_high_s_twin_too() {
    let k = key();
    let p = point(&k);
    let c = signin_challenge(&[5u8; 32]);
    let auth = auth_data("fathom.example", 0x05, 7, None);
    let cdj = client_data("webauthn.get", &c, ORIGIN);
    let fixed = sign(&k, &auth, &cdj);
    let got = verify_assertion_ceremony(&rp(), &stored(&p, false), &c, &cdj, &auth, &der(&fixed))
        .unwrap();
    assert_eq!(got.sign_count, 7);
    assert!(got.user_verified());
    let twin = high_s(&fixed);
    let twin_sig = Signature::from_slice(&twin).unwrap();
    assert_ne!(twin_sig, twin_sig.normalize_s(), "the twin is high-S");
    assert!(
        verify_assertion_ceremony(&rp(), &stored(&p, false), &c, &cdj, &auth, &der(&twin)).is_ok()
    );
}

#[test]
fn assertion_refusals() {
    let k = key();
    let p = point(&k);
    let rp = rp();
    let c = [5u8; 32];
    let cdj = client_data("webauthn.get", &c, ORIGIN);
    let auth = auth_data("fathom.example", 0x01, 0, None);
    let good = der(&sign(&k, &auth, &cdj));

    let other = SigningKey::from_slice(&[11u8; 32]).unwrap();
    let wrong = der(&sign(&other, &auth, &cdj));
    assert_eq!(
        verify_assertion_ceremony(&rp, &stored(&p, false), &c, &cdj, &auth, &wrong),
        Err(Refused::Signature)
    );
    // A signature over different client data.
    let other_cdj = client_data("webauthn.get", &[6u8; 32], ORIGIN);
    assert_eq!(
        verify_assertion_ceremony(
            &rp,
            &stored(&p, false),
            &[6u8; 32],
            &other_cdj,
            &auth,
            &good
        ),
        Err(Refused::Signature)
    );
    // Backup eligibility changed since creation.
    assert_eq!(
        verify_assertion_ceremony(&rp, &stored(&p, true), &c, &cdj, &auth, &good),
        Err(Refused::BackupFlags)
    );
    // Stored for another RP ID: Fathom moved address.
    let moved = StoredCredential {
        rp_id: "old.example",
        ..stored(&p, false)
    };
    assert_eq!(
        verify_assertion_ceremony(&rp, &moved, &c, &cdj, &auth, &good),
        Err(Refused::RpId)
    );
    // Attested data in an assertion, and no user presence.
    let at = auth_data("fathom.example", 0x41, 0, Some((b"id", cose(&p))));
    assert_eq!(
        verify_assertion_ceremony(&rp, &stored(&p, false), &c, &cdj, &at, &good),
        Err(Refused::UnexpectedAttested)
    );
    let absent = auth_data("fathom.example", 0x00, 0, None);
    assert_eq!(
        verify_assertion_ceremony(&rp, &stored(&p, false), &c, &cdj, &absent, &good),
        Err(Refused::UserNotPresent)
    );
}

#[test]
fn extensions_are_read_past_when_flagged_and_refused_when_not() {
    let k = key();
    let p = point(&k);
    let c = [5u8; 32];
    let cdj = client_data("webauthn.get", &c, ORIGIN);
    let mut auth = auth_data("fathom.example", 0x81, 1, None);
    let mut ext = cbor_head_bytes(5, 1);
    ext.extend(ctext("credProtect"));
    ext.extend(cint(2));
    auth.extend(ext.clone());
    let sig = der(&sign(&k, &auth, &cdj));
    assert!(verify_assertion_ceremony(&rp(), &stored(&p, false), &c, &cdj, &auth, &sig).is_ok());

    let mut unflagged = auth_data("fathom.example", 0x01, 1, None);
    unflagged.extend(ext);
    assert_eq!(
        parse_auth_data(&unflagged, &rp().rp_id_hash(), false),
        Err(Refused::Trailing)
    );
}

// ---- DER ----

#[test]
fn der_is_strict() {
    let fixed = sign(&key(), b"a", b"b");
    let good = der(&fixed);
    assert_eq!(der_signature_to_fixed(&good), Ok(fixed));
    let refused = |bytes: &[u8]| {
        assert_eq!(
            der_signature_to_fixed(bytes),
            Err(Refused::SignatureEncoding),
            "accepted {bytes:02x?}"
        )
    };
    // Trailing byte; length that lies; long-form length; wrong tags.
    let mut t = good.clone();
    t.push(0);
    refused(&t);
    let mut l = good.clone();
    l[1] += 1;
    refused(&l);
    let mut long = vec![0x30, 0x81, good[1]];
    long.extend_from_slice(&good[2..]);
    refused(&long);
    let mut tag = good.clone();
    tag[0] = 0x31;
    refused(&tag);
    // A redundant leading zero, and a negative integer.
    refused(&[0x30, 0x07, 0x02, 0x02, 0x00, 0x01, 0x02, 0x01, 0x01]);
    refused(&[0x30, 0x06, 0x02, 0x01, 0x81, 0x02, 0x01, 0x01]);
    // 33 bytes of magnitude.
    let mut big = vec![0x30, 0x26, 0x02, 0x21];
    big.extend_from_slice(&[0x01; 33]);
    big.extend_from_slice(&[0x02, 0x01, 0x01]);
    refused(&big);
}

// ---- the seeded fuzz ----

struct XorShift(u64);
impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn byte(&mut self) -> u8 {
        self.next() as u8
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn mutate(rng: &mut XorShift, input: &[u8]) -> Vec<u8> {
    let mut v = input.to_vec();
    for _ in 0..=rng.below(4) {
        match rng.below(4) {
            0 if !v.is_empty() => {
                let i = rng.below(v.len());
                v[i] ^= 1 << rng.below(8);
            }
            1 if !v.is_empty() => {
                let i = rng.below(v.len());
                v.truncate(i);
            }
            2 => {
                let i = rng.below(v.len() + 1);
                v.insert(i, rng.byte());
            }
            _ if !v.is_empty() => {
                let i = rng.below(v.len());
                v[i] = rng.byte();
            }
            _ => {}
        }
    }
    v
}

/// No input panics any parser, and every DER the parser accepts is the canonical encoding of
/// what it returned, so one signature has exactly one accepted byte string.
#[test]
fn seeded_fuzz_over_every_parser() {
    let k = key();
    let p = point(&k);
    let rp = rp();
    let c = [5u8; 32];
    let cdj = client_data("webauthn.get", &c, ORIGIN);
    let auth = auth_data("fathom.example", 0x01, 0, None);
    let sig = der(&sign(&k, &auth, &cdj));
    let reg_auth = auth_data("fathom.example", 0x41, 0, Some((b"cred", cose(&p))));
    let att = attestation(&reg_auth);
    let mut rng = XorShift(0x5eed_f00d_cafe_d00d);

    for round in 0..60_000 {
        let random: Vec<u8> = (0..rng.below(120)).map(|_| rng.byte()).collect();
        for input in [
            random.clone(),
            mutate(&mut rng, &sig),
            mutate(&mut rng, &att),
            mutate(&mut rng, &reg_auth),
            mutate(&mut rng, &cdj),
        ] {
            if let Ok(fixed) = der_signature_to_fixed(&input) {
                assert_eq!(
                    der(&fixed),
                    input,
                    "round {round}: non-canonical DER accepted"
                );
            }
            let _ = auth_data_of_attestation(&input);
            let _ = parse_auth_data(&input, &rp.rp_id_hash(), true);
            let _ = parse_auth_data(&input, &rp.rp_id_hash(), false);
            let _ = check_client_data(&input, "webauthn.get", &c, ORIGIN);
            let _ = cbor_skip(&input, 0, 0);
        }
        // A mutated assertion verifies only if nothing that matters changed.
        let m_sig = mutate(&mut rng, &sig);
        if m_sig != sig {
            assert!(
                verify_assertion_ceremony(&rp, &stored(&p, false), &c, &cdj, &auth, &m_sig)
                    .is_err()
                    || der_signature_to_fixed(&m_sig).ok() == der_signature_to_fixed(&sig).ok(),
                "round {round}: a changed signature verified"
            );
        }
        let m_auth = mutate(&mut rng, &auth);
        if m_auth != auth {
            assert!(
                verify_assertion_ceremony(&rp, &stored(&p, false), &c, &cdj, &m_auth, &sig)
                    .is_err(),
                "round {round}: changed authenticator data verified"
            );
        }
    }
}

#[test]
fn deep_cbor_nesting_is_refused_not_followed() {
    let mut deep = vec![0x81u8; 64];
    deep.push(0x00);
    assert_eq!(cbor_skip(&deep, 0, 0), Err(Refused::Cbor));
    // A count larger than the input is refused before any loop.
    assert_eq!(
        cbor_skip(
            &[0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            0,
            0
        ),
        Err(Refused::Cbor)
    );
}

#[test]
fn every_label_is_scoped_and_versioned() {
    for (name, _) in LABELS {
        assert!(
            name.starts_with("fathom/webauthn/") && name.ends_with("/v1"),
            "{name}"
        );
    }
    let source = include_str!("../webauthn.rs");
    for (name, _) in LABELS {
        assert!(
            source.contains(&format!("b\"{name}\"")),
            "{name} is listed and unused"
        );
    }
}

#[test]
fn signin_challenge_known_answer() {
    // Independent vector, 2026-12-11: python3 hashlib over LP(label) ‖ LP(bytes 0..31). The
    // client's `crypto/session.test.ts` checks the same pair against `passkeySignInChallenge`.
    let mut s = [0u8; 32];
    for (i, b) in s.iter_mut().enumerate() {
        *b = i as u8;
    }
    let hex: String = signin_challenge(&s)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        hex,
        "57b17b1fd35d315197e9bb9ce8fbfa6b720a89d99b955636930d4c2064459ccd"
    );
}

#[test]
fn a_host_a_browser_reads_as_a_number_is_not_an_rp_id() {
    for url in [
        "https://0x7f.0.0.1",
        "https://0x7f000001",
        "https://fathom.1",
        "https://127.0.0.1",
    ] {
        assert!(RelyingParty::from_public_url(url).is_err(), "{url}");
    }
    assert!(RelyingParty::from_public_url("https://fathom.example").is_ok());
    assert!(RelyingParty::from_public_url("https://a1.example").is_ok());
}
