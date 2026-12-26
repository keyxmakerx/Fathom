//! The check every write to an existing design runs, and what placing a unit does (ADR-0111
//! decision 7.3).
//!
//! A write is compared before and after: the nodes that were not live and now are, and the
//! nodes new to the design even when they arrive already ended ([`arrivals`]). Each is looked
//! up among the node ids Purchases gave out. One that was never given out is an ordinary node.
//! For the rest ([`decide`]):
//!
//! - its unit's home, in this design: allowed (a redo, or undoing a fit);
//! - the running claim on its unit, for this design, held by the writer, who may still place it:
//!   allowed, and the node becomes the unit's home ([`Placed`]);
//! - given out for another design and already held here as an ended node: allowed, as the
//!   ordinary drawing of a copy (7.7);
//! - anything else refuses the whole write, naming every such item.
//!
//! So an id that was a home or a claim and is neither now is spent: it never comes alive again in
//! the design it was given out for. A copy of that design may hold it, as the ordinary drawing of
//! 7.7.
//!
//! Nothing here reads `reverses` or anything else a change says about itself. The units, the
//! claims and the clock are read after the purchases are locked.
//!
//! Called by the two places in [`crate::designs`] that store a design: `write_change_as` (every
//! change) and `write_version_locked` (every whole version but a new design's first).
//!
//! Lock order: the design (the caller holds it), Unsorted entries by id, purchases by id, and
//! the organisation's chain last ([`Placed::record`], after the design is stored).

use std::collections::{BTreeMap, BTreeSet};

use deadpool_postgres::Transaction;
use fathom_graph::Graph;

use crate::designs::DesignError;
use crate::grants::{Authority, AuthorityError};
use crate::purchase_access::{self, Need};
use crate::purchases::{self, PurchaseError};
use crate::repo::TenantContext;

/// A node a write made live or added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrival {
    pub node: String,
    /// The design already held it, as an ended node.
    pub held: bool,
}

/// The nodes of `after` that are live and were not live in `before`, and those `before` did not
/// hold at all, live or ended.
pub fn arrivals(before: &Graph, after: &Graph) -> Vec<Arrival> {
    after
        .nodes()
        .filter_map(|node| {
            let held = match before.node(node.id) {
                None => false,
                Some(was) if was.absent_since.is_some() && node.absent_since.is_none() => true,
                Some(_) => return None,
            };
            Some(Arrival {
                node: node.id.to_string(),
                held,
            })
        })
        .collect()
}

/// One item a write may not add. `why` never holds a supplier, a number or a price: someone
/// with Draw alone is told it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub node: String,
    pub why: &'static str,
}

const LAPSED: &str = "the claim on it has run out; claim it again";
const NOT_YOURS: &str = "someone else has claimed it";
const SPENT: &str = "it was placed or claimed once already and cannot be added again";
const ELSEWHERE: &str = "it was claimed for another design";
const NO_RIGHT: &str = "you may no longer place it";
const GONE: &str = "it can no longer be placed";

/// One of the arriving ids that Purchases gave out.
pub(crate) struct Given {
    node: String,
    design: String,
    unit: String,
    purchase: String,
    /// As first read, only to say what to lock.
    offer: Option<String>,
    claim: Option<String>,
}

fn db(e: PurchaseError) -> DesignError {
    match e {
        PurchaseError::Db(e) => DesignError::Db(e),
        PurchaseError::Chain(e) => e.into(),
        PurchaseError::Store(e) => e,
        PurchaseError::Authority(e) => DesignError::Authority(e),
        _ => DesignError::Corrupt("placing"),
    }
}

/// Which of `nodes` Purchases gave out, anywhere in the organisation. One indexed query.
pub(crate) async fn given_out(
    tx: &Transaction<'_>,
    tenant: &str,
    nodes: &[&str],
) -> Result<Vec<Given>, DesignError> {
    if nodes.is_empty() {
        return Ok(Vec::new());
    }
    Ok(tx
        .query(
            "SELECT n.node_id, n.design_id, n.unit_id, u.purchase_id, u.offer_entry_id, \
                    u.claim_node \
               FROM purchase_node_ids n \
               JOIN purchase_units u \
                 ON u.organisation_id = n.organisation_id AND u.id = n.unit_id \
              WHERE n.organisation_id = $1 AND n.node_id = ANY($2)",
            &[&tenant, &nodes],
        )
        .await?
        .iter()
        .map(|r| Given {
            node: r.get(0),
            design: r.get(1),
            unit: r.get(2),
            purchase: r.get(3),
            offer: r.get(4),
            claim: r.get(5),
        })
        .collect())
}

