//! Packing slips and received units (ADR-0111 decisions 1.2, 1.3, 2.1 and 8; migration `0321`).
//!
//! - **A slip is what arrived**, never the whole order. Each unit that arrived is a row; what is
//!   owed is worked out from them and never stored (1.3). A slip's own back-order count is kept
//!   as printed.
//! - **A purchase can start from a slip** ([`start_from_slip`]): the slip's lines and the
//!   supplier's name as typed. It has no ordered quantities, no PO number and no price until
//!   someone with Edit joins it to a supplier (1.2).
//! - **Duplicates** (decision 8) are checked under the organisation's list lock: a retried
//!   receive id answers as before; the same supplier and slip number is refused; what a number
//!   cannot settle is asked.
//! - Nothing here has a price, so both levels are told the same about a slip.
//! - Unit rows are never removed, so a slip and one person's day without Edit are capped by the
//!   rows made (1.7); so is how many purchases a day someone without Edit may start (1.2).
//!
//! Lock order (decision 7.3): Unsorted entries by id, the purchase list, purchases by id, and the
//! organisation's chain last.
//!
//! Claims, offers, homes and putting back are [`crate::purchase_units`]; the check a design write
//! runs is [`crate::purchase_placing`]. Here, [`correct_units`] refuses a slip with a home, an
//! offer or a running claim, and a void of a slip or purchase refuses a home ([`refuse_held`])
//! and ends offers and claims ([`release`]).

use std::collections::{BTreeMap, BTreeSet};

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::chain::EntryType;
use crate::crypto;
use crate::grants::{Authority, AuthorityError};
use crate::heads::HeadStore;
use crate::ids;
use crate::org_sealed;
use crate::purchase_access::{self, Access, Need};
use crate::purchase_grants::Level;
use crate::purchase_units::{self, Placement};
use crate::purchases::{
    self, actor, answer, corrupt, not_there, object, str_of, tenant, text, typed, Answer, LastSlip,
    LineText, Opener, PurchaseError, PurchaseView, State, MAX_LINES, MAX_QUANTITY, VOIDED,
};
use crate::unsorted;

const AAD_SLIP: &[u8] = b"fathom/purchase/slip/v1";
const AAD_UNIT: &[u8] = b"fathom/purchase/unit/v1";

/// The HKDF label of the key a receive's contents are digested under (decision 8.1).
const RECEIVE_LABEL: &[u8] = b"fathom purchases receive 1|";

pub const MAX_SLIPS: i64 = 200;
pub const MAX_UNITS: usize = 1_000;
/// Unit rows a slip may ever have, those a correction removed included (decision 1.7).
pub const MAX_UNIT_ROWS: i64 = 2_000;
/// Unit rows one person without Edit may make in 24 hours, by recording and correcting (1.7).
pub const MAX_DAY_UNITS: i64 = 10_000;
/// Slip-started purchases one person without Edit may make in 24 hours (1.2).
pub const MAX_DAY_STARTED: i64 = 60;
/// Slip-started purchases that may wait for a supplier at once, in all and from one person.
pub const MAX_WAITING: i64 = 200;
pub const MAX_WAITING_PER_PERSON: i64 = 20;
/// How many slips "Is it one of these?" shows.
pub const MAX_ASKED: i64 = 20;
const MAX_SHOWN: usize = 1_000;

const CLOSED: &str = "this purchase is closed";
const SLIP_VOIDED: &str = "this slip is voided";
const HELD: &str = "a unit on this slip is placed, offered or claimed";
const PLACED: &str = "a unit here has been placed, so this cannot be voided";
const MOVED: &str = "something changed while this was being done; try again";

// ---------------------------------------------------------------------------
// What is asked
// ---------------------------------------------------------------------------

/// A unit that arrived, against a line the purchase has, or one the slip adds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewUnit {
    /// Empty when `new_line` says which.
    pub line: String,
    /// The place in [`Receive::new_lines`] of the line it is on.
    pub new_line: Option<usize>,
    /// May be empty.
    pub serial: String,
}

/// A slip's own back-order count for a line, as printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backorder {
    pub line: String,
    pub count: i64,
}

/// What a slip says of the delivery, beside its number. All may be empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Delivery {
    /// `YYYY-MM-DD`.
    pub shipped_on: String,
    /// `YYYY-MM-DD`.
    pub received_on: String,
    pub carrier: String,
}

impl Delivery {
    fn cleaned(&self) -> Result<Delivery, PurchaseError> {
        Ok(Delivery {
            shipped_on: purchases::iso_date(&self.shipped_on, "shipped date")?,
            received_on: purchases::iso_date(&self.received_on, "received date")?,
            carrier: typed(&self.carrier, 80, "carrier", false)?,
        })
    }

    fn fields(&self) -> [(&'static str, Json); 3] {
        [
            ("carrier", text(&self.carrier)),
            ("receivedOn", text(&self.received_on)),
            ("shippedOn", text(&self.shipped_on)),
        ]
    }
}

/// One receive against a purchase that exists.
#[derive(Clone, Debug, Default)]
pub struct Receive {
    /// Made by the phone; a retry sends the same one (decision 8.1).
    pub receive_id: String,
    pub if_version: i64,
    pub number: String,
    pub delivery: Delivery,
    pub units: Vec<NewUnit>,
    pub backorders: Vec<Backorder>,
    /// Items the order did not have: a line each, with no ordered quantity and no price, made
    /// by recording this slip. Each has a unit or a back-order count.
    pub new_lines: Vec<StartLine>,
    /// The slips the person was shown when asked "Is it one of these?" (8.3).
    pub shown: Vec<String>,
    /// Why this is recorded although the number is already there; Edit only (8.2).
    pub reason: String,
}

/// A line as a slip prints it.
#[derive(Clone, Debug, Default)]
pub struct StartLine {
    pub part: String,
    pub model: String,
    pub description: String,
    pub note: String,
    /// The supplier's own number for the line.
    pub number: String,
    /// Empty, `new`, `refurbished` or `used`.
    pub condition: String,
    pub backorder: Option<i64>,
}

/// A unit on a slip that starts a purchase: its line's place in the list sent.
#[derive(Clone, Debug, Default)]
pub struct StartUnit {
    pub line: usize,
    pub serial: String,
}

/// A receive that starts a purchase (decision 1.2).
#[derive(Clone, Debug, Default)]
pub struct Start {
    pub receive_id: String,
    pub supplier_name: String,
    pub number: String,
    pub delivery: Delivery,
    pub lines: Vec<StartLine>,
    pub units: Vec<StartUnit>,
    pub shown: Vec<String>,
    pub reason: String,
}

/// A slip's unit as a correction leaves it. Without an id it is new.
#[derive(Clone, Debug, Default)]
pub struct UnitEdit {
    pub id: Option<String>,
    pub line: String,
    pub serial: String,
}

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

/// What a receive answers: the purchase, at the caller's level, and the slip's id.
#[derive(Clone, Debug)]
pub struct Received {
    pub purchase: PurchaseView,
    pub slip: String,
}

/// A slip as a purchase lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlipSummary {
    pub id: String,
    pub number: String,
    pub delivery: Delivery,
    /// How many units are on it.
    pub units: i64,
    /// How many of them have a home, and how many are offered to Unsorted. From the units
    /// alone: no design is opened for a list (7.1).
    pub placed: i64,
    pub offered: i64,
    pub backorders: Vec<Backorder>,
    /// Why it was recorded over another of the same number; usually empty.
    pub reason: String,
    pub created_by: String,
    pub created_at: i64,
    pub updated_by: String,
    pub updated_at: i64,
    pub voided_by: Option<String>,
    pub voided_at: Option<i64>,
}

fn backorders_json(of: &[Backorder]) -> Json {
    Json::Arr(
        of.iter()
            .map(|b| object(vec![("count", Json::Int(b.count)), ("line", text(&b.line))]))
            .collect(),
    )
}

impl SlipSummary {
    fn fields(&self) -> BTreeMap<String, Json> {
        let maybe = |s: &Option<String>| s.as_deref().map_or(Json::Null, text);
        [
            ("backorders", backorders_json(&self.backorders)),
            ("createdAt", Json::Int(self.created_at)),
            ("createdBy", text(&self.created_by)),
            ("id", text(&self.id)),
            ("number", text(&self.number)),
            ("offered", Json::Int(self.offered)),
            ("placed", Json::Int(self.placed)),
            ("reason", text(&self.reason)),
            ("units", Json::Int(self.units)),
            ("updatedAt", Json::Int(self.updated_at)),
            ("updatedBy", text(&self.updated_by)),
            ("voidedAt", self.voided_at.map_or(Json::Null, Json::Int)),
            ("voidedBy", maybe(&self.voided_by)),
        ]
        .into_iter()
        .chain(self.delivery.fields())
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }

