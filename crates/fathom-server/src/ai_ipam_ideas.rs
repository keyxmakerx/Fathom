//! **An AI's ideas for the IP plan** (MOD-3, the writing half; sign-off r-model-gaps-build,
//! pick A, approved 2026-12-11).
//!
//! An AI never adds to the IP plan itself. A connection with the **addresses** level, allowed to
//! propose design changes, sends one record it thinks belongs in the plan (`suggest_ip_plan_entry`
//! on the connector, `POST /ai/v1/ip-plan/ideas`). It is checked now against the store's own
//! refusals, by making it inside a savepoint that is always rolled back: an overlap in a VRF that
//! refuses duplicates, a name already used, a VRF or group it names that is not there, a field the
//! schema does not take, a folder the connection's owner may not plan in. One that would be
//! refused is refused now, with the store's sentence. One that would be made waits, sealed, until
//! a person accepts it (the record is then made in their name, by `ipam::create`, with every check
//! run again on the plan as it is then) or dismisses it (what the AI wrote is sealed over with
//! nothing).
//!
//! What it may send:
//!
//! - the kinds [`crate::ai_reading::IP_PLAN_KINDS`] names, minus the ones only a Steward makes
//!   (VRFs, ASN ranges): prefixes, ranges, addresses, reservations, VLANs and ASNs, and a VLAN
//!   group to add (add only; accepting it needs a Steward);
//! - every field the store takes except a reservation's `holder` (a person; the one who accepts
//!   holds it) and `work`; `note` and `reason` only with the notes level;
//! - no text that reads as a password or key: the redaction gate's bare check refuses the whole
//!   idea, as a design idea is refused;
//! - a record in a folder only when the folder is inside the connection's folders; a record with
//!   no folder only from a connection that reaches every folder;
//! - never in a folder where a Steward lets AI apps send ideas only.
//!
//! Limits: the connection's own per-minute and per-day idea limits, counted over these ideas, and
//! at most [`MAX_OPEN`] waiting in an organisation.

use std::collections::{BTreeMap, BTreeSet};

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::ai::{self, covers, AiError, AiSession};
use crate::ai_reading::Tier;
use crate::ai_work::{Level, Work};
use crate::authority::Capability;
use crate::crypto;
use crate::grants::{Authority, AuthorityError};
use crate::ipam::{self, IpamError, IpamKeys, Kind};
use crate::keys;

/// The most ideas for the IP plan waiting in one organisation.
pub const MAX_OPEN: i64 = 100;

/// The most ideas one batch accept takes. Each is checked against the plan as the ones before it
/// left it, so the bound keeps a batch's time to what a person will wait for.
pub const MAX_BATCH: usize = 50;

/// The kinds an AI may suggest: what Draw plans, and a VLAN group to add (a first fill's VLANs
/// need one). VRFs and ASN ranges are a Steward's to make.
pub const SUGGESTABLE: [Kind; 7] = [
    Kind::Prefix,
    Kind::Range,
    Kind::Address,
    Kind::Reservation,
    Kind::Vlan,
    Kind::Asn,
    Kind::VlanGroup,
];

/// Kinds an AI may only add: a VLAN group is a Steward's to make, so accepting its add still
/// needs a Steward in the person who accepts, and changing or releasing one is not offered.
const ADD_ONLY: [Kind; 1] = [Kind::VlanGroup];

/// What a VLAN idea writes in `group` to name a VLAN group idea that is still waiting: `idea:`
/// then the group's name. Accepting makes the group first and puts its record's id there.
const GROUP_IDEA: &str = "idea:";

/// A canonical id that stands for the group while an idea is only checked for shape.
const SHAPE_ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";

/// Fields an AI never fills: who holds a reservation is the person who accepts it.
const NEVER_SENT: [&str; 2] = ["holder", "work"];

/// Fields that are words a person would write: sent only with the notes level.
const NOTES_ONLY: [&str; 2] = ["note", "reason"];

/// Fields a change never touches: moving a record to another folder is a person's act, and an
/// allocation key is written by the store when it hands a block out.
const NEVER_CHANGED: [&str; 2] = ["folder", "allocation_key"];

const AAD_AI_IPAM_IDEA: &[u8] = b"fathom/ai/ipam-idea/v1";

/// What accepting an idea does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Make a record.
    Add,
    /// Rewrite some fields of one record (a rename, a resize, a new VLAN or gateway, a note).
    Change,
    /// Delete one record, or release a reservation.
    Release,
}

impl Action {
    pub fn token(self) -> &'static str {
        match self {
            Action::Add => "add",
            Action::Change => "change",
            Action::Release => "release",
        }
    }

    pub fn from_token(t: &str) -> Option<Action> {
        match t.trim() {
            "add" => Some(Action::Add),
            "change" => Some(Action::Change),
            "release" => Some(Action::Release),
            _ => None,
        }
    }
}

/// One thing that still uses the record a release idea would remove, for the card.
#[derive(Clone, Debug, PartialEq)]
pub struct InUse {
    /// `record` (another plan record) or `device` (a device drawn in a design).
    pub what: &'static str,
    pub label: String,
    pub how: String,
    pub detail: String,
}

/// One idea for the IP plan, opened.
#[derive(Clone, Debug)]
pub struct PlanIdea {
    pub id: String,
    pub key_id: String,
    pub owner: String,
    pub owner_name: String,
    pub kind: Kind,
    pub action: Action,
    /// The record a change or release is about.
    pub target: Option<String>,
    /// The version of that record the AI read.
    pub target_version: Option<i64>,
    pub folder: Option<String>,
    /// An add: the record. A change: only the fields it sets (`null` clears one). A release: none.
    pub fields: ipam::Fields,
    /// What the record held for the fields a change names, or whole for a release, when the AI
    /// looked. Empty for an add.
    pub before: ipam::Fields,
    /// A label the AI gave ideas it sent together (a split, a renumbering).
    pub group: String,
    /// What the record a change or release is about was called when the AI looked: its network,
    /// VLAN number or name. Empty for an add.
    pub label: String,
    pub why: String,
    pub state: String,
    pub decided_by: Option<String>,
    pub record: Option<String>,
    pub version: i64,
    pub created_unix: i64,
    pub decided_unix: Option<i64>,
    /// Worked out when listed, never stored: the record is gone or has moved on since the AI
    /// read it, so accepting is refused.
    pub stale: bool,
    /// Worked out when listed: what still uses what a release would remove.
    pub uses: Vec<InUse>,
    /// Worked out when listed: a waiting VLAN group idea the person looking is not a Steward
    /// for, so they cannot accept it (a Steward makes groups).
    pub needs_steward: bool,
}

impl PlanIdea {
    /// As a route answers it. A dismissed idea's fields and reason are gone.
    pub fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        m.insert("id".into(), Json::Str(self.id.clone()));
        m.insert("key".into(), Json::Str(self.key_id.clone()));
        m.insert("owner".into(), Json::Str(self.owner.clone()));
        m.insert("ownerName".into(), Json::Str(self.owner_name.clone()));
        m.insert("kind".into(), Json::Str(self.kind.token().into()));
        m.insert(
            "kindName".into(),
            Json::Str(self.kind.node_kind().name().into()),
        );
        m.insert("action".into(), Json::Str(self.action.token().into()));
        m.insert(
            "target".into(),
            self.target.clone().map_or(Json::Null, Json::Str),
        );
        m.insert(
            "targetVersion".into(),
            self.target_version.map_or(Json::Null, Json::Int),
        );
        m.insert(
            "folder".into(),
            self.folder.clone().map_or(Json::Null, Json::Str),
        );
        m.insert("fields".into(), Json::Obj(self.fields.clone()));
        m.insert("before".into(), Json::Obj(self.before.clone()));
        m.insert("group".into(), Json::Str(self.group.clone()));
        m.insert("label".into(), Json::Str(self.label.clone()));
        m.insert("why".into(), Json::Str(self.why.clone()));
        m.insert("state".into(), Json::Str(self.state.clone()));
        m.insert("stale".into(), Json::Bool(self.stale));
        m.insert("needsSteward".into(), Json::Bool(self.needs_steward));
        m.insert(
            "uses".into(),
            Json::Arr(
                self.uses
                    .iter()
                    .map(|u| {
                        let mut o = BTreeMap::new();
                        o.insert("what".into(), Json::Str(u.what.into()));
                        o.insert("label".into(), Json::Str(u.label.clone()));
                        o.insert("how".into(), Json::Str(u.how.clone()));
                        o.insert("detail".into(), Json::Str(u.detail.clone()));
                        Json::Obj(o)
                    })
                    .collect(),
            ),
        );
        m.insert(
            "decidedBy".into(),
            self.decided_by.clone().map_or(Json::Null, Json::Str),
        );
        m.insert(
            "record".into(),
            self.record.clone().map_or(Json::Null, Json::Str),
        );
        m.insert("version".into(), Json::Int(self.version));
        m.insert("createdAt".into(), Json::Int(self.created_unix));
        m.insert(
            "decidedAt".into(),
            self.decided_unix.map_or(Json::Null, Json::Int),
        );
        Json::Obj(m)
    }
}

fn kind_of(text: &str) -> Option<Kind> {
    let t = text.trim();
    SUGGESTABLE
        .into_iter()
        .find(|k| k.token() == t || k.node_kind().name() == t)
}

const KIND_WORDS: &str = "kind is one of IpamPrefix, IpamRange, IpamAddress, IpamReservation, \
     IpamVlan, IpamAsn or IpamVlanGroup (add only); VRFs and ASN ranges are a Steward's to make";

/// A number as the store spells it: the store keeps every scalar as its canonical text, and an
/// AI writes a VLAN ID or an ASN as a number (MOD-5). The store's parser still checks it.
fn as_store_takes(value: Json) -> Json {
    match value {
        Json::Int(n) => Json::Str(n.to_string()),
        Json::Arr(items) => Json::Arr(items.into_iter().map(as_store_takes).collect()),
        other => other,
    }
}

/// What an AI sent, checked for shape:
/// `{action?, kind?, record?, version?, fields?, why?, group?}`.
pub struct Asked {
    /// Required for an add; for a change or release the record's own kind is used (and, if
    /// given, must match).
    pub kind: Option<Kind>,
    pub action: Action,
    /// The record a change or release is about, an id from `read_ip_plan`.
    pub record: Option<String>,
    /// The version of that record the AI read, if it said.
    pub version: Option<i64>,
    pub fields: ipam::Fields,
    pub why: String,
    pub group: String,
}

fn looks_like_id(text: &str) -> bool {
    text.len() == 26 && text.chars().all(|c| c.is_ascii_alphanumeric())
}

/// The refusals every field of an idea faces, once its kind is known.
fn screen(kind: Kind, fields: &ipam::Fields, tiers: &BTreeSet<Tier>) -> Result<(), AiError> {
    for name in fields.keys() {
        if NEVER_SENT.contains(&name.as_str()) {
            return Err(AiError::NotAllowed(
                "an AI does not say who holds a reservation; the person who accepts it does",
            ));
        }
        if NOTES_ONLY.contains(&name.as_str()) && !tiers.contains(&Tier::Notes) {
            return Err(AiError::NotAllowed(
                "a note or reason needs the notes access level, which this connection was not \
                 given",
            ));
        }
    }
    if fields.iter().any(|(name, value)| {
        fathom_ingest::redact::looks_like_credential_bare(name)
            || crate::ipam::field_looks_secret(kind, name, value)
    }) {
        return Err(AiError::LooksSecret);
    }
    Ok(())
}

