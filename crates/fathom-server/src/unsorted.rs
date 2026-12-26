//! Receive and Unsorted: scan now, sort later (ADR-0094 decisions 10, 11 and 13; migration `0120`).
//!
//! An Unsorted entry is something a person met that the design does not hold yet: a box scanned
//! as it came in (Receive, on a phone), or a Verify count's "Not in Fathom" scan, moved here when
//! the count is accepted. It holds what was read, a note, where it was if chosen, who and when,
//! and up to two photos. Someone with `draw` later turns entries into a device to place, a spare
//! or a part, or discards them. Like a count, an entry is never a graph node and never changes the
//! design: turning it into something is an ordinary edit the sorter makes in the client, and this
//! store only records that it was sorted and into which node.
//!
//! What enforces what, by function:
//! - [`add`]: `read`; text cleaned as a scan's and a count note's are ([`counts::clean_read`],
//!   [`counts::clean_note`]); capped per design and per person under an advisory lock; sealed.
//! - [`set_note`]: `read`, and only the person who added the entry, while it is waiting.
//! - [`add_photo`]: `read`, and only the person who added the entry, while it is waiting; two at
//!   most; an image by its first bytes; at most [`MAX_PHOTO_BYTES`]; the design's waiting photos
//!   capped in total. Sealed and bound to the entry and the slot.
//! - [`photo`], [`list`]: `draw` sees every entry on the design; `read` only the ones it added.
//! - [`sort`], [`discard`]: `draw`, many at once, all or none, each at the caller's version.
//!   Sorting empties the photos (the client has copied them into the design's own sealed files by
//!   then); discarding empties the photos and re-seals the body as empty.
//! - [`take_from_count`]: called by [`counts::decide`] when a count is accepted, in the same
//!   transaction: each Not in Fathom scan becomes an entry, and the scan's own text is re-sealed
//!   as empty, so what was read is held in one place. Not held to the waiting caps, since the
//!   count's notes are already saved by then; a count is capped at 2000 scans.
//!
//! Photos never go to an AI from here: nothing in this module or any AI route reads them.
//!
//! An entry made from a Purchases unit (`purchase_unit` set, ADR-0111 7.5) is an offer, made and
//! acted on in [`crate::purchase_units`]. Every route here treats it as not there and never lists
//! it: the older sorting route saves a spare under the browser's own id before marking the entry.

use std::collections::BTreeMap;

use deadpool_postgres::Transaction;
use fathom_canon::Json;
use fathom_graph::NodeId;

use crate::authority::Capability;
use crate::corrections::{authorise, require_design};
use crate::counts::{self, Sealer};
use crate::crypto;
use crate::designs::DesignError;
use crate::grants::Authority;
use crate::repo::DesignId;

const AAD_ENTRY: &[u8] = b"fathom/unsorted-entry/v1";
const AAD_PHOTO: &[u8] = b"fathom/unsorted-photo/v1";

/// Entries waiting on one design, and waiting that one person added on it.
pub const MAX_WAITING_PER_DESIGN: i64 = 500;
pub const MAX_WAITING_PER_PERSON: i64 = 300;
/// Photos on one entry.
pub const MAX_PHOTOS: i16 = 2;
/// One photo, after the phone has made it smaller. Under the one mebibyte every signed request
/// is read at, so no route needs a larger body.
pub const MAX_PHOTO_BYTES: usize = 1_000_000;
/// The pictures held by a design's waiting entries, all together.
pub const MAX_WAITING_PHOTO_BYTES: i64 = 200_000_000;
/// Entries sorted or discarded in one call.
pub const MAX_PER_DECISION: usize = 100;
/// A Read person's own list is the newest of these.
const MAX_OWN_LISTED: i64 = 200;
/// A Draw list also carries this many recently decided entries.
const MAX_DECIDED_LISTED: i64 = 100;

/// One entry as the API returns it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub design: String,
    pub added_by: String,
    pub added_by_name: String,
    pub created_ms: i64,
    pub place: Option<String>,
    pub count: Option<String>,
    pub scan: Option<String>,
    /// Who read it, for an entry that came from a count: the scan's scanner.
    pub scanned_by_name: Option<String>,
    pub state: String,
    pub became: Option<String>,
    pub decided_by: Option<String>,
    pub decided_ms: Option<i64>,
    pub version: i64,
    pub photos: i16,
    pub read: String,
    pub note: String,
    /// The order it came in against (VER-6): a `stock-item:` id, kept inside the sealed body.
    pub order: Option<String>,
}