    pub fn to_json(&self) -> Json {
        Json::Obj(self.fields())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub id: String,
    pub line: String,
    pub serial: String,
    /// Where it is, as this reader is told it.
    pub place: Placement,
}

/// One slip with its units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlipDetail {
    pub purchase: String,
    pub summary: SlipSummary,
    pub units: Vec<Unit>,
}

impl SlipDetail {
    pub fn to_json(&self) -> Json {
        let mut m = self.summary.fields();
        m.insert("purchase".to_string(), text(&self.purchase));
        m.insert(
            "units".to_string(),
            Json::Arr(
                self.units
                    .iter()
                    .map(|u| {
                        let mut m = BTreeMap::new();
                        u.place.fields(&mut m);
                        m.insert("id".to_string(), text(&u.id));
                        m.insert("line".to_string(), text(&u.line));
                        m.insert("serial".to_string(), text(&u.serial));
                        Json::Obj(m)
                    })
                    .collect(),
            ),
        );
        Json::Obj(m)
    }
}

/// A slip already recorded, as a refusal or the question shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub slip: String,
    pub purchase: String,
    pub supplier: String,
    pub number: String,
    pub units: i64,
    pub by: String,
    pub by_name: String,
    pub at: i64,
}

impl Candidate {
    pub fn to_json(&self) -> Json {
        object(vec![
            ("at", Json::Int(self.at)),
            ("by", text(&self.by)),
            ("byName", text(&self.by_name)),
            ("number", text(&self.number)),
            ("purchase", text(&self.purchase)),
            ("slip", text(&self.slip)),
            ("supplier", text(&self.supplier)),
            ("units", Json::Int(self.units)),
        ])
    }
}

// ---------------------------------------------------------------------------
// Cleaning
// ---------------------------------------------------------------------------

fn ulid(raw: &str) -> Option<String> {
    fathom_id::Ulid::decode(raw).ok().map(|u| u.to_string())
}

fn line_id(raw: &str) -> Result<String, PurchaseError> {
    ulid(raw).ok_or_else(not_there)
}

fn receive_id(raw: &str) -> Result<String, PurchaseError> {
    ulid(raw).ok_or(PurchaseError::Invalid("receive id"))
}

fn slip_number(raw: &str) -> Result<String, PurchaseError> {
    typed(raw, 64, "slip number", false)
}

fn serial(raw: &str) -> Result<String, PurchaseError> {
    typed(raw, 64, "serial number", false)
}

fn reason_text(raw: &str) -> Result<String, PurchaseError> {
    typed(raw, 200, "reason", false)
}

fn count(n: i64) -> Result<i64, PurchaseError> {
    if (0..=MAX_QUANTITY).contains(&n) {
        Ok(n)
    } else {
        Err(PurchaseError::Invalid("back-order count"))
    }
}

fn shown_ids(raw: &[String]) -> Result<BTreeSet<String>, PurchaseError> {
    if raw.len() > MAX_SHOWN {
        return Err(PurchaseError::Invalid("list of slips shown"));
    }
    raw.iter()
        .map(|s| ulid(s).ok_or(PurchaseError::Invalid("list of slips shown")))
        .collect()
}

fn too_many_units() -> PurchaseError {
    PurchaseError::Full("a slip takes up to 1,000 units")
}

/// Room for `adding` more unit rows in the caller's 24 hours; Edit has no such cap. Under the
/// list lock, so that two requests cannot both take the last of it.
async fn within_day_units(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    access: &Access,
    adding: usize,
) -> Result<(), PurchaseError> {
    if access.levels.contains(&Level::Edit) || adding == 0 {
        return Ok(());
    }
    let made: i64 = tx
        .query_one(
            "SELECT count(*) FROM purchase_units \
              WHERE organisation_id = $1 AND created_by = $2 \
                AND created_at > clock_timestamp() - interval '24 hours'",
            &[&tenant(auth), &actor(auth)],
        )
        .await?
        .get(0);
    if made + adding as i64 > MAX_DAY_UNITS {
        return Err(PurchaseError::Full(
            "you can record up to 10,000 units in a day",
        ));
    }
    Ok(())
}

fn backorders(raw: &[Backorder]) -> Result<Vec<Backorder>, PurchaseError> {
    if raw.len() as i64 > MAX_LINES {
        return Err(PurchaseError::Invalid("back-order count"));
    }
    let mut seen = BTreeSet::new();
    raw.iter()
        .map(|b| {
            let line = line_id(&b.line)?;
            if !seen.insert(line.clone()) {
                return Err(PurchaseError::Invalid("back-order count"));
            }
            Ok(Backorder {
                line,
                count: count(b.count)?,
            })
        })
        .collect()
}

/// Edit alone may record a number that is already there.
fn may_give(access: &Access, reason: &str) -> Result<(), PurchaseError> {
    if reason.is_empty() || access.levels.contains(&Level::Edit) {
        Ok(())
    } else {
        Err(PurchaseError::Authority(AuthorityError::NotAuthorised))
    }
}

/// "Their own" (decision 2.1): without Edit, only a slip the caller recorded.
fn own(access: &Access, auth: &Authority<'_>, slip: &SlipRow) -> Result<(), PurchaseError> {
    if access.levels.contains(&Level::Edit) || slip.created_by == actor(auth) {
        Ok(())
    } else {
        Err(not_there())
    }
}

// ---------------------------------------------------------------------------
// Sealed bodies
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn slip_aad(
    tenant: &str,
    purchase: &str,
    slip: &str,
    voided: bool,
    revision: i64,
    by: &str,
    epoch: i32,
) -> Vec<u8> {
    let revision = revision.to_string();
    let state: &[u8] = if voided { b"voided" } else { b"kept" };
    org_sealed::aad(
        AAD_SLIP,
        &[
            tenant.as_bytes(),
            purchase.as_bytes(),
            slip.as_bytes(),
            state,
            revision.as_bytes(),
            by.as_bytes(),
        ],
        epoch,
    )
}

#[allow(clippy::too_many_arguments)]
fn unit_aad(
    tenant: &str,
    purchase: &str,
    slip: &str,
    unit: &str,
    line: &str,
    revision: i64,
    by: &str,
    epoch: i32,
) -> Vec<u8> {
    let revision = revision.to_string();
    org_sealed::aad(
        AAD_UNIT,
        &[
            tenant.as_bytes(),
            purchase.as_bytes(),
            slip.as_bytes(),
            unit.as_bytes(),
            line.as_bytes(),
            revision.as_bytes(),
            by.as_bytes(),
        ],
        epoch,
    )
}

struct SlipBody {
    number: String,
    delivery: Delivery,
    reason: String,
    backorders: Vec<Backorder>,
}

impl SlipBody {
    fn json(&self) -> Json {
        let mut fields = vec![
            ("backorders", backorders_json(&self.backorders)),
            ("number", text(&self.number)),
            ("reason", text(&self.reason)),
        ];
        fields.extend(self.delivery.fields());
        object(fields)
    }

    fn parse(mut m: BTreeMap<String, Json>) -> Result<SlipBody, PurchaseError> {
        let bad = || corrupt("slip body");
        let Some(Json::Arr(items)) = m.remove("backorders") else {
            return Err(bad());
        };
        let backorders = items
            .into_iter()
            .map(|item| {
                let Json::Obj(mut b) = item else {
                    return Err(bad());
                };
                let Some(Json::Int(count)) = b.remove("count") else {
                    return Err(bad());
                };
                Ok(Backorder {
                    line: str_of(&mut b, "line")?,
                    count,
                })
            })
            .collect::<Result<_, PurchaseError>>()?;
        Ok(SlipBody {
            number: str_of(&mut m, "number")?,
            delivery: Delivery {
                shipped_on: str_of(&mut m, "shippedOn")?,
                received_on: str_of(&mut m, "receivedOn")?,
                carrier: str_of(&mut m, "carrier")?,
            },
            reason: str_of(&mut m, "reason")?,
            backorders,
        })
    }
}

/// A slip's lines cleaned: the words, and what was printed as back-ordered.
fn slip_lines(raw: &[StartLine]) -> Result<Vec<(LineText, Option<i64>)>, PurchaseError> {
    raw.iter()
        .map(|l| {
            let words = LineText {
                part: l.part.clone(),
                model: l.model.clone(),
                description: l.description.clone(),
                note: l.note.clone(),
                number: l.number.clone(),
                condition: l.condition.clone(),
                quantity: 0,
                use_at: String::new(),
            };
            Ok((words.cleaned_words()?, l.backorder.map(count).transpose()?))
        })
        .collect()
}

