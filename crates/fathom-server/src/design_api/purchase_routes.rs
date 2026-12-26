//! Purchases' routes (ADR-0111). The rules are in `crate::purchases`, `crate::purchase_grants`
//! and `crate::purchase_access`; these are plumbing. Every route answers only after
//! `purchase_access::require`, in the transaction that reads or writes.
//!
//! Every answer about suppliers or purchases carries `"level"`, the caller's own. Someone with
//! Receive alone is answered the purchase with no price field in it; `"price"` on each line,
//! `"priceVersion"`, `"pricedBy"` and `"pricedAt"` are there for Read and Edit only.
//!
//! A purchase also has `"typedSupplier"` (until a supplier is joined), `"slips"` and `"files"`,
//! and each line `"received"`, `"owed"`, `"backorder"` and `"backorderDiffers"`. `"quantity"`
//! and `"owed"` are null on a line a slip started. A receiver's `"files"` are the `slip` ones not
//! deleted; Read and Edit are listed every file, each with `"kind"` and `"revision"`.
//!
//! - `GET|POST /organisations/{o}/purchase-suppliers`: `{"suppliers": [{id, name, version}]}`;
//!   create takes `{"name"}`.
//! - `POST /organisations/{o}/purchase-suppliers/{supplier}/rename`: `{"name", "ifVersion"}`.
//! - `GET|POST /organisations/{o}/purchases`: the list; create takes `{"supplier",
//!   "poNumber"?, "deliverTo"?, "contact"?, "orderedOn"?, "dueOn"?, "supplierOrder"?,
//!   "reference"?}`. The list is `{"purchases": [{id, version, state, supplier, typedSupplier,
//!   poNumber, dueOn, lines, useAt: [..], owed, lastSlip: null | {at, receivedOn}, createdAt,
//!   updatedAt}]}`; `"owed"` is null when no line has an ordered quantity. Read and Edit also
//!   have `"total"`: null | {amount, currency}, the ordered quantities at their prices, null
//!   when an ordered line has no price or two currencies are mixed. A receiver has no such key.
//! - `GET|POST .../purchases/{purchase}`: one; a change takes `{"ifVersion", "supplier",
//!   "poNumber", "deliverTo", "contact", "orderedOn", "dueOn", "supplierOrder",
//!   "reference"}`, all of them. Dates are `YYYY-MM-DD` or empty.
//! - `POST .../{purchase}/close`, `/reopen`, `/void`: `{"ifVersion"}`.
//! - `POST .../{purchase}/lines`: `{"ifVersion", "quantity", "part"?, "model"?,
//!   "description"?, "useAt"?, "note"?, "number"?, "condition"?}`; `.../lines/{line}` takes the
//!   same, all of them. `"number"` is the supplier's own line number; `"condition"` is empty,
//!   `new`, `refurbished` or `used`.
//! - `POST .../{purchase}/lines/{line}/price`: `{"ifPriceVersion", "amount", "currency"}`.
//! - A clash answers 409 `{"clash": "po"|"supplier", "id"}`; a slip already recorded,
//!   `{"clash": "slip", "recorded": {slip, purchase, supplier, number, units, by, byName,
//!   at}}`; "Is it one of these?", `{"question": [those]}`, and nothing was saved. Send again
//!   with `"shown"` naming their slip ids.
//! - `POST /organisations/{o}/purchase-slips`, a purchase started from a slip:
//!   `{"receiveId", "supplierName", "number", "shippedOn"?, "receivedOn"?, "carrier"?,
//!   "lines": [{part, model, description, note, number, condition, backorder?}], "units":
//!   [{"line": place in "lines", "serial"?}], "shown"?, "reason"?}`.
//! - `POST .../{purchase}/slips`: `{"receiveId", "ifVersion", "number", "shippedOn"?,
//!   "receivedOn"?, "carrier"?, "units": [{"line": id, "serial"?} | {"newLine": place in
//!   "newLines", "serial"?}], "newLines"?: [{part, model, description, note, number, condition,
//!   backorder?}], "backorders"?: [{line, count}], "shown"?, "reason"?}`.
//!   Both answer `{"level", "received": {"purchase", "slip": id}}`.
//! - `GET .../{purchase}/slips/{slip}`: the slip and its units. Each unit has `"state"`
//!   (`waiting`, `unsorted`, `placed`, `gone`), `"design"`, `"node"`, `"entry"` (null to anyone
//!   who cannot read that design), `"checked"` (whether the design was opened to see the node
//!   is live), `"claimUntil"`, `"claimMine"` and `"placedMine"` (the caller placed it).
//! - `POST .../slips/{slip}/number`: `{"ifVersion", "number", "shippedOn", "receivedOn",
//!   "carrier", "reason"?}`; `/units`: `{"ifVersion",
//!   "units": [{"id"?, "line", "serial"?}], "backorders"?}`, the slip as it should be; `/void`:
//!   `{"ifVersion"}`. `ifVersion` is the purchase's.
//! - `POST .../{purchase}/files?kind=order|slip|slip_priced`: the body is
//!   `u32_le(name length) ‖ name ‖ file bytes`. Answers `{"level", "added": {"purchase",
//!   "file": id or null}}`.
//! - `GET .../{purchase}/files/{file}`: a download. `POST .../files/{file}/kind`:
//!   `{"ifRevision", "kind"}`; `/delete`: `{"ifRevision"}`.
//! - A purchase change also takes `"reason"?`: Edit only, it joins a supplier although one of
//!   the slips is then there twice.
//! - `GET .../{purchase}/units/{unit}`: `{"level", "unit": {id, state, design, node, entry,
//!   checked, claimUntil, claimMine, placedMine}}`. `POST .../units/{unit}/take-back`: `{}`; `/put-back`:
//!   `{"reason"}`. Both answer the same shape.
//! - `POST /organisations/{o}/designs/{d}/purchase-claims`: `{"items": [{"unit" or "entry": id,
//!   "kind": "stock-item"|"chassis"}]}`, answers `{"claims": [{unit or entry, node, until}]}`;
//!   `.../release`: `{"nodes": [..]}`, answers `{"released": [..]}`. Refused units answer 409
//!   `{"refused": [{unit or entry, why}]}`.
//! - `GET|POST .../designs/{d}/purchase-offers`: the waiting entries made from units,
//!   `{"offers": [{entry, part, model, serial, addedBy, addedByName, createdAt, stale,
//!   claimUntil, claimMine}]}`; POST takes `{"units": [..]}` and answers `{"level", "offered":
//!   [{unit, entry}]}`. `POST .../purchase-offers/{entry}/discard`: `{}`.
//! - `GET .../designs/{d}/came-from/{node}`: `{"level", "cameFrom": null or {purchase, slip,
//!   unit, supplier, poNumber, slipNumber, receivedBy, receivedByName, receivedAt}}`.
//!   `receivedByName`, like a recorded slip's `byName`, is empty for someone who has left.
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
    authority_refusal_response, begin_org, design_error_response, download_response, json_response,
    object_body, parse_design, DesignApiState, RouteError, Signed,
};
use crate::crypto::{hex, unhex};
use crate::designs::DesignError;
use crate::grants::Authority;
use crate::purchase_files::{self, Kind, MAX_NAME_CHARS};
use crate::purchase_grants::{self, GrantProposal, GrantRequest, GrantView, Level, Sort};
use crate::purchase_slips::{
    self, Backorder, Delivery, NewUnit, Receive, Received, Start, StartLine, StartUnit, UnitEdit,
};
use crate::purchase_units::{self, ClaimFrom, ClaimItem, NodeChoice};
use crate::purchases::{
    self, Answer, Clash, Header, LineText, Price, PurchaseError, PurchaseView, Turn,
};
use crate::sessions::SessionError;

