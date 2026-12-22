//! Orders (ADR-0084 piece 2, sign-off r103 and r105): an organisation's order types, the orders
//! opened from them, and each order's history (migration `0075`).
//!
//! The rules are `fathom-orders`'. This module stores and loads; it decides only what the engine
//! cannot: who is a Steward, which teams stand and where the caller stands on them, and that
//! nothing a person typed reads like a credential.
//!
//! - **An order type** is the Steward's YAML file as written, the shared field sets it used, and
//!   the team each of its slugs was matched to (decision 8), sealed as one blob under the
//!   organisation content key. Saving again makes a new version; an open order keeps the version
//!   it was opened from.
//! - **An order** is that version plus its history. Every event (who, when, the action word, and
//!   the action's words sealed) is a row, filed on the organisation chain as `order_event` with
//!   ids and the action word only. Where an order stands is `Order::replay` over its history:
//!   there is no second copy of the state to drift from it. History is trusted for who could
//!   act (the engine's `replay`), so a team change later never rewrites what happened.
//! - **Who may act** is asked of the engine with the caller's standing read once per request
//!   ([`crate::teams::order_people`]): counting membership, roles and powers on each team the
//!   order names, and whether the caller is a Steward of the organisation.
//!
//! Every text a person writes into an order type, an answer or a reason goes through the
//! redaction gate's bare check (CLAUDE.md rule 4; ADR-0084 decision 2), as a correction's does.
//! The server refuses one that reads like a credential; it never stores it.

use std::collections::{BTreeMap, BTreeSet};

use deadpool_postgres::Transaction;
use fathom_canon::Json;
use fathom_orders::engine::{
    Action, Actor, Event, JobStatus, Order, OrderStatus, People, Ref, StageStatus, Value,
};
use fathom_orders::{Definition, FieldKind, FieldSet, Problem};

use crate::chain::EntryType;
use crate::chains;
use crate::crypto::{self, now_unix};
use crate::designs::DesignError;
use crate::grants::{entry_metadata, Authority, AuthorityError, EpochWatch};
use crate::keys;
use crate::keys::KeyRing;
use crate::roles::Power;
use crate::teams::{self, OrderPeople};
use crate::wire::int_or_null;
use crate::wire::obj;
use crate::wire::str_or_null;

const AAD_ORDER_TYPE: &[u8] = b"fathom/order-type/v1";
const AAD_ORDER_EVENT: &[u8] = b"fathom/order-event/v1";

/// The design id an order's W- number is filed under in `work_numbers`. Not a design: a ULID is
/// 26 characters and this is not, so it never names one.
pub const NUMBERS_DESIGN: &str = "orders";

/// A definition file, or one shared field set, at most this many bytes.
pub const MAX_SOURCE_BYTES: usize = 256 * 1024;
/// At most this many shared field sets carried with one order type.
pub const MAX_FIELD_SETS: usize = 32;
/// One answer's text, or one list of choices joined, at most this many characters.
pub const MAX_ANSWER_CHARS: usize = 4000;
/// A reason, at most this many characters.
pub const MAX_REASON_CHARS: usize = 2000;
/// At most this many order types in one organisation, counting each once however many versions.
pub const MAX_ORDER_TYPES: i64 = 500;
/// At most this many events on one order. Far past any real order; it keeps a loop of ticks
/// from growing one without end.
pub const MAX_EVENTS: i64 = 10_000;

/// Why an order act was refused.
#[derive(Debug)]
pub enum OrderError {
    Design(DesignError),
    Authority(AuthorityError),
    /// The file has problems, each at a line.
    Problems(Vec<Problem>),
    /// Team slugs the file names that no standing team matched (decision 8).
    Unmatched(Vec<String>),
    /// The engine refused the action; the order is unchanged.
    Refused(String),
    /// No such order type or order in this organisation.
    NotFound,
    /// A text that reads like a password or key.
    LooksSecret(String),
    /// A request the server can't read.
    Malformed(&'static str),
    /// The organisation has as many order types as it may, or the order as many events.
    Limit(&'static str),
}

impl From<DesignError> for OrderError {
    fn from(e: DesignError) -> Self {
        Self::Design(e)
    }
}
impl From<AuthorityError> for OrderError {
    fn from(e: AuthorityError) -> Self {
        Self::Authority(e)
    }
}
impl From<tokio_postgres::Error> for OrderError {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Design(e.into())
    }
}
impl From<keys::KeyStoreError> for OrderError {
    fn from(e: keys::KeyStoreError) -> Self {
        Self::Design(e.into())
    }
}
impl From<crypto::CryptoError> for OrderError {
    fn from(e: crypto::CryptoError) -> Self {
        Self::Design(e.into())
    }
}
impl From<crate::chains::ChainStoreError> for OrderError {
    fn from(e: crate::chains::ChainStoreError) -> Self {
        Self::Authority(e.into())
    }
}

fn corrupt(what: &'static str) -> OrderError {
    OrderError::Design(DesignError::Corrupt(what))
}

// ---------------------------------------------------------------------------
// The people, as the engine asks about them
// ---------------------------------------------------------------------------

/// The caller's standing, read once for this request. The engine only ever asks about the
/// person acting; anyone else gets no.
struct Standing<'a> {
    account: &'a str,
    people: &'a OrderPeople,
}

impl People for Standing<'_> {
    fn on_team(&self, account: &str, team: &str) -> bool {
        account == self.account
            && self
                .people
                .standing
                .get(team)
                .is_some_and(|s| s.member || !s.roles.is_empty())
    }
    fn has_power(&self, account: &str, team: &str, power: &str) -> bool {
        let Some(power) = Power::parse(power) else {
            return false;
        };
        account == self.account
            && self
                .people
                .standing
                .get(team)
                .is_some_and(|s| s.powers.contains(&power))
    }
    fn has_role(&self, account: &str, team: &str, role: &str) -> bool {
        account == self.account
            && self
                .people
                .standing
                .get(team)
                .is_some_and(|s| s.roles.contains(role))
    }
    fn is_steward(&self, account: &str) -> bool {
        account == self.account && self.people.steward
    }
}

/// Every team id an installed definition names.
fn teams_of(def: &Definition) -> BTreeSet<String> {
    def.team_slugs().into_iter().map(str::to_owned).collect()
}

// ---------------------------------------------------------------------------
// Text checks
// ---------------------------------------------------------------------------

/// The redaction gate's bare check over every text a person wrote into a definition: its name,
/// each field's label, help and choices, and each lane's, stage's and job's name, steps and
/// send-back label. Keys and ids are not checked: the reader allows them only a narrow
/// alphabet, and a key such as `key:` would read as the word that introduces a secret.
fn check_definition_texts(def: &Definition, problems: &mut Vec<Problem>) {
    let mut texts: Vec<(usize, &str)> = vec![(1, def.name.as_str())];
    for f in &def.fields {
        texts.push((f.line, &f.label));
        if let Some(h) = &f.help {
            texts.push((f.line, h));
        }
        texts.extend(f.choices.iter().map(|c| (f.line, c.as_str())));
    }
    for lane in &def.lanes {
        texts.push((lane.line, &lane.name));
        for stage in &lane.stages {
            texts.push((stage.line, &stage.name));
            for job in &stage.jobs {
                texts.push((job.line, &job.name));
                texts.extend(job.steps.iter().map(|t| (job.line, t.as_str())));
                if let Some(sb) = &job.send_back {
                    texts.push((job.line, &sb.label));
                }
            }
        }
    }
    for (line, text) in texts {
        if fathom_ingest::redact::looks_like_credential_bare(text) {
            problems.push(Problem {
                line,
                message: "this reads like a password or key; Fathom does not keep one in an \
                          order type"
                    .into(),
            });
        }
    }
}

fn check_text(text: &str, max: usize, what: &'static str) -> Result<(), OrderError> {
    if text.chars().count() > max {
        return Err(OrderError::Malformed(what));
    }
    if text
        .chars()
        .any(|c| c != '\n' && c != '\t' && crate::field_defs::is_unsafe_char(c))
    {
        return Err(OrderError::Malformed(what));
    }
    if fathom_ingest::redact::looks_like_credential_bare(text) {
        return Err(OrderError::LooksSecret(what.to_string()));
    }
    Ok(())
}

pub(crate) fn check_value(v: &Value) -> Result<(), OrderError> {
    match v {
        Value::Text(t) | Value::Date(t) => check_text(t, MAX_ANSWER_CHARS, "an answer"),
        Value::List(items) => {
            for t in items {
                check_text(t, MAX_ANSWER_CHARS, "an answer")?;
            }
            Ok(())
        }
        Value::Ref(r) => {
            for t in [Some(&r.design), Some(&r.device), r.port.as_ref()]
                .into_iter()
                .flatten()
            {
                if t.is_empty() || t.chars().count() > 128 || t.chars().any(char::is_control) {
                    return Err(OrderError::Malformed("a device or port"));
                }
            }
            Ok(())
        }
        Value::Int(_) | Value::Bool(_) => Ok(()),
    }
}

