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
//!   (VRFs, VLAN groups, ASN ranges): prefixes, ranges, addresses, reservations, VLANs and ASNs;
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

/// The kinds an AI may suggest: what Draw plans. VRFs, VLAN groups and ASN ranges are a
/// Steward's to make.
pub const SUGGESTABLE: [Kind; 6] = [
    Kind::Prefix,
    Kind::Range,
    Kind::Address,
    Kind::Reservation,
    Kind::Vlan,
    Kind::Asn,
];

/// Fields an AI never fills: who holds a reservation is the person who accepts it.
const NEVER_SENT: [&str; 2] = ["holder", "work"];

/// Fields that are words a person would write: sent only with the notes level.
const NOTES_ONLY: [&str; 2] = ["note", "reason"];

const AAD_AI_IPAM_IDEA: &[u8] = b"fathom/ai/ipam-idea/v1";

/// One idea for the IP plan, opened.
#[derive(Clone, Debug)]
pub struct PlanIdea {
    pub id: String,
    pub key_id: String,
    pub owner: String,
    pub owner_name: String,
    pub kind: Kind,
    pub folder: Option<String>,
    pub fields: ipam::Fields,
    pub why: String,
    pub state: String,
    pub decided_by: Option<String>,
    pub record: Option<String>,
    pub version: i64,
    pub created_unix: i64,
    pub decided_unix: Option<i64>,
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
        m.insert(
            "folder".into(),
            self.folder.clone().map_or(Json::Null, Json::Str),
        );
        m.insert("fields".into(), Json::Obj(self.fields.clone()));
        m.insert("why".into(), Json::Str(self.why.clone()));
        m.insert("state".into(), Json::Str(self.state.clone()));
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
     IpamVlan or IpamAsn; VRFs, VLAN groups and ASN ranges are a Steward's to make";

/// A number as the store spells it: the store keeps every scalar as its canonical text, and an
/// AI writes a VLAN ID or an ASN as a number (MOD-5). The store's parser still checks it.
fn as_store_takes(value: Json) -> Json {
    match value {
        Json::Int(n) => Json::Str(n.to_string()),
        Json::Arr(items) => Json::Arr(items.into_iter().map(as_store_takes).collect()),
        other => other,
    }
}

/// What an AI sent, checked for shape: `{kind, fields, why?}`.
pub struct Asked {
    pub kind: Kind,
    pub fields: ipam::Fields,
    pub why: String,
}

/// Read the body an AI sent. Refuses anything else in it, a kind it may not suggest, a field it
/// may not fill at `tiers`, and any text that reads as a secret.
pub fn read_asked(body: &[u8], tiers: &BTreeSet<Tier>) -> Result<Asked, AiError> {
    let Ok(Json::Obj(mut m)) = crate::json_in::parse(body) else {
        return Err(AiError::Malformed("the body is one JSON object"));
    };
    let kind = match m.remove("kind") {
        Some(Json::Str(k)) => kind_of(&k).ok_or(AiError::Malformed(KIND_WORDS))?,
        _ => return Err(AiError::Malformed(KIND_WORDS)),
    };
    let fields = match m.remove("fields") {
        Some(Json::Obj(f)) if !f.is_empty() => f
            .into_iter()
            .map(|(name, value)| (name, as_store_takes(value)))
            .collect::<ipam::Fields>(),
        _ => {
            return Err(AiError::Malformed(
                "fields is an object of field name to value, as read_ip_plan shows them",
            ))
        }
    };
    let why = match m.remove("why") {
        None | Some(Json::Null) => String::new(),
        Some(Json::Str(w)) => crate::ai::clean_line(&w, 1000, true)?,
        Some(_) => return Err(AiError::Malformed("why is text up to 1000 characters")),
    };
    if !m.is_empty() {
        return Err(AiError::Malformed(
            "an idea for the IP plan takes kind, fields and why, nothing else",
        ));
    }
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
    Ok(Asked { kind, fields, why })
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
        other => AiError::ChangeRefused(format!("The IP plan would refuse it: {other}")),
    }
}

/// Make the record inside a savepoint and roll it back: the store's own refusals, now.
async fn try_it(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    keys: &IpamKeys,
    kind: Kind,
    fields: &ipam::Fields,
) -> Result<(), IpamError> {
    tx.batch_execute("SAVEPOINT ai_ipam_idea_try").await?;
    let tried = ipam::create(tx, auth, keys, kind, fields, &ipam::today()).await;
    tx.batch_execute("ROLLBACK TO SAVEPOINT ai_ipam_idea_try")
        .await?;
    tried.map(|_| ())
}

fn idea_aad(tenant: &str, id: &str, key_id: &str, owner: &str, kind: Kind, epoch: i32) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(&mut a, AAD_AI_IPAM_IDEA);
    for part in [tenant, id, key_id, owner, kind.token(), &epoch.to_string()] {
        crypto::lp(&mut a, part.as_bytes());
    }
    a
}

