//! Inventory views shared with the organisation (migration `0105`, INV-1, card r164 Q4).
//!
//! A saved view is a kind, a filter line and its sorts. "Mine" stays in one browser; a view
//! shared with "Everyone in the organisation" is kept here. Shaped exactly like
//! [`crate::faceplate_templates`]: the name, kind, line and sorts are one JSON blob sealed under
//! the organisation content key, with tenant, view id, maker and key epoch in the associated
//! data. There is no plaintext copy, no chain entry, and it is never a design field.
//!
//! Anyone holding `draw` somewhere in the organisation may share one; its maker (while they still
//! draw) or a Steward may rename or remove it ([`crate::field_defs::may_change_shared`]). A
//! rename seals the same view under a new id, keeping its maker, and deletes the old row in the
//! same transaction: the app role holds no UPDATE on the table.
//!
//! A view may instead be shared with one design (sign-off d48, migration `0200`): listed to whoever
//! may read that design, made by whoever may draw on it, and changed by its maker (while they still
//! draw on it) or a Steward. Its associated data binds the design id, so a row moved to another
//! design or to the organisation's list does not open. The organisation's list reads only rows
//! without a design.
//!
//! The server never reads the line: the browser's own query parser does, and names any term it
//! cannot read (a field since removed, say). Here it is only held to a length and kept free of
//! control and invisible characters.

use std::collections::BTreeMap;

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::authority::Capability;
use crate::corrections;
use crate::crypto;
use crate::designs::DesignError;
use crate::field_defs::{is_unsafe_char, may_change_shared, require_draw, tidy_text};
use crate::grants::{self, Authority, AuthorityError};
use crate::keys;
use crate::repo::DesignId;

const AAD_VIEW: &[u8] = b"fathom/shared-view/v1";
/// A view shared with one design: a label of its own, so neither kind of row opens as the other.
const AAD_DESIGN_VIEW: &[u8] = b"fathom/shared-view/design/v1";

/// Per organisation, so a loop of saves cannot grow the list.
pub const MAX_VIEWS: i64 = 500;
pub const MAX_NAME_CHARS: usize = 100;
/// A kind is one of the side list's words (`client/src/components/inventory/kinds.ts`).
const MAX_KIND_CHARS: usize = 32;
/// The filter line. Long enough for any line a person types; short enough to stay a line.
pub const MAX_LINE_CHARS: usize = 2000;
/// A list sorts by at most this many columns (shift-click adds one).
pub const MAX_SORTS: usize = 8;
/// A column key: a core key, `tags`, or `field:<definition id>`.
const MAX_SORT_KEY_CHARS: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortKey {
    pub key: String,
    pub descending: bool,
}

/// What a person saved: everything here is sealed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewBody {
    pub name: String,
    pub kind: String,
    pub line: String,
    pub sorts: Vec<SortKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedView {
    pub id: String,
    pub body: ViewBody,
    pub created_by: String,
    /// The design it is shared with; `None` for the organisation's list.
    pub design: Option<String>,
    /// The caller may rename or remove it: its maker, or a Steward. A hint for the browser's
    /// menu only; every rename and removal is decided again.
    pub may_change: bool,
}

fn bad(why: &'static str) -> DesignError {
    DesignError::InvalidSharedView(why)
}

impl SortKey {
    fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        m.insert("key".to_string(), Json::Str(self.key.clone()));
        m.insert(
            "dir".to_string(),
            Json::Str(if self.descending { "desc" } else { "asc" }.to_string()),
        );
        Json::Obj(m)
    }

    fn from_json(j: Json) -> Result<Self, DesignError> {
        const WHY: &str = "a sort is {key, dir}: a column key of 1 to 80 letters, digits, :, _, - \
                           or ., and dir asc or desc";
        let Json::Obj(mut m) = j else {
            return Err(bad(WHY));
        };
        if m.len() != 2 {
            return Err(bad(WHY));
        }
        let key = match m.remove("key") {
            Some(Json::Str(s)) if is_sort_key(&s) => s,
            _ => return Err(bad(WHY)),
        };
        let descending = match m.remove("dir") {
            Some(Json::Str(s)) if s == "asc" => false,
            Some(Json::Str(s)) if s == "desc" => true,
            _ => return Err(bad(WHY)),
        };
        Ok(Self { key, descending })
    }
}

