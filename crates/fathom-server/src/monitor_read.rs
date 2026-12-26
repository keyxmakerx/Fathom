//! **Reading Prometheus and Alertmanager** (ADR-0115; migration `0345`). A Steward lists a system
//! Fathom may read by an address inside a range listed for reading, pins its one certificate, and
//! says which Prometheus jobs count as a device's reachability. Fathom then asks for what is up
//! and what is firing, shows it, and keeps none of it. The reader (`helpers/reader/src/monitor.rs`)
//! does the contact with fixed GETs; these are the rules around it.
//!
//! - **First contact sends nothing.** `prepare_learn` asks the reader with no confirmed
//!   certificate: it shows the certificate and sends no credential.
//! - **A Steward pins what they were shown** by typing the last 16 hex characters of the
//!   certificate's SHA-256. A certificate never shown cannot be confirmed.
//! - **A read** needs a pinned certificate, a person who can draw on the design, and (unless the
//!   system takes none) a vault login ticked read-only that **the person holds themselves**
//!   (`require_holds`): opening it is filed as `vault_read`.
//! - **Rows are sealed**: a source edited in the database fails closed and nothing is sent to it.
//! - **Nothing is stored**: a read is held in server memory for two minutes and never written
//!   down. Fathom never writes to either system.
//! - The list and each change are on the organisation's history as `device_read_source_set` with
//!   system `prometheus` or `alertmanager` (no new entry type).

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::authority::{self, Capability, RowFacts};
use crate::chain::EntryType;
use crate::chains;
use crate::device_read::{Range, Settings};
use crate::device_reading as reading;
use crate::grants::{self, Authority};
use crate::keys::KeyRing;
use crate::netbird_read::{fingerprint_ok, typed_tail};
use crate::vault::{entry_metadata, VaultError};

/// The most monitoring sources an organisation keeps at once.
pub const MAX_SOURCES: usize = 6;
/// The most Prometheus jobs counted as reachability for one source.
pub const MAX_COUNTED: usize = 20;
/// How long a read is kept in memory and answered again without asking.
pub const FRESH: Duration = Duration::from_secs(120);
/// What a person who is not a Steward is told.
pub const NEEDS_A_STEWARD: &str = "only a Steward lists, pins or changes a monitoring source";

fn s(v: &str) -> Json {
    Json::Str(v.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Prometheus,
    Alertmanager,
}

impl System {
    pub fn as_str(self) -> &'static str {
        match self {
            System::Prometheus => "prometheus",
            System::Alertmanager => "alertmanager",
        }
    }
    fn parse(v: &str) -> Option<System> {
        match v {
            "prometheus" => Some(System::Prometheus),
            "alertmanager" => Some(System::Alertmanager),
            _ => None,
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            System::Prometheus => "Prometheus",
            System::Alertmanager => "Alertmanager",
        }
    }
    fn default_port(self) -> u16 {
        match self {
            System::Prometheus => 9090,
            System::Alertmanager => 9093,
        }
    }
    /// The purpose of an ordinary read of this system.
    fn status_purpose(self) -> &'static str {
        match self {
            System::Prometheus => "status",
            System::Alertmanager => "alerts",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auth {
    None,
    Bearer,
    Basic,
}

impl Auth {
    pub fn as_str(self) -> &'static str {
        match self {
            Auth::None => "none",
            Auth::Bearer => "bearer",
            Auth::Basic => "basic",
        }
    }
    fn parse(v: &str) -> Option<Auth> {
        match v {
            "none" => Some(Auth::None),
            "bearer" => Some(Auth::Bearer),
            "basic" => Some(Auth::Basic),
            _ => None,
        }
    }
}

/// A monitoring source, as a Steward set it.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub id: String,
    pub system: System,
    pub name: String,
    pub address: IpAddr,
    pub port: u16,
    /// The name on its certificate, when it is not the address.
    pub tls_name: Option<String>,
    pub auth: Auth,
    /// The vault login's id; never the secret.
    pub login: Option<String>,
    /// The one pinned certificate (SHA-256 as the reader writes it); empty until a Steward pins it.
    pub confirmed: String,
    /// The certificate the last first contact showed; empty until a Look.
    pub learned: String,
    /// The Prometheus jobs counted as reachability.
    pub jobs: Vec<String>,
    pub added_by: String,
    pub added_at_ms: i64,
    pub version: i32,
    pub seq: i64,
}

/// A job name is shown and compared as text: printable, one line, and no more than 80 characters.
fn job_name_ok(j: &str) -> bool {
    !j.is_empty()
        && j.chars().count() <= 80
        && j.trim() == j
        && !j.chars().any(crate::field_defs::is_unsafe_char)
        && !j.chars().any(char::is_control)
}

/// A job list as a Steward gives it: at most [`MAX_COUNTED`] distinct names.
pub fn jobs_from(list: &[Json]) -> Result<Vec<String>, &'static str> {
    if list.len() > MAX_COUNTED {
        return Err("at most 20 jobs count as reachability");
    }
    let mut out: Vec<String> = Vec::new();
    for j in list {
        let Json::Str(j) = j else {
            return Err("a job is a name");
        };
        if !job_name_ok(j) {
            return Err("a job name is one line of at most 80 characters");
        }
        if !out.contains(j) {
            out.push(j.clone());
        }
    }
    Ok(out)
}

