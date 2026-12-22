//! The sealed outbox (`migrations/0079_mail_outbox.sql`, ADR-0085 decision 7).
//!
//! [`enqueue`] runs inside the caller's transaction, so a mail exists exactly when the act that
//! caused it committed. [`claim_due`] and [`finish`] are the worker's: claiming moves a row's
//! next try fifteen minutes on before anything is sent, so two servers sharing a database do not
//! both send it, and a server that dies mid-send tries again later rather than never.

use std::collections::BTreeMap;
use std::sync::Arc;

use deadpool_postgres::{Pool, Transaction};

use super::sealed::{self, custody, Sealer};
use crate::crypto;
use crate::grants;
use crate::ids;
use crate::keys::KeyRing;

const KDF_MAIL_OUTBOX: &[u8] = b"fathom/mail/outbox/v1";
const AAD_MAIL_OUTBOX: &[u8] = b"fathom/mail/outbox/aad/v1";

/// The waits after the first five failed tries; the sixth failure is final.
pub const RETRY_SECONDS: [i64; 5] = [60, 5 * 60, 30 * 60, 2 * 3600, 12 * 3600];
/// The most tries one mail gets.
pub const MAX_ATTEMPTS: i32 = 6;
/// How long a claimed mail is held before another worker may try it: longer than a whole
/// batch at the relay's longest wait, so two servers never send one mail twice.
pub const LEASE_SECONDS: i64 = 30 * 60;
/// How long a finished row is kept for Admin › Mail.
pub const KEEP_DAYS: i64 = 90;

/// Which mail it is. Decides nothing but the words in Admin › Mail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Reset,
    Invitation,
    /// A work or order notice, at once.
    Notice,
    /// A security notice: always at once, never turned off (ADR-0085 decision 4).
    Security,
    /// A person's daily digest.
    Digest,
    /// The link that confirms an address a person added.
    Confirm,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Self::Reset,
        Self::Invitation,
        Self::Notice,
        Self::Security,
        Self::Digest,
        Self::Confirm,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reset => "reset",
            Self::Invitation => "invitation",
            Self::Notice => "notice",
            Self::Security => "security",
            Self::Digest => "digest",
            Self::Confirm => "confirm",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// A mail to write. Everything but `organisation`, `kind` and `expires_at_unix` is sealed.
pub struct Draft {
    pub organisation: Option<String>,
    pub kind: Kind,
    pub to: String,
    /// A few words for Admin › Mail: "Invitation for Sam Lee".
    pub what: String,
    pub subject: String,
    pub text: String,
    pub html: String,
    /// After this the mail is not worth sending (the link in it has stopped working).
    pub expires_at_unix: i64,
    /// The account a notice is for: counted by the hourly cap.
    pub account: Option<String>,
    /// Mails about one thing share this, so mail apps thread them (`References`).
    pub thread: Option<String>,
    /// The one-click URL that turns this notice off (`List-Unsubscribe`, RFC 8058).
    pub unsubscribe: Option<String>,
}

impl core::fmt::Debug for Draft {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Draft")
            .field("organisation", &self.organisation)
            .field("kind", &self.kind)
            .field("body", &"<not printed>")
            .finish()
    }
}

/// A mail the worker holds.
pub struct Due {
    pub id: String,
    pub attempts: i32,
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
    pub thread: Option<String>,
    pub unsubscribe: Option<String>,
}

/// One row as Steward › Mail shows it.
#[derive(Debug, Clone)]
pub struct Listed {
    pub id: String,
    pub kind: Kind,
    pub state: &'static str,
    /// None when it went to an address the person added for their notices, which is theirs and
    /// not a Steward's to read.
    pub to: Option<String>,
    /// The person's name, when `to` is None, so a Steward still knows who the mail was for.
    pub to_name: Option<String>,
    pub what: String,
    pub attempts: i32,
    pub created_at_unix: i64,
    pub next_attempt_at_unix: Option<i64>,
    pub finished_at_unix: Option<i64>,
    pub last_reply: Option<String>,
}