impl Entry {
    pub fn to_json(&self) -> Json {
        let mut m = BTreeMap::new();
        let s = |v: &str| Json::Str(v.to_string());
        let opt = |v: &Option<String>| v.as_deref().map_or(Json::Null, s);
        m.insert("id".to_string(), s(&self.id));
        m.insert("designId".to_string(), s(&self.design));
        m.insert("addedBy".to_string(), s(&self.added_by));
        m.insert("addedByName".to_string(), s(&self.added_by_name));
        m.insert("createdAt".to_string(), Json::Int(self.created_ms));
        m.insert("place".to_string(), opt(&self.place));
        m.insert("countId".to_string(), opt(&self.count));
        m.insert("scanId".to_string(), opt(&self.scan));
        m.insert("scannedByName".to_string(), opt(&self.scanned_by_name));
        m.insert("state".to_string(), s(&self.state));
        m.insert("became".to_string(), opt(&self.became));
        m.insert("decidedBy".to_string(), opt(&self.decided_by));
        m.insert(
            "decidedAt".to_string(),
            self.decided_ms.map_or(Json::Null, Json::Int),
        );
        m.insert("version".to_string(), Json::Int(self.version));
        m.insert("photos".to_string(), Json::Int(i64::from(self.photos)));
        m.insert("read".to_string(), s(&self.read));
        m.insert("note".to_string(), s(&self.note));
        m.insert("order".to_string(), opt(&self.order));
        Json::Obj(m)
    }
}

fn bad(why: &'static str) -> DesignError {
    DesignError::InvalidUnsorted(why)
}

/// The node an entry became, as the client writes it.
pub fn clean_became(node: &str) -> Result<String, DesignError> {
    match NodeId::parse(node) {
        Ok(id) if id.to_string() == node => Ok(node.to_string()),
        _ => Err(bad("what it became is a node id (<kind>: and a ULID)")),
    }
}

/// What was read, which may be empty on Receive (a box with no label, kept by its photo or
/// note); otherwise exactly a scan's rules.
pub fn clean_read_or_empty(raw: &str) -> Result<String, DesignError> {
    if raw.trim().is_empty() {
        return Ok(String::new());
    }
    counts::clean_read(raw)
}

// ---- Sealing ----

#[allow(clippy::too_many_arguments)]
fn entry_aad(
    tenant: &str,
    id: &str,
    design: &str,
    added_by: &str,
    place: Option<&str>,
    count: Option<&str>,
    scan: Option<&str>,
    epoch: i32,
) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(&mut a, AAD_ENTRY);
    crypto::lp(&mut a, tenant.as_bytes());
    crypto::lp(&mut a, id.as_bytes());
    crypto::lp(&mut a, design.as_bytes());
    crypto::lp(&mut a, added_by.as_bytes());
    crypto::lp(&mut a, place.unwrap_or("").as_bytes());
    crypto::lp(&mut a, count.unwrap_or("").as_bytes());
    crypto::lp(&mut a, scan.unwrap_or("").as_bytes());
    crypto::u32_le(&mut a, epoch as u32);
    a
}

fn photo_aad(tenant: &str, entry: &str, slot: i16, added_by: &str, epoch: i32) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(&mut a, AAD_PHOTO);
    crypto::lp(&mut a, tenant.as_bytes());
    crypto::lp(&mut a, entry.as_bytes());
    crypto::lp(&mut a, &slot.to_le_bytes());
    crypto::lp(&mut a, added_by.as_bytes());
    crypto::u32_le(&mut a, epoch as u32);
    a
}

/// `{note, read}`, and `order` when it came in against one, as canonical JSON: the whole of an
/// entry's sealed body. A body without `order` (every entry before VER-6) opens as it did.
fn entry_body(read: &str, note: &str, order: Option<&str>) -> Vec<u8> {
    let mut body = BTreeMap::new();
    body.insert("read".to_string(), Json::Str(read.to_string()));
    body.insert("note".to_string(), Json::Str(note.to_string()));
    if let Some(o) = order {
        body.insert("order".to_string(), Json::Str(o.to_string()));
    }
    Json::Obj(body).to_canonical_bytes()
}

/// The order an entry came in against: a stock item's node id, in its canonical form.
pub fn clean_order(order: &str) -> Result<String, DesignError> {
    match NodeId::parse(order) {
        Ok(id) if id.to_string() == order && order.starts_with("stock-item:") => {
            Ok(order.to_string())
        }
        _ => Err(bad(
            "the order is a stock item's node id (stock-item: and a ULID)",
        )),
    }
}

const ENTRY_COLUMNS: &str = "e.id, e.design_id, e.added_by, e.place, e.count_id, e.scan_id, \
     e.state, e.became, e.decided_by, e.version, e.photos, e.ciphertext, e.nonce, e.key_epoch, \
     (extract(epoch from e.created_at) * 1000)::bigint, \
     (extract(epoch from e.decided_at) * 1000)::bigint, \
     (SELECT a.display_name FROM accounts a WHERE a.id = e.added_by), \
     (SELECT a.display_name FROM verify_scans v JOIN accounts a ON a.id = v.scanned_by \
      WHERE v.organisation_id = e.organisation_id AND v.id = e.scan_id)";

/// Opens an entry row with the count store's opener (one key fetch per epoch per request).
struct Opener<'a> {
    inner: counts::Opener<'a>,
    tenant: String,
}

