//! Mail's routes (ADR-0085, ADR-0106). The rules are in `crate::mail`; these check who is asking.
//!
//! - `GET /organisations/{o}/mail`: Steward › Mail. **A root Steward's.** Whether mail can go
//!   out, whether work titles are in mail, and the newest 100 mails: what, to whom, how it went,
//!   the relay's reply. Never a body.
//! - `POST /organisations/{o}/mail/titles`, body `{"titles": bool}`: a root Steward's switch.
//! - `GET /mail/me`: the caller's own address, choices and digest hour.
//! - `POST /mail/me/address`, body `{"address"}`: mail a confirmation link to a new address.
//! - `POST /mail/me/address/confirm`, body `{"token"}` (hex): use it, for the account that asked
//!   only. The address notices went to before is told.
//! - `POST /mail/me/address/forget`: back to the sign-in, when it is an address.
//! - `POST /mail/me/choices`, body `{"choices": {kind: "now"|"digest"|"off"}, "digest_hour"?}`.
//! - `POST /mail/off/{account}/{kind}/{mark}`: RFC 8058 §3.1's one-click unsubscribe, unsigned:
//!   the mark is a keyed hash only the mail carried. A `GET` of the same URL changes nothing and
//!   sends the browser to the choices (ADR-0085 decision 2: a link never does the thing).

use std::collections::BTreeMap;

