//! Who may do what in Purchases (ADR-0111 decision 2): the one access check.
//!
//! Every Purchases route calls [`require`], in the same transaction as the read or write. No
//! folder or design capability is looked at: access is a purchase grant
//! ([`crate::purchase_grants`]), except that a Steward of the organisation's root has Edit
//! without one. Every refusal is [`AuthorityError::NotAuthorised`], so "not yours" and "not
//! there" read the same.

use std::collections::BTreeSet;
use std::sync::Mutex;

use deadpool_postgres::Transaction;

use crate::authority::Capability;
use crate::crypto::now_unix;
use crate::grants::{self, Authority, AuthorityError, QuorumPass, VerifiedAuthorityState};
use crate::purchase_grants::{self, Level};
use crate::repo;

/// What a route needs of the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// Any level: purchases, lines, suppliers' names.
    See,
    /// Receive or Edit: record slips and add slip photos.
    Receive,
    /// Edit: create and change.
    Edit,
    /// A Steward of the organisation's root: the grants themselves.
    Steward,
}

/// What the caller holds, for the length of one transaction.
pub struct Access {
    pub levels: BTreeSet<Level>,
    pub steward: bool,
    pub(crate) verified: VerifiedAuthorityState,
}

impl Access {
    /// Read or Edit: prices may be opened and sent (ADR-0111 decision 3).
    pub fn sees_prices(&self) -> bool {
        self.levels.contains(&Level::Read) || self.levels.contains(&Level::Edit)
    }
}

/// The caller's access, or [`AuthorityError::NotAuthorised`] when it does not meet `need`.
pub async fn require(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    need: Need,
) -> Result<Access, AuthorityError> {
    let actor = auth.ctx.actor().to_string();
    let organisation = auth.ctx.tenant().to_string();
    // A disabled account, or one with no membership row, has nothing (2.5).
    if repo::account_disabled(tx, &actor).await? != Some(false) {
        return Err(AuthorityError::NotAuthorised);
    }
    let member = tx
        .query_opt(
            "SELECT 1 FROM memberships WHERE organisation_id = $1 AND account_id = $2",
            &[&organisation, &actor],
        )
        .await?;
    if member.is_none() {
        return Err(AuthorityError::NotAuthorised);
    }

    let verified = grants::verify_authority_state(tx, auth).await?;
    let steward =
        grants::holds_in_verified_state(tx, auth, &verified, None, Capability::Steward).await?;
    let levels = if steward {
        // Edit without a grant; an empty set does not remove it (2.4).
        BTreeSet::from([Level::Edit])
    } else {
        let pass = Mutex::new(QuorumPass::default());
        purchase_grants::levels_of(tx, auth.ring, &verified, &actor, now_unix(), &pass).await?
    };
    let enough = match need {
        Need::See => !levels.is_empty(),
        Need::Receive => levels.contains(&Level::Receive) || levels.contains(&Level::Edit),
        Need::Edit => levels.contains(&Level::Edit),
        Need::Steward => steward,
    };
    if !enough {
        return Err(AuthorityError::NotAuthorised);
    }
    Ok(Access {
        levels,
        steward,
        verified,
    })
}