impl<'a> Opener<'a> {
    fn new(auth: &'a Authority<'a>) -> Self {
        Self {
            inner: counts::Opener::new(auth),
            tenant: auth.ctx.tenant().to_string(),
        }
    }

    async fn open_entry(
        &mut self,
        tx: &Transaction<'_>,
        row: &tokio_postgres::Row,
    ) -> Result<Entry, DesignError> {
        let id: String = row.get(0);
        let design: String = row.get(1);
        let added_by: String = row.get(2);
        let place: Option<String> = row.get(3);
        let count: Option<String> = row.get(4);
        let scan: Option<String> = row.get(5);
        let epoch: i32 = row.get(13);
        let ciphertext: Vec<u8> = row.get(11);
        let aad = entry_aad(
            &self.tenant,
            &id,
            &design,
            &added_by,
            place.as_deref(),
            count.as_deref(),
            scan.as_deref(),
            epoch,
        );
        let plain = self
            .inner
            .open_bytes(tx, epoch, row.get(12), &ciphertext, &aad, "unsorted entry")
            .await?;
        let Ok(Json::Obj(mut m)) = Json::parse_canonical(&plain) else {
            return Err(DesignError::Corrupt("unsorted entry"));
        };
        let mut text = |k: &str| match m.remove(k) {
            Some(Json::Str(t)) => Ok(t),
            _ => Err(DesignError::Corrupt("unsorted entry")),
        };
        let read = text("read")?;
        let note = text("note")?;
        let order = match m.remove("order") {
            None => None,
            Some(Json::Str(o)) => Some(o),
            Some(_) => return Err(DesignError::Corrupt("unsorted entry")),
        };
        Ok(Entry {
            id,
            design,
            added_by,
            added_by_name: row.get::<_, Option<String>>(16).unwrap_or_default(),
            created_ms: row.get(14),
            place,
            count,
            scan,
            scanned_by_name: row.get(17),
            state: row.get(6),
            became: row.get(7),
            decided_by: row.get(8),
            decided_ms: row.get(15),
            version: row.get(9),
            photos: row.get(10),
            read,
            note,
            order,
        })
    }
}

async fn entry_row(
    tx: &Transaction<'_>,
    tenant: &str,
    id: &str,
) -> Result<tokio_postgres::Row, DesignError> {
    Ok(tx
        .query_one(
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM unsorted_entries e \
                 WHERE e.organisation_id = $1 AND e.id = $2"
            ),
            &[&tenant, &id],
        )
        .await?)
}

/// One entry's row on this design, locked for update; `NoSuchUnsorted` when there is none, or it
/// was made from a Purchases unit.
async fn lock_entry(
    tx: &Transaction<'_>,
    tenant: &str,
    design: &str,
    id: &str,
) -> Result<tokio_postgres::Row, DesignError> {
    tx.query_opt(
        &format!(
            "SELECT {ENTRY_COLUMNS} FROM unsorted_entries e \
             WHERE e.organisation_id = $1 AND e.design_id = $2 AND e.id = $3 \
               AND e.purchase_unit IS NULL \
             FOR UPDATE OF e"
        ),
        &[&tenant, &design, &id],
    )
    .await?
    .ok_or(DesignError::NoSuchUnsorted)
}