/// A unit as read under its purchase's lock.
struct Unit {
    home: Option<String>,
    claim: Option<String>,
    claim_by: Option<String>,
    running: bool,
    offer: Option<String>,
    gone: bool,
}

struct Consumed {
    node: String,
    unit: String,
    purchase: String,
}

/// What a write placed, to go on the organisation's chain once the design is stored.
#[must_use]
#[derive(Default)]
pub(crate) struct Placed {
    design: String,
    units: Vec<(String, String)>,
}

impl Placed {
    /// One chain entry for each unit placed: ids and who. The organisation's chain is the last
    /// lock a write takes.
    pub(crate) async fn record(
        &self,
        tx: &Transaction<'_>,
        auth: &Authority<'_>,
    ) -> Result<(), DesignError> {
        for (purchase, unit) in &self.units {
            purchases::record(
                tx,
                auth,
                &[
                    ("purchase", purchase),
                    ("unit", unit),
                    ("design", &self.design),
                ],
            )
            .await
            .map_err(db)?;
        }
        Ok(())
    }
}

/// The check, for a change: `arrived` against the ids given out. A write with no arrivals costs
/// no query, and one whose arrivals were never given out costs one.
pub(crate) async fn check(
    tx: &Transaction<'_>,
    writer: &TenantContext,
    auth: &Authority<'_>,
    design: &str,
    arrived: &[Arrival],
) -> Result<Placed, DesignError> {
    let tenant = writer.tenant().to_string();
    let nodes: Vec<&str> = arrived.iter().map(|a| a.node.as_str()).collect();
    let given = given_out(tx, &tenant, &nodes).await?;
    decide(tx, writer, Some(auth), design, arrived, given).await
}