/// Read the body an AI sent. Refuses anything else in it, a kind it may not suggest, a field it
/// may not fill at `tiers`, and any text that reads as a secret.
pub fn read_asked(body: &[u8], tiers: &BTreeSet<Tier>) -> Result<Asked, AiError> {
    let Ok(Json::Obj(mut m)) = crate::json_in::parse(body) else {
        return Err(AiError::Malformed("the body is one JSON object"));
    };
    let action = match m.remove("action") {
        None | Some(Json::Null) => Action::Add,
        Some(Json::Str(a)) => {
            Action::from_token(&a).ok_or(AiError::Malformed("action is add, change or release"))?
        }
        Some(_) => return Err(AiError::Malformed("action is add, change or release")),
    };
    let kind = match m.remove("kind") {
        Some(Json::Str(k)) => Some(kind_of(&k).ok_or(AiError::Malformed(KIND_WORDS))?),
        None | Some(Json::Null) if action != Action::Add => None,
        _ => return Err(AiError::Malformed(KIND_WORDS)),
    };
    let record = match m.remove("record") {
        None | Some(Json::Null) => None,
        Some(Json::Str(r)) if looks_like_id(r.trim()) => Some(r.trim().to_string()),
        Some(_) => {
            return Err(AiError::Malformed(
                "record is the id of a record, as read_ip_plan shows it",
            ))
        }
    };
    match (action, &record) {
        (Action::Add, Some(_)) => {
            return Err(AiError::Malformed(
                "an add makes a new record, so it names none; to change one, say action change",
            ))
        }
        (Action::Change | Action::Release, None) => {
            return Err(AiError::Malformed(
                "a change or release names its record: record is an id from read_ip_plan",
            ))
        }
        _ => {}
    }
    let version =
        match m.remove("version") {
            None | Some(Json::Null) => None,
            Some(Json::Int(v)) if v >= 1 && action != Action::Add => Some(v),
            Some(_) => return Err(AiError::Malformed(
                "version is the number read_ip_plan showed for the record, on a change or release",
            )),
        };
    if action != Action::Add && version.is_none() {
        return Err(AiError::Malformed(
            "a change or release gives version, the number read_ip_plan showed for the record: \
             an idea is about the record as you read it",
        ));
    }
    let fields = match (m.remove("fields"), action) {
        (Some(Json::Obj(f)), Action::Add | Action::Change) if !f.is_empty() => f
            .into_iter()
            .map(|(name, value)| (name, as_store_takes(value)))
            .collect::<ipam::Fields>(),
        (None | Some(Json::Null), Action::Release) => ipam::Fields::new(),
        (Some(Json::Obj(f)), Action::Release) if f.is_empty() => ipam::Fields::new(),
        (_, Action::Release) => {
            return Err(AiError::Malformed(
                "a release takes no fields: it names the record and why",
            ))
        }
        _ => {
            return Err(AiError::Malformed(
                "fields is an object of field name to value, as read_ip_plan shows them; a \
                 change names only the fields it sets",
            ))
        }
    };
    let why = match m.remove("why") {
        None | Some(Json::Null) => String::new(),
        Some(Json::Str(w)) => crate::ai::clean_line(&w, 1000, true)?,
        Some(_) => return Err(AiError::Malformed("why is text up to 1000 characters")),
    };
    let group = match m.remove("group") {
        None | Some(Json::Null) => String::new(),
        Some(Json::Str(g)) => crate::ai::clean_line(&g, 80, true)?,
        Some(_) => {
            return Err(AiError::Malformed(
                "group is a short label, up to 80 characters",
            ))
        }
    };
    if !m.is_empty() {
        return Err(AiError::Malformed(
            "an idea for the IP plan takes action, kind, record, version, fields, why and \
             group, nothing else",
        ));
    }
    if action == Action::Change && fields.keys().any(|n| NEVER_CHANGED.contains(&n.as_str())) {
        return Err(AiError::NotAllowed(
            "an AI does not move a record to another folder or touch its allocation key; the person \
             who accepts it can move it",
        ));
    }
    if let Some(kind) = kind {
        screen(kind, &fields, tiers)?;
    } else {
        // The kind comes from the record, later; the checks that need none run now.
        screen(Kind::Prefix, &fields, tiers)?;
    }
    Ok(Asked {
        kind,
        action,
        record,
        version,
        fields,
        why,
        group,
    })
}

/// A store refusal, as an AI is told it. A permission answer is about the connection's owner.
fn refusal(e: IpamError) -> AiError {
    match e {
        IpamError::Db(e) => AiError::Db(e),
        IpamError::Corrupt(_) => AiError::Unverifiable("an IP plan record that does not open"),
        IpamError::Authority(AuthorityError::NotAuthorised)
        | IpamError::Authority(AuthorityError::QuorumNotMet { .. }) => AiError::NotAllowed(
            "the person who made this connection may not plan in that folder, so neither may it",
        ),
        IpamError::Authority(e) => AiError::Authority(e),
        IpamError::NotFound => AiError::ChangeRefused(
            "The IP plan would refuse it: no such record (or none this connection's owner may \
             see)"
                .into(),
        ),
        other => AiError::ChangeRefused(format!("The IP plan would refuse it: {other}")),
    }
}

/// The fields a change leaves a record with: what it held, with the idea's fields set over it
/// (`null` clears one).
fn merged(current: &ipam::Fields, set: &ipam::Fields) -> ipam::Fields {
    let mut out = current.clone();
    for (name, value) in set {
        if matches!(value, Json::Null) {
            out.remove(name);
        } else {
            out.insert(name.clone(), value.clone());
        }
    }
    out
}

/// Run `op` inside a savepoint that is always rolled back: the store's own refusals, now.
async fn try_it<T, F>(tx: &Transaction<'_>, op: F) -> Result<(), IpamError>
where
    F: std::future::Future<Output = Result<T, IpamError>>,
{
    tx.batch_execute("SAVEPOINT ai_ipam_idea_try").await?;
    let tried = op.await;
    tx.batch_execute("ROLLBACK TO SAVEPOINT ai_ipam_idea_try")
        .await?;
    tried.map(|_| ())
}

#[allow(clippy::too_many_arguments)]
fn idea_aad(
    tenant: &str,
    id: &str,
    key_id: &str,
    owner: &str,
    kind: Kind,
    epoch: i32,
    action: Action,
    target: Option<&str>,
) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(&mut a, AAD_AI_IPAM_IDEA);
    for part in [tenant, id, key_id, owner, kind.token(), &epoch.to_string()] {
        crypto::lp(&mut a, part.as_bytes());
    }
    // An add binds what it always did, so ideas sealed before changes existed still open; a
    // change or release also binds what it acts on, so a body cannot be moved to another record.
    if action != Action::Add {
        crypto::lp(&mut a, action.token().as_bytes());
        crypto::lp(&mut a, target.unwrap_or("").as_bytes());
    }
    a
}

fn body(
    fields: &ipam::Fields,
    why: &str,
    before: &ipam::Fields,
    group: &str,
    label: &str,
) -> Vec<u8> {
    let mut m = BTreeMap::new();
    m.insert("fields".to_string(), Json::Obj(fields.clone()));
    m.insert("why".to_string(), Json::Str(why.to_string()));
    if !before.is_empty() {
        m.insert("before".to_string(), Json::Obj(before.clone()));
    }
    if !group.is_empty() {
        m.insert("group".to_string(), Json::Str(group.to_string()));
    }
    if !label.is_empty() {
        m.insert("label".to_string(), Json::Str(label.to_string()));
    }
    Json::Obj(m).to_canonical_bytes()
}

#[allow(clippy::too_many_arguments)]
async fn seal(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    key_id: &str,
    owner: &str,
    kind: Kind,
    action: Action,
    target: Option<&str>,
    plain: &[u8],
) -> Result<(Vec<u8>, [u8; crypto::NONCE_LEN], i32), AiError> {
    let tenant = auth.ctx.tenant().to_string();
    let key = keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?;
    let nonce = crypto::random_nonce()?;
    let ciphertext = crypto::seal(
        &key.key,
        &nonce,
        plain,
        &idea_aad(&tenant, id, key_id, owner, kind, key.epoch, action, target),
    )?;
    keys::count_write_under_org_content_key(tx, &tenant, key.epoch).await?;
    Ok((ciphertext, nonce, key.epoch))
}

const COLUMNS: &str = "i.id, i.key_id, i.owner, i.kind, i.folder_id, i.state, i.decided_by, \
     i.record_id, i.version, i.ciphertext, i.nonce, i.key_epoch, \
     extract(epoch FROM i.created_at)::bigint, extract(epoch FROM i.decided_at)::bigint, \
     coalesce((SELECT a.display_name FROM accounts a WHERE a.id = i.owner), ''), \
     i.action, i.target_id, i.target_version";

async fn open_row(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    keys_at: &mut BTreeMap<i32, crypto::Key32>,
    row: &tokio_postgres::Row,
) -> Result<PlanIdea, AiError> {
    let corrupt = || AiError::Unverifiable("an AI idea for the IP plan");
    let id: String = row.get(0);
    let key_id: String = row.get(1);
    let owner: String = row.get(2);
    let kind = Kind::from_token(&row.get::<_, String>(3)).ok_or_else(corrupt)?;
    let epoch: i32 = row.get(11);
    let action = Action::from_token(&row.get::<_, String>(15)).ok_or_else(corrupt)?;
    let target: Option<String> = row.get(16);
    let target_version: Option<i64> = row.get(17);
    if let std::collections::btree_map::Entry::Vacant(slot) = keys_at.entry(epoch) {
        slot.insert(keys::org_content_key_at_epoch(tx, auth.ctx, auth.tenant_key, epoch).await?);
    }
    let nonce: [u8; crypto::NONCE_LEN] = row
        .get::<_, Vec<u8>>(10)
        .try_into()
        .map_err(|_| corrupt())?;
    let plain = crypto::open(
        &keys_at[&epoch],
        &nonce,
        &row.get::<_, Vec<u8>>(9),
        &idea_aad(
            &auth.ctx.tenant().to_string(),
            &id,
            &key_id,
            &owner,
            kind,
            epoch,
            action,
            target.as_deref(),
        ),
    )
    .map_err(|_| corrupt())?;
    let (fields, why, before, group, label) = match Json::parse_canonical(&plain) {
        Ok(Json::Obj(mut m)) => {
            let before = match m.remove("before") {
                Some(Json::Obj(b)) => b,
                _ => ipam::Fields::new(),
            };
            let group = match m.remove("group") {
                Some(Json::Str(g)) => g,
                _ => String::new(),
            };
            let label = match m.remove("label") {
                Some(Json::Str(l)) => l,
                _ => String::new(),
            };
            match (m.remove("fields"), m.remove("why")) {
                (Some(Json::Obj(f)), Some(Json::Str(w))) => (f, w, before, group, label),
                _ => return Err(corrupt()),
            }
        }
        _ => return Err(corrupt()),
    };
    Ok(PlanIdea {
        id,
        key_id,
        owner,
        owner_name: row.get(14),
        kind,
        action,
        target,
        target_version,
        folder: row.get(4),
        fields,
        before,
        group,
        label,
        why,
        state: row.get(5),
        decided_by: row.get(6),
        record: row.get(7),
        version: row.get(8),
        created_unix: row.get(12),
        decided_unix: row.get(13),
        stale: false,
        uses: Vec::new(),
        needs_steward: false,
    })
}

/// Whether an idea's folder is one this connection may send ideas into.
async fn check_folder(
    tx: &Transaction<'_>,
    session: &AiSession,
    organisation: &str,
    folder: &Option<String>,
) -> Result<(), AiError> {
    match folder {
        None if !session.key.scopes.is_empty() || !session.policy.no_ai_scopes.is_empty() => {
            // A record with no folder is hidden while any folder is: it follows the strictest
            // rule in force, and the words do not say which rule it was.
            Err(AiError::NotAllowed(
                "this connection reaches only some folders, so its idea names one of them as \
                 folder",
            ))
        }
        // A record with no folder belongs to the whole organisation, so it follows the strictest
        // rule in force in any folder (director, 12 Dec 2026).
        None if !session.policy.ideas_only_scopes.is_empty() => Err(AiError::NotAllowed(
            "some folders here take ideas only, so an idea for the whole organisation is \
             steps only too; name a folder, or tell the person what to add",
        )),
        None => Ok(()),
        Some(f) => {
            let outside =
                AiError::NotAllowed("that folder is outside the folders this connection reaches");
            // A folder that is missing, outside the key's folders or one the AI sees nothing in
            // answer alike, so none of them can be told from another.
            let missing = || {
                if session.key.scopes.is_empty() {
                    AiError::ChangeRefused(
                        "The IP plan would refuse it: folder names no folder in this \
                         organisation"
                            .into(),
                    )
                } else {
                    AiError::NotAllowed(
                        "that folder is outside the folders this connection reaches",
                    )
                }
            };
            let Some(path) = crate::repo::scope_path(tx, organisation, f).await? else {
                return Err(missing());
            };
            if session.policy.hides(&path) {
                return Err(missing());
            }
            if !covers(&session.key.scopes, &path) {
                return Err(outside);
            }
            if session.policy.ideas_only(&path) {
                return Err(AiError::NotAllowed(
                    "in this folder an AI may send steps but not propose changes",
                ));
            }
            Ok(())
        }
    }
}

/// The one answer for a record that is not there or not this connection's to reach.
fn unreachable_record() -> AiError {
    AiError::ChangeRefused(
        "The IP plan would refuse it: no such record this connection may reach".into(),
    )
}

