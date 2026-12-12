//! A folder's hard stop on clashing work, and change freezes (ADR-0107 §2, §3; #315, #316).
//!
//! Both are folder rules in `plan_rules` (migration 0139), signed by a Steward of the folder and
//! judged at their chain position, as the approval rule is ([`crate::plan_approval`]). This
//! module holds what is theirs alone: a freeze's checks, the standing freezes, and the gate
//! [`refuse_stopped_starts`], which sits beside the approval gate on the one write path.
//!
//! - **Hard stop** (`clash_stop`): a plan may not start while it clashes with other open work:
//!   a plan or open issue in its own design (read from the graph the change leaves), open work in
//!   another design the person may read whose windows surely overlap (the work index,
//!   [`crate::work_clashes`]), or a thing an open order holds there.
//! - **Freeze** (`freeze`): no plan may start between two instants. The browser turns the
//!   Steward's wall times into instants in the zone they chose; the server only compares
//!   instants, so it needs no time zone database.
//!
//! Either yields to a counting `emergency` approval over the plan as it reads now, which stays
//! flagged until someone approves it after the fact.

use std::collections::BTreeSet;
use std::sync::Mutex;

use deadpool_postgres::Transaction;
use fathom_graph::Graph;
use fathom_ir::generated::ir_types::{
    ChassisField, EdgeKind, MaintenancePlanField, NodeKind, SiteField,
};

use crate::crypto::now_unix;
use crate::estate::IndexKeys;
use crate::grants::{self, AuthorityError, AuthorityState, QuorumPass};
use crate::keys::KeyRing;
use crate::plan_approval::{
    self, field, valid_reason, Opener, PlanFacts, PlanRule, RuleProposal, KIND_EMERGENCY,
    RULE_CLASH_STOP, RULE_FREEZE,
};
use crate::work_clashes::{self, Entry, Found, When};

/// Why a start was refused, one sentence each for the person.
pub const CLASHING: &str = "This plan clashes with other open work, and its folder stops \
     clashing work from starting. Move it, or start it as an emergency.";
pub const FROZEN: &str = "A change freeze is in force on this plan's folder. Start it after the \
     freeze, or as an emergency.";

/// The longest freeze a Steward may set: a year and a day.
const LONGEST: i64 = 366 * 24 * 3600;

// ---------------------------------------------------------------------------
// What the gate needs of a starting plan
// ---------------------------------------------------------------------------

/// A starting plan as the change leaves it, read where the graph is (the head's worker, or the
/// whole-save path).
#[derive(Clone, Debug, Default)]
pub struct StartFacts {
    pub plan: String,
    /// It clashes with another open plan or open issue in its own design.
    pub clashes_here: bool,
    /// What it reaches and when, for the work index; `design` is filled by the gate.
    pub entry: Entry,
}

/// The time zone the design's sites keep, when they name exactly one.
fn site_zone(g: &Graph) -> String {
    let mut zones: BTreeSet<String> = g
        .nodes_of_kind(NodeKind::Site)
        .filter(|n| n.absent_since.is_none())
        .map(|n| field(g, n.id, SiteField::Timezone.key()))
        .filter(|z| !z.is_empty())
        .collect();
    if zones.len() == 1 {
        zones.pop_first().unwrap_or_default()
    } else {
        String::new()
    }
}

