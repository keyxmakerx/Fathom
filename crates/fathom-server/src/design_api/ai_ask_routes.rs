//! A person's question about a design, answered by Fathom's own AI (ADR-0109 step 4;
//! the pure parts are `crate::in_app_ai_ask`).
//!
//! - `GET /organisations/{organisation}/designs/{design}/ai/ask` → what would happen: whether AI is
//!   available here, who it would be sent to, and how many questions the person has left today.
//! - `POST …/ai/ask`, body `{"question": text}` → `{"ok", "reason", "answer", "sentTo", "left"}`.
//!   Every outcome is a 200 with `ok` and a reason in words, except a request that is not signed.
//!
//! **The order, and why.** One transaction does everything that reads or counts: the switch, the
//! organisation's AI setting and who may use it, the person's own right to read the design, the mark
//! "never to a model", the reading, the caps, and the chain entry `attempted`. It commits, and only
//! then is anything sent, so a call that went out always has its record. The network round holds no
//! transaction. A second transaction files the outcome and the tokens.
//!
//! A design the person may not read, one that is marked, and one that is not there are one answer.

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use fathom_canon::Json;

use super::{
    begin_org, begin_org_keep, json_response, object_body, parse_design, reopen_org, str_field,
    DesignApiState, RouteError, Signed,
};
use crate::ai::{self, AiError};
use crate::chain::EntryType;
use crate::chains;
use crate::grants::Authority;
use crate::in_app_ai_ask as ask;
use crate::in_app_ai_call as call;
use crate::sessions::SessionError;

/// The most tokens one question is counted as, whatever a provider claims.
const TOKEN_CLAMP: u64 = 100_000_000;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new().route(
        "/organisations/{organisation}/designs/{design}/ai/ask",
        get(status_handler).post(ask_handler),
    )
}

fn said(ok: bool, reason: &str, answer: &str, sent_to: &str, left: i64) -> Response {
    said_at(ok, reason, answer, sent_to, left, &[])
}

/// [`said`], naming the tiers the question went (or would go) out at, so the sheet can show them on
/// every question. A refusal names none.
fn said_at(
    ok: bool,
    reason: &str,
    answer: &str,
    sent_to: &str,
    left: i64,
    tiers: &[&str],
) -> Response {
    let mut m = std::collections::BTreeMap::new();
    m.insert("ok".to_string(), Json::Bool(ok));
    m.insert("reason".to_string(), Json::Str(reason.to_string()));
    m.insert("answer".to_string(), Json::Str(answer.to_string()));
    m.insert("sentTo".to_string(), Json::Str(sent_to.to_string()));
    // A refusal says neither where a question would go nor how many are left (`left < 0`): someone who may
    // not use AI learns nothing about the setup.
    if left >= 0 {
        m.insert("left".to_string(), Json::Int(left));
    }
    m.insert(
        "tiers".to_string(),
        Json::Arr(tiers.iter().map(|t| Json::Str((*t).to_string())).collect()),
    );
    json_response(Json::Obj(m))
}

/// The tiers in effect for a question, in a fixed order.
fn tier_names(session: &ai::AiSession) -> Vec<&'static str> {
    ai::tiers(&session.key, &session.policy)
        .into_iter()
        .map(|t| t.as_str())
        .collect()
}

const CANNOT_READ: &str = "AI cannot read that design";
const NO_AI: &str = "no AI is set up on this server";

/// An [`AiError`] that means "not for this person to use or read", as one sentence; anything else is
/// a real error.
fn refusal_words(e: &AiError) -> Option<&'static str> {
    Some(match e {
        AiError::SiteOff => "AI is stopped on this server",
        AiError::OrganisationOff => {
            "AI is off for this organisation, or you are not among the people allowed to use it"
        }
        AiError::NotFound | AiError::Authority(_) | AiError::NotAllowed(_) | AiError::Refused => {
            CANNOT_READ
        }
        AiError::Design(crate::designs::DesignError::NoSuchDesign)
        | AiError::Design(crate::designs::DesignError::Authority(_)) => CANNOT_READ,
        _ => return None,
    })
}

fn sent_to(s: &crate::in_app_ai::AiSettings) -> String {
    format!("{} at {}, model {}", s.provider.label(), s.host, s.model)
}

fn meta(
    auth: &Authority<'_>,
    design: &str,
    s: &crate::in_app_ai::AiSettings,
    tiers: &[&str],
    outcome: &str,
    input: u64,
    output: u64,
) -> Vec<u8> {
    let mut m = std::collections::BTreeMap::new();
    let mut put = |k: &str, v: Json| {
        m.insert(k.to_string(), v);
    };
    put(
        "entry_type",
        Json::Str(EntryType::InAppAiAsked.as_str().to_string()),
    );
    put("organisation", Json::Str(auth.ctx.tenant().to_string()));
    put("design", Json::Str(design.to_string()));
    put("person", Json::Str(auth.ctx.actor().to_string()));
    put("provider", Json::Str(s.provider.word().to_string()));
    put("host", Json::Str(s.host.clone()));
    put("model", Json::Str(s.model.clone()));
    put(
        "tiers",
        Json::Arr(tiers.iter().map(|t| Json::Str((*t).to_string())).collect()),
    );
    put("outcome", Json::Str(outcome.to_string()));
    put("input_tokens", Json::Int(input.min(TOKEN_CLAMP) as i64));
    put("output_tokens", Json::Int(output.min(TOKEN_CLAMP) as i64));
    Json::Obj(m).to_canonical_bytes()
}