/// Whether `folder` is inside the folders this connection reaches. A record with no folder
/// belongs to the whole organisation and is reached only by a connection that reaches all of it.
async fn in_reach(
    tx: &Transaction<'_>,
    session: &AiSession,
    organisation: &str,
    folder: &Option<String>,
) -> Result<bool, AiError> {
    match folder {
        None => Ok(session.key.scopes.is_empty() && !session.policy.hides_record(None)),
        Some(f) => {
            let Some(path) = crate::repo::scope_path(tx, organisation, f).await? else {
                return Ok(false);
            };
            Ok(covers(&session.key.scopes, &path) && !session.policy.hides(&path))
        }
    }
}

/// Whether a store refusal of an idea at suggest time is only a clash with records this
/// connection cannot see (a taken name or number, a network already held, in a folder it is kept
/// out of or the person may not read). Such a refusal would tell the AI that a record it cannot
/// see exists, so the idea is kept instead and the store refuses it when a Steward accepts
/// (audit 2026-12-21, existence oracles).
#[allow(clippy::too_many_arguments)]
async fn clash_is_unseen(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    session: &AiSession,
    organisation: &str,
    records: &[ipam::Record],
    except: Option<&str>,
    kind: Kind,
    fields: &ipam::Fields,
    error: &IpamError,
) -> Result<bool, AiError> {
    let holders = match error {
        IpamError::Clash => ipam::space_holders(records, except, kind, fields),
        IpamError::Invalid(_) => ipam::name_holders(records, except, kind, fields),
        _ => return Ok(false),
    };
    if holders.is_empty() {
        return Ok(false);
    }
    let mut reader = ipam::Reader::new(tx, auth).await.map_err(refusal)?;
    for h in holders {
        let folder = h.folder().map(str::to_string);
        if reader
            .holds(tx, h.folder(), Capability::Read)
            .await
            .map_err(refusal)?
            && in_reach(tx, session, organisation, &folder).await?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Refuse a record that would overlap another where the plan keeps space unique (see
/// [`ipam::overlap_of`]). The other record is named only when the person may read it.
async fn refuse_overlap(
    tx: &Transaction<'_>,
    session: &AiSession,
    organisation: &str,
    reader: &mut ipam::Reader<'_>,
    records: &[ipam::Record],
    candidate: &ipam::Record,
) -> Result<(), AiError> {
    let Some(other) = ipam::overlap_of(records, candidate) else {
        return Ok(());
    };
    let other_folder = other.folder().map(str::to_string);
    // An overlap with a record the person may not read or this connection does not reach is not
    // said: the idea is kept, and the accept meets it (audit 2026-12-21, existence oracles).
    let named = if reader
        .holds(tx, other.folder(), Capability::Read)
        .await
        .map_err(refusal)?
        && in_reach(tx, session, organisation, &other_folder).await?
    {
        format!(
            "the {} {}",
            other.kind.node_kind().name(),
            ipam::label_of(other)
        )
    } else {
        return Ok(());
    };
    Err(AiError::ChangeRefused(format!(
        "The IP plan would refuse it: it would share addresses with {named} in a VRF that keeps \
         its space unique"
    )))
}

/// The (record, field) pairs a waiting change idea would clear: what lets a release of the record
/// they name go ahead.
async fn pending_unlinks(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<BTreeSet<(String, String)>, AiError> {
    let rows = tx
        .query(
            &format!(
                "SELECT {COLUMNS} FROM ai_ipam_ideas i \
                 WHERE i.organisation_id = $1 AND i.state = 'open' AND i.action = 'change' \
                 ORDER BY i.created_at LIMIT $2"
            ),
            &[&auth.ctx.tenant().to_string(), &MAX_OPEN],
        )
        .await?;
    let mut keys_at = BTreeMap::new();
    let mut out = BTreeSet::new();
    for row in &rows {
        let idea = open_row(tx, auth, &mut keys_at, row).await?;
        if let Some(target) = &idea.target {
            for field in idea.fields.keys().filter(|f| ipam::clears(&idea.fields, f)) {
                out.insert((target.clone(), field.clone()));
            }
        }
    }
    Ok(out)
}

/// The records a waiting release idea would remove.
async fn pending_releases(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<BTreeSet<String>, AiError> {
    let rows = tx
        .query(
            "SELECT target_id FROM ai_ipam_ideas \
             WHERE organisation_id = $1 AND state = 'open' AND action = 'release' \
               AND target_id IS NOT NULL LIMIT $2",
            &[&auth.ctx.tenant().to_string(), &MAX_OPEN],
        )
        .await?;
    Ok(rows.iter().map(|r| r.get::<_, String>(0)).collect())
}

/// What a connection must have before it may send an idea for the plan at all.
fn plan_tiers(session: &AiSession) -> Result<BTreeSet<Tier>, AiError> {
    if !session.key.may_recommend {
        return Err(AiError::NotAllowed(
            "this key may read but not recommend; its owner can change that",
        ));
    }
    let tiers = ai::tiers(&session.key, &session.policy);
    if !tiers.contains(&Tier::Addresses) {
        return Err(AiError::NotAllowed(
            "the IP plan needs the addresses access level, which this connection was not \
             given; whoami lists what each level opens",
        ));
    }
    // Changing the plan is a change a person accepts, as a design change is: the connection
    // must be at `propose` for editing the design, at every level (`ai_work`).
    if session.levels.get(Work::Design) < Level::Propose {
        return Err(AiError::NotAllowed(
            "this connection may not propose changes, and an idea for the IP plan is one; \
             tell the person what to change instead",
        ));
    }
    Ok(tiers)
}

/// The text of a field, or nothing.
fn text_of(fields: &ipam::Fields, name: &str) -> String {
    match fields.get(name) {
        Some(Json::Str(s)) => s.clone(),
        _ => String::new(),
    }
}

/// The group a VLAN idea names by idea (`group: "idea:Bnuuy"` is "the group named Bnuuy"), if it
/// does.
fn group_idea_name(kind: Kind, fields: &ipam::Fields) -> Option<String> {
    if kind != Kind::Vlan {
        return None;
    }
    match fields.get("group") {
        Some(Json::Str(g)) => g.strip_prefix(GROUP_IDEA).map(|n| n.trim().to_string()),
        _ => None,
    }
}

/// The names of VLAN groups this connection may know of: groups in the plan, and groups waiting
/// ideas would make, in folders it reaches and is not hidden from.
async fn reachable_group_names(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    session: &AiSession,
    organisation: &str,
    records: &[ipam::Record],
) -> Result<BTreeSet<String>, AiError> {
    let mut reach: BTreeMap<Option<String>, bool> = BTreeMap::new();
    let mut out = BTreeSet::new();
    for r in records.iter().filter(|r| r.kind == Kind::VlanGroup) {
        let folder = r.folder().map(str::to_string);
        if reaches(tx, session, organisation, &mut reach, &folder).await? {
            out.insert(text_of(&r.fields, "name"));
        }
    }
    let rows = tx
        .query(
            &format!(
                "SELECT {COLUMNS} FROM ai_ipam_ideas i \
                 WHERE i.organisation_id = $1 AND i.state = 'open' AND i.kind = 'vlan_group' \
                   AND i.action = 'add' LIMIT $2"
            ),
            &[&auth.ctx.tenant().to_string(), &MAX_OPEN],
        )
        .await?;
    let mut keys_at = BTreeMap::new();
    for row in &rows {
        let folder: Option<String> = row.get(4);
        if reaches(tx, session, organisation, &mut reach, &folder).await? {
            let idea = open_row(tx, auth, &mut keys_at, row).await?;
            out.insert(text_of(&idea.fields, "name"));
        }
    }
    Ok(out)
}

/// The names of the VLAN groups this key has proposed and that are waiting or made.
async fn own_group_idea_names(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    key_id: &str,
) -> Result<BTreeSet<String>, AiError> {
    let rows = tx
        .query(
            &format!(
                "SELECT {COLUMNS} FROM ai_ipam_ideas i \
                 WHERE i.organisation_id = $1 AND i.key_id = $2 AND i.kind = 'vlan_group' \
                   AND i.action = 'add' AND (i.state = 'open' OR \
                       (i.state = 'accepted' AND i.record_id IS NOT NULL)) LIMIT $3"
            ),
            &[&auth.ctx.tenant().to_string(), &key_id, &MAX_OPEN],
        )
        .await?;
    let mut keys_at = BTreeMap::new();
    let mut out = BTreeSet::new();
    for row in &rows {
        let idea = open_row(tx, auth, &mut keys_at, row).await?;
        out.insert(text_of(&idea.fields, "name"));
    }
    Ok(out)
}

/// [`in_reach`], asked once per folder.
async fn reaches(
    tx: &Transaction<'_>,
    session: &AiSession,
    organisation: &str,
    cache: &mut BTreeMap<Option<String>, bool>,
    folder: &Option<String>,
) -> Result<bool, AiError> {
    if let Some(r) = cache.get(folder) {
        return Ok(*r);
    }
    let r = in_reach(tx, session, organisation, folder).await?;
    cache.insert(folder.clone(), r);
    Ok(r)
}

/// One idea checked now, as the plan would check it, and not yet kept.
struct Checked {
    asked: Asked,
    kind: Kind,
    fields: ipam::Fields,
    folder: Option<String>,
    target: Option<(String, i64)>,
    before: ipam::Fields,
    label: String,
}

async fn check_idea(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    session: &AiSession,
    tiers: &BTreeSet<Tier>,
    body_bytes: &[u8],
    sent_together: &BTreeSet<String>,
    plan: Option<&[ipam::Record]>,
) -> Result<Checked, AiError> {
    let asked = read_asked(body_bytes, tiers)?;
    let organisation = auth.ctx.tenant().to_string();
    let keys_now = IpamKeys::derive(&session.tenant_key, &organisation);

    let (kind, fields, folder, target, before, label) = match asked.action {
        Action::Add => {
            let kind = asked.kind.ok_or(AiError::Malformed(KIND_WORDS))?;
            let folder = match asked.fields.get("folder") {
                None | Some(Json::Null) => None,
                Some(Json::Str(f)) => Some(f.clone()),
                Some(_) => return Err(AiError::Malformed("folder is a folder id")),
            };
            check_folder(tx, session, &organisation, &folder).await?;
            let owned;
            let records: &[ipam::Record] = match plan {
                Some(p) => p,
                None => {
                    owned = ipam::all_records(tx, &keys_now, &organisation)
                        .await
                        .map_err(refusal)?;
                    &owned
                }
            };
            if kind == Kind::VlanGroup {
                // A group is a Steward's to make, and the key's owner need not be one: the
                // shape and the name are checked now, the rest when a Steward accepts.
                ipam::validate(kind, &asked.fields).map_err(refusal)?;
                let name = text_of(&asked.fields, "name");
                // Only groups this connection may reach count: a group in a folder hidden from it
                // is not said to exist, so a name clash there is for the Steward who accepts to
                // meet (the store refuses it then), never an answer the AI can probe.
                let taken =
                    reachable_group_names(tx, auth, session, &organisation, records).await?;
                if taken.contains(&name) {
                    return Err(AiError::ChangeRefused(format!(
                        "The IP plan would refuse it: a VLAN group named {name} already exists or is waiting"
                    )));
                }
            } else if let Some(named) = group_idea_name(kind, &asked.fields) {
                // A VLAN for a group that is only an idea so far: its shape is checked with a
                // stand-in id, and its group must be one that is, or is waiting to be, made.
                // Only this key's own group ideas count, never a group in the plan: the
                // placeholder can become nothing else (audit 2026-12-21).
                let mut known = own_group_idea_names(tx, auth, &session.key.id).await?;
                known.extend(sent_together.iter().cloned());
                if !known.contains(&named) {
                    return Err(AiError::ChangeRefused(format!(
                        "The IP plan would refuse it: group is idea:{named}, but no VLAN group named {named} exists or is waiting; send that group first, in the same call or before"
                    )));
                }
                let mut shaped = asked.fields.clone();
                shaped.insert("group".into(), Json::Str(SHAPE_ID.into()));
                ipam::validate(kind, &shaped).map_err(refusal)?;
            } else {
                if let Err(e) = try_it(
                    tx,
                    ipam::create_with(
                        tx,
                        auth,
                        &keys_now,
                        kind,
                        &asked.fields,
                        &ipam::today(),
                        Some(records),
                    ),
                )
                .await
                {
                    let unseen = clash_is_unseen(
                        tx,
                        auth,
                        session,
                        &organisation,
                        records,
                        None,
                        kind,
                        &asked.fields,
                        &e,
                    )
                    .await?;
                    if !unseen {
                        return Err(refusal(e));
                    }
                }
            }
            let mut reader = ipam::Reader::new(tx, auth).await.map_err(refusal)?;
            let candidate = ipam::Record {
                id: String::new(),
                kind,
                version: 0,
                fields: asked.fields.clone(),
            };
            // Space a waiting release would free counts as free: the person accepts them
            // together, and accepting checks the result again.
            let free = pending_releases(tx, auth).await?;
            let plan: Vec<ipam::Record> = records
                .iter()
                .filter(|r| !free.contains(&r.id))
                .cloned()
                .collect();
            refuse_overlap(tx, session, &organisation, &mut reader, &plan, &candidate).await?;
            (
                kind,
                asked.fields.clone(),
                folder,
                None,
                ipam::Fields::new(),
                String::new(),
            )
        }
        Action::Change | Action::Release => {
            let record_id = asked
                .record
                .clone()
                .ok_or(AiError::Malformed("a change or release names its record"))?;
            let current = match ipam::one_record(tx, &keys_now, &organisation, &record_id, false)
                .await
            {
                Ok(r) => r,
                Err(IpamError::NotFound) => {
                    // Do the work a record out of reach costs, so the two answer alike in
                    // time as well as in words.
                    let _ = ipam::Reader::new(tx, auth).await.map_err(refusal)?;
                    let _ = in_reach(tx, session, &organisation, &Some(record_id.clone())).await?;
                    return Err(unreachable_record());
                }
                Err(e) => return Err(refusal(e)),
            };
            // Whether the record is one this connection may reach is settled before anything
            // else is said about it, so a record outside its folders answers as one that is not
            // there: no kind, no version, no reason.
            let mut reader = ipam::Reader::new(tx, auth).await.map_err(refusal)?;
            let folder = current.folder().map(str::to_string);
            if !reader
                .holds(tx, current.folder(), Capability::Read)
                .await
                .map_err(refusal)?
                || !in_reach(tx, session, &organisation, &folder).await?
            {
                return Err(unreachable_record());
            }
            check_folder(tx, session, &organisation, &folder).await?;
            if !SUGGESTABLE.contains(&current.kind) || ADD_ONLY.contains(&current.kind) {
                return Err(AiError::NotAllowed(
                    "VRFs, VLAN groups and ASN ranges are a Steward's to change",
                ));
            }
            if matches!(asked.kind, Some(k) if k != current.kind) {
                return Err(AiError::Malformed(
                    "kind is not the kind of that record; leave kind out on a change or release",
                ));
            }
            if let Some(read) = asked.version {
                if read != current.version {
                    return Err(AiError::ChangeRefused(format!(
                        "The IP plan would refuse it: that record changed since you read it \
                         (you read version {read}, it is at {}); read_ip_plan again",
                        current.version
                    )));
                }
            }
            screen(current.kind, &asked.fields, tiers)?;
            let hide = |name: &str| {
                NEVER_SENT.contains(&name)
                    || (NOTES_ONLY.contains(&name) && !tiers.contains(&Tier::Notes))
            };
            let before: ipam::Fields = if asked.action == Action::Change {
                asked
                    .fields
                    .keys()
                    .map(|n| {
                        (
                            n.clone(),
                            current.fields.get(n).cloned().unwrap_or(Json::Null),
                        )
                    })
                    .collect()
            } else {
                current
                    .fields
                    .iter()
                    .filter(|(n, _)| !hide(n))
                    .map(|(n, v)| (n.clone(), v.clone()))
                    .collect()
            };
            let owned;
            let records: &[ipam::Record] = match plan {
                Some(p) => p,
                None => {
                    owned = ipam::all_records(tx, &keys_now, &organisation)
                        .await
                        .map_err(refusal)?;
                    &owned
                }
            };
            if asked.action == Action::Change {
                let after = merged(&current.fields, &asked.fields);
                if after == current.fields {
                    return Err(AiError::ChangeRefused(
                        "The IP plan would refuse it: that changes nothing".into(),
                    ));
                }
                if let Err(e) = try_it(
                    tx,
                    ipam::update_with(
                        tx,
                        auth,
                        &keys_now,
                        &current.id,
                        current.version,
                        &after,
                        Some(records),
                    ),
                )
                .await
                {
                    let unseen = clash_is_unseen(
                        tx,
                        auth,
                        session,
                        &organisation,
                        records,
                        Some(&current.id),
                        current.kind,
                        &after,
                        &e,
                    )
                    .await?;
                    if !unseen {
                        return Err(refusal(e));
                    }
                }
                let candidate = ipam::Record {
                    id: current.id.clone(),
                    kind: current.kind,
                    version: current.version,
                    fields: after,
                };
                // Only a change to the addresses is checked: a status or note on a record that
                // already overlaps is not this idea's doing.
                if ipam::span_moved(current.kind, &current.fields, &candidate.fields) {
                    let free = pending_releases(tx, auth).await?;
                    let plan: Vec<ipam::Record> = records
                        .iter()
                        .filter(|r| !free.contains(&r.id))
                        .cloned()
                        .collect();
                    refuse_overlap(tx, session, &organisation, &mut reader, &plan, &candidate)
                        .await?;
                }
            } else {
                // A record another still names can go once ideas waiting for a person unlink
                // it: it is held back only while something names it that nothing waiting clears.
                let namers = ipam::namers(records, &current.id);
                if namers.is_empty() {
                    try_it(
                        tx,
                        ipam::delete_with(tx, auth, &keys_now, &current.id, Some(records)),
                    )
                    .await
                    .map_err(refusal)?;
                } else {
                    let pending = pending_unlinks(tx, auth).await?;
                    if let Some((_, field)) = namers
                        .iter()
                        .find(|(id, field)| !pending.contains(&(id.clone(), field.to_string())))
                    {
                        return Err(AiError::ChangeRefused(format!(
                            "The IP plan would refuse it: another record still names it in its \
                             {field}; send the change that clears it first, then this release"
                        )));
                    }
                }
            }
            (
                current.kind,
                asked.fields.clone(),
                folder,
                Some((current.id.clone(), current.version)),
                before,
                ipam::label_of(&current),
            )
        }
    };

    Ok(Checked {
        asked,
        kind,
        fields,
        folder,
        target,
        before,
        label,
    })
}

/// The connection's limits over its ideas for the plan, for `adding` more ideas sent in one
/// call, under the same lock its design ideas take. The per-minute limit counts calls (ideas
/// made in one call share a moment), so sending fifty together is one; the day limit and the
/// number waiting count ideas.
async fn check_limits(
    tx: &Transaction<'_>,
    session: &AiSession,
    organisation: &str,
    adding: i64,
) -> Result<(), AiError> {
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext($1))",
        &[&format!("ai_proposals:{}", session.key.id)],
    )
    .await?;
    let counts = tx
        .query_one(
            "SELECT count(DISTINCT created_at) FILTER (WHERE key_id = $2 AND created_at > now() - interval '1 minute'), \
                    count(*) FILTER (WHERE key_id = $2 AND created_at > now() - interval '1 day'), \
                    count(*) FILTER (WHERE state = 'open') \
             FROM ai_ipam_ideas WHERE organisation_id = $1",
            &[&organisation, &session.key.id],
        )
        .await?;
    let (minute, day, open): (i64, i64, i64) = (counts.get(0), counts.get(1), counts.get(2));
    let per_minute = (session.policy.per_minute as i64).clamp(1, crate::ai_change::PER_MINUTE);
    let per_day = (session.policy.per_day as i64).clamp(1, crate::ai_change::PER_DAY);
    if minute >= per_minute {
        return Err(AiError::LimitReached(format!(
            "this connection sent {per_minute} ideas for the IP plan in the last minute; try \
             again in a minute"
        )));
    }
    if day + adding > per_day {
        return Err(AiError::LimitReached(format!(
            "this connection sent {per_day} ideas for the IP plan today; try again tomorrow"
        )));
    }
    if open + adding > MAX_OPEN {
        return Err(AiError::NotAllowed(
            "this organisation has 100 AI ideas for the IP plan waiting; they need deciding first",
        ));
    }

    Ok(())
}

/// Keep a checked idea, in the connection's name, for a person to decide.
async fn store_idea(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    session: &AiSession,
    checked: Checked,
) -> Result<PlanIdea, AiError> {
    let Checked {
        asked,
        kind,
        fields,
        folder,
        target,
        before,
        label,
    } = checked;
    let organisation = auth.ctx.tenant().to_string();
    let id = crate::ids::new_ulid().to_string();
    let owner = auth.ctx.actor().to_string();
    let (target_id, target_version) = match &target {
        Some((t, v)) => (Some(t.clone()), Some(*v)),
        None => (None, None),
    };
    let (ciphertext, nonce, epoch) = seal(
        tx,
        auth,
        &id,
        &session.key.id,
        &owner,
        kind,
        asked.action,
        target_id.as_deref(),
        &body(&fields, &asked.why, &before, &asked.group, &label),
    )
    .await?;
    tx.execute(
        "INSERT INTO ai_ipam_ideas (organisation_id, id, key_id, owner, kind, folder_id, \
             ciphertext, nonce, key_epoch, action, target_id, target_version) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        &[
            &organisation,
            &id,
            &session.key.id,
            &owner,
            &kind.token(),
            &folder,
            &ciphertext,
            &nonce.to_vec(),
            &epoch,
            &asked.action.token(),
            &target_id,
            &target_version,
        ],
    )
    .await?;
    one(tx, auth, &id, false).await
}

/// `POST /ai/v1/ip-plan/ideas`: one change to the plan an AI thinks should be made (a new
/// record, a change to one, or releasing one). Checked now, kept for a person to accept.
pub async fn suggest(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    session: &AiSession,
    body_bytes: &[u8],
) -> Result<PlanIdea, AiError> {
    if !session.key.may_recommend {
        return Err(AiError::NotAllowed(
            "this key may read but not recommend; its owner can change that",
        ));
    }
    let tiers = ai::tiers(&session.key, &session.policy);
    if !tiers.contains(&Tier::Addresses) {
        return Err(AiError::NotAllowed(
            "the IP plan needs the addresses access level, which this connection was not \
             given; whoami lists what each level opens",
        ));
    }
    // Changing the plan is a change a person accepts, as a design change is: the connection
    // must be at `propose` for editing the design, at every level (`ai_work`).
    if session.levels.get(Work::Design) < Level::Propose {
        return Err(AiError::NotAllowed(
            "this connection may not propose changes, and an idea for the IP plan is one; \
             tell the person what to change instead",
        ));
    }
    let tiers = plan_tiers(session)?;
    let organisation = auth.ctx.tenant().to_string();
    let checked = check_idea(
        tx,
        auth,
        session,
        &tiers,
        body_bytes,
        &BTreeSet::new(),
        None,
    )
    .await?;
    check_limits(tx, session, &organisation, 1).await?;
    store_idea(tx, auth, session, checked).await
}

/// `POST /ai/v1/ip-plan/ideas/batch`: up to [`MAX_SENT_TOGETHER`] ideas sent in one call, for a
/// first fill. Each is checked as one sent alone is, against the plan as it stands; if any is
/// refused, none is kept and the answer names which (by its place in the list). The call counts
/// once against the per-minute limit; the day limit and the number waiting count every idea.
/// What the ideas do to each other is settled when a person accepts them together.
pub async fn suggest_many(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    session: &AiSession,
    body_bytes: &[u8],
) -> Result<Vec<PlanIdea>, AiError> {
    let tiers = plan_tiers(session)?;
    let organisation = auth.ctx.tenant().to_string();
    let mut m = match Json::parse_canonical(body_bytes) {
        Ok(Json::Obj(m)) => m,
        _ => return Err(AiError::Malformed("a batch is {\"ideas\": [..]}")),
    };
    let items = match m.remove("ideas") {
        Some(Json::Arr(items)) if m.is_empty() => items,
        _ => return Err(AiError::Malformed("a batch is {\"ideas\": [..]}")),
    };
    if items.is_empty() || items.len() > MAX_SENT_TOGETHER {
        return Err(AiError::Malformed(
            "a batch holds between 1 and 50 ideas; send more in another call",
        ));
    }
    check_limits(tx, session, &organisation, items.len() as i64).await?;
    // The VLAN groups this call would make, so a VLAN in it can name one.
    let mut groups_sent: BTreeSet<String> = BTreeSet::new();
    for (n, item) in items.iter().enumerate() {
        if let Json::Obj(o) = item {
            let add = match o.get("action") {
                None | Some(Json::Null) => true,
                Some(Json::Str(a)) => a == "add",
                _ => false,
            };
            let is_group = add
                && matches!(o.get("kind"), Some(Json::Str(k)) if kind_of(k) == Some(Kind::VlanGroup));
            if let (true, Some(Json::Obj(f))) = (is_group, o.get("fields")) {
                if let Some(Json::Str(name)) = f.get("name") {
                    if !groups_sent.insert(name.clone()) {
                        return Err(at_place(
                            n,
                            AiError::ChangeRefused(format!(
                                "a VLAN group named {name} is in this call twice"
                            )),
                        ));
                    }
                }
            }
        }
    }
    // The plan is read and opened once for the whole call: every idea is checked against it as it
    // stands, and a dry run leaves it as it was (audit 2026-12-21, item 9).
    let plan = ipam::all_records(
        tx,
        &IpamKeys::derive(&session.tenant_key, &organisation),
        &organisation,
    )
    .await
    .map_err(refusal)?;
    let mut checked = Vec::with_capacity(items.len());
    for (n, item) in items.iter().enumerate() {
        let one = item.to_canonical_bytes();
        match check_idea(tx, auth, session, &tiers, &one, &groups_sent, Some(&plan)).await {
            Ok(c) => checked.push(c),
            Err(e) => return Err(at_place(n, e)),
        }
    }
    let mut out = Vec::with_capacity(checked.len());
    for c in checked {
        out.push(store_idea(tx, auth, session, c).await?);
    }
    Ok(out)
}

/// How many ideas a body holds when it is a batch (`{"ideas": [..]}`) the server will check:
/// none when it is not one or holds more than [`MAX_SENT_TOGETHER`]. Read before any work is done, so the cost of a
/// call is charged up front (audit 2026-12-21, item 9).
pub fn batch_size(body: &[u8]) -> usize {
    match Json::parse_canonical(body) {
        Ok(Json::Obj(m)) => match m.get("ideas") {
            // A call that holds none or too many is refused before any work, so it costs one.
            Some(Json::Arr(items)) if items.len() <= MAX_SENT_TOGETHER => items.len(),
            _ => 0,
        },
        _ => 0,
    }
}

/// The most ideas one send-together call holds.
pub const MAX_SENT_TOGETHER: usize = 50;

/// An error from the idea at place `n` of a batch, said with where it was.
fn at_place(n: usize, e: AiError) -> AiError {
    let at = |why: &str| format!("idea {} of the batch: {why}", n + 1);
    match e {
        AiError::Malformed(w) => AiError::ChangeRefused(at(w)),
        AiError::NotAllowed(w) => AiError::ChangeRefused(at(w)),
        AiError::ChangeRefused(w) => AiError::ChangeRefused(at(&w)),
        other => other,
    }
}

async fn one(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    for_update: bool,
) -> Result<PlanIdea, AiError> {
    let lock = if for_update { " FOR UPDATE OF i" } else { "" };
    let row = tx
        .query_opt(
            &format!(
                "SELECT {COLUMNS} FROM ai_ipam_ideas i \
                 WHERE i.organisation_id = $1 AND i.id = $2{lock}"
            ),
            &[&auth.ctx.tenant().to_string(), &id],
        )
        .await?
        .ok_or(AiError::NotFound)?;
    open_row(tx, auth, &mut BTreeMap::new(), &row).await
}

/// Several ideas by id in one query, oldest first. Ones that do not exist are left out.
async fn many(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    ids: &[String],
    for_update: bool,
) -> Result<Vec<PlanIdea>, AiError> {
    let lock = if for_update { " FOR UPDATE OF i" } else { "" };
    let rows = tx
        .query(
            &format!(
                "SELECT {COLUMNS} FROM ai_ipam_ideas i \
                 WHERE i.organisation_id = $1 AND i.id = ANY($2) \
                 ORDER BY i.created_at, i.id{lock}"
            ),
            &[&auth.ctx.tenant().to_string(), &ids],
        )
        .await?;
    let mut keys_at = BTreeMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(open_row(tx, auth, &mut keys_at, row).await?);
    }
    Ok(out)
}

/// `GET /ai/v1/ip-plan/ideas`: what this connection suggested for the plan, newest first, and
/// what became of each.
pub async fn own(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    session: &AiSession,
) -> Result<Vec<PlanIdea>, AiError> {
    // What a connection wrote about the plan is plan detail: it needs the addresses level, as
    // reading the plan does, and leaves out ideas in folders now out of its reach or hidden from
    // it (audit 2026-12-21, item 7).
    if !ai::tiers(&session.key, &session.policy).contains(&Tier::Addresses) {
        return Err(AiError::NotAllowed(
            "the IP plan needs the addresses access level, which this connection was not \
             given; whoami lists what each level opens",
        ));
    }
    let organisation = auth.ctx.tenant().to_string();
    let rows = tx
        .query(
            &format!(
                "SELECT {COLUMNS} FROM ai_ipam_ideas i \
                 WHERE i.organisation_id = $1 AND i.key_id = $2 \
                 ORDER BY i.created_at DESC LIMIT 200"
            ),
            &[&auth.ctx.tenant().to_string(), &session.key.id],
        )
        .await?;
    let mut keys_at = BTreeMap::new();
    let mut out = Vec::with_capacity(rows.len());
    let mut reach: BTreeMap<Option<String>, bool> = BTreeMap::new();
    for row in &rows {
        let folder: Option<String> = row.get(4);
        let seen = match reach.get(&folder) {
            Some(r) => *r,
            None => {
                let r = in_reach(tx, session, &organisation, &folder).await?;
                reach.insert(folder.clone(), r);
                r
            }
        };
        if seen {
            out.push(open_row(tx, auth, &mut keys_at, row).await?);
        }
    }
    Ok(out)
}

/// The ideas for the plan a person may see: those in a folder they may read, the waiting ones
/// first, then the last 50 decided. A waiting change or release is marked stale when its record
/// has moved on or is gone, and a release says what still uses what it would remove.
pub async fn list(tx: &Transaction<'_>, auth: &Authority<'_>) -> Result<Vec<PlanIdea>, AiError> {
    let rows = tx
        .query(
            &format!(
                "(SELECT {COLUMNS} FROM ai_ipam_ideas i \
                  WHERE i.organisation_id = $1 AND i.state = 'open' \
                  ORDER BY i.created_at LIMIT $2) \
                 UNION ALL \
                 (SELECT {COLUMNS} FROM ai_ipam_ideas i \
                  WHERE i.organisation_id = $1 AND i.state <> 'open' \
                  ORDER BY i.decided_at DESC LIMIT 50)"
            ),
            &[&auth.ctx.tenant().to_string(), &MAX_OPEN],
        )
        .await?;
    let mut reader = ipam::Reader::new(tx, auth).await.map_err(refusal)?;
    let mut keys_at = BTreeMap::new();
    let mut out = Vec::new();
    for row in &rows {
        let folder: Option<String> = row.get(4);
        if !reader
            .holds(tx, folder.as_deref(), Capability::Read)
            .await
            .map_err(refusal)?
        {
            continue;
        }
        out.push(open_row(tx, auth, &mut keys_at, row).await?);
    }
    mark_stale_and_uses(tx, auth, &mut reader, &mut out).await?;
    for idea in out.iter_mut() {
        if idea.state == "open" && idea.kind == Kind::VlanGroup {
            idea.needs_steward = !reader
                .holds(tx, idea.folder.as_deref(), Capability::Steward)
                .await
                .map_err(refusal)?;
        }
    }
    Ok(out)
}

/// For the waiting changes and releases among `ideas`: stale or not, and for a release what
/// still uses the record. One read of the plan for all of them. What uses a record is worked out
/// over the records the person may read, so a record in a folder they cannot read is neither
/// named nor counted.
async fn mark_stale_and_uses(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    reader: &mut ipam::Reader<'_>,
    ideas: &mut [PlanIdea],
) -> Result<(), AiError> {
    if !ideas
        .iter()
        .any(|i| i.state == "open" && i.action != Action::Add)
    {
        return Ok(());
    }
    let organisation = auth.ctx.tenant().to_string();
    let keys_now = IpamKeys::derive(auth.tenant_key, &organisation);
    let records = ipam::all_records(tx, &keys_now, &organisation)
        .await
        .map_err(refusal)?;
    let mut visible: Vec<ipam::Record> = Vec::new();
    for r in records {
        if reader
            .holds(tx, r.folder(), Capability::Read)
            .await
            .map_err(refusal)?
        {
            visible.push(r);
        }
    }
    let by_id: BTreeMap<&str, &ipam::Record> = visible.iter().map(|r| (r.id.as_str(), r)).collect();
    for idea in ideas
        .iter_mut()
        .filter(|i| i.state == "open" && i.action != Action::Add)
    {
        let now = idea.target.as_deref().and_then(|t| by_id.get(t).copied());
        idea.stale = match now {
            None => true,
            Some(r) => Some(r.version) != idea.target_version,
        };
        if let (Action::Release, Some(r)) = (idea.action, now) {
            idea.uses = ipam::uses_of(&visible, r)
                .into_iter()
                .map(|u| InUse {
                    what: "record",
                    label: u.label,
                    how: u.how.to_string(),
                    detail: u.kind.node_kind().name().to_string(),
                })
                .collect();
        }
    }
    Ok(())
}

/// One idea, for a person who may read it: what `/ideas/devices` needs to name the devices a
/// release would leave behind.
pub async fn readable_idea(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
) -> Result<PlanIdea, AiError> {
    let idea = one(tx, auth, id, false).await?;
    let mut reader = ipam::Reader::new(tx, auth).await.map_err(refusal_person)?;
    if !reader
        .holds(tx, idea.folder.as_deref(), Capability::Read)
        .await
        .map_err(refusal_person)?
    {
        return Err(AiError::NotFound);
    }
    Ok(idea)
}

/// The devices drawn in a design that hold an address inside what a waiting release would
/// remove. `readable` is the designs the person may open: a device in any other is not named.
/// Asked for one card at a time, when it is shown, because finding them reads every device row
/// in the organisation.
pub fn devices_inside(
    idea: &PlanIdea,
    drawn: &[crate::estate::Drawn],
    readable: &BTreeSet<String>,
    design_names: &BTreeMap<String, Option<String>>,
) -> Vec<InUse> {
    let mut out = Vec::new();
    if idea.action != Action::Release || idea.state != "open" {
        return out;
    }
    let Ok(Some(span)) = ipam::span_of(idea.kind, &idea.before) else {
        return out;
    };
    for device in drawn.iter().filter(|d| readable.contains(&d.design)) {
        let held: Vec<&String> = device
            .addresses
            .iter()
            .filter(|a| ipam::span_holds(&span, a))
            .collect();
        if held.is_empty() {
            continue;
        }
        out.push(InUse {
            what: "device",
            label: device.name.clone(),
            how: format!(
                "holds {}",
                held.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            detail: design_names
                .get(&device.design)
                .cloned()
                .flatten()
                .unwrap_or_default(),
        });
    }
    out
}

/// What deciding answers: the idea, and on accept the record made or changed.
pub struct Decided {
    pub idea: PlanIdea,
    pub record: Option<ipam::Record>,
}

/// What the rules said about applying one idea to the plan as it now is.
enum Outcome {
    Applied {
        record: Option<ipam::Record>,
        record_id: String,
        /// The record now covers addresses it did not before (a new one, or a changed network or
        /// range): only then is it checked for overlap. A status or note change is not.
        moved: bool,
    },
    /// The record is gone or has moved on since the AI read it.
    Stale(String),
    /// The plan refused it, in its own words. `candidate` is the record it would have made, for
    /// naming the idea it collides with.
    Refused {
        why: String,
        candidate: Option<(Kind, ipam::Fields)>,
    },
}

/// Sort a store refusal: a fault is an error, anything else is a sentence about this idea.
fn classify(e: IpamError, candidate: Option<(Kind, ipam::Fields)>) -> Result<Outcome, AiError> {
    match e {
        IpamError::Db(e) => Err(AiError::Db(e)),
        IpamError::Corrupt(_) => Err(AiError::Unverifiable(
            "an IP plan record that does not open",
        )),
        IpamError::Authority(e) => Err(AiError::Authority(e)),
        IpamError::NotFound => Ok(Outcome::Stale("the record is gone".into())),
        IpamError::Stale => Ok(Outcome::Stale(
            "the record changed after the AI looked at it".into(),
        )),
        other => Ok(Outcome::Refused {
            why: format!("The IP plan refused it: {other}"),
            candidate,
        }),
    }
}

/// The VLAN groups made by accepted group ideas, by (key, name): what an `idea:NAME` placeholder
/// may become. A group is found only this way, so a name can never reach a group the AI did not
/// itself propose (audit 2026-12-21, finding on placeholders).
async fn accepted_groups(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    key_ids: &[String],
) -> Result<BTreeMap<(String, String), String>, AiError> {
    let rows = tx
        .query(
            &format!(
                "SELECT {COLUMNS} FROM ai_ipam_ideas i \
                 WHERE i.organisation_id = $1 AND i.key_id = ANY($2) AND i.kind = $3 \
                   AND i.state = 'accepted' AND i.record_id IS NOT NULL AND i.action = $4"
            ),
            &[
                &auth.ctx.tenant().to_string(),
                &key_ids,
                &Kind::VlanGroup.token(),
                &Action::Add.token(),
            ],
        )
        .await?;
    let mut keys_at = BTreeMap::new();
    let mut out = BTreeMap::new();
    for row in &rows {
        let g = open_row(tx, auth, &mut keys_at, row).await?;
        if let Some(r) = g.record {
            out.insert((g.key_id, text_of(&g.fields, "name")), r);
        }
    }
    Ok(out)
}

/// Make the idea's change on the plan as it is now, in the person's name, every store check run
/// again. A change or release first checks the record is still at the version the AI read.
async fn apply(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    keys_now: &IpamKeys,
    idea: &PlanIdea,
    groups: &BTreeMap<(String, String), String>,
) -> Result<Outcome, AiError> {
    let organisation = auth.ctx.tenant().to_string();
    if idea.action == Action::Add {
        let mut fields = idea.fields.clone();
        if let Some(named) = group_idea_name(idea.kind, &fields) {
            // The group this VLAN waits for: only the one made by this key's own accepted group
            // idea of that name, never a group found by name (a hidden group could share it).
            match groups.get(&(idea.key_id.clone(), named.clone())) {
                Some(id) => {
                    fields.insert("group".into(), Json::Str(id.clone()));
                }
                None => {
                    return Ok(Outcome::Refused {
                        why: format!(
                            "The VLAN group {named} is not made yet: accept that idea first, or \
                             together with this one"
                        ),
                        candidate: None,
                    })
                }
            }
        }
        return match ipam::create(tx, auth, keys_now, idea.kind, &fields, &ipam::today()).await {
            Ok(made) => Ok(Outcome::Applied {
                record_id: made.id.clone(),
                record: Some(made),
                moved: true,
            }),
            Err(e) => classify(e, Some((idea.kind, fields))),
        };
    }
    let target = idea
        .target
        .as_deref()
        .ok_or(AiError::Unverifiable("an AI idea for the IP plan"))?;
    let current = match ipam::one_record(tx, keys_now, &organisation, target, true).await {
        Ok(r) => r,
        Err(e) => return classify(e, None),
    };
    if Some(current.version) != idea.target_version {
        return Ok(Outcome::Stale(
            "the record changed after the AI looked at it".into(),
        ));
    }
    if idea.action == Action::Change {
        let after = merged(&current.fields, &idea.fields);
        match ipam::update(tx, auth, keys_now, &current.id, current.version, &after).await {
            Ok(r) => Ok(Outcome::Applied {
                record_id: r.id.clone(),
                record: Some(r),
                moved: ipam::span_moved(current.kind, &current.fields, &after),
            }),
            Err(e) => classify(e, Some((current.kind, after))),
        }
    } else {
        match ipam::delete(tx, auth, keys_now, &current.id).await {
            Ok(old) => Ok(Outcome::Applied {
                record_id: old.id,
                record: None,
                moved: false,
            }),
            Err(e) => classify(e, None),
        }
    }
}

/// What the AI's connection and the person's own rules say about deciding an idea, remembered
/// across a batch so each is looked up once.
#[derive(Default)]
struct GateCache {
    second_person: Option<Vec<String>>,
    rules: BTreeMap<(String, Option<String>), Option<&'static str>>,
}

/// Whether the person may decide this idea at all: Read and Draw where it would go, and on
/// accept the connection still live and the second-person rule kept.
async fn gate(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    reader: &mut ipam::Reader<'_>,
    cache: &mut GateCache,
    idea: &PlanIdea,
    accept: bool,
) -> Result<(), AiError> {
    let organisation = auth.ctx.tenant().to_string();
    let me = auth.ctx.actor().to_string();
    if !reader
        .holds(tx, idea.folder.as_deref(), Capability::Read)
        .await
        .map_err(refusal_person)?
    {
        return Err(AiError::NotFound);
    }
    // Deciding changes the plan, or throws away what the AI wrote: Draw, as for a design's ideas.
    if !reader
        .holds(tx, idea.folder.as_deref(), Capability::Draw)
        .await
        .map_err(refusal_person)?
    {
        return Err(AiError::NotAllowed(
            "accepting or dismissing an idea for the IP plan needs Draw where it would go",
        ));
    }
    if !accept {
        return Ok(());
    }
    // A VLAN group is a Steward's to make, so accepting its idea is too.
    if idea.kind == Kind::VlanGroup
        && !reader
            .holds(tx, idea.folder.as_deref(), Capability::Steward)
            .await
            .map_err(refusal_person)?
    {
        return Err(AiError::NotAllowed(
            "a VLAN group is a Steward's to make; ask a Steward to accept this idea",
        ));
    }
    // Today's AI rules, as a design idea is held to them: connection live, AI on, the level and
    // the folder still open to it (audit 2026-12-21, item 4). Asked once per connection and folder
    // in a batch.
    let rules_key = (idea.key_id.clone(), idea.folder.clone());
    if !cache.rules.contains_key(&rules_key) {
        let path = match &idea.folder {
            None => None,
            Some(f) => Some(
                crate::repo::scope_path(tx, &organisation, f)
                    .await?
                    .unwrap_or_default(),
            ),
        };
        let verdict = match ai::plan_rules_now(tx, auth, &idea.key_id, path.as_deref()).await {
            Ok(()) => None,
            Err(AiError::NotAllowed(why)) => Some(why),
            Err(e) => return Err(e),
        };
        cache.rules.insert(rules_key.clone(), verdict);
    }
    if let Some(why) = cache.rules[&rules_key] {
        return Err(AiError::NotAllowed(why));
    }
    if idea.owner == me {
        if cache.second_person.is_none() {
            let policy = ai::read_policy(tx, auth.ring, &organisation, false).await?;
            cache.second_person = Some(policy.second_person_scopes);
        }
        let scopes = cache.second_person.clone().unwrap_or_default();
        // No folder: the whole organisation, so any folder's second-person rule holds.
        let needs_second = match &idea.folder {
            None => !scopes.is_empty(),
            Some(f) => {
                let path = crate::repo::scope_path(tx, &organisation, f)
                    .await?
                    .unwrap_or_default();
                !scopes.is_empty() && covers(&scopes, &path)
            }
        };
        if needs_second {
            return Err(AiError::NotAllowed(
                "this needs a second person: someone other than the key's owner accepts its \
                 ideas",
            ));
        }
    }
    Ok(())
}

/// Accept or dismiss one idea. `if_version` is the version the person read. Accepting makes the
/// change in the person's name with every store check run again (they need what the page needs
/// to make it), and needs the connection to be live still; in a folder that asks for a second
/// person (anywhere, for an idea with no folder), the connection's owner may not accept their
/// own connection's idea. A change or release is refused as stale when its record has moved on
/// since the AI read it. Accepting and dismissing both need Draw on its folder; dismissing seals
/// what the AI wrote over with nothing.
pub async fn decide(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    if_version: i64,
    accept: bool,
) -> Result<Decided, AiError> {
    let organisation = auth.ctx.tenant().to_string();
    let me = auth.ctx.actor().to_string();
    let idea = one(tx, auth, id, true).await?;
    let mut reader = ipam::Reader::new(tx, auth).await.map_err(refusal_person)?;
    let mut cache = GateCache::default();
    gate(tx, auth, &mut reader, &mut cache, &idea, accept).await?;
    if idea.state != "open" || idea.version != if_version {
        return Err(AiError::Conflict {
            version: idea.version,
        });
    }
    let mut record = None;
    if accept {
        let keys_now = IpamKeys::derive(auth.tenant_key, &organisation);
        let groups = accepted_groups(tx, auth, std::slice::from_ref(&idea.key_id)).await?;
        match apply(tx, auth, &keys_now, &idea, &groups).await? {
            Outcome::Applied {
                record: made,
                record_id,
                moved,
            } => {
                // The plan's own store only refuses the same network twice; where a VRF keeps its
                // space unique, ranges and reservations may not share addresses either, however
                // the ideas reached it.
                if let (true, Some(r)) = (moved, &made) {
                    let records = ipam::all_records(tx, &keys_now, &organisation)
                        .await
                        .map_err(refusal_person)?;
                    if let Some(other) = ipam::overlap_of(&records, r) {
                        let named = if reader
                            .holds(tx, other.folder(), Capability::Read)
                            .await
                            .map_err(refusal_person)?
                        {
                            format!(
                                "the {} {}",
                                other.kind.node_kind().name(),
                                ipam::label_of(other)
                            )
                        } else {
                            "another record".to_string()
                        };
                        return Err(AiError::ChangeRefused(format!(
                            "The IP plan would refuse it: it would share addresses with {named} \
                             in a VRF that keeps its space unique"
                        )));
                    }
                }
                tx.execute(
                    "UPDATE ai_ipam_ideas SET state = 'accepted', decided_by = $3, \
                         decided_at = now(), record_id = $4, version = version + 1 \
                     WHERE organisation_id = $1 AND id = $2",
                    &[&organisation, &id, &me, &record_id],
                )
                .await?;
                record = made;
            }
            Outcome::Stale(why) => {
                return Err(AiError::ChangeRefused(format!(
                    "This idea is stale: {why}. Dismiss it; the AI can look again."
                )))
            }
            Outcome::Refused { why, .. } => return Err(AiError::ChangeRefused(why)),
        }
    } else {
        dismiss_row(tx, auth, &idea, &me).await?;
    }
    Ok(Decided {
        idea: one(tx, auth, id, false).await?,
        record,
    })
}

async fn dismiss_row(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    idea: &PlanIdea,
    me: &str,
) -> Result<(), AiError> {
    let (ciphertext, nonce, epoch) = seal(
        tx,
        auth,
        &idea.id,
        &idea.key_id,
        &idea.owner,
        idea.kind,
        idea.action,
        idea.target.as_deref(),
        &body(&ipam::Fields::new(), "", &ipam::Fields::new(), "", ""),
    )
    .await?;
    tx.execute(
        "UPDATE ai_ipam_ideas SET state = 'dismissed', decided_by = $3, decided_at = now(), \
             version = version + 1, ciphertext = $4, nonce = $5, key_epoch = $6 \
         WHERE organisation_id = $1 AND id = $2",
        &[
            &auth.ctx.tenant().to_string(),
            &idea.id,
            &me,
            &ciphertext,
            &nonce.to_vec(),
            &epoch,
        ],
    )
    .await?;
    Ok(())
}

/// Dismiss several ideas at once, all or nothing, in the person's name. Each must be one the
/// person may decide, still waiting and at the version they read; an out-of-date idea can be
/// dismissed like any other. Without `confirm` nothing is done: the report says what would be.
pub async fn dismiss_many(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    asked: &[(String, i64)],
    confirm: bool,
) -> Result<BatchReport, AiError> {
    if asked.is_empty() {
        return Err(AiError::Malformed("pick at least one idea"));
    }
    if asked.len() > MAX_BATCH {
        return Err(AiError::Malformed(
            "a batch takes at most 50 ideas; dismiss the rest in the next one",
        ));
    }
    let mut seen = BTreeSet::new();
    if !asked.iter().all(|(id, _)| seen.insert(id.as_str())) {
        return Err(AiError::Malformed("an idea is in the batch twice"));
    }
    let me = auth.ctx.actor().to_string();
    let ids: Vec<String> = asked.iter().map(|(i, _)| i.clone()).collect();
    let found = many(tx, auth, &ids, true).await?;
    let by_id: BTreeMap<&str, &PlanIdea> = found.iter().map(|i| (i.id.as_str(), i)).collect();
    let mut reader = ipam::Reader::new(tx, auth).await.map_err(refusal_person)?;
    let mut cache = GateCache::default();
    let mut items = Vec::with_capacity(asked.len());
    let mut live: Vec<&PlanIdea> = Vec::new();
    for (id, version) in asked {
        let mut item = BatchItem {
            id: id.clone(),
            state: BatchState::Ok,
            why: String::new(),
            clashes_with: Vec::new(),
        };
        match by_id.get(id.as_str()) {
            None => {
                item.state = BatchState::Refused;
                item.why = "no such idea".into();
            }
            Some(idea) => match gate(tx, auth, &mut reader, &mut cache, idea, false).await {
                Err(AiError::NotFound) => {
                    item.state = BatchState::Refused;
                    item.why = "no such idea".into();
                }
                Err(AiError::NotAllowed(why)) => {
                    item.state = BatchState::Refused;
                    item.why = why.into();
                }
                Err(e) => return Err(e),
                Ok(()) if idea.state != "open" || idea.version != *version => {
                    item.state = BatchState::Changed;
                    item.why = "it was decided or changed since you read it".into();
                }
                Ok(()) => live.push(idea),
            },
        }
        items.push(item);
    }
    let all_ok = items.iter().all(|i| i.state == BatchState::Ok);
    let applied = all_ok && confirm;
    if applied {
        for idea in &live {
            dismiss_row(tx, auth, idea, &me).await?;
        }
    }
    let ideas = if applied {
        many(tx, auth, &ids, false).await?
    } else {
        Vec::new()
    };
    Ok(BatchReport {
        applied,
        items,
        ideas,
    })
}

/// How one idea in a batch fares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchState {
    /// It applies, on the plan as the ones before it leave it.
    Ok,
    /// Its record is gone or has moved on since the AI read it.
    Stale,
    /// The plan, or a rule about who may decide it, refuses it.
    Refused,
    /// It conflicts with another idea in the same batch (the other ideas are named).
    Clash,
    /// It was decided, or changed, since the person read it.
    Changed,
}

impl BatchState {
    pub fn token(self) -> &'static str {
        match self {
            BatchState::Ok => "ok",
            BatchState::Stale => "stale",
            BatchState::Refused => "refused",
            BatchState::Clash => "clash",
            BatchState::Changed => "changed",
        }
    }
}

