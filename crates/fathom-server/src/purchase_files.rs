//! Purchases' files (ADR-0111 decisions 3 and 4; migration `0322`).
//!
//! - **Three kinds.** `order` (the PO and what came with it), `slip` and `slip_priced`. Someone
//!   with Receive alone is only ever listed, or given, `slip`; the queries for them name it, so
//!   no other kind is read for them at all. A deleted file is not listed to them.
//! - **A name ends in the extension of the type its content is**, whoever typed it.
//! - **Each kind is counted by itself**, on a purchase and across the organisation, so a refused
//!   upload says nothing about another kind. Counted under the organisation's list lock.
//! - **Sealed under the purchases key**, the bytes and the name each bound to the organisation,
//!   purchase, file id, kind, revision and key epoch. Changing the kind seals both again. An
//!   older copy of the same row put back in the database still opens; the chain's entry for each
//!   act holds the revision and a keyed digest, so it can be found.
//! - As a design's files: 25 MB each, typed by content, a PDF or a picture, pictures cleaned
//!   (`image_clean`). Someone without Edit adds pictures only.
//! - A file on the side a receiver sees moves the purchase's version; one on the price side moves
//!   the price version (3.3).

use std::borrow::Cow;

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::crypto;
use crate::designs::{self, FileMedia};
use crate::grants::{Authority, AuthorityError};
use crate::ids;
use crate::image_clean::ImageKind;
use crate::keys;
use crate::org_sealed;
use crate::purchase_access::{self, Need};
use crate::purchase_grants::Level;
use crate::purchases::{
    self, actor, answer, corrupt, not_there, object, str_of, tenant, text, typed, Answer,
    PurchaseError, PurchaseView, State, VOIDED,
};

const AAD_FILE: &[u8] = b"fathom/purchase/file/v1";
const AAD_NAME: &[u8] = b"fathom/purchase/file-name/v1";

/// The HKDF label of the key each file act's chain digest is taken under.
const DIGEST_LABEL: &[u8] = b"fathom purchases file digest 1|";

pub const MAX_FILE_BYTES: usize = designs::MAX_FILE_BYTES;
pub const MAX_NAME_CHARS: usize = 120;
/// What one person may add in 24 hours without Edit.
pub const MAX_DAY_BYTES: i64 = 500 * 1024 * 1024;

const GIB: i64 = 1024 * 1024 * 1024;
const GONE: &str = "that file was deleted for good";

/// Who a file is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Order,
    Slip,
    SlipPriced,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Order => "order",
            Kind::Slip => "slip",
            Kind::SlipPriced => "slip_priced",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "order" => Some(Kind::Order),
            "slip" => Some(Kind::Slip),
            "slip_priced" => Some(Kind::SlipPriced),
            _ => None,
        }
    }

    /// Files of this kind a purchase holds.
    pub fn per_purchase(self) -> i64 {
        match self {
            Kind::Order => 20,
            Kind::Slip | Kind::SlipPriced => 50,
        }
    }

    /// Bytes of this kind the organisation holds.
    pub fn organisation_bytes(self) -> i64 {
        match self {
            Kind::Order | Kind::Slip => 2 * GIB,
            Kind::SlipPriced => GIB,
        }
    }

    fn full(self) -> &'static str {
        match self {
            Kind::Order => "a purchase takes up to 20 order files",
            Kind::Slip => "a purchase takes up to 50 slip files",
            Kind::SlipPriced => "a purchase takes up to 50 slip files that show prices",
        }
    }

    fn organisation_full(self) -> &'static str {
        match self {
            Kind::Order => "the space for order files is full",
            Kind::Slip => "the space for slip files is full",
            Kind::SlipPriced => "the space for slip files that show prices is full",
        }
    }
}

/// A file as every level is told of it. No kind and no revision: a receiver is listed `slip`
/// files only, and a revision would tell them one had been something else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub id: String,
    pub name: String,
    pub media: FileMedia,
    pub size: i64,
    pub added_by: String,
    pub added_at: i64,
    pub deleted_by: Option<String>,
    pub deleted_at: Option<i64>,
}

