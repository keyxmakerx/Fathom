//! The notices (ADR-0085 decision 4, ADR-0106): work and order notices each person chooses, the
//! daily digest, and the security mails nobody can turn off.
//!
//! **What a notice says is the least** (decision 3): what happened, the W- number, the title
//! unless the organisation's Steward turned titles off, who when Fathom knows, and a link that
//! opens Fathom. Never a design's contents, an address, a note or a comment's text.
//!
//! A notice is written in the transaction of the act that causes it, inside a savepoint
//! ([`guarded`]), so a mail that cannot be written never undoes the act.

use std::collections::{BTreeMap, BTreeSet};

use deadpool_postgres::{Pool, Transaction};
use fathom_canon::Json;

use super::message::html_escape;
use super::outbox::{self, Draft, Kind, MailError};
use super::people::{self, Address, How, NoticeKind};
use super::sealed::{custody, pack, unpack, Sealer};
use crate::crypto::now_unix;
use crate::keys::KeyRing;

const KDF_WAITING: &[u8] = b"fathom/mail/waiting/v1";
const AAD_WAITING: &[u8] = b"fathom/mail/waiting/aad/v1";

/// A person who gets more than this many notices at once in an hour gets the rest of the
/// hour's in their digest (decision 7).
pub const HOURLY_CAP: i64 = 30;
/// How long a notice may wait for a digest before it is dropped (the person has no address).
pub const WAITING_KEEP_DAYS: i64 = 7;
/// How long a queued notice is worth sending.
const NOTICE_LIFETIME_SECONDS: i64 = 3 * 24 * 3600;

/// One work, order or warranty notice for one person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub account: String,
    pub organisation: String,
    pub kind: NoticeKind,
    /// The W- number.
    pub number: i64,
    /// The work's title, or the order's type; empty for none.
    pub title: String,
    /// Who did it, by name, when Fathom knows.
    pub by: Option<String>,
}

impl Notice {
    /// "A warranty is ending" (ADR-0110). It carries two counts and nothing else: `number` is
    /// the items ending within 30 days, `title` those of them ending within 7.
    pub fn warranty(account: &str, organisation: &str, within_30: usize, within_7: usize) -> Self {
        Self {
            account: account.to_string(),
            organisation: organisation.to_string(),
            kind: NoticeKind::WarrantyEnding,
            number: within_30 as i64,
            title: within_7.to_string(),
            by: None,
        }
    }
}

/// How many items end soon, and how many of them within a week.
fn warranty_sentence(month: i64, week: i64) -> String {
    let items = match month {
        1 => "1 item has".to_string(),
        n => format!("{n} items have"),
    };
    match week {
        0 => format!("{items} a warranty ending in the next 30 days."),
        1 if month == 1 => "1 item has a warranty ending in the next 7 days.".to_string(),
        w => format!("{items} a warranty ending in the next 30 days, {w} of them in the next 7."),
    }
}

/// The one sentence a notice is.
/// The title and the name pass [`super::screened`] here, so no notice, at once or in a digest,
/// carries text that hides characters or holds a secret.
pub fn sentence(n: &Notice) -> String {
    let what = match super::screened(&n.title) {
        None => crate::estate::number_word(n.number),
        Some(title) => format!(
            "{} \u{201c}{}\u{201d}",
            crate::estate::number_word(n.number),
            title
        ),
    };
    let by =
        n.by.as_deref()
            .and_then(super::screened)
            .map(|b| format!(" by {b}"))
            .unwrap_or_default();
    match n.kind {
        NoticeKind::WorkAssigned => format!("{what} was assigned to you{by}."),
        NoticeKind::WorkDifferently => format!("A step of {what} did not go to plan{by}."),
        NoticeKind::WorkStarted => format!("{what} was started{by}."),
        NoticeKind::WorkDone => format!("{what} is done{by}."),
        NoticeKind::WorkDue => format!("{what} is due tomorrow."),
        NoticeKind::OrderPlaced => format!("Your order {what} was placed. This is your receipt."),
        NoticeKind::OrderDone => format!("Your order {what} is finished{by}."),
        NoticeKind::WarrantyEnding => warranty_sentence(n.number, n.title.parse().unwrap_or(0)),
    }
}

/// Run `body` inside a savepoint of `tx`: an error rolls back what it wrote, is logged, and
/// goes no further, so a notice never undoes the act that caused it.
pub async fn guarded<F>(tx: &Transaction<'_>, what: &'static str, body: F)
where
    F: std::future::Future<Output = Result<(), MailError>>,
{
    if tx.batch_execute("SAVEPOINT fathom_mail").await.is_err() {
        tracing::warn!(what, "a mail could not be written: no savepoint");
        return;
    }
    match body.await {
        Ok(()) => {
            let _ = tx.batch_execute("RELEASE SAVEPOINT fathom_mail").await;
        }
        Err(e) => {
            let _ = tx.batch_execute("ROLLBACK TO SAVEPOINT fathom_mail").await;
            tracing::warn!(what, error = %e, "a mail could not be written; the act stands");
        }
    }
}

/// The address people open Fathom at, if this server knows it.
fn public_url() -> Option<String> {
    super::installed().and_then(|m| m.public_url.clone())
}