#[derive(Debug)]
pub enum MailError {
    Db(tokio_postgres::Error),
    Pool(deadpool_postgres::PoolError),
    Key(grants::AuthorityError),
    Crypto(crypto::CryptoError),
    /// A row did not open or parse.
    Corrupt(&'static str),
    /// A person's request that cannot be done, said in words they can act on.
    Refused(&'static str),
}

impl core::fmt::Display for MailError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Db(e) => write!(f, "database: {e}"),
            Self::Pool(e) => write!(f, "pool: {e}"),
            Self::Key(e) => write!(f, "key: {e}"),
            Self::Crypto(_) => write!(f, "crypto"),
            Self::Corrupt(what) => write!(f, "corrupt: {what}"),
            Self::Refused(why) => write!(f, "{why}"),
        }
    }
}
impl std::error::Error for MailError {}
impl From<tokio_postgres::Error> for MailError {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Db(e)
    }
}
impl From<deadpool_postgres::PoolError> for MailError {
    fn from(e: deadpool_postgres::PoolError) -> Self {
        Self::Pool(e)
    }
}
impl From<grants::AuthorityError> for MailError {
    fn from(e: grants::AuthorityError) -> Self {
        Self::Key(e)
    }
}
impl From<crypto::CryptoError> for MailError {
    fn from(e: crypto::CryptoError) -> Self {
        Self::Crypto(e)
    }
}

async fn sealer(tx: &Transaction<'_>, ring: &KeyRing) -> Result<Sealer, MailError> {
    Sealer::open_with(tx, ring, KDF_MAIL_OUTBOX, AAD_MAIL_OUTBOX).await
}

/// Write a mail, in the caller's transaction. Answers its id.
pub async fn enqueue(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    draft: &Draft,
) -> Result<String, MailError> {
    let id = format!("mail_{}", ids::new_ulid());
    let sealer = sealer(tx, ring).await?;
    let summary = sealed::pack(&[&draft.to, &draft.what]);
    let body = sealed::pack(&[
        &draft.to,
        &draft.subject,
        &draft.text,
        &draft.html,
        draft.thread.as_deref().unwrap_or(""),
        draft.unsubscribe.as_deref().unwrap_or(""),
    ]);
    let (summary_ct, summary_nonce) = sealer.seal(&id, "summary", &summary)?;
    let (body_ct, body_nonce) = sealer.seal(&id, "body", &body)?;
    custody(tx, true).await?;
    tx.execute(
        "INSERT INTO mail_outbox (id, organisation_id, kind, state, summary_ct, summary_nonce, \
                                  body_ct, body_nonce, expires_at, account_id) \
         VALUES ($1, $2, $3, 'queued', $4, $5, $6, $7, to_timestamp($8), $9)",
        &[
            &id,
            &draft.organisation,
            &draft.kind.as_str(),
            &summary_ct,
            &summary_nonce.as_slice(),
            &body_ct,
            &body_nonce.as_slice(),
            &(draft.expires_at_unix as f64),
            &draft.account,
        ],
    )
    .await?;
    custody(tx, false).await?;
    Ok(id)
}

