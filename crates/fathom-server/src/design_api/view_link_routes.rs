//! View links' routes (#50; the store is `crate::view_links`, migration `0091`).
//!
//! - `GET /organisations/{o}/view-links/settings`: `{"allowed"}`, for any member, so Share can
//!   say whether a link can be made.
//! - `POST /organisations/{o}/view-links/settings`, body `{"allowed": bool}`: a Steward of the
//!   whole organisation allows view links or stops them.
//! - `GET /organisations/{o}/view-links`: every link, for a Steward of the whole organisation.
//! - `GET /organisations/{o}/designs/{d}/view-links`: one design's links, for a Steward of its
//!   folder, with `allowed`.
//! - `POST /organisations/{o}/designs/{d}/view-links`, body `{"days", "addresses", "notes"}`:
//!   make one. The answer carries the link's `token` this once; the address is
//!   `/view#<token>`.
//! - `POST /organisations/{o}/view-links/{link}/end`: end one.
//! - `POST /view-links/open`, body `{"token"}`, **not signed**: what someone with the link sees.
//!   The token travels in the body, never the path or the query, so it reaches no request line
//!   or log.
//!
//! A refusal is a status and one sentence of text, as the rest of these routes answer.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Path as PathExtractor, State};
use axum::http::{header, Extensions, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;

use super::{
    authority_refusal_response, begin_org, design_error_response, json_of_model, json_response,
    object_body, parse_design, DesignApiState, RouteError, Signed,
};
use crate::grants::{Authority, AuthorityError};
use crate::sessions::SessionError;
use crate::view_links::{self, ViewLinkError};

/// The open route's whole body: `{"token": "vl_" + 64 hex}` and nothing more.
const OPEN_BODY_MAX: usize = 256;

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route(
            "/organisations/{organisation}/view-links/settings",
            get(settings_handler).post(set_settings_handler),
        )
        .route(
            "/organisations/{organisation}/view-links",
            get(list_organisation_handler),
        )
        .route(
            "/organisations/{organisation}/designs/{design}/view-links",
            get(list_design_handler).post(make_handler),
        )
        .route(
            "/organisations/{organisation}/view-links/{link}/end",
            post(end_handler),
        )
        .route("/view-links/open", post(open_handler))
}

fn sentence(status: StatusCode, words: &str) -> Response {
    (status, format!("{words}\n")).into_response()
}

fn view_link_response(e: ViewLinkError) -> Response {
    match e {
        ViewLinkError::Refused(w) => sentence(StatusCode::FORBIDDEN, w),
        ViewLinkError::Invalid(w) => sentence(StatusCode::BAD_REQUEST, w),
        ViewLinkError::NotFound => sentence(
            StatusCode::NOT_FOUND,
            "There is no view link at this address. Check you have the whole link.",
        ),
        ViewLinkError::Gone(w) => sentence(StatusCode::GONE, w),
        ViewLinkError::Busy {
            why,
            retry_after_seconds,
        } => {
            let mut r = sentence(StatusCode::TOO_MANY_REQUESTS, why);
            if let Some(s) = retry_after_seconds {
                if let Ok(v) = HeaderValue::from_str(&s.to_string()) {
                    r.headers_mut().insert(header::RETRY_AFTER, v);
                }
            }
            r
        }
        ViewLinkError::Design(inner) => design_error_response(inner),
        ViewLinkError::Authority(AuthorityError::NotAuthorised) => {
            sentence(StatusCode::FORBIDDEN, "not authorised")
        }
        ViewLinkError::Authority(inner) => authority_refusal_response(&inner),
        other => {
            tracing::error!(reason = %other, "view link act failed");
            sentence(StatusCode::INTERNAL_SERVER_ERROR, "refused")
        }
    }
}

macro_rules! in_org {
    ($state:expr, $signed:expr, $organisation:expr, |$tx:ident, $auth:ident| $body:expr) => {{
        let mut client = $state
            .sessions
            .pool()
            .get()
            .await
            .map_err(SessionError::Pool)?;
        let ($tx, ctx, tenant_key) =
            begin_org(&$state, &$signed, &mut client, &$organisation).await?;
        let result = {
            let $auth = Authority {
                ring: &$state.ring,
                ctx: &ctx,
                tenant_key: &tenant_key,
                watch: &$state.watch,
            };
            $body
        };
        match result {
            Ok(answer) => {
                $tx.commit().await.map_err(SessionError::Db)?;
                Ok(json_response(answer))
            }
            Err(e) => Ok(view_link_response(e)),
        }
    }};
}

fn settings_json(s: &view_links::Settings) -> Json {
    let mut m = BTreeMap::new();
    m.insert("allowed".into(), Json::Bool(s.allowed));
    m.insert("defaultDays".into(), Json::Int(view_links::DEFAULT_DAYS));
    m.insert("maxDays".into(), Json::Int(view_links::MAX_DAYS));
    Json::Obj(m)
}

fn links_json(settings: &view_links::Settings, links: &[view_links::LinkView]) -> Json {
    let Json::Obj(mut m) = settings_json(settings) else {
        unreachable!("settings_json is an object")
    };
    m.insert(
        "links".into(),
        Json::Arr(links.iter().map(view_links::LinkView::to_json).collect()),
    );
    Json::Obj(m)
}

async fn settings_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    in_org!(state, signed, organisation, |tx, auth| {
        view_links::settings(&tx, &auth)
            .await
            .map(|s| settings_json(&s))
    })
}