/// Takes the design's Unsorted lock and refuses when it is full, for `adding` more entries from
/// `by` (None: entries moved from an accepted count, which count toward the design only).
async fn room_for(
    tx: &Transaction<'_>,
    tenant: &str,
    design: &str,
    by: Option<&str>,
    adding: i64,
) -> Result<(), DesignError> {
    counts::lock_list(tx, "unsorted", tenant, design).await?;
    let tallies = tx
        .query_one(
            "SELECT count(*), count(*) FILTER (WHERE added_by = $3) \
             FROM unsorted_entries \
             WHERE organisation_id = $1 AND design_id = $2 AND state = 'waiting'",
            &[&tenant, &design, &by.unwrap_or("")],
        )
        .await?;
    let (all, mine): (i64, i64) = (tallies.get(0), tallies.get(1));
    if all + adding > MAX_WAITING_PER_DESIGN {
        return Err(DesignError::UnsortedCap(
            "Unsorted on this design already holds 500 things waiting; sort or discard some first",
        ));
    }
    if by.is_some() && mine + adding > MAX_WAITING_PER_PERSON {
        return Err(DesignError::UnsortedCap(
            "you already have 300 things waiting in Unsorted on this design; someone needs to \
             sort them first",
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn insert_entry(
    tx: &Transaction<'_>,
    sealer: &Sealer,
    tenant: &str,
    design: &str,
    added_by: &str,
    place: Option<&str>,
    source: Option<(&str, &str)>,
    read: &str,
    note: &str,
    order: Option<&str>,
) -> Result<String, DesignError> {
    let id = crate::ids::new_ulid().to_string();
    let epoch = sealer.epoch();
    let (count, scan) = (source.map(|s| s.0), source.map(|s| s.1));
    let (ciphertext, nonce) = sealer
        .seal(
            tx,
            tenant,
            &entry_aad(tenant, &id, design, added_by, place, count, scan, epoch),
            &entry_body(read, note, order),
        )
        .await?;
    tx.execute(
        "INSERT INTO unsorted_entries \
         (organisation_id, id, design_id, added_by, place, count_id, scan_id, ciphertext, nonce, \
          key_epoch) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        &[
            &tenant,
            &id,
            &design,
            &added_by,
            &place,
            &count,
            &scan,
            &ciphertext,
            &nonce,
            &epoch,
        ],
    )
    .await?;
    Ok(id)
}

// ---- The operations ----

/// Add one thing taken in. Needs `read` on the design's place.
pub async fn add(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    read: &str,
    note: &str,
    place: Option<&str>,
    order: Option<&str>,
) -> Result<Entry, DesignError> {
    authorise(tx, auth, design, Capability::Read).await?;
    require_design(tx, auth, design).await?;
    let read = clean_read_or_empty(read)?;
    let note = counts::clean_note(note)?;
    let place = place.map(counts::clean_any_scope).transpose()?;
    let order = order.map(clean_order).transpose()?;

    let tenant = auth.ctx.tenant().to_string();
    let design_text = design.to_string();
    let me = auth.ctx.actor().to_string();
    room_for(tx, &tenant, &design_text, Some(&me), 1).await?;
    let sealer = Sealer::new(tx, auth).await?;
    let id = insert_entry(
        tx,
        &sealer,
        &tenant,
        &design_text,
        &me,
        place.as_deref(),
        None,
        &read,
        &note,
        order.as_deref(),
    )
    .await?;
    let row = entry_row(tx, &tenant, &id).await?;
    Opener::new(auth).open_entry(tx, &row).await
}

/// Add a photo to a waiting entry the caller added. Needs `read`; for anyone but the one who
/// added it the entry is not there.
pub async fn add_photo(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    entry: &str,
    bytes: &[u8],
) -> Result<Entry, DesignError> {
    authorise(tx, auth, design, Capability::Read).await?;
    require_design(tx, auth, design).await?;
    if bytes.len() > MAX_PHOTO_BYTES {
        return Err(bad(
            "a photo takes up to 1 MB once the phone has made it smaller",
        ));
    }
    // Only a JPEG, rewritten without Exif, GPS, XMP or any other metadata (`image_clean`, the one
    // step every stored picture goes through): the phone redraws every photo as a JPEG, and this
    // is the server's own wall against location.
    let cleaned = crate::image_clean::clean(bytes)
        .ok()
        .filter(|c| c.kind == crate::image_clean::ImageKind::Jpeg)
        .ok_or_else(|| bad("a photo is a JPEG picture, as the phone makes it"))?;
    let bytes = cleaned.bytes.as_slice();
    let tenant = auth.ctx.tenant().to_string();
    let design_text = design.to_string();
    let me = auth.ctx.actor().to_string();
    let row = lock_entry(tx, &tenant, &design_text, entry).await?;
    let added_by: String = row.get(2);
    let (state, version, photos): (String, i64, i16) = (row.get(6), row.get(9), row.get(10));
    if added_by != me {
        return Err(DesignError::NoSuchUnsorted);
    }
    if state != "waiting" {
        return Err(DesignError::UnsortedConflict { state, version });
    }
    if photos >= MAX_PHOTOS {
        return Err(DesignError::UnsortedCap(
            "an entry takes two photos at most",
        ));
    }
    counts::lock_list(tx, "unsorted", &tenant, &design_text).await?;
    let held: i64 = tx
        .query_one(
            "SELECT COALESCE(sum(p.bytes), 0)::bigint FROM unsorted_photos p \
             JOIN unsorted_entries e ON e.organisation_id = p.organisation_id AND e.id = p.entry_id \
             WHERE e.organisation_id = $1 AND e.design_id = $2 AND e.state = 'waiting'",
            &[&tenant, &design_text],
        )
        .await?
        .get(0);
    if held + bytes.len() as i64 > MAX_WAITING_PHOTO_BYTES {
        return Err(DesignError::UnsortedCap(
            "the photos waiting in Unsorted on this design fill the space kept for them; sort \
             some first",
        ));
    }
    let slot = photos + 1;
    let sealer = Sealer::new(tx, auth).await?;
    let epoch = sealer.epoch();
    let (ciphertext, nonce) = sealer
        .seal(
            tx,
            &tenant,
            &photo_aad(&tenant, entry, slot, &me, epoch),
            bytes,
        )
        .await?;
    tx.execute(
        "INSERT INTO unsorted_photos \
         (organisation_id, entry_id, slot, added_by, bytes, ciphertext, nonce, key_epoch) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        &[
            &tenant,
            &entry,
            &slot,
            &me,
            &(bytes.len() as i32),
            &ciphertext,
            &nonce,
            &epoch,
        ],
    )
    .await?;
    let changed = tx
        .execute(
            "UPDATE unsorted_entries SET photos = $3, version = version + 1 \
             WHERE organisation_id = $1 AND id = $2 AND state = 'waiting' AND version = $4",
            &[&tenant, &entry, &slot, &version],
        )
        .await?;
    if changed != 1 {
        return Err(DesignError::Refused);
    }
    let row = entry_row(tx, &tenant, entry).await?;
    Opener::new(auth).open_entry(tx, &row).await
}

/// Change the note on a waiting entry the caller added (typed on the phone after the scan). Needs
/// `read`; for anyone but the one who added it the entry is not there. What was read stays as read.
pub async fn set_note(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    entry: &str,
    note: &str,
) -> Result<Entry, DesignError> {
    authorise(tx, auth, design, Capability::Read).await?;
    require_design(tx, auth, design).await?;
    let note = counts::clean_note(note)?;
    let tenant = auth.ctx.tenant().to_string();
    let design_text = design.to_string();
    let me = auth.ctx.actor().to_string();
    let row = lock_entry(tx, &tenant, &design_text, entry).await?;
    let e = Opener::new(auth).open_entry(tx, &row).await?;
    if e.added_by != me {
        return Err(DesignError::NoSuchUnsorted);
    }
    if e.state != "waiting" {
        return Err(DesignError::UnsortedConflict {
            state: e.state,
            version: e.version,
        });
    }
    let sealer = Sealer::new(tx, auth).await?;
    let epoch = sealer.epoch();
    let (ciphertext, nonce) = sealer
        .seal(
            tx,
            &tenant,
            &entry_aad(
                &tenant,
                entry,
                &design_text,
                &me,
                e.place.as_deref(),
                e.count.as_deref(),
                e.scan.as_deref(),
                epoch,
            ),
            &entry_body(&e.read, &note, e.order.as_deref()),
        )
        .await?;
    let changed = tx
        .execute(
            "UPDATE unsorted_entries SET ciphertext = $3, nonce = $4, key_epoch = $5, \
             version = version + 1 \
             WHERE organisation_id = $1 AND id = $2 AND state = 'waiting' AND version = $6",
            &[&tenant, &entry, &ciphertext, &nonce, &epoch, &e.version],
        )
        .await?;
    if changed != 1 {
        return Err(DesignError::Refused);
    }
    let row = entry_row(tx, &tenant, entry).await?;
    Opener::new(auth).open_entry(tx, &row).await
}

/// One photo's bytes. `draw` may read any entry's; `read` only an entry it added. A photo that
/// was emptied (the entry was sorted or discarded) is not there.
pub async fn photo(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    entry: &str,
    slot: i16,
) -> Result<Vec<u8>, DesignError> {
    let draws = counts::reach(tx, auth, design).await?;
    let tenant = auth.ctx.tenant().to_string();
    let me = auth.ctx.actor().to_string();
    let row = tx
        .query_opt(
            "SELECT e.added_by, p.added_by, p.bytes, p.ciphertext, p.nonce, p.key_epoch \
             FROM unsorted_photos p \
             JOIN unsorted_entries e ON e.organisation_id = p.organisation_id AND e.id = p.entry_id \
             WHERE p.organisation_id = $1 AND e.design_id = $2 AND p.entry_id = $3 AND p.slot = $4",
            &[&tenant, &design.to_string(), &entry, &slot],
        )
        .await?
        .ok_or(DesignError::NoSuchUnsorted)?;
    let entry_by: String = row.get(0);
    if !draws && entry_by != me {
        return Err(DesignError::NoSuchUnsorted);
    }
    if row.get::<_, i32>(2) == 0 {
        return Err(DesignError::NoSuchUnsorted);
    }
    let photo_by: String = row.get(1);
    let epoch: i32 = row.get(5);
    let ciphertext: Vec<u8> = row.get(3);
    let aad = photo_aad(&tenant, entry, slot, &photo_by, epoch);
    counts::Opener::new(auth)
        .open_bytes(tx, epoch, row.get(4), &ciphertext, &aad, "unsorted photo")
        .await
}

/// `draw`: every waiting entry on the design, oldest first, and the 100 most recently decided.
/// `read` only: the entries the caller added, any state, newest 200. Neither: refused as for a
/// design that is not there.
pub async fn list(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
) -> Result<Vec<Entry>, DesignError> {
    let draws = counts::reach(tx, auth, design).await?;
    let tenant = auth.ctx.tenant().to_string();
    let design_text = design.to_string();
    let rows = if draws {
        tx.query(
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM unsorted_entries e \
                 WHERE e.organisation_id = $1 AND e.design_id = $2 \
                   AND e.purchase_unit IS NULL \
                   AND (e.state = 'waiting' \
                        OR e.id IN (SELECT d.id FROM unsorted_entries d \
                                    WHERE d.organisation_id = $1 AND d.design_id = $2 \
                                      AND d.purchase_unit IS NULL \
                                      AND d.state IN ('sorted', 'discarded') \
                                    ORDER BY d.decided_at DESC, d.id DESC LIMIT $3)) \
                 ORDER BY e.created_at, e.id"
            ),
            &[&tenant, &design_text, &MAX_DECIDED_LISTED],
        )
        .await?
    } else {
        let me = auth.ctx.actor().to_string();
        let mut rows = tx
            .query(
                &format!(
                    "SELECT {ENTRY_COLUMNS} FROM unsorted_entries e \
                     WHERE e.organisation_id = $1 AND e.design_id = $2 AND e.added_by = $3 \
                       AND e.purchase_unit IS NULL \
                     ORDER BY e.created_at DESC, e.id DESC LIMIT $4"
                ),
                &[&tenant, &design_text, &me, &MAX_OWN_LISTED],
            )
            .await?;
        rows.reverse();
        rows
    };
    let mut opener = Opener::new(auth);
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(opener.open_entry(tx, row).await?);
    }
    Ok(out)
}

