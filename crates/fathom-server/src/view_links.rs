//! **View links** (#50, Sign-offs card "people-permissions-choices", pick A; migration `0091`).
//!
//! Someone with no account opens a design from a link. They see a snapshot taken when the link
//! was made, narrowed by the allowlist AI keys read through (`ai_reading::public_snapshot`, which
//! shares `ai_reading::shown` with an AI key's reading): layout always, addresses and notes only
//! when ticked; never the vault, saved passwords, history, who made what, or serial numbers.
//! Every string is screened as an AI key's is, which recognises a password only in the forms it
//! knows, so a layout-only link also leaves out the layout fields that are sentences a person
//! typed (`ai_reading::WRITTEN_TEXT`: a cable's label, a plan's words); those come with Notes.
//!
//! The rules, each enforced here and most again in `0091`:
//!
//! * Off until a Steward of the whole organisation allows view links ([`set_allowed`]).
//!   Turning them off stops every link at its next open; turning them on again revives none,
//!   because a link opens only under the switch's generation it was made under.
//! * A Steward of the design's folder makes, lists and ends links on it ([`make`],
//!   [`list_for_design`], [`end`]); the link's maker may also end it. A Steward of the whole
//!   organisation sees every link ([`list_for_organisation`]).
//! * A link lasts [`DEFAULT_DAYS`] by default and [`MAX_DAYS`] at most.
//! * The link is `vl_` and 64 hex characters (256 random bits), carried in the address's
//!   fragment (`/view#vl_…`) so it never reaches a request line, a log or a `Referer`; the
//!   server keeps only its SHA-256. W3C TAG, "Good Practices for Capability URLs" (Finding,
//!   30 October 2014; read 11 December 2026): 120 bits or more, expire, revocable, the fragment
//!   avoids `Referer` leakage, and rate-limit the URL space.
//! * A link acts as its maker at every open: it stops when they are no longer a member, are
//!   disabled, or no longer hold Steward on the design's folder. Disabling the maker ends their
//!   links outright ([`end_links_of_disabled_account`]), so enabling them again revives none.
//! * Live links are listed first, so every live one is on the list.
//! * Every open is filed on the organisation's sealed history (`view_link_opened`, as the
//!   system account), and one link opens at most [`OPENS_PER_HOUR`] times an hour, so a
//!   stranger holding a link cannot grow the sealed history at their own pace.
//! * An organisation has at most [`LIVE_PER_ORGANISATION`] live links.

use std::collections::{BTreeMap, BTreeSet};

use deadpool_postgres::Transaction;
use fathom_canon::Json;
use sha2::{Digest, Sha256};

use crate::ai_reading::{self, Tier};
use crate::authority::Capability;
use crate::chain::EntryType;
use crate::chains::{self, ChainStoreError};
use crate::crypto::{self, CryptoError};
use crate::designs::{self, DesignError, NameOpener};
use crate::grants::{self, Authority, AuthorityError, EpochWatch};
use crate::heads::HeadStore;
use crate::keys::{self, KeyRing, KeyStoreError};
use crate::repo::{self, AccountId, DesignId, OrganisationId, RepoError};

/// How long a link lasts when its maker does not say.
pub const DEFAULT_DAYS: i64 = 7;
/// The longest a link may last (the card's ceiling; `0091` checks it too).
pub const MAX_DAYS: i64 = 30;
/// Opens one link takes in an hour before it answers "try again later".
pub const OPENS_PER_HOUR: i32 = 60;
/// Live links one organisation may hold at once.
pub const LIVE_PER_ORGANISATION: i64 = 100;
/// The rows a list answers, newest first.
/// Live links first, so every live one is listed: at most [`LIVE_PER_ORGANISATION`] can be.
const LIST_MAX: i64 = 200;

const TOKEN_PREFIX: &str = "vl_";
const AAD_SNAPSHOT: &[u8] = b"fathom/view-link/snapshot/v1";

