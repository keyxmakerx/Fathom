//! The one way the mail tables seal a value: a subkey of the site chain key per table, and an
//! AAD naming the label, the row and the part, so nothing opens anywhere but where it was
//! written. Also the length-prefixed field lists every sealed mail value is.

use deadpool_postgres::Transaction;

use super::outbox::MailError;
use crate::crypto::{self, Key32, NONCE_LEN};
use crate::grants;
use crate::keys::KeyRing;

/// A table's key and AAD label.
pub struct Sealer {
    key: Key32,
    aad_label: &'static [u8],
}

impl Sealer {
    /// The subkey `kdf_label` of the site chain key, in the caller's transaction.
    pub async fn open_with(
        tx: &Transaction<'_>,
        ring: &KeyRing,
        kdf_label: &[u8],
        aad_label: &'static [u8],
    ) -> Result<Self, MailError> {
        let site = grants::site_chain_key(tx, ring).await?;
        Ok(Self::from_key(
            crypto::hkdf_expand(&site, kdf_label),
            aad_label,
        ))
    }

    pub fn from_key(key: Key32, aad_label: &'static [u8]) -> Self {
        Self { key, aad_label }
    }

    fn aad(&self, id: &str, part: &str) -> Vec<u8> {
        let mut a = Vec::with_capacity(64);
        crypto::lp(&mut a, self.aad_label);
        crypto::lp(&mut a, id.as_bytes());
        crypto::lp(&mut a, part.as_bytes());
        a
    }

    /// Seal `plain` for row `id`'s `part`: the ciphertext and its nonce.
    pub fn seal(
        &self,
        id: &str,
        part: &str,
        plain: &[u8],
    ) -> Result<(Vec<u8>, [u8; NONCE_LEN]), MailError> {
        let nonce = crypto::random_nonce()?;
        let ct = crypto::seal(&self.key, &nonce, plain, &self.aad(id, part))?;
        Ok((ct, nonce))
    }

    pub fn open(
        &self,
        id: &str,
        part: &str,
        ct: &[u8],
        nonce: &[u8],
    ) -> Result<Vec<u8>, MailError> {
        let nonce: [u8; NONCE_LEN] = nonce
            .try_into()
            .map_err(|_| MailError::Corrupt("mail nonce"))?;
        crypto::open(&self.key, &nonce, ct, &self.aad(id, part))
            .map_err(|_| MailError::Corrupt("mail seal"))
    }

    /// A keyed hash under this table's key: a value that can be matched but not read back.
    pub fn mac(&self, parts: &[&str]) -> [u8; 32] {
        let mut m = Vec::new();
        crypto::lp(&mut m, self.aad_label);
        for p in parts {
            crypto::lp(&mut m, p.as_bytes());
        }
        crypto::mac(self.key.expose(), &m)
    }
}

/// Fields, each length-prefixed.
pub fn pack(fields: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for f in fields {
        crypto::lp(&mut out, f.as_bytes());
    }
    out
}

/// Every field of `bytes`, which must hold between `min` and `max` of them and nothing else.
pub fn unpack(bytes: &[u8], min: usize, max: usize) -> Result<Vec<String>, MailError> {
    let mut rest = bytes;
    let mut out = Vec::with_capacity(max);
    while !rest.is_empty() {
        if out.len() == max {
            return Err(MailError::Corrupt("mail fields"));
        }
        let (f, r) = crypto::read_lp(rest).ok_or(MailError::Corrupt("mail fields"))?;
        out.push(String::from_utf8(f.to_vec()).map_err(|_| MailError::Corrupt("mail fields"))?);
        rest = r;
    }
    if out.len() < min {
        return Err(MailError::Corrupt("mail fields"));
    }
    Ok(out)
}

/// Turn `app.mail_custody` on or off for the rest of the transaction.
pub async fn custody(tx: &Transaction<'_>, on: bool) -> Result<(), MailError> {
    tx.execute(
        "SELECT set_config('app.mail_custody', $1, true)",
        &[&if on { "yes" } else { "no" }],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_round_trip_and_extra_or_missing_fields_are_refused() {
        let packed = pack(&["a@b.c", "Reset", "t", "<p>h</p>"]);
        assert_eq!(unpack(&packed, 4, 4).unwrap()[3], "<p>h</p>");
        assert_eq!(unpack(&packed, 4, 6).unwrap().len(), 4);
        assert!(unpack(&packed, 5, 6).is_err());
        assert!(unpack(&packed, 2, 3).is_err());
        let mut longer = packed.clone();
        longer.push(0);
        assert!(unpack(&longer, 4, 6).is_err());
    }

    #[test]
    fn a_part_opens_only_as_itself() {
        let s = Sealer::from_key(Key32::from_bytes([7u8; 32]), b"fathom/test/aad/v1");
        let (ct, nonce) = s.seal("mail_1", "summary", b"x").unwrap();
        assert!(s.open("mail_1", "body", &ct, &nonce).is_err());
        assert!(s.open("mail_2", "summary", &ct, &nonce).is_err());
        assert!(s.open("mail_1", "summary", &ct, &nonce).is_ok());
        let other = Sealer::from_key(Key32::from_bytes([7u8; 32]), b"fathom/other/aad/v1");
        assert!(other.open("mail_1", "summary", &ct, &nonce).is_err());
    }
}
