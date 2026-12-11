//! Receive and Unsorted's routes (ADR-0094 decision 10; VER-5). The rules are `crate::unsorted`'s;
//! these are plumbing.
//!
//! - `GET  .../designs/{d}/unsorted`: `[entry]`. `draw` sees every waiting entry and the newest
//!   decided; `read` only its own.
//! - `POST .../designs/{d}/unsorted`: body `{read?, note?, place?}`. Needs `read`. Answers the entry.
//! - `POST .../designs/{d}/unsorted/{e}/note`: body `{note}`. Only the person who added the entry,
//!   while it waits. Answers the entry.
//! - `POST .../designs/{d}/unsorted/{e}/photos`: the body is the picture's bytes. Only the person
//!   who added the entry, while it waits. Answers the entry.
//! - `GET  .../designs/{d}/unsorted/{e}/photos/{slot}`: the picture's bytes, never rendered by the
//!   server (`application/octet-stream`, `nosniff`, `no-store`).
//! - `POST .../designs/{d}/unsorted/sort`: body `{entries: [{id, ifVersion, became}]}`. Needs
//!   `draw`. Answers the entries.
//! - `POST .../designs/{d}/unsorted/discard`: body `{entries: [{id, ifVersion}]}`. Needs `draw`.

use std::collections::BTreeMap;

use axum::extract::{Path as PathExtractor, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;

use super::{
    begin_org, download_response, json_response, object_body, parse_design, parse_ulid, str_field,
    DesignApiState, RouteError, Signed,
};
use crate::grants::Authority;
use crate::sessions::SessionError;
use crate::unsorted::{self, Decision};

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route(
            "/organisations/{organisation}/designs/{design}/unsorted",
            get(list_handler).post(add_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/unsorted/sort",
            post(sort_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/unsorted/discard",
            post(discard_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/unsorted/{entry}/note",
            post(note_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/unsorted/{entry}/photos",
            post(add_photo_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/unsorted/{entry}/photos/{slot}",
            get(photo_handler),
        )
}

fn parse_entry_id(text: &str) -> Result<String, SessionError> {
    parse_ulid(text, "entry id")
}

fn malformed() -> SessionError {
    SessionError::Malformed("request body")
}

/// `entries` as `[{id, ifVersion, became?}]`, `became` required exactly when `sorting`.
fn entries_field(
    m: &mut BTreeMap<String, Json>,
    sorting: bool,
) -> Result<Vec<(String, i64, Option<String>)>, SessionError> {
    let Some(Json::Arr(items)) = m.remove("entries") else {
        return Err(malformed());
    };
    items
        .into_iter()
        .map(|item| {
            let Json::Obj(mut o) = item else {
                return Err(malformed());
            };
            let allowed: &[&str] = if sorting {
                &["id", "ifVersion", "became"]
            } else {
                &["id", "ifVersion"]
            };
            if !o.keys().all(|k| allowed.contains(&k.as_str())) {
                return Err(malformed());
            }
            let id = match o.remove("id") {
                Some(Json::Str(s)) => parse_entry_id(&s)?,
                _ => return Err(malformed()),
            };
            let version = match o.remove("ifVersion") {
                Some(Json::Int(v)) if v >= 1 => v,
                _ => return Err(malformed()),
            };
            let became = match (sorting, o.remove("became")) {
                (true, Some(Json::Str(s))) => Some(s),
                (false, None) => None,
                _ => return Err(malformed()),
            };
            Ok((id, version, became))
        })
        .collect()
}

macro_rules! with_auth {
    ($state:expr, $signed:expr, $organisation:expr, |$tx:ident, $auth:ident| $body:expr) => {{
        let mut client = $state
            .sessions
            .pool()
            .get()
            .await
            .map_err(SessionError::Pool)?;
        let ($tx, ctx, tenant_key) =
            begin_org(&$state, &$signed, &mut client, &$organisation).await?;
        let $auth = Authority {
            ring: &$state.ring,
            ctx: &ctx,
            tenant_key: &tenant_key,
            watch: &$state.watch,
        };
        let out = $body;
        $tx.commit().await.map_err(SessionError::Db)?;
        out
    }};
}

async fn list_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let found = with_auth!(state, signed, organisation, |tx, auth| {
        unsorted::list(&tx, &auth, design_id).await?
    });
    Ok(json_response(Json::Arr(
        found.iter().map(unsorted::Entry::to_json).collect(),
    )))
}

async fn add_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let mut m = object_body(&signed.body, &["read", "note", "place"])?;
    let read = str_field(&mut m, "read")?.unwrap_or_default();
    let note = str_field(&mut m, "note")?.unwrap_or_default();
    let place = str_field(&mut m, "place")?;
    let made = with_auth!(state, signed, organisation, |tx, auth| {
        unsorted::add(&tx, &auth, design_id, &read, &note, place.as_deref()).await?
    });
    Ok(json_response(made.to_json()))
}

async fn note_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design, entry)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let entry = parse_entry_id(&entry)?;
    let mut m = object_body(&signed.body, &["note"])?;
    let note = str_field(&mut m, "note")?.ok_or_else(malformed)?;
    let made = with_auth!(state, signed, organisation, |tx, auth| {
        unsorted::set_note(&tx, &auth, design_id, &entry, &note).await?
    });
    Ok(json_response(made.to_json()))
}

async fn add_photo_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design, entry)): PathExtractor<(String, String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let entry = parse_entry_id(&entry)?;
    let bytes = signed.body.to_vec();
    let made = with_auth!(state, signed, organisation, |tx, auth| {
        unsorted::add_photo(&tx, &auth, design_id, &entry, &bytes).await?
    });
    Ok(json_response(made.to_json()))
}

async fn photo_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design, entry, slot)): PathExtractor<(
        String,
        String,
        String,
        String,
    )>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let entry = parse_entry_id(&entry)?;
    let slot: i16 = match slot.as_str() {
        "1" => 1,
        "2" => 2,
        _ => return Err(SessionError::Malformed("photo slot").into()),
    };
    let bytes = with_auth!(state, signed, organisation, |tx, auth| {
        unsorted::photo(&tx, &auth, design_id, &entry, slot).await?
    });
    Ok(download_response(bytes))
}

async fn decide(
    state: DesignApiState,
    organisation: String,
    design: String,
    signed: Signed,
    sorting: bool,
) -> Result<Response, RouteError> {
    let design_id = parse_design(&design)?;
    let mut m = object_body(&signed.body, &["entries"])?;
    let items = entries_field(&mut m, sorting)?;
    let sorts: Vec<(String, i64, String)> = items
        .iter()
        .filter_map(|(id, v, b)| b.clone().map(|b| (id.clone(), *v, b)))
        .collect();
    let discards: Vec<(String, i64)> = items.iter().map(|(id, v, _)| (id.clone(), *v)).collect();
    let decision = if sorting {
        Decision::Sort(&sorts)
    } else {
        Decision::Discard(&discards)
    };
    let done = with_auth!(state, signed, organisation, |tx, auth| {
        unsorted::decide(&tx, &auth, design_id, decision).await?
    });
    Ok(json_response(Json::Arr(
        done.iter().map(unsorted::Entry::to_json).collect(),
    )))
}

async fn sort_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    decide(state, organisation, design, signed, true).await
}

async fn discard_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    decide(state, organisation, design, signed, false).await
}
