//! Where a received unit goes (ADR-0111 decision 7): claims, offers to a design's Unsorted,
//! putting a unit back, and what a unit says about itself. The check every design write runs,
//! and the placing it does, is [`crate::purchase_placing`].
//!
//! - **A claim** ([`claim`]) is a person, a design and a node id the server makes, for 15
//!   minutes. It changes neither the home nor the offer. The id goes in `purchase_node_ids` and
//!   stays there.
//! - **An offer** ([`offer`]) is an Unsorted entry holding part, model and serial. An entry acts
//!   on its unit only while the unit names it.
//! - **A home** is taken away only by [`put_back`], and never while its node is live.
//! - What someone with Draw alone is told here names no supplier, PO, slip number or price.
//!
//! Lock order (decision 7.3): the design, Unsorted entries by id, the Unsorted list, purchases
//! by id, the organisation's chain, and last the content key's write count (which a chain entry
//! takes too, so an act that seals an entry takes the chain's lock first).

use std::collections::{BTreeMap, BTreeSet};

use deadpool_postgres::Transaction;
use fathom_canon::Json;
use fathom_graph::NodeId;

use crate::authority::Capability;
use crate::chain::EntryType;
use crate::chains;
use crate::corrections::{design_scope, require_design};
use crate::counts;
use crate::crypto;
use crate::designs::{self, DesignError};
use crate::grants::{self, Authority};
use crate::heads::HeadStore;
use crate::ids;
use crate::org_sealed;
use crate::purchase_access::{self, Access, Need};
use crate::purchase_grants::Level;
use crate::purchase_slips;
use crate::purchases::{
    self, actor, answer, corrupt, not_there, object, tenant, text, Answer, PurchaseError,
};
use crate::repo::DesignId;
use crate::unsorted;

/// A claim runs this long (7.2).
pub const CLAIM_MINUTES: i32 = 15;
/// Units claimed, released or offered in one call.
pub const MAX_PER_CALL: usize = 100;
/// Claims one person may make in 24 hours, released and lapsed ones included.
pub const MAX_DAY_CLAIMS: i64 = 10_000;
/// Designs opened to answer one slip (7.1).
pub const MAX_DESIGNS_OPENED: usize = 10;

const AAD_PUT_BACK: &[u8] = b"fathom/purchase/put-back/v1";
/// The HKDF label of the key a put back's reason is digested under, for the chain.
const PUT_BACK_LABEL: &[u8] = b"fathom purchases put back 1|";

const MOVED: &str = "something changed while this was being done; try again";
const PLACED: &str = "it is placed already";
const NOT_TO_PLACE: &str = "it is not there to place";
const OFFERED: &str = "it is offered to a design's Unsorted";
const YOURS: &str = "you are placing it already";
const THEIRS: &str = "someone else is placing it";

// ---------------------------------------------------------------------------
// What is asked and answered
// ---------------------------------------------------------------------------

/// What a claim is made for: a unit, or the Unsorted entry it is offered to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimFrom {
    Unit(String),
    Entry(String),
}

impl ClaimFrom {
    fn field(&self) -> (&'static str, &str) {
        match self {
            ClaimFrom::Unit(id) => ("unit", id),
            ClaimFrom::Entry(id) => ("entry", id),
        }
    }
}

/// What the node will be: a spare or part in a store, or the box of a device placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeChoice {
    StockItem,
    Chassis,
}

impl NodeChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            NodeChoice::StockItem => "stock-item",
            NodeChoice::Chassis => "chassis",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "stock-item" => Some(NodeChoice::StockItem),
            "chassis" => Some(NodeChoice::Chassis),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ClaimItem {
    pub from: ClaimFrom,
    pub kind: NodeChoice,
}

/// A claim made: the node id the placing change must use, and when the claim ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub from: ClaimFrom,
    pub node: String,
    pub until: i64,
}

impl Claim {
    pub fn to_json(&self) -> Json {
        let (key, id) = self.from.field();
        object(vec![
            (key, text(id)),
            ("node", text(&self.node)),
            ("until", Json::Int(self.until)),
        ])
    }
}

/// A unit or an entry that was refused, and why. Fixed words only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedUnit {
    pub from: ClaimFrom,
    pub why: &'static str,
}

impl RefusedUnit {
    pub fn to_json(&self) -> Json {
        let (key, id) = self.from.field();
        object(vec![(key, text(id)), ("why", text(self.why))])
    }
}

/// What a unit says (7.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Where {
    #[default]
    Waiting,
    Unsorted,
    /// It has a home. To someone who cannot read the design this is all that is said.
    Placed,
    /// It has a home whose node is not live: no longer in the design.
    Gone,
}

impl Where {
    pub fn as_str(self) -> &'static str {
        match self {
            Where::Waiting => "waiting",
            Where::Unsorted => "unsorted",
            Where::Placed => "placed",
            Where::Gone => "gone",
        }
    }
}

