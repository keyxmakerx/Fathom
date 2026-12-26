//! Purchases: suppliers, purchases, lines and prices (ADR-0111; migration `0320`). Slips and
//! units are in [`crate::purchase_slips`], files in [`crate::purchase_files`].
//!
//! A purchase is a server record of the organisation, not a graph node and not part of any
//! design. Every public function here starts with [`purchase_access::require`], in the
//! caller's transaction.
//!
//! - **What a person typed is sealed** under the organisation's purchases key, each body bound
//!   to its row's ids, state, revision and key epoch. Duplicates are found by keyed hashes of
//!   a supplier's name and a PO number in one form ([`normal_form`]).
//! - **Prices are rows of their own**, append-only, with their own label and their own version
//!   on the purchase. They are read only for a caller with Read or Edit.
//! - **Two answer types** (decision 3.2): [`ReceiverPurchase`] has no price field at all, and
//!   [`FullPurchase`] holds one and adds the price side to it.
//!
//! Lock order (decision 7.3): Unsorted entries by id, then the purchase list, then purchases by
//! id, and the organisation's chain last.

use std::collections::{BTreeMap, BTreeSet};

use deadpool_postgres::Transaction;
use fathom_canon::Json;
use unicode_normalization::UnicodeNormalization;

use crate::chain::EntryType;
use crate::chains::{self, ChainStoreError};
use crate::crypto::{self, Key32};
use crate::designs::DesignError;
use crate::field_defs::is_unsafe_char;
use crate::grants::{entry_metadata, Authority, AuthorityError};
use crate::ids;
use crate::org_sealed::{self, OrgKey, Sealed};
use crate::purchase_access::{self, Access, Need};
use crate::purchase_files::{self, FileInfo, FullFile};
use crate::purchase_grants::Level;
use crate::purchase_slips::{self, Candidate, SlipSummary, Units};

const AAD_SUPPLIER: &[u8] = b"fathom/purchase/supplier/v1";
const AAD_HEADER: &[u8] = b"fathom/purchase/header/v1";
const AAD_LINE: &[u8] = b"fathom/purchase/line/v1";
const AAD_PRICE: &[u8] = b"fathom/purchase/price/v1";

/// The HKDF label of the key the duplicate hashes are taken under (decision 1.5). It is derived
/// from the tenant key, so rotating the purchases key never touches a hash.
const INDEX_LABEL: &[u8] = b"fathom purchases index 1|";

/// The HKDF label of the key a "record another delivery" reason is digested under for the chain
/// (decisions 7.4 and 8.2).
const ANYWAY_LABEL: &[u8] = b"fathom purchases recorded anyway 1|";

/// The longest amount: 12 digits, a point and 4 more. Each is padded to it with spaces inside
/// the sealed body, so the ciphertext's length does not give the number of digits (1.4).
const AMOUNT_WIDTH: usize = 17;

pub const MAX_LINES: i64 = 500;
pub const MAX_QUANTITY: i64 = 100_000;

pub(crate) const LIST: &str = "purchases";

// ---------------------------------------------------------------------------
// Refusals
// ---------------------------------------------------------------------------

/// What another record already holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clash {
    Supplier,
    PoNumber,
}

#[derive(Debug)]
pub enum PurchaseError {
    /// Includes "not yours" and "not there", which read the same (decision 2.6).
    Authority(AuthorityError),
    Db(tokio_postgres::Error),
    Chain(ChainStoreError),
    Store(DesignError),
    /// Which field, never its value.
    Invalid(&'static str),
    /// Which field reads like a credential, never its value.
    LooksSecret(&'static str),
    Clash {
        what: Clash,
        id: String,
    },
    /// The record is in a state that does not take this act.
    State(&'static str),
    /// The version the caller saw is not the current one.
    Changed {
        current: i64,
    },
    Full(&'static str),
    /// Units or entries that cannot be claimed or offered, each named (decision 7.2).
    Units(Vec<crate::purchase_units::RefusedUnit>),
    /// This supplier and slip number are already recorded (decision 8.2): by whom, and when.
    SlipRecorded(Box<Candidate>),
    /// "Is it one of these?" (decision 8.3): nothing was saved.
    Question(Vec<Candidate>),
    /// What a file is, or how large, never its name.
    FileRefused(&'static str),
}

impl core::fmt::Display for PurchaseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Authority(e) => write!(f, "{e}"),
            Self::Db(e) => write!(f, "database error: {e}"),
            Self::Chain(e) => write!(f, "{e}"),
            Self::Store(e) => write!(f, "{e}"),
            Self::Invalid(what) => write!(f, "that {what} is not in a form Purchases takes"),
            Self::LooksSecret(what) => write!(
                f,
                "that {what} reads like a password or key; Fathom does not keep one here"
            ),
            Self::Clash {
                what: Clash::Supplier,
                ..
            } => f.write_str("there is already a supplier of that name"),
            Self::Clash {
                what: Clash::PoNumber,
                ..
            } => f.write_str("there is already a purchase from this supplier with that PO number"),
            Self::State(why) => f.write_str(why),
            Self::Changed { current } => {
                write!(
                    f,
                    "changed since you opened it; it is now version {current}"
                )
            }
            Self::Full(why) | Self::FileRefused(why) => f.write_str(why),
            Self::SlipRecorded(_) => {
                f.write_str("a slip of this number from this supplier is already recorded")
            }
            Self::Question(_) => f.write_str("is it one of these slips?"),
            Self::Units(refused) => {
                write!(f, "{} of these cannot be taken", refused.len())
            }
        }
    }
}

impl std::error::Error for PurchaseError {}

impl From<AuthorityError> for PurchaseError {
    fn from(e: AuthorityError) -> Self {
        Self::Authority(e)
    }
}
impl From<tokio_postgres::Error> for PurchaseError {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Db(e)
    }
}
impl From<ChainStoreError> for PurchaseError {
    fn from(e: ChainStoreError) -> Self {
        Self::Chain(e)
    }
}
impl From<DesignError> for PurchaseError {
    fn from(e: DesignError) -> Self {
        match e {
            DesignError::Authority(e) => Self::Authority(e),
            DesignError::NoSuchDesign => not_there(),
            e => Self::Store(e),
        }
    }
}

pub(crate) fn not_there() -> PurchaseError {
    PurchaseError::Authority(AuthorityError::NotAuthorised)
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

/// The one form a name or number is compared in (decision 1.5): Unicode NFKC, one case,
/// letters and digits only. `None` when nothing is left, which counts as no name or number.
/// Case goes up and then down, so "ß" meets "SS" and the Turkish dotless i meets "i". Letters of
/// another script that only look alike stay different.
pub fn normal_form(text: &str) -> Option<String> {
    let folded: String = text
        .nfkc()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect();
    let kept: String = folded.nfkc().filter(|c| c.is_alphanumeric()).collect();
    (!kept.is_empty()).then_some(kept)
}

/// Typed text: trimmed, bounded, no control or invisible characters, and refused when the
/// redaction gate reads it as a credential, as an order's text is (decision 5.1).
pub(crate) fn typed(
    raw: &str,
    max: usize,
    field: &'static str,
    lines: bool,
) -> Result<String, PurchaseError> {
    if raw
        .chars()
        .any(|c| !(lines && matches!(c, '\n' | '\t')) && is_unsafe_char(c))
    {
        return Err(PurchaseError::Invalid(field));
    }
    let text = raw.trim();
    if text.chars().count() > max {
        return Err(PurchaseError::Invalid(field));
    }
    if fathom_ingest::redact::looks_like_credential_bare(text) {
        return Err(PurchaseError::LooksSecret(field));
    }
    Ok(text.to_string())
}

/// `YYYY-MM-DD` naming a day there is, or empty.
pub(crate) fn iso_date(raw: &str, field: &'static str) -> Result<String, PurchaseError> {
    let date = typed(raw, 10, field, false)?;
    let is_day = || {
        let b = date.as_bytes();
        let shaped = b.len() == 10
            && b.iter().enumerate().all(|(i, c)| match i {
                4 | 7 => *c == b'-',
                _ => c.is_ascii_digit(),
            });
        if !shaped {
            return false;
        }
        let number = |from: usize, to: usize| date[from..to].parse::<u32>().unwrap_or(0);
        let (year, month, day) = (number(0, 4), number(5, 7), number(8, 10));
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => 28 + u32::from(leap),
            _ => 0,
        };
        year > 0 && (1..=days).contains(&day)
    };
    if date.is_empty() || is_day() {
        Ok(date)
    } else {
        Err(PurchaseError::Invalid(field))
    }
}

pub(crate) fn supplier_name(raw: &str) -> Result<String, PurchaseError> {
    let name = typed(raw, 120, "supplier's name", false)?;
    // Punctuation alone counts as no name.
    if normal_form(&name).is_none() {
        return Err(PurchaseError::Invalid("supplier's name"));
    }
    Ok(name)
}

/// The purchase's own words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Header {
    /// Empty for none.
    pub po_number: String,
    pub deliver_to: String,
    /// One contact line, which may be left empty (decision 5.4).
    pub contact: String,
    /// `YYYY-MM-DD`, or empty.
    pub ordered_on: String,
    /// `YYYY-MM-DD`, or empty.
    pub due_on: String,
    /// The supplier's number for the order.
    pub supplier_order: String,
    pub reference: String,
}

