//! Purchase grants (ADR-0111 decision 2; migration `0323`).
//!
//! A grant is a signed, append-only row: a level (a set of receive, read and edit) for a person
//! or a team, signed by a Steward of the organisation's root. The rows are part of the
//! authority state, so the head's digest covers them and a removed or edited row refuses the
//! organisation's authority.
//!
//! **The newest row for a subject decides.** An older row never comes back ([`levels_of`]).
//! A team may hold receive only, and its act covers the membership acts the Steward was shown:
//! a member added later by a lead is on no list.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::authority::{self, PurchaseGrantFacts, RowFacts};
use crate::chain::EntryType;
use crate::chains;
use crate::crypto::{hex, now_unix, Key32};
use crate::grants::{
    self, as_32, entry_metadata, AuthorityError, AuthorityState, QuorumPass,
    VerifiedAuthorityState, PROPOSAL_SKEW_SECONDS,
};
use crate::ids;
use crate::keys::KeyRing;
use crate::purchase_access::{self, Need};
use crate::teams::{self, Membership};

/// One part of a level, in the one order the canonical text and the screens use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Receive,
    Read,
    Edit,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Receive, Level::Read, Level::Edit];

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Receive => "receive",
            Level::Read => "read",
            Level::Edit => "edit",
        }
    }

    pub fn parse(text: &str) -> Option<Level> {
        Level::ALL.into_iter().find(|l| l.as_str() == text)
    }
}

/// The canonical text of a set: comma-separated, in [`Level::ALL`]'s order.
pub fn level_text(levels: &BTreeSet<Level>) -> String {
    Level::ALL
        .into_iter()
        .filter(|l| levels.contains(l))
        .map(Level::as_str)
        .collect::<Vec<_>>()
        .join(",")
}

/// Parse canonical text; anything else is `None`, so one set has one encoding.
pub fn parse_level(text: &str) -> Option<BTreeSet<Level>> {
    let set: BTreeSet<Level> = if text.is_empty() {
        BTreeSet::new()
    } else {
        text.split(',')
            .map(Level::parse)
            .collect::<Option<BTreeSet<Level>>>()?
    };
    (level_text(&set) == text).then_some(set)
}

/// What a grant is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Person,
    Team,
}

impl Sort {
    pub fn as_str(self) -> &'static str {
        match self {
            Sort::Person => "person",
            Sort::Team => "team",
        }
    }

    pub fn parse(text: &str) -> Option<Sort> {
        [Sort::Person, Sort::Team]
            .into_iter()
            .find(|s| s.as_str() == text)
    }
}

// ---------------------------------------------------------------------------
// Rows: reading, sealing, digesting
// ---------------------------------------------------------------------------

/// One grant row, as stored.
#[derive(Clone, Debug)]
pub(crate) struct GrantRow {
    pub id: String,
    pub organisation_id: String,
    pub subject_id: String,
    pub subject_sort: String,
    pub level: String,
    pub covers: String,
    pub ends_unix: i64,
    pub signed_by: String,
    pub signer_key_fpr: [u8; 32],
    pub signature: Vec<u8>,
    pub at_unix: i64,
    pub auth_epoch: i32,
    pub chain_seq: i64,
    pub row_seal: Vec<u8>,
}

const COLUMNS: &str = "id, organisation_id, subject_id, subject_sort, level, covers, ends_unix, \
     signed_by, signer_key_fpr, signature, at_unix, auth_epoch, chain_seq, row_seal";

/// Every purchase grant of one organisation, in chain order.
pub(crate) async fn read_rows(
    tx: &Transaction<'_>,
    organisation: &str,
) -> Result<Vec<GrantRow>, AuthorityError> {
    let rows = tx
        .query(
            &format!(
                "SELECT {COLUMNS} FROM purchase_grants \
                  WHERE organisation_id = $1 ORDER BY chain_seq, id"
            ),
            &[&organisation],
        )
        .await?;
    rows.iter()
        .map(|row| {
            let fpr: Vec<u8> = row.get(8);
            Ok(GrantRow {
                id: row.get(0),
                organisation_id: row.get(1),
                subject_id: row.get(2),
                subject_sort: row.get(3),
                level: row.get(4),
                covers: row.get(5),
                ends_unix: row.get(6),
                signed_by: row.get(7),
                signer_key_fpr: as_32(&fpr, "purchase grant signer key fingerprint")?,
                signature: row.get(9),
                at_unix: row.get(10),
                auth_epoch: row.get(11),
                chain_seq: row.get(12),
                row_seal: row.get(13),
            })
        })
        .collect()
}