fn is_sort_key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_SORT_KEY_CHARS
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-' | b'.'))
}

fn is_kind(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_KIND_CHARS
        && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
}

pub fn clean_name(raw: &str) -> Result<String, DesignError> {
    tidy_text(raw, MAX_NAME_CHARS).ok_or_else(|| {
        bad("a view name is 1 to 100 characters, without control or invisible characters")
    })
}

/// The line is kept as typed (spaces inside quotes matter to the parser), trimmed at the ends.
/// Empty is allowed: a view may be only a sort.
pub fn clean_line(raw: &str) -> Result<String, DesignError> {
    let t = raw.trim();
    if t.chars().any(is_unsafe_char) || t.chars().count() > MAX_LINE_CHARS {
        return Err(bad(
            "a filter line is at most 2000 characters, without control or invisible characters",
        ));
    }
    Ok(t.to_string())
}

impl ViewBody {
    /// A body from a request's fields, every rule checked.
    pub fn new(name: &str, kind: &str, line: &str, sorts: Vec<Json>) -> Result<Self, DesignError> {
        let name = clean_name(name)?;
        if !is_kind(kind) {
            return Err(bad("a view's kind is one of the side list's words"));
        }
        let line = clean_line(line)?;
        if sorts.len() > MAX_SORTS {
            return Err(bad("a view sorts by at most 8 columns"));
        }
        let sorts = sorts
            .into_iter()
            .map(SortKey::from_json)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            name,
            kind: kind.to_string(),
            line,
            sorts,
        })
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut m = BTreeMap::new();
        m.insert("name".to_string(), Json::Str(self.name.clone()));
        m.insert("kind".to_string(), Json::Str(self.kind.clone()));
        m.insert("q".to_string(), Json::Str(self.line.clone()));
        m.insert(
            "sorts".to_string(),
            Json::Arr(self.sorts.iter().map(SortKey::to_json).collect()),
        );
        Json::Obj(m).to_canonical_bytes()
    }

    fn from_bytes(plain: &[u8]) -> Result<Self, DesignError> {
        let corrupt = || DesignError::Corrupt("shared view");
        let Ok(Json::Obj(mut m)) = Json::parse_canonical(plain) else {
            return Err(corrupt());
        };
        let (Some(Json::Str(name)), Some(Json::Str(kind)), Some(Json::Str(line))) =
            (m.remove("name"), m.remove("kind"), m.remove("q"))
        else {
            return Err(corrupt());
        };
        let sorts = match m.remove("sorts") {
            Some(Json::Arr(items)) => items
                .into_iter()
                .map(SortKey::from_json)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| corrupt())?,
            _ => return Err(corrupt()),
        };
        Ok(Self {
            name,
            kind,
            line,
            sorts,
        })
    }
}

impl SharedView {
    pub fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), Json::Str(self.id.clone()));
        m.insert("name".to_string(), Json::Str(self.body.name.clone()));
        m.insert("kind".to_string(), Json::Str(self.body.kind.clone()));
        m.insert("q".to_string(), Json::Str(self.body.line.clone()));
        m.insert(
            "sorts".to_string(),
            Json::Arr(self.body.sorts.iter().map(SortKey::to_json).collect()),
        );
        m.insert("createdBy".to_string(), Json::Str(self.created_by.clone()));
        if let Some(d) = &self.design {
            m.insert("design".to_string(), Json::Str(d.clone()));
        }
        m.insert("mayChange".to_string(), Json::Bool(self.may_change));
        Json::Obj(m)
    }
}

