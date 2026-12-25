//! Rows sealed under an organisation's own key: the pieces every organisation-wide sealed list
//! shares (faceplate templates, migration `0076`; the organisation's drawn models, `0240`, both
//! under the content key; Purchases, `0320`, under the purchases key).
//!
//! A row's body is canonical JSON sealed with ChaCha20-Poly1305 under the list's
//! key at the epoch it was written in (storage §12.3). Its associated data starts with the list's
//! own label and binds the tenant, the row's ids, its maker and the key epoch, so a body moved to
//! another row, organisation or epoch does not open. A list is changed one transaction at a time
//! under an advisory lock: `FOR UPDATE` needs an UPDATE grant these tables do not give the app.

use std::collections::BTreeMap;

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::crypto;
use crate::designs::DesignError;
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

/// Which of the organisation's keys a list is sealed under.
#[derive(Clone, Copy)]
pub enum OrgKey {
    Content,
    Purchases,
}

/// Seals `body` under the organisation content key now. `aad` is given the epoch the key is at.
pub async fn seal(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    body: &Json,
    aad: impl Fn(i32) -> Vec<u8>,
) -> Result<Sealed, DesignError> {
    seal_under(tx, auth, OrgKey::Content, body, aad).await
}

/// [`seal`] under the key named.
pub async fn seal_under(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    which: OrgKey,
    body: &Json,
    aad: impl Fn(i32) -> Vec<u8>,
) -> Result<Sealed, DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let key = match which {
        OrgKey::Content => keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?,
        OrgKey::Purchases => keys::purchase_key(tx, auth.ctx, auth.tenant_key).await?,
    };
    let nonce = crypto::random_nonce()?;
    let ciphertext = crypto::seal(
        &key.key,
        &nonce,
        &body.to_canonical_bytes(),
        &aad(key.epoch),
    )?;
    match which {
        OrgKey::Content => keys::count_write_under_org_content_key(tx, &tenant, key.epoch).await?,
        OrgKey::Purchases => keys::count_write_under_purchase_key(tx, &tenant, key.epoch).await?,
    };
    Ok(Sealed {
        ciphertext,
        nonce: nonce.to_vec(),
        epoch: key.epoch,
    })
}

/// [`seal_under`] the purchases key for many bodies at once: the key is fetched and its writes
/// counted once. `aad` is given each body's place in the list and the epoch.
pub async fn seal_many_purchases(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    bodies: &[Json],
    aad: impl Fn(usize, i32) -> Vec<u8>,
) -> Result<Vec<Sealed>, DesignError> {
    if bodies.is_empty() {
        return Ok(Vec::new());
    }
    let tenant = auth.ctx.tenant().to_string();
    let key = keys::purchase_key(tx, auth.ctx, auth.tenant_key).await?;
    let mut out = Vec::with_capacity(bodies.len());
    for (i, body) in bodies.iter().enumerate() {
        let nonce = crypto::random_nonce()?;
        let ciphertext = crypto::seal(
            &key.key,
            &nonce,
            &body.to_canonical_bytes(),
            &aad(i, key.epoch),
        )?;
        out.push(Sealed {
            ciphertext,
            nonce: nonce.to_vec(),
            epoch: key.epoch,
        });
    }
    keys::count_writes_under_purchase_key(tx, &tenant, key.epoch, bodies.len() as i64).await?;
    Ok(out)
}

/// Opens rows sealed under one of the organisation's keys, fetching each epoch's key once.
pub struct Opener<'a> {
    auth: &'a Authority<'a>,
    which: OrgKey,
    keys: BTreeMap<i32, crypto::Key32>,
}

impl<'a> Opener<'a> {
    /// For rows under the organisation content key.
    pub fn new(auth: &'a Authority<'a>) -> Self {
        Self::under(auth, OrgKey::Content)
    }

    pub fn under(auth: &'a Authority<'a>, which: OrgKey) -> Self {
        Opener {
            auth,
            which,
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
            let (ctx, tenant_key) = (self.auth.ctx, self.auth.tenant_key);
            slot.insert(match self.which {
                OrgKey::Content => {
                    keys::org_content_key_at_epoch(tx, ctx, tenant_key, epoch).await?
                }
                OrgKey::Purchases => {
                    keys::purchase_key_at_epoch(tx, ctx, tenant_key, epoch).await?
                }
            });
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
    fn the_associated_data_binds_every_part_and_the_epoch() {
        let a = aad(b"label", &[b"t", b"id"], 1);
        assert_ne!(a, aad(b"label", &[b"t", b"id"], 2));
        assert_ne!(a, aad(b"label", &[b"ti", b"d"], 1));
        assert_ne!(a, aad(b"other", &[b"t", b"id"], 1));
    }
}