/// The canonical state of a row, for its seal. One function on write and on read.
fn row_state(r: &GrantRow) -> Vec<u8> {
    let mut map = BTreeMap::new();
    map.insert("at".to_string(), Json::Int(r.at_unix));
    map.insert("auth_epoch".to_string(), Json::Int(i64::from(r.auth_epoch)));
    map.insert("covers".to_string(), Json::Str(r.covers.clone()));
    map.insert("ends".to_string(), Json::Int(r.ends_unix));
    map.insert("level".to_string(), Json::Str(r.level.clone()));
    map.insert(
        "organisation_id".to_string(),
        Json::Str(r.organisation_id.clone()),
    );
    map.insert("signature".to_string(), Json::Str(hex(&r.signature)));
    map.insert("signed_by".to_string(), Json::Str(r.signed_by.clone()));
    map.insert(
        "signer_key_fpr".to_string(),
        Json::Str(hex(&r.signer_key_fpr)),
    );
    map.insert("sort".to_string(), Json::Str(r.subject_sort.clone()));
    map.insert("subject_id".to_string(), Json::Str(r.subject_id.clone()));
    Json::Obj(map).to_canonical_bytes()
}

fn seal_of(row_key: &Key32, r: &GrantRow) -> [u8; 32] {
    authority::row_seal(
        row_key,
        &RowFacts {
            table: "purchase_grants",
            row_id: &r.id,
            chain_seq: r.chain_seq,
            row_version: 1,
            row_state: &row_state(r),
        },
    )
}

impl crate::sealed_list::SealedRow for GrantRow {
    const TABLE: &'static str = "purchase_grants";
    const WHAT: &'static str = "purchase grant row seal";
    fn id(&self) -> &str {
        &self.id
    }
    fn stored_seal(&self) -> &[u8] {
        &self.row_seal
    }
    fn seal(&self, row_key: &Key32) -> [u8; 32] {
        seal_of(row_key, self)
    }
}