impl FileInfo {
    fn fields(&self) -> std::collections::BTreeMap<String, Json> {
        [
            ("addedAt", Json::Int(self.added_at)),
            ("addedBy", text(&self.added_by)),
            ("deletedAt", self.deleted_at.map_or(Json::Null, Json::Int)),
            (
                "deletedBy",
                self.deleted_by.as_deref().map_or(Json::Null, text),
            ),
            ("id", text(&self.id)),
            ("media", text(self.media.as_str())),
            ("name", text(&self.name)),
            // A PDF is kept as sent (decision 4.2).
            ("notChecked", Json::Bool(self.media == FileMedia::Pdf)),
            ("size", Json::Int(self.size)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }

    pub fn to_json(&self) -> Json {
        Json::Obj(self.fields())
    }
}

/// A file as someone with Read or Edit is told of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FullFile {
    pub info: FileInfo,
    pub kind: Kind,
    pub revision: i64,
}

impl FullFile {
    pub fn to_json(&self) -> Json {
        let mut m = self.info.fields();
        m.insert("kind".to_string(), text(self.kind.as_str()));
        m.insert("revision".to_string(), Json::Int(self.revision));
        Json::Obj(m)
    }
}

/// An upload's answer: the purchase, and the file's id when the uploader can open it.
#[derive(Clone, Debug)]
pub struct Added {
    pub purchase: PurchaseView,
    pub file: Option<String>,
}

// ---------------------------------------------------------------------------
// Sealing
// ---------------------------------------------------------------------------

/// What a sealed part is bound to.
struct Bound<'a> {
    tenant: &'a str,
    purchase: &'a str,
    file: &'a str,
    kind: Kind,
    revision: i64,
    epoch: i32,
}

impl Bound<'_> {
    fn aad(&self, label: &[u8]) -> Vec<u8> {
        let revision = self.revision.to_string();
        org_sealed::aad(
            label,
            &[
                self.tenant.as_bytes(),
                self.purchase.as_bytes(),
                self.file.as_bytes(),
                self.kind.as_str().as_bytes(),
                revision.as_bytes(),
            ],
            self.epoch,
        )
    }
}

struct SealedFile {
    epoch: i32,
    name_nonce: Vec<u8>,
    name_ciphertext: Vec<u8>,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}

#[allow(clippy::too_many_arguments)]
async fn seal_file(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    file: &str,
    kind: Kind,
    revision: i64,
    name: &str,
    media: FileMedia,
    bytes: &[u8],
) -> Result<SealedFile, PurchaseError> {
    let tenant = tenant(auth);
    let key = keys::purchase_key(tx, auth.ctx, auth.tenant_key)
        .await
        .map_err(designs::DesignError::from)?;
    let bound = Bound {
        tenant: &tenant,
        purchase,
        file,
        kind,
        revision,
        epoch: key.epoch,
    };
    let random = |e| PurchaseError::Store(designs::DesignError::from(e));
    let meta =
        object(vec![("media", text(media.as_str())), ("name", text(name))]).to_canonical_bytes();
    let name_nonce = crypto::random_nonce().map_err(random)?;
    let name_ciphertext =
        crypto::seal(&key.key, &name_nonce, &meta, &bound.aad(AAD_NAME)).map_err(random)?;
    let nonce = crypto::random_nonce().map_err(random)?;
    let ciphertext = crypto::seal(&key.key, &nonce, bytes, &bound.aad(AAD_FILE)).map_err(random)?;
    keys::count_writes_under_purchase_key(tx, &tenant, key.epoch, 2)
        .await
        .map_err(designs::DesignError::from)?;
    Ok(SealedFile {
        epoch: key.epoch,
        name_nonce: name_nonce.to_vec(),
        name_ciphertext,
        nonce: nonce.to_vec(),
        ciphertext,
    })
}

