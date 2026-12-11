//! The organisation's tag list (migration `0160`, sign-off d86; ADR-0059 as amended).
//!
//! A design keeps its own tags (ADR-0059): anyone with Draw makes one there. This list is the
//! organisation's, kept by its Stewards: each tag's name and a one-line meaning, sealed under
//! the organisation content key with tenant, tag id, maker and key epoch in the associated
//! data, as faceplate templates are. An organisation tag is the same tag as every design tag
//! whose name folds to the same key ([`fathom_workspace::tags::tag_key`]); nothing in a design
//! points at a row, so the list never needs a schema field.
//!
//! Every member reads the list, so Add tag can offer it. Only the organisation's Steward (the
//! organisation-root grant, [`grants::is_steward`]) adds, renames, explains or deletes. A rename
//! or delete also reaches every design (pick A); that part is the route's
//! (`design_api/tag_routes.rs`), one change per design in the Steward's name.

use std::collections::BTreeMap;

use deadpool_postgres::Transaction;
use fathom_canon::Json;
use fathom_workspace::tags::tag_key;

use crate::crypto;
use crate::designs::DesignError;
use crate::field_defs::clean_words;
use crate::grants::{self, Authority, AuthorityError};
use crate::keys;

const AAD_TAG: &[u8] = b"fathom/organisation-tag/v1";

/// ADR-0059 decision 5: a tag name is 1 to 64 characters.
pub const MAX_NAME_CHARS: usize = 64;
pub const MAX_MEANING_CHARS: usize = 200;
/// Per organisation, so a loop of saves cannot grow the list.
pub const MAX_TAGS: usize = 500;

const BAD_NAME: &str = "a tag name is 1 to 64 characters, without control or invisible characters";
const BAD_MEANING: &str =
    "a tag's meaning is at most 200 characters, without control or invisible characters";
const TAKEN: &str = "the organisation's list already holds a tag of that name";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrgTag {
    pub id: String,
    pub name: String,
    pub meaning: Option<String>,
    pub created_by: String,
}

impl OrgTag {
    pub fn key(&self) -> String {
        tag_key(&self.name)
    }

    pub fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), Json::Str(self.id.clone()));
        m.insert("name".to_string(), Json::Str(self.name.clone()));
        m.insert(
            "meaning".to_string(),
            self.meaning.clone().map(Json::Str).unwrap_or(Json::Null),
        );
        m.insert("createdBy".to_string(), Json::Str(self.created_by.clone()));
        Json::Obj(m)
    }
}

pub fn clean_name(raw: &str) -> Result<String, DesignError> {
    clean_words(raw, MAX_NAME_CHARS).ok_or(DesignError::InvalidTag(BAD_NAME))
}

/// An empty meaning is none.
pub fn clean_meaning(raw: Option<&str>) -> Result<Option<String>, DesignError> {
    match raw {
        None => Ok(None),
        Some(r) if r.trim().is_empty() => Ok(None),
        Some(r) => clean_words(r, MAX_MEANING_CHARS)
            .map(Some)
            .ok_or(DesignError::InvalidTag(BAD_MEANING)),
    }
}

fn aad(tenant: &str, id: &str, created_by: &str, epoch: i32) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(&mut a, AAD_TAG);
    crypto::lp(&mut a, tenant.as_bytes());
    crypto::lp(&mut a, id.as_bytes());
    crypto::lp(&mut a, created_by.as_bytes());
    crypto::u32_le(&mut a, epoch as u32);
    a
}

fn body_bytes(name: &str, meaning: Option<&str>) -> Vec<u8> {
    let mut body = BTreeMap::new();
    body.insert("name".to_string(), Json::Str(name.to_string()));
    body.insert(
        "meaning".to_string(),
        meaning
            .map(|r| Json::Str(r.to_string()))
            .unwrap_or(Json::Null),
    );
    Json::Obj(body).to_canonical_bytes()
}

fn open_body(plain: &[u8]) -> Result<(String, Option<String>), DesignError> {
    let corrupt = || DesignError::Corrupt("organisation tag");
    let Ok(Json::Obj(mut m)) = Json::parse_canonical(plain) else {
        return Err(corrupt());
    };
    let name = match m.remove("name") {
        Some(Json::Str(s)) => s,
        _ => return Err(corrupt()),
    };
    let meaning = match m.remove("meaning") {
        Some(Json::Str(s)) => Some(s),
        Some(Json::Null) => None,
        _ => return Err(corrupt()),
    };
    Ok((name, meaning))
}

