//! Firmware windows (migration `0307`): a maintenance plan's right to have firmware fetched.
//!
//! A person presses Start on a plan and the client calls [`open_handler`]; Done calls
//! [`close_handler`]. Both are signed and need `firmware` on **the plan's own folder**, and each
//! seals an organisation-chain entry in that person's name. A window ends by Done, by being
//! replaced by a new one for the same plan, or by its own expiry (default 24 hours; only a
//! Steward may ask for longer, up to a week).
//!
//! **The unauthenticated fetch door never reads a window or a design.** A URL is issued inside
//! an open window and carries the window's end as its own `expires_at`; closing a window
//! voids the unused URLs it issued (`voided_at`), so the door only ever reads its own token row.

use std::collections::BTreeMap;

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use deadpool_postgres::Transaction;

use super::{
    json_response, parse_organisation, FirmwareError, FirmwareImageId, FirmwareState, Json, Signed,
};
use crate::authority::Capability;
use crate::chain::EntryType;
use crate::chains;
use crate::crypto::now_unix;
use crate::grants::{self, Authority};
use crate::keys;
use crate::repo::{self, OrganisationId, ScopeId};
use crate::sessions;

/// How long a window lasts when the caller does not say.
pub const DEFAULT_WINDOW_HOURS: i64 = 24;
/// The longest a window may be asked to last, and only by a Steward.
pub const MAX_WINDOW_HOURS: i64 = 24 * 7;

const OPEN_SHAPE: &str =
    "window request ({\"design\": a design id, \"plan\": the plan's id in it} \
                          and optionally {\"hours\": 1 to 168})";
const CLOSE_SHAPE: &str =
    "window close request ({\"design\": a design id, \"plan\": the plan's id in it})";

pub(super) fn parse_design(text: &str) -> Result<String, FirmwareError> {
    let ok = text.len() == 26
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b.is_ascii_uppercase() && !b"ILOU".contains(&b)));
    if ok {
        Ok(text.to_string())
    } else {
        Err(FirmwareError::Malformed("design id"))
    }
}

/// A plan's id inside its design (`maintenance-plan:` and a ULID today): plain characters only,
/// since it is stored and sealed.
pub(super) fn parse_plan(text: &str) -> Result<String, FirmwareError> {
    let ok = !text.is_empty()
        && text.len() <= 80
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b));
    if ok {
        Ok(text.to_string())
    } else {
        Err(FirmwareError::Malformed("plan id"))
    }
}

/// `{"design": id, "plan": id}` plus, when `allow_hours`, `{"hours": n}`.
fn parse_body(
    body: &[u8],
    allow_hours: bool,
) -> Result<(String, String, Option<i64>), FirmwareError> {
    let bad = || FirmwareError::Malformed(if allow_hours { OPEN_SHAPE } else { CLOSE_SHAPE });
    let Ok(Json::Obj(mut object)) = Json::parse_canonical(body) else {
        return Err(bad());
    };
    let Some(Json::Str(design)) = object.remove("design") else {
        return Err(bad());
    };
    let Some(Json::Str(plan)) = object.remove("plan") else {
        return Err(bad());
    };
    let hours = match object.remove("hours") {
        None => None,
        Some(Json::Int(h)) if allow_hours && (1..=MAX_WINDOW_HOURS).contains(&h) => Some(h),
        Some(_) => return Err(bad()),
    };
    if !object.is_empty() {
        return Err(bad());
    }
    Ok((parse_design(&design)?, parse_plan(&plan)?, hours))
}

/// Open a tenant context, find the design's own folder, and check `needed` there. A design the
/// caller cannot see is authorised against the organisation instead (the stricter check), so
/// the answer does not say whether it exists.
pub(super) async fn authorise_on_plan(
    tx: &Transaction<'_>,
    state: &FirmwareState,
    session: &sessions::VerifiedSession,
    tenant: OrganisationId,
    design: &str,
    needed: Capability,
) -> Result<repo::TenantContext, FirmwareError> {
    let ctx = sessions::open_tenant_context(tx, tenant, session).await?;
    let tenant_key = keys::tenant_key(tx, &state.ring, &ctx).await?;
    let scope: Option<ScopeId> = match tx
        .query_opt(
            "SELECT scope_id FROM designs WHERE id = $1 AND organisation_id = $2",
            &[&design, &ctx.tenant().to_string()],
        )
        .await?
    {
        Some(row) => {
            let text: String = row.get(0);
            Some(text.parse().map_err(|_| {
                FirmwareError::Session(sessions::SessionError::Corrupt("plan scope id"))
            })?)
        }
        None => None,
    };
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    grants::authorise_account(tx, &auth, scope, needed).await?;
    Ok(ctx)
}