/// Why a view link act did not happen.
#[derive(Debug)]
pub enum ViewLinkError {
    /// A caller who may not do this; the sentence says who may.
    Refused(&'static str),
    /// A request of the wrong shape.
    Invalid(&'static str),
    /// No such link (or not one this caller may see), or a token that names none.
    NotFound,
    /// The link exists but no longer opens; the sentence says why, in the viewer's words.
    Gone(&'static str),
    /// Too many opens this hour, or too many live links.
    Busy {
        why: &'static str,
        retry_after_seconds: Option<i64>,
    },
    Design(DesignError),
    Authority(AuthorityError),
    Db(tokio_postgres::Error),
    Keys(KeyStoreError),
    Chain(ChainStoreError),
    Crypto(CryptoError),
    Corrupt(&'static str),
}

impl std::fmt::Display for ViewLinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(w) | Self::Invalid(w) | Self::Gone(w) | Self::Corrupt(w) => {
                f.write_str(w)
            }
            Self::Busy { why, .. } => f.write_str(why),
            Self::NotFound => f.write_str("no such view link"),
            Self::Design(e) => write!(f, "{e}"),
            Self::Authority(e) => write!(f, "{e}"),
            Self::Db(e) => write!(f, "database: {e}"),
            Self::Keys(e) => write!(f, "keys: {e}"),
            Self::Chain(e) => write!(f, "chain: {e}"),
            Self::Crypto(e) => write!(f, "crypto: {e}"),
        }
    }
}

impl From<tokio_postgres::Error> for ViewLinkError {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Db(e)
    }
}
impl From<KeyStoreError> for ViewLinkError {
    fn from(e: KeyStoreError) -> Self {
        Self::Keys(e)
    }
}
impl From<ChainStoreError> for ViewLinkError {
    fn from(e: ChainStoreError) -> Self {
        Self::Chain(e)
    }
}
impl From<CryptoError> for ViewLinkError {
    fn from(e: CryptoError) -> Self {
        Self::Crypto(e)
    }
}
impl From<AuthorityError> for ViewLinkError {
    fn from(e: AuthorityError) -> Self {
        Self::Authority(e)
    }
}
impl From<DesignError> for ViewLinkError {
    fn from(e: DesignError) -> Self {
        Self::Design(e)
    }
}

/// The organisation's switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub allowed: bool,
    /// 0 before anyone has touched the switch.
    pub generation: i64,
}

/// One link as a Steward's list shows it. Never the token.
#[derive(Clone, Debug)]
pub struct LinkView {
    pub id: String,
    pub design: String,
    pub design_name: Option<String>,
    pub design_version: i64,
    pub made_by: String,
    pub made_by_name: String,
    pub made_at_unix: i64,
    pub expires_at_unix: i64,
    pub ended_at_unix: Option<i64>,
    pub ended_by_name: Option<String>,
    pub addresses: bool,
    pub notes: bool,
    pub opens: i64,
    pub last_opened_at_unix: Option<i64>,
    /// Opens now: not ended, not expired, and made under the switch as it stands.
    pub live: bool,
}

impl LinkView {
    pub fn to_json(&self) -> Json {
        let opt_int = |v: Option<i64>| v.map(Json::Int).unwrap_or(Json::Null);
        let opt_str = |v: &Option<String>| v.clone().map(Json::Str).unwrap_or(Json::Null);
        let mut m = BTreeMap::new();
        m.insert("id".into(), Json::Str(self.id.clone()));
        m.insert("design".into(), Json::Str(self.design.clone()));
        m.insert("designName".into(), opt_str(&self.design_name));
        m.insert("designVersion".into(), Json::Int(self.design_version));
        m.insert("madeBy".into(), Json::Str(self.made_by.clone()));
        m.insert("madeByName".into(), Json::Str(self.made_by_name.clone()));
        m.insert("madeAt".into(), Json::Int(self.made_at_unix));
        m.insert("expiresAt".into(), Json::Int(self.expires_at_unix));
        m.insert("endedAt".into(), opt_int(self.ended_at_unix));
        m.insert("endedByName".into(), opt_str(&self.ended_by_name));
        m.insert("addresses".into(), Json::Bool(self.addresses));
        m.insert("notes".into(), Json::Bool(self.notes));
        m.insert("opens".into(), Json::Int(self.opens));
        m.insert("lastOpenedAt".into(), opt_int(self.last_opened_at_unix));
        m.insert("live".into(), Json::Bool(self.live));
        Json::Obj(m)
    }
}

/// A link just made: its view, and the token, shown this once.
pub struct Made {
    pub link: LinkView,
    pub token: String,
}

/// What an open hands the viewer.
pub struct Opened {
    pub design_name: Option<String>,
    pub made_at_unix: i64,
    pub expires_at_unix: i64,
    pub addresses: bool,
    pub notes: bool,
    /// The snapshot in the design's plaintext face (`fathom_workspace::write_plain`).
    pub plain: String,
    /// Catalogue model names the snapshot uses.
    pub models: Vec<String>,
    /// Fields left out because they read as a credential.
    pub withheld: i64,
}