async fn status_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let Some(rt) = state.in_app_ai.as_ref() else {
        return Ok(said(false, NO_AI, "", "", -1));
    };
    let Some((_, person_cap, _, _)) = rt.reach() else {
        return Ok(said(false, NO_AI, "", "", -1));
    };
    let Some(settings) = rt.settings().await else {
        return Ok(said(false, NO_AI, "", "", -1));
    };
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, actx, tenant_key) = begin_org(&state, &signed, &mut client, &organisation).await?;
    let session = match ai::open_for_person(&tx, &state.ring, actx, tenant_key).await {
        Ok(s) => s,
        Err(e) => {
            return match refusal_words(&e) {
                Some(w) => Ok(said(false, w, "", "", -1)),
                None => Err(RouteError::Ai(e)),
            };
        }
    };
    let auth = Authority {
        ring: &state.ring,
        ctx: &session.ctx,
        tenant_key: &session.tenant_key,
        watch: &state.watch,
    };
    // The same checks the reading makes, without building it.
    if let Err(e) = ai::readable_place(&tx, &auth, &session, design_id).await {
        return match refusal_words(&e) {
            Some(w) => Ok(said(false, w, "", "", -1)),
            None => Err(RouteError::Ai(e)),
        };
    }
    let used: i64 = tx
        .query_opt(
            "SELECT calls FROM in_app_ai_asks WHERE organisation_id = $1 AND account_id = $2 \
             AND day = current_date",
            &[
                &auth.ctx.tenant().to_string(),
                &auth.ctx.actor().to_string(),
            ],
        )
        .await
        .map_err(SessionError::Db)?
        .map_or(0, |r| i64::from(r.get::<_, i32>(0)));
    let left = (i64::from(person_cap) - used).max(0);
    Ok(said_at(
        true,
        "",
        "",
        &sent_to(&settings),
        left,
        &tier_names(&session),
    ))
}

