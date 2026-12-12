//! The one copy of what every sealed authority list does with its rows (`.context/conventions.md`,
//! one copy of each rule): put each row's recomputed seal in the head's digest, check each
//! row's stored seal recomputes, and say which errors disqualify a row rather than fail the
//! call. Team acts, role definitions and plan rules use it; grants use
//! [`is_a_disqualification`] and keep their own digest, which spans several tables.

use crate::crypto::Key32;
use crate::grants::AuthorityError;

/// A row of a sealed list.
pub(crate) trait SealedRow {
    /// The table, as the digest names it (`team_acts/<id>`).
    const TABLE: &'static str;
    /// What a stored seal that does not recompute is called in the refusal.
    const WHAT: &'static str;
    fn id(&self) -> &str;
    fn stored_seal(&self) -> &[u8];
    /// The seal recomputed from the row as read.
    fn seal(&self, row_key: &Key32) -> [u8; 32];
}

/// The head's digest entries: every row, recomputed. Rows are never removed from a list (a
/// removal is another row), so deleting any row changes the digest.
pub(crate) fn digest_entries<R: SealedRow>(rows: &[R], row_key: &Key32) -> Vec<(String, [u8; 32])> {
    rows.iter()
        .map(|r| (format!("{}/{}", R::TABLE, r.id()), r.seal(row_key)))
        .collect()
}

/// Every row's stored seal recomputes (see `AuthorityState::verify_stored_seals`).
pub(crate) fn verify_stored_seals<R: SealedRow>(
    rows: &[R],
    row_key: &Key32,
) -> Result<(), AuthorityError> {
    for r in rows {
        if r.stored_seal() != r.seal(row_key).as_slice() {
            return Err(AuthorityError::Unverifiable(R::WHAT));
        }
    }
    Ok(())
}

/// A refusal that makes a seconding or supporting row **not count**, rather than making the
/// store untrustworthy. `Unverifiable` and `Signature` mean *this row does not say what it
/// claims*: an alarm for the row an answer is being given for, but for some other account's row
/// several steps away, just a row that supports nothing. `NoSigningKey` (a fingerprint
/// resolving to no live keyring entry) is the same kind of answer. A database error, a corrupt
/// column or a rollback propagates.
pub(crate) fn is_a_disqualification(error: &AuthorityError) -> bool {
    matches!(
        error,
        AuthorityError::Unverifiable(_)
            | AuthorityError::Signature(_)
            | AuthorityError::NoSigningKey
    )
}