/// Every tag in the organisation's list, by name. Any member may read; the caller has already
/// opened a tenant context.
pub async fn list(tx: &Transaction<'_>, auth: &Authority<'_>) -> Result<Vec<OrgTag>, DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let rows = tx
        .query(
            "SELECT id, created_by, key_epoch, ciphertext, nonce FROM organisation_tags \
             WHERE organisation_id = $1 ORDER BY created_at, id",
            &[&tenant],
        )
        .await?;
    let mut keys_by_epoch: BTreeMap<i32, crypto::Key32> = BTreeMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let id: String = row.get(0);
        let created_by: String = row.get(1);
        let epoch: i32 = row.get(2);
        if let std::collections::btree_map::Entry::Vacant(slot) = keys_by_epoch.entry(epoch) {
            slot.insert(
                keys::org_content_key_at_epoch(tx, auth.ctx, auth.tenant_key, epoch).await?,
            );
        }
        let nonce: [u8; crypto::NONCE_LEN] = row
            .get::<_, Vec<u8>>(4)
            .try_into()
            .map_err(|_| DesignError::Corrupt("organisation tag nonce"))?;
        let plain = crypto::open(
            &keys_by_epoch[&epoch],
            &nonce,
            &row.get::<_, Vec<u8>>(3),
            &aad(&tenant, &id, &created_by, epoch),
        )
        .map_err(|_| DesignError::Refused)?;
        let (name, meaning) = open_body(&plain)?;
        out.push(OrgTag {
            id,
            name,
            meaning,
            created_by,
        });
    }
    out.sort_by_key(OrgTag::key);
    Ok(out)
}

/// Refused unless the caller is the organisation's Steward.
pub async fn require_steward(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<(), DesignError> {
    if grants::is_steward(tx, auth)
        .await
        .map_err(DesignError::Authority)?
    {
        Ok(())
    } else {
        Err(DesignError::Authority(AuthorityError::NotAuthorised))
    }
}

/// The list is changed one transaction at a time, so two Stewards cannot add one name twice.
async fn lock_list(tx: &Transaction<'_>, tenant: &str) -> Result<(), DesignError> {
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext($1))",
        &[&format!("organisation_tags:{tenant}")],
    )
    .await?;
    Ok(())
}

/// The list, locked, after the Steward check.
async fn locked_list(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
) -> Result<Vec<OrgTag>, DesignError> {
    require_steward(tx, auth).await?;
    lock_list(tx, &auth.ctx.tenant().to_string()).await?;
    list(tx, auth).await
}

/// Seal `name` and `meaning` for tag `id`, made by `created_by`, under the current key.
async fn seal(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    created_by: &str,
    name: &str,
    meaning: Option<&str>,
) -> Result<(i32, Vec<u8>, Vec<u8>), DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let key = keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?;
    let nonce = crypto::random_nonce()?;
    let ciphertext = crypto::seal(
        &key.key,
        &nonce,
        &body_bytes(name, meaning),
        &aad(&tenant, id, created_by, key.epoch),
    )?;
    keys::count_write_under_org_content_key(tx, &tenant, key.epoch).await?;
    Ok((key.epoch, ciphertext, nonce.to_vec()))
}

/// Add a tag to the organisation's list: a new one, or one a design already holds ("Make it
/// the organisation's"). Steward only.
pub async fn create(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    name: &str,
    meaning: Option<&str>,
) -> Result<OrgTag, DesignError> {
    let name = clean_name(name)?;
    let meaning = clean_meaning(meaning)?;
    let existing = locked_list(tx, auth).await?;
    if existing.iter().any(|t| t.key() == tag_key(&name)) {
        return Err(DesignError::InvalidTag(TAKEN));
    }
    if existing.len() >= MAX_TAGS {
        return Err(DesignError::InvalidTag(
            "this organisation's list holds 500 tags, its limit; delete one first",
        ));
    }
    let id = crate::ids::new_ulid().to_string();
    let actor = auth.ctx.actor().to_string();
    let (epoch, ciphertext, nonce) = seal(tx, auth, &id, &actor, &name, meaning.as_deref()).await?;
    tx.execute(
        "INSERT INTO organisation_tags \
         (organisation_id, id, created_by, key_epoch, ciphertext, nonce) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        &[
            &auth.ctx.tenant().to_string(),
            &id,
            &actor,
            &epoch,
            &ciphertext,
            &nonce,
        ],
    )
    .await?;
    Ok(OrgTag {
        id,
        name,
        meaning,
        created_by: actor,
    })
}