/// Every text a person put into an action.
fn check_action(a: &Action) -> Result<(), OrderError> {
    match a {
        Action::Open { answers } => {
            for (_, v) in answers {
                check_value(v)?;
            }
            Ok(())
        }
        Action::Answer { value, reason, .. } => {
            if let Some(v) = value {
                check_value(v)?;
            }
            if let Some(r) = reason {
                check_text(r, MAX_REASON_CHARS, "a reason")?;
            }
            Ok(())
        }
        Action::SendBack { reason, .. }
        | Action::SendBackStage { reason, .. }
        | Action::Cancel { reason, .. }
        | Action::CancelOrder { reason } => check_text(reason, MAX_REASON_CHARS, "a reason"),
        Action::LinkPlan { design, plan, .. } => {
            check_text(design, 64, "a design id")?;
            check_text(plan, 64, "a plan id")
        }
        Action::PickUp { .. }
        | Action::Tick { .. }
        | Action::Finish { .. }
        | Action::Approve { .. }
        | Action::Overdue { .. } => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// JSON: values and actions, for the store and the API alike
// ---------------------------------------------------------------------------

pub fn value_to_json(v: &Value) -> Json {
    match v {
        Value::Text(t) | Value::Date(t) => Json::Str(t.clone()),
        Value::Int(i) => Json::Int(*i),
        Value::Bool(b) => Json::Bool(*b),
        Value::List(items) => Json::Arr(items.iter().cloned().map(Json::Str).collect()),
        Value::Ref(r) => obj(vec![
            ("design", Json::Str(r.design.clone())),
            ("device", Json::Str(r.device.clone())),
            ("port", str_or_null(r.port.as_deref())),
        ]),
    }
}

/// A value for a field of `kind`, from its JSON. The engine checks the rest (choices, range,
/// a date's shape).
pub fn value_from_json(kind: FieldKind, j: Json) -> Result<Value, OrderError> {
    let bad = || OrderError::Malformed("an answer does not fit its field");
    Ok(match (kind, j) {
        (FieldKind::Number, Json::Int(i)) => Value::Int(i),
        (FieldKind::YesNo, Json::Bool(b)) => Value::Bool(b),
        (FieldKind::Date, Json::Str(s)) => Value::Date(s),
        (FieldKind::Choices, Json::Arr(items)) => Value::List(
            items
                .into_iter()
                .map(|i| match i {
                    Json::Str(s) => Ok(s),
                    _ => Err(bad()),
                })
                .collect::<Result<_, _>>()?,
        ),
        (FieldKind::Device | FieldKind::Port, Json::Obj(mut m)) => {
            let (Some(Json::Str(design)), Some(Json::Str(device))) =
                (m.remove("design"), m.remove("device"))
            else {
                return Err(bad());
            };
            let port = match m.remove("port") {
                None | Some(Json::Null) => None,
                Some(Json::Str(p)) => Some(p),
                Some(_) => return Err(bad()),
            };
            if !m.is_empty() {
                return Err(bad());
            }
            Value::Ref(Ref {
                design,
                device,
                port,
            })
        }
        (
            FieldKind::Text
            | FieldKind::LongText
            | FieldKind::Choice
            | FieldKind::Site
            | FieldKind::Team
            | FieldKind::Person
            | FieldKind::Prefix,
            Json::Str(s),
        ) => Value::Text(s),
        _ => return Err(bad()),
    })
}

fn kind_of(def: &Definition, field: &str) -> Result<FieldKind, OrderError> {
    def.field(field)
        .map(|f| f.kind)
        .ok_or(OrderError::Refused(format!(
            "this order has no field `{field}`"
        )))
}

/// The action's word, as the plain column and the chain entry carry it.
pub fn action_word(a: &Action) -> &'static str {
    match a {
        Action::Open { .. } => "open",
        Action::Answer { .. } => "answer",
        Action::PickUp { .. } => "pick_up",
        Action::Tick { .. } => "tick",
        Action::LinkPlan { .. } => "link_plan",
        Action::Finish { .. } => "finish",
        // A stage sent back in place of its sign-off is a send-back too; its keys say which.
        Action::SendBack { .. } | Action::SendBackStage { .. } => "send_back",
        Action::Cancel { .. } => "cancel",
        Action::Approve { .. } => "approve",
        Action::CancelOrder { .. } => "cancel_order",
        Action::Overdue { .. } => "overdue",
    }
}

/// The action's own words, without its kind (the kind is the plain `action` column).
pub fn action_to_json(a: &Action) -> Json {
    match a {
        Action::Open { answers } => obj(vec![(
            "answers",
            Json::Arr(
                answers
                    .iter()
                    .map(|(k, v)| Json::Arr(vec![Json::Str(k.clone()), value_to_json(v)]))
                    .collect(),
            ),
        )]),
        Action::Answer {
            field,
            value,
            reason,
        } => obj(vec![
            ("field", Json::Str(field.clone())),
            ("value", value.as_ref().map_or(Json::Null, value_to_json)),
            ("reason", str_or_null(reason.as_deref())),
        ]),
        Action::PickUp { job } | Action::Finish { job } => {
            obj(vec![("job", Json::Str(job.clone()))])
        }
        Action::Tick { job, step, done } => obj(vec![
            ("job", Json::Str(job.clone())),
            ("step", Json::Int(*step as i64)),
            ("done", Json::Bool(*done)),
        ]),
        Action::LinkPlan { job, design, plan } => obj(vec![
            ("job", Json::Str(job.clone())),
            ("design", Json::Str(design.clone())),
            ("plan", Json::Str(plan.clone())),
        ]),
        Action::SendBack { job, reason } | Action::Cancel { job, reason } => obj(vec![
            ("job", Json::Str(job.clone())),
            ("reason", Json::Str(reason.clone())),
        ]),
        Action::Approve { stage } => obj(vec![("stage", Json::Str(stage.clone()))]),
        Action::SendBackStage { stage, to, reason } => obj(vec![
            ("stage", Json::Str(stage.clone())),
            ("to", Json::Str(to.clone())),
            ("reason", Json::Str(reason.clone())),
        ]),
        Action::CancelOrder { reason } => obj(vec![("reason", Json::Str(reason.clone()))]),
        Action::Overdue { job, rule } => obj(vec![
            ("job", Json::Str(job.clone())),
            ("rule", Json::Int(*rule as i64)),
        ]),
    }
}

/// An action from its word and its JSON, as a request or the store gives it. Every key the word
/// takes must be there and no other.
pub fn action_from_json(
    def: &Definition,
    word: &str,
    mut m: BTreeMap<String, Json>,
) -> Result<Action, OrderError> {
    fn bad() -> OrderError {
        OrderError::Malformed("an order action")
    }
    fn take(m: &mut BTreeMap<String, Json>, k: &str) -> Result<String, OrderError> {
        match m.remove(k) {
            Some(Json::Str(v)) => Ok(v),
            _ => Err(bad()),
        }
    }
    let action = match word {
        "open" => {
            let Some(Json::Arr(items)) = m.remove("answers") else {
                return Err(bad());
            };
            let mut answers = Vec::with_capacity(items.len());
            for item in items {
                let Json::Arr(pair) = item else {
                    return Err(bad());
                };
                let [Json::Str(k), v] = <[Json; 2]>::try_from(pair).map_err(|_| bad())? else {
                    return Err(bad());
                };
                let v = value_from_json(kind_of(def, &k)?, v)?;
                answers.push((k, v));
            }
            Action::Open { answers }
        }
        "answer" => {
            let field = take(&mut m, "field")?;
            let value = match m.remove("value") {
                None | Some(Json::Null) => None,
                Some(j) => Some(value_from_json(kind_of(def, &field)?, j)?),
            };
            let reason = match m.remove("reason") {
                None | Some(Json::Null) => None,
                Some(Json::Str(r)) => Some(r),
                Some(_) => return Err(bad()),
            };
            Action::Answer {
                field,
                value,
                reason,
            }
        }
        "pick_up" => Action::PickUp {
            job: take(&mut m, "job")?,
        },
        "finish" => Action::Finish {
            job: take(&mut m, "job")?,
        },
        "tick" => {
            let job = take(&mut m, "job")?;
            let (Some(Json::Int(step)), Some(Json::Bool(done))) =
                (m.remove("step"), m.remove("done"))
            else {
                return Err(bad());
            };
            Action::Tick {
                job,
                step: usize::try_from(step).map_err(|_| bad())?,
                done,
            }
        }
        "link_plan" => Action::LinkPlan {
            job: take(&mut m, "job")?,
            design: take(&mut m, "design")?,
            plan: take(&mut m, "plan")?,
        },
        "send_back" if m.contains_key("stage") => Action::SendBackStage {
            stage: take(&mut m, "stage")?,
            to: take(&mut m, "to")?,
            reason: take(&mut m, "reason")?,
        },
        "send_back" => Action::SendBack {
            job: take(&mut m, "job")?,
            reason: take(&mut m, "reason")?,
        },
        "cancel" => Action::Cancel {
            job: take(&mut m, "job")?,
            reason: take(&mut m, "reason")?,
        },
        "approve" => Action::Approve {
            stage: take(&mut m, "stage")?,
        },
        "cancel_order" => Action::CancelOrder {
            reason: take(&mut m, "reason")?,
        },
        "overdue" => {
            let job = take(&mut m, "job")?;
            let Some(Json::Int(rule)) = m.remove("rule") else {
                return Err(bad());
            };
            Action::Overdue {
                job,
                rule: usize::try_from(rule).map_err(|_| bad())?,
            }
        }
        _ => return Err(bad()),
    };
    if !m.is_empty() {
        return Err(bad());
    }
    Ok(action)
}

// ---------------------------------------------------------------------------
// Sealing
// ---------------------------------------------------------------------------

fn type_aad(tenant: &str, id: &str, version: i32, saved_by: &str, epoch: i32) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(&mut a, AAD_ORDER_TYPE);
    crypto::lp(&mut a, tenant.as_bytes());
    crypto::lp(&mut a, id.as_bytes());
    crypto::u32_le(&mut a, version as u32);
    crypto::lp(&mut a, saved_by.as_bytes());
    crypto::u32_le(&mut a, epoch as u32);
    a
}

#[allow(clippy::too_many_arguments)]
fn event_aad(
    tenant: &str,
    order: &str,
    seq: i32,
    at: i64,
    by: Option<&str>,
    word: &str,
    epoch: i32,
) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(&mut a, AAD_ORDER_EVENT);
    crypto::lp(&mut a, tenant.as_bytes());
    crypto::lp(&mut a, order.as_bytes());
    crypto::u32_le(&mut a, seq as u32);
    crypto::u64_le(&mut a, at as u64);
    crypto::lp(&mut a, by.unwrap_or("").as_bytes());
    crypto::lp(&mut a, word.as_bytes());
    crypto::u32_le(&mut a, epoch as u32);
    a
}

struct Sealed {
    ciphertext: Vec<u8>,
    nonce: Vec<u8>,
    epoch: i32,
}

/// Seals `plain` under the organisation content key now, with the AAD `aad(epoch)` gives.
async fn seal(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    plain: &[u8],
    aad: impl Fn(i32) -> Vec<u8>,
) -> Result<Sealed, OrderError> {
    let tenant = auth.ctx.tenant().to_string();
    let key = keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?;
    let nonce = crypto::random_nonce()?;
    let ciphertext = crypto::seal(&key.key, &nonce, plain, &aad(key.epoch))?;
    keys::count_write_under_org_content_key(tx, &tenant, key.epoch).await?;
    Ok(Sealed {
        ciphertext,
        nonce: nonce.to_vec(),
        epoch: key.epoch,
    })
}

/// Opens rows sealed under the organisation content key, fetching each epoch's key once.
struct Opener<'a> {
    auth: &'a Authority<'a>,
    keys: BTreeMap<i32, crypto::Key32>,
}

impl<'a> Opener<'a> {
    fn new(auth: &'a Authority<'a>) -> Self {
        Opener {
            auth,
            keys: BTreeMap::new(),
        }
    }

