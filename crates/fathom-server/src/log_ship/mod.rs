//! **Shipping an organisation's trail to its own log server** (Sign-offs card d49, approved
//! 11 Dec 2026; migration `0150`).
//!
//! A Steward picks a host the operator listed (`FATHOM_LOG_SHIPPING_HOSTS`), a port, syslog over
//! TLS (RFC 5425) or HTTPS with JSON, and how much each entry carries. The log server's
//! certificate is pinned when the Steward accepts its fingerprint ([`crate::outbound_tls`]).
//!
//! An entry is spooled **in the transaction of the act it records** (a design change, or an
//! organisation-chain entry), sealed under a subkey of the site chain key, and only while the
//! organisation's shipping is on. A worker ([`worker`]) sends each organisation's entries in order
//! and removes them once the log server took them; while it is down they wait, up to the bound
//! the operator sets, and the page counts any removed unsent.
//!
//! What leaves Fathom is decided here and only here ([`entry_body`]): who, when, which design and
//! the kind of change always; the thing's name at `names`; field values at `values`. Note, doc,
//! plan and capture text never ([`facts`]), and no credential is ever in the trail. Each name and
//! value passes the credential detector first.
//!
//! This is the organisation's copy, not the deployment's. The server-wide sealed feed is
//! [`crate::audit`], set by the operator; it is untouched.

pub mod facts;
pub mod worker;

use std::collections::BTreeMap;
use std::time::Duration;

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::chain::EntryType;
use crate::chains;
use crate::crypto::{self, Key32, NONCE_LEN};
use crate::grants::{self, Authority, AuthorityError};
use crate::invitations::InviteError;
use crate::keys::KeyRing;

const KDF_LOG_SHIP: &[u8] = b"fathom/log-ship/v1";
const AAD_LOG_SHIP: &[u8] = b"fathom/log-ship/aad/v1";

/// The operator's side, read at start by [`crate::config`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogShipConfig {
    /// `FATHOM_LOG_SHIPPING_HOSTS`: the only hosts a Steward may send to, each `host` (any
    /// organisation on this server may use it) or `ORGANISATION_ID=host` (that organisation
    /// only). Empty means log shipping is not offered (invariant 1: no connection the operator
    /// did not configure).
    pub hosts: Vec<String>,
    /// `FATHOM_LOG_SHIPPING_MAX_AGE_DAYS`, default 7: how long an unsent entry waits.
    pub max_age: Duration,
    /// `FATHOM_LOG_SHIPPING_MAX_ENTRIES`, default 100 000: how many may wait per organisation.
    pub max_entries: i64,
}

impl Default for LogShipConfig {
    fn default() -> Self {
        Self {
            hosts: Vec::new(),
            max_age: Duration::from_secs(7 * 24 * 3600),
            max_entries: 100_000,
        }
    }
}

impl LogShipConfig {
    /// Whether `organisation` may send to `host`: listed for every organisation, or for it.
    pub fn allows(&self, organisation: &str, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        self.hosts_for(organisation).contains(&host)
    }

    /// The hosts `organisation` may send to.
    pub fn hosts_for(&self, organisation: &str) -> Vec<String> {
        self.hosts
            .iter()
            .filter_map(|entry| match entry.split_once('=') {
                None => Some(entry.clone()),
                Some((org, host)) if org.eq_ignore_ascii_case(organisation) => {
                    Some(host.to_string())
                }
                Some(_) => None,
            })
            .collect()
    }
}

/// How an entry travels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// RFC 5425: RFC 5424 messages over TLS, octet-counted, port 6514 by default.
    SyslogTls,
    /// A JSON array of entries POSTed over HTTPS, with a bearer token from the vault.
    HttpsJson,
}

impl Transport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SyslogTls => "syslog_tls",
            Self::HttpsJson => "https_json",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "syslog_tls" => Some(Self::SyslogTls),
            "https_json" => Some(Self::HttpsJson),
            _ => None,
        }
    }
}

/// How much of each entry leaves Fathom (the card's question "what a shipped entry carries").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Who, when, which design and the kind only.
    Kinds,
    /// That, and the design's and the thing's names. The card's pick.
    Names,
    /// That, and the old and new values of the fields written.
    Values,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Kinds => "kinds",
            Self::Names => "names",
            Self::Values => "values",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "kinds" => Some(Self::Kinds),
            "names" => Some(Self::Names),
            "values" => Some(Self::Values),
            _ => None,
        }
    }
}