/// The sealed header: what [`Header`] holds and, on a purchase started from a slip that no
/// supplier is joined to yet, the supplier's name as typed (decision 1.2).
fn header_body(header: &Header, typed_name: &str) -> Json {
    let mut body = header.body();
    if let (false, Json::Obj(m)) = (typed_name.is_empty(), &mut body) {
        m.insert("supplierName".to_string(), text(typed_name));
    }
    body
}

impl Header {
    fn cleaned(&self) -> Result<Header, PurchaseError> {
        // A PO number of punctuation alone is kept as typed; it has no hash, so it counts as
        // no number (`fact_hash`).
        Ok(Header {
            po_number: typed(&self.po_number, 64, "PO number", false)?,
            deliver_to: typed(&self.deliver_to, 200, "deliver-to place", false)?,
            contact: typed(&self.contact, 200, "contact line", false)?,
            ordered_on: iso_date(&self.ordered_on, "order date")?,
            due_on: iso_date(&self.due_on, "due date")?,
            supplier_order: typed(&self.supplier_order, 64, "supplier's order number", false)?,
            reference: typed(&self.reference, 120, "reference", false)?,
        })
    }

    fn body(&self) -> Json {
        object(vec![
            ("contact", text(&self.contact)),
            ("deliverTo", text(&self.deliver_to)),
            ("dueOn", text(&self.due_on)),
            ("orderedOn", text(&self.ordered_on)),
            ("po", text(&self.po_number)),
            ("reference", text(&self.reference)),
            ("supplierOrder", text(&self.supplier_order)),
        ])
    }
}

/// A line's own words, and how many are ordered. No price: prices are rows of their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineText {
    pub part: String,
    pub model: String,
    pub description: String,
    pub quantity: i64,
    pub use_at: String,
    pub note: String,
    /// The supplier's own number for the line, as printed; numbers have gaps.
    pub number: String,
    /// Empty, `new`, `refurbished` or `used`.
    pub condition: String,
}

/// What a line's `condition` may say.
const CONDITIONS: [&str; 4] = ["", "new", "refurbished", "used"];

impl LineText {
    fn cleaned(&self) -> Result<LineText, PurchaseError> {
        if !(1..=MAX_QUANTITY).contains(&self.quantity) {
            return Err(PurchaseError::Invalid("quantity"));
        }
        self.cleaned_words()
    }

    /// The words alone. A line a slip started has no ordered quantity: it is 0.
    pub(crate) fn cleaned_words(&self) -> Result<LineText, PurchaseError> {
        let line = LineText {
            part: typed(&self.part, 80, "part number", false)?,
            model: typed(&self.model, 80, "model", false)?,
            description: typed(&self.description, 200, "description", false)?,
            quantity: self.quantity,
            use_at: typed(&self.use_at, 120, "use-at place", false)?,
            note: typed(&self.note, 500, "note", true)?,
            number: typed(&self.number, 20, "line number", false)?,
            condition: typed(&self.condition, 20, "condition", false)?,
        };
        if !CONDITIONS.contains(&line.condition.as_str()) {
            return Err(PurchaseError::Invalid("condition"));
        }
        if line.part.is_empty() && line.model.is_empty() && line.description.is_empty() {
            return Err(PurchaseError::Invalid(
                "line (it needs a part number, model or description)",
            ));
        }
        Ok(line)
    }

    pub(crate) fn body(&self) -> Json {
        object(vec![
            ("condition", text(&self.condition)),
            ("description", text(&self.description)),
            ("model", text(&self.model)),
            ("note", text(&self.note)),
            ("number", text(&self.number)),
            ("part", text(&self.part)),
            ("quantity", Json::Int(self.quantity)),
            ("useAt", text(&self.use_at)),
        ])
    }
}

/// A price for one of a line's items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Price {
    /// A decimal number as text: up to 12 digits, then up to 4 after the point.
    pub amount: String,
    /// Three capital letters.
    pub currency: String,
}