    async fn open(
        &mut self,
        tx: &Transaction<'_>,
        epoch: i32,
        nonce: &[u8],
        ciphertext: &[u8],
        aad: &[u8],
        what: &'static str,
    ) -> Result<Json, OrderError> {
        if !self.keys.contains_key(&epoch) {
            let key =
                keys::org_content_key_at_epoch(tx, self.auth.ctx, self.auth.tenant_key, epoch)
                    .await?;
            self.keys.insert(epoch, key);
        }
        let nonce: [u8; crypto::NONCE_LEN] = nonce.try_into().map_err(|_| corrupt(what))?;
        let plain = crypto::open(&self.keys[&epoch], &nonce, ciphertext, aad)
            .map_err(|_| OrderError::Design(DesignError::Refused))?;
        Json::parse_canonical(&plain).map_err(|_| corrupt(what))
    }
}

// ---------------------------------------------------------------------------
// Order types
// ---------------------------------------------------------------------------

/// What a Steward sends to save an order type.
pub struct TypeRequest {
    /// The order type to save a new version of; `None` makes a new one.
    pub id: Option<String>,
    pub source: String,
    /// Shared field set files the definition's `use:` names.
    pub field_sets: Vec<String>,
    /// Slugs matched by hand to team ids. A slug left out matches the standing team with that
    /// slug, if there is one.
    pub teams: BTreeMap<String, String>,
}

/// One saved version of an order type, opened.
pub struct OrderType {
    pub id: String,
    pub version: i32,
    pub saved_by: String,
    pub saved_at: i64,
    pub source: String,
    pub field_sets: Vec<String>,
    /// Slug to team id, as matched when it was saved.
    pub teams: BTreeMap<String, String>,
    /// The definition as installed: team ids, not slugs.
    pub definition: Definition,
}

/// Read and check a definition with its sets, the way it is read every time it is loaded.
fn read_type(source: &str, sets: &[String]) -> Result<Definition, Vec<Problem>> {
    let mut problems = Vec::new();
    let mut library: Vec<FieldSet> = Vec::new();
    for set in sets {
        match fathom_orders::read_field_set(set) {
            Ok(s) => library.push(s),
            Err(ps) => problems.extend(ps.into_iter().map(|p| Problem {
                line: p.line,
                message: format!("in a shared field set: {}", p.message),
            })),
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let def = fathom_orders::read_definition(source, &library)?;
    check_definition_texts(&def, &mut problems);
    if !problems.is_empty() {
        return Err(problems);
    }
    Ok(def)
}

/// Save an order type, or a new version of one. A Steward's act (ADR-0084 decision 1).
pub async fn save_type(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    req: TypeRequest,
) -> Result<OrderType, OrderError> {
    let people = teams::order_people(tx, auth, &BTreeSet::new()).await?;
    if !people.steward {
        return Err(AuthorityError::NotAuthorised.into());
    }
    if req.source.len() > MAX_SOURCE_BYTES
        || req.field_sets.len() > MAX_FIELD_SETS
        || req.field_sets.iter().any(|s| s.len() > MAX_SOURCE_BYTES)
    {
        return Err(OrderError::Malformed("an order type is too large"));
    }
    let def = read_type(&req.source, &req.field_sets).map_err(OrderError::Problems)?;

    // Decision 8: every slug matched to a team that stands now.
    let by_slug: BTreeMap<&str, &str> = people
        .live
        .iter()
        .map(|(id, slug)| (slug.as_str(), id.as_str()))
        .collect();
    let mut matched = BTreeMap::new();
    let mut missing = Vec::new();
    for slug in def.team_slugs() {
        match req.teams.get(slug) {
            Some(id) if people.live.contains_key(id) => {
                matched.insert(slug.to_string(), id.clone());
            }
            Some(_) => missing.push(slug.to_string()),
            None => match by_slug.get(slug) {
                Some(id) => {
                    matched.insert(slug.to_string(), (*id).to_string());
                }
                None => missing.push(slug.to_string()),
            },
        }
    }
    if !missing.is_empty() {
        return Err(OrderError::Unmatched(missing));
    }
    let installed = def.installed(&matched).map_err(OrderError::Unmatched)?;

    let tenant = auth.ctx.tenant().to_string();
    let actor = auth.ctx.actor().to_string();
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended('fathom order types|' || $1, 0))",
        &[&tenant],
    )
    .await?;
    let (id, version) = match req.id {
        Some(id) => {
            let top: Option<i32> = tx
                .query_one(
                    "SELECT max(version) FROM order_types WHERE organisation_id = $1 AND id = $2",
                    &[&tenant, &id],
                )
                .await?
                .get(0);
            let top = top.ok_or(OrderError::NotFound)?;
            (id, top + 1)
        }
        None => {
            let count: i64 = tx
                .query_one(
                    "SELECT count(DISTINCT id) FROM order_types WHERE organisation_id = $1",
                    &[&tenant],
                )
                .await?
                .get(0);
            if count >= MAX_ORDER_TYPES {
                return Err(OrderError::Limit(
                    "this organisation has as many order types as it may",
                ));
            }
            (crate::ids::new_ulid().to_string(), 1)
        }
    };

    let body = obj(vec![
        ("source", Json::Str(req.source.clone())),
        (
            "field_sets",
            Json::Arr(req.field_sets.iter().cloned().map(Json::Str).collect()),
        ),
        (
            "teams",
            Json::Obj(
                matched
                    .iter()
                    .map(|(k, v)| (k.clone(), Json::Str(v.clone())))
                    .collect(),
            ),
        ),
    ]);
    let sealed = seal(tx, auth, &body.to_canonical_bytes(), |epoch| {
        type_aad(&tenant, &id, version, &actor, epoch)
    })
    .await?;
    let at = now_unix();
    let appended = chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::OrderTypeSaved,
        &entry_metadata(
            EntryType::OrderTypeSaved,
            &[
                ("definition", Json::Str(id.clone())),
                ("version", Json::Int(i64::from(version))),
                ("actor", Json::Str(actor.clone())),
                ("at", Json::Int(at)),
            ],
        ),
    )
    .await?;
    tx.execute(
        "INSERT INTO order_types \
         (organisation_id, id, version, saved_by, saved_at, chain_seq, key_epoch, ciphertext, \
          nonce) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        &[
            &tenant,
            &id,
            &version,
            &actor,
            &at,
            &appended.seq,
            &sealed.epoch,
            &sealed.ciphertext,
            &sealed.nonce,
        ],
    )
    .await?;
    Ok(OrderType {
        id,
        version,
        saved_by: actor,
        saved_at: at,
        source: req.source,
        field_sets: req.field_sets,
        teams: matched,
        definition: installed,
    })
}

const TYPE_COLUMNS: &str = "id, version, saved_by, saved_at, key_epoch, nonce, ciphertext";

async fn open_type(
    tx: &Transaction<'_>,
    opener: &mut Opener<'_>,
    row: &tokio_postgres::Row,
) -> Result<OrderType, OrderError> {
    let tenant = opener.auth.ctx.tenant().to_string();
    let id: String = row.get(0);
    let version: i32 = row.get(1);
    let saved_by: String = row.get(2);
    let epoch: i32 = row.get(4);
    let body = opener
        .open(
            tx,
            epoch,
            &row.get::<_, Vec<u8>>(5),
            &row.get::<_, Vec<u8>>(6),
            &type_aad(&tenant, &id, version, &saved_by, epoch),
            "order type",
        )
        .await?;
    let Json::Obj(mut m) = body else {
        return Err(corrupt("order type"));
    };
    let (Some(Json::Str(source)), Some(Json::Arr(sets)), Some(Json::Obj(teams))) = (
        m.remove("source"),
        m.remove("field_sets"),
        m.remove("teams"),
    ) else {
        return Err(corrupt("order type"));
    };
    let field_sets = sets
        .into_iter()
        .map(|s| match s {
            Json::Str(s) => Ok(s),
            _ => Err(corrupt("order type")),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let teams = teams
        .into_iter()
        .map(|(k, v)| match v {
            Json::Str(v) => Ok((k, v)),
            _ => Err(corrupt("order type")),
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let definition = read_type(&source, &field_sets)
        .ok()
        .and_then(|d| d.installed(&teams).ok())
        .ok_or_else(|| corrupt("order type no longer reads"))?;
    Ok(OrderType {
        id,
        version,
        saved_by,
        saved_at: row.get(3),
        source,
        field_sets,
        teams,
        definition,
    })
}

/// One version of an order type; the latest when `version` is `None`. Any member may read.
pub async fn get_type(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    version: Option<i32>,
) -> Result<OrderType, OrderError> {
    let tenant = auth.ctx.tenant().to_string();
    let row = match version {
        Some(v) => {
            tx.query_opt(
                &format!(
                    "SELECT {TYPE_COLUMNS} FROM order_types \
                     WHERE organisation_id = $1 AND id = $2 AND version = $3"
                ),
                &[&tenant, &id, &v],
            )
            .await?
        }
        None => {
            tx.query_opt(
                &format!(
                    "SELECT {TYPE_COLUMNS} FROM order_types \
                     WHERE organisation_id = $1 AND id = $2 ORDER BY version DESC LIMIT 1"
                ),
                &[&tenant, &id],
            )
            .await?
        }
    }
    .ok_or(OrderError::NotFound)?;
    open_type(tx, &mut Opener::new(auth), &row).await
}

/// The latest version of every order type, by name. Any member may read.
pub async fn list_types(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<Vec<OrderType>, OrderError> {
    let rows = tx
        .query(
            &format!(
                "SELECT DISTINCT ON (id) {TYPE_COLUMNS} FROM order_types \
                 WHERE organisation_id = $1 ORDER BY id, version DESC"
            ),
            &[&auth.ctx.tenant().to_string()],
        )
        .await?;
    let mut opener = Opener::new(auth);
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(open_type(tx, &mut opener, row).await?);
    }
    out.sort_by(|a, b| {
        (a.definition.name.as_str(), a.id.as_str()).cmp(&(b.definition.name.as_str(), &b.id))
    });
    Ok(out)
}

// ---------------------------------------------------------------------------
// Orders
// ---------------------------------------------------------------------------

/// An order as it stands, with what it was opened from.
pub struct OrderView {
    pub id: String,
    pub number: i64,
    pub type_id: String,
    pub type_version: i32,
    pub opened_at: i64,
    pub order: Order,
    /// The next-due time stored beside the order when it was loaded (ADR-0092).
    next_kept: Option<i64>,
}

fn status_word(s: OrderStatus) -> &'static str {
    match s {
        OrderStatus::Open => "open",
        OrderStatus::Done => "done",
        OrderStatus::Cancelled => "cancelled",
    }
}

/// The next W- number in the organisation, in the shared `work_numbers` counter so an order and
/// a plan never share one (r74).
async fn give_number(tx: &Transaction<'_>, tenant: &str, order: &str) -> Result<i64, OrderError> {
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended('fathom work numbers|' || $1, 0))",
        &[&tenant],
    )
    .await?;
    let number: i64 = tx
        .query_one(
            "SELECT coalesce(max(number), 0) + 1 FROM work_numbers WHERE organisation_id = $1",
            &[&tenant],
        )
        .await?
        .get(0);
    tx.execute(
        "INSERT INTO work_numbers (organisation_id, design_id, element_id, number) \
         VALUES ($1, $2, $3, $4)",
        &[&tenant, &NUMBERS_DESIGN, &order, &number],
    )
    .await?;
    Ok(number)
}

/// Seal and store one event, filed on the organisation chain.
async fn store_event(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    order: &str,
    seq: i32,
    event: &Event,
) -> Result<(), OrderError> {
    let tenant = auth.ctx.tenant().to_string();
    let at = i64::try_from(event.at).map_err(|_| OrderError::Malformed("a time"))?;
    let by = match &event.by {
        Actor::Person(p) => Some(p.as_str()),
        Actor::Engine => None,
    };
    let word = action_word(&event.action);
    let body = action_to_json(&event.action).to_canonical_bytes();
    let sealed = seal(tx, auth, &body, |epoch| {
        event_aad(&tenant, order, seq, at, by, word, epoch)
    })
    .await?;
    let appended = chains::append_org(
        tx,
        auth.ring,
        auth.ctx,
        auth.tenant_key,
        EntryType::OrderEvent,
        &entry_metadata(
            EntryType::OrderEvent,
            &[
                ("order", Json::Str(order.to_string())),
                ("seq", Json::Int(i64::from(seq))),
                ("action", Json::Str(word.to_string())),
                ("actor", by.map_or(Json::Null, |b| Json::Str(b.to_string()))),
                ("at", Json::Int(at)),
            ],
        ),
    )
    .await?;
    tx.execute(
        "INSERT INTO order_events \
         (organisation_id, order_id, seq, at, by_account, action, chain_seq, key_epoch, \
          ciphertext, nonce) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        &[
            &tenant,
            &order,
            &seq,
            &at,
            &by,
            &word,
            &appended.seq,
            &sealed.epoch,
            &sealed.ciphertext,
            &sealed.nonce,
        ],
    )
    .await?;
    Ok(())
}