/// Re-seals every photo of `entry` as empty, `bytes` 0.
async fn empty_photos(
    tx: &Transaction<'_>,
    sealer: &Sealer,
    tenant: &str,
    entry: &str,
) -> Result<(), DesignError> {
    let photos = tx
        .query(
            "SELECT slot, added_by FROM unsorted_photos \
             WHERE organisation_id = $1 AND entry_id = $2 FOR UPDATE",
            &[&tenant, &entry],
        )
        .await?;
    let epoch = sealer.epoch();
    for p in &photos {
        let slot: i16 = p.get(0);
        let by: String = p.get(1);
        let (ciphertext, nonce) = sealer
            .seal(tx, tenant, &photo_aad(tenant, entry, slot, &by, epoch), b"")
            .await?;
        tx.execute(
            "UPDATE unsorted_photos SET bytes = 0, ciphertext = $4, nonce = $5, key_epoch = $6 \
             WHERE organisation_id = $1 AND entry_id = $2 AND slot = $3",
            &[&tenant, &entry, &slot, &ciphertext, &nonce, &epoch],
        )
        .await?;
    }
    Ok(())
}

/// What a decision does to waiting entries.
pub enum Decision<'a> {
    /// Each entry with the node it was turned into.
    Sort(&'a [(String, i64, String)]),
    Discard(&'a [(String, i64)]),
}

/// Sort or discard many entries at once. Needs `draw`. All or none: an entry that is not waiting
/// at the version given refuses the whole call. Returns the entries as they now stand.
pub async fn decide(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: DesignId,
    decision: Decision<'_>,
) -> Result<Vec<Entry>, DesignError> {
    authorise(tx, auth, design, Capability::Draw).await?;
    let items: Vec<(&str, i64, Option<String>)> = match &decision {
        Decision::Sort(items) => items
            .iter()
            .map(|(id, v, became)| Ok((id.as_str(), *v, Some(clean_became(became)?))))
            .collect::<Result<_, DesignError>>()?,
        Decision::Discard(items) => items
            .iter()
            .map(|(id, v)| (id.as_str(), *v, None))
            .collect(),
    };
    if items.is_empty() || items.len() > MAX_PER_DECISION {
        return Err(bad("sort or discard 1 to 100 entries at a time"));
    }
    let mut seen = std::collections::BTreeSet::new();
    if !items.iter().all(|(id, _, _)| seen.insert(*id)) {
        return Err(bad("an entry is named twice"));
    }
    let tenant = auth.ctx.tenant().to_string();
    let design_text = design.to_string();
    let me = auth.ctx.actor().to_string();
    let sealer = Sealer::new(tx, auth).await?;
    let mut opener = Opener::new(auth);
    for (id, if_version, became) in &items {
        let row = lock_entry(tx, &tenant, &design_text, id).await?;
        let e = opener.open_entry(tx, &row).await?;
        if e.state != "waiting" || e.version != *if_version {
            return Err(DesignError::UnsortedConflict {
                state: e.state,
                version: e.version,
            });
        }
        empty_photos(tx, &sealer, &tenant, id).await?;
        let changed = match became {
            Some(node) => {
                tx.execute(
                    "UPDATE unsorted_entries SET state = 'sorted', became = $4, decided_by = $5, \
                     decided_at = now(), photos = 0, version = version + 1 \
                     WHERE organisation_id = $1 AND id = $2 AND version = $3 \
                       AND state = 'waiting'",
                    &[&tenant, id, if_version, node, &me],
                )
                .await?
            }
            None => {
                discard_waiting(tx, &sealer, &tenant, &design_text, &e, *if_version, &me).await?
            }
        };
        if changed != 1 {
            return Err(DesignError::Refused);
        }
    }
    let mut out = Vec::with_capacity(items.len());
    for (id, _, _) in &items {
        let row = entry_row(tx, &tenant, id).await?;
        out.push(opener.open_entry(tx, &row).await?);
    }
    Ok(out)
}

/// Mark one waiting entry discarded and empty what was read. Answers the rows changed.
async fn discard_waiting(
    tx: &Transaction<'_>,
    sealer: &Sealer,
    tenant: &str,
    design: &str,
    e: &Entry,
    version: i64,
    me: &str,
) -> Result<u64, DesignError> {
    let epoch = sealer.epoch();
    let (ciphertext, nonce) = sealer
        .seal(
            tx,
            tenant,
            &entry_aad(
                tenant,
                &e.id,
                design,
                &e.added_by,
                e.place.as_deref(),
                e.count.as_deref(),
                e.scan.as_deref(),
                epoch,
            ),
            &entry_body("", "", None),
        )
        .await?;
    Ok(tx
        .execute(
            "UPDATE unsorted_entries SET state = 'discarded', decided_by = $4, \
             decided_at = now(), photos = 0, version = version + 1, \
             ciphertext = $5, nonce = $6, key_epoch = $7 \
             WHERE organisation_id = $1 AND id = $2 AND version = $3 \
               AND state = 'waiting'",
            &[&tenant, &e.id, &version, &me, &ciphertext, &nonce, &epoch],
        )
        .await?)
}

/// Close an entry made from a unit whose offer has ended (ADR-0111 7.5 and 8.5): discarded and
/// emptied, as a discard does. An entry already decided is left as it is. The caller has checked
/// its own rights (Purchases access, or Draw for a discard) and holds the entry's row lock.
pub(crate) async fn close_offered(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    entry: &str,
) -> Result<(), DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let Some(row) = tx
        .query_opt(
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM unsorted_entries e \
                 WHERE e.organisation_id = $1 AND e.id = $2 FOR UPDATE OF e"
            ),
            &[&tenant, &entry],
        )
        .await?
    else {
        return Ok(());
    };
    let e = Opener::new(auth).open_entry(tx, &row).await?;
    if e.state != "waiting" {
        return Ok(());
    }
    let sealer = Sealer::new(tx, auth).await?;
    let me = auth.ctx.actor().to_string();
    if discard_waiting(tx, &sealer, &tenant, &e.design, &e, e.version, &me).await? != 1 {
        return Err(DesignError::Refused);
    }
    Ok(())
}