impl Price {
    fn checked(&self) -> Result<(), PurchaseError> {
        let digits = |s: &str, max: usize| {
            !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit())
        };
        let amount_ok = match self.amount.split_once('.') {
            None => digits(&self.amount, 12),
            Some((whole, part)) => digits(whole, 12) && digits(part, 4),
        };
        if !amount_ok {
            return Err(PurchaseError::Invalid("amount"));
        }
        if self.currency.len() != 3 || !self.currency.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(PurchaseError::Invalid("currency"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Closed,
    Voided,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Open => "open",
            State::Closed => "closed",
            State::Voided => "voided",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Supplier {
    pub id: String,
    pub name: String,
    pub version: i64,
}

impl Supplier {
    pub fn to_json(&self) -> Json {
        object(vec![
            ("id", text(&self.id)),
            ("name", text(&self.name)),
            ("version", Json::Int(self.version)),
        ])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupplierRef {
    pub id: String,
    pub name: String,
}

fn supplier_json(s: &Option<SupplierRef>) -> Json {
    s.as_ref().map_or(Json::Null, |s| {
        object(vec![("id", text(&s.id)), ("name", text(&s.name))])
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiverLine {
    pub id: String,
    /// `quantity` is 0 when a slip started the line and nobody has said how many were ordered.
    pub text: LineText,
    /// Units on slips that are not voided.
    pub received: i64,
    /// What the newest such slip for this line printed as back-ordered.
    pub backorder: Option<i64>,
}

impl ReceiverLine {
    fn fields(&self) -> BTreeMap<String, Json> {
        let Json::Obj(mut m) = self.text.body() else {
            unreachable!("a line's body is an object")
        };
        m.insert("id".to_string(), text(&self.id));
        // Owed is worked out, never stored (decision 1.3); below zero is more than ordered.
        let ordered = (self.text.quantity > 0).then_some(self.text.quantity);
        let owed = ordered.map(|q| q - self.received);
        if ordered.is_none() {
            m.insert("quantity".to_string(), Json::Null);
        }
        m.insert("received".to_string(), Json::Int(self.received));
        m.insert("owed".to_string(), owed.map_or(Json::Null, Json::Int));
        m.insert(
            "backorder".to_string(),
            self.backorder.map_or(Json::Null, Json::Int),
        );
        let differs = matches!((self.backorder, owed), (Some(b), Some(o)) if b != o.max(0));
        m.insert("backorderDiffers".to_string(), Json::Bool(differs));
        m
    }
}

/// A purchase as someone with Receive alone is answered. It has no price field to forget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiverPurchase {
    pub id: String,
    /// Moves with what every level sees, and with nothing on the price side.
    pub version: i64,
    pub state: State,
    pub supplier: Option<SupplierRef>,
    /// The supplier's name as typed, while a slip-started purchase has no supplier.
    pub typed_supplier: Option<String>,
    pub header: Header,
    pub lines: Vec<ReceiverLine>,
    pub slips: Vec<SlipSummary>,
    /// Files of kind `slip`, and no other (decision 3.4).
    pub files: Vec<FileInfo>,
    pub created_by: String,
    pub created_at: i64,
    pub updated_by: String,
    pub updated_at: i64,
}

impl ReceiverPurchase {
    fn fields(&self) -> BTreeMap<String, Json> {
        let Json::Obj(mut m) = self.header.body() else {
            unreachable!("a header's body is an object")
        };
        // The stored body says `po`; the answer says `poNumber`.
        let po = m.remove("po").unwrap_or(Json::Null);
        m.insert("poNumber".to_string(), po);
        m.insert("id".to_string(), text(&self.id));
        m.insert("version".to_string(), Json::Int(self.version));
        m.insert("state".to_string(), text(self.state.as_str()));
        m.insert("supplier".to_string(), supplier_json(&self.supplier));
        m.insert(
            "typedSupplier".to_string(),
            self.typed_supplier.as_deref().map_or(Json::Null, text),
        );
        m.insert(
            "slips".to_string(),
            Json::Arr(self.slips.iter().map(SlipSummary::to_json).collect()),
        );
        m.insert(
            "files".to_string(),
            Json::Arr(self.files.iter().map(FileInfo::to_json).collect()),
        );
        m.insert(
            "lines".to_string(),
            Json::Arr(self.lines.iter().map(|l| Json::Obj(l.fields())).collect()),
        );
        m.insert("createdBy".to_string(), text(&self.created_by));
        m.insert("createdAt".to_string(), Json::Int(self.created_at));
        m.insert("updatedBy".to_string(), text(&self.updated_by));
        m.insert("updatedAt".to_string(), Json::Int(self.updated_at));
        m
    }
}

/// A line's current price, and who set it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetPrice {
    pub price: Price,
    pub by: String,
    pub at: i64,
}

/// A purchase as someone with Read or Edit is answered: the receiver's, and the price side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FullPurchase {
    pub seen: ReceiverPurchase,
    pub price_version: i64,
    pub priced_by: Option<String>,
    pub priced_at: Option<i64>,
    /// By line id.
    pub prices: BTreeMap<String, SetPrice>,
    /// Every file, each with its kind. Answered in place of the receiver's list.
    pub files: Vec<FullFile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PurchaseView {
    Receiver(ReceiverPurchase),
    Full(FullPurchase),
}

impl PurchaseView {
    pub fn seen(&self) -> &ReceiverPurchase {
        match self {
            Self::Receiver(p) => p,
            Self::Full(p) => &p.seen,
        }
    }

    pub fn to_json(&self) -> Json {
        match self {
            Self::Receiver(p) => Json::Obj(p.fields()),
            Self::Full(p) => {
                let mut m = p.seen.fields();
                let lines = p
                    .seen
                    .lines
                    .iter()
                    .map(|l| {
                        let mut line = l.fields();
                        let price = p.prices.get(&l.id).map_or(Json::Null, |s| {
                            object(vec![
                                ("amount", text(&s.price.amount)),
                                ("at", Json::Int(s.at)),
                                ("by", text(&s.by)),
                                ("currency", text(&s.price.currency)),
                            ])
                        });
                        line.insert("price".to_string(), price);
                        Json::Obj(line)
                    })
                    .collect();
                m.insert("lines".to_string(), Json::Arr(lines));
                m.insert(
                    "files".to_string(),
                    Json::Arr(p.files.iter().map(FullFile::to_json).collect()),
                );
                m.insert("priceVersion".to_string(), Json::Int(p.price_version));
                m.insert(
                    "pricedBy".to_string(),
                    p.priced_by.as_deref().map_or(Json::Null, text),
                );
                m.insert(
                    "pricedAt".to_string(),
                    p.priced_at.map_or(Json::Null, Json::Int),
                );
                Json::Obj(m)
            }
        }
    }
}

/// The newest slip that is not voided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastSlip {
    /// When it was recorded.
    pub at: i64,
    /// `YYYY-MM-DD` as typed, or empty.
    pub received_on: String,
}

/// One purchase in the list, as someone with Receive alone is answered. It has no total to
/// forget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub id: String,
    pub version: i64,
    pub state: State,
    pub supplier: Option<SupplierRef>,
    pub typed_supplier: Option<String>,
    pub po_number: String,
    /// `YYYY-MM-DD`, or empty.
    pub due_on: String,
    pub lines: i64,
    /// The lines' use-at places, each once, in line order.
    pub use_at: Vec<String>,
    /// Still to come over the lines with an ordered quantity; `None` when no line has one.
    pub owed: Option<i64>,
    pub last_slip: Option<LastSlip>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Summary {
    fn fields(&self) -> BTreeMap<String, Json> {
        let last = self.last_slip.as_ref().map_or(Json::Null, |s| {
            object(vec![
                ("at", Json::Int(s.at)),
                ("receivedOn", text(&s.received_on)),
            ])
        });
        [
            ("createdAt", Json::Int(self.created_at)),
            ("dueOn", text(&self.due_on)),
            ("id", text(&self.id)),
            ("lastSlip", last),
            ("lines", Json::Int(self.lines)),
            ("owed", self.owed.map_or(Json::Null, Json::Int)),
            ("poNumber", text(&self.po_number)),
            ("state", text(self.state.as_str())),
            ("supplier", supplier_json(&self.supplier)),
            (
                "typedSupplier",
                self.typed_supplier.as_deref().map_or(Json::Null, text),
            ),
            ("updatedAt", Json::Int(self.updated_at)),
            (
                "useAt",
                Json::Arr(self.use_at.iter().map(|p| text(p)).collect()),
            ),
            ("version", Json::Int(self.version)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }
}

/// One purchase in the list for Read and Edit: the receiver's, and what was ordered comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FullSummary {
    pub seen: Summary,
    /// Ordered quantities at their prices. `None` when that is not known: nothing ordered, an
    /// ordered line with no price, or two currencies.
    pub total: Option<Price>,
}

/// The list, in one of the two types (decision 3.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PurchaseList {
    Receiver(Vec<Summary>),
    Full(Vec<FullSummary>),
}

impl PurchaseList {
    pub fn to_json(&self) -> Json {
        Json::Arr(match self {
            Self::Receiver(all) => all.iter().map(|p| Json::Obj(p.fields())).collect(),
            Self::Full(all) => all
                .iter()
                .map(|p| {
                    let mut m = p.seen.fields();
                    let total = p.total.as_ref().map_or(Json::Null, |t| {
                        object(vec![
                            ("amount", text(&t.amount)),
                            ("currency", text(&t.currency)),
                        ])
                    });
                    m.insert("total".to_string(), total);
                    Json::Obj(m)
                })
                .collect(),
        })
    }
}

/// A checked amount in ten-thousandths.
fn amount_units(amount: &str) -> Option<i128> {
    let (whole, part) = amount.split_once('.').unwrap_or((amount, ""));
    format!("{whole}{part:0<4}").parse().ok()
}

/// What the ordered quantities of `lines` come to at `prices`.
fn total_of(lines: &[(String, LineText)], prices: &BTreeMap<String, SetPrice>) -> Option<Price> {
    let mut sum: i128 = 0;
    let mut currency: Option<&str> = None;
    for (id, line) in lines.iter().filter(|(_, l)| l.quantity > 0) {
        let price = &prices.get(id)?.price;
        if *currency.get_or_insert(&price.currency) != price.currency {
            return None;
        }
        sum += amount_units(&price.amount)? * i128::from(line.quantity);
    }
    let currency = currency?.to_string();
    let amount = format!("{}.{:04}", sum / 10_000, sum % 10_000);
    Some(Price {
        amount: amount
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string(),
        currency,
    })
}

/// An answer, with the level the caller was found to hold.
#[derive(Clone, Debug)]
pub struct Answer<T> {
    pub levels: BTreeSet<Level>,
    pub body: T,
}

pub(crate) fn answer<T>(access: &Access, body: T) -> Answer<T> {
    Answer {
        levels: access.levels.clone(),
        body,
    }
}

pub(crate) fn text(s: &str) -> Json {
    Json::Str(s.to_string())
}

pub(crate) fn object(fields: Vec<(&str, Json)>) -> Json {
    Json::Obj(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Sealing and hashing
// ---------------------------------------------------------------------------

pub(crate) fn tenant(auth: &Authority<'_>) -> String {
    auth.ctx.tenant().to_string()
}

pub(crate) fn actor(auth: &Authority<'_>) -> String {
    auth.ctx.actor().to_string()
}

fn index_key(auth: &Authority<'_>) -> Key32 {
    derived_key(auth, INDEX_LABEL)
}

/// A key derived from the tenant key under `label`.
pub(crate) fn derived_key(auth: &Authority<'_>, label: &[u8]) -> Key32 {
    let mut info = label.to_vec();
    info.extend_from_slice(tenant(auth).as_bytes());
    crypto::hkdf_expand(&auth.tenant_key.key, &info)
}

/// The keyed hash of one fact, or `None` when its form is empty.
pub(crate) fn fact_hash(auth: &Authority<'_>, fact: &[u8], value: &str) -> Option<Vec<u8>> {
    let normal = normal_form(value)?;
    let mut message = Vec::new();
    crypto::lp(&mut message, fact);
    crypto::lp(&mut message, normal.as_bytes());
    Some(crypto::mac(index_key(auth).expose(), &message).to_vec())
}

pub(crate) fn supplier_hash(auth: &Authority<'_>, name: &str) -> Option<Vec<u8>> {
    fact_hash(auth, b"supplier-name", name)
}

fn po_hash(auth: &Authority<'_>, po: &str) -> Option<Vec<u8>> {
    fact_hash(auth, b"po-number", po)
}

/// What the chain holds of a reason for recording a number that is already there. The reason
/// is typed text, so it is sealed with its slips and never put on the chain.
pub(crate) fn anyway_digest(auth: &Authority<'_>, reason: &str) -> String {
    let key = derived_key(auth, ANYWAY_LABEL);
    crypto::hex(&crypto::mac(key.expose(), reason.as_bytes()))
}

fn supplier_aad(tenant: &str, id: &str, revision: i64, by: &str, epoch: i32) -> Vec<u8> {
    let revision = revision.to_string();
    org_sealed::aad(
        AAD_SUPPLIER,
        &[
            tenant.as_bytes(),
            id.as_bytes(),
            revision.as_bytes(),
            by.as_bytes(),
        ],
        epoch,
    )
}

/// Bound to the supplier and the state too, so neither can be moved under the body.
fn header_aad(
    tenant: &str,
    id: &str,
    supplier: &str,
    state: State,
    revision: i64,
    by: &str,
    epoch: i32,
) -> Vec<u8> {
    let revision = revision.to_string();
    org_sealed::aad(
        AAD_HEADER,
        &[
            tenant.as_bytes(),
            id.as_bytes(),
            supplier.as_bytes(),
            state.as_str().as_bytes(),
            revision.as_bytes(),
            by.as_bytes(),
        ],
        epoch,
    )
}

/// For a line and for a price, each under its own label.
fn line_aad(
    label: &[u8],
    tenant: &str,
    purchase: &str,
    line: &str,
    revision: i64,
    by: &str,
    epoch: i32,
) -> Vec<u8> {
    let revision = revision.to_string();
    org_sealed::aad(
        label,
        &[
            tenant.as_bytes(),
            purchase.as_bytes(),
            line.as_bytes(),
            revision.as_bytes(),
            by.as_bytes(),
        ],
        epoch,
    )
}

pub(crate) async fn seal(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    body: &Json,
    aad: impl Fn(i32) -> Vec<u8>,
) -> Result<Sealed, PurchaseError> {
    Ok(org_sealed::seal_under(tx, auth, OrgKey::Purchases, body, aad).await?)
}

pub(crate) fn corrupt(what: &'static str) -> PurchaseError {
    PurchaseError::Store(DesignError::Corrupt(what))
}

pub(crate) fn str_of(m: &mut BTreeMap<String, Json>, key: &str) -> Result<String, PurchaseError> {
    match m.remove(key) {
        Some(Json::Str(s)) => Ok(s),
        _ => Err(corrupt("purchase body")),
    }
}

/// Opens purchase rows, fetching each key epoch once.
pub(crate) struct Opener<'a> {
    inner: org_sealed::Opener<'a>,
}

impl<'a> Opener<'a> {
    pub(crate) fn new(auth: &'a Authority<'a>) -> Self {
        Opener {
            inner: org_sealed::Opener::under(auth, OrgKey::Purchases),
        }
    }

    pub(crate) async fn open(
        &mut self,
        tx: &Transaction<'_>,
        epoch: i32,
        nonce: &[u8],
        ciphertext: &[u8],
        aad: &[u8],
    ) -> Result<BTreeMap<String, Json>, PurchaseError> {
        match self
            .inner
            .open(tx, epoch, nonce, ciphertext, aad, "purchase body")
            .await?
        {
            Json::Obj(m) => Ok(m),
            _ => Err(corrupt("purchase body")),
        }
    }
}

/// One entry on the organisation's chain: ids and who, never a value (decision 6).
pub(crate) async fn record(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    of: &[(&str, &str)],
) -> Result<(), PurchaseError> {
    record_as(tx, auth, EntryType::PurchaseChanged, of).await
}

/// [`record`] under the action word given.
pub(crate) async fn record_as(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    entry_type: EntryType,
    of: &[(&str, &str)],
) -> Result<(), PurchaseError> {
    let mut fields: Vec<(&str, Json)> = of.iter().map(|(k, v)| (*k, text(v))).collect();
    fields.push(("actor", text(&actor(auth))));
    chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        entry_type,
        &entry_metadata(entry_type, &fields),
    )
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Suppliers
// ---------------------------------------------------------------------------

const SUPPLIER_COLUMNS: &str = "id, version, revision, created_by, key_epoch, nonce, ciphertext";

async fn open_supplier(
    tx: &Transaction<'_>,
    tenant: &str,
    opener: &mut Opener<'_>,
    row: &tokio_postgres::Row,
) -> Result<Supplier, PurchaseError> {
    let id: String = row.get(0);
    let by: String = row.get(3);
    let (revision, epoch): (i64, i32) = (row.get(2), row.get(4));
    let nonce: Vec<u8> = row.get(5);
    let ciphertext: Vec<u8> = row.get(6);
    let aad = supplier_aad(tenant, &id, revision, &by, epoch);
    let mut body = opener.open(tx, epoch, &nonce, &ciphertext, &aad).await?;
    Ok(Supplier {
        name: str_of(&mut body, "name")?,
        version: row.get(1),
        id,
    })
}

/// Every supplier of the organisation, by id.
async fn all_suppliers(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<Vec<Supplier>, PurchaseError> {
    let tenant = tenant(auth);
    let rows = tx
        .query(
            &format!(
                "SELECT {SUPPLIER_COLUMNS} FROM purchase_suppliers \
                  WHERE organisation_id = $1 ORDER BY id"
            ),
            &[&tenant],
        )
        .await?;
    let mut opener = Opener::new(auth);
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(open_supplier(tx, &tenant, &mut opener, row).await?);
    }
    Ok(out)
}

/// Refuse a name another supplier already has, in the one form. Under the list lock.
async fn supplier_is_free(
    tx: &Transaction<'_>,
    tenant: &str,
    hash: &Option<Vec<u8>>,
    but: &str,
) -> Result<(), PurchaseError> {
    let Some(hash) = hash else { return Ok(()) };
    match tx
        .query_opt(
            "SELECT id FROM purchase_suppliers \
              WHERE organisation_id = $1 AND name_hash = $2 AND id <> $3",
            &[&tenant, hash, &but],
        )
        .await?
    {
        None => Ok(()),
        Some(row) => Err(PurchaseError::Clash {
            what: Clash::Supplier,
            id: row.get(0),
        }),
    }
}

pub async fn list_suppliers(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<Answer<Vec<Supplier>>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::See).await?;
    let suppliers = all_suppliers(tx, auth).await?;
    Ok(answer(&access, suppliers))
}

pub async fn create_supplier(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    name: &str,
) -> Result<Answer<Supplier>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Edit).await?;
    let (tenant, by) = (tenant(auth), actor(auth));
    let name = supplier_name(name)?;
    org_sealed::lock_list(tx, LIST, &tenant).await?;
    let hash = supplier_hash(auth, &name);
    supplier_is_free(tx, &tenant, &hash, "").await?;
    let id = ids::new_ulid().to_string();
    let body = object(vec![("name", text(&name))]);
    let sealed = seal(tx, auth, &body, |e| supplier_aad(&tenant, &id, 1, &by, e)).await?;
    tx.execute(
        "INSERT INTO purchase_suppliers \
             (organisation_id, id, name_hash, created_by, updated_by, key_epoch, nonce, ciphertext) \
         VALUES ($1, $2, $3, $4, $4, $5, $6, $7)",
        &[
            &tenant,
            &id,
            &hash,
            &by,
            &sealed.epoch,
            &sealed.nonce,
            &sealed.ciphertext,
        ],
    )
    .await?;
    record(tx, auth, &[("supplier", &id)]).await?;
    Ok(answer(
        &access,
        Supplier {
            id,
            name,
            version: 1,
        },
    ))
}

pub async fn rename_supplier(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    supplier: &str,
    if_version: i64,
    name: &str,
) -> Result<Answer<Supplier>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Edit).await?;
    let (tenant, by) = (tenant(auth), actor(auth));
    let name = supplier_name(name)?;
    org_sealed::lock_list(tx, LIST, &tenant).await?;
    let row = tx
        .query_opt(
            "SELECT version, revision, created_by, name_hash FROM purchase_suppliers \
              WHERE organisation_id = $1 AND id = $2 FOR UPDATE",
            &[&tenant, &supplier],
        )
        .await?
        .ok_or_else(not_there)?;
    let (version, revision): (i64, i64) = (row.get(0), row.get(1));
    let created_by: String = row.get(2);
    if version != if_version {
        return Err(PurchaseError::Changed { current: version });
    }
    let hash = supplier_hash(auth, &name);
    supplier_is_free(tx, &tenant, &hash, supplier).await?;
    // Its slips now carry another name (decision 8.4). Creating a supplier moves no slip.
    let was: Option<Vec<u8>> = row.get(3);
    if let (Some(new), true) = (&hash, hash != was) {
        purchase_slips::refuse_renamed(tx, auth, supplier, new).await?;
    }
    let body = object(vec![("name", text(&name))]);
    let sealed = seal(tx, auth, &body, |e| {
        supplier_aad(&tenant, supplier, revision + 1, &created_by, e)
    })
    .await?;
    tx.execute(
        "UPDATE purchase_suppliers \
            SET name_hash = $3, version = version + 1, revision = revision + 1, \
                updated_by = $4, updated_at = now(), key_epoch = $5, nonce = $6, ciphertext = $7 \
          WHERE organisation_id = $1 AND id = $2",
        &[
            &tenant,
            &supplier,
            &hash,
            &by,
            &sealed.epoch,
            &sealed.nonce,
            &sealed.ciphertext,
        ],
    )
    .await?;
    record(tx, auth, &[("supplier", supplier)]).await?;
    Ok(answer(
        &access,
        Supplier {
            id: supplier.to_string(),
            name,
            version: version + 1,
        },
    ))
}

// ---------------------------------------------------------------------------
// Reading purchases
// ---------------------------------------------------------------------------

const PURCHASE_COLUMNS: &str = "id, supplier_id, version, revision, \
     closed_at IS NOT NULL, voided_at IS NOT NULL, created_by, \
     extract(epoch from created_at)::bigint, updated_by, \
     extract(epoch from updated_at)::bigint, price_version, price_by, \
     extract(epoch from price_at)::bigint, key_epoch, nonce, ciphertext, typed_name_hash";

/// A purchase's plain columns and its sealed header.
pub(crate) struct Row {
    pub(crate) id: String,
    pub(crate) supplier: Option<String>,
    pub(crate) version: i64,
    revision: i64,
    pub(crate) state: State,
    pub(crate) created_by: String,
    created_at: i64,
    updated_by: String,
    updated_at: i64,
    price_version: i64,
    priced_by: Option<String>,
    priced_at: Option<i64>,
    epoch: i32,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
    typed_name_hash: Option<Vec<u8>>,
}

impl Row {
    fn read(row: &tokio_postgres::Row) -> Row {
        let (closed, voided): (bool, bool) = (row.get(4), row.get(5));
        Row {
            id: row.get(0),
            supplier: row.get(1),
            version: row.get(2),
            revision: row.get(3),
            state: if voided {
                State::Voided
            } else if closed {
                State::Closed
            } else {
                State::Open
            },
            created_by: row.get(6),
            created_at: row.get(7),
            updated_by: row.get(8),
            updated_at: row.get(9),
            price_version: row.get(10),
            priced_by: row.get(11),
            priced_at: row.get(12),
            epoch: row.get(13),
            nonce: row.get(14),
            ciphertext: row.get(15),
            typed_name_hash: row.get(16),
        }
    }