fn mask(address: &str) -> String {
    match address.split_once('@') {
        Some((local, domain)) => {
            let first: String = local.chars().take(1).collect();
            format!("{first}\u{2026}@{domain}")
        }
        None => "\u{2026}".to_string(),
    }
}

/// Send `n` as its person chose: at once, into their digest, or not at all.
pub async fn send(tx: &Transaction<'_>, ring: &KeyRing, n: &Notice) -> Result<(), MailError> {
    let Some(base) = public_url() else {
        return Ok(());
    };
    let mut how = people::how(tx, &n.account, n.kind).await?;
    if how == How::Off {
        return Ok(());
    }
    let address = match people::address_of(tx, ring, &n.account).await? {
        Address::None => return Ok(()),
        a => a.get().unwrap_or_default().to_string(),
    };
    if how == How::Now && sent_this_hour(tx, &n.account).await? >= HOURLY_CAP {
        how = How::Digest;
    }
    if how == How::Digest {
        // Kept as its parts, so the titles switch is applied when the digest is written.
        return wait_for_digest(tx, ring, n).await;
    }
    let mut n = n.clone();
    plain_if_titles_off(tx, &mut n).await?;
    let line = sentence(&n);
    // Orders sit on the Work page beside the work list.
    let open = format!("{base}/#work");
    let choices = format!("{base}/#account-mail");
    let off = format!(
        "{base}/mail/off/{}/{}/{}",
        n.account,
        n.kind.as_str(),
        people::off_mark(tx, ring, &n.account, n.kind).await?
    );
    let text = format!(
        "{line}\n\nOpen Fathom to see it: {open}\n\nYou get this mail because of your choices \
         in Fathom. Change them under Your account, Mail: {choices}\n"
    );
    let html = format!(
        "<p>{l}</p><p><a href=\"{o}\">Open Fathom to see it</a></p>\
         <p style=\"color:#666\">You get this mail because of your choices in Fathom. \
         <a href=\"{c}\">Change them</a>.</p>",
        l = html_escape(&line),
        o = html_escape(&open),
        c = html_escape(&choices),
    );
    // A warranty notice is about no one thing: no number to name, nothing to thread on, and
    // no organisation in a header.
    let (what, thread) = match n.kind {
        NoticeKind::WarrantyEnding => (kind_words(n.kind).to_string(), None),
        _ => (
            format!(
                "{}: {}",
                kind_words(n.kind),
                crate::estate::number_word(n.number)
            ),
            Some(format!("w-{}.{}", n.number, n.organisation.to_lowercase())),
        ),
    };
    let draft = Draft {
        organisation: Some(n.organisation.clone()),
        kind: Kind::Notice,
        to: address,
        what,
        subject: line.clone(),
        text,
        html,
        expires_at_unix: now_unix() + NOTICE_LIFETIME_SECONDS,
        account: Some(n.account.clone()),
        thread,
        unsubscribe: Some(off),
    };
    outbox::enqueue(tx, ring, &draft).await?;
    Ok(())
}

/// A few words for Steward › Mail.
pub fn kind_words(kind: NoticeKind) -> &'static str {
    match kind {
        NoticeKind::WorkAssigned => "Assigned",
        NoticeKind::WorkDifferently => "Went differently",
        NoticeKind::WorkStarted => "Started",
        NoticeKind::WorkDone => "Done",
        NoticeKind::WorkDue => "Due tomorrow",
        NoticeKind::OrderPlaced => "Order receipt",
        NoticeKind::OrderDone => "Order finished",
        NoticeKind::WarrantyEnding => "Warranty ending",
    }
}

/// Notices and address confirmations written for `account` in the last hour.
pub async fn sent_this_hour(tx: &Transaction<'_>, account: &str) -> Result<i64, MailError> {
    custody(tx, true).await?;
    let n: i64 = tx
        .query_one(
            "SELECT count(*) FROM mail_outbox WHERE account_id = $1 \
               AND kind IN ('notice', 'confirm') \
               AND created_at > now() - interval '1 hour'",
            &[&account],
        )
        .await?
        .get(0);
    custody(tx, false).await?;
    Ok(n)
}

async fn waiting_sealer(tx: &Transaction<'_>, ring: &KeyRing) -> Result<Sealer, MailError> {
    Sealer::open_with(tx, ring, KDF_WAITING, AAD_WAITING).await
}

/// ADR-0106 decision 6: with titles off, a notice says the number and what happened, and no
/// title or name.
async fn plain_if_titles_off(tx: &Transaction<'_>, n: &mut Notice) -> Result<(), MailError> {
    // A warranty notice's `title` is a count, not a title.
    if n.kind != NoticeKind::WarrantyEnding && !people::titles_shown(tx, &n.organisation).await? {
        n.title.clear();
        n.by = None;
    }
    Ok(())
}

async fn wait_for_digest(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    n: &Notice,
) -> Result<(), MailError> {
    let id = format!("mw_{}", crate::ids::new_ulid());
    let number = n.number.to_string();
    let parts = pack(&[&number, &n.title, n.by.as_deref().unwrap_or("")]);
    let (ct, nonce) = waiting_sealer(tx, ring).await?.seal(&id, "line", &parts)?;
    custody(tx, true).await?;
    tx.execute(
        "INSERT INTO mail_waiting (id, account_id, organisation_id, kind, line_ct, line_nonce) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        &[
            &id,
            &n.account,
            &n.organisation,
            &n.kind.as_str(),
            &ct,
            &nonce.as_slice(),
        ],
    )
    .await?;
    custody(tx, false).await?;
    Ok(())
}

