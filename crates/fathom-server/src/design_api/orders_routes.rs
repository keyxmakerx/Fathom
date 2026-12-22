//! Orders' routes (ADR-0084 piece 2). The rules are the engine's and `crate::orders`'; these are
//! plumbing. Any member of the organisation reads order types and orders and opens an order;
//! saving an order type is a Steward's; who may take each action on an order is the engine's
//! answer, from the caller's standing on the order's teams.
//!
//! - `GET  /organisations/{o}/order-types`: `{"steward": bool, "types": [{id, version, name,
//!   code, file_id, saved_by, saved_at}]}`, the latest version of each, by name.
//! - `POST /organisations/{o}/order-types`: body `{"source", "field_sets"?, "teams"?, "id"?}`.
//!   `teams` matches slugs to team ids by hand; a slug left out matches the team with that slug.
//!   With `id`, a new version of that type. Answers the saved type as `GET` below does.
//!   Refusals a Steward can act on are JSON: `{"error": "problems", "problems": [{line,
//!   message}]}`, `{"error": "unmatched_teams", "slugs": [..]}`, `{"error": "looks_secret"}`.
//! - `POST /organisations/{o}/order-types/check`: body `{"source", "field_sets"?}`. A Steward's.
//!   Saves nothing: `{"problems": [{line, message}], "definition": {..} | null, "slugs": [..],
//!   "teams": {id: {slug, name}}}`, what the board draws and the File tab marks as it is typed.
//! - `GET  /organisations/{o}/order-types/{t}`: `{id, version, name, code, file_id, saved_by,
//!   saved_at, source, field_sets, teams, definition, live_teams}`.
//! - `GET  /organisations/{o}/orders` (open) and `.../orders/finished`: `{"orders": [{id, number,
//!   type, type_version, opened_by, opened_at, status, updated_at}], "people": {id: name}}`,
//!   newest first.
//! - `GET  /organisations/{o}/orders/holds`: `{"holds": [{order, number, code, name, job,
//!   job_name, team, field, design, device, port, meets}]}`, what the open orders
//!   hold (decision 18), for the work-clash check beside a plan. `meets` lists, by place, the
//!   other orders' holds on the same thing (`crate::order_holds`).
//! - `POST /organisations/{o}/orders/holds/meet`: body `{"refs": [{design, device, port?}],
//!   "except": order id | null}`. `{"holds": [..as above], "meets": [[place, ..] per ref]}`:
//!   which holds a device or port about to be picked would meet. Saves nothing.
//! - `POST /organisations/{o}/orders`: body `{"type", "answers"}`, answers keyed by field.
//!   Answers the order as `GET` below does.
//! - `GET  /organisations/{o}/orders/{id}`: the order as it stands: answers, lanes with their
//!   stages and jobs, holds, its history, its definition as asked, the caller's standing on its
//!   teams (`you`), and the names of its people and teams. A `makes: plan` job whose plan is now
//!   recorded is finished by the engine first.
//! - `POST /organisations/{o}/orders/{id}/act`: body `{"action", ..}` with the action's own
//!   keys (`job`, `step`, `done`, `field`, `value`, `reason`, `stage`, `to`, `design`, `plan`).
//!   Answers the order. The engine's refusal is `409 {"error": "refused", "message"}`.

use std::collections::BTreeMap;