/// A device's chassis serials, space-separated, as the index keeps them: read from the graph, so a
/// design the index has not reached yet still meets work elsewhere by serial.
fn serials_of(g: &Graph, device: &str) -> String {
    let Some(node) = g
        .nodes_of_kind(NodeKind::Device)
        .find(|n| n.id.to_string() == device)
    else {
        return String::new();
    };
    g.out(node.id, EdgeKind::HasChassis)
        .filter(|e| e.absent_since.is_none())
        .map(|e| field(g, e.to, ChassisField::Serial.key()))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// [`StartFacts`] for each of `starting`, from the graph the change leaves.
pub fn start_facts(after: &Graph, starting: &[PlanFacts]) -> Vec<StartFacts> {
    if starting.is_empty() {
        return Vec::new();
    }
    let reach = fathom_inventory::open_reach(after);
    let zone = site_zone(after);
    starting
        .iter()
        .filter_map(|p| {
            let node = after
                .nodes_of_kind(NodeKind::MaintenancePlan)
                .find(|n| n.id.ulid.encode() == p.plan)?
                .id;
            let r = reach.iter().find(|r| r.work == node);
            Some(StartFacts {
                plan: p.plan.clone(),
                clashes_here: !fathom_inventory::plan_clashes(after, node)
                    .clashes
                    .is_empty(),
                entry: Entry {
                    element: node.to_string(),
                    kind: "plan".into(),
                    stage: p.stage.clone(),
                    start: field(after, node, MaintenancePlanField::WindowStart.key()),
                    end: field(after, node, MaintenancePlanField::WindowEnd.key()),
                    zone: zone.clone(),
                    devices: r
                        .map(|r| {
                            r.devices
                                .iter()
                                .map(|(d, n)| (d.clone(), n.clone(), serials_of(after, d)))
                                .collect()
                        })
                        .unwrap_or_default(),
                    ports: r.map(|r| r.ports.clone()).unwrap_or_default(),
                    ..Entry::default()
                },
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Freezes
// ---------------------------------------------------------------------------

/// A zone name as the browser's `Intl` gives it: `Europe/London`, `UTC`, `Etc/GMT+5`.
fn valid_zone(zone: &str) -> bool {
    (1..=64).contains(&zone.len())
        && zone
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '+' | '-'))
}

/// A freeze, or its end, as a Steward proposes it; called from `check_rule_now` once the signer
/// is known to be a Steward of the folder.
pub(crate) async fn check_freeze_now(
    _tx: &Transaction<'_>,
    _ring: &KeyRing,
    state: &AuthorityState,
    _root_fpr: &[u8; 32],
    _pass: &Mutex<QuorumPass>,
    now: i64,
    p: &RuleProposal,
) -> Result<(), AuthorityError> {
    let refuse = || Err(AuthorityError::NotAuthorised);
    match (p.required, &p.freeze, &p.freeze_of) {
        (true, Some(f), None) => {
            if f.from_unix >= f.to_unix
                || f.to_unix <= now
                || f.to_unix - f.from_unix > LONGEST
                || !valid_zone(&f.zone)
                || !valid_reason(&f.reason)
            {
                return refuse();
            }
            Ok(())
        }
        // Ending one: a freeze on the same folder, not over and not already ended.
        (false, None, Some(of)) => {
            let standing = state.plan_rules.iter().any(|r| {
                &r.id == of
                    && r.kind == RULE_FREEZE
                    && r.required
                    && r.scope_id == p.scope
                    && r.freeze.as_ref().is_some_and(|f| f.to_unix > now)
            });
            let ended = state
                .plan_rules
                .iter()
                .any(|r| r.kind == RULE_FREEZE && r.freeze_of.as_ref() == Some(of));
            if standing && !ended {
                Ok(())
            } else {
                refuse()
            }
        }
        _ => refuse(),
    }
}

/// The freezes that count and have not ended or been ended, reasons opened: what the screens
/// list and what the gate judges by.
async fn standing_freezes(
    tx: &Transaction<'_>,
    auth: &grants::Authority<'_>,
    verified: &grants::VerifiedAuthorityState,
    pass: &Mutex<QuorumPass>,
    now: i64,
) -> Result<Vec<PlanRule>, AuthorityError> {
    let mut opener = Opener::new(auth);
    let mut ended: BTreeSet<String> = BTreeSet::new();
    for r in verified
        .state
        .plan_rules
        .iter()
        .filter(|r| r.kind == RULE_FREEZE && !r.required)
    {
        if plan_approval::rule_counts(tx, auth.ring, &verified.state, &verified.root_fpr, pass, r)
            .await?
        {
            ended.extend(r.freeze_of.clone());
        }
    }
    let mut out = Vec::new();
    for r in verified.state.plan_rules.iter().filter(|r| {
        r.kind == RULE_FREEZE
            && r.required
            && !ended.contains(&r.id)
            && r.freeze.as_ref().is_some_and(|f| f.to_unix > now)
    }) {
        let mut r = r.clone();
        if let Some(f) = &mut r.freeze {
            let nonce = plan_approval::nonce_of(&f.reason_nonce)?;
            f.reason = opener
                .open(tx, "plan_rules", &r.id, &f.reason_ct, &nonce, f.key_epoch)
                .await?;
        }
        if plan_approval::rule_counts(tx, auth.ring, &verified.state, &verified.root_fpr, pass, &r)
            .await?
        {
            out.push(r);
        }
    }
    Ok(out)
}

/// One standing freeze as a screen shows it.
#[derive(Clone, Debug)]
pub struct FreezeLine {
    pub id: String,
    pub scope: Option<String>,
    pub from_unix: i64,
    pub to_unix: i64,
    pub zone: String,
    pub reason: String,
    pub by: String,
    pub at_unix: i64,
}

/// Every standing freeze in the organisation, soonest first. Any member sees them: a freeze is
/// there to be planned around.
pub async fn freezes_now(
    tx: &Transaction<'_>,
    auth: &grants::Authority<'_>,
) -> Result<Vec<FreezeLine>, AuthorityError> {
    let verified = grants::verify_authority_state(tx, auth).await?;
    if !verified
        .state
        .plan_rules
        .iter()
        .any(|r| r.kind == RULE_FREEZE)
    {
        return Ok(Vec::new());
    }
    let pass = Mutex::new(QuorumPass::default());
    let mut out: Vec<FreezeLine> = standing_freezes(tx, auth, &verified, &pass, now_unix())
        .await?
        .into_iter()
        .filter_map(|r| {
            let f = r.freeze?;
            Some(FreezeLine {
                id: r.id,
                scope: r.scope_id,
                from_unix: f.from_unix,
                to_unix: f.to_unix,
                zone: f.zone,
                reason: f.reason,
                by: r.signed_by,
                at_unix: r.at_unix,
            })
        })
        .collect();
    out.sort_by_key(|f| (f.from_unix, f.to_unix));
    Ok(out)
}

/// What stands on one folder: whether clashing work is stopped there, and the standing freezes
/// on it or any folder around it. For the plan panel.
pub async fn folder_stops(
    tx: &Transaction<'_>,
    auth: &grants::Authority<'_>,
    scope: Option<&str>,
) -> Result<(bool, Vec<FreezeLine>), AuthorityError> {
    let verified = grants::verify_authority_state(tx, auth).await?;
    let pass = Mutex::new(QuorumPass::default());
    let stops = plan_approval::required_in(
        tx,
        auth.ring,
        &verified.state,
        &verified.root_fpr,
        &pass,
        scope,
        RULE_CLASH_STOP,
    )
    .await?;
    let covering = grants::covering_scopes(tx, &verified.organisation, scope).await?;
    let freezes = freezes_now(tx, auth)
        .await?
        .into_iter()
        .filter(|f| covering.contains(&f.scope))
        .collect();
    Ok((stops, freezes))
}

/// A freeze as the screens read it.
pub fn freeze_json(f: &FreezeLine) -> fathom_canon::Json {
    use fathom_canon::Json;
    crate::wire::obj(vec![
        ("id", Json::Str(f.id.clone())),
        ("scope", crate::wire::str_or_null(f.scope.as_deref())),
        ("from", Json::Int(f.from_unix)),
        ("to", Json::Int(f.to_unix)),
        ("zone", Json::Str(f.zone.clone())),
        ("reason", Json::Str(f.reason.clone())),
        ("by", Json::Str(f.by.clone())),
        ("at", Json::Int(f.at_unix)),
    ])
}

// ---------------------------------------------------------------------------
// The gate
// ---------------------------------------------------------------------------

/// The designs the person saving may read: the only ones whose work the hard stop counts, so a
/// refusal never tells them about work they can't open (not even that a serial number has some).
async fn readable_designs(
    tx: &Transaction<'_>,
    auth: &grants::Authority<'_>,
    verified: &grants::VerifiedAuthorityState,
) -> Result<BTreeSet<String>, AuthorityError> {
    let rows = tx
        .query(
            "SELECT id, scope_id FROM designs WHERE organisation_id = $1",
            &[&verified.organisation],
        )
        .await?;
    let mut listed: Vec<(String, crate::repo::ScopeId)> = Vec::with_capacity(rows.len());
    for r in &rows {
        let scope: String = r.get(1);
        let scope = scope
            .parse()
            .map_err(|_| AuthorityError::Corrupt("design scope id"))?;
        listed.push((r.get(0), scope));
    }
    let scopes: Vec<crate::repo::ScopeId> = listed.iter().map(|(_, s)| *s).collect();
    let held = grants::holding_in_verified_state(
        tx,
        auth,
        verified,
        &scopes,
        crate::authority::Capability::Read,
    )
    .await?;
    Ok(listed
        .into_iter()
        .filter(|(_, s)| held.contains(s))
        .map(|(d, _)| d)
        .collect())
}

/// Does a plan starting in `design` meet other open work the hard stop counts: in another
/// design the person may read, with windows that surely overlap, or a thing an open order holds
/// in a design they may read?
async fn clashes_elsewhere(
    tx: &Transaction<'_>,
    auth: &grants::Authority<'_>,
    readable: &BTreeSet<String>,
    design: &str,
    entry: &Entry,
) -> Result<bool, AuthorityError> {
    let organisation = auth.ctx.tenant().to_string();
    let keys = IndexKeys::derive(auth.tenant_key, &organisation);
    let mut mine = vec![Entry {
        design: design.to_string(),
        ..entry.clone()
    }];
    let holds = crate::orders::held(tx, auth)
        .await
        .map_err(|_| AuthorityError::Corrupt("open orders"))?;
    mine.extend(
        holds
            .iter()
            .filter(|h| readable.contains(&h.design))
            .map(|h| Entry::held(&h.design, &h.device, h.port.as_deref())),
    );
    let found = work_clashes::check(tx, &keys, &organisation, &mut mine, readable, false)
        .await
        .map_err(|_| AuthorityError::Corrupt("work index"))?;
    let element = &mine[0].element;
    // Only work named in a readable design counts; what they can't open never changes the answer.
    let named = |f: &Found, other_design: bool| match f {
        Found::Named { other, meeting } => {
            meeting.when == When::Overlap
                && if other_design {
                    other.design != design
                } else {
                    other.design == design && &other.element == element
                }
        }
        Found::Unseen { .. } => false,
    };
    // Its own design's work was read from the graph the change leaves, not the index.
    if found[0].iter().any(|f| named(f, true)) {
        return Ok(true);
    }
    // A hold names the plan when the two meet.
    Ok(found[1..].iter().flatten().any(|f| named(f, false)))
}

/// Refuse a change that starts a plan in a folder under a freeze in force now, or one that
/// stops clashing work while the plan clashes, unless the plan as the change leaves it carries
/// a counting emergency start. `Ok(None)` lets the change through.
pub async fn refuse_stopped_starts(
    tx: &Transaction<'_>,
    auth: &grants::Authority<'_>,
    design: &str,
    scope: Option<&str>,
    starting: &[PlanFacts],
    facts: &[StartFacts],
) -> Result<Option<&'static str>, AuthorityError> {
    if starting.is_empty() {
        return Ok(None);
    }
    let any = tx
        .query_opt(
            "SELECT 1 FROM plan_rules WHERE organisation_id = $1 AND kind <> 'approval' LIMIT 1",
            &[&auth.ctx.tenant().to_string()],
        )
        .await?;
    if any.is_none() {
        return Ok(None);
    }
    let verified = grants::verify_authority_state(tx, auth).await?;
    let kinds: BTreeSet<&str> = verified
        .state
        .plan_rules
        .iter()
        .map(|r| r.kind.as_str())
        .collect();
    if !kinds.contains(RULE_FREEZE) && !kinds.contains(RULE_CLASH_STOP) {
        return Ok(None);
    }
    let pass = Mutex::new(QuorumPass::default());
    let now = now_unix();
    let mut why = None;
    if kinds.contains(RULE_FREEZE) {
        let covering = grants::covering_scopes(tx, &verified.organisation, scope).await?;
        let frozen = standing_freezes(tx, auth, &verified, &pass, now)
            .await?
            .iter()
            .any(|r| {
                covering.contains(&r.scope_id)
                    && r.freeze.as_ref().is_some_and(|f| f.from_unix <= now)
            });
        if frozen {
            why = Some(FROZEN);
        }
    }
    let stops = why.is_none()
        && kinds.contains(RULE_CLASH_STOP)
        && plan_approval::required_in(
            tx,
            auth.ring,
            &verified.state,
            &verified.root_fpr,
            &pass,
            scope,
            RULE_CLASH_STOP,
        )
        .await?;
    let approvals = plan_approval::read_approvals(tx, auth, &verified.organisation, design).await?;
    let readable = if stops {
        readable_designs(tx, auth, &verified).await?
    } else {
        BTreeSet::new()
    };
    for plan in starting {
        let stopped = match why {
            Some(_) => true,
            None if stops => match facts.iter().find(|f| f.plan == plan.plan) {
                Some(f) => {
                    f.clashes_here
                        || clashes_elsewhere(tx, auth, &readable, design, &f.entry).await?
                }
                None => false,
            },
            None => false,
        };
        if stopped
            && !plan_approval::carries(
                tx,
                auth.ring,
                &verified.organisation,
                &verified.root_fpr,
                &approvals,
                plan,
                &[KIND_EMERGENCY],
            )
            .await?
        {
            return Ok(Some(why.unwrap_or(CLASHING)));
        }
    }
    Ok(None)
}

/// Both gates a starting plan passes: the folder's approval rule, then its stops.
pub async fn refuse_starts(
    tx: &Transaction<'_>,
    auth: &grants::Authority<'_>,
    design: &str,
    scope: Option<&str>,
    starting: &[PlanFacts],
    facts: &[StartFacts],
) -> Result<Option<&'static str>, AuthorityError> {
    if let Some(why) =
        plan_approval::refuse_unapproved_starts(tx, auth, design, scope, starting).await?
    {
        return Ok(Some(why));
    }
    refuse_stopped_starts(tx, auth, design, scope, starting, facts).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_a_zone_name() {
        for ok in [
            "Europe/London",
            "UTC",
            "Etc/GMT+5",
            "America/Argentina/Buenos_Aires",
        ] {
            assert!(valid_zone(ok), "{ok}");
        }
        for bad in ["", "Europe/London; DROP", "a b", &"x".repeat(65)] {
            assert!(!valid_zone(bad), "{bad}");
        }
    }
}
