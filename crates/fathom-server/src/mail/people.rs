//! Each person's side of mail (ADR-0085 decisions 5 and 6, ADR-0106): where their notices go,
//! what they chose for each, when their digest goes, the browsers and networks they have
//! signed in from, and each organisation's titles switch (migration 0136).
//!
//! **Where a notice goes.** An address the person added and confirmed by the link mailed to
//! it, or else their sign-in when it is an address. Never an address nobody confirmed.
//!
//! Everything here runs under `app.mail_custody`; callers check the session first and pass
//! only the caller's own account, or an organisation they steward.

use std::collections::BTreeMap;

use deadpool_postgres::Transaction;

use super::message::plausible_address;
use super::outbox::MailError;
use super::sealed::{custody, Sealer};
use crate::crypto::now_unix;
use crate::keys::KeyRing;

const KDF_PEOPLE: &[u8] = b"fathom/mail/people/v1";
const AAD_PEOPLE: &[u8] = b"fathom/mail/people/aad/v1";

/// How long a confirmation link works.
pub const CONFIRM_LIFETIME_SECONDS: i64 = 24 * 3600;
/// How soon another confirmation link may be sent.
pub const CONFIRM_RESEND_SECONDS: i64 = 60;
/// Confirmation links one account may ask for in the sign-in rate window.
pub const CONFIRMS_PER_WINDOW: i32 = 3;
/// The tag a confirmation token is hashed under (`crypto::token_hash`).
const CONFIRM_TOKEN_TAG: &[u8] = b"fathom/mail/people/confirm/v1";
/// When a digest goes, by default: 07:00 UTC.
pub const DEFAULT_DIGEST_HOUR: i16 = 7;

/// A notice a person chooses for themselves. Security mails are not here: they cannot be
/// turned off (ADR-0085 decision 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NoticeKind {
    WorkAssigned,
    WorkDifferently,
    WorkStarted,
    WorkDone,
    WorkDue,
    OrderPlaced,
    OrderDone,
    WarrantyEnding,
}

impl NoticeKind {
    pub const ALL: [NoticeKind; 8] = [
        Self::WorkAssigned,
        Self::WorkDifferently,
        Self::WorkStarted,
        Self::WorkDone,
        Self::WorkDue,
        Self::OrderPlaced,
        Self::OrderDone,
        Self::WarrantyEnding,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkAssigned => "work_assigned",
            Self::WorkDifferently => "work_differently",
            Self::WorkStarted => "work_started",
            Self::WorkDone => "work_done",
            Self::WorkDue => "work_due",
            Self::OrderPlaced => "order_placed",
            Self::OrderDone => "order_done",
            Self::WarrantyEnding => "warranty_ending",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// ADR-0085 decision 4: at once for what needs a person, the digest for the rest.
    pub fn default_how(self) -> How {
        match self {
            Self::WorkAssigned | Self::WorkDifferently | Self::OrderPlaced | Self::OrderDone => {
                How::Now
            }
            Self::WorkStarted | Self::WorkDone | Self::WorkDue | Self::WarrantyEnding => {
                How::Digest
            }
        }
    }
}

/// When a notice goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Now,
    Digest,
    Off,
}

impl How {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Now => "now",
            Self::Digest => "digest",
            Self::Off => "off",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [Self::Now, Self::Digest, Self::Off]
            .into_iter()
            .find(|h| h.as_str() == s)
    }
}

/// Where a person's notices go, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    /// An address they added and confirmed.
    Added(String),
    /// Their sign-in, which is an address.
    SignIn(String),
    /// Neither: nothing is mailed to them.
    None,
}

impl Address {
    pub fn get(&self) -> Option<&str> {
        match self {
            Self::Added(a) | Self::SignIn(a) => Some(a),
            Self::None => None,
        }
    }
}

/// A person's mail settings as their Account page shows them.
#[derive(Clone, Debug)]
pub struct Settings {
    pub address: Address,
    /// An address waiting for its link to be opened, and until when.
    pub pending: Option<(String, i64)>,
    pub choices: BTreeMap<NoticeKind, How>,
    pub digest_hour: i16,
}

async fn sealer(tx: &Transaction<'_>, ring: &KeyRing) -> Result<Sealer, MailError> {
    Sealer::open_with(tx, ring, KDF_PEOPLE, AAD_PEOPLE).await
}

/// An account's name, and its sign-in when that is an address.
#[derive(Debug, Clone, Default)]
pub struct Who {
    pub name: Option<String>,
    pub sign_in: Option<String>,
    pub disabled: bool,
}