use axum::extract::{Path as PathExtractor, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;

use crate::mail::notices;
use crate::mail::people::NoticeKind;
use fathom_canon::Json;

use super::body::malformed;
use super::{
    authority_refusal_response, begin_org, design_error_response, json_response, object_body,
    DesignApiState, RouteError, Signed,
};
use crate::grants::{self, Authority};
use crate::order_holds;
use crate::orders::{self, OrderError, OrderType, TypeRequest};
use crate::sessions::SessionError;
use crate::wire::obj;
use fathom_orders::engine::Value;
use fathom_orders::FieldKind;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route(
            "/organisations/{organisation}/order-types",
            get(types_handler).post(save_type_handler),
        )
        .route(
            "/organisations/{organisation}/order-types/check",
            post(check_type_handler),
        )
        .route(
            "/organisations/{organisation}/order-types/{id}",
            get(type_handler),
        )
        .route(
            "/organisations/{organisation}/orders",
            get(open_orders_handler).post(open_order_handler),
        )
        .route(
            "/organisations/{organisation}/orders/finished",
            get(finished_orders_handler),
        )
        .route(
            "/organisations/{organisation}/orders/holds",
            get(holds_handler),
        )
        .route(
            "/organisations/{organisation}/orders/holds/meet",
            post(holds_meet_handler),
        )
        .route(
            "/organisations/{organisation}/orders/{id}",
            get(order_handler),
        )
        .route(
            "/organisations/{organisation}/orders/{id}/act",
            post(act_handler),
        )
        .route(
            "/organisations/{organisation}/orders/{id}/ai-notes",
            get(ai_notes_handler),
        )
        .route(
            "/organisations/{organisation}/orders/{id}/ai-notes/{note}/dismiss",
            post(dismiss_ai_note_handler),
        )
}