/// One organisation's settings, as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub on: bool,
    pub transport: Transport,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub level: Level,
    pub pin: Option<[u8; 32]>,
    pub credential: Option<String>,
    pub credential_epoch: Option<i32>,
    pub has_token: bool,
    pub set_by: String,
    pub set_at_ms: i64,
    pub last_sent_at_ms: Option<i64>,
    pub last_try_at_ms: Option<i64>,
    pub last_error: Option<String>,
    pub dropped: i64,
}

const SETTINGS_COLUMNS: &str = "shipping_on, transport, host, port, path, level, pin_sha256, \
     credential_id, credential_epoch, token_ct IS NOT NULL, set_by, \
     (extract(epoch FROM set_at) * 1000)::bigint, \
     (extract(epoch FROM last_sent_at) * 1000)::bigint, \
     (extract(epoch FROM last_try_at) * 1000)::bigint, last_error, dropped";

fn settings_from_row(row: &tokio_postgres::Row) -> Result<Settings, InviteError> {
    let corrupt = || InviteError::Unverifiable("log shipping settings");
    let pin: Option<Vec<u8>> = row.get(6);
    Ok(Settings {
        on: row.get(0),
        transport: Transport::parse(row.get(1)).ok_or_else(corrupt)?,
        host: row.get(2),
        port: u16::try_from(row.get::<_, i32>(3)).map_err(|_| corrupt())?,
        path: row.get(4),
        level: Level::parse(row.get(5)).ok_or_else(corrupt)?,
        pin: match pin {
            None => None,
            Some(p) => Some(p.try_into().map_err(|_| corrupt())?),
        },
        credential: row.get(7),
        credential_epoch: row.get(8),
        has_token: row.get(9),
        set_by: row.get(10),
        set_at_ms: row.get(11),
        last_sent_at_ms: row.get(12),
        last_try_at_ms: row.get(13),
        last_error: row.get(14),
        dropped: row.get(15),
    })
}

/// The organisation's settings, or `None` when no Steward has set any.
pub async fn load(
    tx: &Transaction<'_>,
    organisation: &str,
) -> Result<Option<Settings>, InviteError> {
    let row = tx
        .query_opt(
            &format!(
                "SELECT {SETTINGS_COLUMNS} FROM organisation_log_shipping \
                  WHERE organisation_id = $1"
            ),
            &[&organisation],
        )
        .await?;
    row.as_ref().map(settings_from_row).transpose()
}

// ---------------------------------------------------------------------------
// Sealing
// ---------------------------------------------------------------------------

/// The key every spooled entry and token is sealed under. Derived from the site chain key, so
/// it is never in PostgreSQL, as the mail outbox's is (`mail::outbox`).
/// One key per organisation (`LP(label) ‖ LP(organisation)`), so no two tenants share a key
/// or its nonce budget.
pub(crate) async fn ship_key(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
) -> Result<Key32, AuthorityError> {
    let site = grants::site_chain_key(tx, ring).await?;
    let mut info = Vec::with_capacity(64);
    crypto::lp(&mut info, KDF_LOG_SHIP);
    crypto::lp(&mut info, organisation.as_bytes());
    Ok(crypto::hkdf_expand(&site, &info))
}

/// What a sealed token is bound to: the login and its epoch, and where it may go. A token
/// re-pointed at another host, port or certificate, by a Steward or by a row written in the
/// database, does not open (attack round, finding 4).
pub(crate) fn token_part(
    credential: &str,
    epoch: i32,
    host: &str,
    port: u16,
    pin: &[u8; 32],
) -> String {
    format!(
        "token\u{0}{credential}\u{0}{epoch}\u{0}{host}\u{0}{port}\u{0}{}",
        crate::crypto::hex(pin)
    )
}

fn aad(organisation: &str, part: &str, seq: i64) -> Vec<u8> {
    let mut a = Vec::with_capacity(64);
    crypto::lp(&mut a, AAD_LOG_SHIP);
    crypto::lp(&mut a, organisation.as_bytes());
    crypto::lp(&mut a, part.as_bytes());
    a.extend_from_slice(&seq.to_be_bytes());
    a
}

pub(crate) fn seal(
    key: &Key32,
    organisation: &str,
    part: &str,
    seq: i64,
    plain: &[u8],
) -> Result<(Vec<u8>, [u8; NONCE_LEN]), crypto::CryptoError> {
    let nonce = crypto::random_nonce()?;
    let ct = crypto::seal(key, &nonce, plain, &aad(organisation, part, seq))?;
    Ok((ct, nonce))
}