/// A name's bytes: its characters at UTF-8's widest.
const MAX_NAME_BYTES: usize = MAX_NAME_CHARS * 4;

/// The most an upload's body holds: the length, the name and the file.
pub(super) const MAX_FILE_BODY: usize = 4 + MAX_NAME_BYTES + purchase_files::MAX_FILE_BYTES;

/// True for the upload route, `POST .../purchases/{purchase}/files`. Path shape only.
pub(super) fn is_upload_route(method: &str, path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    method == "POST"
        && matches!(
            segments.as_slice(),
            [
                "organisations",
                _organisation,
                "purchases",
                _purchase,
                "files"
            ]
        )
}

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
            "/organisations/{organisation}/purchase-slips",
            post(start_slip_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/slips",
            post(record_slip_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/slips/{slip}",
            get(read_slip_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/slips/{slip}/number",
            post(slip_number_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/slips/{slip}/units",
            post(slip_units_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/slips/{slip}/void",
            post(slip_void_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/files",
            post(add_file_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/files/{file}",
            get(read_file_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/files/{file}/kind",
            post(file_kind_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/files/{file}/delete",
            post(delete_file_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/units/{unit}",
            get(read_unit_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/units/{unit}/take-back",
            post(take_back_handler),
        )
        .route(
            "/organisations/{organisation}/purchases/{purchase}/units/{unit}/put-back",
            post(put_back_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/purchase-claims",
            post(claim_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/purchase-claims/release",
            post(release_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/purchase-offers",
            get(offers_handler).post(offer_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/purchase-offers/{entry}/discard",
            post(discard_offer_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/came-from/{node}",
            get(came_from_handler),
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
        PurchaseError::Invalid(_)
        | PurchaseError::LooksSecret(_)
        | PurchaseError::FileRefused(_) => {
            (StatusCode::UNPROCESSABLE_ENTITY, format!("{e}\n")).into_response()
        }
        PurchaseError::SlipRecorded(found) => conflict(object(vec![
            ("clash", text("slip")),
            ("recorded", found.to_json()),
        ])),
        PurchaseError::Units(refused) => conflict(object(vec![(
            "refused",
            Json::Arr(refused.iter().map(|r| r.to_json()).collect()),
        )])),
        // An offer is an Unsorted entry, with that list's caps.
        PurchaseError::Store(
            inner @ (DesignError::UnsortedCap(_)
            | DesignError::UnsortedConflict { .. }
            | DesignError::NoSuchUnsorted),
        ) => design_error_response(inner),
        PurchaseError::Question(found) => conflict(object(vec![(
            "question",
            Json::Arr(found.iter().map(|c| c.to_json()).collect()),
        )])),
        PurchaseError::Clash { what, id } => {
            let what = match what {
                Clash::Supplier => "supplier",
                Clash::PoNumber => "po",
            };
            conflict(object(vec![("clash", text(what)), ("id", text(&id))]))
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

fn conflict(body: Json) -> Response {
    (
        StatusCode::CONFLICT,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_canonical_bytes(),
    )
        .into_response()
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
    Ok(answered("purchases", out, |all| all.to_json()))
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
        &[
            "supplier",
            "poNumber",
            "deliverTo",
            "contact",
            "orderedOn",
            "dueOn",
            "supplierOrder",
            "reference",
        ],
    )?;
    let supplier = need_str(&mut m, "supplier")?;
    let header = Header {
        po_number: words(&mut m, "poNumber")?,
        deliver_to: words(&mut m, "deliverTo")?,
        contact: words(&mut m, "contact")?,
        ordered_on: words(&mut m, "orderedOn")?,
        due_on: words(&mut m, "dueOn")?,
        supplier_order: words(&mut m, "supplierOrder")?,
        reference: words(&mut m, "reference")?,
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
        &[
            "ifVersion",
            "supplier",
            "poNumber",
            "deliverTo",
            "contact",
            "orderedOn",
            "dueOn",
            "supplierOrder",
            "reference",
            "reason",
        ],
    )?;
    let version = need_int(&mut m, "ifVersion")?;
    let supplier = need_str(&mut m, "supplier")?;
    let header = Header {
        po_number: need_str(&mut m, "poNumber")?,
        deliver_to: need_str(&mut m, "deliverTo")?,
        contact: need_str(&mut m, "contact")?,
        ordered_on: need_str(&mut m, "orderedOn")?,
        due_on: need_str(&mut m, "dueOn")?,
        supplier_order: need_str(&mut m, "supplierOrder")?,
        reference: need_str(&mut m, "reference")?,
    };
    let reason = words(&mut m, "reason")?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchases::change(&tx, &auth, &which, version, &supplier, &header, &reason).await?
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
    "number",
    "condition",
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
        number: words(&mut m, "number")?,
        condition: words(&mut m, "condition")?,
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
        number: need_str(&mut m, "number")?,
        condition: need_str(&mut m, "condition")?,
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

// ---- slips ----

/// A list of objects, each with only the keys allowed. Absent is empty.
fn objects(
    m: &mut BTreeMap<String, Json>,
    key: &str,
    allowed: &[&str],
) -> Result<Vec<BTreeMap<String, Json>>, RouteError> {
    match m.remove(key) {
        None => Ok(Vec::new()),
        Some(Json::Arr(items)) => items
            .into_iter()
            .map(|item| match item {
                Json::Obj(o) if o.keys().all(|k| allowed.contains(&k.as_str())) => Ok(o),
                _ => Err(malformed("request body")),
            })
            .collect(),
        Some(_) => Err(malformed("request body")),
    }
}

fn optional_strings(m: &mut BTreeMap<String, Json>, key: &str) -> Result<Vec<String>, RouteError> {
    if m.contains_key(key) {
        strings(m, key)
    } else {
        Ok(Vec::new())
    }
}

fn backorder_list(m: &mut BTreeMap<String, Json>) -> Result<Vec<Backorder>, RouteError> {
    objects(m, "backorders", &["line", "count"])?
        .into_iter()
        .map(|mut b| {
            Ok(Backorder {
                line: need_str(&mut b, "line")?,
                count: need_int(&mut b, "count")?,
            })
        })
        .collect()
}

/// Lines as a slip prints them. Absent is none.
fn slip_line_list(m: &mut BTreeMap<String, Json>, key: &str) -> Result<Vec<StartLine>, RouteError> {
    objects(
        m,
        key,
        &[
            "part",
            "model",
            "description",
            "note",
            "number",
            "condition",
            "backorder",
        ],
    )?
    .into_iter()
    .map(|mut l| {
        let backorder = match l.remove("backorder") {
            None | Some(Json::Null) => None,
            Some(Json::Int(n)) => Some(n),
            Some(_) => return Err(malformed("request body")),
        };
        Ok(StartLine {
            part: words(&mut l, "part")?,
            model: words(&mut l, "model")?,
            description: words(&mut l, "description")?,
            note: words(&mut l, "note")?,
            number: words(&mut l, "number")?,
            condition: words(&mut l, "condition")?,
            backorder,
        })
    })
    .collect()
}

fn received(answer: Answer<Received>) -> Response {
    answered("received", answer, |r| {
        object(vec![
            ("purchase", r.purchase.to_json()),
            ("slip", text(&r.slip)),
        ])
    })
}

async fn record_slip_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let which = id(&which)?;
    let mut m = object_body(
        &signed.body,
        &[
            "receiveId",
            "ifVersion",
            "number",
            "shippedOn",
            "receivedOn",
            "carrier",
            "units",
            "newLines",
            "backorders",
            "shown",
            "reason",
        ],
    )?;
    let receive = Receive {
        receive_id: need_str(&mut m, "receiveId")?,
        if_version: need_int(&mut m, "ifVersion")?,
        number: words(&mut m, "number")?,
        delivery: Delivery {
            shipped_on: words(&mut m, "shippedOn")?,
            received_on: words(&mut m, "receivedOn")?,
            carrier: words(&mut m, "carrier")?,
        },
        units: objects(&mut m, "units", &["line", "newLine", "serial"])?
            .into_iter()
            .map(|mut u| {
                // One or the other: a line there is, or one this slip adds.
                let new_line = match u.remove("newLine") {
                    None => None,
                    Some(Json::Int(n)) => {
                        Some(usize::try_from(n).map_err(|_| malformed("request body"))?)
                    }
                    Some(_) => return Err(malformed("request body")),
                };
                let line = match new_line {
                    None => need_str(&mut u, "line")?,
                    Some(_) => words(&mut u, "line")?,
                };
                Ok(NewUnit {
                    line,
                    new_line,
                    serial: words(&mut u, "serial")?,
                })
            })
            .collect::<Result<_, RouteError>>()?,
        new_lines: slip_line_list(&mut m, "newLines")?,
        backorders: backorder_list(&mut m)?,
        shown: optional_strings(&mut m, "shown")?,
        reason: words(&mut m, "reason")?,
    };
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_slips::record(&tx, &auth, &which, &receive).await?
    });
    Ok(received(out))
}

async fn start_slip_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut m = object_body(
        &signed.body,
        &[
            "receiveId",
            "supplierName",
            "number",
            "shippedOn",
            "receivedOn",
            "carrier",
            "lines",
            "units",
            "shown",
            "reason",
        ],
    )?;
    let lines = slip_line_list(&mut m, "lines")?;
    let units = objects(&mut m, "units", &["line", "serial"])?
        .into_iter()
        .map(|mut u| {
            Ok(StartUnit {
                line: usize::try_from(need_int(&mut u, "line")?)
                    .map_err(|_| malformed("request body"))?,
                serial: words(&mut u, "serial")?,
            })
        })
        .collect::<Result<_, RouteError>>()?;
    let start = Start {
        receive_id: need_str(&mut m, "receiveId")?,
        supplier_name: need_str(&mut m, "supplierName")?,
        number: words(&mut m, "number")?,
        delivery: Delivery {
            shipped_on: words(&mut m, "shippedOn")?,
            received_on: words(&mut m, "receivedOn")?,
            carrier: words(&mut m, "carrier")?,
        },
        lines,
        units,
        shown: optional_strings(&mut m, "shown")?,
        reason: words(&mut m, "reason")?,
    };
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_slips::start_from_slip(&tx, &auth, &start).await?
    });
    Ok(received(out))
}

async fn read_slip_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, slip)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, slip) = (id(&which)?, id(&slip)?);
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_slips::read(&tx, &auth, Some(&state.live.heads), &which, &slip).await?
    });
    Ok(answered("slip", out, |s| s.to_json()))
}

async fn slip_number_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, slip)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, slip) = (id(&which)?, id(&slip)?);
    let mut m = object_body(
        &signed.body,
        &[
            "ifVersion",
            "number",
            "shippedOn",
            "receivedOn",
            "carrier",
            "reason",
        ],
    )?;
    let version = need_int(&mut m, "ifVersion")?;
    let number = need_str(&mut m, "number")?;
    // All of them: one left out is not one emptied.
    let delivery = Delivery {
        shipped_on: need_str(&mut m, "shippedOn")?,
        received_on: need_str(&mut m, "receivedOn")?,
        carrier: need_str(&mut m, "carrier")?,
    };
    let reason = words(&mut m, "reason")?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_slips::correct_number(
            &tx, &auth, &which, &slip, version, &number, &delivery, &reason,
        )
        .await?
    });
    Ok(purchase(out))
}

async fn slip_units_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, slip)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, slip) = (id(&which)?, id(&slip)?);
    let mut m = object_body(&signed.body, &["ifVersion", "units", "backorders"])?;
    let version = need_int(&mut m, "ifVersion")?;
    // All of the slip: a request without the list is not an empty slip.
    if !m.contains_key("units") {
        return Err(malformed("request body"));
    }
    let units: Vec<UnitEdit> = objects(&mut m, "units", &["id", "line", "serial"])?
        .into_iter()
        .map(|mut u| {
            Ok(UnitEdit {
                id: opt_str(&mut u, "id")?,
                line: need_str(&mut u, "line")?,
                serial: words(&mut u, "serial")?,
            })
        })
        .collect::<Result<_, RouteError>>()?;
    let backorders = backorder_list(&mut m)?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_slips::correct_units(&tx, &auth, &which, &slip, version, &units, &backorders)
            .await?
    });
    Ok(purchase(out))
}

