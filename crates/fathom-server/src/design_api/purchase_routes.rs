//! Purchases' routes (ADR-0111). The rules are in `crate::purchases`, `crate::purchase_grants`
//! and `crate::purchase_access`; these are plumbing. Every route answers only after
//! `purchase_access::require`, in the transaction that reads or writes.
//!
//! Every answer about suppliers or purchases carries `"level"`, the caller's own. Someone with
//! Receive alone is answered the purchase with no price field in it; `"price"` on each line,
//! `"priceVersion"`, `"pricedBy"` and `"pricedAt"` are there for Read and Edit only.
//!
//! - `GET|POST /organisations/{o}/purchase-suppliers`: `{"suppliers": [{id, name, version}]}`;
//!   create takes `{"name"}`.
//! - `POST /organisations/{o}/purchase-suppliers/{supplier}/rename`: `{"name", "ifVersion"}`.
//! - `GET|POST /organisations/{o}/purchases`: the list; create takes `{"supplier",
//!   "poNumber"?, "deliverTo"?, "contact"?}`.
//! - `GET|POST .../purchases/{purchase}`: one; a change takes `{"ifVersion", "supplier",
//!   "poNumber", "deliverTo", "contact"}`, all of them.
//! - `POST .../{purchase}/close`, `/reopen`, `/void`: `{"ifVersion"}`.
//! - `POST .../{purchase}/lines`: `{"ifVersion", "quantity", "part"?, "model"?,
//!   "description"?, "useAt"?, "note"?}`; `.../lines/{line}` takes the same, all of them.
//! - `POST .../{purchase}/lines/{line}/price`: `{"ifPriceVersion", "amount", "currency"}`.
//! - A clash answers 409 `{"clash": "po"|"supplier", "id"}`.
//! - `GET /organisations/{o}/purchase-grants`, `POST .../propose` with `{"subject", "sort",
//!   "level": [..], "ends", "covers": [..], "key"}`, and `POST .../sign` with the proposal's
//!   fields and `"signature"`. A root Steward's.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Path as PathExtractor, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;