pub(crate) fn open(
    key: &Key32,
    organisation: &str,
    part: &str,
    seq: i64,
    ct: &[u8],
    nonce: &[u8],
) -> Option<Vec<u8>> {
    let nonce: [u8; NONCE_LEN] = nonce.try_into().ok()?;
    crypto::open(key, &nonce, ct, &aad(organisation, part, seq)).ok()
}

// ---------------------------------------------------------------------------
// What an entry says
// ---------------------------------------------------------------------------

/// Everything an entry could say, before the level decides what leaves.
pub struct EntryFacts<'a> {
    pub organisation: &'a str,
    /// `design` or `org`: which chain the act is on.
    pub chain: &'static str,
    /// The kind of change, or the organisation-chain entry type.
    pub kind: &'a str,
    pub account: &'a str,
    pub account_name: Option<&'a str>,
    pub design: Option<(&'a str, Option<&'a str>)>,
    pub version: Option<i64>,
    pub change: Option<&'a facts::ChangeFacts>,
}

/// The JSON an entry carries at `level`. The time is added at send, from when it was queued.
pub fn entry_body(f: &EntryFacts<'_>, level: Level) -> Json {
    let s = |v: &str| Json::Str(v.to_string());
    let mut m = BTreeMap::new();
    m.insert("organisation".to_string(), s(f.organisation));
    m.insert("chain".to_string(), s(f.chain));
    m.insert("kind".to_string(), s(f.kind));
    let mut who = BTreeMap::from([("account".to_string(), s(f.account))]);
    let names = level != Level::Kinds;
    if names {
        if let Some(n) = f.account_name {
            who.insert("name".to_string(), s(&facts::shippable(n)));
        }
    }
    m.insert("who".to_string(), Json::Obj(who));
    if let Some((id, name)) = f.design {
        let mut d = BTreeMap::from([("id".to_string(), s(id))]);
        if let (true, Some(n)) = (names, name) {
            d.insert("name".to_string(), s(&facts::shippable(n)));
        }
        m.insert("design".to_string(), Json::Obj(d));
    }
    if let Some(v) = f.version {
        m.insert("version".to_string(), Json::Int(v));
    }
    if let Some(c) = f.change {
        m.insert("ops".to_string(), Json::Int(c.ops as i64));
        if let Some(r) = &c.reverses {
            m.insert("reverses".to_string(), s(r));
        }
        if names {
            if let Some(t) = &c.thing {
                m.insert("thing".to_string(), s(t));
            }
        }
        if level == Level::Values && !c.values.is_empty() {
            let opt = |v: &Option<String>| v.as_ref().map_or(Json::Null, |x| s(x));
            m.insert(
                "values".to_string(),
                Json::Arr(
                    c.values
                        .iter()
                        .map(|v| {
                            Json::Obj(BTreeMap::from([
                                ("field".to_string(), s(&v.field)),
                                ("new".to_string(), opt(&v.new)),
                                ("old".to_string(), opt(&v.old)),
                            ]))
                        })
                        .collect(),
                ),
            );
        }
    }
    Json::Obj(m)
}

// ---------------------------------------------------------------------------
// Spooling, in the act's own transaction
// ---------------------------------------------------------------------------

/// The level, when `organisation` ships now; `None` otherwise (the common case, one indexed read).
async fn shipping_level(
    tx: &Transaction<'_>,
    organisation: &str,
) -> Result<Option<Level>, tokio_postgres::Error> {
    let row = tx
        .query_opt(
            "SELECT level FROM organisation_log_shipping \
              WHERE organisation_id = $1 AND shipping_on",
            &[&organisation],
        )
        .await?;
    Ok(row.and_then(|r| Level::parse(r.get(0))))
}

async fn insert(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    body: &Json,
) -> Result<(), InviteError> {
    let seq: i64 = tx
        .query_one("SELECT nextval('log_ship_spool_spool_seq_seq')", &[])
        .await?
        .get(0);
    let key = ship_key(tx, ring, organisation).await?;
    let (ct, nonce) = seal(&key, organisation, "entry", seq, &body.to_canonical_bytes())
        .map_err(|_| InviteError::Unverifiable("a log shipping entry did not seal"))?;
    tx.execute(
        "INSERT INTO log_ship_spool (spool_seq, organisation_id, body_ct, body_nonce) \
         VALUES ($1, $2, $3, $4)",
        &[&seq, &organisation, &ct, &nonce.to_vec()],
    )
    .await?;
    Ok(())
}