fn actor(auth: &Authority<'_>) -> String {
    auth.ctx.actor().to_string()
}

fn tenant(auth: &Authority<'_>) -> String {
    auth.ctx.tenant().to_string()
}

/// The token for 32 random bytes, and its SHA-256.
fn new_token() -> Result<(String, [u8; 32]), ViewLinkError> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|_| CryptoError::NoRandomness)?;
    let hash: [u8; 32] = Sha256::digest(raw).into();
    Ok((format!("{TOKEN_PREFIX}{}", crypto::hex(&raw)), hash))
}

/// The SHA-256 of a token's 32 bytes, or `None` for anything not shaped like one.
/// Whether `token` has a link token's shape: `vl_` and 64 lowercase hex characters. Asked
/// before anything touches the database.
pub fn is_token_shaped(token: &str) -> bool {
    parse_token(token).is_some()
}

fn parse_token(token: &str) -> Option<[u8; 32]> {
    let hex = token.strip_prefix(TOKEN_PREFIX)?;
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let raw = crypto::unhex(hex)?;
    Some(Sha256::digest(&raw).into())
}

fn aad(organisation: &str, link: &str, design: &str, epoch: i32) -> Vec<u8> {
    let mut out = Vec::new();
    crypto::lp(&mut out, AAD_SNAPSHOT);
    crypto::lp(&mut out, organisation.as_bytes());
    crypto::lp(&mut out, link.as_bytes());
    crypto::lp(&mut out, design.as_bytes());
    crypto::u32_le(&mut out, epoch as u32);
    out
}

/// The switch as it stands.
pub async fn settings(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<Settings, ViewLinkError> {
    settings_of(tx, &tenant(auth)).await
}

async fn settings_of(tx: &Transaction<'_>, organisation: &str) -> Result<Settings, ViewLinkError> {
    let row = tx
        .query_opt(
            "SELECT allowed, generation FROM view_link_settings WHERE organisation_id = $1",
            &[&organisation],
        )
        .await?;
    Ok(match row {
        Some(r) => Settings {
            allowed: r.get(0),
            generation: r.get(1),
        },
        None => Settings {
            allowed: false,
            generation: 0,
        },
    })
}

/// Allow view links in this organisation, or stop them. A Steward of the whole organisation.
/// Setting what is already set changes nothing and files nothing.
pub async fn set_allowed(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    allowed: bool,
) -> Result<Settings, ViewLinkError> {
    if !grants::is_steward(tx, auth).await? {
        return Err(ViewLinkError::Refused(
            "only a Steward of the whole organisation can allow or stop view links",
        ));
    }
    let organisation = tenant(auth);
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext($1))",
        &[&format!("view_link_settings:{organisation}")],
    )
    .await?;
    let current = settings_of(tx, &organisation).await?;
    if current.allowed == allowed {
        return Ok(current);
    }
    let generation = current.generation + 1;
    tx.execute(
        "INSERT INTO view_link_settings (organisation_id, allowed, generation, changed_by) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (organisation_id) DO UPDATE \
         SET allowed = EXCLUDED.allowed, generation = EXCLUDED.generation, \
             changed_by = EXCLUDED.changed_by, changed_at = now()",
        &[&organisation, &allowed, &generation, &actor(auth)],
    )
    .await?;
    chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::ViewLinksAllowed,
        &crate::ai::metadata(
            EntryType::ViewLinksAllowed,
            &[
                ("allowed", Json::Bool(allowed)),
                ("generation", Json::Int(generation)),
                ("actor", Json::Str(actor(auth))),
            ],
        ),
    )
    .await?;
    Ok(Settings {
        allowed,
        generation,
    })
}