/// Where a unit is, as one reader is told it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Placement {
    pub state: Where,
    /// The design it is in or offered to, only for a reader of that design (7.6).
    pub design: Option<String>,
    /// Its home node, only for a reader of the design.
    pub node: Option<String>,
    /// The entry it is offered to, only for a reader of the design.
    pub entry: Option<String>,
    /// Whether the design was opened to see that the node is live.
    pub checked: bool,
    pub claim_until: Option<i64>,
    pub claim_mine: bool,
    /// This reader placed it, so with Receive they may put it back (decision 2.1).
    pub placed_mine: bool,
}

impl Placement {
    pub(crate) fn fields(&self, m: &mut BTreeMap<String, Json>) {
        let maybe = |s: &Option<String>| s.as_deref().map_or(Json::Null, text);
        m.insert("state".into(), text(self.state.as_str()));
        m.insert("design".into(), maybe(&self.design));
        m.insert("node".into(), maybe(&self.node));
        m.insert("entry".into(), maybe(&self.entry));
        m.insert("checked".into(), Json::Bool(self.checked));
        m.insert(
            "claimUntil".into(),
            self.claim_until.map_or(Json::Null, Json::Int),
        );
        m.insert("claimMine".into(), Json::Bool(self.claim_mine));
        m.insert("placedMine".into(), Json::Bool(self.placed_mine));
    }
}

/// One unit and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitWhere {
    pub id: String,
    pub place: Placement,
}

impl UnitWhere {
    pub fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), text(&self.id));
        self.place.fields(&mut m);
        Json::Obj(m)
    }
}

/// A waiting entry made from a unit, as its design lists it: nothing of the purchase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferView {
    pub entry: String,
    pub part: String,
    pub model: String,
    pub serial: String,
    pub added_by: String,
    pub added_by_name: String,
    pub created_ms: i64,
    /// No unit names it: it can only be discarded.
    pub stale: bool,
    pub claim_until: Option<i64>,
    pub claim_mine: bool,
}

impl OfferView {
    pub fn to_json(&self) -> Json {
        object(vec![
            ("addedBy", text(&self.added_by)),
            ("addedByName", text(&self.added_by_name)),
            ("claimUntil", self.claim_until.map_or(Json::Null, Json::Int)),
            ("claimMine", Json::Bool(self.claim_mine)),
            ("createdAt", Json::Int(self.created_ms)),
            ("entry", text(&self.entry)),
            ("model", text(&self.model)),
            ("part", text(&self.part)),
            ("serial", text(&self.serial)),
            ("stale", Json::Bool(self.stale)),
        ])
    }
}

/// Which purchase a node came from. No price.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameFrom {
    pub purchase: String,
    pub slip: String,
    pub unit: String,
    pub supplier: String,
    pub po_number: String,
    pub slip_number: String,
    pub received_by: String,
    pub received_by_name: String,
    pub received_at: i64,
}

impl CameFrom {
    pub fn to_json(&self) -> Json {
        object(vec![
            ("poNumber", text(&self.po_number)),
            ("purchase", text(&self.purchase)),
            ("receivedAt", Json::Int(self.received_at)),
            ("receivedBy", text(&self.received_by)),
            ("receivedByName", text(&self.received_by_name)),
            ("slip", text(&self.slip)),
            ("slipNumber", text(&self.slip_number)),
            ("supplier", text(&self.supplier)),
            ("unit", text(&self.unit)),
        ])
    }
}

// ---------------------------------------------------------------------------
// Shared reading and locking
// ---------------------------------------------------------------------------

fn ulid(raw: &str) -> Result<String, PurchaseError> {
    fathom_id::Ulid::decode(raw)
        .map(|u| u.to_string())
        .map_err(|_| not_there())
}

/// A list of distinct ids, 1 to [`MAX_PER_CALL`] of them.
fn distinct(raw: &[String]) -> Result<Vec<String>, PurchaseError> {
    if raw.is_empty() || raw.len() > MAX_PER_CALL {
        return Err(PurchaseError::Invalid("list of units"));
    }
    let mut seen = BTreeSet::new();
    raw.iter()
        .map(|r| {
            let id = ulid(r)?;
            if seen.insert(id.clone()) {
                Ok(id)
            } else {
                Err(PurchaseError::Invalid("list of units"))
            }
        })
        .collect()
}

async fn on_design(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    needed: Capability,
) -> Result<(), PurchaseError> {
    let scope = design_scope(tx, auth, design).await?;
    grants::authorise_account(tx, auth, scope, needed).await?;
    require_design(tx, auth, design).await?;
    Ok(())
}

/// The purchase of each of `units`; a unit that is not there refuses the call.
async fn purchases_of(
    tx: &Transaction<'_>,
    tenant: &str,
    units: &[String],
) -> Result<BTreeMap<String, String>, PurchaseError> {
    let found: BTreeMap<String, String> = tx
        .query(
            "SELECT id, purchase_id FROM purchase_units \
              WHERE organisation_id = $1 AND id = ANY($2)",
            &[&tenant, &units],
        )
        .await?
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    if units.iter().any(|u| !found.contains_key(u)) {
        return Err(not_there());
    }
    Ok(found)
}