/// The covered membership acts as stored: sorted, each once.
fn covers_list(text: &str) -> Vec<String> {
    text.split(',')
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

fn covers_in_order(covers: &[String]) -> bool {
    covers.windows(2).all(|w| w[0] < w[1])
        && covers
            .iter()
            .all(|c| c.len() == 26 && c.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The parts of a row that must agree with each other, whoever signed it.
fn well_shaped(sort: Sort, levels: &BTreeSet<Level>, covers: &[String], ends_unix: i64) -> bool {
    covers_in_order(covers)
        && ends_unix >= 0
        && (!levels.is_empty() || (ends_unix == 0 && covers.is_empty()))
        && match sort {
            Sort::Person => covers.is_empty(),
            // A team holds receive or nothing (2.3).
            Sort::Team => levels.iter().all(|l| *l == Level::Receive),
        }
}

fn bytes_of(organisation: &str, root_fpr: &[u8; 32], r: &GrantRow) -> Vec<u8> {
    authority::purchase_grant_bytes(&PurchaseGrantFacts {
        organisation,
        root_pubkey_fpr: root_fpr,
        act_id: &r.id,
        subject: &r.subject_id,
        sort: &r.subject_sort,
        level: &r.level,
        ends_unix: r.ends_unix,
        signer: &r.signed_by,
        signer_key_fpr: &r.signer_key_fpr,
        at_unix: r.at_unix,
        auth_epoch: r.auth_epoch,
        covers: &covers_list(&r.covers),
    })
}

// ---------------------------------------------------------------------------
// Which rows count, and what a person holds
// ---------------------------------------------------------------------------

/// Does this row count: seal, shape, signature, and a root Steward at its position?
async fn counts<'a>(
    tx: &'a Transaction<'a>,
    ring: &'a KeyRing,
    state: &'a AuthorityState,
    root_fpr: &'a [u8; 32],
    r: &GrantRow,
    pass: &'a Mutex<QuorumPass>,
) -> Result<bool, AuthorityError> {
    let row_key = grants::row_key_for(ring, &state.organisation);
    let (Some(sort), Some(levels)) = (Sort::parse(&r.subject_sort), parse_level(&r.level)) else {
        return Ok(false);
    };
    if r.row_seal != seal_of(&row_key, r)
        || r.organisation_id != state.organisation
        || !well_shaped(sort, &levels, &covers_list(&r.covers), r.ends_unix)
    {
        return Ok(false);
    }
    let message = bytes_of(&state.organisation, root_fpr, r);
    let signer = match grants::key_by_fingerprint(tx, ring, &r.signer_key_fpr, r.at_unix).await {
        Ok(key) => key,
        Err(e) if crate::sealed_list::is_a_disqualification(&e) => return Ok(false),
        Err(e) => return Err(e),
    };
    if signer.account_id != r.signed_by
        || authority::verify_es256(&signer.public_key, &message, &r.signature).is_err()
    {
        return Ok(false);
    }
    grants::steward_held_at(
        tx,
        ring,
        state,
        root_fpr,
        &r.signed_by,
        &BTreeSet::from([None]),
        r.at_unix,
        r.chain_seq,
        pass,
    )
    .await
}

fn newest<'a>(state: &'a AuthorityState, sort: Sort, subject: &str) -> Option<&'a GrantRow> {
    state
        .purchase_grants
        .iter()
        .rfind(|r| r.subject_id == subject && r.subject_sort == sort.as_str())
}

/// What one subject's newest row gives, and whether teams may still give Receive.
#[derive(Debug, PartialEq, Eq)]
struct Own {
    levels: BTreeSet<Level>,
    teams_may_add: bool,
}

/// The newest row of a subject, with whether it counts and whether its end date has passed.
struct Newest {
    levels: BTreeSet<Level>,
    counts: bool,
    ended: bool,
}

/// ADR-0111 decision 2.3's table, row by row.
fn table(newest: Option<Newest>) -> Own {
    let nothing = |teams_may_add| Own {
        levels: BTreeSet::new(),
        teams_may_add,
    };
    match newest {
        // None was ever signed.
        None => nothing(true),
        // The empty set, whether or not it counts.
        Some(row) if row.levels.is_empty() => nothing(false),
        // A set that does not count.
        Some(row) if !row.counts => nothing(false),
        // A set whose end date has passed.
        Some(row) if row.ended => nothing(true),
        Some(row) => Own {
            levels: row.levels,
            teams_may_add: true,
        },
    }
}

async fn own<'a>(
    tx: &'a Transaction<'a>,
    ring: &'a KeyRing,
    state: &'a AuthorityState,
    root_fpr: &'a [u8; 32],
    row: Option<&GrantRow>,
    now: i64,
    pass: &'a Mutex<QuorumPass>,
) -> Result<Own, AuthorityError> {
    let newest = match row {
        None => None,
        Some(row) => Some(Newest {
            // A level that does not parse is a set that does not count.
            levels: parse_level(&row.level).unwrap_or_default(),
            // The empty set takes access away whether or not it counts, so it is not asked.
            counts: !row.level.is_empty() && counts(tx, ring, state, root_fpr, row, pass).await?,
            ended: row.ends_unix != 0 && row.ends_unix <= now,
        }),
    };
    Ok(table(newest))
}