/// The lines as a receive's digest covers them.
fn slip_lines_json(lines: &[(LineText, Option<i64>)]) -> Json {
    Json::Arr(
        lines
            .iter()
            .map(|(words, backorder)| {
                object(vec![
                    ("backorder", backorder.map_or(Json::Null, Json::Int)),
                    ("words", words.body()),
                ])
            })
            .collect(),
    )
}

fn number_hash(auth: &Authority<'_>, number: &str) -> Option<Vec<u8>> {
    purchases::fact_hash(auth, b"slip-number", number)
}

// ---------------------------------------------------------------------------
// Reading slips
// ---------------------------------------------------------------------------

const SLIP_COLUMNS: &str = "id, purchase_id, number_hash, revision, created_by, \
     extract(epoch from created_at)::bigint, updated_by, \
     extract(epoch from updated_at)::bigint, voided_by, \
     extract(epoch from voided_at)::bigint, key_epoch, nonce, ciphertext";

struct SlipRow {
    id: String,
    purchase: String,
    number_hash: Option<Vec<u8>>,
    revision: i64,
    created_by: String,
    created_at: i64,
    updated_by: String,
    updated_at: i64,
    voided_by: Option<String>,
    voided_at: Option<i64>,
    epoch: i32,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}

impl SlipRow {
    fn read(row: &tokio_postgres::Row) -> SlipRow {
        SlipRow {
            id: row.get(0),
            purchase: row.get(1),
            number_hash: row.get(2),
            revision: row.get(3),
            created_by: row.get(4),
            created_at: row.get(5),
            updated_by: row.get(6),
            updated_at: row.get(7),
            voided_by: row.get(8),
            voided_at: row.get(9),
            epoch: row.get(10),
            nonce: row.get(11),
            ciphertext: row.get(12),
        }
    }

    fn voided(&self) -> bool {
        self.voided_at.is_some()
    }

    async fn body(
        &self,
        tx: &Transaction<'_>,
        tenant: &str,
        opener: &mut Opener<'_>,
    ) -> Result<SlipBody, PurchaseError> {
        let aad = slip_aad(
            tenant,
            &self.purchase,
            &self.id,
            self.voided(),
            self.revision,
            &self.created_by,
            self.epoch,
        );
        SlipBody::parse(
            opener
                .open(tx, self.epoch, &self.nonce, &self.ciphertext, &aad)
                .await?,
        )
    }

    fn summary(&self, body: SlipBody, units: i64, placed: i64, offered: i64) -> SlipSummary {
        SlipSummary {
            id: self.id.clone(),
            number: body.number,
            delivery: body.delivery,
            units,
            placed,
            offered,
            backorders: body.backorders,
            reason: body.reason,
            created_by: self.created_by.clone(),
            created_at: self.created_at,
            updated_by: self.updated_by.clone(),
            updated_at: self.updated_at,
            voided_by: self.voided_by.clone(),
            voided_at: self.voided_at,
        }
    }
}

/// One slip of `purchase`; `lock` holds it to the end of the transaction.
async fn slip_row(
    tx: &Transaction<'_>,
    tenant: &str,
    purchase: &str,
    slip: &str,
    lock: bool,
) -> Result<SlipRow, PurchaseError> {
    let lock = if lock { " FOR UPDATE" } else { "" };
    tx.query_opt(
        &format!(
            "SELECT {SLIP_COLUMNS} FROM purchase_slips \
              WHERE organisation_id = $1 AND purchase_id = $2 AND id = $3{lock}"
        ),
        &[&tenant, &purchase, &slip],
    )
    .await?
    .map(|r| SlipRow::read(&r))
    .ok_or_else(not_there)
}

/// How many units each of the purchase's slips has, by slip and line.
async fn unit_counts(
    tx: &Transaction<'_>,
    tenant: &str,
    purchase: &str,
) -> Result<BTreeMap<String, BTreeMap<String, i64>>, PurchaseError> {
    let rows = tx
        .query(
            "SELECT slip_id, line_id, count(*) FROM purchase_units \
              WHERE organisation_id = $1 AND purchase_id = $2 AND removed_at IS NULL \
              GROUP BY slip_id, line_id",
            &[&tenant, &purchase],
        )
        .await?;
    let mut out: BTreeMap<String, BTreeMap<String, i64>> = BTreeMap::new();
    for r in &rows {
        out.entry(r.get(0)).or_default().insert(r.get(1), r.get(2));
    }
    Ok(out)
}

/// The purchase's slips, oldest first.
pub(crate) async fn summaries(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
) -> Result<Vec<SlipSummary>, PurchaseError> {
    let tenant = tenant(auth);
    let rows = tx
        .query(
            &format!(
                "SELECT {SLIP_COLUMNS} FROM purchase_slips \
                  WHERE organisation_id = $1 AND purchase_id = $2 ORDER BY created_at, id"
            ),
            &[&tenant, &purchase],
        )
        .await?;
    let counts = unit_counts(tx, &tenant, purchase).await?;
    let held: BTreeMap<String, (i64, i64)> = tx
        .query(
            "SELECT slip_id, count(home_node), count(offer_entry_id) FROM purchase_units \
              WHERE organisation_id = $1 AND purchase_id = $2 AND removed_at IS NULL \
              GROUP BY slip_id",
            &[&tenant, &purchase],
        )
        .await?
        .iter()
        .map(|r| (r.get(0), (r.get(1), r.get(2))))
        .collect();
    let mut opener = Opener::new(auth);
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let row = SlipRow::read(r);
        let body = row.body(tx, &tenant, &mut opener).await?;
        let units = counts.get(&row.id).map_or(0, |lines| lines.values().sum());
        let (placed, offered) = held.get(&row.id).copied().unwrap_or_default();
        out.push(row.summary(body, units, placed, offered));
    }
    Ok(out)
}

/// By line id, over every purchase: the units on slips that are not voided.
pub(crate) async fn received_by_line(
    tx: &Transaction<'_>,
    tenant: &str,
) -> Result<BTreeMap<String, i64>, PurchaseError> {
    Ok(tx
        .query(
            "SELECT u.line_id, count(*) FROM purchase_units u \
               JOIN purchase_slips s \
                 ON s.organisation_id = u.organisation_id AND s.id = u.slip_id \
              WHERE u.organisation_id = $1 AND u.removed_at IS NULL AND s.voided_at IS NULL \
              GROUP BY u.line_id",
            &[&tenant],
        )
        .await?
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect())
}

/// By purchase: its newest slip that is not voided.
pub(crate) async fn last_slips(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<BTreeMap<String, LastSlip>, PurchaseError> {
    let tenant = tenant(auth);
    let rows = tx
        .query(
            &format!(
                "SELECT DISTINCT ON (purchase_id) {SLIP_COLUMNS} FROM purchase_slips \
                  WHERE organisation_id = $1 AND voided_at IS NULL \
                  ORDER BY purchase_id, created_at DESC, id DESC"
            ),
            &[&tenant],
        )
        .await?;
    let mut opener = Opener::new(auth);
    let mut out = BTreeMap::new();
    for r in &rows {
        let row = SlipRow::read(r);
        let body = row.body(tx, &tenant, &mut opener).await?;
        out.insert(
            row.purchase.clone(),
            LastSlip {
                at: row.created_at,
                received_on: body.delivery.received_on,
            },
        );
    }
    Ok(out)
}

/// By line: how many units are on slips that are not voided, and what the newest such slip
/// for the line printed as back-ordered. `slips` is [`summaries`]'s answer.
pub(crate) async fn tally(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    slips: &[SlipSummary],
) -> Result<BTreeMap<String, (i64, Option<i64>)>, PurchaseError> {
    let counts = unit_counts(tx, &tenant(auth), purchase).await?;
    let mut out: BTreeMap<String, (i64, Option<i64>)> = BTreeMap::new();
    for slip in slips.iter().filter(|s| s.voided_at.is_none()) {
        let units = counts.get(&slip.id);
        let lines: BTreeSet<&String> = units
            .into_iter()
            .flat_map(BTreeMap::keys)
            .chain(slip.backorders.iter().map(|b| &b.line))
            .collect();
        for line in lines {
            let entry = out.entry(line.clone()).or_default();
            entry.0 += units.and_then(|u| u.get(line)).copied().unwrap_or(0);
            entry.1 = slip
                .backorders
                .iter()
                .find(|b| &b.line == line)
                .map(|b| b.count);
        }
    }
    Ok(out)
}

/// One slip with its units, and where each is. Any level. `heads` serves a design already in
/// memory.
pub async fn read(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    heads: Option<&HeadStore>,
    purchase: &str,
    slip: &str,
) -> Result<Answer<SlipDetail>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::See).await?;
    let tenant = tenant(auth);
    let row = slip_row(tx, &tenant, purchase, slip, false).await?;
    let mut opener = Opener::new(auth);
    let body = row.body(tx, &tenant, &mut opener).await?;
    let rows = tx
        .query(
            &format!(
                "SELECT {UNIT_COLUMNS} FROM purchase_units \
                  WHERE organisation_id = $1 AND purchase_id = $2 AND slip_id = $3 \
                    AND removed_at IS NULL \
                  ORDER BY position, id"
            ),
            &[&tenant, &purchase, &slip],
        )
        .await?;
    let ids: Vec<String> = rows.iter().map(|u| u.get(0)).collect();
    let mut places = purchase_units::placements(tx, auth, &access, heads, &ids).await?;
    let mut units = Vec::with_capacity(rows.len());
    for u in &rows {
        let (id, _, line, serial) = open_unit(tx, &tenant, &mut opener, u).await?;
        let place = places.remove(&id).unwrap_or_default();
        units.push(Unit {
            serial,
            id,
            line,
            place,
        });
    }
    let held = |f: fn(&Unit) -> bool| units.iter().filter(|u| f(u)).count() as i64;
    let summary = row.summary(
        body,
        units.len() as i64,
        held(|u| {
            matches!(
                u.place.state,
                purchase_units::Where::Placed | purchase_units::Where::Gone
            )
        }),
        held(|u| u.place.state == purchase_units::Where::Unsorted),
    );
    Ok(answer(
        &access,
        SlipDetail {
            purchase: purchase.to_string(),
            summary,
            units,
        },
    ))
}