async fn display_name(
    tx: &Transaction<'_>,
    account: &str,
) -> Result<Option<String>, tokio_postgres::Error> {
    Ok(tx
        .query_opt(
            "SELECT display_name FROM accounts WHERE id = $1",
            &[&account],
        )
        .await?
        .map(|r| r.get(0)))
}

/// Queue a design change for shipping, when the organisation ships. In the change's transaction.
pub async fn spool_change(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    actor: &str,
    design: &str,
    version: i64,
    change: &facts::ChangeFacts,
) -> Result<(), InviteError> {
    let organisation = auth.ctx.tenant().to_string();
    let Some(level) = shipping_level(tx, &organisation).await? else {
        return Ok(());
    };
    let (account_name, design_name) = if level == Level::Kinds {
        (None, None)
    } else {
        let sealed = tx
            .query_opt(
                "SELECT name_ciphertext, name_nonce, name_key_epoch FROM designs \
                  WHERE id = $1 AND organisation_id = $2",
                &[&design, &organisation],
            )
            .await?
            .and_then(|r| {
                let ct: Option<Vec<u8>> = r.get(0);
                let nonce: Option<Vec<u8>> = r.get(1);
                let epoch: Option<i32> = r.get(2);
                Some((ct?, nonce?, epoch?))
            });
        let name = crate::designs::NameOpener::new(auth)
            .open(tx, design, sealed)
            .await
            .unwrap_or(None);
        (display_name(tx, actor).await?, name)
    };
    let body = entry_body(
        &EntryFacts {
            organisation: &organisation,
            chain: "design",
            kind: &change.kind,
            account: actor,
            account_name: account_name.as_deref(),
            design: Some((design, design_name.as_deref())),
            version: Some(version),
            change: Some(change),
        },
        level,
    );
    insert(tx, auth.ring, &organisation, &body).await
}

/// Queue an organisation-chain entry for shipping, when the organisation ships: its type and
/// who, never its metadata. Called by [`chains::append_org`], in the entry's transaction.
pub async fn spool_org_entry(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    entry_type: EntryType,
    actor: &str,
) -> Result<(), chains::ChainStoreError> {
    let Some(level) = shipping_level(tx, organisation).await? else {
        return Ok(());
    };
    let name = if level == Level::Kinds {
        None
    } else {
        display_name(tx, actor).await?
    };
    let body = entry_body(
        &EntryFacts {
            organisation,
            chain: "org",
            kind: entry_type.as_str(),
            account: actor,
            account_name: name.as_deref(),
            design: None,
            version: None,
            change: None,
        },
        level,
    );
    insert(tx, ring, organisation, &body)
        .await
        .map_err(|e| match e {
            InviteError::Db(d) => chains::ChainStoreError::Db(d),
            InviteError::Chain(c) => c,
            _ => chains::ChainStoreError::Corrupt("log shipping entry"),
        })
}

// ---------------------------------------------------------------------------
// A Steward's settings
// ---------------------------------------------------------------------------

/// What a Steward asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub on: bool,
    pub transport: Transport,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub level: Level,
    pub pin: Option<[u8; 32]>,
    /// HTTPS: the vault login whose password is the bearer token.
    pub credential: Option<String>,
}

/// The default port for each transport: 6514 (RFC 5425 §4.1) and 443.
pub fn default_port(t: Transport) -> u16 {
    match t {
        Transport::SyslogTls => 6514,
        Transport::HttpsJson => 443,
    }
}

/// A path for HTTPS: `/` and printable ASCII without spaces, `#` or line breaks.
pub fn check_path(path: &str) -> Result<(), &'static str> {
    if path.is_empty() {
        return Ok(());
    }
    if !path.starts_with('/')
        || path.len() > 512
        || !path
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'#' && b != b'\\')
    {
        return Err("the path starts with / and holds no spaces or #, like /api/v1/logs");
    }
    Ok(())
}

async fn require_steward(tx: &Transaction<'_>, auth: &Authority<'_>) -> Result<(), InviteError> {
    if grants::is_steward(tx, auth).await? {
        Ok(())
    } else {
        Err(InviteError::Authority(AuthorityError::NotAuthorised))
    }
}