fn aad(tenant: &str, id: &str, created_by: &str, epoch: i32, design: Option<&str>) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(
        &mut a,
        if design.is_some() {
            AAD_DESIGN_VIEW
        } else {
            AAD_VIEW
        },
    );
    crypto::lp(&mut a, tenant.as_bytes());
    crypto::lp(&mut a, id.as_bytes());
    crypto::lp(&mut a, created_by.as_bytes());
    crypto::u32_le(&mut a, epoch as u32);
    if let Some(d) = design {
        crypto::lp(&mut a, d.as_bytes());
    }
    a
}

/// What a row holds once opened.
struct Opened {
    id: String,
    created_by: String,
    design: Option<String>,
    body: ViewBody,
}

/// One row opened. The caller passes a key cache so a list asks for each epoch's key once.
async fn open_row(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    keys_by_epoch: &mut BTreeMap<i32, crypto::Key32>,
    row: &tokio_postgres::Row,
) -> Result<Opened, DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let id: String = row.get(0);
    let created_by: String = row.get(1);
    let epoch: i32 = row.get(2);
    let design: Option<String> = row.get(5);
    if let std::collections::btree_map::Entry::Vacant(slot) = keys_by_epoch.entry(epoch) {
        slot.insert(keys::org_content_key_at_epoch(tx, auth.ctx, auth.tenant_key, epoch).await?);
    }
    let nonce: [u8; crypto::NONCE_LEN] = row
        .get::<_, Vec<u8>>(4)
        .try_into()
        .map_err(|_| DesignError::Corrupt("shared view nonce"))?;
    let plain = crypto::open(
        &keys_by_epoch[&epoch],
        &nonce,
        &row.get::<_, Vec<u8>>(3),
        &aad(&tenant, &id, &created_by, epoch, design.as_deref()),
    )
    .map_err(|_| DesignError::Refused)?;
    Ok(Opened {
        id,
        created_by,
        design,
        body: ViewBody::from_bytes(&plain)?,
    })
}

const SELECT_ROW: &str =
    "SELECT id, created_by, key_epoch, ciphertext, nonce, design_id FROM shared_views";

/// Every view shared with the organisation, oldest first. Any member may read; the caller has
/// already opened a tenant context.
pub async fn list(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<Vec<SharedView>, DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let rows = tx
        .query(
            &format!(
                "{SELECT_ROW} WHERE organisation_id = $1 AND design_id IS NULL ORDER BY created_at, id"
            ),
            &[&tenant],
        )
        .await?;
    open_list(tx, auth, &rows).await
}

/// Every view shared with one design, oldest first. Needs `read` on the design; a design that is
/// not there is refused as one the caller may not read.
pub async fn list_for_design(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<Vec<SharedView>, DesignError> {
    corrections::authorise(tx, auth, design, Capability::Read).await?;
    corrections::require_design(tx, auth, design).await?;
    let rows = tx
        .query(
            &format!(
                "{SELECT_ROW} WHERE organisation_id = $1 AND design_id = $2 ORDER BY created_at, id"
            ),
            &[&auth.ctx.tenant().to_string(), &design.to_string()],
        )
        .await?;
    open_list(tx, auth, &rows).await
}

async fn open_list(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    rows: &[tokio_postgres::Row],
) -> Result<Vec<SharedView>, DesignError> {
    // `mayChange` is a hint: a maker who lost `draw` still sees it and is refused on acting.
    let steward = if rows.is_empty() {
        false
    } else {
        grants::is_steward(tx, auth)
            .await
            .map_err(DesignError::Authority)?
    };
    let me = auth.ctx.actor().to_string();
    let mut keys_by_epoch = BTreeMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let o = open_row(tx, auth, &mut keys_by_epoch, row).await?;
        let may_change = steward || o.created_by == me;
        out.push(SharedView {
            id: o.id,
            body: o.body,
            created_by: o.created_by,
            design: o.design,
            may_change,
        });
    }
    Ok(out)
}