fn json_status(status: StatusCode, j: Json) -> Response {
    (
        status,
        [
            (axum::http::header::CONTENT_TYPE, "application/json"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        j.to_canonical_bytes(),
    )
        .into_response()
}

/// An order act's refusal.
pub(super) fn order_error_response(e: OrderError) -> Response {
    match e {
        OrderError::Design(e) => design_error_response(e),
        OrderError::Authority(e) => authority_refusal_response(&e),
        OrderError::Problems(problems) => json_status(
            StatusCode::UNPROCESSABLE_ENTITY,
            obj(vec![
                ("error", Json::Str("problems".into())),
                (
                    "problems",
                    Json::Arr(
                        problems
                            .into_iter()
                            .map(|p| {
                                obj(vec![
                                    ("line", Json::Int(p.line as i64)),
                                    ("message", Json::Str(p.message)),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ]),
        ),
        OrderError::Unmatched(slugs) => json_status(
            StatusCode::UNPROCESSABLE_ENTITY,
            obj(vec![
                ("error", Json::Str("unmatched_teams".into())),
                (
                    "slugs",
                    Json::Arr(slugs.into_iter().map(Json::Str).collect()),
                ),
            ]),
        ),
        OrderError::Refused(message) => json_status(
            StatusCode::CONFLICT,
            obj(vec![
                ("error", Json::Str("refused".into())),
                ("message", Json::Str(message)),
            ]),
        ),
        OrderError::LooksSecret(what) => json_status(
            StatusCode::UNPROCESSABLE_ENTITY,
            obj(vec![
                ("error", Json::Str("looks_secret".into())),
                ("what", Json::Str(what)),
            ]),
        ),
        OrderError::NotFound => {
            (StatusCode::NOT_FOUND, "no such order or order type\n").into_response()
        }
        OrderError::Malformed(what) => {
            tracing::info!(what, "malformed order request");
            (StatusCode::BAD_REQUEST, "malformed request\n").into_response()
        }
        OrderError::Limit(why) => (StatusCode::CONFLICT, format!("{why}\n")).into_response(),
    }
}

fn strings(j: Option<Json>) -> Result<Vec<String>, RouteError> {
    match j {
        None | Some(Json::Null) => Ok(Vec::new()),
        Some(Json::Arr(items)) => items
            .into_iter()
            .map(|i| match i {
                Json::Str(s) => Ok(s),
                _ => Err(malformed("request body")),
            })
            .collect(),
        Some(_) => Err(malformed("request body")),
    }
}

fn type_json(t: &OrderType, with_source: bool) -> Json {
    let mut entries = vec![
        ("id", Json::Str(t.id.clone())),
        ("version", Json::Int(i64::from(t.version))),
        ("name", Json::Str(t.definition.name.clone())),
        (
            "code",
            t.definition
                .number
                .as_ref()
                .map_or(Json::Null, |n| Json::Str(n.clone())),
        ),
        ("file_id", Json::Str(t.definition.id.clone())),
        ("saved_by", Json::Str(t.saved_by.clone())),
        ("saved_at", Json::Int(t.saved_at)),
    ];
    if with_source {
        entries.push(("source", Json::Str(t.source.clone())));
        entries.push((
            "field_sets",
            Json::Arr(t.field_sets.iter().cloned().map(Json::Str).collect()),
        ));
        entries.push((
            "teams",
            Json::Obj(
                t.teams
                    .iter()
                    .map(|(k, v)| (k.clone(), Json::Str(v.clone())))
                    .collect(),
            ),
        ));
    }
    obj(entries)
}

async fn types_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (steward, types) = in_org!(state, signed, organisation, |tx, auth| async {
        let steward = grants::is_steward(&tx, &auth).await?;
        Ok::<_, OrderError>((steward, orders::list_types(&tx, &auth).await?))
    }
    .await, or order_error_response);
    Ok(json_response(obj(vec![
        ("steward", Json::Bool(steward)),
        (
            "types",
            Json::Arr(types.iter().map(|t| type_json(t, false)).collect()),
        ),
    ])))
}

async fn save_type_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["id", "source", "field_sets", "teams"])?;
    let id = match m.remove("id") {
        None | Some(Json::Null) => None,
        Some(Json::Str(s)) => Some(s),
        Some(_) => return Err(malformed("request body")),
    };
    let Some(Json::Str(source)) = m.remove("source") else {
        return Err(malformed("request body"));
    };
    let field_sets = strings(m.remove("field_sets"))?;
    let teams = match m.remove("teams") {
        None | Some(Json::Null) => BTreeMap::new(),
        Some(Json::Obj(t)) => t
            .into_iter()
            .map(|(k, v)| match v {
                Json::Str(v) => Ok((k, v)),
                _ => Err(malformed("request body")),
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(malformed("request body")),
    };
    let req = TypeRequest {
        id,
        source,
        field_sets,
        teams,
    };
    let saved = in_org!(state, signed, organisation, |tx, auth| orders::save_type(
        &tx, &auth, req
    )
    .await, or order_error_response);
    Ok(json_response(type_json(&saved, true)))
}

async fn type_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, id)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (ty, teams) = in_org!(state, signed, organisation, |tx, auth| async {
        let ty = orders::get_type(&tx, &auth, &id, None).await?;
        let teams = orders::live_teams(&tx, &auth).await?;
        Ok::<_, OrderError>((ty, teams))
    }
    .await, or order_error_response);
    let Json::Obj(mut m) = type_json(&ty, true) else {
        unreachable!("an order type is an object")
    };
    m.insert("definition".into(), orders::definition_json(&ty.definition));
    m.insert("live_teams".into(), teams);
    Ok(json_response(Json::Obj(m)))
}

async fn check_type_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["source", "field_sets"])?;
    let Some(Json::Str(source)) = m.remove("source") else {
        return Err(malformed("request body"));
    };
    let field_sets = strings(m.remove("field_sets"))?;
    let answer = in_org!(state, signed, organisation, |tx, auth| orders::check_type(
        &tx,
        &auth,
        &source,
        &field_sets
    )
    .await, or order_error_response);
    Ok(json_response(answer))
}

async fn list(
    state: DesignApiState,
    organisation: String,
    signed: Signed,
    done: bool,
) -> Result<Response, RouteError> {
    let (lines, names) = in_org!(state, signed, organisation, |tx, auth| async {
        let lines = orders::list_orders(&tx, &auth, done, 200).await?;
        let names = orders::opener_names(&tx, &auth, &lines).await?;
        Ok::<_, OrderError>((lines, names))
    }
    .await, or order_error_response);
    Ok(json_response(obj(vec![
        (
            "people",
            Json::Obj(names.into_iter().map(|(k, v)| (k, Json::Str(v))).collect()),
        ),
        (
            "orders",
            Json::Arr(
                lines
                    .into_iter()
                    .map(|l| {
                        obj(vec![
                            ("id", Json::Str(l.id)),
                            ("number", Json::Int(l.number)),
                            ("type", Json::Str(l.type_id)),
                            ("type_version", Json::Int(i64::from(l.type_version))),
                            ("opened_by", Json::Str(l.opened_by)),
                            ("opened_at", Json::Int(l.opened_at)),
                            ("status", Json::Str(l.status)),
                            ("updated_at", Json::Int(l.updated_at)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])))
}

async fn open_orders_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    list(state, organisation, signed, false).await
}

async fn finished_orders_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    list(state, organisation, signed, true).await
}

fn holds_json(held: Vec<orders::HeldBy>, meets: Option<Vec<Vec<usize>>>) -> Json {
    let opt = |v: Option<String>| v.map_or(Json::Null, Json::Str);
    let places = |p: Vec<usize>| Json::Arr(p.into_iter().map(|i| Json::Int(i as i64)).collect());
    let mut meets = meets.map(Vec::into_iter);
    Json::Arr(
        held.into_iter()
            .map(|h| {
                let mut fields = vec![
                    ("order", Json::Str(h.order)),
                    ("number", Json::Int(h.number)),
                    ("code", opt(h.code)),
                    ("name", Json::Str(h.name)),
                    ("job", Json::Str(h.job)),
                    ("job_name", Json::Str(h.job_name)),
                    ("team", Json::Str(h.team)),
                    ("field", Json::Str(h.field)),
                    ("design", Json::Str(h.design)),
                    ("device", Json::Str(h.device)),
                    ("port", opt(h.port)),
                ];
                if let Some(m) = meets.as_mut().and_then(Iterator::next) {
                    fields.push(("meets", places(m)));
                }
                obj(fields)
            })
            .collect(),
    )
}

async fn holds_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let held = in_org!(state, signed, organisation, |tx, auth| orders::held(
        &tx, &auth
    )
    .await, or order_error_response);
    let meets = order_holds::meets(&held);
    Ok(json_response(obj(vec![(
        "holds",
        holds_json(held, Some(meets)),
    )])))
}

async fn holds_meet_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["refs", "except"])?;
    let Some(Json::Arr(items)) = m.remove("refs") else {
        return Err(malformed("refs must be a list"));
    };
    if items.len() > order_holds::MAX_ASKED {
        return Err(malformed("too many refs"));
    }
    let except = match m.remove("except") {
        None | Some(Json::Null) => None,
        Some(Json::Str(s)) => Some(s),
        Some(_) => return Err(malformed("except must be an order id")),
    };
    let mut asked = Vec::with_capacity(items.len());
    for item in items {
        let v = orders::value_from_json(FieldKind::Port, item)
            .and_then(|v| orders::check_value(&v).map(|()| v));
        match v {
            Ok(Value::Ref(r)) => asked.push(r),
            _ => return Err(malformed("a ref is {design, device, port?}")),
        }
    }
    let held = in_org!(state, signed, organisation, |tx, auth| orders::held(
        &tx, &auth
    )
    .await, or order_error_response);
    let meets = order_holds::meeting(&held, &asked, except.as_deref());
    let places = |p: Vec<usize>| Json::Arr(p.into_iter().map(|i| Json::Int(i as i64)).collect());
    Ok(json_response(obj(vec![
        ("holds", holds_json(held, None)),
        ("meets", Json::Arr(meets.into_iter().map(places).collect())),
    ])))
}

async fn open_order_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["type", "answers"])?;
    let Some(Json::Str(type_id)) = m.remove("type") else {
        return Err(malformed("request body"));
    };
    let answers = match m.remove("answers") {
        None | Some(Json::Null) => BTreeMap::new(),
        Some(Json::Obj(a)) => a,
        Some(_) => return Err(malformed("request body")),
    };
    let view = in_org!(state, signed, organisation, |tx, auth| async {
        let view = orders::open_order(&tx, &auth, &type_id, answers).await?;
        // ADR-0085: the receipt, to the person who placed it.
        order_notice(&tx, &auth, &view, NoticeKind::OrderPlaced).await;
        orders::describe(&tx, &auth, &view).await
    }
    .await, or order_error_response);
    Ok(json_response(view))
}

/// An order notice to the person who placed the order: the receipt, or that it finished. Not
/// when they finished it themselves.
async fn order_notice(
    tx: &deadpool_postgres::Transaction<'_>,
    auth: &crate::grants::Authority<'_>,
    view: &orders::OrderView,
    kind: NoticeKind,
) {
    let actor = auth.ctx.actor().to_string();
    let opener = view.order.opened_by().to_string();
    if kind == NoticeKind::OrderDone && opener == actor {
        return;
    }
    let by = match tx
        .query_opt("SELECT display_name FROM accounts WHERE id = $1", &[&actor])
        .await
    {
        Ok(Some(r)) if kind == NoticeKind::OrderDone => Some(r.get::<_, String>(0)),
        _ => None,
    };
    let notice = notices::Notice {
        account: opener,
        organisation: auth.ctx.tenant().to_string(),
        kind,
        number: view.number,
        title: view.order.definition().name.clone(),
        by,
    };
    notices::guarded(tx, "order notice", notices::send(tx, auth.ring, &notice)).await;
}

async fn order_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, id)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let view = in_org!(state, signed, organisation, |tx, auth| async {
        let view = orders::get_order(&tx, &auth, &id).await?;
        orders::describe(&tx, &auth, &view).await
    }
    .await, or order_error_response);
    Ok(json_response(view))
}

/// An AI note's refusal as an order's: not found stays not found, a store failure is one.
fn ai_note_error(e: crate::ai::AiError) -> OrderError {
    use crate::ai::AiError;
    match e {
        AiError::NotFound => OrderError::NotFound,
        AiError::Db(e) => e.into(),
        AiError::Keys(e) => e.into(),
        AiError::Crypto(e) => e.into(),
        other => {
            tracing::warn!(error = %other, "an AI order note could not be read");
            OrderError::Malformed("AI order notes")
        }
    }
}

/// The waiting notes the signed-in person's own AI connections left on this order's jobs.
async fn ai_notes_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, id)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let notes = in_org!(state, signed, organisation, |tx, auth| async {
        // Anyone who may read the order may ask; the notes are still only the caller's own.
        orders::get_order(&tx, &auth, &id).await?;
        crate::ai_order_notes::for_order(&tx, &auth, &id)
            .await
            .map_err(ai_note_error)
    }
    .await, or order_error_response);
    Ok(json_response(notes))
}