/// Does `team`'s newest row give Receive to this membership now?
async fn team_gives<'a>(
    tx: &'a Transaction<'a>,
    ring: &'a KeyRing,
    state: &'a AuthorityState,
    root_fpr: &'a [u8; 32],
    membership: &Membership,
    now: i64,
    pass: &'a Mutex<QuorumPass>,
) -> Result<bool, AuthorityError> {
    let Some(row) = newest(state, Sort::Team, &membership.team) else {
        return Ok(false);
    };
    let held = own(tx, ring, state, root_fpr, Some(row), now, pass).await?;
    Ok(held.levels.contains(&Level::Receive)
        && (membership.by_steward || covers_list(&row.covers).contains(&membership.act_id)))
}

/// What `account` holds now by grants: their own newest row, and Receive from a team they are
/// a counting member of. A root Steward's Edit is [`crate::purchase_access`]'s.
pub(crate) async fn levels_of<'a>(
    tx: &'a Transaction<'a>,
    ring: &'a KeyRing,
    verified: &'a VerifiedAuthorityState,
    account: &str,
    now: i64,
    pass: &'a Mutex<QuorumPass>,
) -> Result<BTreeSet<Level>, AuthorityError> {
    let (state, root_fpr) = (&verified.state, &verified.root_fpr);
    let row = newest(state, Sort::Person, account);
    let mut held = own(tx, ring, state, root_fpr, row, now, pass).await?;
    if held.teams_may_add
        && state
            .purchase_grants
            .iter()
            .any(|r| r.subject_sort == "team")
    {
        let memberships = teams::live_memberships(tx, ring, state, root_fpr, pass, |a| {
            a.subject_id.as_deref() == Some(account)
        })
        .await?;
        for m in &memberships {
            if team_gives(tx, ring, state, root_fpr, m, now, pass).await? {
                held.levels.insert(Level::Receive);
                break;
            }
        }
    }
    Ok(held.levels)
}

// ---------------------------------------------------------------------------
// Proposing and committing a grant
// ---------------------------------------------------------------------------

/// What a root Steward asks.
#[derive(Clone, Debug)]
pub struct GrantRequest {
    pub subject: String,
    pub sort: Sort,
    /// Empty takes access away.
    pub level: BTreeSet<Level>,
    /// Unix seconds, or 0 for no end.
    pub ends_unix: i64,
    /// For a team: the `member_add` acts the Steward was shown.
    pub covers: Vec<String>,
}

/// The bytes to sign and every field they cover; sent back unchanged with the signature.
#[derive(Clone, Debug)]
pub struct GrantProposal {
    pub act_id: String,
    pub subject: String,
    pub sort: Sort,
    pub level: BTreeSet<Level>,
    pub ends_unix: i64,
    pub covers: Vec<String>,
    pub signer: String,
    pub signer_key_fpr: [u8; 32],
    pub at_unix: i64,
    pub auth_epoch: i32,
    pub root_fpr: [u8; 32],
    pub bytes: Vec<u8>,
}

impl GrantProposal {
    fn as_row(&self, organisation: &str) -> GrantRow {
        GrantRow {
            id: self.act_id.clone(),
            organisation_id: organisation.to_string(),
            subject_id: self.subject.clone(),
            subject_sort: self.sort.as_str().to_string(),
            level: level_text(&self.level),
            covers: self.covers.join(","),
            ends_unix: self.ends_unix,
            signed_by: self.signer.clone(),
            signer_key_fpr: self.signer_key_fpr,
            signature: Vec::new(),
            at_unix: self.at_unix,
            auth_epoch: self.auth_epoch,
            chain_seq: i64::MAX,
            row_seal: Vec::new(),
        }
    }
}

fn refuse() -> AuthorityError {
    AuthorityError::NotAuthorised
}