use super::body::{fpr, malformed, need_int, need_str, opt_str, signature};
use super::{
    authority_refusal_response, begin_org, json_response, object_body, DesignApiState, RouteError,
    Signed,
};
use crate::crypto::{hex, unhex};
use crate::grants::Authority;
use crate::purchase_grants::{self, GrantProposal, GrantRequest, GrantView, Level, Sort};
use crate::purchases::{
    self, Answer, Clash, Header, LineText, Price, PurchaseError, PurchaseView, Turn,
};
use crate::sessions::SessionError;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route(
            "/organisations/{organisation}/purchase-suppliers",
            get(suppliers_handler).post(create_supplier_handler),
        )
        .route(
            "/organisations/{organisation}/purchase-suppliers/{supplier}/rename",
            post(rename_supplier_handler),
        )
        .route(
            "/organisations/{organisation}/purchases",
            get(list_handler).post(create_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}",
            get(read_handler).post(change_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/close",
            post(close_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/reopen",
            post(reopen_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/void",
            post(void_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/lines",
            post(add_line_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/lines/{line}",
            post(change_line_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/lines/{line}/price",
            post(price_handler),
        )
        .route(
            "/organisations/{organisation}/purchase-grants",
            get(grants_handler),
        )
        .route(
            "/organisations/{organisation}/purchase-grants/propose",
            post(propose_handler),
        )
        .route(
            "/organisations/{organisation}/purchase-grants/sign",
            post(sign_handler),
        )
}

pub(super) fn purchase_error_response(e: PurchaseError) -> Response {
    match e {
        PurchaseError::Authority(inner) => authority_refusal_response(&inner),
        PurchaseError::Invalid(_) | PurchaseError::LooksSecret(_) => {
            (StatusCode::UNPROCESSABLE_ENTITY, format!("{e}\n")).into_response()
        }
        PurchaseError::Clash { what, id } => {
            let what = match what {
                Clash::Supplier => "supplier",
                Clash::PoNumber => "po",
            };
            let body = object(vec![("clash", text(what)), ("id", text(&id))]);
            (
                StatusCode::CONFLICT,
                [(header::CONTENT_TYPE, "application/json")],
                body.to_canonical_bytes(),
            )
                .into_response()
        }
        PurchaseError::State(_) | PurchaseError::Changed { .. } | PurchaseError::Full(_) => {
            (StatusCode::CONFLICT, format!("{e}\n")).into_response()
        }
        _ => {
            tracing::error!(reason = %e, "a Purchases request failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "refused\n").into_response()
        }
    }
}

fn text(s: &str) -> Json {
    Json::Str(s.to_string())
}

fn object(fields: Vec<(&str, Json)>) -> Json {
    Json::Obj(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn level_json(levels: &BTreeSet<Level>) -> Json {
    Json::Arr(levels.iter().map(|l| text(l.as_str())).collect())
}

fn answered<T>(key: &str, answer: Answer<T>, body: impl FnOnce(T) -> Json) -> Response {
    json_response(object(vec![
        ("level", level_json(&answer.levels)),
        (key, body(answer.body)),
    ]))
}

fn purchase(answer: Answer<PurchaseView>) -> Response {
    answered("purchase", answer, |v| v.to_json())
}

/// A path id that is not an id is a thing that is not there.
fn id(raw: &str) -> Result<String, RouteError> {
    fathom_id::Ulid::decode(raw)
        .map(|u| u.to_string())
        .map_err(|_| PurchaseError::Authority(crate::grants::AuthorityError::NotAuthorised).into())
}

/// Absent is empty.
fn words(m: &mut BTreeMap<String, Json>, key: &str) -> Result<String, RouteError> {
    Ok(opt_str(m, key)?.unwrap_or_default())
}

// ---- suppliers ----

async fn suppliers_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::list_suppliers(&tx, &auth).await?
    });
    Ok(answered("suppliers", out, |all| {
        Json::Arr(all.iter().map(|s| s.to_json()).collect())
    }))
}

async fn create_supplier_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, &["name"])?;
    let name = need_str(&mut m, "name")?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::create_supplier(&tx, &auth, &name).await?
    });
    Ok(answered("supplier", out, |s| s.to_json()))
}

async fn rename_supplier_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, supplier)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let supplier = id(&supplier)?;
    let mut m = object_body(&signed.body, &["name", "ifVersion"])?;
    let name = need_str(&mut m, "name")?;
    let version = need_int(&mut m, "ifVersion")?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::rename_supplier(&tx, &auth, &supplier, version, &name).await?
    });
    Ok(answered("supplier", out, |s| s.to_json()))
}

// ---- purchases ----

async fn list_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::list(&tx, &auth).await?
    });
    Ok(answered("purchases", out, |all| {
        Json::Arr(all.iter().map(|p| p.to_json()).collect())
    }))
}

async fn read_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let which = id(&which)?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::read(&tx, &auth, &which).await?
    });
    Ok(purchase(out))
}

async fn create_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(
        &signed.body,
        &["supplier", "poNumber", "deliverTo", "contact"],
    )?;
    let supplier = need_str(&mut m, "supplier")?;
    let header = Header {
        po_number: words(&mut m, "poNumber")?,
        deliver_to: words(&mut m, "deliverTo")?,
        contact: words(&mut m, "contact")?,
    };
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::create(&tx, &auth, &supplier, &header).await?
    });
    Ok(purchase(out))
}

async fn change_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let which = id(&which)?;
    let mut m = object_body(
        &signed.body,
        &["ifVersion", "supplier", "poNumber", "deliverTo", "contact"],
    )?;
    let version = need_int(&mut m, "ifVersion")?;
    let supplier = need_str(&mut m, "supplier")?;
    let header = Header {
        po_number: need_str(&mut m, "poNumber")?,
        deliver_to: need_str(&mut m, "deliverTo")?,
        contact: need_str(&mut m, "contact")?,
    };
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::change(&tx, &auth, &which, version, &supplier, &header).await?
    });
    Ok(purchase(out))
}

