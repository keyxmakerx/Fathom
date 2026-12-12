//! Rows sealed under the organisation content key: the pieces every organisation-wide sealed list
//! shares (faceplate templates, migration `0076`; the organisation's drawn models, `0240`).
//!
//! A row's body is canonical JSON sealed with ChaCha20-Poly1305 under the organisation content
//! key at the epoch it was written in (storage §12.3). Its associated data starts with the list's
//! own label and binds the tenant, the row's ids, its maker and the key epoch, so a body moved to
//! another row, organisation or epoch does not open. A list is changed one transaction at a time
//! under an advisory lock: `FOR UPDATE` needs an UPDATE grant these tables do not give the app.

use std::collections::BTreeMap;

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::crypto;
use crate::designs::DesignError;
use crate::field_defs::is_unsafe_char;
use crate::grants::Authority;
use crate::keys;

/// A sealed body as a row stores it.
pub struct Sealed {
    pub ciphertext: Vec<u8>,
    pub nonce: Vec<u8>,
    pub epoch: i32,
}

/// The associated data: the list's label, then each part length-prefixed, then the key epoch.
pub fn aad(label: &[u8], parts: &[&[u8]], epoch: i32) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(&mut a, label);
    for p in parts {
        crypto::lp(&mut a, p);
    }
    crypto::u32_le(&mut a, epoch as u32);
    a
}

/// Seals `body` under the organisation content key now. `aad` is given the epoch the key is at.
pub async fn seal(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    body: &Json,
    aad: impl Fn(i32) -> Vec<u8>,
) -> Result<Sealed, DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let key = keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?;
    let nonce = crypto::random_nonce()?;
    let ciphertext = crypto::seal(
        &key.key,
        &nonce,
        &body.to_canonical_bytes(),
        &aad(key.epoch),
    )?;
    keys::count_write_under_org_content_key(tx, &tenant, key.epoch).await?;
    Ok(Sealed {
        ciphertext,
        nonce: nonce.to_vec(),
        epoch: key.epoch,
    })
}

/// Opens rows sealed under the organisation content key, fetching each epoch's key once.
pub struct Opener<'a> {
    auth: &'a Authority<'a>,
    keys: BTreeMap<i32, crypto::Key32>,
}

impl<'a> Opener<'a> {
    pub fn new(auth: &'a Authority<'a>) -> Self {
        Opener {
            auth,
            keys: BTreeMap::new(),
        }
    }

    /// The body as canonical JSON. A body that does not open is refused, as any other sealed
    /// row is; one that opens but does not parse is corrupt (`what` names it).
    pub async fn open(
        &mut self,
        tx: &Transaction<'_>,
        epoch: i32,
        nonce: &[u8],
        ciphertext: &[u8],
        aad: &[u8],
        what: &'static str,
    ) -> Result<Json, DesignError> {
        if let std::collections::btree_map::Entry::Vacant(slot) = self.keys.entry(epoch) {
            slot.insert(
                keys::org_content_key_at_epoch(tx, self.auth.ctx, self.auth.tenant_key, epoch)
                    .await?,
            );
        }
        let nonce: [u8; crypto::NONCE_LEN] =
            nonce.try_into().map_err(|_| DesignError::Corrupt(what))?;
        let plain = crypto::open(&self.keys[&epoch], &nonce, ciphertext, aad)
            .map_err(|_| DesignError::Refused)?;
        Json::parse_canonical(&plain).map_err(|_| DesignError::Corrupt(what))
    }
}

/// Holds the organisation's `list` for the rest of the transaction.
pub async fn lock_list(tx: &Transaction<'_>, list: &str, tenant: &str) -> Result<(), DesignError> {
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext($1))",
        &[&format!("{list}:{tenant}")],
    )
    .await?;
    Ok(())
}

/// One line of text a person typed: control and invisible characters refused, runs of white
/// space made one space, 1 to `max` characters. `None` when it is not.
pub fn clean_line(raw: &str, max: usize) -> Option<String> {
    if raw.chars().any(is_unsafe_char) {
        return None;
    }
    let t = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!t.is_empty() && t.chars().count() <= max).then_some(t)
}

/// A lower-case word from one of the engine's own lists (a connector, a face, a shape).
pub fn is_word(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_refuses_invisible_characters_and_folds_white_space() {
        assert_eq!(clean_line("  PSU   1 ", 10).as_deref(), Some("PSU 1"));
        assert_eq!(clean_line("a\u{202e}b", 10), None);
        assert_eq!(clean_line("a\u{200b}b", 10), None);
        assert_eq!(clean_line("   ", 10), None);
        assert_eq!(clean_line("abcdefghijk", 10), None);
    }

    #[test]
    fn the_associated_data_binds_every_part_and_the_epoch() {
        let a = aad(b"label", &[b"t", b"id"], 1);
        assert_ne!(a, aad(b"label", &[b"t", b"id"], 2));
        assert_ne!(a, aad(b"label", &[b"ti", b"d"], 1));
        assert_ne!(a, aad(b"other", &[b"t", b"id"], 1));
    }
}