async fn set_settings_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let mut body = object_body(&signed.body, &["allowed"])?;
    let Some(Json::Bool(allowed)) = body.remove("allowed") else {
        return Err(SessionError::Malformed("allowed").into());
    };
    in_org!(state, signed, organisation, |tx, auth| {
        view_links::set_allowed(&tx, &auth, allowed)
            .await
            .map(|s| settings_json(&s))
    })
}

async fn list_organisation_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Result<Response, RouteError> {
    in_org!(state, signed, organisation, |tx, auth| {
        async {
            let links = view_links::list_for_organisation(&tx, &auth).await?;
            let settings = view_links::settings(&tx, &auth).await?;
            Ok(links_json(&settings, &links))
        }
        .await
    })
}

async fn list_design_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design = parse_design(&design)?;
    in_org!(state, signed, organisation, |tx, auth| {
        async {
            let links = view_links::list_for_design(&tx, &auth, design).await?;
            let settings = view_links::settings(&tx, &auth).await?;
            Ok(links_json(&settings, &links))
        }
        .await
    })
}

async fn make_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, design)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let design = parse_design(&design)?;
    let mut body = object_body(&signed.body, &["days", "addresses", "notes"])?;
    let days = match body.remove("days") {
        None | Some(Json::Null) => view_links::DEFAULT_DAYS,
        Some(Json::Int(d)) => d,
        Some(_) => return Err(SessionError::Malformed("days").into()),
    };
    let tick = |v: Option<Json>, name: &'static str| match v {
        None | Some(Json::Null) => Ok(false),
        Some(Json::Bool(b)) => Ok(b),
        Some(_) => Err(SessionError::Malformed(name)),
    };
    let addresses = tick(body.remove("addresses"), "addresses")?;
    let notes = tick(body.remove("notes"), "notes")?;
    let heads = std::sync::Arc::clone(&state.live);
    in_org!(state, signed, organisation, |tx, auth| {
        view_links::make(
            &tx,
            &auth,
            Some(&heads.heads),
            design,
            days,
            addresses,
            notes,
        )
        .await
        .map(|made| {
            let mut m = BTreeMap::new();
            m.insert("link".into(), made.link.to_json());
            m.insert("path".into(), Json::Str(format!("/view#{}", made.token)));
            m.insert("token".into(), Json::Str(made.token));
            Json::Obj(m)
        })
    })
}

async fn end_handler(
    State(state): State<DesignApiState>,
    PathExtractor((organisation, link)): PathExtractor<(String, String)>,
    signed: Signed,
) -> Result<Response, RouteError> {
    let link = crate::ai::canonical_ulid(&link).ok_or(SessionError::Malformed("link id"))?;
    in_org!(state, signed, organisation, |tx, auth| {
        view_links::end(&tx, &auth, &link).await.map(|()| {
            let mut m = BTreeMap::new();
            m.insert("ended".into(), Json::Bool(true));
            Json::Obj(m)
        })
    })
}

/// `POST /view-links/open`: no session, no signature. See `view_links::open`.
///
/// Cheapest first: the body's size and shape, then the token's own shape, all before the
/// database; then the source's page-load budget (`SessionStore::check_view_link_budget`), so a
/// source guessing tokens spends its budget; only then a transaction.
async fn open_handler(
    State(state): State<DesignApiState>,
    headers: HeaderMap,
    extensions: Extensions,
    body: Bytes,
) -> Result<Response, RouteError> {
    if body.len() > OPEN_BODY_MAX {
        return Ok(view_link_response(ViewLinkError::NotFound));
    }
    // `{"token": …}` and nothing else, in canonical form (what `JSON.stringify` writes for it).
    let token = match Json::parse_canonical(&body) {
        Ok(Json::Obj(mut m)) if m.len() == 1 => match m.remove("token") {
            Some(Json::Str(t)) => t,
            _ => return Ok(view_link_response(ViewLinkError::NotFound)),
        },
        _ => return Ok(view_link_response(ViewLinkError::NotFound)),
    };
    if !view_links::is_token_shaped(&token) {
        return Ok(view_link_response(ViewLinkError::NotFound));
    }
    let source = state.client_address.of(&headers, &extensions);
    match state.sessions.check_view_link_budget(&source).await {
        Ok(()) => {}
        Err(SessionError::RateLimited {
            retry_after_seconds,
        }) => {
            return Ok(view_link_response(ViewLinkError::Busy {
                why: "Too many view links have been opened from here. Try again later.",
                retry_after_seconds: Some(retry_after_seconds),
            }))
        }
        Err(e) => return Err(e.into()),
    }
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let opened = match view_links::open(&tx, &state.ring, &state.watch, &token).await {
        Ok(o) => o,
        Err(e) => return Ok(view_link_response(e)),
    };
    tx.commit().await.map_err(SessionError::Db)?;

    let models: Vec<Json> = state
        .catalogue
        .iter()
        .filter(|m| opened.models.contains(&m.model))
        .map(json_of_model)
        .collect();
    let mut m = BTreeMap::new();
    m.insert(
        "name".into(),
        opened.design_name.map(Json::Str).unwrap_or(Json::Null),
    );
    m.insert("madeAt".into(), Json::Int(opened.made_at_unix));
    m.insert("expiresAt".into(), Json::Int(opened.expires_at_unix));
    m.insert("addresses".into(), Json::Bool(opened.addresses));
    m.insert("notes".into(), Json::Bool(opened.notes));
    m.insert("withheld".into(), Json::Int(opened.withheld));
    m.insert("models".into(), Json::Arr(models));
    m.insert("design".into(), Json::Str(opened.plain));
    let mut response = json_response(Json::Obj(m));
    // The viewer's page holds the link in its address; nothing it fetches needs a referrer.
    response
        .headers_mut()
        .insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    Ok(response)
}