/// Lock these purchases, in id order.
async fn lock_purchases(
    tx: &Transaction<'_>,
    tenant: &str,
    purchases: impl IntoIterator<Item = &String>,
) -> Result<(), PurchaseError> {
    let ids: BTreeSet<&String> = purchases.into_iter().collect();
    for id in ids {
        purchases::purchase_row(tx, tenant, id, true).await?;
    }
    Ok(())
}

/// A unit's plain columns, as they are now. Read after the purchase's lock.
struct Now {
    home: Option<String>,
    offer: Option<String>,
    /// The holder of a claim that has not run out.
    running: Option<String>,
    /// Corrected away, or on a voided slip or purchase.
    gone: bool,
}

async fn units_now(
    tx: &Transaction<'_>,
    tenant: &str,
    units: &[String],
) -> Result<BTreeMap<String, Now>, PurchaseError> {
    Ok(tx
        .query(
            "SELECT u.id, u.home_node, u.offer_entry_id, \
                    CASE WHEN u.claim_until > clock_timestamp() THEN u.claim_by END, \
                    u.removed_at IS NOT NULL OR s.voided_at IS NOT NULL \
                        OR p.voided_at IS NOT NULL \
               FROM purchase_units u \
               JOIN purchase_slips s \
                 ON s.organisation_id = u.organisation_id AND s.id = u.slip_id \
               JOIN purchases p \
                 ON p.organisation_id = u.organisation_id AND p.id = u.purchase_id \
              WHERE u.organisation_id = $1 AND u.id = ANY($2)",
            &[&tenant, &units],
        )
        .await?
        .iter()
        .map(|r| {
            (
                r.get(0),
                Now {
                    home: r.get(1),
                    offer: r.get(2),
                    running: r.get(3),
                    gone: r.get(4),
                },
            )
        })
        .collect())
}

/// Why a unit cannot be claimed or offered, apart from where it is offered.
fn unfree(now: &Now, me: &str) -> Option<&'static str> {
    if now.gone {
        Some(NOT_TO_PLACE)
    } else if now.home.is_some() {
        Some(PLACED)
    } else {
        now.running
            .as_deref()
            .map(|by| if by == me { YOURS } else { THEIRS })
    }
}

async fn record(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    of: &[(&str, &str)],
) -> Result<(), PurchaseError> {
    purchases::record_as(tx, auth, EntryType::PurchaseChanged, of).await
}

// ---------------------------------------------------------------------------
// Claims (7.2)
// ---------------------------------------------------------------------------

/// Room for `adding` more claims in this person's 24 hours, whatever they hold. An id given out is
/// kept for good, so claiming and releasing in a loop would grow the table without end. Under a
/// lock of the person's own, which only a claim takes: two designs cannot both take the last.
async fn within_day_claims(
    tx: &Transaction<'_>,
    tenant: &str,
    me: &str,
    adding: usize,
) -> Result<(), PurchaseError> {
    counts::lock_list(tx, "purchase-claims", tenant, me).await?;
    let made: i64 = tx
        .query_one(
            "SELECT count(*) FROM purchase_node_ids \
              WHERE organisation_id = $1 AND claimed_by = $2 \
                AND claimed_at > clock_timestamp() - interval '24 hours'",
            &[&tenant, &me],
        )
        .await?
        .get(0);
    if made + adding as i64 > MAX_DAY_CLAIMS {
        return Err(PurchaseError::Full(
            "you can start placing up to 10,000 items in a day",
        ));
    }
    Ok(())
}