/// When the order's next overdue rule falls due, as the plain time `orders.next_overdue_at` keeps
/// for the clock (ADR-0092). `None` once the order is done or cancelled, or no rule is waiting.
fn next_overdue_at(order: &Order) -> Option<i64> {
    order.next_overdue().and_then(|t| i64::try_from(t).ok())
}

/// Store where an order stands after an event: its status, when it last moved, and when its next
/// overdue rule falls due. Every write of an event is followed by this, so the clock's time never
/// lags the sealed history. An order that is no longer open is left alone (0075's trigger).
async fn store_standing(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    view: &OrderView,
    updated_at: i64,
) -> Result<(), OrderError> {
    tx.execute(
        "UPDATE orders SET status = $3, updated_at = $4, next_overdue_at = $5 \
         WHERE organisation_id = $1 AND id = $2 AND status = 'open'",
        &[
            &auth.ctx.tenant().to_string(),
            &view.id,
            &status_word(view.order.status()),
            &updated_at,
            &next_overdue_at(&view.order),
        ],
    )
    .await?;
    index_holds(tx, auth, view).await
}

/// Rewrite the plain rows saying which account holds which job of this order (0304), from the
/// order as it now stands. A job is held while it is ready and picked up.
async fn index_holds(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    view: &OrderView,
) -> Result<(), OrderError> {
    let tenant = auth.ctx.tenant().to_string();
    tx.execute(
        "DELETE FROM order_job_holds WHERE organisation_id = $1 AND order_id = $2",
        &[&tenant, &view.id],
    )
    .await?;
    if view.order.status() == OrderStatus::Open {
        for job in view.order.definition().jobs() {
            let Some(js) = view.order.job(&job.id) else {
                continue;
            };
            if js.status != JobStatus::Ready {
                continue;
            }
            let Some(holder) = js.picked_by.as_deref() else {
                continue;
            };
            tx.execute(
                "INSERT INTO order_job_holds (organisation_id, order_id, job_id, holder) \
             VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
                &[&tenant, &view.id, &job.id, &holder],
            )
            .await?;
        }
    }
    tx.execute(
        "UPDATE orders SET holds_indexed = true \
         WHERE organisation_id = $1 AND id = $2 AND status = 'open'",
        &[&tenant, &view.id],
    )
    .await?;
    Ok(())
}

/// Open an order from the latest version of an order type. Any member of the organisation may
/// open one; the engine checks the answers. `answers` arrive as JSON keyed by field and are put
/// in the definition's order.
pub async fn open_order(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    type_id: &str,
    mut answers: BTreeMap<String, Json>,
) -> Result<OrderView, OrderError> {
    let ty = get_type(tx, auth, type_id, None).await?;
    let def = ty.definition;
    let mut pairs = Vec::new();
    for f in &def.fields {
        if let Some(j) = answers.remove(&f.key) {
            if j != Json::Null {
                pairs.push((f.key.clone(), value_from_json(f.kind, j)?));
            }
        }
    }
    if let Some(k) = answers.keys().next() {
        return Err(OrderError::Refused(format!(
            "this order has no field `{k}`"
        )));
    }
    let action = Action::Open { answers: pairs };
    check_action(&action)?;
    let Action::Open { answers } = action else {
        unreachable!("built above")
    };
    let actor = auth.ctx.actor().to_string();
    let at = now_unix();
    let order = Order::open(def, &actor, at.max(0) as u64, answers)
        .map_err(|r| OrderError::Refused(r.0))?;

    let tenant = auth.ctx.tenant().to_string();
    let id = crate::ids::new_ulid().to_string();
    let number = give_number(tx, &tenant, &id).await?;
    tx.execute(
        "INSERT INTO orders \
         (organisation_id, id, number, type_id, type_version, opened_by, opened_at, status, \
          updated_at, next_overdue_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $7, $9)",
        &[
            &tenant,
            &id,
            &number,
            &ty.id,
            &ty.version,
            &actor,
            &at,
            &status_word(order.status()),
            &next_overdue_at(&order),
        ],
    )
    .await?;
    store_event(tx, auth, &id, 1, &order.events()[0]).await?;
    Ok(OrderView {
        id,
        number,
        type_id: ty.id,
        type_version: ty.version,
        next_kept: next_overdue_at(&order),
        opened_at: at,
        order,
    })
}

/// Load an order and replay its history. `lock` takes the order's row for an act.
async fn load(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    lock: bool,
) -> Result<OrderView, OrderError> {
    let tenant = auth.ctx.tenant().to_string();
    let row = tx
        .query_opt(
            &format!(
                "SELECT number, type_id, type_version, opened_at, next_overdue_at FROM orders \
                 WHERE organisation_id = $1 AND id = $2{}",
                if lock { " FOR UPDATE" } else { "" }
            ),
            &[&tenant, &id],
        )
        .await?
        .ok_or(OrderError::NotFound)?;
    let type_id: String = row.get(1);
    let type_version: i32 = row.get(2);
    let ty = get_type(tx, auth, &type_id, Some(type_version)).await?;
    let rows = tx
        .query(
            "SELECT seq, at, by_account, action, key_epoch, nonce, ciphertext FROM order_events \
             WHERE organisation_id = $1 AND order_id = $2 ORDER BY seq",
            &[&tenant, &id],
        )
        .await?;
    let mut opener = Opener::new(auth);
    let mut events = Vec::with_capacity(rows.len());
    for (i, r) in rows.iter().enumerate() {
        let seq: i32 = r.get(0);
        if seq as usize != i + 1 {
            return Err(corrupt("order history has a gap"));
        }
        let at: i64 = r.get(1);
        let by: Option<String> = r.get(2);
        let word: String = r.get(3);
        let epoch: i32 = r.get(4);
        let body = opener
            .open(
                tx,
                epoch,
                &r.get::<_, Vec<u8>>(5),
                &r.get::<_, Vec<u8>>(6),
                &event_aad(&tenant, id, seq, at, by.as_deref(), &word, epoch),
                "order event",
            )
            .await?;
        let Json::Obj(m) = body else {
            return Err(corrupt("order event"));
        };
        let action =
            action_from_json(&ty.definition, &word, m).map_err(|_| corrupt("order event"))?;
        events.push(Event {
            at: u64::try_from(at).map_err(|_| corrupt("order event"))?,
            by: by.map_or(Actor::Engine, Actor::Person),
            action,
        });
    }
    let order = Order::replay(ty.definition, &events)
        .map_err(|_| corrupt("order history no longer replays"))?;
    Ok(OrderView {
        id: id.to_string(),
        number: row.get(0),
        type_id,
        type_version,
        opened_at: row.get(3),
        next_kept: row.get(4),
        order,
    })
}

/// An order as it stands. Any member may read.
pub async fn get_order(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
) -> Result<OrderView, OrderError> {
    let view = load(tx, auth, id, false).await?;
    let plan_waiting = view.order.definition().jobs().any(|j| {
        j.makes_plan
            && view
                .order
                .job(&j.id)
                .is_some_and(|s| s.status == JobStatus::Ready && s.plan.is_some())
    });
    let overdue_waiting = !view.order.overdue_due(now_unix().max(0) as u64).is_empty();
    if !(plan_waiting || overdue_waiting) || view.order.status() != OrderStatus::Open {
        // An order stored before 0081 gets its next-due time the first time it is read, so the
        // clock's timer finds it from then on (ADR-0092).
        let next = next_overdue_at(&view.order);
        if view.order.status() == OrderStatus::Open && view.next_kept != next {
            tx.execute(
                "UPDATE orders SET next_overdue_at = $3 \
                 WHERE organisation_id = $1 AND id = $2 AND status = 'open'",
                &[&auth.ctx.tenant().to_string(), &view.id, &next],
            )
            .await?;
        }
        return Ok(view);
    }
    let mut view = load(tx, auth, id, true).await?;
    catch_up(tx, auth, &mut view).await?;
    Ok(view)
}