/// Everything a grant must satisfy now, at propose and again at commit. The caller has already
/// been found to be a root Steward.
async fn check_now(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    verified: &VerifiedAuthorityState,
    actor: &str,
    now: i64,
    p: &GrantProposal,
) -> Result<(), AuthorityError> {
    if p.signer != actor
        || !well_shaped(p.sort, &p.level, &p.covers, p.ends_unix)
        || (p.ends_unix != 0 && p.ends_unix <= now)
    {
        return Err(refuse());
    }
    let (state, root_fpr) = (&verified.state, &verified.root_fpr);
    let pass = Mutex::new(QuorumPass::default());
    // Taking access away is allowed for someone who has since left, if they were ever given a row.
    let taking_from_one_named = p.level.is_empty() && newest(state, p.sort, &p.subject).is_some();
    let stands = match p.sort {
        Sort::Person => tx
            .query_opt(
                "SELECT 1 FROM memberships WHERE organisation_id = $1 AND account_id = $2",
                &[&verified.organisation, &p.subject],
            )
            .await?
            .is_some(),
        Sort::Team => teams::team_stands(tx, ring, state, root_fpr, &pass, &p.subject).await?,
    };
    if !stands && !taking_from_one_named {
        return Err(refuse());
    }
    if !p.covers.is_empty() {
        let members =
            teams::live_memberships(tx, ring, state, root_fpr, &pass, |a| a.team_id == p.subject)
                .await?;
        if !p
            .covers
            .iter()
            .all(|c| members.iter().any(|m| &m.act_id == c))
        {
            return Err(AuthorityError::Stale("the team's members changed"));
        }
    }
    Ok(())
}

/// Fix the bytes for a grant a root Steward wants to sign.
pub async fn propose(
    tx: &Transaction<'_>,
    auth: &grants::Authority<'_>,
    request: &GrantRequest,
    signer_key_fpr: &[u8; 32],
) -> Result<GrantProposal, AuthorityError> {
    let actor = auth.ctx.actor().to_string();
    let access = purchase_access::require(tx, auth, Need::Steward).await?;
    let verified = &access.verified;
    if !grants::live_signing_keys(tx, &actor)
        .await?
        .iter()
        .any(|k| k.fpr == *signer_key_fpr)
    {
        return Err(AuthorityError::NoSigningKey);
    }
    let mut covers = request.covers.clone();
    covers.sort();
    let mut proposal = GrantProposal {
        act_id: ids::new_ulid().to_string(),
        subject: request.subject.clone(),
        sort: request.sort,
        level: request.level.clone(),
        ends_unix: request.ends_unix,
        covers,
        signer: actor.clone(),
        signer_key_fpr: *signer_key_fpr,
        at_unix: now_unix(),
        auth_epoch: verified.auth_epoch,
        root_fpr: verified.root_fpr,
        bytes: Vec::new(),
    };
    check_now(tx, auth.ring, verified, &actor, proposal.at_unix, &proposal).await?;
    proposal.bytes = bytes_of(
        &verified.organisation,
        &verified.root_fpr,
        &proposal.as_row(&verified.organisation),
    );
    Ok(proposal)
}

