//! **Reading NetBird** (ADR-0114; migration `0335`). A Steward lists a NetBird management API
//! Fathom may read: a self-hosted one by an address inside a management range, or NetBird Cloud by
//! a **named public host**, which exists only after a Steward turned that on for the organisation.
//! The reader (`helpers/reader/src/netbird.rs`) does the contact; these are the rules around it.
//!
//! - **First contact sends nothing.** `learn` asks the reader with no confirmed key: it shows the
//!   certificate and, for a chain to a shipped root, the issuing key, and sends no token.
//! - **A Steward confirms what they were shown** by typing the last 16 hex characters of each key
//!   (at most four issuing keys for `public_ca`, one certificate for `exact`). A key never shown
//!   cannot be confirmed, so a typed value is checked against what the reader showed.
//! - **A read** needs a confirmed key, a Steward who can draw on the design, and a vault login
//!   (kind `api`, ticked read-only) holding the token; opening it is filed as `vault_read`. The
//!   reading is checked again here (the credential gate and the hidden-character pass) and
//!   returned to the browser, which compares it with the open design. **The server never applies
//!   a reading to a design.**
//! - The list, the setting and each change are on the organisation's history as
//!   `device_read_source_set` with system `netbird` (no new entry type).

use std::collections::BTreeMap;
use std::net::IpAddr;

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::authority::{self, Capability, RowFacts};
use crate::chain::EntryType;
use crate::chains;
use crate::device_read::{Range, Settings};
use crate::device_reading as reading;
use crate::grants::{self, Authority};
use crate::keys::KeyRing;
use crate::vault::{entry_metadata, VaultError};

/// The most NetBird hosts an organisation keeps at once.
pub const MAX_HOSTS: usize = 8;
/// The most issuing keys a Steward confirms for one host (Let's Encrypt rotates among four).
pub const MAX_KEYS: usize = 4;
/// What a person who is not a Steward is told.
pub const NEEDS_A_STEWARD: &str = "only a Steward lists, confirms or reads a NetBird host";

fn s(v: &str) -> Json {
    Json::Str(v.to_string())
}

fn is_ulid(v: &str) -> bool {
    fathom_id::Ulid::decode(v).map(|u| u.to_string()).as_deref() == Ok(v)
}

/// A SHA-256 fingerprint as the reader writes one: 32 colon-separated upper-case hex pairs.
pub fn fingerprint_ok(f: &str) -> bool {
    f.len() == 95
        && f.split(':').count() == 32
        && f.split(':').all(|p| {
            p.len() == 2
                && p.bytes()
                    .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
        })
}

/// The last 16 hex characters a Steward types, taken as typed: letters of either case, spaces or
/// colons between them ignored. `None` unless exactly 16 hex digits remain.
pub fn typed_tail(typed: &str) -> Option<String> {
    let t: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ':')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    (t.len() == 16 && t.bytes().all(|b| b.is_ascii_hexdigit())).then_some(t)
}

fn hex_of(fingerprint: &str) -> String {
    fingerprint.replace(':', "").to_ascii_lowercase()
}

/// How a host's certificate is trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Exact,
    PublicCa,
}

impl Trust {
    pub fn as_str(self) -> &'static str {
        match self {
            Trust::Exact => "exact",
            Trust::PublicCa => "public_ca",
        }
    }
    fn parse(v: &str) -> Option<Trust> {
        match v {
            "exact" => Some(Trust::Exact),
            "public_ca" => Some(Trust::PublicCa),
            _ => None,
        }
    }
}

/// A NetBird host, as a Steward set it.
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    pub id: String,
    pub name: String,
    /// The DNS name: the certificate's name, and the host a public read is made to.
    pub host: String,
    /// A self-hosted NetBird's management address, inside a listed range; `None` is a named
    /// public host.
    pub address: Option<IpAddr>,
    pub trust: Trust,
    /// SHA-256 fingerprints: the one certificate for `exact`, up to four issuing keys otherwise.
    pub confirmed: Vec<String>,
    /// What the last first contact showed: `{certificate, issuers: [{key, name}]}`.
    pub learned: Option<Json>,
    /// Whether the optional `/api/routes` is read.
    pub routes: bool,
    /// The vault login's id; never the token.
    pub login: String,
    pub added_by: String,
    pub added_at_ms: i64,
    /// The row's version and the chain entry that filed its last change: both in its seal.
    pub version: i32,
    pub seq: i64,
}