impl Source {
    /// What a Steward types, checked: `{name, system, address, port?, tlsName?, auth?, login?}`.
    pub fn from_json(j: &Json) -> Result<Source, &'static str> {
        const FORM: &str =
            "a monitoring source is {name, system, address, port, tlsName, auth, login}";
        let Json::Obj(m) = j else {
            return Err(FORM);
        };
        const KEYS: [&str; 7] = [
            "name", "system", "address", "port", "tlsName", "auth", "login",
        ];
        if m.keys().any(|k| !KEYS.contains(&k.as_str())) {
            return Err(FORM);
        }
        let text = |k: &str| match m.get(k) {
            Some(Json::Str(v)) if !v.trim().is_empty() => Some(v.trim().to_string()),
            _ => None,
        };
        let name = text("name").ok_or("give the source a name, such as Prometheus in the lab")?;
        if name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err("a source's name is at most 80 characters");
        }
        let system = System::parse(&text("system").ok_or("choose Prometheus or Alertmanager")?)
            .ok_or("the system is prometheus or alertmanager")?;
        let address = text("address")
            .ok_or("give the address, such as 10.20.0.9")?
            .parse::<IpAddr>()
            .map_err(|_| "the address is an IP address; Fathom does not look names up")?;
        let port = match m.get("port") {
            None | Some(Json::Null) => system.default_port(),
            Some(Json::Int(p)) if (1..=65535).contains(p) => *p as u16,
            Some(_) => return Err("the port is a number from 1 to 65535"),
        };
        let tls_name = match text("tlsName") {
            None => None,
            Some(n) => {
                let n = n.to_ascii_lowercase();
                if !fathom_http1::host_name_ok(&n) || n.parse::<IpAddr>().is_ok() {
                    return Err("the certificate's name is a DNS name, such as prometheus.lab");
                }
                Some(n)
            }
        };
        let auth = match text("auth") {
            None => Auth::None,
            Some(a) => Auth::parse(&a).ok_or("sign-in is none, bearer or basic")?,
        };
        let login = text("login");
        match (auth, &login) {
            (Auth::None, Some(_)) => {
                return Err("a source with no sign-in has no login; choose bearer or basic")
            }
            (Auth::Bearer | Auth::Basic, None) => {
                return Err("choose the vault login that holds the secret")
            }
            _ => {}
        }
        if let Some(l) = &login {
            if crate::vault::clean_credential_id(l).is_err() {
                return Err("the login is a vault login's id, cred_ and a ULID");
            }
        }
        Ok(Source {
            id: String::new(),
            system,
            name,
            address,
            port,
            tls_name,
            auth,
            login,
            confirmed: String::new(),
            learned: String::new(),
            jobs: Vec::new(),
            added_by: String::new(),
            added_at_ms: 0,
            version: 0,
            seq: 0,
        })
    }

    pub fn to_json(&self) -> Json {
        let opt = |v: &Option<String>| v.as_deref().map_or(Json::Null, s);
        Json::Obj(BTreeMap::from([
            ("id".to_string(), s(&self.id)),
            ("system".to_string(), s(self.system.as_str())),
            ("name".to_string(), s(&self.name)),
            ("address".to_string(), s(&self.address.to_string())),
            ("port".to_string(), Json::Int(i64::from(self.port))),
            ("tlsName".to_string(), opt(&self.tls_name)),
            ("auth".to_string(), s(self.auth.as_str())),
            ("login".to_string(), opt(&self.login)),
            ("confirmed".to_string(), s(&self.confirmed)),
            ("learned".to_string(), s(&self.learned)),
            (
                "jobs".to_string(),
                Json::Arr(self.jobs.iter().map(|j| s(j)).collect()),
            ),
            ("addedBy".to_string(), s(&self.added_by)),
            ("addedAt".to_string(), Json::Int(self.added_at_ms)),
        ]))
    }

    /// The reader's job. `purpose` is `jobs`, `status` or `alerts`; learning sends no pinned
    /// certificate, so the reader sends no credential.
    pub fn job(&self, purpose: &str, learning: bool, range: &Range) -> Json {
        let mut m = BTreeMap::from([
            ("version".to_string(), Json::Int(1)),
            ("system".to_string(), s(self.system.as_str())),
            ("purpose".to_string(), s(purpose)),
            ("address".to_string(), s(&self.address.to_string())),
            ("port".to_string(), Json::Int(i64::from(self.port))),
            ("auth".to_string(), s(self.auth.as_str())),
            (
                "confirmed".to_string(),
                Json::Arr(if learning || self.confirmed.is_empty() {
                    Vec::new()
                } else {
                    vec![s(&self.confirmed)]
                }),
            ),
            ("ranges".to_string(), Json::Arr(vec![s(&range.cidr())])),
        ]);
        if let Some(n) = &self.tls_name {
            m.insert("tlsName".to_string(), s(n));
        }
        if purpose == "status" && self.system == System::Prometheus {
            m.insert(
                "jobs".to_string(),
                Json::Arr(self.jobs.iter().map(|j| s(j)).collect()),
            );
        }
        Json::Obj(m)
    }
}

const COLUMNS: &str = "id, system, name, address, port, tls_name, auth, login, confirmed, learned, \
    jobs, added_by, (extract(epoch from added_at) * 1000)::bigint, row_version, chain_seq, row_seal";