/// The design's folder, when the caller is a Steward of it; `NotFound` for a design that is
/// not here and `Refused` for one whose folder the caller does not steward.
async fn stewarded_design(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<Option<crate::repo::ScopeId>, ViewLinkError> {
    let row = tx
        .query_opt(
            "SELECT scope_id FROM designs WHERE id = $1 AND organisation_id = $2",
            &[&design.to_string(), &tenant(auth)],
        )
        .await?;
    let Some(row) = row else {
        return Err(ViewLinkError::NotFound);
    };
    let scope: Option<String> = row.get(0);
    let scope = match scope {
        Some(s) => Some(
            s.parse()
                .map_err(|_| ViewLinkError::Corrupt("design scope id"))?,
        ),
        None => None,
    };
    if !grants::holds(tx, auth, scope, Capability::Steward).await? {
        return Err(ViewLinkError::Refused(
            "only a Steward of this design's folder can make or see its view links",
        ));
    }
    Ok(scope)
}

/// Make a view link on `design`: a snapshot of its current version at the ticked levels,
/// lasting `days`. A Steward of the design's folder, while the organisation allows links.
pub async fn make(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    heads: Option<&HeadStore>,
    design: DesignId,
    days: i64,
    addresses: bool,
    notes: bool,
) -> Result<Made, ViewLinkError> {
    if !(1..=MAX_DAYS).contains(&days) {
        return Err(ViewLinkError::Invalid(
            "a view link lasts from 1 to 30 days",
        ));
    }
    let organisation = tenant(auth);
    let switch = settings_of(tx, &organisation).await?;
    if !switch.allowed {
        return Err(ViewLinkError::Refused(
            "view links are off in this organisation; a Steward of the whole organisation can allow them",
        ));
    }
    let scope = stewarded_design(tx, auth, design).await?;

    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext($1))",
        &[&format!("view_links:{organisation}")],
    )
    .await?;
    let live: i64 = tx
        .query_one(
            "SELECT count(*) FROM view_links WHERE organisation_id = $1 \
             AND ended_at IS NULL AND expires_at > now() AND generation = $2",
            &[&organisation, &switch.generation],
        )
        .await?
        .get(0);
    if live >= LIVE_PER_ORGANISATION {
        return Err(ViewLinkError::Busy {
            why: "this organisation already has 100 view links open; end some first",
            retry_after_seconds: None,
        });
    }

    let stored = designs::read_version_in_tx(tx, auth, heads, design, scope, None).await?;
    let name = design_name(tx, auth, &design.to_string()).await?;
    let mut tiers: BTreeSet<Tier> = [Tier::Layout].into_iter().collect();
    if addresses {
        tiers.insert(Tier::Addresses);
    }
    if notes {
        tiers.insert(Tier::Notes);
    }
    let now_ms = u64::try_from(crypto::now_unix()).unwrap_or(0) * 1000;
    // Built and written out before the next await: a graph is not `Send`.
    let (plain, withheld, models) = {
        let graph = fathom_workspace::read_plain(&stored.payload)
            .map_err(|_| ViewLinkError::Corrupt("a stored design that does not parse"))?;
        let snap =
            ai_reading::public_snapshot(&graph, &tiers, now_ms).map_err(ViewLinkError::Corrupt)?;
        let plain = fathom_workspace::write_plain(&snap.graph)
            .map_err(|_| ViewLinkError::Corrupt("a snapshot that does not write"))?;
        (plain, snap.withheld, snap.models)
    };
    let plain = String::from_utf8(plain)
        .map_err(|_| ViewLinkError::Corrupt("a snapshot that is not text"))?;

    let mut body = BTreeMap::new();
    body.insert(
        "name".to_string(),
        name.clone().map(Json::Str).unwrap_or(Json::Null),
    );
    body.insert(
        "models".to_string(),
        Json::Arr(models.into_iter().map(Json::Str).collect()),
    );
    body.insert("withheld".to_string(), Json::Int(withheld as i64));
    body.insert("design".to_string(), Json::Str(plain));
    let sealed_plain = Json::Obj(body).to_canonical_bytes();

    let id = crate::ids::new_ulid().to_string();
    let design_text = design.to_string();
    let key = keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?;
    let nonce = crypto::random_nonce()?;
    let ciphertext = crypto::seal(
        &key.key,
        &nonce,
        &sealed_plain,
        &aad(&organisation, &id, &design_text, key.epoch),
    )?;
    keys::count_write_under_org_content_key(tx, &organisation, key.epoch).await?;
    let (token, hash) = new_token()?;
    let row = tx
        .query_one(
            "INSERT INTO view_links (organisation_id, id, design_id, token_hash, generation, \
                 made_by, expires_at, design_version, addresses, notes, ciphertext, nonce, key_epoch) \
             VALUES ($1, $2, $3, $4, $5, $6, now() + make_interval(days => $7::int), $8, $9, \
                 $10, $11, $12, $13) \
             RETURNING extract(epoch from made_at)::bigint, extract(epoch from expires_at)::bigint",
            &[
                &organisation,
                &id,
                &design_text,
                &hash.to_vec(),
                &switch.generation,
                &actor(auth),
                &(days as i32),
                &stored.version,
                &addresses,
                &notes,
                &ciphertext,
                &nonce.to_vec(),
                &key.epoch,
            ],
        )
        .await?;
    let (made_at, expires_at): (i64, i64) = (row.get(0), row.get(1));
    chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::ViewLinkMade,
        &crate::ai::metadata(
            EntryType::ViewLinkMade,
            &[
                ("link", Json::Str(id.clone())),
                ("design", Json::Str(design_text.clone())),
                ("version", Json::Int(stored.version)),
                ("addresses", Json::Bool(addresses)),
                ("notes", Json::Bool(notes)),
                ("expires_at", Json::Int(expires_at)),
                ("actor", Json::Str(actor(auth))),
            ],
        ),
    )
    .await?;
    let made_by_name = account_name(tx, &actor(auth)).await?;
    Ok(Made {
        link: LinkView {
            id,
            design: design_text,
            design_name: name,
            design_version: stored.version,
            made_by: actor(auth),
            made_by_name,
            made_at_unix: made_at,
            expires_at_unix: expires_at,
            ended_at_unix: None,
            ended_by_name: None,
            addresses,
            notes,
            opens: 0,
            last_opened_at_unix: None,
            live: true,
        },
        token,
    })
}