/// A waiting notice, opened, as its sentence under the organisation's switch as it is now.
async fn waiting_line(
    tx: &Transaction<'_>,
    account: &str,
    organisation: Option<String>,
    kind: &str,
    plain: &[u8],
) -> Result<Option<String>, MailError> {
    let (Some(organisation), Some(kind)) = (organisation, NoticeKind::parse(kind)) else {
        return Ok(None);
    };
    let f = unpack(plain, 3, 3)?;
    let mut n = Notice {
        account: account.to_string(),
        organisation,
        kind,
        number: f[0]
            .parse()
            .map_err(|_| MailError::Corrupt("waiting notice"))?,
        title: f[1].clone(),
        by: (!f[2].is_empty()).then(|| f[2].clone()),
    };
    plain_if_titles_off(tx, &mut n).await?;
    Ok(Some(sentence(&n)))
}

// ---------------------------------------------------------------------------
// Security mails: always at once, never turned off
// ---------------------------------------------------------------------------

/// A security mail (ADR-0085 decision 4).
pub enum Security<'a> {
    /// A sign-in from a browser and network this account has not used before.
    NewPlace { browser: &'a str },
    /// Someone else stopped one of this person's AI keys.
    AiKeyStopped {
        organisation: &'a str,
        organisation_name: &'a str,
        by_operator: bool,
    },
    /// The address notices go to changed; this goes to the old one. `now` is the new one, or
    /// none when nothing is mailed any more.
    AddressChanged { old: &'a str, now: Option<&'a str> },
    /// How this account signs in changed.
    Credential(CredentialChange),
}

/// What changed about how an account signs in (NIST SP 800-63B-4 §4.1.2.1 and §4.6, read
/// 2026-12-21: tell the person when an authenticator is added or an account is recovered).
#[derive(Debug, Clone, Copy)]
pub enum CredentialChange {
    Password,
    PasswordByResetLink,
    /// `first`: the account had no authenticator app before.
    App {
        first: bool,
    },
    PasskeyAdded,
    PasskeyRemoved,
}

impl CredentialChange {
    /// The list line, the subject and the first sentence.
    fn words(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Password => (
                "Password changed",
                "Your Fathom password was changed",
                "The password of your Fathom account was changed.",
            ),
            Self::PasswordByResetLink => (
                "Password reset",
                "Your Fathom password was reset",
                "The password of your Fathom account was reset with a link sent by mail.",
            ),
            Self::App { first: true } => (
                "Authenticator app added",
                "An authenticator app was added to your Fathom account",
                "An authenticator app was added to your Fathom account.",
            ),
            Self::App { first: false } => (
                "Authenticator app changed",
                "Your Fathom authenticator app was changed",
                "The authenticator app of your Fathom account was changed. Codes from the old one \
                 no longer work.",
            ),
            Self::PasskeyAdded => (
                "Passkey added",
                "A passkey was added to your Fathom account",
                "A passkey was added to your Fathom account.",
            ),
            Self::PasskeyRemoved => (
                "Passkey removed",
                "A passkey was removed from your Fathom account",
                "A passkey was removed from your Fathom account.",
            ),
        }
    }
}

/// Mail `account` that `change` was made, in the transaction that makes it. A mail that cannot
/// be written is logged and the change stands ([`guarded`]).
pub async fn credential_changed(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    change: CredentialChange,
) {
    guarded(tx, "credential change", async {
        security(tx, ring, account, Security::Credential(change)).await
    })
    .await;
}