/// What [`edit`] did: the tag before and after.
pub struct Edited {
    pub before: OrgTag,
    pub after: OrgTag,
}

/// Rename a tag in the list, or give it a new meaning. Steward only. A new name may not be
/// another tag's in the list; merging two organisation tags is not offered. Reaching each
/// design is the caller's, once this commits.
pub async fn edit(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
    name: Option<&str>,
    meaning: Option<Option<&str>>,
) -> Result<Edited, DesignError> {
    let name = name.map(clean_name).transpose()?;
    let meaning = meaning.map(clean_meaning).transpose()?;
    let existing = locked_list(tx, auth).await?;
    let before = existing
        .iter()
        .find(|t| t.id == id)
        .cloned()
        .ok_or(DesignError::NoSuchTag)?;
    let after = OrgTag {
        name: name.unwrap_or_else(|| before.name.clone()),
        meaning: meaning.unwrap_or_else(|| before.meaning.clone()),
        ..before.clone()
    };
    if existing
        .iter()
        .any(|t| t.id != id && t.key() == after.key())
    {
        return Err(DesignError::InvalidTag(TAKEN));
    }
    if after != before {
        let (epoch, ciphertext, nonce) = seal(
            tx,
            auth,
            &after.id,
            &after.created_by,
            &after.name,
            after.meaning.as_deref(),
        )
        .await?;
        tx.execute(
            "UPDATE organisation_tags SET updated_at = now(), key_epoch = $3, ciphertext = $4, \
             nonce = $5 WHERE organisation_id = $1 AND id = $2",
            &[
                &auth.ctx.tenant().to_string(),
                &after.id,
                &epoch,
                &ciphertext,
                &nonce,
            ],
        )
        .await?;
    }
    Ok(Edited { before, after })
}

/// Delete a tag from the list. Steward only. Taking it out of each design is the caller's.
pub async fn remove(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    id: &str,
) -> Result<OrgTag, DesignError> {
    let existing = locked_list(tx, auth).await?;
    let gone = existing
        .into_iter()
        .find(|t| t.id == id)
        .ok_or(DesignError::NoSuchTag)?;
    tx.execute(
        "DELETE FROM organisation_tags WHERE organisation_id = $1 AND id = $2",
        &[&auth.ctx.tenant().to_string(), &id],
    )
    .await?;
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_trimmed_and_collapsed_and_refused_when_empty_long_or_invisible() {
        assert_eq!(clean_name("  card   payments ").unwrap(), "card payments");
        assert!(clean_name("   ").is_err());
        assert!(clean_name(&"x".repeat(65)).is_err());
        assert!(clean_name(&"é".repeat(64)).is_ok(), "counted in characters");
        assert!(clean_name("pci\u{200B}").is_err(), "zero-width space");
        assert!(clean_name("pci\u{0007}").is_err(), "control character");
    }

    #[test]
    fn an_empty_meaning_is_none() {
        assert_eq!(clean_meaning(Some("  ")).unwrap(), None);
        assert_eq!(clean_meaning(None).unwrap(), None);
        assert_eq!(
            clean_meaning(Some("In scope for  card payments")).unwrap(),
            Some("In scope for card payments".to_string())
        );
        assert!(clean_meaning(Some(&"m".repeat(201))).is_err());
    }

    #[test]
    fn the_sealed_body_reads_back() {
        let plain = body_bytes("pci", Some("In scope for card payments"));
        assert_eq!(
            open_body(&plain).unwrap(),
            (
                "pci".to_string(),
                Some("In scope for card payments".to_string())
            )
        );
        assert_eq!(
            open_body(&body_bytes("edge", None)).unwrap(),
            ("edge".to_string(), None)
        );
    }
}