/// Take one action on an order, as the caller. The engine decides; a refusal changes nothing.
pub async fn act(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    word: &str,
    body: BTreeMap<String, Json>,
) -> Result<OrderView, OrderError> {
    if word == "open" {
        return Err(OrderError::Malformed("an order action"));
    }
    let mut view = load(tx, auth, id, true).await?;
    catch_up(tx, auth, &mut view).await?;
    if view.order.events().len() as i64 >= MAX_EVENTS {
        return Err(OrderError::Limit("this order has as many events as it may"));
    }
    let action = action_from_json(view.order.definition(), word, body)?;
    check_action(&action)?;
    let people = teams::order_people(tx, auth, &teams_of(view.order.definition())).await?;
    let actor = auth.ctx.actor().to_string();
    let last = view.order.events().last().map_or(0, |e| e.at);
    let event = Event {
        at: (now_unix().max(0) as u64).max(last),
        by: Actor::Person(actor.clone()),
        action,
    };
    let standing = Standing {
        account: &actor,
        people: &people,
    };
    view.order
        .apply(event, &standing)
        .map_err(|r| OrderError::Refused(r.0))?;
    let seq = i32::try_from(view.order.events().len()).map_err(|_| corrupt("order history"))?;
    let stored = view.order.events().last().cloned().expect("just applied");
    store_event(tx, auth, id, seq, &stored).await?;
    store_standing(tx, auth, &view, stored.at as i64).await?;
    Ok(view)
}

/// One line of the list of orders: nothing sealed is opened for it.
pub struct OrderLine {
    pub id: String,
    pub number: i64,
    pub type_id: String,
    pub type_version: i32,
    pub opened_by: String,
    pub opened_at: i64,
    pub status: String,
    pub updated_at: i64,
}

/// Orders, newest number first: open ones, or finished ones with `done`. At most `limit`.
pub async fn list_orders(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    done: bool,
    limit: i64,
) -> Result<Vec<OrderLine>, OrderError> {
    let rows = tx
        .query(
            "SELECT id, number, type_id, type_version, opened_by, opened_at, status, updated_at \
             FROM orders WHERE organisation_id = $1 AND (status = 'open') <> $2 \
             ORDER BY number DESC LIMIT $3",
            &[&auth.ctx.tenant().to_string(), &done, &limit.clamp(1, 500)],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| OrderLine {
            id: r.get(0),
            number: r.get(1),
            type_id: r.get(2),
            type_version: r.get(3),
            opened_by: r.get(4),
            opened_at: r.get(5),
            status: r.get(6),
            updated_at: r.get(7),
        })
        .collect())
}

/// One device or port an open order holds (decision 18), with what the clash check names it by.
pub struct HeldBy {
    pub order: String,
    pub number: i64,
    pub code: Option<String>,
    pub name: String,
    pub job: String,
    pub job_name: String,
    pub team: String,
    pub field: String,
    pub design: String,
    pub device: String,
    pub port: Option<String>,
}

/// How many open orders the holds list opens. Each is a replay of its sealed history.
const HOLDS_ORDERS: i64 = 200;

/// What the open orders hold, on every design. Any member may read: the work-clash
/// check (r105) shows it beside a plan's other work. Each order is read as last acted on; an overdue
/// rule that has fallen due since is carried out when that order is next opened or acted on.
pub async fn held(tx: &Transaction<'_>, auth: &Authority<'_>) -> Result<Vec<HeldBy>, OrderError> {
    let lines = list_orders(tx, auth, false, HOLDS_ORDERS).await?;
    let mut out = Vec::new();
    for line in lines {
        let view = load(tx, auth, &line.id, false).await?;
        let def = view.order.definition();
        for h in view.order.holds() {
            let Some(job) = def.jobs().find(|j| j.id == h.job) else {
                continue;
            };
            out.push(HeldBy {
                order: view.id.clone(),
                number: view.number,
                code: def.number.clone(),
                name: def.name.clone(),
                job: h.job.clone(),
                job_name: job.name.clone(),
                team: view.order.team_of(job).to_owned(),
                field: h.field,
                design: h.what.design,
                device: h.what.device,
                port: h.what.port,
            });
        }
    }
    Ok(out)
}

/// The most orders an AI's `my_work` replays: orders the person holds a job on right now, found
/// in SQL from the plain `order_job_holds` rows (0304), newest first. An order stored before
/// 0304 is indexed, once, before the first answer; past the cap the reading says so with a notice rather than going quiet.
const AI_ORDERS: i64 = 200;

/// What an AI is shown of the order jobs: the jobs, and notices about what could not be read.
pub struct AiJobs {
    pub items: Vec<Json>,
    pub notices: Vec<Json>,
}

fn notice(what: &str, extra: Vec<(&str, Json)>) -> Json {
    let mut entries = vec![
        ("kind", Json::Str("Notice".into())),
        ("what", Json::Str(what.into())),
    ];
    entries.extend(extra);
    obj(entries)
}

/// How many orders from before 0304 one AI read indexes. Each is locked and replayed, so a
/// call stays short and a person's tick waits for at most this many; the rest follow on the next
/// calls, and the answer says so.
const INDEX_BATCH: i64 = 200;

/// Index up to [`INDEX_BATCH`] open orders the person ever picked up a job on that are not
/// indexed yet (orders from before 0304), newest first, before an AI's reading is answered. Each
/// is locked first, in the order every act locks (the order's own row), and checked again under
/// the lock, so it never races a person's tick nor a second first reader. An order that cannot
/// be read is named in a notice and left out. When more remain, a `still_indexing` notice says
/// how many, so the answer is never quietly short.
async fn index_legacy_orders(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    owner: &str,
    notices: &mut Vec<Json>,
) -> Result<(), OrderError> {
    let tenant = auth.ctx.tenant().to_string();
    let rows = tx
        .query(
            "SELECT o.id FROM orders o WHERE o.organisation_id = $1 AND o.status = 'open' \
               AND NOT o.holds_indexed \
               AND EXISTS (SELECT 1 FROM order_events e \
                           WHERE e.organisation_id = o.organisation_id \
                             AND e.order_id = o.id AND e.action = 'pick_up' \
                             AND e.by_account = $2) \
             ORDER BY o.number DESC LIMIT $3",
            &[&tenant, &owner, &INDEX_BATCH],
        )
        .await?;
    let mut skipped: Vec<String> = Vec::new();
    for r in &rows {
        let id: String = r.get(0);
        match load(tx, auth, &id, true).await {
            Ok(view) => {
                let indexed: bool = tx
                    .query_one(
                        "SELECT holds_indexed FROM orders WHERE organisation_id = $1 AND id = $2",
                        &[&tenant, &id],
                    )
                    .await?
                    .get(0);
                if !indexed {
                    index_holds(tx, auth, &view).await?;
                }
            }
            Err(OrderError::Design(DesignError::Db(e))) => {
                return Err(OrderError::Design(DesignError::Db(e)))
            }
            Err(OrderError::Design(DesignError::Pool(e))) => {
                return Err(OrderError::Design(DesignError::Pool(e)))
            }
            Err(_) => {
                tracing::error!(order = %id, "an order could not be read to index its holds");
                notices.push(notice(
                    "unreadable_order",
                    vec![("order", Json::Str(id.clone()))],
                ));
                skipped.push(id);
            }
        }
    }
    if rows.len() as i64 == INDEX_BATCH {
        let left: i64 = tx
            .query_one(
                "SELECT count(*) FROM orders o WHERE o.organisation_id = $1 \
                   AND o.status = 'open' AND NOT o.holds_indexed AND o.id <> ALL($3) \
                   AND EXISTS (SELECT 1 FROM order_events e \
                               WHERE e.organisation_id = o.organisation_id \
                                 AND e.order_id = o.id AND e.action = 'pick_up' \
                                 AND e.by_account = $2)",
                &[&tenant, &owner, &skipped],
            )
            .await?
            .get(0);
        if left > 0 {
            notices.push(notice(
                "still_indexing",
                vec![("orders_left", Json::Int(left))],
            ));
        }
    }
    Ok(())
}

/// The order jobs picked up by `owner` and still in hand, as an AI may read them (ADR-0086
/// decision 5; sign-off ai-drafts-2, tier A: the whole item is notes-tier, so the caller shows
/// it only to a connection with the notes level and every folder). One item per job: the
/// order's number, type and the job's name, status, due time, steps, ticks, the keys it asks
/// for, the order's stage track (names and states only) and the order's answers of the kinds
/// that carry no name, address or free text (number, yes/no, date, choice, choices). Every
/// string is screened. Who picked up what, other people's names and every free-text answer stay
/// out. `only` is one item's id (`order:<order>:<job>`): then just that order is read.
/// An order that cannot be read is skipped, logged, and named in a notice, so one damaged order
/// never takes the rest down and is never a silent gap; a database failure is still an error.
pub async fn ai_jobs(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    owner: &str,
    only: Option<&str>,
) -> Result<AiJobs, OrderError> {
    let mut notices = Vec::new();
    if owner.is_empty() {
        return Ok(AiJobs {
            items: Vec::new(),
            notices,
        });
    }
    let tenant = auth.ctx.tenant().to_string();
    let ids: Vec<String> = match only {
        Some(w) => {
            let Some((order, _)) = w.strip_prefix("order:").and_then(|r| r.split_once(':')) else {
                return Ok(AiJobs {
                    items: Vec::new(),
                    notices,
                });
            };
            tx.query(
                "SELECT id FROM orders WHERE organisation_id = $1 AND id = $2 AND status = 'open'",
                &[&tenant, &order],
            )
            .await?
            .iter()
            .map(|r| r.get(0))
            .collect()
        }
        None => {
            index_legacy_orders(tx, auth, owner, &mut notices).await?;
            tx.query(
                "SELECT o.id FROM orders o WHERE o.organisation_id = $1 AND o.status = 'open' \
                   AND EXISTS (SELECT 1 FROM order_job_holds h \
                               WHERE h.organisation_id = o.organisation_id \
                                 AND h.order_id = o.id AND h.holder = $2) \
                 ORDER BY o.number DESC LIMIT $3",
                &[&tenant, &owner, &(AI_ORDERS + 1)],
            )
            .await?
            .iter()
            .map(|r| r.get(0))
            .collect()
        }
    };
    let mut ids = ids;
    if ids.len() as i64 > AI_ORDERS {
        ids.truncate(AI_ORDERS as usize);
        notices.push(notice(
            "more_orders_than_read",
            vec![("read", Json::Int(AI_ORDERS))],
        ));
    }
    let mut out = Vec::new();
    for order_id in ids {
        let view = match load(tx, auth, &order_id, false).await {
            Ok(v) => v,
            // A database or pool failure cannot be stepped over: the transaction is gone.
            Err(OrderError::Design(DesignError::Db(e))) => {
                return Err(OrderError::Design(DesignError::Db(e)))
            }
            Err(OrderError::Design(DesignError::Pool(e))) => {
                return Err(OrderError::Design(DesignError::Pool(e)))
            }
            Err(e) => {
                tracing::error!(order = %order_id, "an order could not be read for an AI");
                let _ = e;
                notices.push(notice(
                    "unreadable_order",
                    vec![("order", Json::Str(order_id.clone()))],
                ));
                continue;
            }
        };
        let o = &view.order;
        let def = o.definition();
        for job in def.jobs() {
            let Some(js) = o.job(&job.id) else { continue };
            if js.status != JobStatus::Ready || js.picked_by.as_deref() != Some(owner) {
                continue;
            }
            let id = format!("order:{}:{}", view.id, job.id);
            if only.is_some_and(|w| w != id) {
                continue;
            }
            let mut withheld = 0usize;
            let mut left_out = 0i64;
            let mut answers = std::collections::BTreeMap::new();
            for f in &def.fields {
                let plain = matches!(
                    f.kind,
                    FieldKind::Number
                        | FieldKind::YesNo
                        | FieldKind::Date
                        | FieldKind::Choice
                        | FieldKind::Choices
                );
                let Some(v) = o.answer(&f.key) else { continue };
                if plain {
                    answers.insert(f.key.clone(), value_to_json(v));
                } else {
                    left_out += 1;
                }
            }
            let track = def
                .lanes
                .iter()
                .flat_map(|l| l.stages.iter())
                .map(|st| {
                    let state = o
                        .stage(&st.id)
                        .map_or("not_started", |s| stage_status_word(s.status));
                    obj(vec![
                        ("name", Json::Str(st.name.clone())),
                        ("status", Json::Str(state.into())),
                        (
                            "jobs",
                            Json::Arr(
                                st.jobs
                                    .iter()
                                    .map(|j| {
                                        obj(vec![
                                            ("name", Json::Str(j.name.clone())),
                                            (
                                                "status",
                                                Json::Str(
                                                    o.job(&j.id)
                                                        .map_or("not_started", |s| {
                                                            job_status_word(s.status)
                                                        })
                                                        .into(),
                                                ),
                                            ),
                                        ])
                                    })
                                    .collect(),
                            ),
                        ),
                    ])
                })
                .collect();
            let item = obj(vec![
                ("kind", Json::Str("OrderJob".into())),
                ("number", Json::Int(view.number)),
                ("order_type", Json::Str(def.name.clone())),
                ("job", Json::Str(job.name.clone())),
                ("status", Json::Str(job_status_word(js.status).into())),
                (
                    "due_at",
                    int_or_null(o.due_at(job).and_then(|n| i64::try_from(n).ok())),
                ),
                (
                    "steps",
                    Json::Arr(job.steps.iter().cloned().map(Json::Str).collect()),
                ),
                (
                    "ticks",
                    Json::Arr(js.ticks.iter().map(|t| Json::Int(*t as i64)).collect()),
                ),
                (
                    "asks",
                    Json::Arr(job.asks.iter().cloned().map(Json::Str).collect()),
                ),
                ("stages", Json::Arr(track)),
                ("answers", Json::Obj(answers)),
                ("answers_left_out", Json::Int(left_out)),
            ]);
            let item = crate::ai_reading::screened(&item, &mut withheld);
            let Json::Obj(mut m) = item else { continue };
            // The id is the server's own (an order's ULID and a job's key from its definition),
            // so it is added after the screening, which would take a ULID for a token.
            m.insert("id".into(), Json::Str(id));
            m.insert("withheld".into(), Json::Int(withheld as i64));
            out.push(Json::Obj(m));
        }
    }
    Ok(AiJobs {
        items: out,
        notices,
    })
}