async fn account_name(tx: &Transaction<'_>, account: &str) -> Result<String, ViewLinkError> {
    Ok(tx
        .query_opt(
            "SELECT display_name FROM accounts WHERE id = $1",
            &[&account],
        )
        .await?
        .and_then(|r| r.get::<_, Option<String>>(0))
        .unwrap_or_default())
}

async fn design_name(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: &str,
) -> Result<Option<String>, ViewLinkError> {
    let row = tx
        .query_opt(
            "SELECT name_ciphertext, name_nonce, name_key_epoch FROM designs \
             WHERE id = $1 AND organisation_id = $2",
            &[&design, &tenant(auth)],
        )
        .await?;
    let sealed = row.and_then(|r| {
        let c: Option<Vec<u8>> = r.get(0);
        let n: Option<Vec<u8>> = r.get(1);
        let e: Option<i32> = r.get(2);
        match (c, n, e) {
            (Some(c), Some(n), Some(e)) => Some((c, n, e)),
            _ => None,
        }
    });
    Ok(NameOpener::new(auth).open(tx, design, sealed).await?)
}

const LIST_COLUMNS: &str = "l.id, l.design_id, l.design_version, l.made_by, \
     coalesce(m.display_name, ''), extract(epoch from l.made_at)::bigint, \
     extract(epoch from l.expires_at)::bigint, extract(epoch from l.ended_at)::bigint, \
     e.display_name, l.addresses, l.notes, l.opens, extract(epoch from l.last_opened_at)::bigint, \
     (l.ended_at IS NULL AND l.expires_at > now() AND l.generation = $2), \
     d.name_ciphertext, d.name_nonce, d.name_key_epoch";

async fn list_rows(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: Option<&str>,
) -> Result<Vec<LinkView>, ViewLinkError> {
    let organisation = tenant(auth);
    let switch = settings_of(tx, &organisation).await?;
    let live_generation = if switch.allowed {
        switch.generation
    } else {
        -1
    };
    let sql = format!(
        "SELECT {LIST_COLUMNS} FROM view_links l \
         JOIN designs d ON d.id = l.design_id AND d.organisation_id = l.organisation_id \
         LEFT JOIN accounts m ON m.id = l.made_by \
         LEFT JOIN accounts e ON e.id = l.ended_by \
         WHERE l.organisation_id = $1 AND ($3::text IS NULL OR l.design_id = $3) \
         ORDER BY (l.ended_at IS NULL AND l.expires_at > now() AND l.generation = $2) DESC, \
                  l.made_at DESC, l.id DESC LIMIT {LIST_MAX}"
    );
    let rows = tx
        .query(&sql, &[&organisation, &live_generation, &design])
        .await?;
    let mut names = NameOpener::new(auth);
    let mut out = Vec::new();
    for r in rows {
        let design: String = r.get(1);
        let sealed = match (
            r.get::<_, Option<Vec<u8>>>(14),
            r.get::<_, Option<Vec<u8>>>(15),
            r.get::<_, Option<i32>>(16),
        ) {
            (Some(c), Some(n), Some(e)) => Some((c, n, e)),
            _ => None,
        };
        let design_name = names.open(tx, &design, sealed).await?;
        out.push(LinkView {
            id: r.get(0),
            design,
            design_name,
            design_version: r.get(2),
            made_by: r.get(3),
            made_by_name: r.get(4),
            made_at_unix: r.get(5),
            expires_at_unix: r.get(6),
            ended_at_unix: r.get(7),
            ended_by_name: r.get(8),
            addresses: r.get(9),
            notes: r.get(10),
            opens: r.get(11),
            last_opened_at_unix: r.get(12),
            live: r.get(13),
        });
    }
    Ok(out)
}