/// One idea's line in a batch report.
#[derive(Clone, Debug)]
pub struct BatchItem {
    pub id: String,
    pub state: BatchState,
    /// The sentence behind a state other than ok.
    pub why: String,
    /// The other ideas in the batch it clashes with.
    pub clashes_with: Vec<String>,
}

/// What a batch accept answers. Nothing is applied unless every idea is ok and the person
/// confirmed.
pub struct BatchReport {
    pub applied: bool,
    /// One line per idea asked for, in the order asked.
    pub items: Vec<BatchItem>,
    /// The ideas as they now are, once applied.
    pub ideas: Vec<PlanIdea>,
}

impl BatchReport {
    pub fn all_ok(&self) -> bool {
        self.items.iter().all(|i| i.state == BatchState::Ok)
    }

    pub fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        m.insert("applied".into(), Json::Bool(self.applied));
        m.insert("ok".into(), Json::Bool(self.all_ok()));
        m.insert(
            "items".into(),
            Json::Arr(
                self.items
                    .iter()
                    .map(|i| {
                        let mut o = BTreeMap::new();
                        o.insert("id".into(), Json::Str(i.id.clone()));
                        o.insert("state".into(), Json::Str(i.state.token().into()));
                        o.insert("why".into(), Json::Str(i.why.clone()));
                        o.insert(
                            "clashesWith".into(),
                            Json::Arr(i.clashes_with.iter().cloned().map(Json::Str).collect()),
                        );
                        Json::Obj(o)
                    })
                    .collect(),
            ),
        );
        m.insert(
            "ideas".into(),
            Json::Arr(self.ideas.iter().map(PlanIdea::to_json).collect()),
        );
        Json::Obj(m)
    }
}