async fn turned(
    state: DesignApiState,
    organisation: String,
    which: String,
    signed: Signed,
    turn: Turn,
) -> Result<Response, RouteError> {
    let which = id(&which)?;
    let mut m = object_body(&signed.body, &["ifVersion"])?;
    let version = need_int(&mut m, "ifVersion")?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::turn(&tx, &auth, &which, version, turn).await?
    });
    Ok(purchase(out))
}

async fn close_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    turned(state, organisation, which, signed, Turn::Close).await
}

async fn reopen_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    turned(state, organisation, which, signed, Turn::Reopen).await
}

async fn void_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    turned(state, organisation, which, signed, Turn::Void).await
}

// ---- lines and prices ----

const LINE_FIELDS: &[&str] = &[
    "ifVersion",
    "part",
    "model",
    "description",
    "quantity",
    "useAt",
    "note",
];

async fn add_line_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let which = id(&which)?;
    let mut m = object_body(&signed.body, LINE_FIELDS)?;
    let version = need_int(&mut m, "ifVersion")?;
    let line = LineText {
        part: words(&mut m, "part")?,
        model: words(&mut m, "model")?,
        description: words(&mut m, "description")?,
        quantity: need_int(&mut m, "quantity")?,
        use_at: words(&mut m, "useAt")?,
        note: words(&mut m, "note")?,
    };
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::add_line(&tx, &auth, &which, version, &line).await?
    });
    Ok(purchase(out))
}

async fn change_line_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, line_id)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, line_id) = (id(&which)?, id(&line_id)?);
    let mut m = object_body(&signed.body, LINE_FIELDS)?;
    let version = need_int(&mut m, "ifVersion")?;
    let line = LineText {
        part: need_str(&mut m, "part")?,
        model: need_str(&mut m, "model")?,
        description: need_str(&mut m, "description")?,
        quantity: need_int(&mut m, "quantity")?,
        use_at: need_str(&mut m, "useAt")?,
        note: need_str(&mut m, "note")?,
    };
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::change_line(&tx, &auth, &which, &line_id, version, &line).await?
    });
    Ok(purchase(out))
}

async fn price_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, line_id)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, line_id) = (id(&which)?, id(&line_id)?);
    let mut m = object_body(&signed.body, &["ifPriceVersion", "amount", "currency"])?;
    let version = need_int(&mut m, "ifPriceVersion")?;
    let price = Price {
        amount: need_str(&mut m, "amount")?,
        currency: need_str(&mut m, "currency")?,
    };
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::set_price(&tx, &auth, &which, &line_id, version, &price).await?
    });
    Ok(purchase(out))
}

// ---- grants ----

fn strings(m: &mut BTreeMap<String, Json>, key: &str) -> Result<Vec<String>, RouteError> {
    let Some(Json::Arr(items)) = m.remove(key) else {
        return Err(malformed("request body"));
    };
    items
        .into_iter()
        .map(|item| match item {
            Json::Str(s) => Ok(s),
            _ => Err(malformed("request body")),
        })
        .collect()
}

/// A level as a list of its parts, each once.
fn level_field(m: &mut BTreeMap<String, Json>) -> Result<BTreeSet<Level>, RouteError> {
    let mut levels = BTreeSet::new();
    for part in strings(m, "level")? {
        let level = Level::parse(&part).ok_or_else(|| malformed("level"))?;
        if !levels.insert(level) {
            return Err(malformed("level"));
        }
    }
    Ok(levels)
}

fn sort_field(m: &mut BTreeMap<String, Json>) -> Result<Sort, RouteError> {
    Sort::parse(&need_str(m, "sort")?).ok_or_else(|| malformed("sort"))
}

fn string_list(items: &[String]) -> Json {
    Json::Arr(items.iter().map(|s| text(s)).collect())
}