/// Dismiss one of the signed-in person's AI notes: what the AI wrote is sealed over with nothing.
async fn dismiss_ai_note_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, id, note)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let done = in_org!(state, signed, organisation, |tx, auth| async {
        crate::ai_order_notes::dismiss(&tx, &auth, &id, &note)
            .await
            .map_err(ai_note_error)?;
        Ok::<Json, OrderError>(obj(vec![("dismissed", Json::Bool(true))]))
    }
    .await, or order_error_response);
    Ok(json_response(done))
}

async fn act_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, id)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(
        &signed.body,
        &[
            "action", "job", "step", "done", "field", "value", "reason", "stage", "to", "design",
            "plan",
        ],
    )?;
    let Some(Json::Str(word)) = m.remove("action") else {
        return Err(malformed("request body"));
    };
    let view = in_org!(state, signed, organisation, |tx, auth| async {
        let was_open = tx
            .query_opt(
                "SELECT 1 FROM orders WHERE organisation_id = $1 AND id = $2 AND status = 'open'",
                &[&auth.ctx.tenant().to_string(), &id],
            )
            .await?
            .is_some();
        let view = orders::act(&tx, &auth, &id, &word, m).await?;
        if was_open && view.order.status() != fathom_orders::engine::OrderStatus::Open {
            order_notice(&tx, &auth, &view, NoticeKind::OrderDone).await;
        }
        orders::describe(&tx, &auth, &view).await
    }
    .await, or order_error_response);
    Ok(json_response(view))
}