const UNIT_COLUMNS: &str =
    "id, purchase_id, slip_id, line_id, revision, created_by, key_epoch, nonce, ciphertext";

/// A row of [`UNIT_COLUMNS`] opened: its id, purchase, line and serial.
async fn open_unit(
    tx: &Transaction<'_>,
    tenant: &str,
    opener: &mut Opener<'_>,
    u: &tokio_postgres::Row,
) -> Result<(String, String, String, String), PurchaseError> {
    let (id, purchase, slip, line): (String, String, String, String) =
        (u.get(0), u.get(1), u.get(2), u.get(3));
    let (revision, epoch): (i64, i32) = (u.get(4), u.get(6));
    let by: String = u.get(5);
    let nonce: Vec<u8> = u.get(7);
    let ciphertext: Vec<u8> = u.get(8);
    let aad = unit_aad(tenant, &purchase, &slip, &id, &line, revision, &by, epoch);
    let mut sealed = opener.open(tx, epoch, &nonce, &ciphertext, &aad).await?;
    Ok((id, purchase, line, str_of(&mut sealed, "serial")?))
}

/// What an offer puts in Unsorted for each of `units`, in order: part, model and serial.
pub(crate) async fn offer_words(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    units: &[String],
) -> Result<Vec<unsorted::Offered>, PurchaseError> {
    let tenant = tenant(auth);
    let mut opener = Opener::new(auth);
    let mut out = Vec::with_capacity(units.len());
    for unit in units {
        let row = tx
            .query_opt(
                &format!(
                    "SELECT {UNIT_COLUMNS} FROM purchase_units \
                      WHERE organisation_id = $1 AND id = $2"
                ),
                &[&tenant, unit],
            )
            .await?
            .ok_or_else(not_there)?;
        let (unit, purchase, line, serial) = open_unit(tx, &tenant, &mut opener, &row).await?;
        let words = purchases::line_words(tx, auth, &purchase, &line, &mut opener).await?;
        out.push(unsorted::Offered {
            unit,
            part: words.part,
            model: words.model,
            serial,
        });
    }
    Ok(out)
}

/// A slip's number, who recorded it and when.
pub(crate) struct Label {
    pub(crate) number: String,
    pub(crate) by: String,
    pub(crate) at: i64,
}

pub(crate) async fn label(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    slip: &str,
) -> Result<Label, PurchaseError> {
    let tenant = tenant(auth);
    let row = slip_row(tx, &tenant, purchase, slip, false).await?;
    let body = row.body(tx, &tenant, &mut Opener::new(auth)).await?;
    Ok(Label {
        number: body.number,
        by: row.created_by,
        at: row.created_at,
    })
}

// ---------------------------------------------------------------------------
// Duplicates (decision 8)
// ---------------------------------------------------------------------------

/// Slips that count: not voided, on a purchase that is not voided. `p.` and `s.` give the
/// supplier name each is compared by.
const LIVE: &str = "FROM purchase_slips sl \
     JOIN purchases p ON p.organisation_id = sl.organisation_id AND p.id = sl.purchase_id \
     LEFT JOIN purchase_suppliers s \
       ON s.organisation_id = p.organisation_id AND s.id = p.supplier_id \
     WHERE sl.organisation_id = $1 AND sl.voided_at IS NULL AND p.voided_at IS NULL";

async fn candidate(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    slip: &str,
) -> Result<Candidate, PurchaseError> {
    let tenant = tenant(auth);
    let row = tx
        .query_opt(
            &format!(
                "SELECT {SLIP_COLUMNS} FROM purchase_slips \
                  WHERE organisation_id = $1 AND id = $2"
            ),
            &[&tenant, &slip],
        )
        .await?
        .map(|r| SlipRow::read(&r))
        .ok_or_else(not_there)?;
    let mut opener = Opener::new(auth);
    let body = row.body(tx, &tenant, &mut opener).await?;
    let purchase = purchases::purchase_row(tx, &tenant, &row.purchase, false).await?;
    let supplier = purchases::supplier_called(tx, auth, &purchase).await?;
    let units: i64 = tx
        .query_one(
            "SELECT count(*) FROM purchase_units \
              WHERE organisation_id = $1 AND slip_id = $2 AND removed_at IS NULL",
            &[&tenant, &slip],
        )
        .await?
        .get(0);
    let by_name: String = tx
        .query_opt(
            "SELECT display_name FROM accounts WHERE id = $1",
            &[&row.created_by],
        )
        .await?
        .map_or_else(String::new, |r| r.get(0));
    Ok(Candidate {
        slip: row.id,
        purchase: row.purchase,
        supplier,
        number: body.number,
        units,
        by: row.created_by,
        by_name,
        at: row.created_at,
    })
}

/// The refusal naming the first slip recorded of this number under this supplier name,
/// other than `except`. Under the list lock.
async fn refuse_same(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    number: &[u8],
    name: Option<&[u8]>,
    except: &str,
) -> Result<(), PurchaseError> {
    let found = tx
        .query_opt(
            &format!(
                "SELECT sl.id {LIVE} AND sl.number_hash = $2 \
                   AND coalesce(s.name_hash, p.typed_name_hash) = $3 AND sl.id <> $4 \
                 ORDER BY sl.created_at, sl.id LIMIT 1"
            ),
            &[&tenant(auth), &number, &name, &except],
        )
        .await?;
    match found {
        None => Ok(()),
        Some(row) => Err(PurchaseError::SlipRecorded(Box::new(
            candidate(tx, auth, row.get(0)).await?,
        ))),
    }
}

/// Refuse or ask before a slip is saved (decisions 8.2 and 8.3). Under the list lock. Answers
/// whether `reason` was used to record a number that is already there.
async fn refuse_duplicates(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    number: &Option<Vec<u8>>,
    name: &Option<Vec<u8>>,
    reason: &str,
    shown: &BTreeSet<String>,
) -> Result<bool, PurchaseError> {
    let mut overridden = false;
    if let Some(number) = number {
        match refuse_same(tx, auth, number, name.as_deref(), "").await {
            Err(PurchaseError::SlipRecorded(_)) if !reason.is_empty() => overridden = true,
            other => other?,
        }
    }
    // The same number under another supplier name; and where this slip or one from the last
    // 24 hours has no number.
    let rows = tx
        .query(
            &format!(
                "SELECT sl.id {LIVE} AND ( \
                     ($2::bytea IS NOT NULL AND sl.number_hash = $2 \
                      AND coalesce(s.name_hash, p.typed_name_hash) IS DISTINCT FROM $3) \
                  OR (($2::bytea IS NULL OR sl.number_hash IS NULL) \
                      AND sl.created_at > clock_timestamp() - interval '24 hours')) \
                 ORDER BY sl.created_at DESC, sl.id DESC LIMIT $4"
            ),
            &[&tenant(auth), number, name, &MAX_ASKED],
        )
        .await?;
    let asked: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
    if asked.iter().any(|slip| !shown.contains(slip)) {
        let mut candidates = Vec::with_capacity(asked.len());
        for slip in &asked {
            candidates.push(candidate(tx, auth, slip).await?);
        }
        return Err(PurchaseError::Question(candidates));
    }
    Ok(overridden)
}