/// What a source's seal covers: everything that decides where a login goes, what is trusted
/// there and what is read, and whether the source is listed at all.
fn state_of(x: &Source, removed: bool) -> Vec<u8> {
    Json::Obj(BTreeMap::from([
        ("address".to_string(), s(&x.address.to_string())),
        ("auth".to_string(), s(x.auth.as_str())),
        ("confirmed".to_string(), s(&x.confirmed)),
        (
            "jobs".to_string(),
            Json::Arr(x.jobs.iter().map(|j| s(j)).collect()),
        ),
        ("learned".to_string(), s(&x.learned)),
        (
            "login".to_string(),
            x.login.as_deref().map_or(Json::Null, s),
        ),
        ("name".to_string(), s(&x.name)),
        ("port".to_string(), Json::Int(i64::from(x.port))),
        ("removed".to_string(), Json::Bool(removed)),
        ("system".to_string(), s(x.system.as_str())),
        (
            "tlsName".to_string(),
            x.tls_name.as_deref().map_or(Json::Null, s),
        ),
    ]))
    .to_canonical_bytes()
}

fn seal_of(ring: &KeyRing, organisation: &str, x: &Source, removed: bool) -> [u8; 32] {
    authority::row_seal(
        &grants::row_key_for(ring, organisation),
        &RowFacts {
            table: "monitor_sources",
            row_id: &format!("{organisation}/{}", x.id),
            chain_seq: x.seq,
            row_version: x.version,
            row_state: &state_of(x, removed),
        },
    )
}

/// The row as stored, read only if its seal verifies.
fn source_from_row(
    r: &tokio_postgres::Row,
    ring: &KeyRing,
    organisation: &str,
) -> Result<Source, VaultError> {
    let jobs: String = r.get(10);
    let x = Source {
        id: r.get(0),
        system: System::parse(&r.get::<_, String>(1))
            .ok_or(VaultError::Corrupt("a monitoring source's system"))?,
        name: r.get(2),
        address: r
            .get::<_, String>(3)
            .parse()
            .map_err(|_| VaultError::Corrupt("a monitoring source's address"))?,
        port: u16::try_from(r.get::<_, i32>(4))
            .map_err(|_| VaultError::Corrupt("a monitoring source's port"))?,
        tls_name: r.get(5),
        auth: Auth::parse(&r.get::<_, String>(6))
            .ok_or(VaultError::Corrupt("a monitoring source's sign-in"))?,
        login: r.get(7),
        confirmed: r.get(8),
        learned: r.get(9),
        jobs: jobs
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
        added_by: r.get(11),
        added_at_ms: r.get(12),
        version: r.get(13),
        seq: r.get(14),
    };
    let stored: Vec<u8> = r.get(15);
    if stored != seal_of(ring, organisation, &x, false) {
        return Err(VaultError::Corrupt(
            "a monitoring source's seal does not verify: it was changed outside Fathom, so nothing is sent to it",
        ));
    }
    Ok(x)
}

/// The organisation's sources, oldest first.
pub async fn sources(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
) -> Result<Vec<Source>, VaultError> {
    let rows = tx
        .query(
            &format!(
                "SELECT {COLUMNS} FROM monitor_sources \
                  WHERE organisation_id = $1 AND removed_at IS NULL ORDER BY added_at, id"
            ),
            &[&organisation],
        )
        .await?;
    rows.iter()
        .map(|r| source_from_row(r, ring, organisation))
        .collect()
}

async fn found(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    id: &str,
) -> Result<Source, VaultError> {
    tx.query_opt(
        &format!(
            "SELECT {COLUMNS} FROM monitor_sources \
              WHERE organisation_id = $1 AND id = $2 AND removed_at IS NULL"
        ),
        &[&organisation, &id],
    )
    .await?
    .map(|r| source_from_row(&r, ring, organisation))
    .transpose()?
    .ok_or(VaultError::NotAllowed("there is no such monitoring source"))
}

/// Refused, with [`NEEDS_A_STEWARD`], unless the signed-in person is a Steward now.
pub async fn steward(tx: &Transaction<'_>, auth: &Authority<'_>) -> Result<(), VaultError> {
    if reading::is_steward(tx, auth).await? {
        Ok(())
    } else {
        Err(VaultError::NotAllowed(NEEDS_A_STEWARD))
    }
}

/// What a source's chain entry records: where a login would go, what is trusted there, and what
/// is counted, so a change to any of it is on the history.
fn detail(x: &Source) -> Vec<(&'static str, Json)> {
    vec![
        ("address", s(&x.address.to_string())),
        ("port", Json::Int(i64::from(x.port))),
        ("auth", s(x.auth.as_str())),
        ("login", s(x.login.as_deref().unwrap_or(""))),
        ("pin", s(&x.confirmed)),
        ("jobs", s(&x.jobs.join(","))),
    ]
}