/// The order a batch applies in: VLAN groups first (the VLANs sent with them need them), then a
/// change that clears a reference (it unlinks what a
/// release then frees), then releases (they free space), then the other changes, then adds
/// (which may need that space), each oldest first. The same order whether it is a preview or the
/// real thing, so the preview says what the real one will do.
fn order_key(idea: &PlanIdea) -> (u8, i64, String) {
    let unlinks = idea.action == Action::Change
        && [
            "vrf",
            "group",
            "range",
            "parent",
            "nat_outside",
            "import_targets",
            "export_targets",
        ]
        .iter()
        .any(|f| ipam::clears(&idea.fields, f));
    // A VLAN group an idea makes goes before everything, so the VLANs sent with it find it.
    let rank = match (idea.action, unlinks) {
        (Action::Add, _) if idea.kind == Kind::VlanGroup => 0,
        (Action::Change, true) => 1,
        (Action::Release, _) => 2,
        (Action::Change, false) => 3,
        (Action::Add, _) => 4,
    };
    (rank, idea.created_unix, idea.id.clone())
}

fn set(
    items: &mut [BatchItem],
    index: &BTreeMap<String, usize>,
    id: &str,
    state: BatchState,
    why: &str,
) {
    if let Some(&at) = index.get(id) {
        items[at].state = state;
        items[at].why = why.to_string();
    }
}