/// Claim units for `design`, all or none. Draw on it, and Receive or Edit; for a unit offered
/// to an entry in that design, claimed by naming the entry, Draw alone.
pub async fn claim(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    items: &[ClaimItem],
) -> Result<Vec<Claim>, PurchaseError> {
    if items.is_empty() || items.len() > MAX_PER_CALL {
        return Err(PurchaseError::Invalid("list of units"));
    }
    on_design(tx, auth, design, Capability::Draw).await?;
    let (tenant, me, design_text) = (tenant(auth), actor(auth), design.to_string());
    designs::lock_design(tx, &design_text, &tenant).await?;
    if items.iter().any(|i| matches!(i.from, ClaimFrom::Unit(_))) {
        purchase_access::require(tx, auth, Need::Receive).await?;
    }
    within_day_claims(tx, &tenant, &me, items.len()).await?;

    // Entries in id order, then the units they stand for.
    let mut entries = BTreeMap::new();
    for item in items {
        if let ClaimFrom::Entry(raw) = &item.from {
            entries.insert(ulid(raw)?, String::new());
        }
    }
    for (entry, unit) in &mut entries {
        let row = tx
            .query_opt(
                "SELECT purchase_unit FROM unsorted_entries \
                  WHERE organisation_id = $1 AND id = $2 AND design_id = $3 \
                    AND state = 'waiting' AND purchase_unit IS NOT NULL FOR UPDATE",
                &[&tenant, entry, &design_text],
            )
            .await?
            .ok_or_else(not_there)?;
        *unit = row.get(0);
    }
    let mut units = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for item in items {
        let unit = match &item.from {
            ClaimFrom::Unit(raw) => ulid(raw)?,
            ClaimFrom::Entry(raw) => entries.get(&ulid(raw)?).cloned().ok_or_else(not_there)?,
        };
        if !seen.insert(unit.clone()) {
            return Err(PurchaseError::Invalid("list of units"));
        }
        units.push(unit);
    }
    let on = purchases_of(tx, &tenant, &units).await?;
    lock_purchases(tx, &tenant, on.values()).await?;

    let now = units_now(tx, &tenant, &units).await?;
    let mut refused = Vec::new();
    for (item, unit) in items.iter().zip(&units) {
        let held = now.get(unit).ok_or_else(not_there)?;
        match &item.from {
            // An entry the unit no longer names is stale: it acts on nothing.
            ClaimFrom::Entry(entry) if held.offer.as_deref() != Some(&ulid(entry)?) => {
                return Err(not_there());
            }
            _ => {}
        }
        let why = unfree(held, &me).or_else(|| {
            (matches!(item.from, ClaimFrom::Unit(_)) && held.offer.is_some()).then_some(OFFERED)
        });
        if let Some(why) = why {
            refused.push(RefusedUnit {
                from: item.from.clone(),
                why,
            });
        }
    }
    if !refused.is_empty() {
        return Err(PurchaseError::Units(refused));
    }

    let mut claims = Vec::with_capacity(items.len());
    for (item, unit) in items.iter().zip(&units) {
        let node = format!("{}:{}", item.kind.as_str(), ids::new_ulid());
        tx.execute(
            "INSERT INTO purchase_node_ids \
                 (organisation_id, node_id, design_id, unit_id, claimed_by) \
             VALUES ($1, $2, $3, $4, $5)",
            &[&tenant, &node, &design_text, unit, &me],
        )
        .await?;
        let until: i64 = tx
            .query_one(
                "UPDATE purchase_units \
                    SET claim_node = $3, claim_by = $4, \
                        claim_until = clock_timestamp() + make_interval(mins => $5) \
                  WHERE organisation_id = $1 AND id = $2 \
              RETURNING extract(epoch from claim_until)::bigint",
                &[&tenant, unit, &node, &me, &CLAIM_MINUTES],
            )
            .await?
            .get(0);
        claims.push(Claim {
            from: item.from.clone(),
            node,
            until,
        });
    }
    Ok(claims)
}

/// Release the caller's own claims on `design`. Any other id is passed over. Answers those
/// released.
pub async fn release(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    nodes: &[String],
) -> Result<Vec<String>, PurchaseError> {
    if nodes.is_empty() || nodes.len() > MAX_PER_CALL {
        return Err(PurchaseError::Invalid("list of items"));
    }
    let (tenant, me, design_text) = (tenant(auth), actor(auth), design.to_string());
    let held: Vec<(String, String, String)> = tx
        .query(
            "SELECT u.id, u.purchase_id, u.claim_node FROM purchase_units u \
               JOIN purchase_node_ids n \
                 ON n.organisation_id = u.organisation_id AND n.node_id = u.claim_node \
              WHERE u.organisation_id = $1 AND u.claim_node = ANY($2) AND u.claim_by = $3 \
                AND n.design_id = $4",
            &[&tenant, &nodes, &me, &design_text],
        )
        .await?
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();
    lock_purchases(tx, &tenant, held.iter().map(|h| &h.1)).await?;
    let mut released = Vec::with_capacity(held.len());
    for (unit, _, node) in &held {
        let cleared = tx
            .execute(
                "UPDATE purchase_units \
                    SET claim_node = NULL, claim_by = NULL, claim_until = NULL \
                  WHERE organisation_id = $1 AND id = $2 AND claim_node = $3 AND claim_by = $4",
                &[&tenant, unit, node, &me],
            )
            .await?;
        if cleared == 1 {
            released.push(node.clone());
        }
    }
    Ok(released)
}

// ---------------------------------------------------------------------------
// Offers to Unsorted (7.5)
// ---------------------------------------------------------------------------