/// A rename (`mine` picks the supplier's slips) or a join (the purchase's) that gives slips the
/// name `new` must not give two of them one number (decision 8.4). Only a clash the change
/// would make is looked for.
async fn refuse_moved(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    mine: &str,
    not_mine: &str,
    id: &str,
    new: &[u8],
) -> Result<(), PurchaseError> {
    let found = tx
        .query_opt(
            &format!(
                "SELECT sl.id {LIVE} AND {not_mine} \
                   AND coalesce(s.name_hash, p.typed_name_hash) = $3 \
                   AND sl.number_hash IN ( \
                       SELECT m.number_hash FROM purchase_slips m \
                         JOIN purchases mp \
                           ON mp.organisation_id = m.organisation_id AND mp.id = m.purchase_id \
                        WHERE m.organisation_id = $1 AND {mine} AND m.voided_at IS NULL \
                          AND mp.voided_at IS NULL AND m.number_hash IS NOT NULL) \
                 ORDER BY sl.created_at, sl.id LIMIT 1"
            ),
            &[&tenant(auth), &id, &new],
        )
        .await?;
    match found {
        None => Ok(()),
        Some(row) => Err(PurchaseError::SlipRecorded(Box::new(
            candidate(tx, auth, row.get(0)).await?,
        ))),
    }
}

/// Before `supplier` takes the name hashed as `new`. Under the list lock.
pub(crate) async fn refuse_renamed(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    supplier: &str,
    new: &[u8],
) -> Result<(), PurchaseError> {
    refuse_moved(
        tx,
        auth,
        "mp.supplier_id = $2",
        "p.supplier_id IS DISTINCT FROM $2",
        supplier,
        new,
    )
    .await
}

/// Before `purchase` is joined to a supplier whose name hashes to `new`. Under the list lock.
/// With a `reason` the join goes ahead, and each of its slips that clashes keeps it (8.2, 8.4).
/// Answers whether the reason was used.
pub(crate) async fn refuse_joined(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    new: &[u8],
    reason: &str,
) -> Result<bool, PurchaseError> {
    let found = refuse_moved(tx, auth, "mp.id = $2", "p.id <> $2", purchase, new).await;
    match found {
        Err(PurchaseError::SlipRecorded(_)) if !reason.is_empty() => {}
        other => return other.map(|()| false),
    }
    let tenant = tenant(auth);
    let mine: Vec<String> = tx
        .query(
            &format!(
                "SELECT m.id FROM purchase_slips m \
                  WHERE m.organisation_id = $1 AND m.purchase_id = $2 AND m.voided_at IS NULL \
                    AND m.number_hash IN ( \
                        SELECT sl.number_hash {LIVE} AND p.id <> $2 \
                           AND coalesce(s.name_hash, p.typed_name_hash) = $3 \
                           AND sl.number_hash IS NOT NULL)"
            ),
            &[&tenant, &purchase, &new],
        )
        .await?
        .iter()
        .map(|r| r.get(0))
        .collect();
    let mut opener = Opener::new(auth);
    for slip in mine {
        let row = slip_row(tx, &tenant, purchase, &slip, true).await?;
        let mut body = row.body(tx, &tenant, &mut opener).await?;
        body.reason = reason.to_string();
        rewrite_slip(tx, auth, &row, &body, &row.number_hash, false).await?;
    }
    Ok(true)
}

// ---------------------------------------------------------------------------
// Recording
// ---------------------------------------------------------------------------

/// The keyed digest of what a phone sent, by whom (decision 8.1). The version it saw and the
/// slips it was shown are not part of it.
fn receive_digest(auth: &Authority<'_>, sent: Vec<(&str, Json)>) -> Vec<u8> {
    let mut all = sent;
    all.push(("actor", text(&actor(auth))));
    let key = purchases::derived_key(auth, RECEIVE_LABEL);
    crypto::mac(key.expose(), &object(all).to_canonical_bytes()).to_vec()
}

/// The slip an earlier send of this receive made, as `(purchase, slip)`.
async fn retried(
    tx: &Transaction<'_>,
    tenant: &str,
    receive: &str,
    digest: &[u8],
) -> Result<Option<(String, String)>, PurchaseError> {
    let Some(row) = tx
        .query_opt(
            "SELECT purchase_id, id, receive_digest FROM purchase_slips \
              WHERE organisation_id = $1 AND receive_id = $2",
            &[&tenant, &receive],
        )
        .await?
    else {
        return Ok(None);
    };
    let held: Vec<u8> = row.get(2);
    if held != digest {
        return Err(PurchaseError::State(
            "that receive id was already used for something else",
        ));
    }
    Ok(Some((row.get(0), row.get(1))))
}

async fn received(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    access: &Access,
    purchase: &str,
    slip: String,
) -> Result<Answer<Received>, PurchaseError> {
    let view = purchases::view(tx, auth, access, purchase).await?;
    Ok(answer(
        access,
        Received {
            purchase: view.body,
            slip,
        },
    ))
}

#[allow(clippy::too_many_arguments)]
async fn insert_slip(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    receive: &str,
    digest: &[u8],
    number: &Option<Vec<u8>>,
    body: &SlipBody,
) -> Result<String, PurchaseError> {
    let (tenant, by) = (tenant(auth), actor(auth));
    let id = ids::new_ulid().to_string();
    let sealed = purchases::seal(tx, auth, &body.json(), |e| {
        slip_aad(&tenant, purchase, &id, false, 1, &by, e)
    })
    .await?;
    tx.execute(
        "INSERT INTO purchase_slips \
             (organisation_id, id, purchase_id, receive_id, receive_digest, number_hash, \
              created_by, updated_by, key_epoch, nonce, ciphertext) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $7, $8, $9, $10)",
        &[
            &tenant,
            &id,
            &purchase,
            &receive,
            &digest,
            number,
            &by,
            &sealed.epoch,
            &sealed.nonce,
            &sealed.ciphertext,
        ],
    )
    .await?;
    Ok(id)
}

/// A unit to insert: its place on the slip, its line and its serial.
struct Fresh {
    position: i32,
    line: String,
    serial: String,
}

async fn insert_units(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    slip: &str,
    units: &[Fresh],
) -> Result<(), PurchaseError> {
    let (tenant, by) = (tenant(auth), actor(auth));
    let ids: Vec<String> = units.iter().map(|_| ids::new_ulid().to_string()).collect();
    let bodies: Vec<Json> = units
        .iter()
        .map(|u| object(vec![("serial", text(&u.serial))]))
        .collect();
    let sealed = org_sealed::seal_many_purchases(tx, auth, &bodies, |i, e| {
        unit_aad(&tenant, purchase, slip, &ids[i], &units[i].line, 1, &by, e)
    })
    .await?;
    let insert = tx
        .prepare(
            "INSERT INTO purchase_units \
                 (organisation_id, id, purchase_id, slip_id, line_id, position, created_by, \
                  updated_by, key_epoch, nonce, ciphertext) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $7, $8, $9, $10)",
        )
        .await?;
    for ((unit, id), sealed) in units.iter().zip(&ids).zip(&sealed) {
        tx.execute(
            &insert,
            &[
                &tenant,
                id,
                &purchase,
                &slip,
                &unit.line,
                &unit.position,
                &by,
                &sealed.epoch,
                &sealed.nonce,
                &sealed.ciphertext,
            ],
        )
        .await?;
    }
    Ok(())
}

async fn lines_of(
    tx: &Transaction<'_>,
    tenant: &str,
    purchase: &str,
) -> Result<BTreeSet<String>, PurchaseError> {
    Ok(tx
        .query(
            "SELECT id FROM purchase_lines WHERE organisation_id = $1 AND purchase_id = $2",
            &[&tenant, &purchase],
        )
        .await?
        .iter()
        .map(|r| r.get(0))
        .collect())
}