/// Who `account` is. Read by setting `app.account_id` to that account for one statement
/// (`accounts_readable`'s own-row clause) and putting it back.
pub async fn who(tx: &Transaction<'_>, account: &str) -> Result<Who, MailError> {
    let prior: String = tx
        .query_one(
            "SELECT coalesce(current_setting('app.account_id', true), '')",
            &[],
        )
        .await?
        .get(0);
    tx.execute("SELECT set_config('app.account_id', $1, true)", &[&account])
        .await?;
    let row = tx
        .query_opt(
            "SELECT email, display_name, disabled_at IS NOT NULL FROM accounts WHERE id = $1",
            &[&account],
        )
        .await?;
    tx.execute("SELECT set_config('app.account_id', $1, true)", &[&prior])
        .await?;
    Ok(row
        .map(|r| Who {
            name: Some(r.get(1)),
            sign_in: Some(r.get::<_, String>(0)).filter(|a| plausible_address(a)),
            disabled: r.get(2),
        })
        .unwrap_or_default())
}

/// Where mail to `account`'s sign-in goes: nowhere when it is disabled or not an address.
pub async fn sign_in_address(
    tx: &Transaction<'_>,
    account: &str,
) -> Result<Option<String>, MailError> {
    let who = who(tx, account).await?;
    Ok(who.sign_in.filter(|_| !who.disabled))
}

/// Where `account`'s notices go.
pub async fn address_of(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
) -> Result<Address, MailError> {
    custody(tx, true).await?;
    let row = tx
        .query_opt(
            "SELECT address_ct, address_nonce FROM mail_people \
              WHERE account_id = $1 AND address_ct IS NOT NULL",
            &[&account],
        )
        .await?;
    custody(tx, false).await?;
    if let Some(row) = row {
        let ct: Vec<u8> = row.get(0);
        let nonce: Vec<u8> = row.get(1);
        let plain = sealer(tx, ring)
            .await?
            .open(account, "address", &ct, &nonce)?;
        let a = String::from_utf8(plain).map_err(|_| MailError::Corrupt("mail address"))?;
        return Ok(Address::Added(a));
    }
    Ok(match sign_in_address(tx, account).await? {
        Some(a) => Address::SignIn(a),
        None => Address::None,
    })
}

/// When `account` wants notices of `kind`.
pub async fn how(tx: &Transaction<'_>, account: &str, kind: NoticeKind) -> Result<How, MailError> {
    custody(tx, true).await?;
    let row = tx
        .query_opt(
            "SELECT how FROM mail_choices WHERE account_id = $1 AND kind = $2",
            &[&account, &kind.as_str()],
        )
        .await?;
    custody(tx, false).await?;
    Ok(row
        .and_then(|r| How::parse(&r.get::<_, String>(0)))
        .unwrap_or_else(|| kind.default_how()))
}

/// Everything the Account page shows.
pub async fn settings(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
) -> Result<Settings, MailError> {
    let address = address_of(tx, ring, account).await?;
    custody(tx, true).await?;
    let row = tx
        .query_opt(
            "SELECT pending_ct, pending_nonce, EXTRACT(EPOCH FROM pending_expires_at)::bigint, \
                    digest_hour \
               FROM mail_people WHERE account_id = $1",
            &[&account],
        )
        .await?;
    let chosen = tx
        .query(
            "SELECT kind, how FROM mail_choices WHERE account_id = $1",
            &[&account],
        )
        .await?;
    custody(tx, false).await?;
    let mut pending = None;
    let mut digest_hour = DEFAULT_DIGEST_HOUR;
    if let Some(row) = row {
        digest_hour = row.get(3);
        let ct: Option<Vec<u8>> = row.get(0);
        let nonce: Option<Vec<u8>> = row.get(1);
        let until: Option<i64> = row.get(2);
        if let (Some(ct), Some(nonce), Some(until)) = (ct, nonce, until) {
            if until > now_unix() {
                let plain = sealer(tx, ring)
                    .await?
                    .open(account, "pending", &ct, &nonce)?;
                let a = String::from_utf8(plain).map_err(|_| MailError::Corrupt("mail address"))?;
                pending = Some((a, until));
            }
        }
    }
    let mut choices: BTreeMap<NoticeKind, How> = NoticeKind::ALL
        .into_iter()
        .map(|k| (k, k.default_how()))
        .collect();
    for r in chosen {
        if let (Some(k), Some(h)) = (
            NoticeKind::parse(&r.get::<_, String>(0)),
            How::parse(&r.get::<_, String>(1)),
        ) {
            choices.insert(k, h);
        }
    }
    Ok(Settings {
        address,
        pending,
        choices,
        digest_hour,
    })
}

fn token_hash(token: &[u8]) -> Vec<u8> {
    crate::crypto::token_hash(CONFIRM_TOKEN_TAG, token).to_vec()
}