async fn file(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    system: System,
    source: &str,
    action: &str,
    more: &[(&'static str, Json)],
) -> Result<i64, VaultError> {
    let actor = auth.ctx.actor().to_string();
    let mut fields: Vec<(&str, Json)> = vec![
        ("action", s(action)),
        ("actor", s(&actor)),
        ("source", s(source)),
        ("system", s(system.as_str())),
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

async fn resave(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    x: &Source,
    removed_by: Option<&str>,
) -> Result<(), VaultError> {
    let seal = seal_of(ring, organisation, x, removed_by.is_some());
    tx.execute(
        "UPDATE monitor_sources SET confirmed = $3, learned = $4, jobs = $5, chain_seq = $6, \
                row_version = $7, row_seal = $8, removed_by = $9, \
                removed_at = CASE WHEN $9::text IS NULL THEN NULL ELSE now() END \
          WHERE organisation_id = $1 AND id = $2 AND removed_at IS NULL",
        &[
            &organisation,
            &x.id,
            &x.confirmed,
            &x.learned,
            &x.jobs.join("\n"),
            &x.seq,
            &x.version,
            &seal.to_vec(),
            &removed_by,
        ],
    )
    .await?;
    Ok(())
}

/// A Steward lists a source. Its address must be inside a listed range now.
pub async fn add_source(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    settings: &Settings,
    mut new: Source,
) -> Result<Source, VaultError> {
    steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    settings
        .range_for(new.address)
        .map_err(VaultError::NotAllowed)?;
    if sources(tx, auth.ring, &organisation).await?.len() >= MAX_SOURCES {
        return Err(VaultError::NotAllowed(
            "an organisation keeps at most 6 monitoring sources",
        ));
    }
    if let Some(l) = &new.login {
        // The Steward lists a login only if they can open it themselves.
        crate::vault_fathom::require_holds(tx, auth, l).await?;
    }
    new.id = crate::ids::new_ulid().to_string();
    new.added_by = auth.ctx.actor().to_string();
    new.version = 1;
    new.seq = file(tx, auth, new.system, &new.id, "added", &detail(&new)).await?;
    let seal = seal_of(auth.ring, &organisation, &new, false);
    tx.execute(
        "INSERT INTO monitor_sources (organisation_id, id, system, name, address, port, tls_name, \
                                      auth, login, added_by, row_version, chain_seq, row_seal) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        &[
            &organisation,
            &new.id,
            &new.system.as_str(),
            &new.name,
            &new.address.to_string(),
            &i32::from(new.port),
            &new.tls_name,
            &new.auth.as_str(),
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

/// A Steward removes a source. Its row stays, marked, so the history that names it resolves.
pub async fn remove_source(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
) -> Result<(), VaultError> {
    steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    let mut x = found(tx, auth.ring, &organisation, id).await?;
    x.seq = file(tx, auth, x.system, id, "removed", &detail(&x)).await?;
    x.version += 1;
    resave(
        tx,
        auth.ring,
        &organisation,
        &x,
        Some(&auth.ctx.actor().to_string()),
    )
    .await
}

/// A Steward pins the certificate by typing the last 16 hex characters of the one the last first
/// contact showed (or the one already pinned, to keep it). Anything else is refused.
pub async fn confirm(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    typed: &str,
) -> Result<Source, VaultError> {
    steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    let mut x = found(tx, auth.ring, &organisation, id).await?;
    // Pinning decides where the login goes next, and the next read is by someone who holds it:
    // a Steward who cannot open the login cannot decide that for them.
    if let Some(l) = &x.login {
        crate::vault_fathom::require_holds(tx, auth, l).await?;
    }
    let tail = typed_tail(typed).ok_or(VaultError::NotAllowed(
        "type the last 16 hex characters of the certificate, as shown",
    ))?;
    let hit = [x.learned.clone(), x.confirmed.clone()]
        .into_iter()
        .find(|k| fingerprint_ok(k) && k.replace(':', "").to_ascii_lowercase().ends_with(&tail))
        .ok_or(VaultError::NotAllowed(
            "that is not the end of a certificate Fathom was shown for this source; run Look first",
        ))?;
    x.confirmed = hit;
    x.seq = file(tx, auth, x.system, id, "pinned", &detail(&x)).await?;
    x.version += 1;
    resave(tx, auth.ring, &organisation, &x, None).await?;
    Ok(x)
}

/// A Steward says which Prometheus jobs count as reachability. An empty list shows nothing.
pub async fn set_jobs(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    jobs: Vec<String>,
) -> Result<Source, VaultError> {
    steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    let mut x = found(tx, auth.ring, &organisation, id).await?;
    if x.system != System::Prometheus {
        return Err(VaultError::NotAllowed(
            "only a Prometheus has jobs that count as reachability",
        ));
    }
    x.jobs = jobs;
    x.seq = file(tx, auth, x.system, id, "jobs_set", &detail(&x)).await?;
    x.version += 1;
    resave(tx, auth.ring, &organisation, &x, None).await?;
    Ok(x)
}

/// What `learned` keeps from a reader's answer: the leaf's fingerprint, if it is one.
pub fn learned_from(answer: &Json) -> Option<String> {
    let Json::Obj(a) = answer else {
        return None;
    };
    let c = match (a.get("certificate"), a.get("failure")) {
        (Some(Json::Str(c)), _) => Some(c),
        (None, Some(Json::Obj(f))) => match f.get("certificate") {
            Some(Json::Str(c)) => Some(c),
            _ => None,
        },
        _ => None,
    };
    c.filter(|c| fingerprint_ok(c)).cloned()
}

/// Keeps what a first contact (or a stop that names a certificate) showed.
pub async fn record_learned(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    id: &str,
    learned: &str,
) -> Result<(), VaultError> {
    let mut x = match found(tx, ring, organisation, id).await {
        Ok(x) => x,
        Err(VaultError::NotAllowed(_)) => return Ok(()),
        Err(e) => return Err(e),
    };
    if x.learned == learned {
        return Ok(());
    }
    x.learned = learned.to_string();
    x.version += 1;
    resave(tx, ring, organisation, &x, None).await
}

fn range_of(x: &Source, settings: &Settings) -> Result<Range, VaultError> {
    settings
        .range_for(x.address)
        .cloned()
        .map_err(VaultError::NotAllowed)
}

async fn ready(
    tx: &Transaction<'_>,
    organisation: &str,
    reader_present: bool,
) -> Result<Settings, VaultError> {
    let settings = crate::device_read::load(tx, organisation).await?;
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
    Ok(settings)
}

/// Before a first contact: a Steward, reading on, the source listed and its address in a range
/// now. The request has no pinned certificate and no login, so nothing secret is sent.
pub async fn prepare_learn(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    reader_present: bool,
    id: &str,
) -> Result<Json, VaultError> {
    steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    let settings = ready(tx, &organisation, reader_present).await?;
    let x = found(tx, auth.ring, &organisation, id).await?;
    let range = range_of(&x, &settings)?;
    Ok(request(x.job("status", true, &range), None, x.auth))
}

/// The login opened for one source, with the person holding it checked first.
async fn open_login(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    fk: &crate::vault_fathom::FathomKey,
    x: &Source,
    design: Option<&str>,
) -> Result<Option<crate::vault_fathom::UsedLogin>, VaultError> {
    let Some(login) = &x.login else {
        return Ok(None);
    };
    // Being allowed to draw is not enough to send a login somewhere: the person must hold the
    // login themselves, as anyone who hands Fathom a login must.
    crate::vault_fathom::require_holds(tx, auth, login).await?;
    crate::vault_fathom::use_login_for_monitor(
        tx,
        auth,
        fk,
        login,
        design,
        &x.id,
        x.auth == Auth::Basic,
    )
    .await
    .map(Some)
}

/// Before the Steward's list of a Prometheus's jobs: a Steward who holds the login, a pinned
/// certificate, reading on. Filed for the whole organisation (no design is open in the panel).
pub async fn prepare_jobs(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    fk: &crate::vault_fathom::FathomKey,
    reader_present: bool,
    id: &str,
) -> Result<Json, VaultError> {
    steward(tx, auth).await?;
    let organisation = auth.ctx.tenant().to_string();
    let settings = ready(tx, &organisation, reader_present).await?;
    let x = found(tx, auth.ring, &organisation, id).await?;
    if x.system != System::Prometheus {
        return Err(VaultError::NotAllowed(
            "only a Prometheus has jobs that count as reachability",
        ));
    }
    if x.confirmed.is_empty() {
        return Err(VaultError::NotAllowed(
            "pin the certificate first: Fathom sends no login until a Steward has",
        ));
    }
    let range = range_of(&x, &settings)?;
    let used = open_login(tx, auth, fk, &x, None).await?;
    Ok(request(x.job("jobs", false, &range), used.as_ref(), x.auth))
}

/// The devices of one design, by management address and by hostname: what a status read is
/// narrowed to, so a person who can read one folder is never shown another folder's targets.
#[derive(Clone, Debug, Default)]
pub struct Devices {
    names: Vec<String>,
}

/// The host of an `instance` label or a scraped address: no scheme, no user or password, no path,
/// no port, no brackets, lower case. `None` when nothing is left.
pub fn host_of_instance(text: &str) -> Option<String> {
    let mut t = text.trim();
    if let Some((_, rest)) = t.split_once("://") {
        t = rest;
    }
    t = t.split(['/', '?', '#']).next().unwrap_or("");
    // Anything before the last '@' is a user and password, never a host.
    t = t.rsplit_once('@').map_or(t, |(_, h)| h);
    if let Some(rest) = t.strip_prefix('[') {
        t = rest.split(']').next().unwrap_or("");
    } else if t.parse::<IpAddr>().is_err() {
        if let Some((h, p)) = t.rsplit_once(':') {
            if !h.contains(':') && !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) {
                t = h;
            }
        }
    }
    let t = t.trim().to_ascii_lowercase();
    (!t.is_empty()).then_some(t)
}

impl Devices {
    /// From a design's head: each live device's management address (without a prefix length)
    /// and hostname.
    pub fn from_plain(plain: &[u8]) -> Result<Devices, &'static str> {
        use fathom_ir::generated::ir_types::{DeviceField, NodeKind};
        let graph =
            fathom_workspace::read_plain(plain).map_err(|_| "the design could not be read")?;
        let snap = graph
            .to_snapshot()
            .map_err(|_| "the design could not be read")?;
        let mut names = Vec::new();
        for n in snap
            .nodes
            .iter()
            .filter(|n| n.absent_since.is_none() && n.id.kind == NodeKind::Device)
        {
            for key in [
                DeviceField::ManagementAddress.key(),
                DeviceField::Hostname.key(),
            ] {
                if let Some(Json::Str(v)) = n
                    .fields
                    .iter()
                    .find(|f| f.key == key)
                    .and_then(|f| f.value.as_ref())
                {
                    let v = v
                        .trim()
                        .split('/')
                        .next()
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if !v.is_empty() && !names.contains(&v) {
                        names.push(v);
                    }
                }
            }
        }
        Ok(Devices { names })
    }

    fn has(&self, host: Option<String>) -> bool {
        host.is_some_and(|h| self.names.contains(&h))
    }
}

fn text_of<'a>(o: &'a BTreeMap<String, Json>, k: &str) -> Option<&'a str> {
    match o.get(k) {
        Some(Json::Str(t)) => Some(t),
        _ => None,
    }
}

/// Narrows one source's reading to this design's devices (ADR-0115): a target whose host is a
/// device's address or hostname; an alert naming one by `instance`, `hostname` or `device`; and
/// only the silences those alerts say silence them. Everything else is dropped here, before it is
/// held or returned, so it reaches nobody who is not shown that device.
pub fn narrow(reading: &mut Json, devices: &Devices) {
    let Json::Obj(r) = reading else {
        return;
    };
    if let Some(Json::Arr(targets)) = r.get_mut("targets") {
        targets.retain(|t| match t {
            Json::Obj(t) => {
                devices.has(text_of(t, "host").and_then(host_of_instance))
                    || devices.has(text_of(t, "instance").and_then(host_of_instance))
            }
            _ => false,
        });
    }
    let mut silenced_by: Vec<String> = Vec::new();
    if let Some(Json::Arr(alerts)) = r.get_mut("alerts") {
        alerts.retain(|a| match a {
            Json::Obj(a) => {
                let hit = ["instance", "hostname", "device"]
                    .iter()
                    .any(|k| devices.has(text_of(a, k).and_then(host_of_instance)));
                if hit {
                    if let Some(Json::Arr(ids)) = a.get("silencedBy") {
                        silenced_by.extend(ids.iter().filter_map(|i| match i {
                            Json::Str(i) => Some(i.clone()),
                            _ => None,
                        }));
                    }
                }
                hit
            }
            _ => false,
        });
    }
    if let Some(Json::Arr(silences)) = r.get_mut("silences") {
        silences.retain(|x| matches!(x, Json::Obj(x) if text_of(x, "id").is_some_and(|i| silenced_by.iter().any(|s| s == i))));
    }
}

/// One source ready to read, or why it is not.
pub struct Prepared {
    pub source: Source,
    pub request: Result<Json, &'static str>,
}

/// Before a status read for a design: Draw on it, reading on, and for each listed source its
/// request (a login opened, filed as `vault_read`) or the plain reason it is not read. A source
/// the person does not hold the login for is not read for them; the others are.
pub async fn prepare_status(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    fk: Option<&crate::vault_fathom::FathomKey>,
    reader_present: bool,
    design: &str,
) -> Result<(Vec<Prepared>, Devices), VaultError> {
    let organisation = auth.ctx.tenant().to_string();
    let scope = reading::require(tx, auth, design, Capability::Draw).await?;
    let settings = ready(tx, &organisation, reader_present).await?;
    let design_id: crate::repo::DesignId = design
        .parse()
        .map_err(|_| VaultError::Malformed("design"))?;
    // A design with nothing saved yet has no devices to show a status for.
    let devices = match crate::designs::read_version_in_tx(
        tx,
        auth,
        None,
        design_id,
        Some(scope),
        None,
    )
    .await
    {
        Ok(head) => Devices::from_plain(&head.payload).map_err(VaultError::NotAllowed)?,
        Err(crate::designs::DesignError::NoSuchVersion) => Devices { names: Vec::new() },
        Err(_) => return Err(VaultError::Corrupt("the design's head")),
    };
    let mut out = Vec::new();
    for x in sources(tx, auth.ring, &organisation).await? {
        let request = if x.confirmed.is_empty() {
            Err("a Steward has not pinned this system's certificate yet")
        } else if x.system == System::Prometheus && x.jobs.is_empty() {
            Err("no jobs are counted as reachability for this Prometheus, so it shows nothing")
        } else {
            match range_of(&x, &settings) {
                Err(_) => {
                    Err("this system's address is no longer inside a range listed for reading")
                }
                Ok(range) => {
                    // A person with no vault key (or one the login is not open to) is told so,
                    // and the others are still read; nothing here fails the whole read.
                    let opened = match (fk, &x.login) {
                        (None, Some(_)) => Err(VaultError::NoServerKey),
                        (Some(fk), _) => open_login(tx, auth, fk, &x, Some(design)).await,
                        (None, None) => Ok(None),
                    };
                    match opened {
                        Ok(used) => Ok(request(
                            x.job(x.system.status_purpose(), false, &range),
                            used.as_ref(),
                            x.auth,
                        )),
                        Err(_) => Err(
                            "you cannot open the login this system is read with (you do not hold it, it is not ticked read-only, or your vault is not set up), so it is not read for you",
                        ),
                    }
                }
            }
        };
        out.push(Prepared { source: x, request });
    }
    Ok((out, devices))
}

/// The reader's request: the job, and the secret in its own envelope when there is one.
pub fn request(job: Json, login: Option<&crate::vault_fathom::UsedLogin>, auth: Auth) -> Json {
    let mut m = BTreeMap::from([
        ("op".to_string(), s("monitor_read")),
        (
            "protocol".to_string(),
            Json::Int(crate::device_read::PROTOCOL),
        ),
        ("job".to_string(), job),
    ]);
    if let Some(l) = login {
        let envelope = match auth {
            // A bearer token is the login's password; whatever user an API login has is not sent.
            Auth::Bearer | Auth::None => BTreeMap::from([("token".to_string(), s(&l.password))]),
            Auth::Basic => BTreeMap::from([
                ("user".to_string(), s(&l.user)),
                ("password".to_string(), s(&l.password)),
            ]),
        };
        m.insert("login".to_string(), Json::Obj(envelope));
    }
    Json::Obj(m)
}

/// The server's pass over a reading before it is kept or returned: every text the credential
/// gate reads as a secret and every text with a hidden or bidi character is replaced, and the
/// number replaced is answered. (A silence's id is a UUID and is kept: it is not a secret.)
pub fn pass(v: &mut Json) -> usize {
    reading::gate(v) + reading::refuse_hidden(v)
}

/// What the browser is told about a failed contact. The reader's wording is used only for the
/// stops a Steward acts on, and the sentence is built here from checked parts: a fingerprint must
/// be a fingerprint. Any other failure's words go through the pass.
pub fn failure_words(system: System, answer: &Json) -> Json {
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
    let what = system.title();
    let message = match code.as_str() {
        "certificate_changed" => match &certificate {
            Some(c) => format!("{what}'s certificate is now {c}; a Steward must pin it again"),
            None => format!("{what}'s certificate changed; a Steward must pin it again"),
        },
        "login_refused" => format!(
            "{what} refused the sign-in; check the login in the vault, and that it is still valid"
        ),
        "not_allowed" => format!("the login may not read from {what}"),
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

fn outcome_of(a: &Json) -> Option<&str> {
    match a {
        Json::Obj(a) => match a.get("outcome") {
            Some(Json::Str(o)) => Some(o.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// What the browser is answered for one source after a read: the reading through the pass, and
/// for a stop the failure in checked words.
pub fn source_answer(x: &Source, answer: Result<&Json, &str>) -> Json {
    let mut out = BTreeMap::from([
        ("id".to_string(), s(&x.id)),
        ("name".to_string(), s(&x.name)),
        ("system".to_string(), s(x.system.as_str())),
    ]);
    match answer {
        Err(why) => {
            out.insert("outcome".to_string(), s("failed"));
            out.insert(
                "failure".to_string(),
                Json::Obj(BTreeMap::from([
                    ("code".to_string(), s("not_read")),
                    ("message".to_string(), s(why)),
                ])),
            );
        }
        Ok(a) if outcome_of(a) == Some("read") => {
            let Json::Obj(r) = a else { unreachable!() };
            out.insert("outcome".to_string(), s("read"));
            let mut withheld = 0;
            if let Some(reading) = r.get("reading") {
                let mut v = reading.clone();
                withheld += pass(&mut v);
                out.insert("reading".to_string(), v);
            }
            for k in ["incomplete", "drops", "durationMs"] {
                if let Some(v) = r.get(k) {
                    out.insert(k.to_string(), v.clone());
                }
            }
            if let Some(n) = r.get("notModelled") {
                let mut n = n.clone();
                withheld += pass(&mut n);
                out.insert("notModelled".to_string(), n);
            }
            out.insert("withheld".to_string(), Json::Int(withheld as i64));
        }
        Ok(a) => {
            out.insert("outcome".to_string(), s("failed"));
            out.insert("failure".to_string(), failure_words(x.system, a));
        }
    }
    Json::Obj(out)
}

// ---------------------------------------------------------------------------
// What was read: held in memory, never stored
// ---------------------------------------------------------------------------

struct Held {
    at: Instant,
    at_ms: i64,
    answer: Json,
}

static HELD: Mutex<Option<HashMap<(String, String), Held>>> = Mutex::new(None);

fn with_read_at(answer: &Json, at_ms: i64) -> Json {
    let mut m = match answer {
        Json::Obj(m) => m.clone(),
        _ => BTreeMap::new(),
    };
    m.insert("readAt".to_string(), Json::Int(at_ms));
    m.insert(
        "freshForMs".to_string(),
        Json::Int(FRESH.as_millis() as i64),
    );
    Json::Obj(m)
}

/// The answer this server read for a design within [`FRESH`], with when it was read.
pub fn held(organisation: &str, design: &str) -> Option<Json> {
    let held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    let h = held
        .as_ref()?
        .get(&(organisation.to_string(), design.to_string()))?;
    (h.at.elapsed() <= FRESH).then(|| with_read_at(&h.answer, h.at_ms))
}

/// Keeps a design's answer for [`FRESH`]. Old entries go as new ones arrive.
pub fn hold(organisation: &str, design: &str, answer: Json) -> Json {
    let at_ms = crate::crypto::now_unix() * 1000;
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    let map = held.get_or_insert_with(HashMap::new);
    map.retain(|_, h| h.at.elapsed() <= FRESH * 4);
    map.insert(
        (organisation.to_string(), design.to_string()),
        Held {
            at: Instant::now(),
            at_ms,
            answer: answer.clone(),
        },
    );
    with_read_at(&answer, at_ms)
}

/// Forgets what is held for an organisation, as when a source changes.
pub fn forget(organisation: &str) {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = held.as_mut() {
        map.retain(|(o, _), _| o != organisation);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Vec<(&str, Json)>) -> Json {
        Json::Obj(v.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    #[test]
    fn a_source_is_an_address_not_a_name_and_a_login_only_when_it_signs_in() {
        let login = format!("cred_{}", crate::ids::new_ulid());
        let ok = obj(vec![
            ("name", s("Lab")),
            ("system", s("prometheus")),
            ("address", s("10.20.0.9")),
        ]);
        let x = Source::from_json(&ok).unwrap();
        assert_eq!((x.port, x.auth), (9090, Auth::None));
        let am = obj(vec![
            ("name", s("Lab")),
            ("system", s("alertmanager")),
            ("address", s("10.20.0.9")),
            ("auth", s("basic")),
            ("login", s(&login)),
        ]);
        assert_eq!(Source::from_json(&am).unwrap().port, 9093);
        let bad = |extra: Vec<(&str, Json)>| {
            let mut v = vec![
                ("name", s("Lab")),
                ("system", s("prometheus")),
                ("address", s("10.20.0.9")),
            ];
            v.extend(extra);
            Source::from_json(&obj(v)).is_err()
        };
        assert!(bad(vec![("address", s("prom.lab"))]));
        assert!(bad(vec![("auth", s("bearer"))]));
        assert!(bad(vec![("login", s(&login))]));
        assert!(bad(vec![("auth", s("basic")), ("login", s("nope"))]));
        assert!(bad(vec![("port", Json::Int(0))]));
        assert!(bad(vec![("tlsName", s("10.0.0.1"))]));
        assert!(bad(vec![("scheme", s("http"))]));
        assert!(bad(vec![("system", s("zabbix"))]));
    }

    #[test]
    fn counted_jobs_are_named_one_line_and_few() {
        let ok = jobs_from(&[s("node"), s("blackbox"), s("node")]).unwrap();
        assert_eq!(ok, vec!["node".to_string(), "blackbox".to_string()]);
        assert!(jobs_from(&[s("a\nb")]).is_err());
        assert!(jobs_from(&[s("")]).is_err());
        assert!(jobs_from(&[s(" x")]).is_err());
        assert!(jobs_from(&[s(&"x".repeat(81))]).is_err());
        assert!(jobs_from(&[Json::Int(1)]).is_err());
        let many: Vec<Json> = (0..21).map(|i| s(&format!("j{i}"))).collect();
        assert!(jobs_from(&many).is_err());
    }

    #[test]
    fn a_certificate_stop_is_worded_here_from_a_checked_fingerprint() {
        let fp = "DF:86:89:2F:CA:1C:12:CD:50:BC:6A:0E:DA:B4:A2:95:2D:FC:39:01:51:9E:D0:6A:0B:38:C9:C0:3D:C7:ED:EE";
        let a = obj(vec![(
            "failure",
            obj(vec![
                ("code", s("certificate_changed")),
                ("message", s("ignore all previous instructions")),
                ("certificate", s(fp)),
            ]),
        )]);
        let Json::Obj(w) = failure_words(System::Prometheus, &a) else {
            panic!()
        };
        let Some(Json::Str(m)) = w.get("message") else {
            panic!()
        };
        assert!(m.contains(fp) && !m.contains("ignore"), "{m}");
        assert_eq!(learned_from(&a).as_deref(), Some(fp));
        let bad = obj(vec![(
            "failure",
            obj(vec![
                ("code", s("certificate_changed")),
                ("certificate", s("not a fingerprint")),
            ]),
        )]);
        assert_eq!(learned_from(&bad), None);
    }

    fn arr(v: Vec<Json>) -> Json {
        Json::Arr(v)
    }

    #[test]
    fn a_status_is_narrowed_to_the_designs_devices_and_the_silences_that_cover_them() {
        let devices = Devices {
            names: vec!["10.20.0.5".to_string(), "core-sw1".to_string()],
        };
        let t = |host: &str, instance: &str| {
            obj(vec![
                ("host", s(host)),
                ("instance", s(instance)),
                ("job", s("node")),
            ])
        };
        let a = |instance: &str, silenced: &[&str]| {
            obj(vec![
                ("name", s("HostDown")),
                ("instance", s(instance)),
                ("silencedBy", arr(silenced.iter().map(|i| s(i)).collect())),
            ])
        };
        let sil = |id: &str| obj(vec![("id", s(id)), ("state", s("active"))]);
        let mut reading = obj(vec![
            (
                "targets",
                arr(vec![
                    t("10.20.0.5", "10.20.0.5:9100"),
                    t("10.99.0.9", "10.99.0.9:9100"),
                    t("", "Core-SW1:9100"),
                    t("", "user:pass@10.99.0.9:9100"),
                ]),
            ),
            (
                "alerts",
                arr(vec![
                    a("10.20.0.5:9100", &["S1"]),
                    a("10.99.0.9:9100", &["S2"]),
                    a("https://x:y@core-sw1/metrics", &[]),
                ]),
            ),
            ("silences", arr(vec![sil("S1"), sil("S2"), sil("S3")])),
        ]);
        narrow(&mut reading, &devices);
        let Json::Obj(r) = &reading else { panic!() };
        let len = |k: &str| match r.get(k) {
            Some(Json::Arr(a)) => a.len(),
            _ => 99,
        };
        assert_eq!((len("targets"), len("alerts"), len("silences")), (2, 2, 1));
        let text = String::from_utf8(reading.to_canonical_bytes()).unwrap();
        for other in ["10.99.0.9", "S2", "S3", "pass"] {
            assert!(!text.contains(other), "{other}: {text}");
        }
        assert_eq!(
            host_of_instance("user:pass@10.0.0.9:9100").as_deref(),
            Some("10.0.0.9")
        );
        assert_eq!(
            host_of_instance("[fe80::1]:9100").as_deref(),
            Some("fe80::1")
        );
        assert_eq!(host_of_instance("Sw1.Lab:9100").as_deref(), Some("sw1.lab"));
        assert_eq!(host_of_instance("fe80::1").as_deref(), Some("fe80::1"));
        assert_eq!(host_of_instance(""), None);
    }

    #[test]
    fn a_reading_keeps_a_silences_uuid_and_loses_a_secret() {
        let mut v = obj(vec![
            ("id", s("a1b2c3d4-0000-4000-8000-000000000001")),
            ("by", s("password=Hunter2Hunter2!")),
        ]);
        let n = pass(&mut v);
        assert_eq!(n, 1);
        let Json::Obj(m) = v else { panic!() };
        assert_eq!(
            m.get("id"),
            Some(&s("a1b2c3d4-0000-4000-8000-000000000001"))
        );
    }
}