/// Record a slip against a purchase. Receive or Edit.
pub async fn record(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    r: &Receive,
) -> Result<Answer<Received>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Receive).await?;
    let tenant = tenant(auth);
    let receive = receive_id(&r.receive_id)?;
    let number = slip_number(&r.number)?;
    let delivery = r.delivery.cleaned()?;
    let reason = reason_text(&r.reason)?;
    may_give(&access, &reason)?;
    let shown = shown_ids(&r.shown)?;
    if r.units.len() > MAX_UNITS {
        return Err(too_many_units());
    }
    if r.new_lines.len() as i64 > MAX_LINES {
        return Err(PurchaseError::Full("a purchase takes up to 500 lines"));
    }
    let new_lines = slip_lines(&r.new_lines)?;
    // Each unit is on a line the purchase has, or on one of the new ones.
    let units = r
        .units
        .iter()
        .map(|u| {
            let on = match u.new_line {
                Some(i) if i < new_lines.len() && u.line.is_empty() => Err(i),
                Some(_) => return Err(PurchaseError::Invalid("unit's line")),
                None => Ok(line_id(&u.line)?),
            };
            Ok((on, serial(&u.serial)?))
        })
        .collect::<Result<Vec<_>, PurchaseError>>()?;
    let backorders = backorders(&r.backorders)?;
    let lines_back = new_lines.iter().any(|(_, backorder)| backorder.is_some());
    if units.is_empty() && backorders.is_empty() && !lines_back {
        return Err(PurchaseError::Invalid(
            "slip (it needs a unit or a back-order count)",
        ));
    }
    for (i, (_, backorder)) in new_lines.iter().enumerate() {
        if backorder.is_none() && !units.iter().any(|(on, _)| *on == Err(i)) {
            return Err(PurchaseError::Invalid(
                "new line (it needs a unit or a back-order count)",
            ));
        }
    }
    let mut sent = vec![
        ("purchase", text(purchase)),
        ("number", text(&number)),
        ("reason", text(&reason)),
        ("backorders", backorders_json(&backorders)),
        (
            "units",
            Json::Arr(
                units
                    .iter()
                    .map(|(on, serial)| {
                        let line = match on {
                            Ok(line) => ("line", text(line)),
                            Err(i) => ("newLine", Json::Int(*i as i64)),
                        };
                        object(vec![line, ("serial", text(serial))])
                    })
                    .collect(),
            ),
        ),
    ];
    if !new_lines.is_empty() {
        sent.push(("newLines", slip_lines_json(&new_lines)));
    }
    sent.extend(delivery.fields());
    let digest = receive_digest(auth, sent);

    org_sealed::lock_list(tx, purchases::LIST, &tenant).await?;
    if let Some((on, slip)) = retried(tx, &tenant, &receive, &digest).await? {
        return received(tx, auth, &access, &on, slip).await;
    }
    let row = purchases::purchase_row(tx, &tenant, purchase, true).await?;
    match row.state {
        State::Open => {}
        State::Closed => return Err(PurchaseError::State(CLOSED)),
        State::Voided => return Err(PurchaseError::State(VOIDED)),
    }
    let lines = lines_of(tx, &tenant, purchase).await?;
    let named = units
        .iter()
        .filter_map(|(on, _)| on.as_ref().ok())
        .chain(backorders.iter().map(|b| &b.line));
    for line in named {
        if !lines.contains(line) {
            return Err(not_there());
        }
    }
    // Counted under the purchase lock (decision 1.7).
    if (lines.len() + new_lines.len()) as i64 > MAX_LINES {
        return Err(PurchaseError::Full("a purchase takes up to 500 lines"));
    }
    let number_hash = number_hash(auth, &number);
    let name = row.name_hash(tx, &tenant).await?;
    let overridden = refuse_duplicates(tx, auth, &number_hash, &name, &reason, &shown).await?;
    if row.version != r.if_version {
        return Err(PurchaseError::Changed {
            current: row.version,
        });
    }
    // Counted under the list and purchase locks (decision 1.7).
    let held: i64 = tx
        .query_one(
            "SELECT count(*) FROM purchase_slips \
              WHERE organisation_id = $1 AND purchase_id = $2",
            &[&tenant, &purchase],
        )
        .await?
        .get(0);
    if held >= MAX_SLIPS {
        return Err(PurchaseError::Full("a purchase takes up to 200 slips"));
    }
    // A purchase that had stopped waiting for a supplier waits again once it has a live slip, so
    // it needs the room a new one would, in its starter's twenty too.
    if row.supplier.is_none() && !waits(tx, &tenant, purchase).await? {
        room_to_wait(tx, &tenant, &row.created_by).await?;
    }
    within_day_units(tx, auth, &access, units.len()).await?;
    let words: Vec<LineText> = new_lines.iter().map(|(w, _)| w.clone()).collect();
    let new_ids = purchases::insert_lines(tx, auth, purchase, &words).await?;
    let backorders = backorders
        .into_iter()
        .chain(
            new_lines
                .iter()
                .zip(&new_ids)
                .filter_map(|((_, backorder), line)| {
                    backorder.map(|count| Backorder {
                        line: line.clone(),
                        count,
                    })
                }),
        )
        .collect();
    let units: Vec<Fresh> = units
        .into_iter()
        .enumerate()
        .map(|(i, (on, serial))| Fresh {
            position: i as i32,
            line: on.unwrap_or_else(|new| new_ids[new].clone()),
            serial,
        })
        .collect();
    let anyway = overridden.then(|| purchases::anyway_digest(auth, &reason));
    let body = SlipBody {
        number,
        delivery,
        reason: if overridden { reason } else { String::new() },
        backorders,
    };
    let slip = insert_slip(tx, auth, purchase, &receive, &digest, &number_hash, &body).await?;
    insert_units(tx, auth, purchase, &slip, &units).await?;
    purchases::touch(tx, auth, purchase).await?;
    let mut of = vec![("purchase", purchase), ("slip", slip.as_str())];
    of.extend(anyway.as_deref().map(|d| ("reasonDigest", d)));
    purchases::record_as(tx, auth, EntryType::PurchaseReceived, &of).await?;
    received(tx, auth, &access, purchase, slip).await
}

/// A purchase `p` is waiting: no supplier joined yet, not closed, and either not voided with a
/// slip that is not voided, or voided (or all its slips voided) within the last 24 hours, so
/// that voiding does not make room at once.
const WAITING: &str = "p.supplier_id IS NULL AND p.closed_at IS NULL \
     AND ((p.voided_at IS NULL \
           AND EXISTS (SELECT 1 FROM purchase_slips sl \
                        WHERE sl.organisation_id = p.organisation_id \
                          AND sl.purchase_id = p.id AND sl.voided_at IS NULL)) \
          OR greatest(p.voided_at, \
                      (SELECT max(sl.voided_at) FROM purchase_slips sl \
                        WHERE sl.organisation_id = p.organisation_id \
                          AND sl.purchase_id = p.id)) \
             > clock_timestamp() - interval '24 hours')";

async fn waits(tx: &Transaction<'_>, tenant: &str, purchase: &str) -> Result<bool, PurchaseError> {
    Ok(tx
        .query_one(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM purchases p \
                                 WHERE p.organisation_id = $1 AND p.id = $2 AND {WAITING})"
            ),
            &[&tenant, &purchase],
        )
        .await?
        .get(0))
}

/// Room for one more waiting purchase, in all and among those `person` started. Under the
/// list lock.
async fn room_to_wait(
    tx: &Transaction<'_>,
    tenant: &str,
    person: &str,
) -> Result<(), PurchaseError> {
    let waiting = tx
        .query_one(
            &format!(
                "SELECT count(*), count(*) FILTER (WHERE p.created_by = $2) FROM purchases p \
                  WHERE p.organisation_id = $1 AND {WAITING}"
            ),
            &[&tenant, &person],
        )
        .await?;
    if waiting.get::<_, i64>(0) >= MAX_WAITING {
        return Err(PurchaseError::Full(
            "200 purchases started from a slip are already waiting for a supplier",
        ));
    }
    if waiting.get::<_, i64>(1) >= MAX_WAITING_PER_PERSON {
        return Err(PurchaseError::Full(
            "20 purchases started from a slip by one person are already waiting for a supplier",
        ));
    }
    Ok(())
}