fn body(fields: &ipam::Fields, why: &str) -> Vec<u8> {
    let mut m = BTreeMap::new();
    m.insert("fields".to_string(), Json::Obj(fields.clone()));
    m.insert("why".to_string(), Json::Str(why.to_string()));
    Json::Obj(m).to_canonical_bytes()
}

async fn seal(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    key_id: &str,
    owner: &str,
    kind: Kind,
    plain: &[u8],
) -> Result<(Vec<u8>, [u8; crypto::NONCE_LEN], i32), AiError> {
    let tenant = auth.ctx.tenant().to_string();
    let key = keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?;
    let nonce = crypto::random_nonce()?;
    let ciphertext = crypto::seal(
        &key.key,
        &nonce,
        plain,
        &idea_aad(&tenant, id, key_id, owner, kind, key.epoch),
    )?;
    keys::count_write_under_org_content_key(tx, &tenant, key.epoch).await?;
    Ok((ciphertext, nonce, key.epoch))
}

const COLUMNS: &str = "i.id, i.key_id, i.owner, i.kind, i.folder_id, i.state, i.decided_by, \
     i.record_id, i.version, i.ciphertext, i.nonce, i.key_epoch, \
     extract(epoch FROM i.created_at)::bigint, extract(epoch FROM i.decided_at)::bigint, \
     coalesce((SELECT a.display_name FROM accounts a WHERE a.id = i.owner), '')";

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
        ),
    )
    .map_err(|_| corrupt())?;
    let (fields, why) = match Json::parse_canonical(&plain) {
        Ok(Json::Obj(mut m)) => match (m.remove("fields"), m.remove("why")) {
            (Some(Json::Obj(f)), Some(Json::Str(w))) => (f, w),
            _ => return Err(corrupt()),
        },
        _ => return Err(corrupt()),
    };
    Ok(PlanIdea {
        id,
        key_id,
        owner,
        owner_name: row.get(14),
        kind,
        folder: row.get(4),
        fields,
        why,
        state: row.get(5),
        decided_by: row.get(6),
        record: row.get(7),
        version: row.get(8),
        created_unix: row.get(12),
        decided_unix: row.get(13),
    })
}

/// `POST /ai/v1/ip-plan/ideas`: one record an AI thinks belongs in the plan. Checked now, kept
/// for a person to accept.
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
    // Adding to the plan is a change a person accepts, as a design change is: the connection
    // must be at `propose` for editing the design, at every level (`ai_work`).
    if session.levels.get(Work::Design) < Level::Propose {
        return Err(AiError::NotAllowed(
            "this connection may not propose changes, and an idea for the IP plan is one; \
             tell the person what to add instead",
        ));
    }
    let Asked { kind, fields, why } = read_asked(body_bytes, &tiers)?;
    let organisation = auth.ctx.tenant().to_string();
    let folder = match fields.get("folder") {
        None | Some(Json::Null) => None,
        Some(Json::Str(f)) => Some(f.clone()),
        Some(_) => return Err(AiError::Malformed("folder is a folder id")),
    };
    match &folder {
        None if !session.key.scopes.is_empty() => {
            return Err(AiError::NotAllowed(
                "this connection reaches only some folders, so its idea names one of them as \
                 folder",
            ))
        }
        // A record with no folder belongs to the whole organisation, so it follows the strictest
        // rule in force in any folder (director, 12 Dec 2026).
        None if !session.policy.ideas_only_scopes.is_empty() => {
            return Err(AiError::NotAllowed(
                "some folders here take ideas only, so an idea for the whole organisation is \
                 steps only too; name a folder, or tell the person what to add",
            ))
        }
        None => {}
        Some(f) => {
            let path = crate::repo::scope_path(tx, &organisation, f).await?.ok_or(
                AiError::ChangeRefused(
                    "The IP plan would refuse it: folder names no folder in this organisation"
                        .into(),
                ),
            )?;
            if !covers(&session.key.scopes, &path) {
                return Err(AiError::NotAllowed(
                    "that folder is outside the folders this connection reaches",
                ));
            }
            if session.policy.ideas_only(&path) {
                return Err(AiError::NotAllowed(
                    "in this folder an AI may send steps but not propose changes",
                ));
            }
        }
    }
    let keys_now = IpamKeys::derive(&session.tenant_key, &organisation);
    try_it(tx, auth, &keys_now, kind, &fields)
        .await
        .map_err(refusal)?;

    // The connection's limits, over its ideas for the plan, under the same lock as its design
    // ideas take.
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext($1))",
        &[&format!("ai_proposals:{}", session.key.id)],
    )
    .await?;
    let counts = tx
        .query_one(
            "SELECT count(*) FILTER (WHERE key_id = $2 AND created_at > now() - interval '1 minute'), \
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
    if day >= per_day {
        return Err(AiError::LimitReached(format!(
            "this connection sent {per_day} ideas for the IP plan today; try again tomorrow"
        )));
    }
    if open >= MAX_OPEN {
        return Err(AiError::NotAllowed(
            "this organisation has 100 AI ideas for the IP plan waiting; they need deciding first",
        ));
    }

    let id = crate::ids::new_ulid().to_string();
    let owner = auth.ctx.actor().to_string();
    let (ciphertext, nonce, epoch) = seal(
        tx,
        auth,
        &id,
        &session.key.id,
        &owner,
        kind,
        &body(&fields, &why),
    )
    .await?;
    tx.execute(
        "INSERT INTO ai_ipam_ideas (organisation_id, id, key_id, owner, kind, folder_id, \
             ciphertext, nonce, key_epoch) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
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
        ],
    )
    .await?;
    one(tx, auth, &id, false).await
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