/// Open one sealed part; a part that does not open is refused.
async fn open_part(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    bound: &Bound<'_>,
    label: &[u8],
    nonce: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, PurchaseError> {
    let key = keys::purchase_key_at_epoch(tx, auth.ctx, auth.tenant_key, bound.epoch)
        .await
        .map_err(designs::DesignError::from)?;
    let nonce: [u8; crypto::NONCE_LEN] = nonce
        .try_into()
        .map_err(|_| corrupt("purchase file nonce"))?;
    crypto::open(&key, &nonce, ciphertext, &bound.aad(label))
        .map_err(|_| PurchaseError::Store(designs::DesignError::Refused))
}

/// The digest a file act's chain entry holds: of the sealed bytes as the row then has them.
fn digest(auth: &Authority<'_>, nonce: &[u8], ciphertext: &[u8]) -> String {
    let mut message = Vec::new();
    crypto::lp(&mut message, nonce);
    crypto::lp(&mut message, ciphertext);
    let key = purchases::derived_key(auth, DIGEST_LABEL);
    crypto::mac(key.expose(), &message)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The chain's entry for a file act: the file's id, kind, revision and digest (decision 4.1).
#[allow(clippy::too_many_arguments)]
async fn record(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    file: &str,
    kind: Kind,
    revision: i64,
    digest: &str,
) -> Result<(), PurchaseError> {
    let revision = revision.to_string();
    purchases::record(
        tx,
        auth,
        &[
            ("purchase", purchase),
            ("file", file),
            ("kind", kind.as_str()),
            ("revision", &revision),
            ("digest", digest),
        ],
    )
    .await
}

/// Move the versions of the sides these kinds are on.
async fn moved(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    kinds: &[Kind],
) -> Result<(), PurchaseError> {
    if kinds.contains(&Kind::Slip) {
        purchases::touch(tx, auth, purchase).await?;
    }
    if kinds.iter().any(|k| *k != Kind::Slip) {
        purchases::touch_prices(tx, auth, purchase).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

const COLUMNS: &str = "id, kind, revision, size_bytes, added_by, \
     extract(epoch from added_at)::bigint, deleted_by, \
     extract(epoch from deleted_at)::bigint, key_epoch, name_nonce, name_ciphertext";

async fn open_info(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    row: &tokio_postgres::Row,
) -> Result<FullFile, PurchaseError> {
    let tenant = tenant(auth);
    let id: String = row.get(0);
    let kind = Kind::parse(row.get(1)).ok_or_else(|| corrupt("purchase file kind"))?;
    let revision: i64 = row.get(2);
    let bound = Bound {
        tenant: &tenant,
        purchase,
        file: &id,
        kind,
        revision,
        epoch: row.get(8),
    };
    let nonce: Vec<u8> = row.get(9);
    let ciphertext: Vec<u8> = row.get(10);
    let plain = open_part(tx, auth, &bound, AAD_NAME, &nonce, &ciphertext).await?;
    let Ok(Json::Obj(mut meta)) = Json::parse_canonical(&plain) else {
        return Err(corrupt("purchase file name"));
    };
    let media = match str_of(&mut meta, "media")?.as_str() {
        "pdf" => FileMedia::Pdf,
        "image" => FileMedia::Image,
        _ => return Err(corrupt("purchase file name")),
    };
    Ok(FullFile {
        info: FileInfo {
            name: str_of(&mut meta, "name")?,
            media,
            size: row.get(3),
            added_by: row.get(4),
            added_at: row.get(5),
            deleted_by: row.get(6),
            deleted_at: row.get(7),
            id,
        },
        kind,
        revision,
    })
}

/// The purchase's files; `slips_only` for the receiver's side.
async fn listed(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    slips_only: bool,
) -> Result<Vec<FullFile>, PurchaseError> {
    let rows = tx
        .query(
            &format!(
                "SELECT {COLUMNS} FROM purchase_files \
                  WHERE organisation_id = $1 AND purchase_id = $2 \
                    AND ($3 OR (kind = 'slip' AND deleted_at IS NULL)) \
                  ORDER BY added_at, id"
            ),
            &[&tenant(auth), &purchase, &!slips_only],
        )
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(open_info(tx, auth, purchase, row).await?);
    }
    Ok(out)
}

/// The files of kind `slip` that are not deleted, and no other.
pub(crate) async fn slip_files(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
) -> Result<Vec<FileInfo>, PurchaseError> {
    Ok(listed(tx, auth, purchase, true)
        .await?
        .into_iter()
        .map(|f| f.info)
        .collect())
}

/// Every file with its kind. Called only for a caller who sees prices.
pub(crate) async fn every_file(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
) -> Result<Vec<FullFile>, PurchaseError> {
    listed(tx, auth, purchase, false).await
}

/// One file's bytes. A kind the caller may not see reads as not there.
pub async fn read(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    file: &str,
) -> Result<Vec<u8>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::See).await?;
    let tenant = tenant(auth);
    let row = tx
        .query_opt(
            "SELECT kind, revision, key_epoch, nonce, ciphertext, deleted_at IS NOT NULL \
               FROM purchase_files \
              WHERE organisation_id = $1 AND purchase_id = $2 AND id = $3 \
                AND ($4 OR kind = 'slip')",
            &[&tenant, &purchase, &file, &access.sees_prices()],
        )
        .await?
        .ok_or_else(not_there)?;
    if row.get::<_, bool>(5) {
        return Err(PurchaseError::State(GONE));
    }
    let bound = Bound {
        tenant: &tenant,
        purchase,
        file,
        kind: Kind::parse(row.get(0)).ok_or_else(|| corrupt("purchase file kind"))?,
        revision: row.get(1),
        epoch: row.get(2),
    };
    let nonce: Vec<u8> = row.get(3);
    let ciphertext: Vec<u8> = row.get(4);
    open_part(tx, auth, &bound, AAD_FILE, &nonce, &ciphertext).await
}

// ---------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------

/// `name` ending in `.extension`, at most [`MAX_NAME_CHARS`]. An extension the uploader typed
/// (up to 8 letters and digits after the last point, at least one a letter) is replaced. Empty
/// when nothing else is left of the name.
fn ending_in(name: &str, extension: &str) -> String {
    let edge = |c: char| c == '.' || c.is_whitespace();
    let mut base = name.trim_end_matches(edge);
    if let Some((before, last)) = base.rsplit_once('.') {
        if (1..=8).contains(&last.len())
            && last.bytes().all(|b| b.is_ascii_alphanumeric())
            && last.bytes().any(|b| b.is_ascii_alphabetic())
        {
            base = before.trim_end_matches(edge);
        }
    }
    if base.is_empty() {
        return String::new();
    }
    let room = MAX_NAME_CHARS - extension.len() - 1;
    let base: String = base.chars().take(room).collect();
    format!("{}.{extension}", base.trim_end_matches(edge))
}

/// Room for one more file of `kind` and `bytes` on this purchase. Under the list lock.
async fn room_for(
    tx: &Transaction<'_>,
    tenant: &str,
    purchase: &str,
    kind: Kind,
    bytes: i64,
) -> Result<(), PurchaseError> {
    let held: i64 = tx
        .query_one(
            "SELECT count(*) FROM purchase_files \
              WHERE organisation_id = $1 AND purchase_id = $2 AND kind = $3 \
                AND deleted_at IS NULL",
            &[&tenant, &purchase, &kind.as_str()],
        )
        .await?
        .get(0);
    if held >= kind.per_purchase() {
        return Err(PurchaseError::Full(kind.full()));
    }
    let total: i64 = tx
        .query_one(
            "SELECT coalesce(sum(size_bytes), 0)::bigint FROM purchase_files \
              WHERE organisation_id = $1 AND kind = $2 AND deleted_at IS NULL",
            &[&tenant, &kind.as_str()],
        )
        .await?
        .get(0);
    if total + bytes > kind.organisation_bytes() {
        return Err(PurchaseError::Full(kind.organisation_full()));
    }
    Ok(())
}

/// Add a file. Receive or Edit; without Edit a picture of a slip only (decisions 2.1 and 4.3).
/// `name` is used for an Edit holder's file alone; the server names the rest.
pub async fn add(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    kind: Kind,
    name: &str,
    bytes: &[u8],
) -> Result<Answer<Added>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Receive).await?;
    let edit = access.levels.contains(&Level::Edit);
    if kind == Kind::Order && !edit {
        return Err(PurchaseError::Authority(AuthorityError::NotAuthorised));
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(PurchaseError::FileRefused("a file may be at most 25 MB"));
    }
    let not_taken = PurchaseError::FileRefused("Purchases takes a PDF or a picture");
    let media = match designs::sniff_file(bytes) {
        Some(FileMedia::Image) => FileMedia::Image,
        Some(FileMedia::Pdf) if edit => FileMedia::Pdf,
        Some(FileMedia::Pdf) => {
            return Err(PurchaseError::FileRefused(
                "only someone with Edit can add a PDF",
            ))
        }
        _ => return Err(not_taken),
    };
    let name = if edit {
        typed(name, MAX_NAME_CHARS, "file name", false)?
    } else {
        String::new()
    };
    // A picture is rewritten with only what draws it, whatever the browser sent.
    // `ends`: the extension of the type the content is, which the stored name takes.
    let (stored, ends): (Cow<'_, [u8]>, &str) = if media == FileMedia::Image {
        let body = bytes.to_vec();
        let cleaned = tokio::task::spawn_blocking(move || crate::image_clean::clean(&body))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or(not_taken)?;
        let ends = match cleaned.kind {
            ImageKind::Jpeg => "jpg",
            ImageKind::Png => "png",
            ImageKind::Gif => "gif",
            ImageKind::Webp => "webp",
        };
        (Cow::Owned(cleaned.bytes), ends)
    } else {
        (Cow::Borrowed(bytes), "pdf")
    };
    let size = stored.len() as i64;
    let name = ending_in(&name, ends);
    // The gate reads the name as it will be stored, too.
    let name = typed(&name, MAX_NAME_CHARS, "file name", false)?;

    let (tenant, by) = (tenant(auth), actor(auth));
    org_sealed::lock_list(tx, purchases::LIST, &tenant).await?;
    let row = purchases::purchase_row(tx, &tenant, purchase, true).await?;
    if row.state == State::Voided {
        return Err(PurchaseError::State(VOIDED));
    }
    room_for(tx, &tenant, purchase, kind, size).await?;
    if !edit {
        let day: i64 = tx
            .query_one(
                "SELECT coalesce(sum(size_bytes), 0)::bigint FROM purchase_files \
                  WHERE organisation_id = $1 AND added_by = $2 AND without_edit \
                    AND added_at > clock_timestamp() - interval '24 hours'",
                &[&tenant, &by],
            )
            .await?
            .get(0);
        if day + size > MAX_DAY_BYTES {
            return Err(PurchaseError::Full("you can add up to 500 MB in a day"));
        }
    }
    let name = if name.is_empty() {
        made_name(tx, &tenant, purchase, kind, media, ends).await?
    } else {
        name
    };
    let id = ids::new_ulid().to_string();
    let sealed = seal_file(tx, auth, purchase, &id, kind, 1, &name, media, &stored).await?;
    tx.execute(
        "INSERT INTO purchase_files \
             (organisation_id, id, purchase_id, kind, first_kind, without_edit, size_bytes, \
              added_by, updated_by, key_epoch, name_nonce, name_ciphertext, nonce, ciphertext) \
         VALUES ($1, $2, $3, $4, $4, $5, $6, $7, $7, $8, $9, $10, $11, $12)",
        &[
            &tenant,
            &id,
            &purchase,
            &kind.as_str(),
            &!edit,
            &size,
            &by,
            &sealed.epoch,
            &sealed.name_nonce,
            &sealed.name_ciphertext,
            &sealed.nonce,
            &sealed.ciphertext,
        ],
    )
    .await?;
    moved(tx, auth, purchase, &[kind]).await?;
    let digest = digest(auth, &sealed.nonce, &sealed.ciphertext);
    record(tx, auth, purchase, &id, kind, 1, &digest).await?;
    let view = purchases::view(tx, auth, &access, purchase).await?;
    let opens = kind == Kind::Slip || access.sees_prices();
    Ok(answer(
        &access,
        Added {
            purchase: view.body,
            file: opens.then_some(id),
        },
    ))
}