async fn slip_void_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, slip)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, slip) = (id(&which)?, id(&slip)?);
    let mut m = object_body(&signed.body, &["ifVersion"])?;
    let version = need_int(&mut m, "ifVersion")?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_slips::void(&tx, &auth, &which, &slip, version).await?
    });
    Ok(purchase(out))
}

// ---- where units go ----

fn unit_where(answer: Answer<purchase_units::UnitWhere>) -> Response {
    answered("unit", answer, |u| u.to_json())
}

async fn read_unit_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, unit)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, unit) = (id(&which)?, id(&unit)?);
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_units::where_is(&tx, &auth, Some(&state.live.heads), &which, &unit).await?
    });
    Ok(unit_where(out))
}

async fn take_back_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, unit)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, unit) = (id(&which)?, id(&unit)?);
    object_body(&signed.body, &[])?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_units::take_back(&tx, &auth, &which, &unit).await?
    });
    Ok(unit_where(out))
}

async fn put_back_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, unit)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, unit) = (id(&which)?, id(&unit)?);
    let mut m = object_body(&signed.body, &["reason"])?;
    let reason = need_str(&mut m, "reason")?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_units::put_back(&tx, &auth, Some(&state.live.heads), &which, &unit, &reason)
            .await?
    });
    Ok(unit_where(out))
}