/// Fail every queued mail whose link has stopped working, then claim up to `limit` that are due.
pub async fn claim_due(
    pool: &Pool,
    ring: &Arc<KeyRing>,
    limit: i64,
) -> Result<Vec<Due>, MailError> {
    let mut client = pool.get().await?;
    let tx = client.transaction().await?;
    custody(&tx, true).await?;
    tx.execute(
        "UPDATE mail_outbox SET state = 'failed', body_ct = NULL, body_nonce = NULL, \
                finished_at = now(), \
                last_reply = 'It expired before it could be sent.' \
          WHERE state = 'queued' AND expires_at <= now()",
        &[],
    )
    .await?;
    let rows = tx
        .query(
            "SELECT id, attempts, body_ct, body_nonce FROM mail_outbox \
              WHERE state = 'queued' AND next_attempt_at <= now() \
              ORDER BY next_attempt_at LIMIT $1 FOR UPDATE SKIP LOCKED",
            &[&limit],
        )
        .await?;
    let mut due = Vec::with_capacity(rows.len());
    if !rows.is_empty() {
        let sealer = sealer(&tx, ring).await?;
        for row in rows {
            let id: String = row.get(0);
            tx.execute(
                "UPDATE mail_outbox SET next_attempt_at = now() + make_interval(secs => $2) \
                  WHERE id = $1",
                &[&id, &(LEASE_SECONDS as f64)],
            )
            .await?;
            let ct: Vec<u8> = row.get(2);
            let nonce: Vec<u8> = row.get(3);
            // Four fields before 0136, six after: a mail queued by the older server still goes.
            match sealer
                .open(&id, "body", &ct, &nonce)
                .and_then(|b| sealed::unpack(&b, 4, 6))
            {
                Ok(f) => {
                    let mut f = f.into_iter();
                    let mut next = || f.next().unwrap_or_default();
                    let (to, subject, text, html) = (next(), next(), next(), next());
                    let (thread, unsubscribe) = (next(), next());
                    due.push(Due {
                        id,
                        attempts: row.get(1),
                        to,
                        subject,
                        text,
                        html,
                        thread: Some(thread).filter(|t| !t.is_empty()),
                        unsubscribe: Some(unsubscribe).filter(|u| !u.is_empty()),
                    });
                }
                Err(_) => {
                    // A body that does not open (a rekeyed chain master, or a row written by
                    // hand) is failed rather than retried for ever.
                    tx.execute(
                        "UPDATE mail_outbox SET state = 'failed', body_ct = NULL, \
                                body_nonce = NULL, finished_at = now(), \
                                last_reply = 'Fathom could not open this mail to send it.' \
                          WHERE id = $1",
                        &[&id],
                    )
                    .await?;
                }
            }
        }
    }
    custody(&tx, false).await?;
    tx.commit().await?;
    Ok(due)
}

/// How one try ended.
pub enum Outcome {
    Sent(String),
    Refused {
        reply: String,
        permanent: bool,
    },
    /// Nothing was sent because of this server, not the mail: it waits a minute and the try is
    /// not counted. It stops waiting when it expires.
    NotTried(String),
}

/// Record one try. A refusal that is worth another try waits [`RETRY_SECONDS`]; the sixth, or
/// a permanent one, is final. Either way a finished mail loses its body.
pub async fn finish(
    pool: &Pool,
    id: &str,
    attempts_before: i32,
    outcome: Outcome,
) -> Result<(), MailError> {
    let mut client = pool.get().await?;
    let tx = client.transaction().await?;
    custody(&tx, true).await?;
    let attempts = attempts_before + 1;
    match outcome {
        Outcome::Sent(reply) => {
            tx.execute(
                "UPDATE mail_outbox SET state = 'sent', body_ct = NULL, body_nonce = NULL, \
                        attempts = $2, finished_at = now(), last_reply = $3 \
                  WHERE id = $1 AND state = 'queued'",
                &[&id, &attempts, &truncate(&reply)],
            )
            .await?;
        }
        Outcome::Refused { reply, permanent } if permanent || attempts >= MAX_ATTEMPTS => {
            tx.execute(
                "UPDATE mail_outbox SET state = 'failed', body_ct = NULL, body_nonce = NULL, \
                        attempts = $2, finished_at = now(), last_reply = $3 \
                  WHERE id = $1 AND state = 'queued'",
                &[&id, &attempts, &truncate(&reply)],
            )
            .await?;
        }
        Outcome::NotTried(reply) => {
            tx.execute(
                "UPDATE mail_outbox SET last_reply = $2, \
                        next_attempt_at = now() + make_interval(secs => $3) \
                  WHERE id = $1 AND state = 'queued'",
                &[&id, &truncate(&reply), &(RETRY_SECONDS[0] as f64)],
            )
            .await?;
        }
        Outcome::Refused { reply, .. } => {
            let wait = RETRY_SECONDS[(attempts - 1).clamp(0, 4) as usize];
            tx.execute(
                "UPDATE mail_outbox SET attempts = $2, last_reply = $3, \
                        next_attempt_at = now() + make_interval(secs => $4) \
                  WHERE id = $1 AND state = 'queued'",
                &[&id, &attempts, &truncate(&reply), &(wait as f64)],
            )
            .await?;
        }
    }
    custody(&tx, false).await?;
    tx.commit().await?;
    Ok(())
}