/// The next name in `kind`'s own series, numbered among the files added as this kind, so another
/// kind's never shows in a name. A file moved to `slip` and named here counts as a slip's. No
/// name says "price": an Edit holder may later show the file to receivers.
async fn made_name(
    tx: &Transaction<'_>,
    tenant: &str,
    purchase: &str,
    kind: Kind,
    media: FileMedia,
    ends: &str,
) -> Result<String, PurchaseError> {
    let before: i64 = tx
        .query_one(
            "SELECT count(*) FROM purchase_files \
              WHERE organisation_id = $1 AND purchase_id = $2 \
                AND (first_kind = $3 OR ($3 = 'slip' AND named_as_slip))",
            &[&tenant, &purchase, &kind.as_str()],
        )
        .await?
        .get(0);
    let what = match (kind, media) {
        (Kind::Order, _) => MADE_ORDER,
        (_, FileMedia::Image) => "Slip photo ",
        _ => "Slip file ",
    };
    Ok(format!("{what}{}.{ends}", before + 1))
}

/// How a name [`made_name`] gives an order file begins; its number and extension follow.
const MADE_ORDER: &str = "Order file ";

/// The extension of a name [`made_name`] gave an order file, or `None` for any other name.
fn made_for_an_order(name: &str) -> Option<&str> {
    let (number, ends) = name.strip_prefix(MADE_ORDER)?.split_once('.')?;
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then_some(ends)
}