impl Host {
    /// What a Steward types, checked: `{name, host, address?, trust?, routes?, login}`. A host with
    /// no address is a named public host and needs the organisation's setting on; one with an
    /// address must be inside a listed range.
    pub fn from_json(j: &Json) -> Result<Host, &'static str> {
        const FORM: &str = "a NetBird host is {name, host, address, trust, routes, login}";
        let Json::Obj(m) = j else {
            return Err(FORM);
        };
        const KEYS: [&str; 6] = ["name", "host", "address", "trust", "routes", "login"];
        if m.keys().any(|k| !KEYS.contains(&k.as_str())) {
            return Err(FORM);
        }
        let text = |k: &str| match m.get(k) {
            Some(Json::Str(v)) if !v.trim().is_empty() => Some(v.trim().to_string()),
            _ => None,
        };
        let name = text("name").ok_or("give the host a name, such as NetBird Cloud")?;
        if name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err("a host's name is at most 80 characters");
        }
        let host = text("host")
            .ok_or("give the host's DNS name, such as api.netbird.io")?
            .to_ascii_lowercase();
        if !fathom_http1::host_name_ok(&host)
            || !host.contains('.')
            || host.parse::<IpAddr>().is_ok()
        {
            return Err("the host is a DNS name with at least two parts, such as api.netbird.io");
        }
        let address = match text("address") {
            None => None,
            Some(a) => Some(
                a.parse::<IpAddr>()
                    .map_err(|_| "a self-hosted NetBird's address is an IP address")?,
            ),
        };
        let trust = match text("trust") {
            None => {
                if address.is_some() {
                    Trust::Exact
                } else {
                    Trust::PublicCa
                }
            }
            Some(t) => Trust::parse(&t).ok_or("trust is exact or public_ca")?,
        };
        let routes = match m.get("routes") {
            None | Some(Json::Null) => false,
            Some(Json::Bool(b)) => *b,
            Some(_) => return Err("routes is true or false"),
        };
        let login = text("login").ok_or("choose the vault login that holds the token")?;
        if !is_ulid(&login) {
            return Err("the login is a vault login's id");
        }
        Ok(Host {
            id: String::new(),
            name,
            host,
            address,
            trust,
            confirmed: Vec::new(),
            learned: None,
            routes,
            login,
            added_by: String::new(),
            added_at_ms: 0,
            version: 0,
            seq: 0,
        })
    }

    pub fn to_json(&self) -> Json {
        Json::Obj(BTreeMap::from([
            ("id".to_string(), s(&self.id)),
            ("name".to_string(), s(&self.name)),
            ("host".to_string(), s(&self.host)),
            (
                "address".to_string(),
                self.address.map_or(Json::Null, |a| s(&a.to_string())),
            ),
            ("trust".to_string(), s(self.trust.as_str())),
            (
                "confirmed".to_string(),
                Json::Arr(self.confirmed.iter().map(|c| s(c)).collect()),
            ),
            (
                "learned".to_string(),
                self.learned.clone().unwrap_or(Json::Null),
            ),
            ("routes".to_string(), Json::Bool(self.routes)),
            ("login".to_string(), s(&self.login)),
            ("addedBy".to_string(), s(&self.added_by)),
            ("addedAt".to_string(), Json::Int(self.added_at_ms)),
        ]))
    }

    /// The reader's job. `learning` sends no confirmed key, so the reader sends no token.
    pub fn job(&self, learning: bool, range: Option<&Range>) -> Json {
        let mut m = BTreeMap::from([
            ("version".to_string(), Json::Int(1)),
            ("host".to_string(), s(&self.host)),
            ("kind".to_string(), s(self.trust.as_str())),
            (
                "confirmed".to_string(),
                Json::Arr(if learning {
                    Vec::new()
                } else {
                    self.confirmed.iter().map(|c| s(c)).collect()
                }),
            ),
            ("routes".to_string(), Json::Bool(self.routes && !learning)),
        ]);
        if let (Some(a), Some(r)) = (self.address, range) {
            m.insert("address".to_string(), s(&a.to_string()));
            m.insert("ranges".to_string(), Json::Arr(vec![s(&r.cidr())]));
        }
        Json::Obj(m)
    }

    /// The keys a Steward may confirm now: what the last first contact showed, as
    /// `(fingerprint, issuer's name)`.
    fn shown(&self) -> Vec<(String, String)> {
        let Some(Json::Obj(l)) = &self.learned else {
            return Vec::new();
        };
        match self.trust {
            Trust::Exact => match l.get("certificate") {
                Some(Json::Str(c)) if fingerprint_ok(c) => {
                    vec![(c.clone(), "the certificate".to_string())]
                }
                _ => Vec::new(),
            },
            Trust::PublicCa => match l.get("issuers") {
                Some(Json::Arr(a)) => a
                    .iter()
                    .filter_map(|i| match i {
                        Json::Obj(i) => match (i.get("key"), i.get("name")) {
                            (Some(Json::Str(k)), Some(Json::Str(n))) if fingerprint_ok(k) => {
                                Some((k.clone(), n.clone()))
                            }
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            },
        }
    }
}

const COLUMNS: &str = "id, name, host, address, trust, confirmed, learned, routes, login, \
    added_by, (extract(epoch from added_at) * 1000)::bigint, row_version, chain_seq, row_seal";

/// What a host's seal covers: everything that decides where a token goes or what is trusted
/// when it gets there, and whether the host is listed at all.
fn state_of(h: &Host, removed: bool) -> Vec<u8> {
    Json::Obj(BTreeMap::from([
        (
            "address".to_string(),
            h.address.map_or(Json::Null, |a| s(&a.to_string())),
        ),
        (
            "confirmed".to_string(),
            Json::Arr(h.confirmed.iter().map(|k| s(k)).collect()),
        ),
        ("host".to_string(), s(&h.host)),
        (
            "learned".to_string(),
            h.learned.clone().unwrap_or(Json::Null),
        ),
        ("login".to_string(), s(&h.login)),
        ("name".to_string(), s(&h.name)),
        ("removed".to_string(), Json::Bool(removed)),
        ("routes".to_string(), Json::Bool(h.routes)),
        ("trust".to_string(), s(h.trust.as_str())),
    ]))
    .to_canonical_bytes()
}

fn seal_of(ring: &KeyRing, organisation: &str, h: &Host, removed: bool) -> [u8; 32] {
    authority::row_seal(
        &grants::row_key_for(ring, organisation),
        &RowFacts {
            table: "netbird_hosts",
            row_id: &format!("{organisation}/{}", h.id),
            chain_seq: h.seq,
            row_version: h.version,
            row_state: &state_of(h, removed),
        },
    )
}

/// The row as stored, and read only if its seal verifies: a host changed in the database (its
/// address, its keys, its login, or listed again after removal) fails closed, and nothing is
/// sent to it.
fn host_from_row(
    r: &tokio_postgres::Row,
    ring: &KeyRing,
    organisation: &str,
) -> Result<Host, VaultError> {
    let confirmed: String = r.get(5);
    let learned: Option<String> = r.get(6);
    let h = Host {
        id: r.get(0),
        name: r.get(1),
        host: r.get(2),
        address: r
            .get::<_, Option<String>>(3)
            .map(|a| {
                a.parse()
                    .map_err(|_| VaultError::Corrupt("a host's address"))
            })
            .transpose()?,
        trust: Trust::parse(&r.get::<_, String>(4)).ok_or(VaultError::Corrupt("a host's trust"))?,
        confirmed: confirmed
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
        learned: learned
            .map(|l| crate::foreign_json::parse(l.as_bytes()))
            .transpose()
            .map_err(|_| VaultError::Corrupt("what a host showed"))?,
        routes: r.get(7),
        login: r.get(8),
        added_by: r.get(9),
        added_at_ms: r.get(10),
        version: r.get(11),
        seq: r.get(12),
    };
    let stored: Vec<u8> = r.get(13);
    if stored != seal_of(ring, organisation, &h, false) {
        return Err(VaultError::Corrupt(
            "a NetBird host's seal does not verify: it was changed outside Fathom, so nothing is sent to it",
        ));
    }
    Ok(h)
}

/// The organisation's hosts, oldest first.
pub async fn hosts(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
) -> Result<Vec<Host>, VaultError> {
    let rows = tx
        .query(
            &format!(
                "SELECT {COLUMNS} FROM netbird_hosts \
                  WHERE organisation_id = $1 AND removed_at IS NULL ORDER BY added_at, id"
            ),
            &[&organisation],
        )
        .await?;
    rows.iter()
        .map(|r| host_from_row(r, ring, organisation))
        .collect()
}

async fn host(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    id: &str,
) -> Result<Option<Host>, VaultError> {
    tx.query_opt(
        &format!(
            "SELECT {COLUMNS} FROM netbird_hosts \
              WHERE organisation_id = $1 AND id = $2 AND removed_at IS NULL"
        ),
        &[&organisation, &id],
    )
    .await?
    .map(|r| host_from_row(&r, ring, organisation))
    .transpose()
}

async fn found(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    id: &str,
) -> Result<Host, VaultError> {
    host(tx, ring, organisation, id)
        .await?
        .ok_or(VaultError::NotAllowed("there is no such NetBird host"))
}

/// Refused, with [`NEEDS_A_STEWARD`], unless the signed-in person is a Steward now.
pub async fn steward(tx: &Transaction<'_>, auth: &Authority<'_>) -> Result<(), VaultError> {
    if reading::is_steward(tx, auth).await? {
        Ok(())
    } else {
        Err(VaultError::NotAllowed(NEEDS_A_STEWARD))
    }
}

/// What a host's chain entry records: where a token would go and what is trusted there, so a
/// change to any of it is on the history.
fn detail(h: &Host) -> Vec<(&'static str, Json)> {
    vec![
        ("host", s(&h.host)),
        (
            "address",
            s(&h.address.map(|a| a.to_string()).unwrap_or_default()),
        ),
        ("trust", s(h.trust.as_str())),
        ("login", s(&h.login)),
        ("keys", s(&h.confirmed.join(","))),
    ]
}

/// Files one change on the organisation's history. Answers the entry's sequence, which the host's
/// seal then carries.
async fn file(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    host: &str,
    action: &str,
    more: &[(&'static str, Json)],
) -> Result<i64, VaultError> {
    let actor = auth.ctx.actor().to_string();
    let mut fields: Vec<(&str, Json)> = vec![
        ("action", s(action)),
        ("actor", s(&actor)),
        ("source", s(host)),
        ("system", s("netbird")),
    ];
    for (k, v) in more {
        fields.push((k, v.clone()));
    }
    let appended = chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::DeviceReadSourceSet,
        &entry_metadata(EntryType::DeviceReadSourceSet, &fields),
    )
    .await?;
    Ok(appended.seq)
}

/// Writes a host's changeable columns with a fresh seal. `removed_by` marks it removed.
async fn resave(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    h: &Host,
    removed_by: Option<&str>,
) -> Result<(), VaultError> {
    let learned = h
        .learned
        .as_ref()
        .map(|l| String::from_utf8(l.to_canonical_bytes()))
        .transpose()
        .map_err(|_| VaultError::Corrupt("what a host showed"))?;
    let seal = seal_of(ring, organisation, h, removed_by.is_some());
    tx.execute(
        "UPDATE netbird_hosts SET confirmed = $3, learned = $4, routes = $5, chain_seq = $6, \
                row_version = $7, row_seal = $8, removed_by = $9, \
                removed_at = CASE WHEN $9::text IS NULL THEN NULL ELSE now() END \
          WHERE organisation_id = $1 AND id = $2 AND removed_at IS NULL",
        &[
            &organisation,
            &h.id,
            &h.confirmed.join("\n"),
            &learned,
            &h.routes,
            &h.seq,
            &h.version,
            &seal.to_vec(),
            &removed_by,
        ],
    )
    .await?;
    Ok(())
}

/// Whether named public hosts may be added in this organisation. Off until a Steward turns it on.
pub async fn public_hosts_on(tx: &Transaction<'_>, organisation: &str) -> Result<bool, VaultError> {
    Ok(tx
        .query_opt(
            "SELECT public_hosts FROM netbird_settings WHERE organisation_id = $1",
            &[&organisation],
        )
        .await?
        .is_some_and(|r| r.get(0)))
}

/// A Steward allows named public hosts, or stops them. Hosts already listed stay listed but are
/// not read while it is off.
pub async fn set_public_hosts(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    on: bool,
) -> Result<(), VaultError> {
    steward(tx, auth).await?;
    tx.execute(
        "INSERT INTO netbird_settings (organisation_id, public_hosts, set_by) VALUES ($1, $2, $3) \
         ON CONFLICT (organisation_id) DO UPDATE SET public_hosts = $2, set_by = $3, set_at = now()",
        &[
            &auth.ctx.tenant().to_string(),
            &on,
            &auth.ctx.actor().to_string(),
        ],
    )
    .await?;
    file(
        tx,
        auth,
        "",
        if on {
            "public_hosts_on"
        } else {
            "public_hosts_off"
        },
        &[],
    )
    .await?;
    Ok(())
}

/// A Steward lists a host. Answers it with its new id.
pub async fn add_host(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    settings: &Settings,
    mut new: Host,
) -> Result<Host, VaultError> {
    steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    match new.address {
        Some(a) => {
            settings.range_for(a).map_err(VaultError::NotAllowed)?;
        }
        None => {
            if !public_hosts_on(tx, &organisation).await? {
                return Err(VaultError::NotAllowed(
                    "named public hosts are off for this organisation; a Steward turns them on first",
                ));
            }
        }
    }
    if hosts(tx, auth.ring, &organisation).await?.len() >= MAX_HOSTS {
        return Err(VaultError::NotAllowed(
            "an organisation keeps at most 8 NetBird hosts",
        ));
    }
    new.id = crate::ids::new_ulid().to_string();
    new.added_by = auth.ctx.actor().to_string();
    new.version = 1;
    new.seq = file(tx, auth, &new.id, "added", &detail(&new)).await?;
    let seal = seal_of(auth.ring, &organisation, &new, false);
    tx.execute(
        "INSERT INTO netbird_hosts (organisation_id, id, name, host, address, trust, routes, login, added_by, \
                                    row_version, chain_seq, row_seal) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        &[
            &organisation,
            &new.id,
            &new.name,
            &new.host,
            &new.address.map(|a| a.to_string()),
            &new.trust.as_str(),
            &new.routes,
            &new.login,
            &new.added_by,
            &new.version,
            &new.seq,
            &seal.to_vec(),
        ],
    )
    .await?;
    Ok(new)
}

/// A Steward removes a host. Its row stays, marked, so the history that names it resolves.
pub async fn remove_host(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
) -> Result<(), VaultError> {
    steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    let mut h = found(tx, auth.ring, &organisation, id).await?;
    h.seq = file(tx, auth, id, "removed", &detail(&h)).await?;
    h.version += 1;
    resave(
        tx,
        auth.ring,
        &organisation,
        &h,
        Some(&auth.ctx.actor().to_string()),
    )
    .await
}

/// A Steward ticks or clears the optional routes read for a host.
pub async fn set_routes(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    on: bool,
) -> Result<(), VaultError> {
    steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    let mut h = found(tx, auth.ring, &organisation, id).await?;
    h.routes = on;
    h.seq = file(
        tx,
        auth,
        id,
        if on { "routes_on" } else { "routes_off" },
        &detail(&h),
    )
    .await?;
    h.version += 1;
    resave(tx, auth.ring, &organisation, &h, None).await
}

/// A Steward confirms keys by typing the last 16 hex characters of each. Each must be a key the
/// last first contact showed (or one already confirmed, to keep it); a value that matches none,
/// or more than one, is refused. The list replaces the old one: confirming fewer removes keys.
pub async fn confirm(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    typed: &[String],
) -> Result<Host, VaultError> {
    steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    let mut h = found(tx, auth.ring, &organisation, id).await?;
    let limit = match h.trust {
        Trust::Exact => 1,
        Trust::PublicCa => MAX_KEYS,
    };
    let mut known: Vec<String> = h.shown().into_iter().map(|(k, _)| k).collect();
    for c in &h.confirmed {
        if !known.contains(c) {
            known.push(c.clone());
        }
    }
    let mut chosen: Vec<String> = Vec::new();
    for t in typed {
        let tail = typed_tail(t).ok_or(VaultError::NotAllowed(
            "type the last 16 hex characters of the key, as shown",
        ))?;
        let mut hit = known.iter().filter(|k| hex_of(k).ends_with(&tail));
        let (Some(k), None) = (hit.next(), hit.next()) else {
            return Err(VaultError::NotAllowed(
                "that is not the end of a key Fathom was shown for this host; run Look first",
            ));
        };
        if !chosen.contains(k) {
            chosen.push(k.clone());
        }
    }
    if chosen.len() > limit {
        return Err(VaultError::NotAllowed(match h.trust {
            Trust::Exact => "a pinned certificate is one certificate",
            Trust::PublicCa => "a host holds at most four issuing keys",
        }));
    }
    h.confirmed = chosen;
    h.seq = file(tx, auth, id, "keys_confirmed", &detail(&h)).await?;
    h.version += 1;
    resave(tx, auth.ring, &organisation, &h, None).await?;
    Ok(h)
}

/// What `learned` keeps from a reader's answer: the leaf's fingerprint and the issuing keys, with
/// names passed through the same checks as any text. `None` when the answer shows neither.
pub fn learned_from(answer: &Json) -> Option<Json> {
    let Json::Obj(a) = answer else {
        return None;
    };
    let certificate = match a.get("certificate") {
        Some(Json::Str(c)) if fingerprint_ok(c) => Some(c.clone()),
        _ => None,
    };
    let mut issuers = Vec::new();
    if let Some(Json::Arr(list)) = a.get("issuers") {
        for i in list.iter().take(MAX_KEYS) {
            if let Json::Obj(i) = i {
                if let (Some(Json::Str(k)), Some(Json::Str(n))) = (i.get("key"), i.get("name")) {
                    if fingerprint_ok(k) {
                        let mut name = Json::Str(n.chars().take(64).collect());
                        pass(&mut name);
                        issuers.push(Json::Obj(BTreeMap::from([
                            ("key".to_string(), s(k)),
                            ("name".to_string(), name),
                        ])));
                    }
                }
            }
        }
    }
    if certificate.is_none() && issuers.is_empty() {
        return None;
    }
    Some(Json::Obj(BTreeMap::from([
        (
            "certificate".to_string(),
            certificate.as_deref().map_or(Json::Null, s),
        ),
        ("issuers".to_string(), Json::Arr(issuers)),
    ])))
}

/// What is kept after a new answer: a stop that shows a certificate but no issuing key keeps the
/// issuers shown before.
pub fn merged_learned(old: Option<&Json>, new: &Json) -> Json {
    let mut next = new.clone();
    if let (Json::Obj(n), Some(Json::Obj(old))) = (&mut next, old) {
        let none = matches!(n.get("issuers"), Some(Json::Arr(a)) if a.is_empty());
        if none {
            if let Some(kept) = old.get("issuers") {
                n.insert("issuers".to_string(), kept.clone());
            }
        }
    }
    next
}

/// Keeps what a first contact showed, so a Steward can confirm it. A reader's answer that shows
/// nothing leaves what was kept as it was, and a stop that shows a certificate but no issuing key
/// (a failed handshake) keeps the issuers already shown rather than wiping them.
pub async fn record_learned(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    id: &str,
    learned: &Json,
) -> Result<(), VaultError> {
    let Some(mut h) = host(tx, ring, organisation, id).await? else {
        return Ok(());
    };
    let next = merged_learned(h.learned.as_ref(), learned);
    h.learned = Some(next);
    h.version += 1;
    resave(tx, ring, organisation, &h, None).await
}

fn range_of(h: &Host, settings: &Settings) -> Result<Option<Range>, VaultError> {
    h.address
        .map(|a| {
            settings
                .range_for(a)
                .cloned()
                .map_err(VaultError::NotAllowed)
        })
        .transpose()
}

async fn ready(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    reader_present: bool,
    id: &str,
) -> Result<(Host, Option<Range>), VaultError> {
    steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    let settings = crate::device_read::load(tx, &organisation).await?;
    if !reader_present {
        return Err(VaultError::NotAllowed(
            "this server does not read devices; its operator turns it on with FATHOM_DEVICE_READ=on",
        ));
    }
    if !settings.on {
        return Err(VaultError::NotAllowed(
            "reading is off for this organisation; a Steward turns it on under Device reading",
        ));
    }
    let h = found(tx, auth.ring, &organisation, id).await?;
    if h.address.is_none() && !public_hosts_on(tx, &organisation).await? {
        return Err(VaultError::NotAllowed(
            "named public hosts are off for this organisation",
        ));
    }
    let range = range_of(&h, &settings)?;
    Ok((h, range))
}

/// Before a first contact: a Steward, reading on, the host listed (and its address in a range now).
/// Answers the reader's request: no token, no confirmed key, so nothing secret is sent.
pub async fn prepare_learn(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    reader_present: bool,
    id: &str,
) -> Result<Json, VaultError> {
    let (h, range) = ready(tx, auth, reader_present, id).await?;
    Ok(request(h.job(true, range.as_ref()), None))
}

/// Before a read: as for a first contact, plus Draw on the design, a confirmed key, and the token
/// opened from the vault (filed as `vault_read`). A host with no key confirmed is refused here, so
/// the token is not even opened.
pub async fn prepare_read(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    fk: &crate::vault_fathom::FathomKey,
    reader_present: bool,
    design: &str,
    id: &str,
) -> Result<Json, VaultError> {
    let (h, range) = ready(tx, auth, reader_present, id).await?;
    reading::require(tx, auth, design, Capability::Draw).await?;
    if h.confirmed.is_empty() {
        return Err(VaultError::NotAllowed(
            "confirm the certificate or the issuing keys first: Fathom sends no token until a Steward has",
        ));
    }
    // Being a Steward with Draw is not enough to send a login somewhere: the person must hold the
    // login themselves, as anyone who hands Fathom a login must.
    crate::vault_fathom::require_holds(tx, auth, &h.login).await?;
    let token = crate::vault_fathom::use_token_for_source(
        tx,
        auth,
        fk,
        &h.login,
        design,
        &format!("netbird-{}", h.id),
    )
    .await?;
    let r = request(h.job(false, range.as_ref()), Some(&token));
    drop(token);
    Ok(r)
}

/// The reader's request: the job, and the token in its own envelope when there is one.
pub fn request(job: Json, token: Option<&crate::vault_fathom::UsedLogin>) -> Json {
    let mut m = BTreeMap::from([
        ("op".to_string(), s("netbird_read")),
        (
            "protocol".to_string(),
            Json::Int(crate::device_read::PROTOCOL),
        ),
        ("job".to_string(), job),
    ]);
    if let Some(t) = token {
        m.insert(
            "login".to_string(),
            Json::Obj(BTreeMap::from([("token".to_string(), s(&t.password))])),
        );
    }
    Json::Obj(m)
}

/// The server's pass over a reading before it is returned (ADR-0103 §3.5; ADR-0113): every text
/// the credential gate reads as a secret, every text with a hidden or bidi character, and every
/// text carrying a UUID's shape (a setup key's) is replaced, and the number replaced is answered.
pub fn pass(v: &mut Json) -> usize {
    fn uuid(v: &mut Json) -> usize {
        match v {
            Json::Str(t) if fathom_ingest::redact::contains_uuid_shape(t) => {
                *t = reading::WITHHELD.to_string();
                1
            }
            Json::Arr(a) => a.iter_mut().map(uuid).sum(),
            Json::Obj(m) => m.values_mut().map(uuid).sum(),
            _ => 0,
        }
    }
    reading::gate(v) + reading::refuse_hidden(v) + uuid(v)
}

/// What the browser is told about a failed contact. The reader's wording is kept for the stops a
/// Steward needs to act on, but the variable parts are checked on their own and the sentence is
/// built here: a key's fingerprint must be a fingerprint, a name goes through the same pass as
/// any text. A whole sentence is no longer held back because a fingerprint in it looks like a
/// secret. Any other failure's words go through the pass as before.
pub fn failure_words(answer: &Json) -> Json {
    let Json::Obj(a) = answer else {
        return Json::Null;
    };
    let Some(Json::Obj(f)) = a.get("failure") else {
        return Json::Null;
    };
    let code = match f.get("code") {
        Some(Json::Str(c))
            if c.len() <= 40 && c.chars().all(|c| c.is_ascii_lowercase() || c == '_') =>
        {
            c.clone()
        }
        _ => "failed".to_string(),
    };
    let certificate = match f.get("certificate") {
        Some(Json::Str(c)) if fingerprint_ok(c) => Some(c.clone()),
        _ => None,
    };
    let message = match code.as_str() {
        "issuer_not_confirmed" => {
            let shown = learned_from(answer);
            let list = match &shown {
                Some(Json::Obj(l)) => match l.get("issuers") {
                    Some(Json::Arr(is)) => is
                        .iter()
                        .filter_map(|i| match i {
                            Json::Obj(i) => match (i.get("name"), i.get("key")) {
                                (Some(Json::Str(n)), Some(Json::Str(k))) => {
                                    Some(format!("{n} ({k})"))
                                }
                                _ => None,
                            },
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                    _ => String::new(),
                },
                _ => String::new(),
            };
            let who = if list.is_empty() {
                "a key that is not shown here; run Look again".to_string()
            } else {
                list
            };
            format!("the certificate was signed by a key nobody confirmed: {who}; a Steward must add it to the host's keys")
        }
        "certificate_changed" => match &certificate {
            Some(c) => format!("the host's certificate is now {c}; someone must confirm it again"),
            None => "the host's certificate changed; someone must confirm it again".to_string(),
        },
        "login_refused" => {
            "NetBird refused the token; check it in the vault, and that it has not expired"
                .to_string()
        }
        "not_allowed" => {
            let what = match f.get("message") {
                Some(Json::Str(m)) => m
                    .strip_prefix("the token may not read ")
                    .and_then(|r| r.split(';').next())
                    .filter(|w| {
                        !w.is_empty()
                            && w.len() <= 40
                            && w.chars()
                                .all(|c| c.is_ascii_alphanumeric() || " /_-".contains(c))
                    })
                    .map(str::to_string),
                _ => None,
            };
            format!(
                "the token may not read {}; use the token of a service user with the Auditor role",
                what.as_deref().unwrap_or("part of NetBird")
            )
        }
        _ => {
            let mut m = f.get("message").cloned().unwrap_or(Json::Null);
            pass(&mut m);
            match m {
                Json::Str(m) => m,
                _ => String::new(),
            }
        }
    };
    let mut m = message;
    if m.chars().any(crate::field_defs::is_unsafe_char) {
        m = reading::HIDDEN.to_string();
    }
    let mut out = BTreeMap::from([
        ("code".to_string(), s(&code)),
        ("message".to_string(), s(&m)),
    ]);
    if let Some(c) = certificate {
        out.insert("certificate".to_string(), s(&c));
    }
    Json::Obj(out)
}

/// What the browser is answered after a read: the reader's outcome and reading, with the server's
/// own pass counted in `withheld`.
pub fn read_answer(answer: &Json) -> Json {
    let Json::Obj(a) = answer else {
        return Json::Null;
    };
    let mut out = BTreeMap::new();
    for k in [
        "outcome",
        "host",
        "certificate",
        "digest",
        "incomplete",
        "failed",
        "drops",
        "notModelled",
        "durationMs",
        "failure",
    ] {
        if let Some(v) = a.get(k) {
            out.insert(k.to_string(), v.clone());
        }
    }
    let mut withheld = 0;
    if let Some(r) = a.get("reading") {
        let mut r = r.clone();
        withheld += pass(&mut r);
        out.insert("reading".to_string(), r);
    }
    // A failure is worded by `failure_words`; the others still go through the same pass.
    out.insert("failure".to_string(), failure_words(answer));
    for k in ["failed", "notModelled"] {
        if let Some(v) = out.get_mut(k) {
            withheld += pass(v);
        }
    }
    out.insert("withheld".to_string(), Json::Int(withheld as i64));
    Json::Obj(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP: &str = "DF:86:89:2F:CA:1C:12:CD:50:BC:6A:0E:DA:B4:A2:95:2D:FC:39:01:51:9E:D0:6A:0B:38:C9:C0:3D:C7:ED:EE";

    fn obj(v: Vec<(&str, Json)>) -> Json {
        Json::Obj(v.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    #[test]
    fn a_fingerprint_is_the_readers_colon_hex() {
        assert!(fingerprint_ok(FP));
        assert!(!fingerprint_ok(&FP.to_lowercase()));
        assert!(!fingerprint_ok(&FP[..94]));
        assert!(!fingerprint_ok(&FP.replace(':', "")));
    }

    #[test]
    fn what_a_steward_types_is_the_last_sixteen_hex_and_nothing_else() {
        assert_eq!(
            typed_tail("c3 3d c7 ed ee 00 11 22"),
            Some("c33dc7ed ee001122".replace(' ', ""))
        );
        assert_eq!(
            typed_tail("0B:38:C9:C0:3D:C7:ED:EE"),
            Some("0b38c9c03dc7edee".to_string())
        );
        assert_eq!(typed_tail("0b38c9c03dc7ede"), None);
        assert_eq!(typed_tail("0b38c9c03dc7edeee"), None);
        assert_eq!(typed_tail("zz38c9c03dc7edee"), None);
    }

    #[test]
    fn a_host_is_a_dns_name_and_a_vault_login() {
        let login = crate::ids::new_ulid().to_string();
        let good = obj(vec![
            ("name", s("NetBird Cloud")),
            ("host", s("API.NetBird.io")),
            ("login", s(&login)),
        ]);
        let h = Host::from_json(&good).unwrap();
        assert_eq!(h.host, "api.netbird.io");
        assert_eq!(h.trust, Trust::PublicCa);
        assert!(h.address.is_none());
        for bad in [
            obj(vec![
                ("name", s("x")),
                ("host", s("10.0.0.1")),
                ("login", s(&login)),
            ]),
            obj(vec![
                ("name", s("x")),
                ("host", s("localhost")),
                ("login", s(&login)),
            ]),
            obj(vec![
                ("name", s("x")),
                ("host", s("a.b")),
                ("login", s("nope")),
            ]),
            obj(vec![
                ("name", s("x")),
                ("host", s("a.b")),
                ("login", s(&login)),
                ("extra", Json::Null),
            ]),
            obj(vec![
                ("name", s("x")),
                ("host", s("a.b")),
                ("trust", s("any")),
                ("login", s(&login)),
            ]),
        ] {
            assert!(Host::from_json(&bad).is_err(), "{bad:?}");
        }
        let own = obj(vec![
            ("name", s("Office")),
            ("host", s("netbird.example.net")),
            ("address", s("10.9.0.5")),
            ("login", s(&login)),
        ]);
        assert_eq!(Host::from_json(&own).unwrap().trust, Trust::Exact);
    }

    #[test]
    fn a_first_contact_job_names_no_key_and_no_routes() {
        let login = crate::ids::new_ulid().to_string();
        let mut h = Host::from_json(&obj(vec![
            ("name", s("c")),
            ("host", s("api.netbird.io")),
            ("routes", Json::Bool(true)),
            ("login", s(&login)),
        ]))
        .unwrap();
        h.confirmed = vec![FP.to_string()];
        let Json::Obj(learn) = h.job(true, None) else {
            panic!()
        };
        assert_eq!(learn.get("confirmed"), Some(&Json::Arr(Vec::new())));
        assert_eq!(learn.get("routes"), Some(&Json::Bool(false)));
        let Json::Obj(read) = h.job(false, None) else {
            panic!()
        };
        assert_eq!(read.get("confirmed"), Some(&Json::Arr(vec![s(FP)])));
        assert_eq!(read.get("routes"), Some(&Json::Bool(true)));
        assert!(!read.contains_key("address") && !read.contains_key("ranges"));
    }

    #[test]
    fn only_a_key_the_reader_showed_can_be_matched() {
        let login = crate::ids::new_ulid().to_string();
        let mut h = Host::from_json(&obj(vec![
            ("name", s("c")),
            ("host", s("api.netbird.io")),
            ("login", s(&login)),
        ]))
        .unwrap();
        assert!(h.shown().is_empty());
        h.learned = learned_from(&obj(vec![
            ("certificate", s(FP)),
            (
                "issuers",
                Json::Arr(vec![obj(vec![
                    ("key", s(FP)),
                    ("name", s("Test Issuer A")),
                ])]),
            ),
        ]));
        assert_eq!(
            h.shown(),
            vec![(FP.to_string(), "Test Issuer A".to_string())]
        );
        // A name that is a credential is withheld, not stored.
        let l = learned_from(&obj(vec![(
            "issuers",
            Json::Arr(vec![obj(vec![
                ("key", s(FP)),
                ("name", s("B7F3A1C2-9D4E-4A68-8C1B-2E5F70A93D14")),
            ])]),
        )]));
        assert!(l.is_some());
        assert!(!format!("{l:?}").contains("B7F3A1C2"));
    }

    #[test]
    fn a_reading_the_reader_let_through_is_checked_again_here() {
        let setup = "B7F3A1C2-9D4E-4A68-8C1B-2E5F70A93D14";
        let answer = obj(vec![
            ("outcome", s("read")),
            ("host", s("api.netbird.io")),
            (
                "reading",
                obj(vec![(
                    "peers",
                    Json::Arr(vec![
                        obj(vec![("name", s(setup))]),
                        obj(vec![("name", s("core\u{202e}sw"))]),
                        obj(vec![("name", s("core-sw-01"))]),
                    ]),
                )]),
            ),
        ]);
        let out = read_answer(&answer);
        let text = format!("{out:?}");
        assert!(!text.contains("B7F3A1C2"), "{text}");
        assert!(!text.contains('\u{202e}'), "{text}");
        assert!(text.contains("core-sw-01"));
        let Json::Obj(o) = out else { panic!() };
        assert_eq!(o.get("withheld"), Some(&Json::Int(2)));
    }

    #[test]
    fn a_stop_keeps_its_useful_words_and_only_the_variable_parts_are_checked() {
        let answer = obj(vec![
            ("outcome", Json::Str("failed".into())),
            (
                "issuers",
                Json::Arr(vec![obj(vec![
                    ("key", Json::Str(FP.into())),
                    ("name", Json::Str("Let's Encrypt R10".into())),
                ])]),
            ),
            (
                "failure",
                obj(vec![
                    ("code", Json::Str("issuer_not_confirmed".into())),
                    ("certificate", Json::Str(FP.into())),
                    ("message", Json::Str("whatever the reader said".into())),
                ]),
            ),
        ]);
        let Json::Obj(f) = failure_words(&answer) else {
            panic!()
        };
        let Some(Json::Str(m)) = f.get("message") else {
            panic!()
        };
        assert!(
            m.contains("signed by a key nobody confirmed")
                && m.contains(FP)
                && m.contains("Let's Encrypt R10"),
            "{m}"
        );
        // A name that reads as a secret is withheld on its own; the sentence stays.
        let mut bad = answer.clone();
        if let Json::Obj(b) = &mut bad {
            b.insert(
                "issuers".into(),
                Json::Arr(vec![obj(vec![
                    ("key", Json::Str(FP.into())),
                    ("name", Json::Str("password=Hunter2Hunter2!".into())),
                ])]),
            );
        }
        let Json::Obj(f) = failure_words(&bad) else {
            panic!()
        };
        let Some(Json::Str(m)) = f.get("message") else {
            panic!()
        };
        assert!(
            m.contains("signed by a key nobody confirmed") && !m.contains("Hunter2"),
            "{m}"
        );
        let denied = obj(vec![(
            "failure",
            obj(vec![
                ("code", Json::Str("not_allowed".into())),
                ("message", Json::Str("the token may not read groups; use the token of a service user with the Auditor role".into())),
            ]),
        )]);
        let Json::Obj(f) = failure_words(&denied) else {
            panic!()
        };
        let Some(Json::Str(m)) = f.get("message") else {
            panic!()
        };
        assert_eq!(
            m,
            "the token may not read groups; use the token of a service user with the Auditor role"
        );
    }

    #[test]
    fn a_failed_read_keeps_the_issuers_it_showed_before() {
        let old = obj(vec![
            ("certificate", Json::Str(FP.into())),
            (
                "issuers",
                Json::Arr(vec![obj(vec![
                    ("key", Json::Str(FP.into())),
                    ("name", Json::Str("A".into())),
                ])]),
            ),
        ]);
        let new = obj(vec![
            ("certificate", Json::Str(FP.into())),
            ("issuers", Json::Arr(vec![])),
        ]);
        assert_eq!(merged_learned(Some(&old), &new), old);
        let fresh = obj(vec![
            ("certificate", Json::Str(FP.into())),
            (
                "issuers",
                Json::Arr(vec![obj(vec![
                    ("key", Json::Str(FP.into())),
                    ("name", Json::Str("B".into())),
                ])]),
            ),
        ]);
        assert_eq!(merged_learned(Some(&old), &fresh), fresh);
    }
}