// ---------------------------------------------------------------------------
// The order as JSON
// ---------------------------------------------------------------------------

fn job_status_word(s: JobStatus) -> &'static str {
    match s {
        JobStatus::NotStarted => "not_started",
        JobStatus::LeftOut => "left_out",
        JobStatus::Waiting => "waiting",
        JobStatus::Ready => "ready",
        JobStatus::Done => "done",
        JobStatus::Cancelled => "cancelled",
        JobStatus::Skipped => "skipped",
    }
}

fn stage_status_word(s: StageStatus) -> &'static str {
    match s {
        StageStatus::NotStarted => "not_started",
        StageStatus::Running => "running",
        StageStatus::AwaitingSignOff => "awaiting_sign_off",
        StageStatus::Done => "done",
    }
}

fn actor_json(a: &Actor) -> Json {
    match a {
        Actor::Person(p) => Json::Str(p.clone()),
        Actor::Engine => Json::Str("engine".into()),
    }
}

impl OrderView {
    pub fn to_json(&self) -> Json {
        let o = &self.order;
        let def = o.definition();
        let answers = Json::Obj(
            def.fields
                .iter()
                .filter_map(|f| o.answer(&f.key).map(|v| (f.key.clone(), value_to_json(v))))
                .collect(),
        );
        let lanes = def
            .lanes
            .iter()
            .map(|lane| {
                let stages = lane
                    .stages
                    .iter()
                    .map(|stage| {
                        let st = o.stage(&stage.id);
                        let jobs = stage
                            .jobs
                            .iter()
                            .map(|job| {
                                let Some(js) = o.job(&job.id) else {
                                    return Json::Null;
                                };
                                obj(vec![
                                    ("id", Json::Str(job.id.clone())),
                                    ("name", Json::Str(job.name.clone())),
                                    ("team", Json::Str(o.team_of(job).to_owned())),
                                    ("own_team", Json::Str(job.team.clone())),
                                    ("status", Json::Str(job_status_word(js.status).into())),
                                    (
                                        "due_at",
                                        int_or_null(
                                            o.due_at(job).and_then(|n| i64::try_from(n).ok()),
                                        ),
                                    ),
                                    (
                                        "fired",
                                        Json::Arr(
                                            js.fired.iter().map(|t| Json::Int(*t as i64)).collect(),
                                        ),
                                    ),
                                    ("escalated", str_or_null(js.escalated.as_deref())),
                                    ("picked_by", str_or_null(js.picked_by.as_deref())),
                                    (
                                        "steps",
                                        Json::Arr(
                                            job.steps.iter().cloned().map(Json::Str).collect(),
                                        ),
                                    ),
                                    (
                                        "ticks",
                                        Json::Arr(
                                            js.ticks.iter().map(|t| Json::Int(*t as i64)).collect(),
                                        ),
                                    ),
                                    (
                                        "asks",
                                        Json::Arr(
                                            job.asks.iter().cloned().map(Json::Str).collect(),
                                        ),
                                    ),
                                    (
                                        "ready_at",
                                        int_or_null(
                                            js.ready_at.and_then(|n| i64::try_from(n).ok()),
                                        ),
                                    ),
                                    (
                                        "finished_at",
                                        int_or_null(
                                            js.finished_at.and_then(|n| i64::try_from(n).ok()),
                                        ),
                                    ),
                                    (
                                        "finished_by",
                                        js.finished_by.as_ref().map_or(Json::Null, actor_json),
                                    ),
                                    ("note", str_or_null(js.note.as_deref())),
                                    (
                                        "plan",
                                        js.plan.as_ref().map_or(Json::Null, |(d, p)| {
                                            obj(vec![
                                                ("design", Json::Str(d.clone())),
                                                ("plan", Json::Str(p.clone())),
                                            ])
                                        }),
                                    ),
                                ])
                            })
                            .collect();
                        obj(vec![
                            ("id", Json::Str(stage.id.clone())),
                            ("name", Json::Str(stage.name.clone())),
                            ("approval", str_or_null(stage.approval.as_deref())),
                            (
                                "status",
                                Json::Str(
                                    st.map_or("not_started", |s| stage_status_word(s.status))
                                        .into(),
                                ),
                            ),
                            (
                                "approved_by",
                                st.map_or(Json::Null, |s| str_or_null(s.approved_by.as_deref())),
                            ),
                            ("jobs", Json::Arr(jobs)),
                        ])
                    })
                    .collect();
                obj(vec![
                    ("id", Json::Str(lane.id.clone())),
                    ("name", Json::Str(lane.name.clone())),
                    ("stages", Json::Arr(stages)),
                ])
            })
            .collect();
        let holds = o
            .holds()
            .into_iter()
            .map(|h| {
                obj(vec![
                    ("job", Json::Str(h.job)),
                    ("field", Json::Str(h.field)),
                    ("design", Json::Str(h.what.design)),
                    ("device", Json::Str(h.what.device)),
                    ("port", str_or_null(h.what.port.as_deref())),
                ])
            })
            .collect();
        let history = o
            .events()
            .iter()
            .enumerate()
            .map(|(i, e)| {
                obj(vec![
                    ("seq", Json::Int(i as i64 + 1)),
                    ("at", Json::Int(e.at as i64)),
                    ("by", actor_json(&e.by)),
                    ("action", Json::Str(action_word(&e.action).into())),
                    ("detail", action_to_json(&e.action)),
                ])
            })
            .collect();
        obj(vec![
            ("id", Json::Str(self.id.clone())),
            ("number", Json::Int(self.number)),
            ("type", Json::Str(self.type_id.clone())),
            ("type_version", Json::Int(i64::from(self.type_version))),
            ("name", Json::Str(def.name.clone())),
            ("code", str_or_null(def.number.as_deref())),
            ("status", Json::Str(status_word(o.status()).into())),
            ("opened_by", Json::Str(o.opened_by().to_string())),
            ("opened_at", Json::Int(self.opened_at)),
            ("answers", answers),
            ("lanes", Json::Arr(lanes)),
            ("holds", Json::Arr(holds)),
            ("history", Json::Arr(history)),
        ])
    }
}

// ---------------------------------------------------------------------------
// What the screens need beyond the engine's state (ADR-0084 pieces 4 and 5)
// ---------------------------------------------------------------------------

fn scalar_json(s: &fathom_orders::Scalar) -> Json {
    match s {
        fathom_orders::Scalar::Text(t) => Json::Str(t.clone()),
        fathom_orders::Scalar::Int(i) => Json::Int(*i),
        fathom_orders::Scalar::Bool(b) => Json::Bool(*b),
    }
}

/// A `when`, as the browser evaluates it to ask a field only when its answer says so. The same
/// fixed comparisons as the file (decision 2); never an expression.
fn condition_json(c: &fathom_orders::Condition) -> Json {
    use fathom_orders::{Compare, Condition};
    match c {
        Condition::All(cs) => obj(vec![(
            "all",
            Json::Arr(cs.iter().map(condition_json).collect()),
        )]),
        Condition::Any(cs) => obj(vec![(
            "any",
            Json::Arr(cs.iter().map(condition_json).collect()),
        )]),
        Condition::Field { field, compare } => {
            let (op, value) = match compare {
                Compare::Is(s) => ("is", scalar_json(s)),
                Compare::IsNot(s) => ("is_not", scalar_json(s)),
                Compare::In(ss) => ("in", Json::Arr(ss.iter().map(scalar_json).collect())),
                Compare::AtLeast(n) => ("at_least", Json::Int(*n)),
                Compare::AtMost(n) => ("at_most", Json::Int(*n)),
                Compare::Set => ("set", Json::Null),
                Compare::NotSet => ("not_set", Json::Null),
            };
            obj(vec![
                ("field", Json::Str(field.clone())),
                ("op", Json::Str(op.into())),
                ("value", value),
            ])
        }
    }
}