/// One file's row, locked.
struct Held {
    kind: Kind,
    revision: i64,
    size: i64,
    deleted: bool,
    epoch: i32,
    name_nonce: Vec<u8>,
    name_ciphertext: Vec<u8>,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}

async fn held(
    tx: &Transaction<'_>,
    tenant: &str,
    purchase: &str,
    file: &str,
) -> Result<Held, PurchaseError> {
    let row = tx
        .query_opt(
            "SELECT kind, revision, size_bytes, deleted_at IS NOT NULL, key_epoch, name_nonce, \
                    name_ciphertext, nonce, ciphertext \
               FROM purchase_files \
              WHERE organisation_id = $1 AND purchase_id = $2 AND id = $3 FOR UPDATE",
            &[&tenant, &purchase, &file],
        )
        .await?
        .ok_or_else(not_there)?;
    Ok(Held {
        kind: Kind::parse(row.get(0)).ok_or_else(|| corrupt("purchase file kind"))?,
        revision: row.get(1),
        size: row.get(2),
        deleted: row.get(3),
        epoch: row.get(4),
        name_nonce: row.get(5),
        name_ciphertext: row.get(6),
        nonce: row.get(7),
        ciphertext: row.get(8),
    })
}

/// Change who a file is for: Edit only. Both sealed parts are sealed again.
pub async fn change_kind(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    file: &str,
    if_revision: i64,
    to: Kind,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Edit).await?;
    let (tenant, by) = (tenant(auth), actor(auth));
    org_sealed::lock_list(tx, purchases::LIST, &tenant).await?;
    let on = purchases::purchase_row(tx, &tenant, purchase, true).await?;
    let held = held(tx, &tenant, purchase, file).await?;
    if on.state == State::Voided {
        return Err(PurchaseError::State(VOIDED));
    }
    if held.deleted {
        return Err(PurchaseError::State(GONE));
    }
    if held.revision != if_revision {
        return Err(PurchaseError::Changed {
            current: held.revision,
        });
    }
    if held.kind == to {
        return purchases::view(tx, auth, &access, purchase).await;
    }
    room_for(tx, &tenant, purchase, to, held.size).await?;
    let bound = Bound {
        tenant: &tenant,
        purchase,
        file,
        kind: held.kind,
        revision: held.revision,
        epoch: held.epoch,
    };
    let meta = open_part(
        tx,
        auth,
        &bound,
        AAD_NAME,
        &held.name_nonce,
        &held.name_ciphertext,
    )
    .await?;
    let Ok(Json::Obj(mut meta)) = Json::parse_canonical(&meta) else {
        return Err(corrupt("purchase file name"));
    };
    let name = str_of(&mut meta, "name")?;
    let media = match str_of(&mut meta, "media")?.as_str() {
        "pdf" => FileMedia::Pdf,
        _ => FileMedia::Image,
    };
    // "Order file 2" would tell a receiver there are order files, so it takes a slip's name.
    let renamed = match made_for_an_order(&name) {
        Some(ends) if to == Kind::Slip => {
            Some(made_name(tx, &tenant, purchase, to, media, ends).await?)
        }
        _ => None,
    };
    let named_as_slip = renamed.is_some();
    let name = renamed.unwrap_or(name);
    let bytes = open_part(tx, auth, &bound, AAD_FILE, &held.nonce, &held.ciphertext).await?;
    let revision = held.revision + 1;
    let sealed = seal_file(tx, auth, purchase, file, to, revision, &name, media, &bytes).await?;
    tx.execute(
        "UPDATE purchase_files \
            SET kind = $3, revision = $4, updated_by = $5, updated_at = clock_timestamp(), \
                key_epoch = $6, name_nonce = $7, name_ciphertext = $8, nonce = $9, \
                ciphertext = $10, named_as_slip = named_as_slip OR $11 \
          WHERE organisation_id = $1 AND id = $2",
        &[
            &tenant,
            &file,
            &to.as_str(),
            &revision,
            &by,
            &sealed.epoch,
            &sealed.name_nonce,
            &sealed.name_ciphertext,
            &sealed.nonce,
            &sealed.ciphertext,
            &named_as_slip,
        ],
    )
    .await?;
    moved(tx, auth, purchase, &[held.kind, to]).await?;
    let digest = digest(auth, &sealed.nonce, &sealed.ciphertext);
    record(tx, auth, purchase, file, to, revision, &digest).await?;
    purchases::view(tx, auth, &access, purchase).await
}