/// Offer units to a design's Unsorted, all or none against its caps. Receive or Edit, and Read
/// on the design. Answers `(unit, entry)`.
pub async fn offer(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    units: &[String],
) -> Result<Answer<Vec<(String, String)>>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Receive).await?;
    on_design(tx, auth, design, Capability::Read).await?;
    let units = distinct(units)?;
    let (tenant, me, design_text) = (tenant(auth), actor(auth), design.to_string());
    designs::lock_design(tx, &design_text, &tenant).await?;
    unsorted::room_for_offers(tx, auth, &design_text, units.len() as i64).await?;
    let on = purchases_of(tx, &tenant, &units).await?;
    lock_purchases(tx, &tenant, on.values()).await?;

    let now = units_now(tx, &tenant, &units).await?;
    let mut refused = Vec::new();
    for unit in &units {
        let held = now.get(unit).ok_or_else(not_there)?;
        // A claim under way would not be through the entry, so it refuses too.
        let why = unfree(held, &me).or_else(|| held.offer.is_some().then_some(OFFERED));
        if let Some(why) = why {
            refused.push(RefusedUnit {
                from: ClaimFrom::Unit(unit.clone()),
                why,
            });
        }
    }
    if !refused.is_empty() {
        return Err(PurchaseError::Units(refused));
    }

    let offered = purchase_slips::offer_words(tx, auth, &units).await?;
    chains::lock_org(tx, &tenant).await?;
    let entries = unsorted::insert_offers(tx, auth, &design_text, &offered).await?;
    let mut out = Vec::with_capacity(units.len());
    for (unit, entry) in offered.iter().map(|o| &o.unit).zip(&entries) {
        tx.execute(
            "UPDATE purchase_units \
                SET offer_entry_id = $3, claim_node = NULL, claim_by = NULL, claim_until = NULL \
              WHERE organisation_id = $1 AND id = $2",
            &[&tenant, unit, entry],
        )
        .await?;
        out.push((unit.clone(), entry.clone()));
    }
    for (unit, _) in &out {
        let purchase = on.get(unit).ok_or_else(not_there)?;
        record(
            tx,
            auth,
            &[
                ("purchase", purchase),
                ("unit", unit),
                ("design", &design_text),
            ],
        )
        .await?;
    }
    Ok(answer(&access, out))
}

/// The design's waiting entries made from units: all of them with Draw, or the caller's own
/// with Read. No purchase grant is asked: the entry was sent to whoever draws there.
pub async fn offers(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<Vec<OfferView>, PurchaseError> {
    let draws = counts::reach(tx, auth, design).await?;
    let (tenant, me, design_text) = (tenant(auth), actor(auth), design.to_string());
    let entries =
        unsorted::offer_entries(tx, auth, &design_text, (!draws).then_some(me.as_str())).await?;
    let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
    let named: BTreeMap<String, (Option<String>, Option<i64>)> = tx
        .query(
            "SELECT offer_entry_id, \
                    CASE WHEN claim_until > clock_timestamp() THEN claim_by END, \
                    CASE WHEN claim_until > clock_timestamp() \
                         THEN extract(epoch from claim_until)::bigint END \
               FROM purchase_units \
              WHERE organisation_id = $1 AND offer_entry_id = ANY($2)",
            &[&tenant, &ids],
        )
        .await?
        .iter()
        .map(|r| (r.get(0), (r.get(1), r.get(2))))
        .collect();
    Ok(entries
        .into_iter()
        .map(|e| {
            let unit = named.get(&e.id);
            OfferView {
                stale: unit.is_none(),
                claim_until: unit.and_then(|u| u.1),
                claim_mine: unit.is_some_and(|u| u.0.as_deref() == Some(me.as_str())),
                entry: e.id,
                part: e.part,
                model: e.model,
                serial: e.serial,
                added_by: e.added_by,
                added_by_name: e.added_by_name,
                created_ms: e.created_ms,
            }
        })
        .collect())
}

/// Discard an entry made from a unit. Draw on the design. It ends the offer and any claim of the
/// caller's own, and is refused while someone else's claim runs. A stale entry touches no unit.
pub async fn discard(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    entry: &str,
) -> Result<(), PurchaseError> {
    on_design(tx, auth, design, Capability::Draw).await?;
    let (tenant, me, design_text) = (tenant(auth), actor(auth), design.to_string());
    let entry = ulid(entry)?;
    let row = tx
        .query_opt(
            "SELECT purchase_unit, state, version FROM unsorted_entries \
              WHERE organisation_id = $1 AND id = $2 AND design_id = $3 \
                AND purchase_unit IS NOT NULL FOR UPDATE",
            &[&tenant, &entry, &design_text],
        )
        .await?
        .ok_or(DesignError::NoSuchUnsorted)?;
    let unit: String = row.get(0);
    let state: String = row.get(1);
    if state != "waiting" {
        return Err(DesignError::UnsortedConflict {
            state,
            version: row.get(2),
        }
        .into());
    }
    let on = purchases_of(tx, &tenant, std::slice::from_ref(&unit)).await?;
    lock_purchases(tx, &tenant, on.values()).await?;
    let now = units_now(tx, &tenant, std::slice::from_ref(&unit)).await?;
    let held = now.get(&unit).ok_or_else(not_there)?;
    let named = held.offer.as_deref() == Some(entry.as_str());
    if named {
        if held.running.as_deref().is_some_and(|by| by != me) {
            return Err(PurchaseError::State(
                "someone else is placing it; it can be discarded once their claim ends",
            ));
        }
        end_offer(tx, &tenant, &unit).await?;
    }
    chains::lock_org(tx, &tenant).await?;
    unsorted::close_offered(tx, auth, &entry).await?;
    if named {
        let purchase = on.get(&unit).ok_or_else(not_there)?;
        record(
            tx,
            auth,
            &[
                ("purchase", purchase),
                ("unit", &unit),
                ("design", &design_text),
            ],
        )
        .await?;
    }
    Ok(())
}

async fn end_offer(tx: &Transaction<'_>, tenant: &str, unit: &str) -> Result<(), PurchaseError> {
    tx.execute(
        "UPDATE purchase_units \
            SET offer_entry_id = NULL, claim_node = NULL, claim_by = NULL, claim_until = NULL \
          WHERE organisation_id = $1 AND id = $2",
        &[&tenant, &unit],
    )
    .await?;
    Ok(())
}

async fn offer_of(
    tx: &Transaction<'_>,
    tenant: &str,
    purchase: &str,
    unit: &str,
) -> Result<Option<String>, PurchaseError> {
    Ok(tx
        .query_opt(
            "SELECT offer_entry_id FROM purchase_units \
              WHERE organisation_id = $1 AND purchase_id = $2 AND id = $3 \
                AND removed_at IS NULL",
            &[&tenant, &purchase, &unit],
        )
        .await?
        .ok_or_else(not_there)?
        .get(0))
}

/// Take an offer back. Edit. The entry is closed and any claim made through it ends.
pub async fn take_back(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    unit: &str,
) -> Result<Answer<UnitWhere>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Edit).await?;
    let tenant = tenant(auth);
    let entry = offer_of(tx, &tenant, purchase, unit)
        .await?
        .ok_or(PurchaseError::State("that unit is not offered"))?;
    tx.query_opt(
        "SELECT 1 FROM unsorted_entries WHERE organisation_id = $1 AND id = $2 FOR UPDATE",
        &[&tenant, &entry],
    )
    .await?;
    purchases::purchase_row(tx, &tenant, purchase, true).await?;
    if offer_of(tx, &tenant, purchase, unit).await?.as_deref() != Some(entry.as_str()) {
        return Err(PurchaseError::State(MOVED));
    }
    end_offer(tx, &tenant, unit).await?;
    chains::lock_org(tx, &tenant).await?;
    unsorted::close_offered(tx, auth, &entry).await?;
    record(tx, auth, &[("purchase", purchase), ("unit", unit)]).await?;
    one(tx, auth, &access, None, unit).await
}