/// `GET /ai/v1/ip-plan/ideas`: what this connection suggested for the plan, newest first, and
/// what became of each.
pub async fn own(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    session: &AiSession,
) -> Result<Vec<PlanIdea>, AiError> {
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
    for row in &rows {
        out.push(open_row(tx, auth, &mut keys_at, row).await?);
    }
    Ok(out)
}

/// The ideas for the plan a person may see: those in a folder they may read, the waiting ones
/// first, then the last 50 decided.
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
    Ok(out)
}

/// What deciding answers: the idea, and on accept the record made.
pub struct Decided {
    pub idea: PlanIdea,
    pub record: Option<ipam::Record>,
}

/// Accept or dismiss one idea. `if_version` is the version the person read. Accepting makes the
/// record in the person's name with every store check run again (they need what the page needs
/// to make it), and needs the connection to be live still; in a folder that asks for a second
/// person (anywhere, for an idea with no folder), the connection's owner may not accept their
/// own connection's idea. Accepting and dismissing both need Draw on its folder; dismissing seals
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
    if idea.state != "open" || idea.version != if_version {
        return Err(AiError::Conflict {
            version: idea.version,
        });
    }
    let mut record = None;
    if accept {
        ai::read_key(tx, auth.ring, &organisation, &idea.key_id, false)
            .await?
            .filter(|k| k.is_live(crypto::now_unix()))
            .ok_or(AiError::NotAllowed(
                "the AI connection that sent this idea is switched off, so it can't be \
                 accepted; add the record on the IP plan yourself",
            ))?;
        if idea.owner == me {
            let policy = ai::read_policy(tx, auth.ring, &organisation, false).await?;
            // No folder: the whole organisation, so any folder's second-person rule holds.
            let needs_second = match &idea.folder {
                None => !policy.second_person_scopes.is_empty(),
                Some(f) => {
                    let path = crate::repo::scope_path(tx, &organisation, f)
                        .await?
                        .unwrap_or_default();
                    !policy.second_person_scopes.is_empty()
                        && covers(&policy.second_person_scopes, &path)
                }
            };
            if needs_second {
                return Err(AiError::NotAllowed(
                    "this needs a second person: someone other than the key's owner accepts \
                     its ideas",
                ));
            }
        }
        let keys_now = IpamKeys::derive(auth.tenant_key, &organisation);
        let made = ipam::create(tx, auth, &keys_now, idea.kind, &idea.fields, &ipam::today())
            .await
            .map_err(refusal_person)?;
        tx.execute(
            "UPDATE ai_ipam_ideas SET state = 'accepted', decided_by = $3, decided_at = now(), \
                 record_id = $4, version = version + 1 \
             WHERE organisation_id = $1 AND id = $2",
            &[&organisation, &id, &me, &made.id],
        )
        .await?;
        record = Some(made);
    } else {
        let (ciphertext, nonce, epoch) = seal(
            tx,
            auth,
            id,
            &idea.key_id,
            &idea.owner,
            idea.kind,
            &body(&ipam::Fields::new(), ""),
        )
        .await?;
        tx.execute(
            "UPDATE ai_ipam_ideas SET state = 'dismissed', decided_by = $3, decided_at = now(), \
                 version = version + 1, ciphertext = $4, nonce = $5, key_epoch = $6 \
             WHERE organisation_id = $1 AND id = $2",
            &[
                &organisation,
                &id,
                &me,
                &ciphertext,
                &nonce.to_vec(),
                &epoch,
            ],
        )
        .await?;
    }
    Ok(Decided {
        idea: one(tx, auth, id, false).await?,
        record,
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
        assert_eq!(ok.kind, Kind::Prefix);
        assert_eq!(ok.why, "the new lab");
        let Ok(by_token) = read_asked(br#"{"kind":"vlan","fields":{"vid":30}}"#, &tiers(false))
        else {
            panic!("reads")
        };
        assert_eq!(by_token.fields.get("vid"), Some(&Json::Str("30".into())));
        for steward in ["IpamVrf", "vlan_group", "IpamAsnRange", "IpamAggregate"] {
            let body = format!(r#"{{"kind":"{steward}","fields":{{"name":"x"}}}}"#);
            assert!(matches!(
                read_asked(body.as_bytes(), &tiers(true)),
                Err(AiError::Malformed(_))
            ));
        }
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
            assert_eq!(k.to_change(), Capability::Draw, "{k:?}");
        }
    }
}