    /// The keyed hash of the supplier's name its slips are compared by: the supplier's, or the
    /// one typed (decision 1.5).
    pub(crate) async fn name_hash(
        &self,
        tx: &Transaction<'_>,
        tenant: &str,
    ) -> Result<Option<Vec<u8>>, PurchaseError> {
        match &self.supplier {
            None => Ok(self.typed_name_hash.clone()),
            Some(id) => supplier_name_hash(tx, tenant, id).await,
        }
    }

    /// The sealed header, and the supplier's name as typed (empty once one is joined).
    pub(crate) async fn words(
        &self,
        tx: &Transaction<'_>,
        tenant: &str,
        opener: &mut Opener<'_>,
    ) -> Result<(Header, String), PurchaseError> {
        let aad = header_aad(
            tenant,
            &self.id,
            self.supplier.as_deref().unwrap_or(""),
            self.state,
            self.revision,
            &self.created_by,
            self.epoch,
        );
        let mut body = opener
            .open(tx, self.epoch, &self.nonce, &self.ciphertext, &aad)
            .await?;
        let typed_name = match body.remove("supplierName") {
            Some(Json::Str(name)) => name,
            None => String::new(),
            _ => return Err(corrupt("purchase body")),
        };
        let header = Header {
            po_number: str_of(&mut body, "po")?,
            deliver_to: str_of(&mut body, "deliverTo")?,
            contact: str_of(&mut body, "contact")?,
            ordered_on: str_of(&mut body, "orderedOn")?,
            due_on: str_of(&mut body, "dueOn")?,
            supplier_order: str_of(&mut body, "supplierOrder")?,
            reference: str_of(&mut body, "reference")?,
        };
        Ok((header, typed_name))
    }
}

async fn supplier_name_hash(
    tx: &Transaction<'_>,
    tenant: &str,
    supplier: &str,
) -> Result<Option<Vec<u8>>, PurchaseError> {
    Ok(tx
        .query_opt(
            "SELECT name_hash FROM purchase_suppliers WHERE organisation_id = $1 AND id = $2",
            &[&tenant, &supplier],
        )
        .await?
        .ok_or_else(not_there)?
        .get(0))
}

/// One purchase row; `lock` holds it to the end of the transaction.
pub(crate) async fn purchase_row(
    tx: &Transaction<'_>,
    tenant: &str,
    id: &str,
    lock: bool,
) -> Result<Row, PurchaseError> {
    let lock = if lock { " FOR UPDATE" } else { "" };
    tx.query_opt(
        &format!(
            "SELECT {PURCHASE_COLUMNS} FROM purchases \
              WHERE organisation_id = $1 AND id = $2{lock}"
        ),
        &[&tenant, &id],
    )
    .await?
    .map(|r| Row::read(&r))
    .ok_or_else(not_there)
}

/// Lines by purchase, each purchase's in order: those of one, or of every one.
async fn line_rows(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: Option<&str>,
    opener: &mut Opener<'_>,
) -> Result<BTreeMap<String, Vec<(String, LineText)>>, PurchaseError> {
    let tenant = tenant(auth);
    let rows = tx
        .query(
            "SELECT id, revision, created_by, key_epoch, nonce, ciphertext, purchase_id \
               FROM purchase_lines \
              WHERE organisation_id = $1 AND ($2::text IS NULL OR purchase_id = $2) \
              ORDER BY created_at, id",
            &[&tenant, &purchase],
        )
        .await?;
    let mut out: BTreeMap<String, Vec<(String, LineText)>> = BTreeMap::new();
    for l in &rows {
        let id: String = l.get(0);
        let on: String = l.get(6);
        let (revision, epoch): (i64, i32) = (l.get(1), l.get(3));
        let by: String = l.get(2);
        let nonce: Vec<u8> = l.get(4);
        let ciphertext: Vec<u8> = l.get(5);
        let aad = line_aad(AAD_LINE, &tenant, &on, &id, revision, &by, epoch);
        let body = opener.open(tx, epoch, &nonce, &ciphertext, &aad).await?;
        out.entry(on).or_default().push((id, read_line(body)?));
    }
    Ok(out)
}

/// The receiver's side of a purchase: everything but the price side, which it never reads.
async fn receiver_side(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    row: &Row,
) -> Result<ReceiverPurchase, PurchaseError> {
    let tenant = tenant(auth);
    let mut opener = Opener::new(auth);
    let (header, typed_name) = row.words(tx, &tenant, &mut opener).await?;
    let slips = purchase_slips::summaries(tx, auth, &row.id).await?;
    let tally = purchase_slips::tally(tx, auth, &row.id, &slips).await?;
    let supplier = match &row.supplier {
        None => None,
        Some(id) => {
            let found = tx
                .query_opt(
                    &format!(
                        "SELECT {SUPPLIER_COLUMNS} FROM purchase_suppliers \
                          WHERE organisation_id = $1 AND id = $2"
                    ),
                    &[&tenant, id],
                )
                .await?
                .ok_or_else(|| corrupt("purchase's supplier"))?;
            let s = open_supplier(tx, &tenant, &mut opener, &found).await?;
            Some(SupplierRef {
                id: s.id,
                name: s.name,
            })
        }
    };
    let lines = line_rows(tx, auth, Some(&row.id), &mut opener)
        .await?
        .remove(&row.id)
        .unwrap_or_default()
        .into_iter()
        .map(|(id, text)| {
            let (received, backorder) = tally.get(&id).copied().unwrap_or((0, None));
            ReceiverLine {
                received,
                backorder,
                id,
                text,
            }
        })
        .collect();
    Ok(ReceiverPurchase {
        id: row.id.clone(),
        version: row.version,
        state: row.state,
        supplier,
        typed_supplier: (!typed_name.is_empty()).then_some(typed_name),
        header,
        lines,
        slips,
        files: purchase_files::slip_files(tx, auth, &row.id).await?,
        created_by: row.created_by.clone(),
        created_at: row.created_at,
        updated_by: row.updated_by.clone(),
        updated_at: row.updated_at,
    })
}

/// Each line's newest price, of one purchase or of every one. Called only for a caller who
/// sees prices.
async fn price_side(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: Option<&str>,
) -> Result<BTreeMap<String, SetPrice>, PurchaseError> {
    let tenant = tenant(auth);
    let rows = tx
        .query(
            "SELECT DISTINCT ON (line_id) line_id, revision, created_by, key_epoch, nonce, \
                    ciphertext, extract(epoch from created_at)::bigint, purchase_id \
               FROM purchase_prices \
              WHERE organisation_id = $1 AND ($2::text IS NULL OR purchase_id = $2) \
              ORDER BY line_id, revision DESC",
            &[&tenant, &purchase],
        )
        .await?;
    let mut opener = Opener::new(auth);
    let mut out = BTreeMap::new();
    for p in &rows {
        let line: String = p.get(0);
        let on: String = p.get(7);
        let (revision, epoch): (i64, i32) = (p.get(1), p.get(3));
        let by: String = p.get(2);
        let nonce: Vec<u8> = p.get(4);
        let ciphertext: Vec<u8> = p.get(5);
        let aad = line_aad(AAD_PRICE, &tenant, &on, &line, revision, &by, epoch);
        let mut body = opener.open(tx, epoch, &nonce, &ciphertext, &aad).await?;
        let price = Price {
            amount: str_of(&mut body, "amount")?.trim_end().to_string(),
            currency: str_of(&mut body, "currency")?,
        };
        out.insert(
            line,
            SetPrice {
                price,
                by,
                at: p.get(6),
            },
        );
    }
    Ok(out)
}

/// The answer this caller gets for `purchase`: the one place that chooses between the two.
pub(crate) async fn view(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    access: &Access,
    purchase: &str,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let row = purchase_row(tx, &tenant(auth), purchase, false).await?;
    let seen = receiver_side(tx, auth, &row).await?;
    let body = if access.sees_prices() {
        PurchaseView::Full(FullPurchase {
            seen,
            price_version: row.price_version,
            priced_by: row.priced_by.clone(),
            priced_at: row.priced_at,
            prices: price_side(tx, auth, Some(&row.id)).await?,
            files: purchase_files::every_file(tx, auth, &row.id).await?,
        })
    } else {
        PurchaseView::Receiver(seen)
    };
    Ok(answer(access, body))
}

pub async fn read(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::See).await?;
    view(tx, auth, &access, purchase).await
}