fn proposal_json(p: &GrantProposal) -> Json {
    object(vec![
        ("act_id", text(&p.act_id)),
        ("subject", text(&p.subject)),
        ("sort", text(p.sort.as_str())),
        ("level", level_json(&p.level)),
        ("ends", Json::Int(p.ends_unix)),
        ("covers", string_list(&p.covers)),
        ("signer", text(&p.signer)),
        ("signer_key_fpr", text(&hex(&p.signer_key_fpr))),
        ("at", Json::Int(p.at_unix)),
        ("auth_epoch", Json::Int(i64::from(p.auth_epoch))),
        ("root_fpr", text(&hex(&p.root_fpr))),
        ("bytes", text(&hex(&p.bytes))),
    ])
}

fn grant_json(g: &GrantView) -> Json {
    let members = g
        .members
        .iter()
        .map(|m| {
            object(vec![
                ("account", text(&m.account)),
                ("name", text(&m.name)),
                ("act", text(&m.act_id)),
                ("covered", Json::Bool(m.covered)),
            ])
        })
        .collect();
    object(vec![
        ("act", text(&g.act_id)),
        ("subject", text(&g.subject)),
        ("sort", text(g.sort.as_str())),
        ("name", text(&g.name)),
        ("level", level_json(&g.level)),
        ("ends", Json::Int(g.ends_unix)),
        ("signedBy", text(&g.signed_by)),
        ("at", Json::Int(g.at_unix)),
        ("counts", Json::Bool(g.counts)),
        ("ended", Json::Bool(g.ended)),
        ("members", Json::Arr(members)),
    ])
}

async fn grants_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let all = in_org!(state, signed, organisation, |tx, auth| {
        purchase_grants::list(&tx, &auth)
            .await
            .map_err(PurchaseError::from)?
    });
    Ok(json_response(object(vec![(
        "grants",
        Json::Arr(all.iter().map(grant_json).collect()),
    )])))
}

async fn propose_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(
        &signed.body,
        &["subject", "sort", "level", "ends", "covers", "key"],
    )?;
    let request = GrantRequest {
        subject: need_str(&mut m, "subject")?,
        sort: sort_field(&mut m)?,
        level: level_field(&mut m)?,
        ends_unix: need_int(&mut m, "ends")?,
        covers: strings(&mut m, "covers")?,
    };
    let key = fpr(&need_str(&mut m, "key")?)?;
    let proposal = in_org!(state, signed, organisation, |tx, auth| {
        purchase_grants::propose(&tx, &auth, &request, &key)
            .await
            .map_err(PurchaseError::from)?
    });
    Ok(json_response(proposal_json(&proposal)))
}

const SIGN_FIELDS: &[&str] = &[
    "act_id",
    "subject",
    "sort",
    "level",
    "ends",
    "covers",
    "signer",
    "signer_key_fpr",
    "at",
    "auth_epoch",
    "root_fpr",
    "signature",
];

async fn sign_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(&signed.body, SIGN_FIELDS)?;
    let act_id = fathom_id::Ulid::decode(&need_str(&mut m, "act_id")?)
        .map_err(|_| malformed("act id"))?
        .to_string();
    let covers = strings(&mut m, "covers")?;
    let proposal = GrantProposal {
        act_id,
        subject: need_str(&mut m, "subject")?,
        sort: sort_field(&mut m)?,
        level: level_field(&mut m)?,
        ends_unix: need_int(&mut m, "ends")?,
        covers,
        signer: need_str(&mut m, "signer")?,
        signer_key_fpr: fpr(&need_str(&mut m, "signer_key_fpr")?)?,
        at_unix: need_int(&mut m, "at")?,
        auth_epoch: i32::try_from(need_int(&mut m, "auth_epoch")?)
            .map_err(|_| malformed("auth epoch"))?,
        root_fpr: unhex(&need_str(&mut m, "root_fpr")?)
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .ok_or_else(|| malformed("root fingerprint"))?,
        // Rebuilt from the fields, never taken from the request.
        bytes: Vec::new(),
    };
    let signature = signature(&mut m)?;
    let act = in_org!(state, signed, organisation, |tx, auth| {
        purchase_grants::commit(&tx, &auth, &proposal, &signature)
            .await
            .map_err(PurchaseError::from)?
    });
    Ok(json_response(object(vec![("act", text(&act))])))
}