/// Start a purchase from a slip (decision 1.2). Receive or Edit.
pub async fn start_from_slip(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    s: &Start,
) -> Result<Answer<Received>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Receive).await?;
    let tenant = tenant(auth);
    let receive = receive_id(&s.receive_id)?;
    let supplier = purchases::supplier_name(&s.supplier_name)?;
    let number = slip_number(&s.number)?;
    let delivery = s.delivery.cleaned()?;
    let reason = reason_text(&s.reason)?;
    may_give(&access, &reason)?;
    let shown = shown_ids(&s.shown)?;
    if s.lines.is_empty() {
        return Err(PurchaseError::Invalid("slip (it needs a line)"));
    }
    if s.lines.len() as i64 > MAX_LINES {
        return Err(PurchaseError::Full("a purchase takes up to 500 lines"));
    }
    if s.units.len() > MAX_UNITS {
        return Err(too_many_units());
    }
    let lines = slip_lines(&s.lines)?;
    let units = s
        .units
        .iter()
        .map(|u| {
            if u.line >= lines.len() {
                return Err(PurchaseError::Invalid("unit's line"));
            }
            Ok((u.line, serial(&u.serial)?))
        })
        .collect::<Result<Vec<_>, PurchaseError>>()?;
    let mut sent = vec![
        ("supplier", text(&supplier)),
        ("number", text(&number)),
        ("reason", text(&reason)),
        ("lines", slip_lines_json(&lines)),
        (
            "units",
            Json::Arr(
                units
                    .iter()
                    .map(|(line, serial)| {
                        object(vec![
                            ("line", Json::Int(*line as i64)),
                            ("serial", text(serial)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ];
    sent.extend(delivery.fields());
    let digest = receive_digest(auth, sent);

    org_sealed::lock_list(tx, purchases::LIST, &tenant).await?;
    if let Some((on, slip)) = retried(tx, &tenant, &receive, &digest).await? {
        return received(tx, auth, &access, &on, slip).await;
    }
    let number_hash = number_hash(auth, &number);
    let name = purchases::supplier_hash(auth, &supplier);
    let overridden = refuse_duplicates(tx, auth, &number_hash, &name, &reason, &shown).await?;
    room_to_wait(tx, &tenant, &actor(auth)).await?;
    if !access.levels.contains(&Level::Edit) {
        let today: i64 = tx
            .query_one(
                "SELECT count(*) FROM purchases \
                  WHERE organisation_id = $1 AND created_by = $2 AND from_slip \
                    AND created_at > clock_timestamp() - interval '24 hours'",
                &[&tenant, &actor(auth)],
            )
            .await?
            .get(0);
        if today >= MAX_DAY_STARTED {
            return Err(PurchaseError::Full(
                "you can start up to 60 purchases from a slip in a day",
            ));
        }
    }
    within_day_units(tx, auth, &access, units.len()).await?;

    let words: Vec<LineText> = lines.iter().map(|(w, _)| w.clone()).collect();
    let (purchase, line_ids) = purchases::insert_started(tx, auth, &supplier, &words).await?;
    let anyway = overridden.then(|| purchases::anyway_digest(auth, &reason));
    let body = SlipBody {
        number,
        delivery,
        reason: if overridden { reason } else { String::new() },
        backorders: lines
            .iter()
            .zip(&line_ids)
            .filter_map(|((_, backorder), line)| {
                backorder.map(|count| Backorder {
                    line: line.clone(),
                    count,
                })
            })
            .collect(),
    };
    let slip = insert_slip(tx, auth, &purchase, &receive, &digest, &number_hash, &body).await?;
    let units: Vec<Fresh> = units
        .into_iter()
        .enumerate()
        .map(|(i, (line, serial))| Fresh {
            position: i as i32,
            line: line_ids[line].clone(),
            serial,
        })
        .collect();
    insert_units(tx, auth, &purchase, &slip, &units).await?;
    let mut of = vec![("purchase", purchase.as_str()), ("slip", slip.as_str())];
    of.extend(anyway.as_deref().map(|d| ("reasonDigest", d)));
    purchases::record_as(tx, auth, EntryType::PurchaseReceived, &of).await?;
    received(tx, auth, &access, &purchase, slip).await
}

// ---------------------------------------------------------------------------
// Correcting and voiding
// ---------------------------------------------------------------------------

/// Write the slip again, sealed for whether it is voided, and move its revision.
async fn rewrite_slip(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    row: &SlipRow,
    body: &SlipBody,
    number: &Option<Vec<u8>>,
    void: bool,
) -> Result<(), PurchaseError> {
    let (tenant, by) = (tenant(auth), actor(auth));
    let revision = row.revision + 1;
    let sealed = purchases::seal(tx, auth, &body.json(), |e| {
        slip_aad(
            &tenant,
            &row.purchase,
            &row.id,
            void,
            revision,
            &row.created_by,
            e,
        )
    })
    .await?;
    tx.execute(
        "UPDATE purchase_slips \
            SET number_hash = $3, revision = $4, updated_by = $5, updated_at = clock_timestamp(), \
                key_epoch = $6, nonce = $7, ciphertext = $8, \
                voided_by = CASE WHEN $9 THEN $5 ELSE voided_by END, \
                voided_at = CASE WHEN $9 THEN clock_timestamp() ELSE voided_at END \
          WHERE organisation_id = $1 AND id = $2",
        &[
            &tenant,
            &row.id,
            number,
            &revision,
            &by,
            &sealed.epoch,
            &sealed.nonce,
            &sealed.ciphertext,
            &void,
        ],
    )
    .await?;
    Ok(())
}

/// The purchase locked and the slip locked, neither voided, the slip the caller's to change.
async fn locked_slip(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    access: &Access,
    purchase: &str,
    slip: &str,
) -> Result<(purchases::Row, SlipRow), PurchaseError> {
    let tenant = tenant(auth);
    let on = purchases::purchase_row(tx, &tenant, purchase, true).await?;
    let row = slip_row(tx, &tenant, purchase, slip, true).await?;
    own(access, auth, &row)?;
    if on.state == State::Voided {
        return Err(PurchaseError::State(VOIDED));
    }
    if row.voided() {
        return Err(PurchaseError::State(SLIP_VOIDED));
    }
    Ok((on, row))
}

fn at_version(on: &purchases::Row, if_version: i64) -> Result<(), PurchaseError> {
    if on.version == if_version {
        Ok(())
    } else {
        Err(PurchaseError::Changed {
            current: on.version,
        })
    }
}

/// Correct a slip's number and what it says of the delivery: their own with Receive, any with
/// Edit; at any time. `reason`, Edit only, keeps a number that is already there (decisions 8.2
/// and 8.4).
#[allow(clippy::too_many_arguments)]
pub async fn correct_number(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    slip: &str,
    if_version: i64,
    number: &str,
    delivery: &Delivery,
    reason: &str,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Receive).await?;
    let tenant = tenant(auth);
    let number = slip_number(number)?;
    let delivery = delivery.cleaned()?;
    let reason = reason_text(reason)?;
    may_give(&access, &reason)?;
    org_sealed::lock_list(tx, purchases::LIST, &tenant).await?;
    let (on, row) = locked_slip(tx, auth, &access, purchase, slip).await?;
    let hash = number_hash(auth, &number);
    let changed = hash != row.number_hash;
    let mut overridden = false;
    // A clash is looked for only when the compared form changes (decision 8.4).
    if let (Some(new), true) = (&hash, changed) {
        let name = on.name_hash(tx, &tenant).await?;
        match refuse_same(tx, auth, new, name.as_deref(), slip).await {
            Err(PurchaseError::SlipRecorded(_)) if !reason.is_empty() => overridden = true,
            other => other?,
        }
    }
    at_version(&on, if_version)?;
    let mut body = row.body(tx, &tenant, &mut Opener::new(auth)).await?;
    body.number = number;
    body.delivery = delivery;
    let anyway = overridden.then(|| purchases::anyway_digest(auth, &reason));
    // The reason belongs to the number it kept.
    if changed {
        body.reason = if overridden { reason } else { String::new() };
    }
    rewrite_slip(tx, auth, &row, &body, &hash, false).await?;
    purchases::touch(tx, auth, purchase).await?;
    let mut of = vec![("purchase", purchase), ("slip", slip)];
    of.extend(anyway.as_deref().map(|d| ("reasonDigest", d)));
    purchases::record(tx, auth, &of).await?;
    purchases::view(tx, auth, &access, purchase).await
}

/// Correct a slip's units and back-order counts, until a unit on it is claimed, offered or has a
/// home. `units` is the slip as it should be: a unit left out is corrected away.
#[allow(clippy::too_many_arguments)]
pub async fn correct_units(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    slip: &str,
    if_version: i64,
    units: &[UnitEdit],
    printed: &[Backorder],
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Receive).await?;
    let (tenant, by) = (tenant(auth), actor(auth));
    if units.len() > MAX_UNITS {
        return Err(too_many_units());
    }
    let mut named = BTreeSet::new();
    let mut wanted = Vec::with_capacity(units.len());
    for u in units {
        let id = match &u.id {
            None => None,
            Some(raw) => {
                let id = ulid(raw).ok_or_else(not_there)?;
                if !named.insert(id.clone()) {
                    return Err(PurchaseError::Invalid("list of units"));
                }
                Some(id)
            }
        };
        wanted.push((id, line_id(&u.line)?, serial(&u.serial)?));
    }
    let printed = backorders(printed)?;
    if wanted.is_empty() && printed.is_empty() {
        return Err(PurchaseError::Invalid(
            "slip (it needs a unit or a back-order count)",
        ));
    }

    // The list lock for the day's cap, which counts across purchases.
    org_sealed::lock_list(tx, purchases::LIST, &tenant).await?;
    let (on, row) = locked_slip(tx, auth, &access, purchase, slip).await?;
    // Read after the purchase lock, by the clock and not the transaction's start.
    let held: bool = tx
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM purchase_units \
              WHERE organisation_id = $1 AND purchase_id = $2 AND slip_id = $3 \
                AND (home_node IS NOT NULL OR offer_entry_id IS NOT NULL \
                     OR claim_until > clock_timestamp()))",
            &[&tenant, &purchase, &slip],
        )
        .await?
        .get(0);
    if held {
        return Err(PurchaseError::State(HELD));
    }
    let lines = lines_of(tx, &tenant, purchase).await?;
    let used = wanted
        .iter()
        .map(|(_, line, _)| line)
        .chain(printed.iter().map(|b| &b.line));
    for line in used {
        if !lines.contains(line) {
            return Err(not_there());
        }
    }
    // Each unit on the slip now, with its revision and maker.
    let kept: BTreeMap<String, (i64, String)> = tx
        .query(
            "SELECT id, revision, created_by FROM purchase_units \
              WHERE organisation_id = $1 AND purchase_id = $2 AND slip_id = $3 \
                AND removed_at IS NULL",
            &[&tenant, &purchase, &slip],
        )
        .await?
        .iter()
        .map(|r| (r.get(0), (r.get(1), r.get(2))))
        .collect();
    if named.iter().any(|id| !kept.contains_key(id)) {
        return Err(not_there());
    }
    at_version(&on, if_version)?;

    let mut fresh = Vec::new();
    let mut again = Vec::new();
    for (i, (id, line, serial)) in wanted.into_iter().enumerate() {
        match id {
            None => fresh.push(Fresh {
                position: i as i32,
                line,
                serial,
            }),
            Some(id) => again.push((id, i as i32, line, serial)),
        }
    }
    if !fresh.is_empty() {
        // Removed rows stay, so they are counted too. Under the purchase lock.
        let rows: i64 = tx
            .query_one(
                "SELECT count(*) FROM purchase_units \
                  WHERE organisation_id = $1 AND purchase_id = $2 AND slip_id = $3",
                &[&tenant, &purchase, &slip],
            )
            .await?
            .get(0);
        if rows + fresh.len() as i64 > MAX_UNIT_ROWS {
            return Err(PurchaseError::Full(
                "a slip keeps up to 2,000 units, the ones corrected away included",
            ));
        }
        within_day_units(tx, auth, &access, fresh.len()).await?;
    }
    let bodies: Vec<Json> = again
        .iter()
        .map(|(_, _, _, serial)| object(vec![("serial", text(serial))]))
        .collect();
    let sealed = org_sealed::seal_many_purchases(tx, auth, &bodies, |i, e| {
        let (id, _, line, _) = &again[i];
        let (revision, maker) = &kept[id];
        unit_aad(&tenant, purchase, slip, id, line, revision + 1, maker, e)
    })
    .await?;
    for ((id, position, line, _), sealed) in again.iter().zip(&sealed) {
        // A lapsed claim is cleared; its id stays in the table of ids given out.
        tx.execute(
            "UPDATE purchase_units \
                SET line_id = $3, position = $4, revision = revision + 1, updated_by = $5, \
                    updated_at = clock_timestamp(), claim_node = NULL, claim_by = NULL, \
                    claim_until = NULL, key_epoch = $6, nonce = $7, ciphertext = $8 \
              WHERE organisation_id = $1 AND id = $2",
            &[
                &tenant,
                id,
                line,
                position,
                &by,
                &sealed.epoch,
                &sealed.nonce,
                &sealed.ciphertext,
            ],
        )
        .await?;
    }
    for id in kept.keys().filter(|id| !named.contains(*id)) {
        tx.execute(
            "UPDATE purchase_units \
                SET removed_by = $3, removed_at = now(), claim_node = NULL, claim_by = NULL, \
                    claim_until = NULL \
              WHERE organisation_id = $1 AND id = $2",
            &[&tenant, id, &by],
        )
        .await?;
    }
    insert_units(tx, auth, purchase, slip, &fresh).await?;
    let mut body = row.body(tx, &tenant, &mut Opener::new(auth)).await?;
    body.backorders = printed;
    rewrite_slip(tx, auth, &row, &body, &row.number_hash, false).await?;
    purchases::touch(tx, auth, purchase).await?;
    purchases::record(tx, auth, &[("purchase", purchase), ("slip", slip)]).await?;
    purchases::view(tx, auth, &access, purchase).await
}

/// The units a void looks at: a whole purchase's, or one slip's.
#[derive(Clone, Copy)]
pub(crate) enum Units<'a> {
    Purchase(&'a str),
    Slip { purchase: &'a str, slip: &'a str },
}

impl<'a> Units<'a> {
    fn of(self) -> (&'a str, Option<&'a str>) {
        match self {
            Units::Purchase(purchase) => (purchase, None),
            Units::Slip { purchase, slip } => (purchase, Some(slip)),
        }
    }
}

const THESE: &str =
    "organisation_id = $1 AND purchase_id = $2 AND ($3::text IS NULL OR slip_id = $3)";

async fn offered(
    tx: &Transaction<'_>,
    tenant: &str,
    units: Units<'_>,
) -> Result<BTreeSet<String>, PurchaseError> {
    let (purchase, slip) = units.of();
    Ok(tx
        .query(
            &format!(
                "SELECT offer_entry_id FROM purchase_units \
                  WHERE {THESE} AND offer_entry_id IS NOT NULL"
            ),
            &[&tenant, &purchase, &slip],
        )
        .await?
        .iter()
        .map(|r| r.get(0))
        .collect())
}

/// Lock the Unsorted entries these units are offered to, by id. Taken before the list and the
/// purchase (decision 7.3).
pub(crate) async fn lock_offers(
    tx: &Transaction<'_>,
    tenant: &str,
    units: Units<'_>,
) -> Result<BTreeSet<String>, PurchaseError> {
    let entries = offered(tx, tenant, units).await?;
    for entry in &entries {
        tx.query_opt(
            "SELECT 1 FROM unsorted_entries WHERE organisation_id = $1 AND id = $2 FOR UPDATE",
            &[&tenant, entry],
        )
        .await?;
    }
    Ok(entries)
}

/// Under the purchase lock: refuse a void while any unit has a home, live or not (decision
/// 8.5), or when a unit was offered since [`lock_offers`].
pub(crate) async fn refuse_held(
    tx: &Transaction<'_>,
    tenant: &str,
    units: Units<'_>,
    locked: &BTreeSet<String>,
) -> Result<(), PurchaseError> {
    let (purchase, slip) = units.of();
    let placed: bool = tx
        .query_one(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM purchase_units \
                  WHERE {THESE} AND home_node IS NOT NULL)"
            ),
            &[&tenant, &purchase, &slip],
        )
        .await?
        .get(0);
    if placed {
        return Err(PurchaseError::State(PLACED));
    }
    if !offered(tx, tenant, units).await?.is_subset(locked) {
        return Err(PurchaseError::State(MOVED));
    }
    Ok(())
}