/// Every purchase, newest first. Prices are opened, for the totals, only for a caller who
/// sees them.
pub async fn list(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<Answer<PurchaseList>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::See).await?;
    let tenant = tenant(auth);
    let rows = tx
        .query(
            &format!(
                "SELECT {PURCHASE_COLUMNS} FROM purchases \
                  WHERE organisation_id = $1 ORDER BY created_at DESC, id DESC"
            ),
            &[&tenant],
        )
        .await?;
    let names: BTreeMap<String, String> = all_suppliers(tx, auth)
        .await?
        .into_iter()
        .map(|s| (s.id, s.name))
        .collect();
    let mut opener = Opener::new(auth);
    let mut lines = line_rows(tx, auth, None, &mut opener).await?;
    let received = purchase_slips::received_by_line(tx, &tenant).await?;
    let mut last = purchase_slips::last_slips(tx, auth).await?;
    let prices = match access.sees_prices() {
        true => Some(price_side(tx, auth, None).await?),
        false => None,
    };
    let mut seen = Vec::with_capacity(rows.len());
    let mut totals = Vec::with_capacity(rows.len());
    for r in &rows {
        let row = Row::read(r);
        let (header, typed_name) = row.words(tx, &tenant, &mut opener).await?;
        let lines = lines.remove(&row.id).unwrap_or_default();
        totals.push(prices.as_ref().and_then(|p| total_of(&lines, p)));
        let mut use_at: Vec<String> = Vec::new();
        let mut owed = None;
        for (id, line) in &lines {
            if !line.use_at.is_empty() && !use_at.contains(&line.use_at) {
                use_at.push(line.use_at.clone());
            }
            if line.quantity > 0 {
                let came = received.get(id).copied().unwrap_or(0);
                *owed.get_or_insert(0) += (line.quantity - came).max(0);
            }
        }
        seen.push(Summary {
            typed_supplier: (!typed_name.is_empty()).then_some(typed_name),
            supplier: row.supplier.as_ref().map(|id| SupplierRef {
                id: id.clone(),
                name: names.get(id).cloned().unwrap_or_default(),
            }),
            po_number: header.po_number,
            due_on: header.due_on,
            lines: lines.len() as i64,
            use_at,
            owed,
            last_slip: last.remove(&row.id),
            id: row.id,
            version: row.version,
            state: row.state,
            created_at: row.created_at,
            updated_at: row.updated_at,
        });
    }
    let body = if prices.is_some() {
        PurchaseList::Full(
            seen.into_iter()
                .zip(totals)
                .map(|(seen, total)| FullSummary { seen, total })
                .collect(),
        )
    } else {
        PurchaseList::Receiver(seen)
    };
    Ok(answer(&access, body))
}