/// Start adding `address`: hold it, sealed, beside the hash of a new 32-byte token, and answer
/// the token for the confirmation mail. Replaces any address already waiting.
pub async fn begin_address(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    address: &str,
) -> Result<[u8; 32], MailError> {
    let address = address.trim();
    if !plausible_address(address) {
        return Err(MailError::Refused(
            "That is not an email address Fathom can send to.",
        ));
    }
    custody(tx, true).await?;
    let recent = tx
        .query_opt(
            "SELECT 1 FROM mail_people WHERE account_id = $1 \
               AND pending_sent_at > now() - make_interval(secs => $2)",
            &[&account, &(CONFIRM_RESEND_SECONDS as f64)],
        )
        .await?;
    if recent.is_some() {
        custody(tx, false).await?;
        return Err(MailError::Refused(
            "A link was sent a moment ago. Wait a minute before asking for another.",
        ));
    }
    custody(tx, false).await?;
    // A confirmation mail counts with the notices in the hourly cap (ADR-0085 decision 7).
    if super::notices::sent_this_hour(tx, account).await? >= super::notices::HOURLY_CAP {
        return Err(MailError::Refused(
            "Fathom has mailed you a lot this hour. Try again later.",
        ));
    }
    let mut token = [0u8; 32];
    getrandom::fill(&mut token).map_err(|_| MailError::Corrupt("random source"))?;
    let (ct, nonce) = sealer(tx, ring)
        .await?
        .seal(account, "pending", address.as_bytes())?;
    custody(tx, true).await?;
    tx.execute(
        "INSERT INTO mail_people (account_id, pending_ct, pending_nonce, pending_token_hash, \
                                  pending_expires_at, pending_sent_at) \
         VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5), now()) \
         ON CONFLICT (account_id) DO UPDATE SET pending_ct = $2, pending_nonce = $3, \
             pending_token_hash = $4, pending_expires_at = now() + make_interval(secs => $5), \
             pending_sent_at = now()",
        &[
            &account,
            &ct,
            &nonce.as_slice(),
            &token_hash(&token),
            &(CONFIRM_LIFETIME_SECONDS as f64),
        ],
    )
    .await?;
    custody(tx, false).await?;
    Ok(token)
}

/// What confirming an address changed: the address notices went to before, if any.
pub struct Confirmed {
    pub before: Address,
    pub now: String,
}

/// Confirm the address waiting under `token`. **Only for the account that asked**: a link
/// opened while signed in as anybody else is refused, so a forwarded link cannot move
/// another person's notices.
pub async fn confirm_address(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    token: &[u8],
) -> Result<Confirmed, MailError> {
    let refused = MailError::Refused(
        "This link does not work any more, or it was sent to another account. Add the address again.",
    );
    custody(tx, true).await?;
    let row = tx
        .query_opt(
            "SELECT pending_ct, pending_nonce FROM mail_people \
              WHERE account_id = $1 AND pending_token_hash = $2 AND pending_expires_at > now() \
              FOR UPDATE",
            &[&account, &token_hash(token)],
        )
        .await?;
    custody(tx, false).await?;
    let Some(row) = row else {
        return Err(refused);
    };
    let before = address_of(tx, ring, account).await?;
    let sealer = sealer(tx, ring).await?;
    let pending = sealer.open(
        account,
        "pending",
        &row.get::<_, Vec<u8>>(0),
        &row.get::<_, Vec<u8>>(1),
    )?;
    let (ct, nonce) = sealer.seal(account, "address", &pending)?;
    custody(tx, true).await?;
    tx.execute(
        "UPDATE mail_people SET address_ct = $2, address_nonce = $3, confirmed_at = now(), \
                pending_ct = NULL, pending_nonce = NULL, pending_token_hash = NULL, \
                pending_expires_at = NULL, pending_sent_at = NULL \
          WHERE account_id = $1",
        &[&account, &ct, &nonce.as_slice()],
    )
    .await?;
    custody(tx, false).await?;
    let now = String::from_utf8(pending).map_err(|_| MailError::Corrupt("mail address"))?;
    Ok(Confirmed { before, now })
}

/// Forget the added address (and any waiting one): notices go to the sign-in again, if it is
/// an address. Answers where they went before.
pub async fn forget_address(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
) -> Result<Address, MailError> {
    let before = address_of(tx, ring, account).await?;
    custody(tx, true).await?;
    tx.execute(
        "UPDATE mail_people SET address_ct = NULL, address_nonce = NULL, confirmed_at = NULL, \
                pending_ct = NULL, pending_nonce = NULL, pending_token_hash = NULL, \
                pending_expires_at = NULL, pending_sent_at = NULL \
          WHERE account_id = $1",
        &[&account],
    )
    .await?;
    custody(tx, false).await?;
    Ok(before)
}