fn claim_items(m: &mut BTreeMap<String, Json>) -> Result<Vec<ClaimItem>, RouteError> {
    objects(m, "items", &["unit", "entry", "kind"])?
        .into_iter()
        .map(|mut i| {
            let from = match (opt_str(&mut i, "unit")?, opt_str(&mut i, "entry")?) {
                (Some(unit), None) => ClaimFrom::Unit(unit),
                (None, Some(entry)) => ClaimFrom::Entry(entry),
                _ => return Err(malformed("request body")),
            };
            let kind =
                NodeChoice::parse(&need_str(&mut i, "kind")?).ok_or_else(|| malformed("kind"))?;
            Ok(ClaimItem { from, kind })
        })
        .collect()
}

async fn claim_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design = parse_design(&design)?;
    let mut m = object_body(&signed.body, &["items"])?;
    let items = claim_items(&mut m)?;
    let claims = in_org!(state, signed, organisation, |tx, auth| {
        purchase_units::claim(&tx, &auth, design, &items).await?
    });
    Ok(json_response(object(vec![(
        "claims",
        Json::Arr(claims.iter().map(|c| c.to_json()).collect()),
    )])))
}

async fn release_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design = parse_design(&design)?;
    let mut m = object_body(&signed.body, &["nodes"])?;
    let nodes = strings(&mut m, "nodes")?;
    let released = in_org!(state, signed, organisation, |tx, auth| {
        purchase_units::release(&tx, &auth, design, &nodes).await?
    });
    Ok(json_response(object(vec![(
        "released",
        Json::Arr(released.iter().map(|n| text(n)).collect()),
    )])))
}