/// The name of someone in the organisation now, or empty for anyone who has left it.
pub(crate) async fn member_name(
    tx: &Transaction<'_>,
    tenant: &str,
    account: &str,
) -> Result<String, PurchaseError> {
    Ok(tx
        .query_opt(
            "SELECT a.display_name FROM accounts a \
               JOIN memberships m ON m.account_id = a.id AND m.organisation_id = $1 \
              WHERE a.id = $2",
            &[&tenant, &account],
        )
        .await?
        .map_or_else(String::new, |r| r.get(0)))
}

/// The supplier's name as the purchase has it: the supplier's, or the one typed.
pub(crate) async fn supplier_called(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    row: &Row,
) -> Result<String, PurchaseError> {
    let tenant = tenant(auth);
    let mut opener = Opener::new(auth);
    match &row.supplier {
        None => Ok(row.words(tx, &tenant, &mut opener).await?.1),
        Some(id) => {
            let found = tx
                .query_opt(
                    &format!(
                        "SELECT {SUPPLIER_COLUMNS} FROM purchase_suppliers \
                          WHERE organisation_id = $1 AND id = $2"
                    ),
                    &[&tenant, id],
                )
                .await?
                .ok_or_else(|| corrupt("purchase's supplier"))?;
            Ok(open_supplier(tx, &tenant, &mut opener, &found).await?.name)
        }
    }
}

// ---------------------------------------------------------------------------
// Writing purchases
// ---------------------------------------------------------------------------

async fn supplier_exists(
    tx: &Transaction<'_>,
    tenant: &str,
    supplier: &str,
) -> Result<(), PurchaseError> {
    tx.query_opt(
        "SELECT 1 FROM purchase_suppliers WHERE organisation_id = $1 AND id = $2",
        &[&tenant, &supplier],
    )
    .await?
    .map(|_| ())
    .ok_or_else(not_there)
}

/// Refuse a PO number another purchase from this supplier holds. Under the list lock.
async fn po_is_free(
    tx: &Transaction<'_>,
    tenant: &str,
    supplier: &str,
    hash: &Option<Vec<u8>>,
    but: &str,
) -> Result<(), PurchaseError> {
    let Some(hash) = hash else { return Ok(()) };
    match tx
        .query_opt(
            "SELECT id FROM purchases \
              WHERE organisation_id = $1 AND supplier_id = $2 AND po_hash = $3 AND id <> $4 \
                AND voided_at IS NULL",
            &[&tenant, &supplier, hash, &but],
        )
        .await?
    {
        None => Ok(()),
        Some(row) => Err(PurchaseError::Clash {
            what: Clash::PoNumber,
            id: row.get(0),
        }),
    }
}

pub async fn create(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    supplier: &str,
    header: &Header,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Edit).await?;
    let (tenant, by) = (tenant(auth), actor(auth));
    let header = header.cleaned()?;
    org_sealed::lock_list(tx, LIST, &tenant).await?;
    supplier_exists(tx, &tenant, supplier).await?;
    let hash = po_hash(auth, &header.po_number);
    po_is_free(tx, &tenant, supplier, &hash, "").await?;
    let id = ids::new_ulid().to_string();
    let sealed = seal(tx, auth, &header_body(&header, ""), |e| {
        header_aad(&tenant, &id, supplier, State::Open, 1, &by, e)
    })
    .await?;
    tx.execute(
        "INSERT INTO purchases \
             (organisation_id, id, supplier_id, po_hash, created_by, updated_by, key_epoch, \
              nonce, ciphertext) \
         VALUES ($1, $2, $3, $4, $5, $5, $6, $7, $8)",
        &[
            &tenant,
            &id,
            &supplier,
            &hash,
            &by,
            &sealed.epoch,
            &sealed.nonce,
            &sealed.ciphertext,
        ],
    )
    .await?;
    record(tx, auth, &[("purchase", &id), ("supplier", supplier)]).await?;
    view(tx, auth, &access, &id).await
}

/// A purchase started from a slip (decision 1.2): no supplier, the name as typed, and the
/// slip's lines in their order. The caller holds the list lock and has checked access and the
/// waiting caps. Answers the purchase's id and the lines'.
pub(crate) async fn insert_started(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    typed_name: &str,
    lines: &[LineText],
) -> Result<(String, Vec<String>), PurchaseError> {
    let (tenant, by) = (tenant(auth), actor(auth));
    let header = Header::default();
    let id = ids::new_ulid().to_string();
    let hash = supplier_hash(auth, typed_name);
    let sealed = seal(tx, auth, &header_body(&header, typed_name), |e| {
        header_aad(&tenant, &id, "", State::Open, 1, &by, e)
    })
    .await?;
    tx.execute(
        "INSERT INTO purchases \
             (organisation_id, id, typed_name_hash, created_by, updated_by, key_epoch, nonce, \
              ciphertext, from_slip) \
         VALUES ($1, $2, $3, $4, $4, $5, $6, $7, true)",
        &[
            &tenant,
            &id,
            &hash,
            &by,
            &sealed.epoch,
            &sealed.nonce,
            &sealed.ciphertext,
        ],
    )
    .await?;
    let line_ids = insert_lines(tx, auth, &id, lines).await?;
    Ok((id, line_ids))
}

/// Lines as a slip prints them: no ordered quantity and no price (decision 1.2). Answers their
/// ids, in order. The caller has checked access and the line cap, under the purchase's lock.
pub(crate) async fn insert_lines(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    lines: &[LineText],
) -> Result<Vec<String>, PurchaseError> {
    let (tenant, by) = (tenant(auth), actor(auth));
    let line_ids: Vec<String> = lines.iter().map(|_| ids::new_ulid().to_string()).collect();
    let bodies: Vec<Json> = lines.iter().map(LineText::body).collect();
    let sealed = org_sealed::seal_many_purchases(tx, auth, &bodies, |i, e| {
        line_aad(AAD_LINE, &tenant, purchase, &line_ids[i], 1, &by, e)
    })
    .await?;
    for (line, sealed) in line_ids.iter().zip(&sealed) {
        // The clock, so the lines list in the slip's order.
        tx.execute(
            "INSERT INTO purchase_lines \
                 (organisation_id, id, purchase_id, created_by, created_at, updated_by, \
                  key_epoch, nonce, ciphertext) \
             VALUES ($1, $2, $3, $4, clock_timestamp(), $4, $5, $6, $7)",
            &[
                &tenant,
                line,
                &purchase,
                &by,
                &sealed.epoch,
                &sealed.nonce,
                &sealed.ciphertext,
            ],
        )
        .await?;
    }
    Ok(line_ids)
}