/// Store `account`'s choices and digest hour. Kinds not given keep what they had.
pub async fn set_choices(
    tx: &Transaction<'_>,
    account: &str,
    choices: &[(NoticeKind, How)],
    digest_hour: Option<i16>,
) -> Result<(), MailError> {
    if digest_hour.is_some_and(|h| !(0..=23).contains(&h)) {
        return Err(MailError::Refused("The digest hour is 0 to 23."));
    }
    custody(tx, true).await?;
    for (kind, how) in choices {
        tx.execute(
            "INSERT INTO mail_choices (account_id, kind, how) VALUES ($1, $2, $3) \
             ON CONFLICT (account_id, kind) DO UPDATE SET how = $3",
            &[&account, &kind.as_str(), &how.as_str()],
        )
        .await?;
    }
    if let Some(hour) = digest_hour {
        tx.execute(
            "INSERT INTO mail_people (account_id, digest_hour) VALUES ($1, $2) \
             ON CONFLICT (account_id) DO UPDATE SET digest_hour = $2",
            &[&account, &hour],
        )
        .await?;
    }
    custody(tx, false).await?;
    Ok(())
}

/// The one-click unsubscribe's mark for `account` and `kind`: 16 bytes of a keyed hash, as hex.
pub async fn off_mark(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    kind: NoticeKind,
) -> Result<String, MailError> {
    let mac = sealer(tx, ring)
        .await?
        .mac(&["off", account, kind.as_str()]);
    Ok(crate::crypto::hex(&mac[..16]))
}

/// RFC 8058's one-click POST: turn `kind` off for `account` if `mark` is theirs. Answers
/// whether it was.
pub async fn turn_off_by_mark(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    kind: NoticeKind,
    mark: &str,
) -> Result<bool, MailError> {
    let want = off_mark(tx, ring, account, kind).await?;
    if !crate::crypto::ct_eq(want.as_bytes(), mark.as_bytes()) {
        return Ok(false);
    }
    set_choices(tx, account, &[(kind, How::Off)], None).await?;
    Ok(true)
}

/// Record that `account` signed in from `place` (a browser and a network). Answers true when
/// it is new **and** the account had signed in somewhere before, which is when a mail goes.
pub async fn new_place(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    place: &[&str],
) -> Result<bool, MailError> {
    let mut parts = vec!["place", account];
    parts.extend_from_slice(place);
    let hash = sealer(tx, ring).await?.mac(&parts);
    custody(tx, true).await?;
    let known: i64 = tx
        .query_one(
            "SELECT count(*) FROM mail_places WHERE account_id = $1",
            &[&account],
        )
        .await?
        .get(0);
    let added = tx
        .execute(
            "INSERT INTO mail_places (account_id, place) VALUES ($1, $2) \
             ON CONFLICT (account_id, place) DO NOTHING",
            &[&account, &hash.as_slice()],
        )
        .await?;
    custody(tx, false).await?;
    Ok(added == 1 && known > 0)
}

/// Whether an organisation's work and order mails carry titles (ADR-0085 decision 3).
pub async fn titles_shown(tx: &Transaction<'_>, organisation: &str) -> Result<bool, MailError> {
    custody(tx, true).await?;
    let row = tx
        .query_opt(
            "SELECT titles FROM mail_organisations WHERE organisation_id = $1",
            &[&organisation],
        )
        .await?;
    custody(tx, false).await?;
    Ok(row.is_none_or(|r| r.get(0)))
}

/// A Steward's switch. **The caller has checked the Steward.**
pub async fn set_titles_shown(
    tx: &Transaction<'_>,
    organisation: &str,
    by: &str,
    shown: bool,
) -> Result<(), MailError> {
    custody(tx, true).await?;
    tx.execute(
        "INSERT INTO mail_organisations (organisation_id, titles, changed_by, changed_at) \
         VALUES ($1, $2, $3, now()) \
         ON CONFLICT (organisation_id) DO UPDATE SET titles = $2, changed_by = $3, \
             changed_at = now()",
        &[&organisation, &shown, &by],
    )
    .await?;
    custody(tx, false).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_and_choice_reads_back() {
        for k in NoticeKind::ALL {
            assert_eq!(NoticeKind::parse(k.as_str()), Some(k));
        }
        for h in [How::Now, How::Digest, How::Off] {
            assert_eq!(How::parse(h.as_str()), Some(h));
        }
        assert_eq!(NoticeKind::parse("security"), None);
    }

    #[test]
    fn the_defaults_are_the_decided_ones() {
        // ADR-0085 decision 4.
        use NoticeKind::*;
        for k in [WorkAssigned, WorkDifferently, OrderPlaced, OrderDone] {
            assert_eq!(k.default_how(), How::Now, "{k:?}");
        }
        for k in [WorkStarted, WorkDone, WorkDue, WarrantyEnding] {
            assert_eq!(k.default_how(), How::Digest, "{k:?}");
        }
    }
}