fn window_metadata(
    kind: EntryType,
    organisation: &str,
    actor: &str,
    design: &str,
    plan: &str,
    window: &str,
    extra: Vec<(&str, Json)>,
) -> Vec<u8> {
    let mut map = BTreeMap::new();
    map.insert("actor".to_string(), Json::Str(actor.to_string()));
    map.insert(
        "entry_type".to_string(),
        Json::Str(kind.as_str().to_string()),
    );
    map.insert(
        "organisation".to_string(),
        Json::Str(organisation.to_string()),
    );
    map.insert("design".to_string(), Json::Str(design.to_string()));
    map.insert("plan".to_string(), Json::Str(plan.to_string()));
    map.insert("window".to_string(), Json::Str(window.to_string()));
    for (k, v) in extra {
        map.insert(k.to_string(), v);
    }
    Json::Obj(map).to_canonical_bytes()
}

/// One open, close or replace at a time for a plan: opens racing opens, and Done racing Open, wait
/// their turn and then read what the last one left, instead of failing on the unique index or
/// sealing two closes. Held to the end of the transaction.
async fn lock_plan(
    tx: &Transaction<'_>,
    organisation: &str,
    design: &str,
    plan: &str,
) -> Result<(), FirmwareError> {
    let key = format!("firmware-window:{organisation}:{design}:{plan}");
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
        &[&key],
    )
    .await?;
    Ok(())
}

/// Close a window row and void its unused URLs, sealing the entry. Returns the voided count, or
/// `None` when the window was no longer open once the lock was held (nothing is sealed).
#[allow(clippy::too_many_arguments)]
async fn close_window(
    tx: &Transaction<'_>,
    state: &FirmwareState,
    ctx: &repo::TenantContext,
    design: &str,
    plan: &str,
    window: &str,
    reason: &str,
    ending: &mut super::ssh::Ending,
) -> Result<Option<i64>, FirmwareError> {
    // Acted on what the row holds now, under the lock: a window someone else just closed is
    // not closed twice, and its closer is not overwritten.
    if tx
        .query_opt(
            "SELECT id FROM firmware_windows WHERE id = $1 AND closed_at IS NULL FOR UPDATE",
            &[&window],
        )
        .await?
        .is_none()
    {
        return Ok(None);
    }
    // LOCK ORDER, everywhere (round 7 review: Done and End deadlocked): the window (or image) row, then the grant
    // rows in id order, then the organisation's chain. Done takes the grants here, before it seals its entry.
    let live: Vec<String> = tx
        .query(
            "SELECT id FROM firmware_ssh_grants WHERE window_id = $1 AND ended_at IS NULL ORDER BY id FOR UPDATE",
            &[&window],
        )
        .await?
        .iter()
        .map(|row| row.get(0))
        .collect();
    let voided = tx
        .execute(
            "UPDATE firmware_fetch_tokens SET voided_at = now() \
             WHERE window_id = $1 AND redeemed_at IS NULL AND voided_at IS NULL",
            &[&window],
        )
        .await? as i64;
    let tenant_key = keys::tenant_key(tx, &state.ring, ctx).await?;
    let metadata = window_metadata(
        EntryType::FirmwareWindowClosed,
        &ctx.tenant().to_string(),
        &ctx.actor().to_string(),
        design,
        plan,
        window,
        vec![
            ("reason", Json::Str(reason.to_string())),
            ("urls_voided", Json::Int(voided)),
        ],
    );
    let appended = chains::append_org(
        tx,
        &state.ring,
        ctx,
        &tenant_key,
        EntryType::FirmwareWindowClosed,
        &metadata,
    )
    .await?;
    tx.execute(
        "UPDATE firmware_windows SET closed_at = now(), closed_by = $2, closed_seq = $3 \
         WHERE id = $1",
        &[&window, &ctx.actor().to_string(), &appended.seq],
    )
    .await?;
    // The window's SCP/SFTP grants end with it: each one's spool file is renamed away here (the sidecar then ends
    // the accounts and kills their sessions) and only the grants that went are marked ended. A file that will
    // not go leaves that grant live and listed ("still ending") and holds nothing else up: the https links are
    // voided above whatever happens here.
    let part = match state.store.ssh_fetch() {
        Some(cfg) => super::ssh::Ending::begin(&cfg.spool, &live),
        None => super::ssh::Ending {
            renamed: live,
            stuck: Vec::new(),
        },
    };
    if !part.renamed.is_empty() {
        tx.execute(
            "UPDATE firmware_ssh_grants SET ended_at = now() WHERE id = ANY($1)",
            &[&part.renamed],
        )
        .await?;
    }
    ending.renamed.extend(part.renamed);
    ending.stuck.extend(part.stuck);
    Ok(Some(voided))
}