/// Store a signed grant: every check again, the signature, the chain entry, the sealed row and
/// the head advanced, in the caller's transaction.
pub async fn commit(
    tx: &Transaction<'_>,
    auth: &grants::Authority<'_>,
    proposal: &GrantProposal,
    signature: &[u8],
) -> Result<String, AuthorityError> {
    let actor = auth.ctx.actor().to_string();
    // The lock before the read: a head that moved in between is seen by the compare below, so
    // an access prepared before an empty set cannot land after it (2.3).
    grants::lock_authority_head(tx, &auth.ctx.tenant().to_string()).await?;
    let access = purchase_access::require(tx, auth, Need::Steward).await?;
    let verified = &access.verified;
    let organisation = verified.organisation.clone();
    if proposal.auth_epoch != verified.auth_epoch {
        return Err(AuthorityError::Stale("the authority head moved"));
    }
    if proposal.root_fpr != verified.root_fpr {
        return Err(refuse());
    }
    let now = now_unix();
    if (now - proposal.at_unix).abs() > PROPOSAL_SKEW_SECONDS {
        return Err(AuthorityError::Stale("the proposal is too old"));
    }
    check_now(tx, auth.ring, verified, &actor, now, proposal).await?;
    let mut row = proposal.as_row(&organisation);
    let message = bytes_of(&organisation, &verified.root_fpr, &row);
    let key = grants::key_by_fingerprint(tx, auth.ring, &proposal.signer_key_fpr, proposal.at_unix)
        .await?;
    if key.account_id != actor {
        return Err(AuthorityError::NoSigningKey);
    }
    authority::verify_es256(&key.public_key, &message, signature)?;

    let entry_type = EntryType::PurchaseGrantSigned;
    let appended = chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        entry_type,
        &entry_metadata(
            entry_type,
            &[
                ("act_id", Json::Str(proposal.act_id.clone())),
                ("subject", Json::Str(proposal.subject.clone())),
                ("actor", Json::Str(actor.clone())),
            ],
        ),
    )
    .await?;

    row.signature = signature.to_vec();
    row.chain_seq = appended.seq;
    let seal = seal_of(&grants::row_key_for(auth.ring, &organisation), &row);
    tx.execute(
        "INSERT INTO purchase_grants \
             (id, organisation_id, subject_id, subject_sort, level, covers, ends_unix, \
              signed_by, signer_key_fpr, signature, at_unix, auth_epoch, chain_seq, row_seal) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        &[
            &row.id,
            &organisation,
            &row.subject_id,
            &row.subject_sort,
            &row.level,
            &row.covers,
            &row.ends_unix,
            &row.signed_by,
            &row.signer_key_fpr.to_vec(),
            &row.signature,
            &row.at_unix,
            &row.auth_epoch,
            &row.chain_seq,
            &seal.to_vec(),
        ],
    )
    .await?;
    grants::advance_head(tx, auth.ring, auth.ctx, auth.tenant_key).await?;
    Ok(row.id)
}

// ---------------------------------------------------------------------------
// The list
// ---------------------------------------------------------------------------

/// One member of a granted team, and whether Purchases counts their membership.
#[derive(Clone, Debug)]
pub struct MemberLine {
    pub account: String,
    pub name: String,
    pub act_id: String,
    pub covered: bool,
}

/// One subject's newest row: what is in force, or why nothing is.
#[derive(Clone, Debug)]
pub struct GrantView {
    pub act_id: String,
    pub subject: String,
    pub sort: Sort,
    pub name: String,
    pub level: BTreeSet<Level>,
    pub ends_unix: i64,
    pub signed_by: String,
    pub at_unix: i64,
    pub counts: bool,
    pub ended: bool,
    /// Empty for a person.
    pub members: Vec<MemberLine>,
}