/// Every link on one design, newest first. A Steward of the design's folder.
pub async fn list_for_design(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<Vec<LinkView>, ViewLinkError> {
    stewarded_design(tx, auth, design).await?;
    list_rows(tx, auth, Some(&design.to_string())).await
}

/// Every link in the organisation, newest first. A Steward of the whole organisation.
pub async fn list_for_organisation(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<Vec<LinkView>, ViewLinkError> {
    if !grants::is_steward(tx, auth).await? {
        return Err(ViewLinkError::Refused(
            "only a Steward of the whole organisation sees every view link",
        ));
    }
    list_rows(tx, auth, None).await
}

/// End a link now. A Steward of its design's folder, or whoever made it. Ending an ended link
/// changes nothing.
pub async fn end(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    link: &str,
) -> Result<(), ViewLinkError> {
    let organisation = tenant(auth);
    let row = tx
        .query_opt(
            "SELECT design_id, made_by, ended_at IS NOT NULL FROM view_links \
             WHERE organisation_id = $1 AND id = $2 FOR UPDATE",
            &[&organisation, &link],
        )
        .await?
        .ok_or(ViewLinkError::NotFound)?;
    let (design, made_by, ended): (String, String, bool) = (row.get(0), row.get(1), row.get(2));
    if made_by != actor(auth) {
        let design: DesignId = design
            .parse()
            .map_err(|_| ViewLinkError::Corrupt("view link design id"))?;
        match stewarded_design(tx, auth, design).await {
            Ok(_) => {}
            Err(ViewLinkError::Refused(_)) => {
                return Err(ViewLinkError::Refused(
                    "only a Steward of this design's folder, or whoever made the link, can end it",
                ))
            }
            Err(e) => return Err(e),
        }
    }
    if ended {
        return Ok(());
    }
    tx.execute(
        "UPDATE view_links SET ended_at = now(), ended_by = $3 \
         WHERE organisation_id = $1 AND id = $2",
        &[&organisation, &link, &actor(auth)],
    )
    .await?;
    chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::ViewLinkEnded,
        &crate::ai::metadata(
            EntryType::ViewLinkEnded,
            &[
                ("link", Json::Str(link.to_string())),
                ("design", Json::Str(design)),
                ("actor", Json::Str(actor(auth))),
            ],
        ),
    )
    .await?;
    Ok(())
}

/// #50 attack round, 2026-12-11: disabling an account ends every live view link it made, in
/// every organisation, as it ends the account's browsers and AI app connections
/// (`sessions::end_every_session_of_disabled_account` calls this in the same transaction).
/// [`open`] already refuses them while the account is disabled; ending them means enabling the
/// account again does not bring them back. Each is ended in the maker's own name (`ended_by`
/// names an account, and an operator who disables one is not an account): the link stopped
/// because its maker did. Restores the custody, tenant and account it set. Returns how many
/// links ended.
pub async fn end_links_of_disabled_account(
    tx: &Transaction<'_>,
    account: &str,
) -> Result<u64, tokio_postgres::Error> {
    let prior = tx
        .query_one(
            "SELECT coalesce(current_setting('app.tenant_id', true), ''), \
                    coalesce(current_setting('app.account_id', true), ''), \
                    coalesce(current_setting('app.view_link_custody', true), '')",
            &[],
        )
        .await?;
    let (prior_tenant, prior_account, prior_custody): (String, String, String) =
        (prior.get(0), prior.get(1), prior.get(2));
    tx.execute(
        "SELECT set_config('app.view_link_custody', 'yes', true)",
        &[],
    )
    .await?;
    let organisations = tx
        .query(
            "SELECT DISTINCT organisation_id FROM view_links \
              WHERE made_by = $1 AND ended_at IS NULL",
            &[&account],
        )
        .await?;
    tx.execute("SELECT set_config('app.view_link_custody', '', true)", &[])
        .await?;
    let mut ended = 0;
    for row in &organisations {
        let organisation: String = row.get(0);
        tx.execute(
            "SELECT set_config('app.tenant_id', $1, true), set_config('app.account_id', $2, true)",
            &[&organisation, &account],
        )
        .await?;
        ended += tx
            .execute(
                "UPDATE view_links SET ended_at = now(), ended_by = $2 \
                  WHERE organisation_id = $1 AND made_by = $2 AND ended_at IS NULL",
                &[&organisation, &account],
            )
            .await?;
    }
    tx.execute(
        "SELECT set_config('app.tenant_id', $1, true), set_config('app.account_id', $2, true), \
                set_config('app.view_link_custody', $3, true)",
        &[&prior_tenant, &prior_account, &prior_custody],
    )
    .await?;
    Ok(ended)
}

/// **Open a link, with no account.** See the module doc. The organisation is the one the row
/// found by the token's hash names; from there the link acts as its maker, as an AI key acts
/// as its owner (`ai::open`): the maker's own tenant context, and a Steward of the design's
/// folder by the same walk every request runs, asked now and not when the link was made. A
/// token not shaped like one, or one that names no link, is [`ViewLinkError::NotFound`]; a
/// link that no longer opens is [`ViewLinkError::Gone`].
pub async fn open(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    watch: &EpochWatch,
    token: &str,
) -> Result<Opened, ViewLinkError> {
    let hash = parse_token(token).ok_or(ViewLinkError::NotFound)?;
    tx.execute(
        "SELECT set_config('app.account_id', '', true), \
                set_config('app.view_link_custody', 'yes', true)",
        &[],
    )
    .await?;
    let found = tx
        .query_opt(
            "SELECT organisation_id, id FROM view_links WHERE token_hash = $1",
            &[&hash.to_vec()],
        )
        .await;
    tx.execute("SELECT set_config('app.view_link_custody', '', true)", &[])
        .await?;
    let (organisation, id): (String, String) = match found? {
        Some(r) => (r.get(0), r.get(1)),
        None => return Err(ViewLinkError::NotFound),
    };
    tx.execute(
        "SELECT set_config('app.tenant_id', $1, true)",
        &[&organisation],
    )
    .await?;

    let row = tx
        .query_opt(
            "SELECT design_id, generation, made_by, extract(epoch from made_at)::bigint, \
                    extract(epoch from expires_at)::bigint, expires_at > now(), \
                    ended_at IS NOT NULL, addresses, notes, \
                    (hour_started_at IS NULL OR hour_started_at <= now() - interval '1 hour'), \
                    hour_opens, \
                    ceil(extract(epoch from (hour_started_at + interval '1 hour' - now())))::bigint, \
                    opens, ciphertext, nonce, key_epoch \
             FROM view_links WHERE organisation_id = $1 AND id = $2 FOR UPDATE",
            &[&organisation, &id],
        )
        .await?
        .ok_or(ViewLinkError::NotFound)?;
    let design: String = row.get(0);
    let generation: i64 = row.get(1);
    let made_by: String = row.get(2);
    let (made_at, expires_at): (i64, i64) = (row.get(3), row.get(4));
    if row.get::<_, bool>(6) {
        return Err(ViewLinkError::Gone(
            "This link was ended by the organisation that made it.",
        ));
    }
    if !row.get::<_, bool>(5) {
        return Err(ViewLinkError::Gone("This link has expired."));
    }
    let switch = settings_of(tx, &organisation).await?;
    if !switch.allowed || switch.generation != generation {
        return Err(ViewLinkError::Gone(
            "The organisation that made this link has turned view links off.",
        ));
    }
    // The maker, now: still a member, not disabled, and still a Steward of the design's folder.
    let stopped = || {
        ViewLinkError::Gone(
            "Whoever made this link can no longer share this design, so it has stopped.",
        )
    };
    let tenant: OrganisationId = organisation
        .parse()
        .map_err(|_| ViewLinkError::Corrupt("view link organisation"))?;
    let maker: AccountId = made_by
        .parse()
        .map_err(|_| ViewLinkError::Corrupt("view link maker"))?;
    let ctx = match repo::open_tenant_context(tx, tenant, maker).await {
        Ok(ctx) => ctx,
        Err(RepoError::NotAMember) => return Err(stopped()),
        Err(e) => return Err(AuthorityError::from(e).into()),
    };
    if repo::account_disabled(tx, &made_by).await? != Some(false) {
        return Err(stopped());
    }
    let tenant_key = keys::tenant_key(tx, ring, &ctx).await?;
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch,
    };
    let design_id: DesignId = design
        .parse()
        .map_err(|_| ViewLinkError::Corrupt("view link design"))?;
    match stewarded_design(tx, &auth, design_id).await {
        Ok(_) => {}
        Err(ViewLinkError::Refused(_) | ViewLinkError::NotFound) => return Err(stopped()),
        Err(e) => return Err(e),
    }
    let new_hour: bool = row.get(9);
    let hour_opens: i32 = if new_hour { 0 } else { row.get(10) };
    if hour_opens >= OPENS_PER_HOUR {
        return Err(ViewLinkError::Busy {
            why: "This link has been opened a lot in the last hour. Try again later.",
            retry_after_seconds: row.get::<_, Option<i64>>(11).map(|s| s.max(1)),
        });
    }
    let opens: i64 = row.get(12);
    let ciphertext: Vec<u8> = row.get(13);
    let nonce: [u8; crypto::NONCE_LEN] = row
        .get::<_, Vec<u8>>(14)
        .try_into()
        .map_err(|_| ViewLinkError::Corrupt("view link nonce"))?;
    let epoch: i32 = row.get(15);

    let content = keys::org_content_key_at_epoch(tx, &ctx, &tenant_key, epoch).await?;
    let plain = crypto::open(
        &content,
        &nonce,
        &ciphertext,
        &aad(&organisation, &id, &design, epoch),
    )?;
    let Ok(Json::Obj(mut body)) = Json::parse_canonical(&plain) else {
        return Err(ViewLinkError::Corrupt("view link snapshot"));
    };
    let design_name = match body.remove("name") {
        Some(Json::Str(n)) => Some(n),
        _ => None,
    };
    let models = match body.remove("models") {
        Some(Json::Arr(items)) => items
            .into_iter()
            .filter_map(|m| match m {
                Json::Str(s) => Some(s),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let withheld = match body.remove("withheld") {
        Some(Json::Int(n)) => n,
        _ => 0,
    };
    let Some(Json::Str(snapshot)) = body.remove("design") else {
        return Err(ViewLinkError::Corrupt("view link snapshot"));
    };

    tx.execute(
        "UPDATE view_links SET opens = opens + 1, last_opened_at = now(), \
             hour_started_at = CASE WHEN $3 THEN now() ELSE hour_started_at END, \
             hour_opens = $4 \
         WHERE organisation_id = $1 AND id = $2",
        &[&organisation, &id, &new_hour, &(hour_opens + 1)],
    )
    .await?;
    chains::append_org_as(
        tx,
        ring,
        &organisation,
        crate::system_account::SYSTEM_ACCOUNT_ID,
        &tenant_key,
        EntryType::ViewLinkOpened,
        &crate::ai::metadata(
            EntryType::ViewLinkOpened,
            &[
                ("link", Json::Str(id.clone())),
                ("design", Json::Str(design)),
                ("open", Json::Int(opens + 1)),
            ],
        ),
    )
    .await?;
    let addresses: bool = row.get(7);
    let notes: bool = row.get(8);
    Ok(Opened {
        design_name,
        made_at_unix: made_at,
        expires_at_unix: expires_at,
        addresses,
        notes,
        plain: snapshot,
        models,
        withheld,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_256_random_bits_and_only_its_own_shape_parses() {
        let (token, hash) = new_token().unwrap();
        assert!(token.starts_with("vl_"));
        assert_eq!(token.len(), 3 + 64);
        assert_eq!(parse_token(&token), Some(hash));
        let (other, _) = new_token().unwrap();
        assert_ne!(token, other);
        for bad in [
            "",
            "vl_",
            &token[..token.len() - 1],
            &token.to_uppercase(),
            &token.replacen("vl_", "inv_", 1),
            &format!("{token}0"),
        ] {
            assert_eq!(parse_token(bad), None, "{bad}");
        }
    }
}