/// Write a security mail to `account`'s address (the old one, for a change of address). A
/// credential change goes to the added address **and** the sign-in address, so a person who took
/// over one mailbox cannot keep it from the other.
pub async fn security(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    s: Security<'_>,
) -> Result<(), MailError> {
    let to = match &s {
        Security::AddressChanged { old, .. } => vec![old.to_string()],
        _ => {
            let notices = people::address_of(tx, ring, account).await?;
            let mut to: Vec<String> = notices.get().map(str::to_string).into_iter().collect();
            if matches!((&s, &notices), (Security::Credential(_), Address::Added(_))) {
                if let Some(sign_in) = people::sign_in_address(tx, account).await? {
                    if !to.iter().any(|a| a.eq_ignore_ascii_case(&sign_in)) {
                        to.push(sign_in);
                    }
                }
            }
            to
        }
    };
    let account_page = public_url().map(|b| format!("{b}/#account"));
    let (what, subject, line, organisation) = match &s {
        Security::NewPlace { browser } => (
            "New sign-in".to_string(),
            "A new sign-in to your Fathom account".to_string(),
            format!(
                "Someone signed in to your Fathom account from a browser and network it has not \
                 used before ({}). If it was you, there is nothing to do. If it was not, \
                 change your password and end your other sessions under Your account.",
                super::screened(browser).unwrap_or_else(|| "an unknown browser".to_string())
            ),
            None,
        ),
        Security::AiKeyStopped {
            organisation,
            organisation_name,
            by_operator,
        } => (
            "AI key stopped".to_string(),
            "One of your Fathom AI keys was stopped".to_string(),
            format!(
                "One of your AI keys in {} was stopped by {}. Apps using it \
                 can no longer read Fathom. Open Fathom to see which key and why.",
                super::screened(organisation_name)
                    .unwrap_or_else(|| "one of your organisations".to_string()),
                if *by_operator {
                    "this server's operator"
                } else {
                    "a Steward"
                }
            ),
            Some(organisation.to_string()),
        ),
        Security::AddressChanged { now, .. } => (
            "Mail address changed".to_string(),
            "Your Fathom mail address was changed".to_string(),
            format!(
                "The address Fathom sends your notices and security mails to was changed. {} If \
                 you did not change it, sign in, change your password and set your address again \
                 under Your account.",
                match now {
                    Some(now) => format!("They now go to {}.", mask(now)),
                    None => "Nothing is mailed to you now.".to_string(),
                }
            ),
            None,
        ),
        Security::Credential(change) => {
            let (what, subject, line) = change.words();
            (
                what.to_string(),
                subject.to_string(),
                format!(
                    "{line} If it was you, there is nothing to do. If it was not, use Forgot \
                     password to set a new password, which ends every session, then check your \
                     authenticator app and passkeys under Your account. If you cannot sign in, \
                     tell the people who run your Fathom server."
                ),
                None,
            )
        }
    };
    let (text, html) = match &account_page {
        Some(link) => (
            format!("{line}\n\nYour account: {link}\n"),
            format!(
                "<p>{}</p><p><a href=\"{}\">Your account</a></p>",
                html_escape(&line),
                html_escape(link)
            ),
        ),
        None => (
            format!("{line}\n"),
            format!("<p>{}</p>", html_escape(&line)),
        ),
    };
    for to in to {
        outbox::enqueue(
            tx,
            ring,
            &Draft {
                organisation: organisation.clone(),
                kind: Kind::Security,
                to,
                what: what.clone(),
                subject: subject.clone(),
                text: text.clone(),
                html: html.clone(),
                expires_at_unix: now_unix() + NOTICE_LIFETIME_SECONDS,
                account: Some(account.to_string()),
                thread: None,
                unsubscribe: None,
            },
        )
        .await?;
    }
    Ok(())
}

/// After a sign-in: remember the place, and mail the person when it is a new one. The network
/// is the address's /24 (IPv4) or /48 (IPv6), so a home address that changes within its
/// provider's block does not count as new.
pub async fn signed_in(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    address_class: Option<&str>,
    browser: Option<&str>,
) {
    let network = address_class
        .and_then(crate::client_address::network_of)
        .unwrap_or_default();
    let browser = browser.unwrap_or("Unknown browser");
    guarded(tx, "new sign-in", async {
        if people::new_place(tx, ring, account, &[&network, browser]).await? {
            security(tx, ring, account, Security::NewPlace { browser }).await?;
        }
        Ok(())
    })
    .await;
}

/// The confirmation mail for an address a person added. Never says whose account it is.
pub async fn confirmation(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    to: &str,
    token: &[u8],
) -> Result<(), MailError> {
    let Some(base) = public_url() else {
        return Err(MailError::Refused(
            "This server does not know its own address, so it cannot mail a link.",
        ));
    };
    let link = format!("{base}/#mail-confirm={}", crate::crypto::hex(token));
    let text = format!(
        "Someone asked Fathom to send their notices to this address.\n\n\
         If it was you, open this link while signed in to Fathom, within 24 hours:\n\n{link}\n\n\
         If it was not you, ignore this mail. Nothing will be sent here.\n"
    );
    let html = format!(
        "<p>Someone asked Fathom to send their notices to this address.</p>\
         <p>If it was you, open this link while signed in to Fathom, within 24 hours:</p>\
         <p><a href=\"{l}\">Use this address for Fathom</a></p>\
         <p>If it was not you, ignore this mail. Nothing will be sent here.</p>",
        l = html_escape(&link)
    );
    outbox::enqueue(
        tx,
        ring,
        &Draft {
            organisation: None,
            kind: Kind::Confirm,
            to: to.to_string(),
            what: "Confirm a mail address".to_string(),
            subject: "Confirm your address for Fathom".to_string(),
            text,
            html,
            expires_at_unix: now_unix() + people::CONFIRM_LIFETIME_SECONDS,
            account: Some(account.to_string()),
            thread: None,
            unsubscribe: None,
        },
    )
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Work notices, from the estate index's rebuild
// ---------------------------------------------------------------------------

/// What the index held of one piece of work, before or after a rebuild.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkSeen {
    pub element: String,
    pub number: i64,
    pub title: String,
    pub open: bool,
    pub state: String,
    pub assigned: String,
    pub differently: i64,
}