// ---------------------------------------------------------------------------
// Putting back (7.4)
// ---------------------------------------------------------------------------

fn put_back_aad(
    tenant: &str,
    purchase: &str,
    id: &str,
    unit: &str,
    node: &str,
    by: &str,
    epoch: i32,
) -> Vec<u8> {
    org_sealed::aad(
        AAD_PUT_BACK,
        &[
            tenant.as_bytes(),
            purchase.as_bytes(),
            id.as_bytes(),
            unit.as_bytes(),
            node.as_bytes(),
            by.as_bytes(),
        ],
        epoch,
    )
}

/// The home node and its design, and who placed it there.
async fn home_of(
    tx: &Transaction<'_>,
    tenant: &str,
    purchase: &str,
    unit: &str,
) -> Result<Option<(String, String, String)>, PurchaseError> {
    let row = tx
        .query_opt(
            "SELECT u.home_node, n.design_id, n.claimed_by FROM purchase_units u \
               LEFT JOIN purchase_node_ids n \
                 ON n.organisation_id = u.organisation_id AND n.node_id = u.home_node \
              WHERE u.organisation_id = $1 AND u.purchase_id = $2 AND u.id = $3 \
                AND u.removed_at IS NULL",
            &[&tenant, &purchase, &unit],
        )
        .await?
        .ok_or_else(not_there)?;
    Ok(match (row.get(0), row.get(1), row.get(2)) {
        (Some(node), Some(design), Some(by)) => Some((node, design, by)),
        _ => None,
    })
}

/// Whether `node` is live in the head of `design`, which the caller may read.
async fn live_nodes(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    heads: Option<&HeadStore>,
    design: &str,
    nodes: &[&str],
) -> Result<BTreeSet<String>, PurchaseError> {
    let id: DesignId = design.parse().map_err(|_| corrupt("design id"))?;
    let scope = design_scope(tx, auth, id).await?;
    let stored = designs::read_version_in_tx(tx, auth, heads, id, scope, None).await?;
    // A graph is not `Send`: nothing is awaited while it is held.
    let graph =
        fathom_workspace::read_plain(&stored.payload).map_err(|_| corrupt("design head"))?;
    Ok(nodes
        .iter()
        .filter(|raw| {
            NodeId::parse(raw)
                .ok()
                .and_then(|id| graph.node(id))
                .is_some_and(|n| n.absent_since.is_none())
        })
        .map(|raw| raw.to_string())
        .collect())
}