/// Check the request against the operator's list and the card's rules, before anything is read.
pub fn check_request(
    req: &Request,
    config: &LogShipConfig,
    organisation: &str,
) -> Result<(), &'static str> {
    if config.hosts_for(organisation).is_empty() {
        return Err("this server's operator has not listed any log server; log shipping is off");
    }
    if !config.allows(organisation, &req.host) {
        return Err("that host is not one this server's operator lists for log shipping");
    }
    check_path(&req.path)?;
    if req.transport == Transport::HttpsJson && req.path.is_empty() {
        return Err("HTTPS needs the path the log server takes posts on, like /api/v1/logs");
    }
    if req.on && req.pin.is_none() {
        return Err("fetch the log server's certificate and accept it before turning shipping on");
    }
    if req.on && req.transport == Transport::HttpsJson && req.credential.is_none() {
        return Err("HTTPS needs a vault login that holds the log server's token");
    }
    Ok(())
}

/// Before a Steward's Look: a Steward, and a host the operator listed. The look itself
/// ([`crate::outbound_tls::look`]) runs after the transaction, and sends nothing.
pub async fn check_look(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    config: &LogShipConfig,
    host: &str,
) -> Result<(), InviteError> {
    require_steward(tx, auth).await?;
    if !config.allows(&auth.ctx.tenant().to_string(), host) {
        return Err(InviteError::NotOpen(
            "that host is not one this server's operator lists for log shipping",
        ));
    }
    Ok(())
}