/// Delete for good: the bytes are emptied, who and when stay. Edit only. Asking again is not an
/// error. Backups made before still hold the file for as long as they are kept.
pub async fn delete(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    purchase: &str,
    file: &str,
    if_revision: i64,
) -> Result<Answer<PurchaseView>, PurchaseError> {
    let access = purchase_access::require(tx, auth, Need::Edit).await?;
    let (tenant, by) = (tenant(auth), actor(auth));
    purchases::purchase_row(tx, &tenant, purchase, true).await?;
    let held = held(tx, &tenant, purchase, file).await?;
    if held.deleted {
        return purchases::view(tx, auth, &access, purchase).await;
    }
    if held.revision != if_revision {
        return Err(PurchaseError::Changed {
            current: held.revision,
        });
    }
    // Of the bytes as they were, without opening them: a file that does not open can go too.
    let digest = digest(auth, &held.nonce, &held.ciphertext);
    tx.execute(
        "UPDATE purchase_files \
            SET ciphertext = ''::bytea, deleted_by = $3, deleted_at = now() \
          WHERE organisation_id = $1 AND id = $2",
        &[&tenant, &file, &by],
    )
    .await?;
    moved(tx, auth, purchase, &[held.kind]).await?;
    record(tx, auth, purchase, file, held.kind, held.revision, &digest).await?;
    purchases::view(tx, auth, &access, purchase).await
}