impl WorkSeen {
    /// From an index row as `estate` seals it; `None` for a row that is not work or has no
    /// number.
    pub fn from_row(row: &Json) -> Option<Self> {
        let Json::Obj(m) = row else { return None };
        let s = |m: &BTreeMap<String, Json>, k: &str| match m.get(k) {
            Some(Json::Str(v)) => v.clone(),
            _ => String::new(),
        };
        let Some(Json::Int(number)) = m.get("number") else {
            return None;
        };
        let Some(Json::Obj(w)) = m.get("work") else {
            return None;
        };
        Some(Self {
            element: s(m, "element"),
            number: *number,
            title: s(m, "name"),
            open: matches!(w.get("open"), Some(Json::Bool(true))),
            state: s(w, "state"),
            assigned: s(w, "assigned"),
            differently: match w.get("stepsDifferently") {
                Some(Json::Int(n)) => *n,
                _ => 0,
            },
        })
    }

    /// From a row just built, with the number it was given.
    pub fn from_built(row: &crate::estate::Row, number: Option<i64>) -> Option<Self> {
        let w = row.work.as_ref()?;
        Some(Self {
            element: row.element.clone(),
            number: number?,
            title: row.name.clone(),
            open: w.open,
            state: w.state.clone(),
            assigned: w.assigned.clone(),
            differently: w.steps_differently,
        })
    }
}

/// What changed between two readings of a design's work, as (person, kind, number, title).
/// Only the person the work is assigned to hears of it.
pub fn work_changes(
    before: &[WorkSeen],
    after: &[WorkSeen],
) -> Vec<(String, NoticeKind, i64, String)> {
    let before: BTreeMap<&str, &WorkSeen> =
        before.iter().map(|w| (w.element.as_str(), w)).collect();
    let mut out = Vec::new();
    for a in after {
        if a.assigned.is_empty() {
            continue;
        }
        let mut say = |kind| out.push((a.assigned.clone(), kind, a.number, a.title.clone()));
        let Some(b) = before.get(a.element.as_str()) else {
            if a.open {
                say(NoticeKind::WorkAssigned);
            }
            continue;
        };
        if b.assigned != a.assigned {
            if a.open {
                say(NoticeKind::WorkAssigned);
            }
            continue;
        }
        if a.differently > b.differently {
            say(NoticeKind::WorkDifferently);
        }
        if a.state == "doing" && b.state != "doing" {
            say(NoticeKind::WorkStarted);
        }
        if b.open && !a.open {
            say(NoticeKind::WorkDone);
        }
    }
    out
}

/// Put `organisation` on the list the daily passes walk.
pub async fn note_organisation(tx: &Transaction<'_>, organisation: &str) -> Result<(), MailError> {
    custody(tx, true).await?;
    tx.execute(
        "INSERT INTO mail_organisations (organisation_id) VALUES ($1) \
         ON CONFLICT (organisation_id) DO NOTHING",
        &[&organisation],
    )
    .await?;
    custody(tx, false).await?;
    Ok(())
}

/// After the index rebuilt `design` from `from_version` to `to_version`: tell each assignee
/// what changed, unless they made a change in between themselves. In the rebuild's tenant
/// transaction.
#[allow(clippy::too_many_arguments)]
pub async fn after_rebuild(
    tx: &Transaction<'_>,
    auth: &crate::grants::Authority<'_>,
    scope: crate::repo::ScopeId,
    organisation: &str,
    design: &str,
    from_version: i64,
    to_version: i64,
    before: &[WorkSeen],
    after: &[WorkSeen],
) {
    guarded(tx, "work notices", async {
        note_organisation(tx, organisation).await?;
        let changes = work_changes(before, after);
        if changes.is_empty() {
            return Ok(());
        }
        let authors: BTreeSet<String> = tx
            .query(
                "SELECT created_by FROM design_change \
                  WHERE organisation_id = $1 AND design_id = $2 \
                    AND design_version > $3 AND design_version <= $4 \
                 UNION SELECT created_by FROM design_payload \
                  WHERE organisation_id = $1 AND design_id = $2 \
                    AND design_version > $3 AND design_version <= $4",
                &[&organisation, &design, &from_version, &to_version],
            )
            .await?
            .iter()
            .map(|r| r.get(0))
            .collect();
        let by = match authors.iter().next() {
            Some(one) if authors.len() == 1 => tx
                .query_opt("SELECT display_name FROM accounts WHERE id = $1", &[one])
                .await?
                .map(|r| r.get::<_, String>(0)),
            _ => None,
        };
        // Only someone who can read the design now is told: the same walk a request of theirs
        // would run (`grants::members_holding`), one pass for everyone in this rebuild.
        let candidates: Vec<String> = changes
            .iter()
            .map(|c| c.0.clone())
            .filter(|a| !authors.contains(a))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if candidates.is_empty() {
            return Ok(());
        }
        let readers: BTreeSet<String> = crate::grants::members_holding(
            tx,
            auth,
            scope,
            &candidates,
            crate::authority::Capability::Read,
        )
        .await
        .map_err(|_| MailError::Corrupt("who can read the design"))?
        .into_iter()
        .collect();
        let ring = auth.ring;
        for (account, kind, number, title) in changes {
            if !readers.contains(&account) {
                continue;
            }
            let n = Notice {
                account,
                organisation: organisation.to_string(),
                kind,
                number,
                title,
                by: by.clone(),
            };
            send(tx, ring, &n).await?;
        }
        Ok(())
    })
    .await;
}