async fn offers_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design = parse_design(&design)?;
    let offers = in_org!(state, signed, organisation, |tx, auth| {
        purchase_units::offers(&tx, &auth, design).await?
    });
    Ok(json_response(object(vec![(
        "offers",
        Json::Arr(offers.iter().map(|o| o.to_json()).collect()),
    )])))
}

async fn offer_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design = parse_design(&design)?;
    let mut m = object_body(&signed.body, &["units"])?;
    let units = strings(&mut m, "units")?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_units::offer(&tx, &auth, design, &units).await?
    });
    Ok(answered("offered", out, |all| {
        Json::Arr(
            all.iter()
                .map(|(unit, entry)| object(vec![("entry", text(entry)), ("unit", text(unit))]))
                .collect(),
        )
    }))
}

async fn discard_offer_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design, entry)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design = parse_design(&design)?;
    let entry = id(&entry)?;
    object_body(&signed.body, &[])?;
    in_org!(state, signed, organisation, |tx, auth| {
        purchase_units::discard(&tx, &auth, design, &entry).await?
    });
    Ok(json_response(object(vec![("discarded", Json::Str(entry))])))
}

async fn came_from_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design, node)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design = parse_design(&design)?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_units::came_from(&tx, &auth, design, &node).await?
    });
    Ok(answered("cameFrom", out, |c| {
        c.map_or(Json::Null, |c| c.to_json())
    }))
}