/// The newest row of every subject, for a root Steward.
pub async fn list(
    tx: &Transaction<'_>,
    auth: &grants::Authority<'_>,
) -> Result<Vec<GrantView>, AuthorityError> {
    let access = purchase_access::require(tx, auth, Need::Steward).await?;
    let (state, root_fpr) = (&access.verified.state, &access.verified.root_fpr);
    let organisation = &access.verified.organisation;
    let pass = Mutex::new(QuorumPass::default());
    let mut latest: BTreeMap<(&str, &str), &GrantRow> = BTreeMap::new();
    for r in &state.purchase_grants {
        latest.insert((r.subject_sort.as_str(), r.subject_id.as_str()), r);
    }
    let now = now_unix();
    let mut out = Vec::new();
    for row in latest.into_values() {
        let (Some(sort), Some(level)) = (Sort::parse(&row.subject_sort), parse_level(&row.level))
        else {
            continue;
        };
        let name = match sort {
            Sort::Person => tx
                .query_opt(
                    "SELECT display_name FROM accounts WHERE id = $1",
                    &[&row.subject_id],
                )
                .await?
                .map(|r| r.get(0)),
            Sort::Team => tx
                .query_opt(
                    "SELECT name FROM teams WHERE id = $1 AND organisation_id = $2",
                    &[&row.subject_id, organisation],
                )
                .await?
                .map(|r| r.get(0)),
        };
        let mut members = Vec::new();
        if sort == Sort::Team {
            let covers = covers_list(&row.covers);
            for m in teams::live_memberships(tx, auth.ring, state, root_fpr, &pass, |a| {
                a.team_id == row.subject_id
            })
            .await?
            {
                let name = tx
                    .query_opt(
                        "SELECT display_name FROM accounts WHERE id = $1",
                        &[&m.account],
                    )
                    .await?
                    .map_or_else(String::new, |r| r.get(0));
                members.push(MemberLine {
                    covered: m.by_steward || covers.contains(&m.act_id),
                    account: m.account,
                    name,
                    act_id: m.act_id,
                });
            }
        }
        out.push(GrantView {
            act_id: row.id.clone(),
            subject: row.subject_id.clone(),
            sort,
            name: name.unwrap_or_default(),
            level,
            ends_unix: row.ends_unix,
            signed_by: row.signed_by.clone(),
            at_unix: row.at_unix,
            counts: counts(tx, auth.ring, state, root_fpr, row, &pass).await?,
            ended: row.ends_unix != 0 && row.ends_unix <= now,
            members,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_has_one_encoding() {
        let set = BTreeSet::from([Level::Edit, Level::Receive]);
        assert_eq!(level_text(&set), "receive,edit");
        assert_eq!(parse_level("receive,edit"), Some(set));
        assert_eq!(parse_level(""), Some(BTreeSet::new()));
        assert_eq!(parse_level("edit,receive"), None);
        assert_eq!(parse_level("read,read"), None);
        assert_eq!(parse_level("steward"), None);
        assert_eq!(parse_level(","), None);
    }

    #[test]
    fn a_team_holds_receive_or_nothing() {
        let none = BTreeSet::new();
        let receive = BTreeSet::from([Level::Receive]);
        let read = BTreeSet::from([Level::Read]);
        assert!(well_shaped(Sort::Team, &receive, &[], 0));
        assert!(well_shaped(Sort::Team, &none, &[], 0));
        assert!(!well_shaped(Sort::Team, &read, &[], 0));
        assert!(well_shaped(Sort::Person, &read, &[], 0));
        // An empty set has no end date and covers nobody.
        assert!(!well_shaped(Sort::Person, &none, &[], 5));
        let act = vec!["01JQZ0000000000000000000AA".to_string()];
        assert!(!well_shaped(Sort::Person, &receive, &act, 0));
        assert!(!well_shaped(Sort::Team, &none, &act, 0));
        let twice = vec![act[0].clone(), act[0].clone()];
        assert!(!well_shaped(Sort::Team, &receive, &twice, 0));
    }

    #[test]
    fn the_newest_row_table_is_the_adr_one() {
        let read = BTreeSet::from([Level::Read]);
        let row = |levels: &BTreeSet<Level>, counts, ended| {
            table(Some(Newest {
                levels: levels.clone(),
                counts,
                ended,
            }))
        };
        let own = |levels: &BTreeSet<Level>, teams_may_add| Own {
            levels: levels.clone(),
            teams_may_add,
        };
        let none = BTreeSet::new();
        assert_eq!(table(None), own(&none, true));
        assert_eq!(row(&read, true, false), own(&read, true));
        assert_eq!(row(&read, true, true), own(&none, true));
        for counts in [true, false] {
            for ended in [true, false] {
                assert_eq!(row(&none, counts, ended), own(&none, false));
            }
        }
        for ended in [true, false] {
            assert_eq!(row(&read, false, ended), own(&none, false));
        }
    }

    #[test]
    fn the_signed_bytes_of_a_team_carry_the_acts_it_covers() {
        let base = |sort: &str, covers: &[String]| {
            authority::purchase_grant_bytes(&PurchaseGrantFacts {
                organisation: "o",
                root_pubkey_fpr: &[1; 32],
                act_id: "a",
                subject: "s",
                sort,
                level: "receive",
                ends_unix: 0,
                signer: "g",
                signer_key_fpr: &[2; 32],
                at_unix: 3,
                auth_epoch: 4,
                covers,
            })
        };
        let one = vec!["01JQZ0000000000000000000AA".to_string()];
        assert!(base("team", &one).starts_with(&[24, 0, 0, 0]));
        assert_ne!(base("team", &one), base("team", &[]));
        // A person's bytes have no list at all.
        assert_eq!(base("person", &one), base("person", &[]));
    }
}