// ---- Entries made from a Purchases unit (ADR-0111 7.5) ----

/// What an offer puts in a design's Unsorted: part, model and serial, and nothing else.
pub(crate) struct Offered {
    pub unit: String,
    pub part: String,
    pub model: String,
    pub serial: String,
}

/// Take the design's Unsorted lock and refuse when `adding` more would not fit its caps.
pub(crate) async fn room_for_offers(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: &str,
    adding: i64,
) -> Result<(), DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let me = auth.ctx.actor().to_string();
    room_for(tx, &tenant, design, Some(&me), adding).await
}

/// Insert the entries of one offer, added by the caller; answers their ids in order. After
/// [`room_for_offers`].
pub(crate) async fn insert_offers(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: &str,
    offered: &[Offered],
) -> Result<Vec<String>, DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let me = auth.ctx.actor().to_string();
    let sealer = Sealer::new(tx, auth).await?;
    let epoch = sealer.epoch();
    let mut ids = Vec::with_capacity(offered.len());
    for o in offered {
        let id = crate::ids::new_ulid().to_string();
        let mut body = BTreeMap::new();
        body.insert("note".to_string(), Json::Str(String::new()));
        body.insert("read".to_string(), Json::Str(o.serial.clone()));
        body.insert("part".to_string(), Json::Str(o.part.clone()));
        body.insert("model".to_string(), Json::Str(o.model.clone()));
        let (ciphertext, nonce) = sealer
            .seal(
                tx,
                &tenant,
                &entry_aad(&tenant, &id, design, &me, None, None, None, epoch),
                &Json::Obj(body).to_canonical_bytes(),
            )
            .await?;
        tx.execute(
            "INSERT INTO unsorted_entries \
             (organisation_id, id, design_id, added_by, ciphertext, nonce, key_epoch, \
              purchase_unit) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[
                &tenant,
                &id,
                &design,
                &me,
                &ciphertext,
                &nonce,
                &epoch,
                &o.unit,
            ],
        )
        .await?;
        ids.push(id);
    }
    Ok(ids)
}