fn clash_with(items: &mut [BatchItem], index: &BTreeMap<String, usize>, id: &str, with: &str) {
    if let Some(&at) = index.get(id) {
        items[at].state = BatchState::Clash;
        if !items[at].clashes_with.iter().any(|c| c == with) {
            items[at].clashes_with.push(with.to_string());
        }
    }
}

/// Accept several ideas at once, all or nothing.
///
/// Every idea is checked as one is accepted alone (Draw where it goes, the connection live, the
/// second-person rule, the record still at the version the AI read) and then applied in turn
/// inside one transaction, each as its own entry in the person's history, so the plan is checked
/// against what the ones before it leave. If any idea fails, none is applied: the report names
/// each failure and, when the cause is another idea in the batch, which ideas clash. What counts
/// as a clash is exactly: two ideas about one record; a network the store refuses because an
/// earlier idea in the batch made it; and, once every idea has applied, two ranges or two
/// reservations sharing addresses in a VRF that keeps its space unique, or one that shares
/// addresses with a record already in the plan ([`ipam::overlaps`]). Nothing else is checked: the
/// plan allows prefixes to nest and ranges to cross prefixes. `confirm: false` runs all of it and
/// rolls it back: the preview a person reads before confirming. The cost of a batch is the same
/// whether it succeeds or not: each idea is applied once, in one pass, plus one read of the plan
/// to check the result for overlaps. Ideas are read in one query and marked decided in one
/// statement; each idea's own store work reads the plan to check it, so a batch is bounded by
/// [`MAX_BATCH`].
pub async fn decide_many(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    asked: &[(String, i64)],
    confirm: bool,
) -> Result<BatchReport, AiError> {
    if asked.is_empty() {
        return Err(AiError::Malformed("pick at least one idea"));
    }
    if asked.len() > MAX_BATCH {
        return Err(AiError::Malformed(
            "a batch takes at most 50 ideas; accept the rest in the next one",
        ));
    }
    let mut seen = BTreeSet::new();
    if !asked.iter().all(|(id, _)| seen.insert(id.as_str())) {
        return Err(AiError::Malformed("an idea is in the batch twice"));
    }
    let organisation = auth.ctx.tenant().to_string();
    let me = auth.ctx.actor().to_string();
    let ids: Vec<String> = asked.iter().map(|(i, _)| i.clone()).collect();
    let found = many(tx, auth, &ids, true).await?;
    let by_id: BTreeMap<&str, &PlanIdea> = found.iter().map(|i| (i.id.as_str(), i)).collect();
    let mut reader = ipam::Reader::new(tx, auth).await.map_err(refusal_person)?;
    let mut cache = GateCache::default();

    let mut items: Vec<BatchItem> = Vec::with_capacity(asked.len());
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    let mut live: Vec<&PlanIdea> = Vec::new();
    for (at, (id, version)) in asked.iter().enumerate() {
        index.insert(id.clone(), at);
        let mut item = BatchItem {
            id: id.clone(),
            state: BatchState::Ok,
            why: String::new(),
            clashes_with: Vec::new(),
        };
        // Whether the person may see and decide the idea comes first, so an idea they may not
        // read answers as one that is not there, whatever state it is in.
        match by_id.get(id.as_str()) {
            None => {
                item.state = BatchState::Refused;
                item.why = "no such idea".into();
            }
            Some(idea) => match gate(tx, auth, &mut reader, &mut cache, idea, false).await {
                Err(AiError::NotFound) => {
                    item.state = BatchState::Refused;
                    item.why = "no such idea".into();
                }
                Err(AiError::NotAllowed(why)) => {
                    item.state = BatchState::Refused;
                    item.why = why.into();
                }
                Err(e) => return Err(e),
                Ok(()) if idea.state != "open" || idea.version != *version => {
                    item.state = BatchState::Changed;
                    item.why = "it was decided or changed since you read it".into();
                }
                Ok(()) => match gate(tx, auth, &mut reader, &mut cache, idea, true).await {
                    Ok(()) => live.push(idea),
                    Err(AiError::NotAllowed(why)) => {
                        item.state = BatchState::Refused;
                        item.why = why.into();
                    }
                    Err(e) => return Err(e),
                },
            },
        }
        items.push(item);
    }

    // Two ideas about one record cannot both be what the person agreed to.
    let mut by_target: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for idea in &live {
        if let Some(t) = &idea.target {
            by_target.entry(t).or_default().push(&idea.id);
        }
    }
    let mut doubled: BTreeSet<String> = BTreeSet::new();
    for group in by_target.values().filter(|g| g.len() > 1) {
        for id in group {
            for other in group.iter().filter(|o| *o != id) {
                clash_with(&mut items, &index, id, other);
            }
            if let Some(&at) = index.get(*id) {
                items[at].why = "both are about the same record".into();
            }
            doubled.insert(id.to_string());
        }
    }
    live.retain(|i| !doubled.contains(&i.id));
    live.sort_by_key(|i| order_key(i));

    let keys_now = IpamKeys::derive(auth.tenant_key, &organisation);
    tx.batch_execute("SAVEPOINT ai_ipam_batch").await?;
    // The idea each record made or changed belongs to, and what it left there, in the order applied.
    let mut made: Vec<(String, String)> = Vec::new();
    let mut left: Vec<(String, ipam::Record)> = Vec::new();
    let mut moved_ids: BTreeSet<String> = BTreeSet::new();
    let key_ids: Vec<String> = live
        .iter()
        .map(|i| i.key_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut groups = accepted_groups(tx, auth, &key_ids).await?;
    for idea in &live {
        tx.batch_execute("SAVEPOINT ai_ipam_batch_one").await?;
        match apply(tx, auth, &keys_now, idea, &groups).await? {
            Outcome::Applied {
                record_id,
                record,
                moved,
            } => {
                tx.batch_execute("RELEASE SAVEPOINT ai_ipam_batch_one")
                    .await?;
                if let Some(r) = record {
                    if moved {
                        moved_ids.insert(r.id.clone());
                    }
                    left.push((idea.id.clone(), r));
                }
                if idea.kind == Kind::VlanGroup && idea.action == Action::Add {
                    groups.insert(
                        (idea.key_id.clone(), text_of(&idea.fields, "name")),
                        record_id.clone(),
                    );
                }
                made.push((idea.id.clone(), record_id));
            }
            Outcome::Stale(why) => {
                tx.batch_execute("ROLLBACK TO SAVEPOINT ai_ipam_batch_one")
                    .await?;
                tx.batch_execute("RELEASE SAVEPOINT ai_ipam_batch_one")
                    .await?;
                set(&mut items, &index, &idea.id, BatchState::Stale, &why);
            }
            Outcome::Refused { why, candidate } => {
                tx.batch_execute("ROLLBACK TO SAVEPOINT ai_ipam_batch_one")
                    .await?;
                tx.batch_execute("RELEASE SAVEPOINT ai_ipam_batch_one")
                    .await?;
                // The same network made by an idea that applied before it in this batch: name it.
                let space = candidate
                    .as_ref()
                    .and_then(|(k, f)| ipam::space_text(*k, f).ok().flatten());
                let earlier: Vec<&str> = match &space {
                    Some(sp) => left
                        .iter()
                        .filter(|(_, r)| {
                            ipam::space_text(r.kind, &r.fields).ok().flatten().as_ref() == Some(sp)
                        })
                        .map(|(i, _)| i.as_str())
                        .collect(),
                    None => Vec::new(),
                };
                if earlier.is_empty() {
                    set(&mut items, &index, &idea.id, BatchState::Refused, &why);
                } else {
                    for other in earlier {
                        clash_with(&mut items, &index, &idea.id, other);
                        clash_with(&mut items, &index, other, &idea.id);
                    }
                    set(
                        &mut items,
                        &index,
                        &idea.id,
                        BatchState::Clash,
                        "it makes a network another idea in this batch makes",
                    );
                }
            }
        }
    }
    // What the batch leaves must not put two ranges or reservations on the same addresses where
    // the plan keeps space unique. Checked once, over the plan as the batch leaves it.
    let touched: BTreeMap<String, String> = left
        .iter()
        .filter(|(_, r)| moved_ids.contains(&r.id))
        .map(|(idea, r)| (r.id.clone(), idea.clone()))
        .collect();
    if !touched.is_empty() && items.iter().all(|i| i.state == BatchState::Ok) {
        let records = ipam::all_records(tx, &keys_now, &organisation)
            .await
            .map_err(refusal_person)?;
        let touched_ids: BTreeSet<String> = touched.keys().cloned().collect();
        for (mine, other) in ipam::overlaps(&records, &touched_ids) {
            let Some(idea_a) = touched.get(&mine) else {
                continue;
            };
            if let Some(idea_b) = touched.get(&other) {
                clash_with(&mut items, &index, idea_a, idea_b);
                clash_with(&mut items, &index, idea_b, idea_a);
                for id in [idea_a, idea_b] {
                    set(
                        &mut items,
                        &index,
                        id,
                        BatchState::Clash,
                        "its addresses overlap another idea's in a VRF that keeps its space unique",
                    );
                }
            } else {
                let mut named = "another record".to_string();
                if let Some(r) = records.iter().find(|r| r.id == other) {
                    if reader
                        .holds(tx, r.folder(), Capability::Read)
                        .await
                        .map_err(refusal_person)?
                    {
                        named = format!("the {} {}", r.kind.node_kind().name(), ipam::label_of(r));
                    }
                }
                set(
                    &mut items,
                    &index,
                    idea_a,
                    BatchState::Refused,
                    &format!(
                        "its addresses overlap {named} already in the plan, in a VRF that keeps \
                         its space unique"
                    ),
                );
            }
        }
    }
    let all_ok = items.iter().all(|i| i.state == BatchState::Ok);
    let applied = all_ok && confirm;
    if applied {
        let idea_ids: Vec<String> = made.iter().map(|(i, _)| i.clone()).collect();
        let record_ids: Vec<String> = made.iter().map(|(_, r)| r.clone()).collect();
        tx.execute(
            "UPDATE ai_ipam_ideas SET state = 'accepted', decided_by = $2, decided_at = now(), \
                 record_id = u.record_id, version = version + 1 \
             FROM unnest($3::text[], $4::text[]) AS u(idea_id, record_id) \
             WHERE ai_ipam_ideas.organisation_id = $1 AND ai_ipam_ideas.id = u.idea_id",
            &[&organisation, &me, &idea_ids, &record_ids],
        )
        .await?;
        tx.batch_execute("RELEASE SAVEPOINT ai_ipam_batch").await?;
    } else {
        tx.batch_execute("ROLLBACK TO SAVEPOINT ai_ipam_batch")
            .await?;
        tx.batch_execute("RELEASE SAVEPOINT ai_ipam_batch").await?;
    }

    let ideas = if applied {
        many(tx, auth, &ids, false).await?
    } else {
        Vec::new()
    };
    Ok(BatchReport {
        applied,
        items,
        ideas,
    })
}

/// A store refusal, as the person deciding is told it.
fn refusal_person(e: IpamError) -> AiError {
    match e {
        IpamError::Db(e) => AiError::Db(e),
        IpamError::Corrupt(_) => AiError::Unverifiable("an IP plan record that does not open"),
        IpamError::Authority(e) => AiError::Authority(e),
        other => AiError::ChangeRefused(format!("The IP plan refused it: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiers(notes: bool) -> BTreeSet<Tier> {
        let mut t: BTreeSet<Tier> = [Tier::Layout, Tier::Addresses].into_iter().collect();
        if notes {
            t.insert(Tier::Notes);
        }
        t
    }

    #[test]
    fn a_prefix_idea_reads_and_a_vrf_is_a_stewards() {
        let Ok(ok) = read_asked(
            br#"{"kind":"IpamPrefix","fields":{"prefix":"10.0.30.0/24","status":"active"},"why":"the new lab"}"#,
            &tiers(false),
        ) else {
            panic!("reads")
        };
        assert_eq!(ok.kind, Some(Kind::Prefix));
        assert_eq!(ok.why, "the new lab");
        let Ok(by_token) = read_asked(br#"{"kind":"vlan","fields":{"vid":30}}"#, &tiers(false))
        else {
            panic!("reads")
        };
        assert_eq!(by_token.fields.get("vid"), Some(&Json::Str("30".into())));
        for steward in ["IpamVrf", "IpamAsnRange", "IpamAggregate"] {
            let body = format!(r#"{{"kind":"{steward}","fields":{{"name":"x"}}}}"#);
            assert!(matches!(
                read_asked(body.as_bytes(), &tiers(true)),
                Err(AiError::Malformed(_))
            ));
        }
    }

    #[test]
    fn a_vlan_group_is_read_as_an_add_and_named_by_a_vlan_as_an_idea() {
        let Ok(group) = read_asked(
            br#"{"kind":"IpamVlanGroup","fields":{"name":"Bnuuy","vid_ranges":["10-50"]}}"#,
            &tiers(false),
        ) else {
            panic!("a group idea reads")
        };
        assert_eq!(group.kind, Some(Kind::VlanGroup));
        // The placeholder group a VLAN names is not mistaken for a secret, and reads as a name.
        let Ok(vlan) = read_asked(
            br#"{"kind":"IpamVlan","fields":{"group":"idea:Bnuuy","vid":10,"name":"Personal","status":"active"}}"#,
            &tiers(false),
        ) else {
            panic!("a VLAN naming a group idea reads")
        };
        assert_eq!(
            group_idea_name(Kind::Vlan, &vlan.fields).as_deref(),
            Some("Bnuuy")
        );
        assert_eq!(group_idea_name(Kind::Prefix, &vlan.fields), None);
    }

    #[test]
    fn a_holder_is_never_sent_and_a_note_needs_the_notes_level() {
        let holder =
            br#"{"kind":"IpamReservation","fields":{"network":"10.0.30.0/28","holder":"acct"}}"#;
        assert!(matches!(
            read_asked(holder, &tiers(true)),
            Err(AiError::NotAllowed(_))
        ));
        let note = br#"{"kind":"IpamPrefix","fields":{"prefix":"10.0.30.0/24","note":"lab"}}"#;
        assert!(matches!(
            read_asked(note, &tiers(false)),
            Err(AiError::NotAllowed(_))
        ));
        assert!(read_asked(note, &tiers(true)).is_ok());
    }

    #[test]
    fn an_idea_carrying_a_secret_is_refused_whole() {
        // A real device's SNMP community, short as devices take them (rule 2).
        let secret = br#"{"kind":"IpamPrefix","fields":{"prefix":"10.0.30.0/24","role":"snmp-server community s3cr3tR0 RO"}}"#;
        assert!(matches!(
            read_asked(secret, &tiers(true)),
            Err(AiError::LooksSecret)
        ));
        let in_why = br#"{"kind":"IpamPrefix","fields":{"prefix":"10.0.30.0/24"},"why":"enable secret 5 $1$mERr$hx5rVt7rPNoS4wqbXKX7m0"}"#;
        assert!(matches!(
            read_asked(in_why, &tiers(true)),
            Err(AiError::LooksSecret)
        ));
    }

    #[test]
    fn anything_else_in_the_body_is_refused() {
        let extra = br#"{"kind":"IpamPrefix","fields":{"prefix":"10.0.30.0/24"},"apply":true}"#;
        assert!(matches!(
            read_asked(extra, &tiers(false)),
            Err(AiError::Malformed(_))
        ));
        let empty = br#"{"kind":"IpamPrefix","fields":{}}"#;
        assert!(matches!(
            read_asked(empty, &tiers(false)),
            Err(AiError::Malformed(_))
        ));
    }

    #[test]
    fn the_suggestable_kinds_are_on_the_reading_list() {
        for k in SUGGESTABLE {
            assert!(crate::ai_reading::IP_PLAN_KINDS.contains(&k.node_kind()));
            // A VLAN group is the one Steward kind an AI may send, and add only.
            let want = if ADD_ONLY.contains(&k) {
                Capability::Steward
            } else {
                Capability::Draw
            };
            assert_eq!(k.to_change(), want, "{k:?}");
        }
    }

    #[test]
    fn a_change_or_release_names_its_record_and_an_add_names_none() {
        let id = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
        let change = format!(
            r#"{{"action":"change","record":"{id}","version":3,"fields":{{"role":"wired","vlan":null}}}}"#
        );
        let Ok(ok) = read_asked(change.as_bytes(), &tiers(false)) else {
            panic!("reads")
        };
        assert_eq!(
            (ok.action, ok.version, ok.kind),
            (Action::Change, Some(3), None)
        );
        assert_eq!(ok.fields.get("vlan"), Some(&Json::Null));
        let release = format!(
            r#"{{"action":"release","record":"{id}","version":2,"why":"unused","group":"split"}}"#
        );
        let Ok(ok) = read_asked(release.as_bytes(), &tiers(false)) else {
            panic!("reads")
        };
        assert_eq!((ok.action, ok.group.as_str()), (Action::Release, "split"));
        for bad in [
            // a change with no record, a release with fields, an add that names a record
            r#"{"action":"change","fields":{"role":"x"}}"#.to_string(),
            format!(r#"{{"action":"release","record":"{id}","fields":{{"role":"x"}}}}"#),
            format!(
                r#"{{"kind":"IpamPrefix","record":"{id}","fields":{{"prefix":"10.0.0.0/24"}}}}"#
            ),
            format!(r#"{{"action":"change","record":"{id}","fields":{{}}}}"#),
            format!(r#"{{"action":"erase","record":"{id}"}}"#),
            r#"{"action":"change","record":"short","version":1,"fields":{"role":"x"}}"#.to_string(),
            // a change or release with no version is refused: it must say what it was made against
            format!(r#"{{"action":"change","record":"{id}","fields":{{"role":"x"}}}}"#),
            format!(r#"{{"action":"release","record":"{id}"}}"#),
        ] {
            assert!(
                matches!(
                    read_asked(bad.as_bytes(), &tiers(false)),
                    Err(AiError::Malformed(_))
                ),
                "{bad}"
            );
        }
        // A folder move, a holder, a note without the notes level and a secret are refused on
        // a change as on an add.
        let moved = format!(
            r#"{{"action":"change","record":"{id}","version":1,"fields":{{"folder":"x"}}}}"#
        );
        assert!(matches!(
            read_asked(moved.as_bytes(), &tiers(true)),
            Err(AiError::NotAllowed(_))
        ));
        let key = format!(
            r#"{{"action":"change","record":"{id}","version":1,"fields":{{"allocation_key":"x"}}}}"#
        );
        assert!(matches!(
            read_asked(key.as_bytes(), &tiers(true)),
            Err(AiError::NotAllowed(_))
        ));
        let note = format!(
            r#"{{"action":"change","record":"{id}","version":1,"fields":{{"note":"hi"}}}}"#
        );
        assert!(matches!(
            read_asked(note.as_bytes(), &tiers(false)),
            Err(AiError::NotAllowed(_))
        ));
        let secret = format!(
            r#"{{"action":"change","record":"{id}","version":1,"fields":{{"role":"snmp-server community s3cr3tR0 RO"}}}}"#
        );
        assert!(matches!(
            read_asked(secret.as_bytes(), &tiers(true)),
            Err(AiError::LooksSecret)
        ));
    }

    #[test]
    fn a_change_sets_fields_over_the_record_and_null_clears_one() {
        let mut current = ipam::Fields::new();
        current.insert("role".into(), Json::Str("staff".into()));
        current.insert("vlan".into(), Json::Str("20".into()));
        let mut set = ipam::Fields::new();
        set.insert("role".into(), Json::Str("wired".into()));
        set.insert("vlan".into(), Json::Null);
        let after = merged(&current, &set);
        assert_eq!(after.get("role"), Some(&Json::Str("wired".into())));
        assert!(!after.contains_key("vlan"));
    }

    #[test]
    fn a_batch_applies_releases_then_changes_then_adds() {
        let mk = |action, id: &str, at| PlanIdea {
            id: id.into(),
            key_id: String::new(),
            owner: String::new(),
            owner_name: String::new(),
            kind: Kind::Prefix,
            action,
            target: None,
            target_version: None,
            folder: None,
            fields: ipam::Fields::new(),
            before: ipam::Fields::new(),
            group: String::new(),
            label: String::new(),
            why: String::new(),
            state: "open".into(),
            decided_by: None,
            record: None,
            version: 1,
            created_unix: at,
            decided_unix: None,
            stale: false,
            uses: Vec::new(),
            needs_steward: false,
        };
        let mut ideas = [
            mk(Action::Add, "a", 1),
            mk(Action::Change, "c", 2),
            mk(Action::Release, "r", 3),
            mk(Action::Add, "b", 0),
        ];
        ideas.sort_by_key(order_key);
        let order: Vec<&str> = ideas.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(order, vec!["r", "c", "b", "a"]);
    }
}