async fn ask_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let mut m = object_body(&signed.body, &["question", "shown"])?;
    let question = str_field(&mut m, "question")?.ok_or(SessionError::Malformed("question"))?;
    // The tiers the sheet showed the person when they asked. A question goes out only at exactly these.
    let shown: Vec<String> = match m.remove("shown") {
        Some(Json::Arr(items)) => items
            .into_iter()
            .map(|j| match j {
                Json::Str(t) => Ok(t),
                _ => Err(SessionError::Malformed("shown")),
            })
            .collect::<Result<_, _>>()?,
        _ => return Err(SessionError::Malformed("shown").into()),
    };
    let Some(rt) = state.in_app_ai.as_ref() else {
        return Ok(said(false, NO_AI, "", "", -1));
    };
    let Some((net, person_cap, org_cap, site_cap)) = rt.reach() else {
        return Ok(said(false, NO_AI, "", "", -1));
    };
    let question = match ask::check_question(&question) {
        Ok(q) => q,
        Err(e) => return Ok(said(false, e.words(), "", "", -1)),
    };
    let Some(settings) = rt.settings().await else {
        return Ok(said(false, NO_AI, "", "", -1));
    };
    let to = sent_to(&settings);

    // 1. Everything that reads or counts, and the record that it is about to be sent.
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, actx, tenant_key, verified) =
        begin_org_keep(&state, &signed, &mut client, &organisation).await?;
    let session = match ai::open_for_person(&tx, &state.ring, actx, tenant_key).await {
        Ok(s) => s,
        Err(e) => {
            return match refusal_words(&e) {
                Some(w) => Ok(said(false, w, "", "", -1)),
                None => Err(RouteError::Ai(e)),
            };
        }
    };
    let auth = Authority {
        ring: &state.ring,
        ctx: &session.ctx,
        tenant_key: &session.tenant_key,
        watch: &state.watch,
    };
    let reading =
        match ai::ai_reading(&tx, &auth, Some(&state.live.heads), &session, design_id).await {
            Ok(r) => r,
            Err(e) => {
                return match refusal_words(&e) {
                    Some(w) => Ok(said(false, w, "", "", -1)),
                    None => Err(RouteError::Ai(e)),
                };
            }
        };
    // What goes out is what the sheet said would. If a Steward changed it since the sheet was read,
    // nothing is sent and the person is told to look again (the reply carries the tiers now in force).
    let tier_list = tier_names(&session);
    let mut shown = shown;
    shown.sort();
    shown.dedup();
    let mut now: Vec<String> = tier_list.iter().map(|t| (*t).to_string()).collect();
    now.sort();
    if shown != now {
        return Ok(said_at(
            false,
            "what is sent has changed; look again",
            "",
            "",
            -1,
            &tier_list,
        ));
    }
    if reading.to_canonical_bytes().len() > ask::MAX_READING_BYTES {
        return Ok(said(
            false,
            "that design is too large to send in one go; ask about a smaller one",
            "",
            "",
            -1,
        ));
    }
    let prompt = ask::build_prompt(&reading, &question);
    let tenant = auth.ctx.tenant().to_string();
    let person = auth.ctx.actor().to_string();
    // One organisation's questions are counted one at a time, so the cap holds.
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended('in_app_ai_ask:' || $1::text, 0))",
        &[&tenant],
    )
    .await
    .map_err(SessionError::Db)?;
    let org_used: i64 = tx
        .query_one(
            "SELECT coalesce(sum(calls), 0)::bigint FROM in_app_ai_asks \
             WHERE organisation_id = $1 AND day = current_date",
            &[&tenant],
        )
        .await
        .map_err(SessionError::Db)?
        .get(0);
    if org_used >= i64::from(org_cap) {
        return Ok(said(
            false,
            "your organisation has used today's questions for AI; they start again tomorrow (UTC)",
            "",
            "",
            -1,
        ));
    }
    let reserved = tx
        .query_opt(
            "INSERT INTO in_app_ai_asks (organisation_id, account_id, day, calls) \
             VALUES ($1, $2, current_date, 1) \
             ON CONFLICT (organisation_id, account_id, day) \
               DO UPDATE SET calls = in_app_ai_asks.calls + 1 WHERE in_app_ai_asks.calls < $3 \
             RETURNING calls",
            &[&tenant, &person, &(person_cap as i32)],
        )
        .await
        .map_err(SessionError::Db)?;
    let Some(row) = reserved else {
        return Ok(said(
            false,
            "you have used your questions for AI today; they start again tomorrow (UTC)",
            "",
            "",
            -1,
        ));
    };
    let left = (i64::from(person_cap) - i64::from(row.get::<_, i32>(0))).max(0);
    // The server-wide day cap (`FATHOM_AI_DAILY_CALLS`) is counted in the same transaction, so a refusal
    // anywhere above or here leaves no count behind.
    if crate::operators::reserve_site_call(&tx, site_cap)
        .await
        .map_err(SessionError::Db)?
        .is_none()
    {
        return Ok(said(
            false,
            "this server has used today's calls to AI; they start again tomorrow (UTC)",
            "",
            "",
            -1,
        ));
    }
    chains::append_org(
        &tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::InAppAiAsked,
        &meta(
            &auth,
            &design_id.to_string(),
            &settings,
            &tier_list,
            "attempted",
            0,
            0,
        ),
    )
    .await
    .map_err(crate::grants::AuthorityError::Chain)
    .map_err(|e| RouteError::Ai(AiError::Authority(e)))?;
    tx.commit().await.map_err(SessionError::Db)?;
    drop(client);

    // 2. The call. No transaction is held.
    let sent = net
        .send(call::build(&settings, &prompt, ask::MAX_ANSWER_TOKENS))
        .await;
    let result = match sent {
        Ok(a) => call::read_answer(settings.provider, &a),
        Err(e) => Err(call::CallFailure(e.0)),
    };

    // 3. The outcome and the tokens, on a second transaction from the same verified session.
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let (tx, actx, tenant_key) = reopen_org(&state, &verified, &mut client, &organisation).await?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &actx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    let (outcome, input, output) = match &result {
        Ok(r) => ("ok".to_string(), r.input_tokens, r.output_tokens),
        Err(f) => (format!("failed: {}", f.0), 0, 0),
    };
    tx.execute(
        "UPDATE in_app_ai_asks SET input_tokens = input_tokens + $1, output_tokens = output_tokens + $2 \
         WHERE organisation_id = $3 AND account_id = $4 AND day = current_date",
        &[
            &(input.min(TOKEN_CLAMP) as i64),
            &(output.min(TOKEN_CLAMP) as i64),
            &tenant,
            &person,
        ],
    )
    .await
    .map_err(SessionError::Db)?;
    chains::append_org(
        &tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::InAppAiAsked,
        &meta(
            &auth,
            &design_id.to_string(),
            &settings,
            &tier_list,
            &outcome,
            input,
            output,
        ),
    )
    .await
    .map_err(crate::grants::AuthorityError::Chain)
    .map_err(|e| RouteError::Ai(AiError::Authority(e)))?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(match result {
        Ok(r) => said_at(true, "", &ask::shown(&r.text), &to, left, &tier_list),
        Err(f) => said_at(false, &f.0, "", &to, left, &tier_list),
    })
}