/// One line's words.
pub(crate) async fn line_words(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    line: &str,
    opener: &mut Opener<'_>,
) -> Result<LineText, PurchaseError> {
    let tenant = tenant(auth);
    let l = tx
        .query_opt(
            "SELECT revision, created_by, key_epoch, nonce, ciphertext FROM purchase_lines \
              WHERE organisation_id = $1 AND purchase_id = $2 AND id = $3",
            &[&tenant, &purchase, &line],
        )
        .await?
        .ok_or_else(not_there)?;
    let (revision, epoch): (i64, i32) = (l.get(0), l.get(2));
    let by: String = l.get(1);
    let nonce: Vec<u8> = l.get(3);
    let ciphertext: Vec<u8> = l.get(4);
    let aad = line_aad(AAD_LINE, &tenant, purchase, line, revision, &by, epoch);
    let body = opener.open(tx, epoch, &nonce, &ciphertext, &aad).await?;
    read_line(body)
}

fn read_line(mut body: BTreeMap<String, Json>) -> Result<LineText, PurchaseError> {
    let quantity = match body.remove("quantity") {
        Some(Json::Int(n)) => n,
        _ => return Err(corrupt("purchase line")),
    };
    Ok(LineText {
        part: str_of(&mut body, "part")?,
        model: str_of(&mut body, "model")?,
        description: str_of(&mut body, "description")?,
        quantity,
        use_at: str_of(&mut body, "useAt")?,
        note: str_of(&mut body, "note")?,
        number: str_of(&mut body, "number")?,
        condition: str_of(&mut body, "condition")?,
    })
}

/// The row locked, at the version the caller saw.
pub(crate) async fn locked_at(
    tx: &Transaction<'_>,
    tenant: &str,
    purchase: &str,
    if_version: i64,
) -> Result<Row, PurchaseError> {
    let row = purchase_row(tx, tenant, purchase, true).await?;
    if row.version != if_version {
        return Err(PurchaseError::Changed {
            current: row.version,
        });
    }
    Ok(row)
}

pub(crate) const VOIDED: &str = "this purchase is voided";

/// Write the header again, sealed for the supplier and state given, and move the version.
/// `typed_name` is empty when there is a supplier.
#[allow(clippy::too_many_arguments)]
async fn rewrite(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    row: &Row,
    header: &Header,
    supplier: Option<&str>,
    typed_name: &str,
    hash: &Option<Vec<u8>>,
    state: State,
) -> Result<(), PurchaseError> {
    let (tenant, by) = (tenant(auth), actor(auth));
    let revision = row.revision + 1;
    let typed_name_hash = match supplier {
        Some(_) => None,
        None => supplier_hash(auth, typed_name),
    };
    let sealed = seal(tx, auth, &header_body(header, typed_name), |e| {
        header_aad(
            &tenant,
            &row.id,
            supplier.unwrap_or(""),
            state,
            revision,
            &row.created_by,
            e,
        )
    })
    .await?;
    // A void keeps who closed it, and a reopened purchase loses that.
    let (close, reopen, void) = (
        state == State::Closed && row.state != State::Closed,
        state == State::Open,
        state == State::Voided && row.state != State::Voided,
    );
    tx.execute(
        "UPDATE purchases \
            SET supplier_id = $3, po_hash = $4, version = version + 1, revision = $5, \
                updated_by = $6, updated_at = now(), key_epoch = $7, nonce = $8, \
                ciphertext = $9, \
                closed_by = CASE WHEN $10 THEN $6 WHEN $11 THEN NULL ELSE closed_by END, \
                closed_at = CASE WHEN $10 THEN now() WHEN $11 THEN NULL ELSE closed_at END, \
                voided_by = CASE WHEN $12 THEN $6 ELSE voided_by END, \
                voided_at = CASE WHEN $12 THEN clock_timestamp() ELSE voided_at END, \
                typed_name_hash = $13 \
          WHERE organisation_id = $1 AND id = $2",
        &[
            &tenant,
            &row.id,
            &supplier,
            hash,
            &revision,
            &by,
            &sealed.epoch,
            &sealed.nonce,
            &sealed.ciphertext,
            &close,
            &reopen,
            &void,
            &typed_name_hash,
        ],
    )
    .await?;
    Ok(())
}

/// Change a purchase's supplier and words. On a voided purchase only the contact line can be
/// emptied (decision 9.3).
pub async fn change(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    if_version: i64,
    supplier: &str,
    header: &Header,
    reason: &str,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Edit).await?;
    let tenant = tenant(auth);
    let header = header.cleaned()?;
    // Why a slip number that is already there is kept anyway (decisions 8.2 and 8.4).
    let reason = typed(reason, 200, "reason", false)?;
    org_sealed::lock_list(tx, LIST, &tenant).await?;
    let row = locked_at(tx, &tenant, purchase, if_version).await?;
    supplier_exists(tx, &tenant, supplier).await?;
    let hash = po_hash(auth, &header.po_number);
    let mut digest = None;
    if row.state == State::Voided {
        let (was, _) = row.words(tx, &tenant, &mut Opener::new(auth)).await?;
        let emptied = Header {
            contact: String::new(),
            ..was
        };
        if header != emptied || row.supplier.as_deref() != Some(supplier) {
            return Err(PurchaseError::State(VOIDED));
        }
    } else {
        po_is_free(tx, &tenant, supplier, &hash, purchase).await?;
        // Joining a supplier moves this purchase's slips under its name (decision 8.4).
        if row.supplier.as_deref() != Some(supplier) {
            let was = row.name_hash(tx, &tenant).await?;
            let new = supplier_name_hash(tx, &tenant, supplier).await?;
            if let (Some(new), true) = (&new, new != was) {
                if purchase_slips::refuse_joined(tx, auth, purchase, new, &reason).await? {
                    digest = Some(anyway_digest(auth, &reason));
                }
            }
        }
    }
    rewrite(
        tx,
        auth,
        &row,
        &header,
        Some(supplier),
        "",
        &hash,
        row.state,
    )
    .await?;
    let mut of = vec![("purchase", purchase), ("supplier", supplier)];
    of.extend(digest.as_deref().map(|d| ("reasonDigest", d)));
    record(tx, auth, &of).await?;
    view(tx, auth, &access, purchase).await
}

/// Close, reopen or void.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Close,
    Reopen,
    Void,
}

pub async fn turn(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    if_version: i64,
    turn: Turn,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Edit).await?;
    let tenant = tenant(auth);
    // A void ends offers and claims, so it takes their Unsorted entries first, then the list
    // (decisions 7.3 and 8.5). Closing blocks nothing and touches no unit.
    let units = Units::Purchase(purchase);
    let offers = match turn {
        Turn::Void => {
            let offers = purchase_slips::lock_offers(tx, &tenant, units).await?;
            org_sealed::lock_list(tx, LIST, &tenant).await?;
            Some(offers)
        }
        Turn::Close | Turn::Reopen => None,
    };
    let row = locked_at(tx, &tenant, purchase, if_version).await?;
    let to = match (turn, row.state) {
        (_, State::Voided) => return Err(PurchaseError::State(VOIDED)),
        (Turn::Close, State::Open) => State::Closed,
        (Turn::Reopen, State::Closed) => State::Open,
        (Turn::Void, _) => State::Voided,
        (Turn::Close, _) => return Err(PurchaseError::State("this purchase is already closed")),
        (Turn::Reopen, _) => return Err(PurchaseError::State("this purchase is not closed")),
    };
    if let Some(offers) = &offers {
        purchase_slips::refuse_held(tx, &tenant, units, offers).await?;
    }
    let (header, typed_name) = row.words(tx, &tenant, &mut Opener::new(auth)).await?;
    let hash = po_hash(auth, &header.po_number);
    rewrite(
        tx,
        auth,
        &row,
        &header,
        row.supplier.as_deref(),
        &typed_name,
        &hash,
        to,
    )
    .await?;
    record(tx, auth, &[("purchase", purchase)]).await?;
    if let Some(offers) = &offers {
        purchase_slips::release(tx, auth, units, offers).await?;
    }
    view(tx, auth, &access, purchase).await
}

// ---------------------------------------------------------------------------
// Lines and prices
// ---------------------------------------------------------------------------

/// Move the side every level sees.
pub(crate) async fn touch(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
) -> Result<(), PurchaseError> {
    tx.execute(
        "UPDATE purchases SET version = version + 1, updated_by = $3, updated_at = now() \
          WHERE organisation_id = $1 AND id = $2",
        &[&tenant(auth), &purchase, &actor(auth)],
    )
    .await?;
    Ok(())
}