/// How many mails wait to be sent, and how many failed in the last week, across every
/// organisation: Admin › Health's Mail tile (ADR-0108). Counts only; nothing is opened.
pub async fn counts(pool: &Pool) -> Result<(i64, i64), MailError> {
    let mut client = pool.get().await?;
    let tx = client.transaction().await?;
    custody(&tx, true).await?;
    let row = tx
        .query_one(
            "SELECT count(*) FILTER (WHERE state = 'queued'), \
                    count(*) FILTER (WHERE state = 'failed' AND finished_at > now() - interval '7 days') \
               FROM mail_outbox",
            &[],
        )
        .await?;
    custody(&tx, false).await?;
    tx.commit().await?;
    Ok((row.get(0), row.get(1)))
}

/// Forget finished mail older than [`KEEP_DAYS`].
pub async fn prune(pool: &Pool) -> Result<u64, MailError> {
    let mut client = pool.get().await?;
    let tx = client.transaction().await?;
    custody(&tx, true).await?;
    let n = tx
        .execute(
            "DELETE FROM mail_outbox WHERE state <> 'queued' \
               AND finished_at < now() - make_interval(days => $1)",
            &[&(KEEP_DAYS as i32)],
        )
        .await?;
    custody(&tx, false).await?;
    tx.commit().await?;
    Ok(n)
}

/// The newest `limit` mails of one organisation, in the caller's transaction. **The caller has
/// already checked the reader is a Steward of that organisation.**
pub async fn list_for_organisation(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    limit: i64,
) -> Result<Vec<Listed>, MailError> {
    custody(tx, true).await?;
    let rows = tx
        .query(
            "SELECT id, kind, state, summary_ct, summary_nonce, attempts, \
                    EXTRACT(EPOCH FROM created_at)::bigint, \
                    CASE WHEN state = 'queued' THEN EXTRACT(EPOCH FROM next_attempt_at)::bigint END, \
                    EXTRACT(EPOCH FROM finished_at)::bigint, last_reply, account_id \
               FROM mail_outbox WHERE organisation_id = $1 \
              ORDER BY created_at DESC, id DESC LIMIT $2",
            &[&organisation, &limit],
        )
        .await?;
    let sealer = if rows.is_empty() {
        None
    } else {
        Some(sealer(tx, ring).await?)
    };
    let mut out = Vec::with_capacity(rows.len());
    let mut people: BTreeMap<String, super::people::Who> = BTreeMap::new();
    for row in rows {
        let id: String = row.get(0);
        let kind: String = row.get(1);
        let state: String = row.get(2);
        let ct: Vec<u8> = row.get(3);
        let nonce: Vec<u8> = row.get(4);
        let opened = sealer
            .as_ref()
            .ok_or(MailError::Corrupt("mail key"))
            .and_then(|k| k.open(&id, "summary", &ct, &nonce))
            .and_then(|b| sealed::unpack(&b, 2, 2));
        let unreadable = opened.is_err();
        let (to, what) = match opened {
            Ok(mut f) => {
                let what = f.pop().unwrap_or_default();
                (f.pop().unwrap_or_default(), what)
            }
            Err(_) => (String::new(), "A mail Fathom could not open".to_string()),
        };
        // A mail to a person's account is shown with its address only when that is the address
        // they sign in with, as it is now. A mail with no account went where a Steward typed.
        let last_reply: Option<String> = row.get(9);
        let account: Option<String> = row.get(10);
        let (to, to_name, last_reply) = match &account {
            Some(account) if !to.is_empty() => {
                if !people.contains_key(account) {
                    let who = super::people::who(tx, account).await?;
                    people.insert(account.clone(), who);
                }
                let who = &people[account];
                if who
                    .sign_in
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&to))
                {
                    (Some(to), None, last_reply)
                } else {
                    let reply = last_reply.map(|r| without_words(&r));
                    (None, who.name.clone(), reply)
                }
            }
            // Nothing says whose address the reply may repeat.
            _ if unreadable => (Some(to), None, last_reply.map(|_| UNREADABLE.to_string())),
            _ => (Some(to), None, last_reply),
        };
        out.push(Listed {
            id,
            kind: Kind::parse(&kind).unwrap_or(Kind::Notice),
            state: match state.as_str() {
                "queued" => "queued",
                "sent" => "sent",
                _ => "failed",
            },
            to,
            to_name,
            what,
            attempts: row.get(5),
            created_at_unix: row.get(6),
            next_attempt_at_unix: row.get(7),
            finished_at_unix: row.get(8),
            last_reply,
        });
    }
    custody(tx, false).await?;
    Ok(out)
}