/// A waiting entry made from a unit, as its design lists it.
pub(crate) struct OfferEntry {
    pub id: String,
    pub added_by: String,
    pub added_by_name: String,
    pub created_ms: i64,
    pub part: String,
    pub model: String,
    pub serial: String,
}

/// The design's waiting entries made from units, oldest first: all of them, or only `by`'s. The
/// caller has checked the design grant.
pub(crate) async fn offer_entries(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    design: &str,
    by: Option<&str>,
) -> Result<Vec<OfferEntry>, DesignError> {
    let tenant = auth.ctx.tenant().to_string();
    let rows = tx
        .query(
            &format!(
                "SELECT {ENTRY_COLUMNS} FROM unsorted_entries e \
                 WHERE e.organisation_id = $1 AND e.design_id = $2 AND e.state = 'waiting' \
                   AND e.purchase_unit IS NOT NULL AND ($3::text IS NULL OR e.added_by = $3) \
                 ORDER BY e.created_at, e.id"
            ),
            &[&tenant, &design, &by],
        )
        .await?;
    let mut opener = counts::Opener::new(auth);
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let id: String = row.get(0);
        let added_by: String = row.get(2);
        let epoch: i32 = row.get(13);
        let ciphertext: Vec<u8> = row.get(11);
        let aad = entry_aad(&tenant, &id, design, &added_by, None, None, None, epoch);
        let plain = opener
            .open_bytes(tx, epoch, row.get(12), &ciphertext, &aad, "unsorted entry")
            .await?;
        let Ok(Json::Obj(mut m)) = Json::parse_canonical(&plain) else {
            return Err(DesignError::Corrupt("unsorted entry"));
        };
        let mut text = |k: &str| match m.remove(k) {
            Some(Json::Str(t)) => Ok(t),
            _ => Err(DesignError::Corrupt("unsorted entry")),
        };
        out.push(OfferEntry {
            part: text("part")?,
            model: text("model")?,
            serial: text("read")?,
            added_by_name: row.get::<_, Option<String>>(16).unwrap_or_default(),
            created_ms: row.get(14),
            added_by,
            id,
        });
    }
    Ok(out)
}