/// Move the price side, which a receiver never sees (decision 3.3).
pub(crate) async fn touch_prices(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
) -> Result<(), PurchaseError> {
    tx.execute(
        "UPDATE purchases SET price_version = price_version + 1, price_by = $3, \
                price_at = now() \
          WHERE organisation_id = $1 AND id = $2",
        &[&tenant(auth), &purchase, &actor(auth)],
    )
    .await?;
    Ok(())
}

pub async fn add_line(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    if_version: i64,
    line: &LineText,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Edit).await?;
    let (tenant, by) = (tenant(auth), actor(auth));
    let line = line.cleaned()?;
    let row = locked_at(tx, &tenant, purchase, if_version).await?;
    match row.state {
        State::Open => {}
        State::Closed => return Err(PurchaseError::State("this purchase is closed")),
        State::Voided => return Err(PurchaseError::State(VOIDED)),
    }
    // Counted under the purchase's lock (decision 1.7).
    let held: i64 = tx
        .query_one(
            "SELECT count(*) FROM purchase_lines \
              WHERE organisation_id = $1 AND purchase_id = $2",
            &[&tenant, &purchase],
        )
        .await?
        .get(0);
    if held >= MAX_LINES {
        return Err(PurchaseError::Full("a purchase takes up to 500 lines"));
    }
    let id = ids::new_ulid().to_string();
    let sealed = seal(tx, auth, &line.body(), |e| {
        line_aad(AAD_LINE, &tenant, purchase, &id, 1, &by, e)
    })
    .await?;
    tx.execute(
        "INSERT INTO purchase_lines \
             (organisation_id, id, purchase_id, created_by, updated_by, key_epoch, nonce, \
              ciphertext) \
         VALUES ($1, $2, $3, $4, $4, $5, $6, $7)",
        &[
            &tenant,
            &id,
            &purchase,
            &by,
            &sealed.epoch,
            &sealed.nonce,
            &sealed.ciphertext,
        ],
    )
    .await?;
    touch(tx, auth, purchase).await?;
    record(tx, auth, &[("purchase", purchase), ("line", &id)]).await?;
    view(tx, auth, &access, purchase).await
}

pub async fn change_line(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    line_id: &str,
    if_version: i64,
    line: &LineText,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Edit).await?;
    let (tenant, by) = (tenant(auth), actor(auth));
    let line = line.cleaned()?;
    let row = locked_at(tx, &tenant, purchase, if_version).await?;
    if row.state == State::Voided {
        return Err(PurchaseError::State(VOIDED));
    }
    let held = tx
        .query_opt(
            "SELECT revision, created_by FROM purchase_lines \
              WHERE organisation_id = $1 AND purchase_id = $2 AND id = $3",
            &[&tenant, &purchase, &line_id],
        )
        .await?
        .ok_or_else(not_there)?;
    let revision: i64 = held.get::<_, i64>(0) + 1;
    let created_by: String = held.get(1);
    let sealed = seal(tx, auth, &line.body(), |e| {
        line_aad(
            AAD_LINE,
            &tenant,
            purchase,
            line_id,
            revision,
            &created_by,
            e,
        )
    })
    .await?;
    tx.execute(
        "UPDATE purchase_lines \
            SET revision = $3, updated_by = $4, updated_at = now(), key_epoch = $5, nonce = $6, \
                ciphertext = $7 \
          WHERE organisation_id = $1 AND id = $2",
        &[
            &tenant,
            &line_id,
            &revision,
            &by,
            &sealed.epoch,
            &sealed.nonce,
            &sealed.ciphertext,
        ],
    )
    .await?;
    touch(tx, auth, purchase).await?;
    record(tx, auth, &[("purchase", purchase), ("line", line_id)]).await?;
    view(tx, auth, &access, purchase).await
}

/// Set a line's price: a new row, the older ones kept. Moves the price side only (3.3).
pub async fn set_price(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    line_id: &str,
    if_price_version: i64,
    price: &Price,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Edit).await?;
    let (tenant, by) = (tenant(auth), actor(auth));
    price.checked()?;
    let row = purchase_row(tx, &tenant, purchase, true).await?;
    if row.price_version != if_price_version {
        return Err(PurchaseError::Changed {
            current: row.price_version,
        });
    }
    if row.state == State::Voided {
        return Err(PurchaseError::State(VOIDED));
    }
    tx.query_opt(
        "SELECT 1 FROM purchase_lines \
          WHERE organisation_id = $1 AND purchase_id = $2 AND id = $3",
        &[&tenant, &purchase, &line_id],
    )
    .await?
    .ok_or_else(not_there)?;
    let revision: i64 = tx
        .query_one(
            "SELECT coalesce(max(revision), 0) + 1 FROM purchase_prices \
              WHERE organisation_id = $1 AND line_id = $2",
            &[&tenant, &line_id],
        )
        .await?
        .get(0);
    let amount = format!("{:<AMOUNT_WIDTH$}", price.amount);
    let body = object(vec![
        ("amount", text(&amount)),
        ("currency", text(&price.currency)),
    ]);
    let sealed = seal(tx, auth, &body, |e| {
        line_aad(AAD_PRICE, &tenant, purchase, line_id, revision, &by, e)
    })
    .await?;
    tx.execute(
        "INSERT INTO purchase_prices \
             (organisation_id, purchase_id, line_id, revision, created_by, key_epoch, nonce, \
              ciphertext) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        &[
            &tenant,
            &purchase,
            &line_id,
            &revision,
            &by,
            &sealed.epoch,
            &sealed.nonce,
            &sealed.ciphertext,
        ],
    )
    .await?;
    touch_prices(tx, auth, purchase).await?;
    record(tx, auth, &[("purchase", purchase), ("line", line_id)]).await?;
    view(tx, auth, &access, purchase).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_form_for_a_name_or_number() {
        let ps = Some("ps104".to_string());
        for spelling in ["PS-104", "ps 104", " Ps.104 ", "\u{ff30}\u{ff33}-104"] {
            assert_eq!(normal_form(spelling), ps, "{spelling:?}");
        }
        assert_eq!(normal_form("Stra\u{df}e"), normal_form("STRASSE"));
        assert_eq!(normal_form("Caf\u{e9}"), normal_form("CAFE\u{301}"));
        // Case folds after NFKC: "㎒" becomes "MHz" first.
        assert_eq!(normal_form("5\u{3392}"), normal_form("5 mhz"));
        // Turkish: dotless i and dotted capital I both meet a plain i.
        assert_eq!(normal_form("I\u{15f}\u{131}k"), normal_form("I\u{15e}IK"));
        assert_eq!(normal_form("\u{130}zmir"), normal_form("izmir"));
        // A Cyrillic Er only looks like a P: not caught, and the screen still shows both.
        assert_ne!(normal_form("\u{420}S-104"), normal_form("PS-104"));
        assert_ne!(normal_form("PS-104"), normal_form("PS-105"));
        assert_eq!(normal_form("--/ ."), None);
        assert_eq!(normal_form(""), None);
    }

    // Made-up values at the lengths and shapes suppliers use (decision 5.2).
    #[test]
    fn supplier_numbers_and_parts_are_not_read_as_credentials() {
        for value in [
            "PS-104",
            "PO-2026-000417",
            "4500098231",
            "PO/26/12/00931-REV2",
            "MU-48P-4X-BASE",
            "MU9300L-48T-4G-A",
            "QX-SFP-10G-LR-S=",
            "900-41077-002",
            "ZZQ2449X0AB",
            "FNX26320G7Q2",
            "Made Up Supplies (North) Ltd",
            "48-port access switch for the rear rack",
        ] {
            assert!(typed(value, 200, "value", false).is_ok(), "{value}");
        }
    }

    #[test]
    fn a_password_beside_the_words_people_write_with_it_is_refused_and_not_echoed() {
        for value in [
            "password Harbour-Winter-2026!",
            "login admin / pw Harbour2026!",
            "enable secret Harbour2026!",
            "password Qx7!mb2L",
        ] {
            let refused = typed(value, 200, "note", true).expect_err(value);
            assert!(matches!(refused, PurchaseError::LooksSecret("note")));
            assert!(!format!("{refused} {refused:?}").contains("Harbour"));
        }
    }

    #[test]
    fn an_amount_is_a_plain_decimal_and_a_currency_three_capitals() {
        let price = |amount: &str, currency: &str| {
            Price {
                amount: amount.to_string(),
                currency: currency.to_string(),
            }
            .checked()
            .is_ok()
        };
        assert!(price("0", "AUD") && price("1234.5", "EUR") && price("999999999999.9999", "USD"));
        for amount in ["", ".5", "5.", "-1", "1,000", "1.23456", "1e3", "1.2.3"] {
            assert!(!price(amount, "AUD"), "{amount}");
        }
        for currency in ["", "au", "aud", "AUDX", "A$D"] {
            assert!(!price("1", currency), "{currency}");
        }
    }
}