fn opt_condition(c: &Option<fathom_orders::Condition>) -> Json {
    c.as_ref().map_or(Json::Null, condition_json)
}

fn strs(items: &[String]) -> Json {
    Json::Arr(items.iter().cloned().map(Json::Str).collect())
}

/// A field, as the order page asks and shows it.
fn field_json(f: &fathom_orders::Field) -> Json {
    obj(vec![
        ("key", Json::Str(f.key.clone())),
        ("label", Json::Str(f.label.clone())),
        ("kind", Json::Str(f.kind.word().into())),
        ("required", Json::Bool(f.required)),
        ("choices", strs(&f.choices)),
        (
            "family",
            f.family.map_or(Json::Null, |fam| {
                Json::Str(
                    match fam {
                        fathom_orders::Family::Ipv4 => "ipv4",
                        fathom_orders::Family::Ipv6 => "ipv6",
                    }
                    .into(),
                )
            }),
        ),
        (
            "size",
            f.size.map_or(Json::Null, |s| Json::Int(i64::from(s))),
        ),
        ("min", f.min.map_or(Json::Null, Json::Int)),
        ("max", f.max.map_or(Json::Null, Json::Int)),
        ("help", str_or_null(f.help.as_deref())),
        ("when", opt_condition(&f.when)),
        ("from_set", str_or_null(f.from_set.as_deref())),
        ("line", Json::Int(f.line as i64)),
    ])
}

fn overdue_json(r: &fathom_orders::OverdueRule) -> Json {
    use fathom_orders::OverdueAction;
    let (action, to) = match &r.action {
        OverdueAction::Escalate(role) => ("escalate", Json::Str(role.clone())),
        OverdueAction::ReassignToQueue => ("reassign", Json::Str("team".into())),
        OverdueAction::ReassignTo(team) => ("reassign", Json::Str(team.clone())),
        OverdueAction::MoveOn => ("move_on", Json::Null),
    };
    obj(vec![
        ("after_minutes", Json::Int(r.after.minutes as i64)),
        ("action", Json::Str(action.into())),
        ("to", to),
    ])
}

fn job_json(j: &fathom_orders::Job) -> Json {
    obj(vec![
        ("id", Json::Str(j.id.clone())),
        ("name", Json::Str(j.name.clone())),
        ("team", Json::Str(j.team.clone())),
        ("steps", strs(&j.steps)),
        ("asks", strs(&j.asks)),
        ("when", opt_condition(&j.when)),
        (
            "due_minutes",
            j.due.map_or(Json::Null, |d| Json::Int(d.minutes as i64)),
        ),
        (
            "overdue",
            Json::Arr(j.overdue.iter().map(overdue_json).collect()),
        ),
        ("optional", Json::Bool(j.optional)),
        ("makes_plan", Json::Bool(j.makes_plan)),
        ("needs", strs(&j.needs)),
        (
            "send_back",
            j.send_back.as_ref().map_or(Json::Null, |sb| {
                obj(vec![
                    ("to", Json::Str(sb.to.clone())),
                    ("label", Json::Str(sb.label.clone())),
                ])
            }),
        ),
        ("reserves", str_or_null(j.reserves.as_deref())),
        ("holds", strs(&j.holds)),
        ("line", Json::Int(j.line as i64)),
    ])
}