use axum::extract::{Path as PathExtractor, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;

use super::body::{malformed, need_bool, need_str};
use super::{json_response, object_body, parse_organisation, DesignApiState, RouteError, Signed};
use crate::authority::Capability;
use crate::crypto::unhex;
use crate::grants::{self, Authority};
use crate::mail::notices::{self, Security};
use crate::mail::outbox::MailError;
use crate::mail::people::{self, Address, How, NoticeKind, Settings};
use crate::sessions::{self, SessionError};
use crate::wire::{int_or_null, str_or_null};

pub(super) fn routes() -> Router<DesignApiState> {
    Router::new()
        .route("/organisations/{organisation}/mail", get(mail_page_handler))
        .route(
            "/organisations/{organisation}/mail/titles",
            post(titles_handler),
        )
        .route("/mail/me", get(me_handler))
        .route("/mail/me/address", post(address_handler))
        .route("/mail/me/address/confirm", post(confirm_handler))
        .route("/mail/me/address/forget", post(forget_handler))
        .route("/mail/me/choices", post(choices_handler))
        .route(
            "/mail/off/{account}/{kind}/{mark}",
            get(off_page_handler).post(off_handler),
        )
}

/// A route's failure: a refusal the person can act on, said in words (422), or any other.
enum Failed {
    Said(&'static str),
    Route(RouteError),
}

impl From<RouteError> for Failed {
    fn from(e: RouteError) -> Self {
        Self::Route(e)
    }
}

impl From<SessionError> for Failed {
    fn from(e: SessionError) -> Self {
        Self::Route(e.into())
    }
}

impl From<MailError> for Failed {
    fn from(e: MailError) -> Self {
        match e {
            MailError::Refused(why) => Self::Said(why),
            other => {
                tracing::warn!(error = %other, "a mail route failed");
                Self::Route(SessionError::Corrupt("mail").into())
            }
        }
    }
}

impl IntoResponse for Failed {
    fn into_response(self) -> Response {
        match self {
            Self::Said(why) => {
                (StatusCode::UNPROCESSABLE_ENTITY, format!("{why}\n")).into_response()
            }
            Self::Route(e) => e.into_response(),
        }
    }
}

type Answer = Result<Response, Failed>;

/// `GET /organisations/{organisation}/mail`.
async fn mail_page_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Answer {
    let tenant = parse_organisation(&organisation)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    grants::authorise_account(&tx, &auth, None, Capability::Steward)
        .await
        .map_err(SessionError::Authority)?;
    let org = ctx.tenant().to_string();
    let rows = crate::mail::outbox::list_for_organisation(&tx, &state.ring, &org, 100)
        .await
        .map_err(|_| SessionError::Corrupt("mail outbox"))?;
    let titles = people::titles_shown(&tx, &org).await?;
    tx.commit().await.map_err(SessionError::Db)?;

    let status = match crate::mail::installed() {
        Some(m) => m.status().await,
        None => crate::mail::Status {
            links: false,
            from_address: None,
            problem: Some(
                "This server's mail is not set up. An operator sets it in the console.".to_string(),
            ),
        },
    };
    let mail = rows
        .into_iter()
        .map(|r| {
            let mut m = BTreeMap::new();
            m.insert("id".to_string(), Json::Str(r.id));
            m.insert("kind".to_string(), Json::Str(r.kind.as_str().to_string()));
            m.insert("state".to_string(), Json::Str(r.state.to_string()));
            m.insert("to".to_string(), str_or_null(r.to.as_deref()));
            m.insert("to_name".to_string(), str_or_null(r.to_name.as_deref()));
            m.insert("what".to_string(), Json::Str(r.what));
            m.insert("attempts".to_string(), Json::Int(r.attempts as i64));
            m.insert("created_at_unix".to_string(), Json::Int(r.created_at_unix));
            m.insert(
                "next_attempt_at_unix".to_string(),
                int_or_null(r.next_attempt_at_unix),
            );
            m.insert(
                "finished_at_unix".to_string(),
                int_or_null(r.finished_at_unix),
            );
            m.insert(
                "last_reply".to_string(),
                str_or_null(r.last_reply.as_deref()),
            );
            Json::Obj(m)
        })
        .collect();
    let mut map = BTreeMap::new();
    map.insert(
        "set_up".to_string(),
        Json::Bool(status.problem.is_none() && status.links),
    );
    map.insert("links".to_string(), Json::Bool(status.links));
    map.insert(
        "from_address".to_string(),
        str_or_null(status.from_address.as_deref()),
    );
    map.insert(
        "problem".to_string(),
        str_or_null(status.problem.as_deref()),
    );
    map.insert("titles".to_string(), Json::Bool(titles));
    map.insert("mail".to_string(), Json::Arr(mail));
    Ok(json_response(Json::Obj(map)))
}

/// `POST /organisations/{organisation}/mail/titles`.
async fn titles_handler(
    State(state): State<DesignApiState>,
    PathExtractor(organisation): PathExtractor<String>,
    signed: Signed,
) -> Answer {
    let mut m = object_body(&signed.body, &["titles"])?;
    let shown = need_bool(&mut m, "titles")?;
    let tenant = parse_organisation(&organisation)?;
    let mut client = state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?;
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(&state, tx).await?;
    let ctx = sessions::open_tenant_context(&tx, tenant, &session).await?;
    let tenant_key = crate::keys::tenant_key(&tx, &state.ring, &ctx)
        .await
        .map_err(SessionError::Keys)?;
    let auth = Authority {
        ring: &state.ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &state.watch,
    };
    grants::authorise_account(&tx, &auth, None, Capability::Steward)
        .await
        .map_err(SessionError::Authority)?;
    people::set_titles_shown(
        &tx,
        &ctx.tenant().to_string(),
        &ctx.actor().to_string(),
        shown,
    )
    .await?;
    tx.commit().await.map_err(SessionError::Db)?;
    let mut map = BTreeMap::new();
    map.insert("titles".to_string(), Json::Bool(shown));
    Ok(json_response(Json::Obj(map)))
}

/// The caller's own account, in a transaction whose request is verified. Account plane only.
async fn own<'a>(
    state: &DesignApiState,
    signed: &Signed,
    client: &'a mut deadpool_postgres::Client,
) -> Result<(deadpool_postgres::Transaction<'a>, String), Failed> {
    let tx = client.transaction().await.map_err(SessionError::Db)?;
    let (session, tx) = signed.verify_and_commit(state, tx).await?;
    let account = sessions::account_without_tenant(&session)?.to_string();
    Ok((tx, account))
}

fn settings_json(s: &Settings) -> Json {
    let mut m = BTreeMap::new();
    let (address, source) = match &s.address {
        Address::Added(a) => (Some(a.as_str()), Some("added")),
        Address::SignIn(a) => (Some(a.as_str()), Some("sign_in")),
        Address::None => (None, None),
    };
    m.insert("address".to_string(), str_or_null(address));
    m.insert("address_source".to_string(), str_or_null(source));
    m.insert(
        "pending".to_string(),
        str_or_null(s.pending.as_ref().map(|(a, _)| a.as_str())),
    );
    m.insert(
        "pending_until".to_string(),
        int_or_null(s.pending.as_ref().map(|(_, u)| *u)),
    );
    m.insert(
        "choices".to_string(),
        Json::Obj(
            s.choices
                .iter()
                .map(|(k, h)| (k.as_str().to_string(), Json::Str(h.as_str().to_string())))
                .collect(),
        ),
    );
    m.insert("digest_hour".to_string(), Json::Int(s.digest_hour as i64));
    let links = crate::mail::installed().is_some_and(|m| m.public_url.is_some());
    m.insert("links".to_string(), Json::Bool(links));
    Json::Obj(m)
}

async fn answer_settings(
    state: &DesignApiState,
    tx: deadpool_postgres::Transaction<'_>,
    account: &str,
) -> Answer {
    let s = people::settings(&tx, &state.ring, account).await?;
    tx.commit().await.map_err(SessionError::Db)?;
    Ok(json_response(settings_json(&s)))
}

async fn pool_client(state: &DesignApiState) -> Result<deadpool_postgres::Client, Failed> {
    Ok(state
        .sessions
        .pool()
        .get()
        .await
        .map_err(SessionError::Pool)?)
}

/// `GET /mail/me`.
async fn me_handler(State(state): State<DesignApiState>, signed: Signed) -> Answer {
    let mut client = pool_client(&state).await?;
    let (tx, account) = own(&state, &signed, &mut client).await?;
    answer_settings(&state, tx, &account).await
}

/// `POST /mail/me/address`.
async fn address_handler(State(state): State<DesignApiState>, signed: Signed) -> Answer {
    let mut m = object_body(&signed.body, &["address"])?;
    let address = need_str(&mut m, "address")?;
    let mut client = pool_client(&state).await?;
    let (tx, account) = own(&state, &signed, &mut client).await?;
    // Each link mails someone who may not have asked: the shared rate buckets, per account.
    state
        .sessions
        .check_page_budget("mail-confirm", people::CONFIRMS_PER_WINDOW, &account)
        .await?;
    let token = people::begin_address(&tx, &state.ring, &account, &address).await?;
    notices::confirmation(&tx, &state.ring, &account, address.trim(), &token).await?;
    answer_settings(&state, tx, &account).await
}

/// `POST /mail/me/address/confirm`.
async fn confirm_handler(State(state): State<DesignApiState>, signed: Signed) -> Answer {
    let mut m = object_body(&signed.body, &["token"])?;
    let token = unhex(need_str(&mut m, "token")?.trim())
        .filter(|t| t.len() == 32)
        .ok_or_else(|| malformed("token"))?;
    let mut client = pool_client(&state).await?;
    let (tx, account) = own(&state, &signed, &mut client).await?;
    let confirmed = people::confirm_address(&tx, &state.ring, &account, &token).await?;
    if let Some(old) = confirmed.before.get().filter(|o| *o != confirmed.now) {
        let old = old.to_string();
        notices::security(
            &tx,
            &state.ring,
            &account,
            Security::AddressChanged {
                old: &old,
                now: Some(&confirmed.now),
            },
        )
        .await?;
    }
    answer_settings(&state, tx, &account).await
}

/// `POST /mail/me/address/forget`.
async fn forget_handler(State(state): State<DesignApiState>, signed: Signed) -> Answer {
    if !signed.body.is_empty() {
        object_body(&signed.body, &[])?;
    }
    let mut client = pool_client(&state).await?;
    let (tx, account) = own(&state, &signed, &mut client).await?;
    let before = people::forget_address(&tx, &state.ring, &account).await?;
    if let Address::Added(old) = before {
        let now = people::address_of(&tx, &state.ring, &account).await?;
        notices::security(
            &tx,
            &state.ring,
            &account,
            Security::AddressChanged {
                old: &old,
                now: now.get(),
            },
        )
        .await?;
    }
    answer_settings(&state, tx, &account).await
}

/// `POST /mail/me/choices`.
async fn choices_handler(State(state): State<DesignApiState>, signed: Signed) -> Answer {
    let mut m = object_body(&signed.body, &["choices", "digest_hour"])?;
    let mut choices = Vec::new();
    match m.remove("choices") {
        None | Some(Json::Null) => {}
        Some(Json::Obj(c)) => {
            for (k, v) in c {
                let kind = NoticeKind::parse(&k).ok_or_else(|| malformed("notice kind"))?;
                let Json::Str(v) = v else {
                    return Err(malformed("choice").into());
                };
                choices.push((kind, How::parse(&v).ok_or_else(|| malformed("choice"))?));
            }
        }
        Some(_) => return Err(malformed("request body").into()),
    }
    let digest_hour = match m.remove("digest_hour") {
        None | Some(Json::Null) => None,
        Some(Json::Int(h)) if (0..=23).contains(&h) => Some(h as i16),
        Some(_) => return Err(malformed("digest hour").into()),
    };
    let mut client = pool_client(&state).await?;
    let (tx, account) = own(&state, &signed, &mut client).await?;
    people::set_choices(&tx, &account, &choices, digest_hour).await?;
    answer_settings(&state, tx, &account).await
}

/// `GET /mail/off/…`: changes nothing; opens the person's choices.
async fn off_page_handler() -> Response {
    (
        StatusCode::SEE_OTHER,
        [(header::LOCATION, "/#account-mail")],
    )
        .into_response()
}

/// `POST /mail/off/{account}/{kind}/{mark}`: RFC 8058's one click. The same answer whether or
/// not the mark was right, so the route says nothing about which accounts exist.
async fn off_handler(
    State(state): State<DesignApiState>,
    PathExtractor((account, kind, mark)): PathExtractor<(String, String, String)>,
) -> Response {
    let done = async {
        let kind = NoticeKind::parse(&kind)?;
        if account.len() > 64 || mark.len() != 32 {
            return None;
        }
        let mut client = state.sessions.pool().get().await.ok()?;
        let tx = client.transaction().await.ok()?;
        let ok = people::turn_off_by_mark(&tx, &state.ring, &account, kind, &mark)
            .await
            .ok()?;
        tx.commit().await.ok()?;
        Some(ok)
    }
    .await;
    tracing::info!(
        turned_off = done == Some(true),
        "a one-click unsubscribe arrived"
    );
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        "That mail is turned off. Change your choices in Fathom under Your account, Mail.\n",
    )
        .into_response()
}