/// Put a unit back to waiting, with a reason: the only way a home is taken away. Edit, or the
/// person who placed it while they hold Receive; either way someone who can read that design.
/// Refused while the home node is live. The node id is spent from then on.
pub async fn put_back(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    heads: Option<&HeadStore>,
    purchase: &str,
    unit: &str,
    reason: &str,
) -> Result<Answer<UnitWhere>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::See).await?;
    let (tenant, me) = (tenant(auth), actor(auth));
    let reason = purchases::typed(reason, 200, "reason", false)?;
    if reason.is_empty() {
        return Err(PurchaseError::Invalid("reason (say why)"));
    }
    let edits = access.levels.contains(&Level::Edit);
    let Some((node, design, placer)) = home_of(tx, &tenant, purchase, unit).await? else {
        return Err(if edits {
            PurchaseError::State("that unit is not placed")
        } else {
            not_there()
        });
    };
    if !(edits || (access.levels.contains(&Level::Receive) && placer == me)) {
        return Err(not_there());
    }
    let design_id: DesignId = design.parse().map_err(|_| corrupt("design id"))?;
    on_design(tx, auth, design_id, Capability::Read).await?;
    // The design before the purchase, so a redo cannot slip in between the look and the write.
    designs::lock_design(tx, &design, &tenant).await?;
    purchases::purchase_row(tx, &tenant, purchase, true).await?;
    match home_of(tx, &tenant, purchase, unit).await? {
        Some((now, _, _)) if now == node => {}
        _ => return Err(PurchaseError::State(MOVED)),
    }
    if !live_nodes(tx, auth, heads, &design, &[&node])
        .await?
        .is_empty()
    {
        return Err(PurchaseError::State(
            "it is still in the design; take it out there first",
        ));
    }

    let id = ids::new_ulid().to_string();
    let body = object(vec![("reason", text(&reason))]);
    let sealed = purchases::seal(tx, auth, &body, |e| {
        put_back_aad(&tenant, purchase, &id, unit, &node, &me, e)
    })
    .await?;
    tx.execute(
        "INSERT INTO purchase_put_backs \
             (organisation_id, id, unit_id, node_id, done_by, key_epoch, nonce, ciphertext) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        &[
            &tenant,
            &id,
            &unit,
            &node,
            &me,
            &sealed.epoch,
            &sealed.nonce,
            &sealed.ciphertext,
        ],
    )
    .await?;
    tx.execute(
        "UPDATE purchase_units SET home_node = NULL WHERE organisation_id = $1 AND id = $2",
        &[&tenant, &unit],
    )
    .await?;
    // The chain keeps ids, the action word and who (decision 6). The reason is text a person
    // typed, so it is kept sealed in its row and the chain holds a keyed digest of it.
    let key = purchases::derived_key(auth, PUT_BACK_LABEL);
    let digest = crypto::hex(&crypto::mac(key.expose(), reason.as_bytes()));
    record(
        tx,
        auth,
        &[
            ("purchase", purchase),
            ("unit", unit),
            ("design", &design),
            ("node", &node),
            ("putBack", &id),
            ("reasonDigest", &digest),
        ],
    )
    .await?;
    one(tx, auth, &access, heads, unit).await
}

// ---------------------------------------------------------------------------
// What a unit says (7.1, 7.6)
// ---------------------------------------------------------------------------