/// A count being accepted (called from [`counts::decide`], in its transaction, after the grant
/// check): each of its Not in Fathom scans, `(scan id, scanned by, what was read)`, becomes a
/// waiting entry at the count's scope, added by the accepter. The caller re-seals the scans' text
/// as empty afterwards. Counts toward the design's Unsorted ceiling, not the accepter's own.
pub(crate) async fn take_from_count(
    tx: &Transaction<'_>,
    sealer: &Sealer,
    auth: &Authority<'_>,
    design: &str,
    count: &str,
    scope: &str,
    scans: &[(String, String)],
) -> Result<(), DesignError> {
    if scans.is_empty() {
        return Ok(());
    }
    let tenant = auth.ctx.tenant().to_string();
    let me = auth.ctx.actor().to_string();
    // Not held to the waiting caps: the client saves the count's notes before it accepts, so a
    // refusal here would leave the notes in the design and the count unaccepted. A count is
    // already capped at 2000 scans, and only someone with Draw accepts one. The entries do
    // count against later Receives, which say to sort some first.
    let place = counts::clean_any_scope(scope).ok();
    for (scan, read) in scans {
        insert_entry(
            tx,
            sealer,
            &tenant,
            design,
            &me,
            place.as_deref(),
            Some((count, scan)),
            read,
            "",
            None,
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ULID: &str = "01JABCDEFGHJKMNPQRSTVWXYZ9";

    #[test]
    fn a_place_is_a_room_rack_store_or_site() {
        for kind in ["room", "rack", "store", "premises"] {
            let p = format!("{kind}:{ULID}");
            assert_eq!(counts::clean_any_scope(&p).unwrap(), p);
        }
        for p in [
            format!("chassis:{ULID}"),
            format!("site:{ULID}"),
            format!("rack:{}", ULID.to_lowercase()),
            "rack:".to_string(),
            "IDF-2".to_string(),
        ] {
            assert!(
                counts::clean_any_scope(&p).is_err(),
                "{p} should be refused"
            );
        }
    }

    #[test]
    fn what_it_became_is_a_node_id() {
        let ok = format!("stock-item:{ULID}");
        assert_eq!(clean_became(&ok).unwrap(), ok);
        assert!(clean_became("a new switch").is_err());
        assert!(clean_became(&format!("device:{ULID} ")).is_err());
    }

    #[test]
    fn an_empty_read_is_kept_empty_and_anything_else_is_a_scan() {
        assert_eq!(clean_read_or_empty("   ").unwrap(), "");
        assert_eq!(clean_read_or_empty(" FOC2145X0AB ").unwrap(), "FOC2145X0AB");
        assert!(clean_read_or_empty("WIFI:T:WPA;S:closet;P:hunter2-pass;;").is_err());
        assert!(clean_read_or_empty("enable secret cisco123").is_err());
    }

    #[test]
    fn the_body_holds_both_texts_and_the_aad_binds_the_row() {
        let b = entry_body("FOC2145X0AB", "dented box", None);
        assert_eq!(
            String::from_utf8(b).unwrap().trim_end(),
            r#"{"note":"dented box","read":"FOC2145X0AB"}"#
        );
        let a = entry_aad("t", "i", "d", "who", None, None, None, 1);
        let moved = entry_aad("t", "i", "d", "who", Some("rack:x"), None, None, 1);
        assert_ne!(a, moved);
        assert_ne!(
            photo_aad("t", "i", 1, "who", 1),
            photo_aad("t", "i", 2, "who", 1)
        );
    }
}