// ---------------------------------------------------------------------------
// The digest, and "due tomorrow"
// ---------------------------------------------------------------------------

/// One pass: each organisation's "due tomorrow" and ending warranties once a UTC day, then the
/// digest of everyone whose hour it is. Run by the mail worker twice an hour.
pub async fn digest_pass(pool: &Pool, ring: &KeyRing) -> Result<usize, MailError> {
    due_tomorrow(pool, ring).await?;
    if let Err(e) = super::warranty::pass(pool, ring, now_unix().div_euclid(86_400)).await {
        tracing::warn!(error = %e, "the warranty pass could not finish");
    }
    let hour = ((now_unix().rem_euclid(86_400)) / 3600) as i16;
    let accounts: Vec<String> = {
        let mut client = pool.get().await?;
        let tx = client.transaction().await?;
        custody(&tx, true).await?;
        tx.execute(
            "DELETE FROM mail_waiting WHERE created_at < now() - make_interval(days => $1)",
            &[&(WAITING_KEEP_DAYS as i32)],
        )
        .await?;
        let rows = tx
            .query(
                "SELECT DISTINCT w.account_id FROM mail_waiting w \
                   LEFT JOIN mail_people p ON p.account_id = w.account_id \
                  WHERE coalesce(p.digest_hour, $1) = $2 \
                    AND (p.last_digest_at IS NULL OR p.last_digest_at < now() - interval '20 hours')",
                &[&people::DEFAULT_DIGEST_HOUR, &hour],
            )
            .await?;
        tx.commit().await?;
        rows.iter().map(|r| r.get(0)).collect()
    };
    let mut sent = 0;
    for account in accounts {
        match digest_one(pool, ring, &account).await {
            Ok(true) => sent += 1,
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "a digest could not be written"),
        }
    }
    Ok(sent)
}

/// The words of a digest, from its lines.
pub fn digest_words(lines: &[String], base: &str) -> (String, String, String) {
    let subject = match lines.len() {
        1 => "Your Fathom digest: 1 notice".to_string(),
        n => format!("Your Fathom digest: {n} notices"),
    };
    let work = format!("{base}/#work");
    let choices = format!("{base}/#account-mail");
    let mut text = String::from("What happened in Fathom since your last digest:\n\n");
    let mut html = String::from("<p>What happened in Fathom since your last digest:</p><ul>");
    for l in lines {
        text.push_str(&format!("- {l}\n"));
        html.push_str(&format!("<li>{}</li>", html_escape(l)));
    }
    text.push_str(&format!(
        "\nOpen Fathom: {work}\n\nChange what you get under Your account, Mail: {choices}\n"
    ));
    html.push_str(&format!(
        "</ul><p><a href=\"{}\">Open Fathom</a></p>\
         <p style=\"color:#666\"><a href=\"{}\">Change what you get</a>.</p>",
        html_escape(&work),
        html_escape(&choices)
    ));
    (subject, text, html)
}

async fn digest_one(pool: &Pool, ring: &KeyRing, account: &str) -> Result<bool, MailError> {
    let mut client = pool.get().await?;
    let tx = client.transaction().await?;
    custody(&tx, true).await?;
    tx.execute(
        "INSERT INTO mail_people (account_id) VALUES ($1) ON CONFLICT (account_id) DO NOTHING",
        &[&account],
    )
    .await?;
    let locked = tx
        .query_opt(
            "SELECT 1 FROM mail_people WHERE account_id = $1 \
               AND (last_digest_at IS NULL OR last_digest_at < now() - interval '20 hours') \
             FOR UPDATE SKIP LOCKED",
            &[&account],
        )
        .await?;
    if locked.is_none() {
        return Ok(false);
    }
    let rows = tx
        .query(
            "SELECT id, line_ct, line_nonce, organisation_id, kind FROM mail_waiting \
              WHERE account_id = $1 ORDER BY created_at, id LIMIT 200",
            &[&account],
        )
        .await?;
    custody(&tx, false).await?;
    // Asked as the digest is written, not when a line was queued: a disabled account gets no
    // line, and nobody gets one of an organisation they have left.
    let disabled = people::who(&tx, account).await?.disabled;
    let id = account
        .parse()
        .map_err(|_| MailError::Corrupt("account id"))?;
    let member_of: BTreeSet<String> = crate::repo::list_organisations_for_account_in(&tx, id)
        .await
        .map_err(|_| MailError::Corrupt("memberships"))?
        .into_iter()
        .map(|(o, _, _)| o.id.to_string())
        .collect();
    let sealer = waiting_sealer(&tx, ring).await?;
    let mut lines = Vec::with_capacity(rows.len());
    let mut ids = Vec::with_capacity(rows.len());
    for r in &rows {
        let id: String = r.get(0);
        // Deleted below with the rest, sent or not.
        ids.push(id.clone());
        let organisation: Option<String> = r.get(3);
        if disabled
            || organisation
                .as_ref()
                .is_some_and(|o| !member_of.contains(o))
        {
            continue;
        }
        if let Ok(plain) = sealer.open(
            &id,
            "line",
            &r.get::<_, Vec<u8>>(1),
            &r.get::<_, Vec<u8>>(2),
        ) {
            if let Some(line) =
                waiting_line(&tx, account, organisation, &r.get::<_, String>(4), &plain).await?
            {
                lines.push(line);
            }
        }
    }
    let address = people::address_of(&tx, ring, account).await?;
    let base = public_url();
    let mut sent = false;
    if let (Some(to), Some(base), false) = (address.get(), base, lines.is_empty()) {
        let (subject, text, html) = digest_words(&lines, &base);
        outbox::enqueue(
            &tx,
            ring,
            &Draft {
                organisation: None,
                kind: Kind::Digest,
                to: to.to_string(),
                what: format!("Digest of {}", lines.len()),
                subject,
                text,
                html,
                expires_at_unix: now_unix() + NOTICE_LIFETIME_SECONDS,
                account: Some(account.to_string()),
                thread: None,
                unsubscribe: None,
            },
        )
        .await?;
        sent = true;
    }
    custody(&tx, true).await?;
    tx.execute("DELETE FROM mail_waiting WHERE id = ANY($1)", &[&ids])
        .await?;
    tx.execute(
        "UPDATE mail_people SET last_digest_at = now() WHERE account_id = $1",
        &[&account],
    )
    .await?;
    custody(&tx, false).await?;
    tx.commit().await?;
    Ok(sent)
}