/// What went wrong or right without a word that could name the address: a relay's reply cut to
/// its codes ("550 5.1.1"), and a sentence of Fathom's own (`smtp.rs`; it starts with a letter)
/// cut before the colon, where it starts to quote.
fn without_words(reply: &str) -> String {
    if !reply.starts_with(|c: char| c.is_ascii_digit()) {
        return reply.split(':').next().unwrap_or_default().to_string();
    }
    let mut words = reply.split([' ', '-']);
    let Some(code) = words.next().filter(|w| w.len() == 3 && all_digits(w)) else {
        return UNREADABLE.to_string();
    };
    match words.next().filter(|w| is_enhanced_code(w)) {
        Some(enhanced) => format!("{code} {enhanced}"),
        None => code.to_string(),
    }
}

/// Shown in place of a mail server's reply that cannot be shown safely.
const UNREADABLE: &str = "Reply unreadable";

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `5.1.1`: a class of 2, 4 or 5, then two numbers of one to three digits (RFC 3463 §2).
fn is_enhanced_code(word: &str) -> bool {
    let parts: Vec<&str> = word.split('.').collect();
    parts.len() == 3
        && matches!(parts[0], "2" | "4" | "5")
        && parts[1..].iter().all(|p| p.len() <= 3 && all_digits(p))
}

fn truncate(s: &str) -> String {
    s.chars().take(400).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_without_its_words_keeps_the_codes_and_our_own_sentences() {
        for (reply, kept) in [
            ("550 5.1.1 <sam@home.example>: no such user", "550 5.1.1"),
            ("550 sam@home.example unknown", "550"),
            ("250-2.0.0 Ok: queued", "250 2.0.0"),
            ("550 5551234567 no such user", "550"),
            ("550 5.1.5551234567 no such user", "550"),
            ("550 10.20.0.9 refused", "550"),
            ("5551234567 no such user", "Reply unreadable"),
            (
                "The mail server did not answer in time.",
                "The mail server did not answer in time.",
            ),
            (
                "Fathom could not send this mail: sam@home.example",
                "Fathom could not send this mail",
            ),
        ] {
            assert_eq!(without_words(reply), kept);
        }
    }

    #[test]
    fn the_retry_schedule_is_the_decided_one() {
        // ADR-0085 decision 7: 1, 5, 30 minutes, then 2 and 12 hours; then failed.
        assert_eq!(RETRY_SECONDS, [60, 300, 1800, 7200, 43200]);
        assert_eq!(MAX_ATTEMPTS as usize, RETRY_SECONDS.len() + 1);
    }
}