/// Where each of `units` is, as this reader is told it. Opens at most
/// [`MAX_DESIGNS_OPENED`] designs, only ones the reader can read, in the order of `units`.
pub(crate) async fn placements(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    access: &Access,
    heads: Option<&HeadStore>,
    units: &[String],
) -> Result<BTreeMap<String, Placement>, PurchaseError> {
    struct Held {
        home: Option<(String, String)>,
        offer: Option<(String, String)>,
        claim: Option<(String, i64)>,
        placer: Option<String>,
    }
    let (tenant, me) = (tenant(auth), actor(auth));
    let held: BTreeMap<String, Held> = tx
        .query(
            "SELECT u.id, u.home_node, n.design_id, u.offer_entry_id, e.design_id, u.claim_by, \
                    CASE WHEN u.claim_until > clock_timestamp() \
                         THEN extract(epoch from u.claim_until)::bigint END, \
                    n.claimed_by \
               FROM purchase_units u \
               LEFT JOIN purchase_node_ids n \
                 ON n.organisation_id = u.organisation_id AND n.node_id = u.home_node \
               LEFT JOIN unsorted_entries e \
                 ON e.organisation_id = u.organisation_id AND e.id = u.offer_entry_id \
              WHERE u.organisation_id = $1 AND u.id = ANY($2)",
            &[&tenant, &units],
        )
        .await?
        .iter()
        .map(|r| {
            let pair = |a: usize, b: usize| {
                r.get::<_, Option<String>>(a)
                    .zip(r.get::<_, Option<String>>(b))
            };
            (
                r.get(0),
                Held {
                    home: pair(1, 2),
                    offer: pair(3, 4),
                    claim: r.get::<_, Option<String>>(5).zip(r.get(6)),
                    placer: r.get(7),
                },
            )
        })
        .collect();

    // Which of the designs named this reader may read.
    let mut readable: BTreeMap<&str, bool> = BTreeMap::new();
    for h in held.values() {
        for design in [
            h.home.as_ref().map(|h| &h.1),
            h.offer.as_ref().map(|o| &o.1),
        ]
        .into_iter()
        .flatten()
        {
            if readable.contains_key(design.as_str()) {
                continue;
            }
            let id: DesignId = design.parse().map_err(|_| corrupt("design id"))?;
            let scope = design_scope(tx, auth, id).await?;
            let may = grants::holds_in_verified_state(
                tx,
                auth,
                &access.verified,
                scope,
                Capability::Read,
            )
            .await?;
            readable.insert(design.as_str(), may);
        }
    }
    let may = |design: &str| readable.get(design).copied().unwrap_or(false);

    // The designs to open, first come first, and their nodes.
    let mut open: Vec<(&str, Vec<&str>)> = Vec::new();
    for unit in units {
        let Some((node, design)) = held.get(unit).and_then(|h| h.home.as_ref()) else {
            continue;
        };
        if !may(design) {
            continue;
        }
        if let Some(at) = open.iter().position(|(d, _)| d == design) {
            open[at].1.push(node);
        } else if open.len() < MAX_DESIGNS_OPENED {
            open.push((design, vec![node]));
        }
    }
    let mut live: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (design, nodes) in &open {
        live.insert(design, live_nodes(tx, auth, heads, design, nodes).await?);
    }

    Ok(held
        .iter()
        .map(|(unit, h)| {
            let mut place = Placement {
                claim_until: h.claim.as_ref().map(|c| c.1),
                claim_mine: h.claim.as_ref().is_some_and(|c| c.0 == me),
                placed_mine: h.home.is_some() && h.placer.as_deref() == Some(me.as_str()),
                ..Placement::default()
            };
            if let Some((node, design)) = &h.home {
                place.state = Where::Placed;
                if may(design) {
                    place.design = Some(design.clone());
                    place.node = Some(node.clone());
                    if let Some(live) = live.get(design.as_str()) {
                        place.checked = true;
                        if !live.contains(node) {
                            place.state = Where::Gone;
                        }
                    }
                }
            } else if let Some((entry, design)) = &h.offer {
                place.state = Where::Unsorted;
                if may(design) {
                    place.design = Some(design.clone());
                    place.entry = Some(entry.clone());
                }
            }
            (unit.clone(), place)
        })
        .collect())
}

async fn one(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    access: &Access,
    heads: Option<&HeadStore>,
    unit: &str,
) -> Result<Answer<UnitWhere>, PurchaseError> {
    let unit = unit.to_string();
    let mut all = placements(tx, auth, access, heads, std::slice::from_ref(&unit)).await?;
    let place = all.remove(&unit).ok_or_else(not_there)?;
    Ok(answer(access, UnitWhere { id: unit, place }))
}

/// Where one unit is, its design opened if the reader can read it. Any level.
pub async fn where_is(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    heads: Option<&HeadStore>,
    purchase: &str,
    unit: &str,
) -> Result<Answer<UnitWhere>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::See).await?;
    offer_of(tx, &tenant(auth), purchase, unit).await?;
    one(tx, auth, &access, heads, unit).await
}

/// Which purchase `node` of `design` came from: only for a unit's home, in its own design. Any
/// purchase level, and Read on the design. `None` for any other node.
pub async fn came_from(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    node: &str,
) -> Result<Answer<Option<CameFrom>>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::See).await?;
    on_design(tx, auth, design, Capability::Read).await?;
    let tenant = tenant(auth);
    let Some(row) = tx
        .query_opt(
            "SELECT u.purchase_id, u.slip_id, u.id FROM purchase_node_ids n \
               JOIN purchase_units u \
                 ON u.organisation_id = n.organisation_id AND u.id = n.unit_id \
                AND u.home_node = n.node_id \
              WHERE n.organisation_id = $1 AND n.node_id = $2 AND n.design_id = $3",
            &[&tenant, &node, &design.to_string()],
        )
        .await?
    else {
        return Ok(answer(&access, None));
    };
    let (purchase, slip, unit): (String, String, String) = (row.get(0), row.get(1), row.get(2));
    let on = purchases::purchase_row(tx, &tenant, &purchase, false).await?;
    let supplier = purchases::supplier_called(tx, auth, &on).await?;
    let (header, _) = on
        .words(tx, &tenant, &mut purchases::Opener::new(auth))
        .await?;
    let label = purchase_slips::label(tx, auth, &purchase, &slip).await?;
    let received_by_name = tx
        .query_opt(
            "SELECT display_name FROM accounts WHERE id = $1",
            &[&label.by],
        )
        .await?
        .map_or_else(String::new, |r| r.get(0));
    Ok(answer(
        &access,
        Some(CameFrom {
            purchase,
            slip,
            unit,
            supplier,
            po_number: header.po_number,
            slip_number: label.number,
            received_by: label.by,
            received_by_name,
            received_at: label.at,
        }),
    ))
}