/// Once a UTC day per organisation: open work assigned to someone and due tomorrow, read from
/// the estate index as the system account (as the orders clock reads orders).
async fn due_tomorrow(pool: &Pool, ring: &KeyRing) -> Result<(), MailError> {
    let organisations: Vec<String> = {
        let mut client = pool.get().await?;
        let tx = client.transaction().await?;
        custody(&tx, true).await?;
        let rows = tx
            .query(
                "SELECT organisation_id FROM mail_organisations \
                  WHERE due_checked_on IS NULL OR due_checked_on < (now() AT TIME ZONE 'UTC')::date \
                  ORDER BY organisation_id LIMIT 50",
                &[],
            )
            .await?;
        tx.commit().await?;
        rows.iter().map(|r| r.get(0)).collect()
    };
    let tomorrow = iso_date(now_unix() + 86_400);
    for organisation in organisations {
        if let Err(e) = due_in(pool, ring, &organisation, &tomorrow).await {
            tracing::warn!(error = %e, "due-tomorrow notices could not be written");
        }
    }
    Ok(())
}

/// `YYYY-MM-DD` of a Unix time, UTC.
pub fn iso_date(unix: i64) -> String {
    let (y, m, d) = crate::mail::message::civil_from_days(unix.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

async fn due_in(
    pool: &Pool,
    ring: &KeyRing,
    organisation: &str,
    tomorrow: &str,
) -> Result<(), MailError> {
    let tenant: crate::repo::OrganisationId = organisation
        .parse()
        .map_err(|_| MailError::Corrupt("organisation id"))?;
    let mut due: Vec<(String, Notice)> = Vec::new();
    {
        let mut client = pool.get().await?;
        let tx = client.transaction().await?;
        let ctx = crate::repo::open_clock_context(&tx, tenant)
            .await
            .map_err(|_| MailError::Corrupt("organisation context"))?;
        let tenant_key = crate::keys::tenant_key(&tx, ring, &ctx)
            .await
            .map_err(|_| MailError::Corrupt("organisation key"))?;
        let keys = crate::estate::IndexKeys::derive(&tenant_key, organisation);
        let scopes: BTreeMap<String, String> = tx
            .query(
                "SELECT id, scope_id FROM designs WHERE organisation_id = $1",
                &[&organisation],
            )
            .await?
            .iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
        let designs: Vec<String> = scopes.keys().cloned().collect();
        let hits = crate::estate::work(&tx, &keys, organisation, &designs, false, 1000)
            .await
            .map_err(|_| MailError::Corrupt("estate index"))?;
        for hit in hits {
            let Some(w) = WorkSeen::from_row(&hit.row) else {
                continue;
            };
            let when = match &hit.row {
                Json::Obj(m) => match m.get("work") {
                    Some(Json::Obj(w)) => match w.get("when") {
                        Some(Json::Str(s)) => s.clone(),
                        _ => String::new(),
                    },
                    _ => String::new(),
                },
                _ => String::new(),
            };
            if !w.open || w.assigned.is_empty() || !when.starts_with(tomorrow) {
                continue;
            }
            let Some(scope) = scopes.get(&hit.design) else {
                continue;
            };
            due.push((
                scope.clone(),
                Notice {
                    account: w.assigned,
                    organisation: organisation.to_string(),
                    kind: NoticeKind::WorkDue,
                    number: w.number,
                    title: w.title,
                    by: None,
                },
            ));
        }
        custody(&tx, true).await?;
        tx.execute(
            "UPDATE mail_organisations SET due_checked_on = (now() AT TIME ZONE 'UTC')::date \
              WHERE organisation_id = $1",
            &[&organisation],
        )
        .await?;
        custody(&tx, false).await?;
        tx.commit().await?;
    }
    let watch = crate::grants::EpochWatch::new();
    for (scope, n) in due {
        if let Err(e) = due_one(pool, ring, &watch, tenant, &scope, &n).await {
            tracing::warn!(error = %e, "a due-tomorrow notice could not be written");
        }
    }
    Ok(())
}

/// One "due tomorrow" notice, in a transaction opened as its recipient, and only when they are
/// a member who is not disabled and can read the design: the walk a request of theirs would run.
async fn due_one(
    pool: &Pool,
    ring: &KeyRing,
    watch: &crate::grants::EpochWatch,
    tenant: crate::repo::OrganisationId,
    scope: &str,
    n: &Notice,
) -> Result<(), MailError> {
    let (Ok(actor), Ok(scope)) = (
        n.account.parse::<crate::repo::AccountId>(),
        scope.parse::<crate::repo::ScopeId>(),
    ) else {
        return Ok(());
    };
    let mut client = pool.get().await?;
    let tx = client.transaction().await?;
    let Ok(ctx) = crate::repo::open_tenant_context(&tx, tenant, actor).await else {
        return Ok(());
    };
    if crate::repo::account_disabled(&tx, &n.account).await? != Some(false) {
        return Ok(());
    }
    let tenant_key = crate::keys::tenant_key(&tx, ring, &ctx)
        .await
        .map_err(|_| MailError::Corrupt("organisation key"))?;
    let auth = crate::grants::Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch,
    };
    let may_read =
        crate::grants::holds(&tx, &auth, Some(scope), crate::authority::Capability::Read)
            .await
            .map_err(|_| MailError::Corrupt("who can read the design"))?;
    if may_read {
        guarded(&tx, "due tomorrow", send(&tx, ring, n)).await;
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(element: &str, assigned: &str, state: &str, open: bool, differently: i64) -> WorkSeen {
        WorkSeen {
            element: element.into(),
            number: 42,
            title: "Replace core switch".into(),
            open,
            state: state.into(),
            assigned: assigned.into(),
            differently,
        }
    }

    #[test]
    fn a_new_assignee_hears_of_it_and_nobody_else_does() {
        let before = [seen("p1", "", "planned", true, 0)];
        let after = [seen("p1", "sam", "planned", true, 0)];
        assert_eq!(
            work_changes(&before, &after),
            [(
                "sam".into(),
                NoticeKind::WorkAssigned,
                42,
                "Replace core switch".into()
            )]
        );
        // Taken off someone: nobody is told.
        assert!(work_changes(&after, &before).is_empty());
        // Finished work handed over: not mailed.
        let done = [seen("p1", "lee", "recorded", false, 0)];
        assert!(work_changes(&after, &done).is_empty());
    }

    #[test]
    fn started_went_differently_and_done_reach_the_assignee() {
        let planned = [seen("p1", "sam", "planned", true, 0)];
        let doing = [seen("p1", "sam", "doing", true, 1)];
        let kinds: Vec<NoticeKind> = work_changes(&planned, &doing)
            .into_iter()
            .map(|c| c.1)
            .collect();
        assert_eq!(
            kinds,
            [NoticeKind::WorkDifferently, NoticeKind::WorkStarted]
        );
        let recorded = [seen("p1", "sam", "recorded", false, 1)];
        let kinds: Vec<NoticeKind> = work_changes(&doing, &recorded)
            .into_iter()
            .map(|c| c.1)
            .collect();
        assert_eq!(kinds, [NoticeKind::WorkDone]);
        assert!(work_changes(&doing, &doing).is_empty());
    }

    #[test]
    fn a_notice_says_the_least() {
        let mut n = Notice {
            account: "a".into(),
            organisation: "o".into(),
            kind: NoticeKind::WorkAssigned,
            number: 42,
            title: "Replace core switch".into(),
            by: Some("Sam Lee".into()),
        };
        assert_eq!(
            sentence(&n),
            "W-42 \u{201c}Replace core switch\u{201d} was assigned to you by Sam Lee."
        );
        n.title.clear();
        n.by = None;
        n.kind = NoticeKind::WorkDue;
        assert_eq!(sentence(&n), "W-42 is due tomorrow.");
    }

    #[test]
    fn a_warranty_notice_is_two_counts_with_the_right_singulars() {
        let say = |month, week| sentence(&Notice::warranty("a", "o", month, week));
        assert_eq!(
            say(1, 0),
            "1 item has a warranty ending in the next 30 days."
        );
        assert_eq!(
            say(1, 1),
            "1 item has a warranty ending in the next 7 days."
        );
        assert_eq!(
            say(3, 0),
            "3 items have a warranty ending in the next 30 days."
        );
        assert_eq!(
            say(3, 1),
            "3 items have a warranty ending in the next 30 days, 1 of them in the next 7."
        );
    }

    #[test]
    fn a_day_is_its_utc_date() {
        assert_eq!(iso_date(1_794_679_445), "2026-11-14");
    }

    #[test]
    fn a_digest_lists_each_line_escaped() {
        let (subject, text, html) = digest_words(
            &["W-1 <b> is done.".into(), "W-2 is due tomorrow.".into()],
            "https://f.example",
        );
        assert_eq!(subject, "Your Fathom digest: 2 notices");
        assert!(text.contains("- W-1 <b> is done.\n"));
        assert!(html.contains("<li>W-1 &lt;b&gt; is done.</li>"));
        assert!(html.contains("https://f.example/#account-mail"));
    }
}