/// Decide on `arrived`, of which `given` were given out, and give a placed unit its home.
/// `writer` is the actor the design is stored as; a claim is only taken by the account that
/// holds it, and only where `auth` is that account's.
///
/// `given` may name every such id a whole version holds. Only those that arrive are looked at, so
/// a save does not lock the purchase of every unit ever placed in the design.
pub(crate) async fn decide(
    tx: &Transaction<'_>,
    writer: &TenantContext,
    auth: Option<&Authority<'_>>,
    design: &str,
    arrived: &[Arrival],
    mut given: Vec<Given>,
) -> Result<Placed, DesignError> {
    let arriving: BTreeSet<&str> = arrived.iter().map(|a| a.node.as_str()).collect();
    given.retain(|g| arriving.contains(g.node.as_str()));
    if given.is_empty() {
        return Ok(Placed::default());
    }
    let tenant = writer.tenant().to_string();
    let me = writer.actor().to_string();
    let given: BTreeMap<&str, &Given> = given.iter().map(|g| (g.node.as_str(), g)).collect();
    let here = || given.values().filter(|g| g.design == design);

    // The entries an offered unit may be placed from, then the purchases; each in id order.
    let entries: BTreeSet<&str> = here()
        .filter(|g| g.claim.as_deref() == Some(g.node.as_str()))
        .filter_map(|g| g.offer.as_deref())
        .collect();
    for entry in &entries {
        tx.query_opt(
            "SELECT 1 FROM unsorted_entries WHERE organisation_id = $1 AND id = $2 FOR UPDATE",
            &[&tenant, entry],
        )
        .await?;
    }
    let locked: BTreeSet<&str> = here().map(|g| g.purchase.as_str()).collect();
    for purchase in &locked {
        tx.query_opt(
            "SELECT 1 FROM purchases WHERE organisation_id = $1 AND id = $2 FOR UPDATE",
            &[&tenant, purchase],
        )
        .await?;
    }

    // Read again, after the locks: under Read Committed the first read can be out of date, and
    // a lapsed claim may have been given to someone else. The time is the clock's, not the
    // transaction's start.
    let units: Vec<&str> = here().map(|g| g.unit.as_str()).collect();
    let units: BTreeMap<String, Unit> = tx
        .query(
            "SELECT u.id, u.home_node, u.claim_node, u.claim_by, \
                    coalesce(u.claim_until > clock_timestamp(), false), u.offer_entry_id, \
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
                Unit {
                    home: r.get(1),
                    claim: r.get(2),
                    claim_by: r.get(3),
                    running: r.get(4),
                    offer: r.get(5),
                    gone: r.get(6),
                },
            )
        })
        .collect();

    let mut refused = Vec::new();
    let mut consumed = Vec::new();
    let mut holds_receive: Option<bool> = None;
    for arrival in arrived {
        let Some(g) = given.get(arrival.node.as_str()) else {
            continue;
        };
        let why = if g.design != design {
            (!arrival.held).then_some(ELSEWHERE)
        } else {
            let unit = units
                .get(&g.unit)
                .ok_or(DesignError::Corrupt("purchase unit"))?;
            let node = Some(arrival.node.as_str());
            if unit.home.as_deref() == node {
                None
            } else if unit.claim.as_deref() != node {
                Some(SPENT)
            } else if !unit.running {
                Some(LAPSED)
            } else if unit.claim_by.as_deref() != Some(me.as_str()) || auth.is_none() {
                Some(NOT_YOURS)
            } else if unit.home.is_some()
                || unit.gone
                || unit.offer.as_deref().is_some_and(|e| !entries.contains(e))
            {
                Some(GONE)
            } else {
                // The right to claim, checked again now (7.2): Receive or Edit, or Draw alone
                // for a unit offered to an entry waiting in this design. Draw is the write's
                // own check.
                let may = match (&unit.offer, auth) {
                    (Some(entry), _) => offered_here(tx, &tenant, entry, design).await?,
                    (None, Some(auth)) => match holds_receive {
                        Some(held) => held,
                        None => {
                            let held = may_receive(tx, auth).await?;
                            holds_receive = Some(held);
                            held
                        }
                    },
                    (None, None) => false,
                };
                if may {
                    consumed.push(Consumed {
                        node: arrival.node.clone(),
                        unit: g.unit.clone(),
                        purchase: g.purchase.clone(),
                    });
                    None
                } else {
                    Some(NO_RIGHT)
                }
            }
        };
        if let Some(why) = why {
            refused.push(Refused {
                node: arrival.node.clone(),
                why,
            });
        }
    }
    if !refused.is_empty() {
        return Err(DesignError::PlacingRefused(refused));
    }

    let mut placed = Placed {
        design: design.to_string(),
        units: Vec::with_capacity(consumed.len()),
    };
    for c in consumed {
        let offer = units.get(&c.unit).and_then(|u| u.offer.as_deref());
        let homed = tx
            .execute(
                "UPDATE purchase_units \
                    SET home_node = $3, claim_node = NULL, claim_by = NULL, claim_until = NULL, \
                        offer_entry_id = NULL \
                  WHERE organisation_id = $1 AND id = $2 AND home_node IS NULL \
                    AND claim_node = $3",
                &[&tenant, &c.unit, &c.node],
            )
            .await?;
        if homed != 1 {
            return Err(DesignError::Refused);
        }
        if let Some(entry) = offer {
            let sorted = tx
                .execute(
                    "UPDATE unsorted_entries \
                        SET state = 'sorted', became = $3, decided_by = $4, decided_at = now(), \
                            photos = 0, version = version + 1 \
                      WHERE organisation_id = $1 AND id = $2 AND state = 'waiting'",
                    &[&tenant, &entry, &c.node, &me],
                )
                .await?;
            if sorted != 1 {
                return Err(DesignError::Refused);
            }
        }
        placed.units.push((c.purchase, c.unit));
    }
    Ok(placed)
}

async fn offered_here(
    tx: &Transaction<'_>,
    tenant: &str,
    entry: &str,
    design: &str,
) -> Result<bool, DesignError> {
    Ok(tx
        .query_opt(
            "SELECT 1 FROM unsorted_entries \
              WHERE organisation_id = $1 AND id = $2 AND design_id = $3 AND state = 'waiting'",
            &[&tenant, &entry, &design],
        )
        .await?
        .is_some())
}

async fn may_receive(tx: &Transaction<'_>, auth: &Authority<'_>) -> Result<bool, DesignError> {
    match purchase_access::require(tx, auth, Need::Receive).await {
        Ok(_) => Ok(true),
        Err(AuthorityError::NotAuthorised) => Ok(false),
        Err(e) => Err(DesignError::Authority(e)),
    }
}