/// End these units' offers and claims and close their Unsorted entries (decision 8.5). After
/// [`refuse_held`], in its transaction.
pub(crate) async fn release(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    units: Units<'_>,
    locked: &BTreeSet<String>,
) -> Result<(), PurchaseError> {
    let tenant = tenant(auth);
    let entries = offered(tx, &tenant, units).await?;
    debug_assert!(entries.is_subset(locked));
    let (purchase, slip) = units.of();
    tx.execute(
        &format!(
            "UPDATE purchase_units \
                SET offer_entry_id = NULL, claim_node = NULL, claim_by = NULL, \
                    claim_until = NULL \
              WHERE {THESE} AND (offer_entry_id IS NOT NULL OR claim_node IS NOT NULL)"
        ),
        &[&tenant, &purchase, &slip],
    )
    .await?;
    for entry in &entries {
        unsorted::close_offered(tx, auth, entry).await?;
    }
    Ok(())
}

/// Void a slip: their own with Receive, any with Edit, until a unit on it has a home.
pub async fn void(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    slip: &str,
    if_version: i64,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Receive).await?;
    let tenant = tenant(auth);
    let units = Units::Slip { purchase, slip };
    let offers = lock_offers(tx, &tenant, units).await?;
    org_sealed::lock_list(tx, purchases::LIST, &tenant).await?;
    let (on, row) = locked_slip(tx, auth, &access, purchase, slip).await?;
    refuse_held(tx, &tenant, units, &offers).await?;
    at_version(&on, if_version)?;
    let body = row.body(tx, &tenant, &mut Opener::new(auth)).await?;
    rewrite_slip(tx, auth, &row, &body, &row.number_hash, true).await?;
    purchases::touch(tx, auth, purchase).await?;
    purchases::record(tx, auth, &[("purchase", purchase), ("slip", slip)]).await?;
    release(tx, auth, units, &offers).await?;
    purchases::view(tx, auth, &access, purchase).await
}