/// A Steward saves the settings. Answers `{"changed", "changed_seq"}`. Turning shipping on,
/// off or pointing it elsewhere is a `log_shipping_set` entry. Turning it off clears what waits.
pub async fn set(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    config: &LogShipConfig,
    fathom_key: Option<&crate::vault_fathom::FathomKey>,
    req: Request,
) -> Result<Json, InviteError> {
    require_steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    check_request(&req, config, &organisation).map_err(InviteError::NotOpen)?;
    let actor = auth.ctx.actor().to_string();
    let before = load(tx, &organisation).await?;

    // The HTTPS token: opened from the vault once, now, and sealed for the worker, bound to where
    // it goes. Only the same login to the same host, port and certificate keeps its sealed copy;
    // anything else opens the login again, filed as a vault read.
    let keep_token = before.as_ref().is_some_and(|b| {
        b.has_token
            && b.credential == req.credential
            && b.host == req.host
            && b.port == req.port
            && b.pin == req.pin
            && req.transport == Transport::HttpsJson
    });
    let mut token: Option<(Vec<u8>, Vec<u8>, i32)> = None;
    if req.transport == Transport::HttpsJson && !keep_token {
        if let Some(credential) = &req.credential {
            let fk = fathom_key.ok_or(InviteError::NotOpen(
                "this server has no vault.key, so Fathom cannot use a vault login",
            ))?;
            let (login, epoch) =
                crate::vault_fathom::use_login_for_shipping(tx, auth, fk, credential)
                    .await
                    .map_err(|e| match e {
                        crate::vault::VaultError::NotAllowed(why) => InviteError::NotOpen(why),
                        crate::vault::VaultError::NotFound => InviteError::NotFound,
                        crate::vault::VaultError::Db(d) => InviteError::Db(d),
                        crate::vault::VaultError::Authority(a) => InviteError::Authority(a),
                        _ => InviteError::Unverifiable("the vault login"),
                    })?;
            let pin = req.pin.ok_or(InviteError::NotOpen(
                "fetch the log server's certificate and accept it before choosing its token",
            ))?;
            let key = ship_key(tx, auth.ring, &organisation).await?;
            let part = token_part(credential, epoch, &req.host, req.port, &pin);
            let (ct, nonce) = seal(&key, &organisation, &part, 0, login.password.as_bytes())
                .map_err(|_| InviteError::Unverifiable("the token did not seal"))?;
            token = Some((ct, nonce.to_vec(), epoch));
        }
    }

    let same = before.as_ref().is_some_and(|b| {
        b.on == req.on
            && b.transport == req.transport
            && b.host == req.host
            && b.port == req.port
            && b.path == req.path
            && b.level == req.level
            && b.pin == req.pin
            && b.credential == req.credential
    }) && token.is_none();
    let mut answer = BTreeMap::new();
    if same {
        answer.insert("changed".to_string(), Json::Bool(false));
        answer.insert("changed_seq".to_string(), Json::Null);
        return Ok(Json::Obj(answer));
    }
    // What waits was sealed for where it was going and at the level then chosen: pointed
    // elsewhere, or at a lower level, it is not sent (attack round, finding 8).
    let moved = before.as_ref().is_some_and(|b| {
        b.transport != req.transport
            || b.host != req.host
            || b.port != req.port
            || b.path != req.path
            || b.pin != req.pin
            || b.level != req.level
    });
    if moved {
        tx.execute(
            "DELETE FROM log_ship_spool WHERE organisation_id = $1",
            &[&organisation],
        )
        .await?;
    }

    let meta = Json::Obj(BTreeMap::from([
        ("actor".to_string(), Json::Str(actor.clone())),
        (
            "entry_type".to_string(),
            Json::Str(EntryType::LogShippingSet.as_str().to_string()),
        ),
        ("on".to_string(), Json::Bool(req.on)),
        ("organisation".to_string(), Json::Str(organisation.clone())),
        (
            "transport".to_string(),
            Json::Str(req.transport.as_str().to_string()),
        ),
        ("host".to_string(), Json::Str(req.host.clone())),
        ("port".to_string(), Json::Int(i64::from(req.port))),
        ("path".to_string(), Json::Str(req.path.clone())),
        (
            "level".to_string(),
            Json::Str(req.level.as_str().to_string()),
        ),
        (
            "pin".to_string(),
            req.pin.map_or(Json::Null, |p| {
                Json::Str(crate::outbound_tls::fingerprint_text(&p))
            }),
        ),
        (
            "credential".to_string(),
            req.credential.clone().map_or(Json::Null, Json::Str),
        ),
    ]));
    let write_row = async {
        let pin = req.pin.map(|p| p.to_vec());
        let port = i32::from(req.port);
        let transport = req.transport.as_str();
        let level = req.level.as_str();
        // A row is never deleted: the token is cleared by setting it null.
        let (token_ct, token_nonce, epoch, clear_token) = match &token {
            Some((ct, nonce, epoch)) => {
                (Some(ct.clone()), Some(nonce.clone()), Some(*epoch), false)
            }
            None => (None, None, None, !keep_token),
        };
        tx.execute(
            "INSERT INTO organisation_log_shipping \
                 (organisation_id, shipping_on, transport, host, port, path, level, pin_sha256, \
                  credential_id, credential_epoch, token_ct, token_nonce, set_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
             ON CONFLICT (organisation_id) DO UPDATE SET \
                 shipping_on = EXCLUDED.shipping_on, transport = EXCLUDED.transport, \
                 host = EXCLUDED.host, port = EXCLUDED.port, path = EXCLUDED.path, \
                 level = EXCLUDED.level, pin_sha256 = EXCLUDED.pin_sha256, \
                 credential_id = EXCLUDED.credential_id, \
                 credential_epoch = CASE WHEN $14 THEN NULL \
                     ELSE coalesce(EXCLUDED.credential_epoch, organisation_log_shipping.credential_epoch) END, \
                 token_ct = CASE WHEN $14 THEN NULL \
                     ELSE coalesce(EXCLUDED.token_ct, organisation_log_shipping.token_ct) END, \
                 token_nonce = CASE WHEN $14 THEN NULL \
                     ELSE coalesce(EXCLUDED.token_nonce, organisation_log_shipping.token_nonce) END, \
                 set_by = EXCLUDED.set_by, set_at = now(), last_error = NULL",
            &[
                &organisation,
                &req.on,
                &transport,
                &req.host,
                &port,
                &req.path,
                &level,
                &pin,
                &req.credential,
                &epoch,
                &token_ct,
                &token_nonce,
                &actor,
                &clear_token,
            ],
        )
        .await
    };
    // The entry is filed while shipping is on, so turning it on and turning it off both reach the
    // log server: on, the row is written first; off, the entry is filed first.
    let appended = if req.on {
        write_row.await?;
        chains::append_org(
            tx,
            auth.ring,
            auth.ctx,
            auth.tenant_key,
            EntryType::LogShippingSet,
            &meta.to_canonical_bytes(),
        )
        .await?
    } else {
        let a = chains::append_org(
            tx,
            auth.ring,
            auth.ctx,
            auth.tenant_key,
            EntryType::LogShippingSet,
            &meta.to_canonical_bytes(),
        )
        .await?;
        write_row.await?;
        a
    };
    if !req.on {
        // Nothing waits for a log server nobody sends to; only the entry just filed, which a
        // later turn-on would send out of its time, goes with it.
        tx.execute(
            "DELETE FROM log_ship_spool WHERE organisation_id = $1",
            &[&organisation],
        )
        .await?;
    }
    answer.insert("changed".to_string(), Json::Bool(true));
    answer.insert("changed_seq".to_string(), Json::Int(appended.seq));
    Ok(Json::Obj(answer))
}