// ---- files ----

fn kind_of(raw: &str) -> Result<Kind, RouteError> {
    Kind::parse(raw).ok_or_else(|| malformed("kind"))
}

/// The upload's body: `u32_le(name length) ‖ name ‖ bytes`. The name is in the body so that it
/// is in no URL.
fn named_file(body: &[u8]) -> Result<(&str, &[u8]), RouteError> {
    let (length, rest) = body
        .split_first_chunk::<4>()
        .ok_or_else(|| malformed("request body"))?;
    let length = u32::from_le_bytes(*length) as usize;
    if length > MAX_NAME_BYTES || length > rest.len() {
        return Err(malformed("file name"));
    }
    let (name, bytes) = rest.split_at(length);
    let name = core::str::from_utf8(name).map_err(|_| malformed("file name"))?;
    Ok((name, bytes))
}

async fn add_file_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let which = id(&which)?;
    // No kind is chosen for anyone (decision 3.4).
    let kind = kind_of(
        signed
            .query_param("kind")
            .ok_or_else(|| malformed("kind"))?,
    )?;
    let (name, bytes) = named_file(&signed.body)?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_files::add(&tx, &auth, &which, kind, name, bytes).await?
    });
    Ok(answered("added", out, |a| {
        object(vec![
            ("file", a.file.as_deref().map_or(Json::Null, text)),
            ("purchase", a.purchase.to_json()),
        ])
    }))
}

async fn read_file_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, file)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, file) = (id(&which)?, id(&file)?);
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_files::read(&tx, &auth, &which, &file).await?
    });
    Ok(download_response(out))
}

async fn file_kind_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, file)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, file) = (id(&which)?, id(&file)?);
    let mut m = object_body(&signed.body, &["ifRevision", "kind"])?;
    let revision = need_int(&mut m, "ifRevision")?;
    let kind = kind_of(&need_str(&mut m, "kind")?)?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_files::change_kind(&tx, &auth, &which, &file, revision, kind).await?
    });
    Ok(purchase(out))
}

async fn delete_file_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, which, file)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let (which, file) = (id(&which)?, id(&file)?);
    let mut m = object_body(&signed.body, &["ifRevision"])?;
    let revision = need_int(&mut m, "ifRevision")?;
    let out = in_org!(state, signed, organisation, |tx, auth| {
        purchase_files::delete(&tx, &auth, &which, &file, revision).await?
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