/// The organisation's list is changed one transaction at a time (0076's reason: `FOR UPDATE`
/// needs an UPDATE grant the app role does not hold).
async fn lock_list(tx: &Transaction<'_>, tenant: &str) -> Result<(), DesignError> {
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext($1))",
        &[&format!("shared_views:{tenant}")],
    )
    .await?;
    Ok(())
}

/// The row, once the caller is known to be its maker (still drawing, on its design when it has
/// one) or a Steward. Refused the same way whether it exists or not; a Steward is told "no such
/// view".
async fn row_to_change(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
) -> Result<tokio_postgres::Row, DesignError> {
    let row = tx
        .query_opt(
            &format!("{SELECT_ROW} WHERE organisation_id = $1 AND id = $2"),
            &[&auth.ctx.tenant().to_string(), &id],
        )
        .await?;
    let maker = row.as_ref().map(|r| r.get::<_, String>(1));
    let design = row.as_ref().and_then(|r| r.get::<_, Option<String>>(5));
    if let Some(design) = design {
        let steward = grants::is_steward(tx, auth)
            .await
            .map_err(DesignError::Authority)?;
        if !steward {
            if maker.as_deref() != Some(auth.ctx.actor().to_string().as_str()) {
                return Err(DesignError::Authority(AuthorityError::NotAuthorised));
            }
            let design: DesignId = design
                .parse()
                .map_err(|_| DesignError::Corrupt("shared view design id"))?;
            corrections::authorise(tx, auth, design, Capability::Draw).await?;
        }
        return row.ok_or(DesignError::NoSuchSharedView);
    }
    if may_change_shared(tx, auth, maker.as_deref()).await? {
        row.ok_or(DesignError::NoSuchSharedView)
    } else {
        Err(DesignError::NoSuchSharedView)
    }
}

async fn insert(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    created_by: &str,
    body: &ViewBody,
    design: Option<&str>,
) -> Result<String, DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let id = crate::ids::new_ulid().to_string();
    let key = keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?;
    let nonce = crypto::random_nonce()?;
    let ciphertext = crypto::seal(
        &key.key,
        &nonce,
        &body.to_bytes(),
        &aad(&tenant, &id, created_by, key.epoch, design),
    )?;
    keys::count_write_under_org_content_key(tx, &tenant, key.epoch).await?;
    tx.execute(
        "INSERT INTO shared_views \
         (organisation_id, id, created_by, key_epoch, ciphertext, nonce, design_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        &[
            &tenant,
            &id,
            &created_by,
            &key.epoch,
            &ciphertext,
            &nonce.to_vec(),
            &design,
        ],
    )
    .await?;
    Ok(id)
}

/// Share a view with the organisation. Needs `draw` somewhere in it.
pub async fn create(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    body: ViewBody,
) -> Result<SharedView, DesignError> {
    require_draw(tx, auth).await?;
    create_row(tx, auth, body, None).await
}

/// Share a view with one design. Needs `draw` on that design.
pub async fn create_for_design(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    body: ViewBody,
) -> Result<SharedView, DesignError> {
    corrections::authorise(tx, auth, design, Capability::Draw).await?;
    corrections::require_design(tx, auth, design).await?;
    create_row(tx, auth, body, Some(design.to_string())).await
}

/// The organisation's limit counts both kinds of row: a loop of design saves cannot grow it either.
async fn create_row(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    body: ViewBody,
    design: Option<String>,
) -> Result<SharedView, DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    lock_list(tx, &tenant).await?;
    let count: i64 = tx
        .query_one(
            "SELECT count(*) FROM shared_views WHERE organisation_id = $1",
            &[&tenant],
        )
        .await?
        .get(0);
    if count >= MAX_VIEWS {
        return Err(bad(
            "this organisation has reached its limit of 500 shared views; remove one first",
        ));
    }
    let actor = auth.ctx.actor().to_string();
    let id = insert(tx, auth, &actor, &body, design.as_deref()).await?;
    Ok(SharedView {
        id,
        body,
        created_by: actor,
        design,
        may_change: true,
    })
}