/// What a Steward's Test sends, read in one transaction so the network round holds none.
pub struct TestSend {
    pub organisation: String,
    pub settings: Settings,
    pub token: Result<Option<String>, String>,
    pub entry: worker::Ready,
}

/// A Steward's Test, first half: one entry and the saved settings, read now.
pub async fn prepare_test(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<TestSend, InviteError> {
    require_steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    let actor = auth.ctx.actor().to_string();
    let settings = load(tx, &organisation).await?.ok_or(InviteError::NotOpen(
        "save the log server's settings before testing them",
    ))?;
    let name = display_name(tx, &actor).await?;
    let body = entry_body(
        &EntryFacts {
            organisation: &organisation,
            chain: "org",
            kind: "test",
            account: &actor,
            account_name: name.as_deref(),
            design: None,
            version: None,
            change: None,
        },
        settings.level,
    );
    let at: String = tx
        .query_one(
            "SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')",
            &[],
        )
        .await?
        .get(0);
    let token = match settings.transport {
        Transport::HttpsJson => worker::token_for(tx, auth.ring, &organisation).await,
        Transport::SyslogTls => Ok(None),
    };
    Ok(TestSend {
        organisation,
        settings,
        token,
        entry: worker::Ready { seq: 0, at, body },
    })
}

/// A Steward's Test, the round itself: no transaction is held.
pub async fn run_test(test: &TestSend) -> Result<(), String> {
    match &test.token {
        Ok(token) => {
            worker::deliver(
                &test.settings,
                token.as_deref(),
                std::slice::from_ref(&test.entry),
            )
            .await
        }
        Err(why) => Err(why.clone()),
    }
}

/// A Steward's Test, second half: the result noted on the row and answered `{"ok", "error"}`.
pub async fn finish_test(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    result: &Result<(), String>,
) -> Result<Json, InviteError> {
    let organisation = auth.ctx.tenant().to_string();
    let why: Option<String> = result.as_ref().err().map(|w| w.chars().take(400).collect());
    tx.execute(
        "UPDATE organisation_log_shipping SET last_try_at = now(), last_error = $2 \
          WHERE organisation_id = $1",
        &[&organisation, &why],
    )
    .await?;
    Ok(Json::Obj(BTreeMap::from([
        ("ok".to_string(), Json::Bool(result.is_ok())),
        ("error".to_string(), why.map_or(Json::Null, Json::Str)),
    ])))
}

/// What the Steward's page reads: the settings, the operator's hosts, and how many wait.
pub async fn view(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    config: &LogShipConfig,
) -> Result<Json, InviteError> {
    require_steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    let settings = load(tx, &organisation).await?;
    let waiting: i64 = tx
        .query_one(
            "SELECT count(*) FROM log_ship_spool WHERE organisation_id = $1",
            &[&organisation],
        )
        .await?
        .get(0);
    let opt_i = |v: Option<i64>| v.map_or(Json::Null, Json::Int);
    let mut m = BTreeMap::new();
    m.insert(
        "hosts".to_string(),
        Json::Arr(
            config
                .hosts_for(&organisation)
                .into_iter()
                .map(Json::Str)
                .collect(),
        ),
    );
    m.insert("waiting".to_string(), Json::Int(waiting));
    m.insert(
        "maxAgeDays".to_string(),
        Json::Int((config.max_age.as_secs() / 86_400) as i64),
    );
    m.insert(
        "settings".to_string(),
        match settings {
            None => Json::Null,
            Some(s) => Json::Obj(BTreeMap::from([
                ("on".to_string(), Json::Bool(s.on)),
                (
                    "transport".to_string(),
                    Json::Str(s.transport.as_str().to_string()),
                ),
                ("host".to_string(), Json::Str(s.host)),
                ("port".to_string(), Json::Int(i64::from(s.port))),
                ("path".to_string(), Json::Str(s.path)),
                ("level".to_string(), Json::Str(s.level.as_str().to_string())),
                (
                    "pin".to_string(),
                    s.pin.map_or(Json::Null, |p| {
                        Json::Str(crate::outbound_tls::fingerprint_text(&p))
                    }),
                ),
                (
                    "credential".to_string(),
                    s.credential.map_or(Json::Null, Json::Str),
                ),
                ("hasToken".to_string(), Json::Bool(s.has_token)),
                ("setBy".to_string(), Json::Str(s.set_by)),
                ("setAt".to_string(), Json::Int(s.set_at_ms)),
                ("lastSentAt".to_string(), opt_i(s.last_sent_at_ms)),
                ("lastTryAt".to_string(), opt_i(s.last_try_at_ms)),
                (
                    "lastError".to_string(),
                    s.last_error.map_or(Json::Null, Json::Str),
                ),
                ("dropped".to_string(), Json::Int(s.dropped)),
            ])),
        },
    );
    Ok(Json::Obj(m))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORG: &str = "01JORG0000000000000000000A";

    /// The attack round's second finding: a host listed for one organisation is not another's.
    #[test]
    fn a_host_listed_for_one_organisation_is_not_anothers() {
        let c = LogShipConfig {
            hosts: vec![
                "shared.example.org".to_string(),
                format!("{ORG}=ours.example.org"),
                "01JOTHER00000000000000000B=theirs.example.org".to_string(),
            ],
            ..LogShipConfig::default()
        };
        assert!(c.allows(ORG, "shared.example.org"));
        assert!(c.allows(ORG, "Ours.Example.org"));
        assert!(!c.allows(ORG, "theirs.example.org"));
        assert_eq!(c.hosts_for(ORG), ["shared.example.org", "ours.example.org"]);
    }

    fn config() -> LogShipConfig {
        LogShipConfig {
            hosts: vec!["logs.example.org".to_string()],
            ..LogShipConfig::default()
        }
    }

    fn request() -> Request {
        Request {
            on: true,
            transport: Transport::SyslogTls,
            host: "logs.example.org".to_string(),
            port: 6514,
            path: String::new(),
            level: Level::Names,
            pin: Some([7; 32]),
            credential: None,
        }
    }

    #[test]
    fn only_a_listed_host_and_a_pinned_certificate_turn_shipping_on() {
        assert!(check_request(&request(), &config(), ORG).is_ok());
        assert!(check_request(&request(), &LogShipConfig::default(), ORG).is_err());
        let elsewhere = Request {
            host: "evil.example".to_string(),
            ..request()
        };
        assert!(check_request(&elsewhere, &config(), ORG).is_err());
        let unpinned = Request {
            pin: None,
            ..request()
        };
        assert!(check_request(&unpinned, &config(), ORG).is_err());
        let off_unpinned = Request {
            on: false,
            pin: None,
            ..request()
        };
        assert!(check_request(&off_unpinned, &config(), ORG).is_ok());
        let https_no_token = Request {
            transport: Transport::HttpsJson,
            path: "/logs".to_string(),
            ..request()
        };
        assert!(check_request(&https_no_token, &config(), ORG).is_err());
        for bad in ["logs", "/a b", "/a#b", "/a\r\nHost: x"] {
            assert!(check_path(bad).is_err(), "{bad:?}");
        }
    }

    fn change() -> facts::ChangeFacts {
        facts::ChangeFacts {
            kind: "Device.hostname changed".to_string(),
            thing: Some("sw-core".to_string()),
            ops: 1,
            reverses: None,
            values: vec![facts::ValueChange {
                field: "Device.hostname".to_string(),
                old: Some("sw-old".to_string()),
                new: Some("sw-core".to_string()),
            }],
        }
    }

    fn body(level: Level) -> String {
        let c = change();
        String::from_utf8(
            entry_body(
                &EntryFacts {
                    organisation: "org",
                    chain: "design",
                    kind: &c.kind,
                    account: "acct",
                    account_name: Some("Sam K."),
                    design: Some(("d1", Some("House"))),
                    version: Some(4),
                    change: Some(&c),
                },
                level,
            )
            .to_canonical_bytes(),
        )
        .unwrap()
    }

    /// The card's three levels, each carrying exactly its fields.
    #[test]
    fn each_level_carries_exactly_what_it_says() {
        let kinds = body(Level::Kinds);
        assert!(kinds.contains("Device.hostname changed") && kinds.contains("\"d1\""));
        for absent in ["Sam K.", "House", "sw-core", "sw-old", "values"] {
            assert!(!kinds.contains(absent), "kinds carried {absent}");
        }
        let names = body(Level::Names);
        assert!(names.contains("Sam K.") && names.contains("House") && names.contains("sw-core"));
        assert!(!names.contains("sw-old") && !names.contains("values"));
        let values = body(Level::Values);
        assert!(values.contains("sw-old") && values.contains("\"values\""));
    }
}