/// A definition as the board draws it and the order page asks it: every field, and every lane
/// with its stages and jobs. Team values are what the definition holds: slugs in a file being
/// written, team ids once installed.
pub fn definition_json(def: &Definition) -> Json {
    obj(vec![
        ("id", Json::Str(def.id.clone())),
        ("name", Json::Str(def.name.clone())),
        ("code", str_or_null(def.number.as_deref())),
        (
            "fields",
            Json::Arr(def.fields.iter().map(field_json).collect()),
        ),
        (
            "lanes",
            Json::Arr(
                def.lanes
                    .iter()
                    .map(|lane| {
                        obj(vec![
                            ("id", Json::Str(lane.id.clone())),
                            ("name", Json::Str(lane.name.clone())),
                            ("starts_after", str_or_null(lane.starts_after.as_deref())),
                            ("implicit", Json::Bool(lane.implicit)),
                            ("line", Json::Int(lane.line as i64)),
                            (
                                "stages",
                                Json::Arr(
                                    lane.stages
                                        .iter()
                                        .map(|s| {
                                            obj(vec![
                                                ("id", Json::Str(s.id.clone())),
                                                ("name", Json::Str(s.name.clone())),
                                                ("approval", str_or_null(s.approval.as_deref())),
                                                (
                                                    "jobs",
                                                    Json::Arr(
                                                        s.jobs.iter().map(job_json).collect(),
                                                    ),
                                                ),
                                                ("line", Json::Int(s.line as i64)),
                                            ])
                                        })
                                        .collect(),
                                ),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

/// Every team that stands now, id to `{slug, name}`, for matching slugs and naming teams.
async fn team_names(
    tx: &Transaction<'_>,
    live: &BTreeMap<String, String>,
) -> Result<Json, OrderError> {
    let ids: Vec<String> = live.keys().cloned().collect();
    let rows = tx
        .query("SELECT id, name FROM teams WHERE id = ANY($1)", &[&ids])
        .await?;
    let names: BTreeMap<String, String> = rows.iter().map(|r| (r.get(0), r.get(1))).collect();
    Ok(Json::Obj(
        live.iter()
            .map(|(id, slug)| {
                (
                    id.clone(),
                    obj(vec![
                        ("slug", Json::Str(slug.clone())),
                        (
                            "name",
                            Json::Str(names.get(id).cloned().unwrap_or_else(|| slug.clone())),
                        ),
                    ]),
                )
            })
            .collect(),
    ))
}

/// What a Steward's file reads as, without saving it: every problem with its line, or the
/// definition as the board draws it, the slugs it names and the teams that stand to match them
/// to. A Steward's (the board and the File tab check as the Steward types).
pub async fn check_type(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    source: &str,
    field_sets: &[String],
) -> Result<Json, OrderError> {
    let people = teams::order_people(tx, auth, &BTreeSet::new()).await?;
    if !people.steward {
        return Err(AuthorityError::NotAuthorised.into());
    }
    if source.len() > MAX_SOURCE_BYTES
        || field_sets.len() > MAX_FIELD_SETS
        || field_sets.iter().any(|s| s.len() > MAX_SOURCE_BYTES)
    {
        return Err(OrderError::Malformed("an order type is too large"));
    }
    let teams = team_names(tx, &people.live).await?;
    let (problems, definition, slugs) = match read_type(source, field_sets) {
        Ok(def) => {
            let slugs = strs(
                &def.team_slugs()
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
            );
            (Vec::new(), definition_json(&def), slugs)
        }
        Err(ps) => (ps, Json::Null, Json::Arr(Vec::new())),
    };
    Ok(obj(vec![
        (
            "problems",
            Json::Arr(
                problems
                    .into_iter()
                    .map(|p| {
                        obj(vec![
                            ("line", Json::Int(p.line as i64)),
                            ("message", Json::Str(p.message)),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("definition", definition),
        ("slugs", slugs),
        ("teams", teams),
    ]))
}

/// The teams that stand now, for the type page's slug matching.
pub async fn live_teams(tx: &Transaction<'_>, auth: &Authority<'_>) -> Result<Json, OrderError> {
    let people = teams::order_people(tx, auth, &BTreeSet::new()).await?;
    team_names(tx, &people.live).await
}

/// The order as the order page shows it: [`OrderView::to_json`] plus its definition as asked
/// (fields, and each job's due time, needs and send-back), the caller's standing on the order's
/// teams so the page offers only what the engine would take, the names of the people in it and
/// of its teams. The engine still decides every act; this only saves a person a refusal.
pub async fn describe(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    view: &OrderView,
) -> Result<Json, OrderError> {
    let def = view.order.definition();
    let people = teams::order_people(tx, auth, &teams_of(def)).await?;
    let mut accounts: BTreeSet<String> = BTreeSet::new();
    accounts.insert(view.order.opened_by().to_string());
    accounts.insert(auth.ctx.actor().to_string());
    for e in view.order.events() {
        if let Actor::Person(p) = &e.by {
            accounts.insert(p.clone());
        }
    }
    let accounts: Vec<String> = accounts.into_iter().collect();
    let names = tx
        .query(
            "SELECT a.id, a.display_name FROM memberships m \
               JOIN accounts a ON a.id = m.account_id \
              WHERE m.organisation_id = $1 AND a.id = ANY($2)",
            &[&auth.ctx.tenant().to_string(), &accounts],
        )
        .await?;
    let you = obj(vec![
        ("account", Json::Str(auth.ctx.actor().to_string())),
        ("steward", Json::Bool(people.steward)),
        (
            "teams",
            Json::Obj(
                people
                    .standing
                    .iter()
                    .map(|(team, s)| {
                        (
                            team.clone(),
                            obj(vec![
                                ("on", Json::Bool(s.member || !s.roles.is_empty())),
                                (
                                    "roles",
                                    Json::Arr(s.roles.iter().cloned().map(Json::Str).collect()),
                                ),
                                (
                                    "powers",
                                    Json::Arr(
                                        s.powers
                                            .iter()
                                            .map(|p| Json::Str(p.as_str().into()))
                                            .collect(),
                                    ),
                                ),
                            ]),
                        )
                    })
                    .collect(),
            ),
        ),
    ]);
    let Json::Obj(mut m) = view.to_json() else {
        unreachable!("an order is an object")
    };
    m.insert("definition".into(), definition_json(def));
    m.insert("you".into(), you);
    m.insert(
        "people".into(),
        Json::Obj(
            names
                .iter()
                .map(|r| (r.get::<_, String>(0), Json::Str(r.get::<_, String>(1))))
                .collect(),
        ),
    );
    m.insert("teams".into(), team_names(tx, &people.live).await?);
    Ok(Json::Obj(m))
}

/// The display names of the people who opened `lines`, for the list of orders.
pub async fn opener_names(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    lines: &[OrderLine],
) -> Result<BTreeMap<String, String>, OrderError> {
    let accounts: Vec<String> = lines
        .iter()
        .map(|l| l.opened_by.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if accounts.is_empty() {
        return Ok(BTreeMap::new());
    }
    Ok(tx
        .query(
            "SELECT a.id, a.display_name FROM memberships m \
               JOIN accounts a ON a.id = m.account_id \
              WHERE m.organisation_id = $1 AND a.id = ANY($2)",
            &[&auth.ctx.tenant().to_string(), &accounts],
        )
        .await?
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect())
}

/// Finishes, as the engine, every `makes: plan` job whose linked plan is now recorded in its
/// design (ADR-0084 decision 4 and 19: "the job is done when the plan is recorded"). The plan's
/// stage is read from the estate index, which the server rebuilds after each accepted save, so
/// this asks nothing of the browser. Run before an order is shown or acted on; a job whose plan
/// is not in the index yet simply waits. Each finish is one sealed event like any other.
/// What the engine does by itself before anyone reads or acts on an order: overdue rules whose time
/// has come (decision 11), then plans that were recorded. The order is locked by the caller.
///
/// **On read, and on a timer (ADR-0092).** Whenever anyone in the organisation opens the Work tab,
/// an order or acts on one, the clock is checked here first. A timer on the server ([`spawn_clock`])
/// also carries out due rules when nobody looks: it reads only each order's plain next-due time,
/// and opens an order as the system account only once that time has passed. Either way each rule is
/// recorded at the moment it fell due, not when it was noticed, and carried out once, in order
/// (decision 11's catch-up); the order's row lock makes the two take turns.
async fn catch_up(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    view: &mut OrderView,
) -> Result<(), OrderError> {
    catch_up_overdue(tx, auth, view).await?;
    catch_up_plans(tx, auth, view).await
}

async fn catch_up_overdue(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    view: &mut OrderView,
) -> Result<(), OrderError> {
    let now = now_unix().max(0) as u64;
    // Each pass fires the earliest rule due; the next rule of that job is listed once it has fired.
    // Bounded by the number of rules in the order.
    let bound: usize = view
        .order
        .definition()
        .jobs()
        .map(|j| j.overdue.len())
        .sum();
    for _ in 0..bound {
        let Some((job, rule, when)) = view.order.overdue_due(now).into_iter().next() else {
            break;
        };
        if view.order.events().len() as i64 >= MAX_EVENTS {
            break;
        }
        let last = view.order.events().last().map_or(0, |e| e.at);
        let event = Event {
            at: when.max(last),
            by: Actor::Engine,
            action: Action::Overdue { job, rule },
        };
        if view.order.apply(event, &AsNobody).is_err() {
            break;
        }
        let seq = i32::try_from(view.order.events().len()).map_err(|_| corrupt("order history"))?;
        let stored = view.order.events().last().cloned().expect("just applied");
        store_event(tx, auth, &view.id, seq, &stored).await?;
        store_standing(tx, auth, view, now as i64).await?;
    }
    Ok(())
}

async fn catch_up_plans(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    view: &mut OrderView,
) -> Result<(), OrderError> {
    if view.order.status() != OrderStatus::Open {
        return Ok(());
    }
    let waiting: Vec<(String, String, String)> = view
        .order
        .definition()
        .jobs()
        .filter(|j| j.makes_plan)
        .filter_map(|j| {
            let st = view.order.job(&j.id)?;
            if st.status != JobStatus::Ready {
                return None;
            }
            st.plan
                .as_ref()
                .map(|(d, p)| (j.id.clone(), d.clone(), p.clone()))
        })
        .collect();
    if waiting.is_empty() {
        return Ok(());
    }
    let tenant = auth.ctx.tenant().to_string();
    let keys = crate::estate::IndexKeys::derive(auth.tenant_key, &tenant);
    for (job, design, plan) in waiting {
        let row = crate::estate::one_row(tx, &keys, &tenant, &design, &plan)
            .await
            .map_err(|_| corrupt("estate index"))?;
        let recorded = matches!(
            row.as_ref().and_then(|r| match r {
                Json::Obj(m) => m.get("work"),
                _ => None,
            }),
            Some(Json::Obj(w)) if w.get("state") == Some(&Json::Str("recorded".into()))
        );
        if !recorded {
            continue;
        }
        let last = view.order.events().last().map_or(0, |e| e.at);
        let event = Event {
            at: (now_unix().max(0) as u64).max(last),
            by: Actor::Engine,
            action: Action::Finish { job },
        };
        // The engine refuses when steps are left unticked or an answer is missing; then the job
        // stays ready and says why when someone looks.
        if view.order.apply(event, &AsNobody).is_err() {
            continue;
        }
        let seq = i32::try_from(view.order.events().len()).map_err(|_| corrupt("order history"))?;
        let stored = view.order.events().last().cloned().expect("just applied");
        store_event(tx, auth, &view.id, seq, &stored).await?;
        store_standing(tx, auth, view, stored.at as i64).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The clock's timer (ADR-0092)
// ---------------------------------------------------------------------------

/// How often the timer looks for due rules. Rules are written in minutes, so a minute is as late
/// as a rule can be carried out while the server is up.
pub const CLOCK_LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// At most this many orders are opened in one pass; the rest wait for the next minute.
pub const CLOCK_ORDERS_PER_PASS: i64 = 200;

/// Turn on `app.order_clock_custody` (`0081`): read which open orders have a rule due, across
/// organisations. No policy lets it write, and it names one table.
async fn enter_clock_custody(tx: &Transaction<'_>) -> Result<(), OrderError> {
    tx.execute(
        "SELECT set_config('app.design_capability', 'no', true)",
        &[],
    )
    .await?;
    tx.execute(
        "SELECT set_config('app.order_clock_custody', 'yes', true)",
        &[],
    )
    .await?;
    Ok(())
}

/// What one pass of [`clock_due`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Clocked {
    /// Orders the timer opened and carried at least one rule out on.
    pub moved: usize,
    /// Orders it could not open or store; each is logged and tried again next pass.
    pub failed: usize,
}

/// Carry out every overdue rule that is due, on every open order whose next-due time has passed,
/// each in its own transaction as the system account. The server always passes `None`; a test
/// passes its own organisation so it does not touch orders other tests opened.
pub async fn clock_due(
    pool: &deadpool_postgres::Pool,
    ring: &KeyRing,
    watch: &EpochWatch,
    only: Option<&str>,
) -> Result<Clocked, OrderError> {
    let now = now_unix();
    let due = {
        let mut client = pool.get().await.map_err(DesignError::from)?;
        let tx = client.transaction().await?;
        enter_clock_custody(&tx).await?;
        let rows = tx
            .query(
                "SELECT organisation_id, id FROM orders \
                 WHERE status = 'open' AND next_overdue_at IS NOT NULL AND next_overdue_at <= $1 \
                   AND ($2::text IS NULL OR organisation_id = $2) \
                 ORDER BY next_overdue_at, organisation_id, id \
                 LIMIT $3",
                &[&now, &only, &CLOCK_ORDERS_PER_PASS],
            )
            .await?;
        tx.commit().await?;
        rows.iter()
            .map(|r| (r.get::<_, String>(0), r.get::<_, String>(1)))
            .collect::<Vec<_>>()
    };
    let mut done = Clocked::default();
    for (organisation, order) in due {
        match clock_one(pool, ring, watch, &organisation, &order, now).await {
            Ok(true) => done.moved += 1,
            Ok(false) => {}
            Err(e) => {
                done.failed += 1;
                tracing::warn!(
                    organisation = %organisation,
                    order = %order,
                    error = ?e,
                    "the overdue clock could not carry out a due rule on this order; it will try \
                     again in a minute, and anyone opening the order carries it out too"
                );
            }
        }
    }
    Ok(done)
}

/// One order: opened under its own organisation as the system account, its due rules carried out,
/// and its next-due time stored, in one transaction. `false` when nothing was left to do (someone
/// opened it first, or it closed).
async fn clock_one(
    pool: &deadpool_postgres::Pool,
    ring: &KeyRing,
    watch: &EpochWatch,
    organisation: &str,
    order: &str,
    now: i64,
) -> Result<bool, OrderError> {
    let tenant: crate::repo::OrganisationId = organisation
        .parse()
        .map_err(|_| corrupt("an order's organisation"))?;
    let mut client = pool.get().await.map_err(DesignError::from)?;
    let tx = client.transaction().await?;
    let ctx = crate::repo::open_clock_context(&tx, tenant)
        .await
        .map_err(DesignError::from)?;
    // Still open and still due, read again under the organisation's own policy and locked, before
    // any key is fetched: an order someone has just caught up, or that has closed, is left alone.
    let still = tx
        .query_opt(
            "SELECT 1 FROM orders \
             WHERE organisation_id = $1 AND id = $2 AND status = 'open' \
               AND next_overdue_at IS NOT NULL AND next_overdue_at <= $3 \
             FOR UPDATE",
            &[&organisation, &order, &now],
        )
        .await?;
    if still.is_none() {
        return Ok(false);
    }
    let tenant_key = keys::tenant_key(&tx, ring, &ctx).await?;
    let auth = Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch,
    };
    let mut view = load(&tx, &auth, order, true).await?;
    let before = view.order.events().len();
    catch_up_overdue(&tx, &auth, &mut view).await?;
    let moved = view.order.events().len() > before;
    if !moved && view.next_kept != next_overdue_at(&view.order) {
        // Nothing fired (the order type's rules were changed under it, say): store the time the
        // order really has, so it is not picked again every minute.
        tx.execute(
            "UPDATE orders SET next_overdue_at = $3 \
             WHERE organisation_id = $1 AND id = $2 AND status = 'open'",
            &[&organisation, &order, &next_overdue_at(&view.order)],
        )
        .await?;
    }
    tx.commit().await?;
    Ok(moved)
}

/// Run [`clock_due`] every [`CLOCK_LOOK_EVERY`], for as long as the server runs. A failed pass is
/// logged and tried again next time; it never stops the server.
pub fn spawn_clock(
    pool: deadpool_postgres::Pool,
    ring: std::sync::Arc<KeyRing>,
    watch: std::sync::Arc<EpochWatch>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match clock_due(&pool, &ring, &watch, None).await {
                Ok(Clocked {
                    moved: 0,
                    failed: 0,
                }) => {}
                Ok(done) => tracing::info!(
                    moved = done.moved,
                    failed = done.failed,
                    "the overdue clock carried out due rules"
                ),
                Err(e) => tracing::warn!(error = ?e, "the overdue clock could not run"),
            }
            tokio::time::sleep(CLOCK_LOOK_EVERY).await;
        }
    })
}

/// The engine's own acts ask nothing of people.
struct AsNobody;

impl People for AsNobody {
    fn on_team(&self, _: &str, _: &str) -> bool {
        false
    }
    fn has_power(&self, _: &str, _: &str, _: &str) -> bool {
        false
    }
    fn has_role(&self, _: &str, _: &str, _: &str) -> bool {
        false
    }
    fn is_steward(&self, _: &str) -> bool {
        false
    }
}