/// Rename a view: its maker (while they draw) or a Steward. The view keeps its maker and gets a
/// new id; the old row goes in the same transaction.
pub async fn rename(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    name: &str,
) -> Result<SharedView, DesignError> {
    let name = clean_name(name)?;
    let tenant = auth.ctx.tenant().to_string();
    lock_list(tx, &tenant).await?;
    let row = row_to_change(tx, auth, id).await?;
    let Opened {
        created_by,
        design,
        mut body,
        ..
    } = open_row(tx, auth, &mut BTreeMap::new(), &row).await?;
    body.name = name;
    tx.execute(
        "DELETE FROM shared_views WHERE organisation_id = $1 AND id = $2",
        &[&tenant, &id],
    )
    .await?;
    let new_id = insert(tx, auth, &created_by, &body, design.as_deref()).await?;
    Ok(SharedView {
        id: new_id,
        body,
        created_by,
        design,
        may_change: true,
    })
}

/// Remove a view: its maker (while they draw) or a Steward.
pub async fn remove(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
) -> Result<(), DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    lock_list(tx, &tenant).await?;
    row_to_change(tx, auth, id).await?;
    tx.execute(
        "DELETE FROM shared_views WHERE organisation_id = $1 AND id = $2",
        &[&tenant, &id],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sort(key: &str, dir: &str) -> Json {
        let mut m = BTreeMap::new();
        m.insert("key".to_string(), Json::Str(key.to_string()));
        m.insert("dir".to_string(), Json::Str(dir.to_string()));
        Json::Obj(m)
    }

    #[test]
    fn a_view_round_trips_through_the_sealed_body() {
        let body = ViewBody::new(
            "  Overdue   repairs ",
            "parts",
            "  state:in_repair due<2026-12-01 name:\"a  b\" ",
            vec![
                sort("due", "asc"),
                sort("field:01JABCDEFGHJKMNPQRSTVWXYZ0", "desc"),
            ],
        )
        .unwrap();
        assert_eq!(body.name, "Overdue repairs");
        // The line keeps the spaces inside its quotes.
        assert_eq!(body.line, "state:in_repair due<2026-12-01 name:\"a  b\"");
        assert_eq!(ViewBody::from_bytes(&body.to_bytes()).unwrap(), body);
        assert!(body.sorts[1].descending);
    }

    #[test]
    fn a_bad_kind_sort_or_line_is_refused() {
        assert!(ViewBody::new("v", "Devices", "", vec![]).is_err());
        assert!(ViewBody::new("v", "", "", vec![]).is_err());
        assert!(ViewBody::new("v", "devices", "a\u{202E}b", vec![]).is_err());
        assert!(ViewBody::new("v", "devices", &"x".repeat(2001), vec![]).is_err());
        assert!(ViewBody::new("v", "devices", &"x".repeat(2000), vec![]).is_ok());
        assert!(ViewBody::new("v", "devices", "", vec![sort("name", "up")]).is_err());
        assert!(ViewBody::new("v", "devices", "", vec![sort("na me", "asc")]).is_err());
        let nine: Vec<Json> = (0..9).map(|_| sort("name", "asc")).collect();
        assert!(ViewBody::new("v", "devices", "", nine).is_err());
        let mut extra = sort("name", "asc");
        if let Json::Obj(m) = &mut extra {
            m.insert("secret".to_string(), Json::Str("x".to_string()));
        }
        assert!(ViewBody::new("v", "devices", "", vec![extra]).is_err());
    }

    #[test]
    fn names_refuse_invisible_characters_and_overlong_text() {
        assert!(clean_name("").is_err());
        assert!(clean_name("a\u{200B}b").is_err());
        assert!(clean_name(&"n".repeat(101)).is_err());
        assert!(clean_name(&"n".repeat(100)).is_ok());
    }
}