/// Commit, and keep the spool files in step with the outcome: the renamed `.ending` files are unlinked after a
/// commit and put back after a failed one.
pub(super) async fn commit_ending(
    tx: deadpool_postgres::Transaction<'_>,
    state: &FirmwareState,
    ending: &super::ssh::Ending,
) -> Result<(), FirmwareError> {
    let spool = state.store.ssh_fetch().map(|c| c.spool.clone());
    match tx.commit().await {
        Ok(()) => {
            if let Some(dir) = spool {
                ending.finish(&dir);
            }
            Ok(())
        }
        Err(e) => {
            if let Some(dir) = spool {
                ending.undo(&dir);
            }
            Err(e.into())
        }
    }
}

/// `POST /organisations/{organisation}/firmware/windows`: open the window for a plan.
/// **Requires `firmware` on the plan's folder; more than 24 hours requires `steward`.**
/// An earlier window for the same plan, open or lapsed, is closed first, in this transaction.
pub(super) async fn open_handler(
    State(state): State<FirmwareState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, FirmwareError> {
    let tenant = parse_organisation(&organisation)?;
    let (design, plan, hours) = parse_body(&signed.body, true)?;
    let hours = hours.unwrap_or(DEFAULT_WINDOW_HOURS);

    let mut client = state.sessions.pool().get().await?;
    let tx = client.transaction().await?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let needed = if hours > DEFAULT_WINDOW_HOURS {
        Capability::Steward
    } else {
        Capability::Firmware
    };
    let ctx = authorise_on_plan(&tx, &state, &session, tenant, &design, needed).await?;
    lock_plan(&tx, &ctx.tenant().to_string(), &design, &plan).await?;
    let mut ending = super::ssh::Ending::default();

    let earlier: Option<String> = tx
        .query_opt(
            "SELECT id FROM firmware_windows \
             WHERE organisation_id = $1 AND design_id = $3 AND plan_id = $2 \
               AND closed_at IS NULL",
            &[&ctx.tenant().to_string(), &plan, &design],
        )
        .await?
        .map(|r| r.get(0));
    if let Some(earlier) = earlier {
        close_window(
            &tx,
            &state,
            &ctx,
            &design,
            &plan,
            &earlier,
            "replaced",
            &mut ending,
        )
        .await?;
    }

    let window = FirmwareImageId::new().to_string();
    let expires = now_unix() + hours * 3600;
    let tenant_key = keys::tenant_key(&tx, &state.ring, &ctx).await?;
    let metadata = window_metadata(
        EntryType::FirmwareWindowOpened,
        &ctx.tenant().to_string(),
        &ctx.actor().to_string(),
        &design,
        &plan,
        &window,
        vec![("expires_at_unix", Json::Int(expires))],
    );
    let appended = chains::append_org(
        &tx,
        &state.ring,
        &ctx,
        &tenant_key,
        EntryType::FirmwareWindowOpened,
        &metadata,
    )
    .await?;
    tx.execute(
        "INSERT INTO firmware_windows \
             (id, organisation_id, design_id, plan_id, opened_by, opened_seq, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, to_timestamp($7::bigint))",
        &[
            &window,
            &ctx.tenant().to_string(),
            &design,
            &plan,
            &ctx.actor().to_string(),
            &appended.seq,
            &expires,
        ],
    )
    .await?;
    commit_ending(tx, &state, &ending).await?;
    tracing::info!(plan = %plan, window = %window, "firmware window opened");

    let mut map = BTreeMap::new();
    map.insert("window".to_string(), Json::Str(window));
    map.insert("design".to_string(), Json::Str(design));
    map.insert("plan".to_string(), Json::Str(plan));
    map.insert("expires_at_unix".to_string(), Json::Int(expires));
    map.insert("opened_seq".to_string(), Json::Int(appended.seq));
    Ok(json_response(Json::Obj(map)))
}

/// `POST /organisations/{organisation}/firmware/windows/close`: Done. **Requires `firmware` on
/// the plan's folder.** Closing when none is open answers `closed: false` and seals nothing.
pub(super) async fn close_handler(
    State(state): State<FirmwareState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, FirmwareError> {
    let tenant = parse_organisation(&organisation)?;
    let (design, plan, _) = parse_body(&signed.body, false)?;

    let mut client = state.sessions.pool().get().await?;
    let tx = client.transaction().await?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx =
        authorise_on_plan(&tx, &state, &session, tenant, &design, Capability::Firmware).await?;
    lock_plan(&tx, &ctx.tenant().to_string(), &design, &plan).await?;

    let open: Option<String> = tx
        .query_opt(
            "SELECT id FROM firmware_windows \
             WHERE organisation_id = $1 AND design_id = $3 AND plan_id = $2 \
               AND closed_at IS NULL",
            &[&ctx.tenant().to_string(), &plan, &design],
        )
        .await?
        .map(|r| r.get(0));
    let mut ending = super::ssh::Ending::default();
    let mut map = BTreeMap::new();
    match open {
        Some(window) => {
            match close_window(
                &tx,
                &state,
                &ctx,
                &design,
                &plan,
                &window,
                "done",
                &mut ending,
            )
            .await?
            {
                Some(voided) => {
                    map.insert("closed".to_string(), Json::Bool(true));
                    map.insert("urls_voided".to_string(), Json::Int(voided));
                    tracing::info!(plan = %plan, window = %window, voided, "firmware window closed");
                }
                None => {
                    map.insert("closed".to_string(), Json::Bool(false));
                    map.insert("urls_voided".to_string(), Json::Int(0));
                }
            }
        }
        None => {
            map.insert("closed".to_string(), Json::Bool(false));
            map.insert("urls_voided".to_string(), Json::Int(0));
        }
    }
    map.insert(
        "ssh_still_ending".to_string(),
        Json::Int(ending.stuck.len() as i64),
    );
    commit_ending(tx, &state, &ending).await?;
    Ok(json_response(Json::Obj(map)))
}

/// `GET /organisations/{organisation}/firmware/windows/{design}/{plan}`: is this plan's window open, and
/// until when. **Requires `read` on the plan's folder.** A lapsed window reads as not open.
pub(super) async fn status_handler(
    State(state): State<FirmwareState>,
    PathExtractor((organisation, design, plan)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, FirmwareError> {
    let tenant = parse_organisation(&organisation)?;
    let design = parse_design(&design)?;
    let plan = parse_plan(&plan)?;

    let mut client = state.sessions.pool().get().await?;
    let tx = client.transaction().await?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = authorise_on_plan(&tx, &state, &session, tenant, &design, Capability::Read).await?;
    let row = tx
        .query_opt(
            "SELECT id, extract(epoch FROM expires_at)::bigint FROM firmware_windows \
             WHERE organisation_id = $1 AND design_id = $3 AND plan_id = $2 \
               AND closed_at IS NULL AND expires_at > now()",
            &[&ctx.tenant().to_string(), &plan, &design],
        )
        .await?;
    tx.commit().await?;
    let mut map = BTreeMap::new();
    match row {
        Some(row) => {
            map.insert("open".to_string(), Json::Bool(true));
            map.insert("window".to_string(), Json::Str(row.get(0)));
            map.insert("expires_at_unix".to_string(), Json::Int(row.get(1)));
        }
        None => {
            map.insert("open".to_string(), Json::Bool(false));
        }
    }
    Ok(json_response(Json::Obj(map)))
}

/// `GET /organisations/{organisation}/firmware/windows/{design}`: the windows open now in this
/// design. **Requires `read` on the design's folder.** Lapsed windows are left out.
pub(super) async fn list_handler(
    State(state): State<FirmwareState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, FirmwareError> {
    let tenant = parse_organisation(&organisation)?;
    let design = parse_design(&design)?;

    let mut client = state.sessions.pool().get().await?;
    let tx = client.transaction().await?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = authorise_on_plan(&tx, &state, &session, tenant, &design, Capability::Read).await?;
    let rows = tx
        .query(
            "SELECT id, plan_id, extract(epoch FROM expires_at)::bigint FROM firmware_windows \
             WHERE organisation_id = $1 AND design_id = $2 AND closed_at IS NULL \
               AND expires_at > now() ORDER BY opened_at",
            &[&ctx.tenant().to_string(), &design],
        )
        .await?;
    tx.commit().await?;
    let windows = rows
        .iter()
        .map(|row| {
            let mut map = BTreeMap::new();
            map.insert("window".to_string(), Json::Str(row.get(0)));
            map.insert("plan".to_string(), Json::Str(row.get(1)));
            map.insert("expires_at_unix".to_string(), Json::Int(row.get(2)));
            Json::Obj(map)
        })
        .collect();
    let mut map = BTreeMap::new();
    map.insert("windows".to_string(), Json::Arr(windows));
    Ok(json_response(Json::Obj(map)))
}
