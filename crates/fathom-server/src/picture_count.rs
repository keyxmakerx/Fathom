//! Counting the stored pictures that still carry metadata (2026-12-25).
//!
//! Before #558 a doc file, device photo or floor-plan picture was stored as the browser sent it, so
//! a phone photo kept its location and camera details. Since then every picture goes through
//! [`crate::image_clean::clean`] on its way in. This module answers, for one organisation, how many
//! pictures stored earlier still carry something: it opens each stored picture, cleans it in memory
//! and compares the result with the stored bytes. **It changes nothing and writes nothing**: no
//! file, no design, no key (a design with no picture is never asked for its key).
//!
//! Who: a Steward of the whole organisation, for that organisation only (`design_api`'s handler).
//! Every query names the tenant and runs under the tenant's row policies, so another organisation's
//! designs are never read.
//!
//! What it never does: log a picture's bytes, its name or what the clean found; the answer is
//! numbers. A picture that cannot be opened or cleaned is a number too, never a reason.
//!
//! Bounds: one design at a time, one picture in memory at a time (a picture is at most
//! [`designs::MAX_FILE_BYTES`], a design's pictures at most [`designs::MAX_DESIGN_FILE_BYTES`]).
//! The sealed bytes of a design are opened and cleaned off the async threads. After each design the
//! request checks its [`Budget`]; when the bytes read or the time spent passes it and more designs
//! remain, it stops and says so, naming the design to continue after, so a caller asks again from
//! there and adds the answers up. A single design is not cut: it is already bounded by its quota.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use deadpool_postgres::Transaction;

use crate::authority::Capability;
use crate::designs::{self, DesignError, FileMedia};
use crate::grants::{self, Authority, AuthorityError};
use crate::image_clean;
use crate::keys::DataKey;
use crate::repo::{DesignId, ScopeId};

/// How much one request may do before it stops after the design it is in.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    /// Sealed picture bytes read.
    pub bytes: usize,
    /// Wall-clock time spent.
    pub time: Duration,
}

impl Budget {
    /// 128 MiB or 8 seconds, whichever comes first. A design is at most 256 MiB, so one request
    /// is at most two designs' worth over the first number.
    pub const STANDARD: Budget = Budget {
        bytes: 128 * 1024 * 1024,
        time: Duration::from_secs(8),
    };
}

/// What one stored file turned out to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Not a picture, or not one this count looks at (text, PDF).
    Other,
    /// A picture that cleaning leaves exactly as it is: nothing in it to take out.
    Clean,
    /// A picture that cleaning changes: it still carries something.
    Metadata,
    /// Looks like a picture by its first bytes but [`image_clean::clean`] refuses it (a truncated
    /// file, an extension the cleaner will not keep). Left as it is; counted apart.
    CannotClean,
    /// An SVG stored before SVG was refused. It is text, so it was stored as a text file.
    SvgText,
}

/// Decide what `bytes` are. Pure: no storage, no logging.
pub fn classify(bytes: &[u8]) -> Kind {
    match designs::sniff_file(bytes) {
        Some(FileMedia::Image) => match image_clean::clean(bytes) {
            Ok(cleaned) if cleaned.bytes == bytes => Kind::Clean,
            Ok(_) => Kind::Metadata,
            Err(_) => Kind::CannotClean,
        },
        Some(_) => Kind::Other,
        None => {
            if core::str::from_utf8(bytes).is_ok_and(image_clean::looks_like_svg) {
                Kind::SvgText
            } else {
                Kind::Other
            }
        }
    }
}

/// The numbers one request adds up. A caller that asked again after [`Counted::next_after`] adds
/// these to the earlier answers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counted {
    /// Designs looked at (including ones the caller cannot read, which are not opened).
    pub designs_checked: u64,
    /// Designs the caller holds no `read` on: their files were not opened.
    pub designs_not_readable: u64,
    /// Pictures looked at: clean, with metadata, or not cleanable.
    pub pictures: u64,
    /// Pictures that still carry metadata.
    pub with_metadata: u64,
    /// Designs holding at least one such picture.
    pub designs_with_metadata: u64,
    /// Pictures the cleaner refuses.
    pub cannot_clean: u64,
    /// SVG files stored as text.
    pub svg_text: u64,
    /// Of `with_metadata`, those in designs the caller cannot `draw` on (so could not clean).
    pub no_draw: u64,
    /// Files that would not open (a sealed row that fails its check).
    pub unreadable: u64,
    /// True when the budget ran out before the last design.
    pub stopped_short: bool,
    /// When stopped short: the design to ask again after. The ids sort in the order they are read.
    pub next_after: Option<String>,
}

fn refusal(e: &AuthorityError) -> bool {
    matches!(
        e,
        AuthorityError::NotAuthorised | AuthorityError::QuorumNotMet { .. }
    )
}

/// Count, from the design after `after` (or the first), until the budget says stop.
///
/// The caller has already shown the account is a Steward of the organisation.
pub async fn count(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    after: Option<&str>,
    budget: Budget,
) -> Result<Counted, DesignError> {
    let started = Instant::now();
    let tenant = auth.ctx.tenant().to_string();
    let verified = grants::verify_authority_state(tx, auth)
        .await
        .map_err(DesignError::Authority)?;

    let designs = tx
        .query(
            "SELECT id, scope_id FROM designs \
             WHERE organisation_id = $1 AND ($2::text IS NULL OR id > $2) \
             ORDER BY id",
            &[&tenant, &after],
        )
        .await?;

    let mut out = Counted::default();
    let mut bytes_read: usize = 0;
    let total = designs.len();
    for (position, row) in designs.into_iter().enumerate() {
        let design_text: String = row.get(0);
        let scope_text: String = row.get(1);
        let scope: ScopeId = scope_text
            .parse()
            .map_err(|_| DesignError::Corrupt("design scope id"))?;
        out.designs_checked += 1;

        match grants::authorise_in_verified_state(
            tx,
            auth,
            &verified,
            Some(scope),
            Capability::Read,
        )
        .await
        {
            Ok(_) => {}
            Err(e) if refusal(&e) => {
                out.designs_not_readable += 1;
                continue;
            }
            Err(e) => return Err(DesignError::Authority(e)),
        }
        let can_draw = match grants::authorise_in_verified_state(
            tx,
            auth,
            &verified,
            Some(scope),
            Capability::Draw,
        )
        .await
        {
            Ok(_) => true,
            Err(e) if refusal(&e) => false,
            Err(e) => return Err(DesignError::Authority(e)),
        };

        let files = tx
            .query(
                "SELECT file_id FROM design_files \
                 WHERE design_id = $1 AND organisation_id = $2 AND deleted_at IS NULL \
                 ORDER BY file_id",
                &[&design_text, &tenant],
            )
            .await?;
        let design_id: DesignId = design_text
            .parse()
            .map_err(|_| DesignError::Corrupt("design id"))?;
        let mut keys: HashMap<i32, Arc<DataKey>> = HashMap::new();
        let mut design_has_metadata = false;
        for file in files {
            let file_id: String = file.get(0);
            let Some(sealed) = tx
                .query_opt(
                    "SELECT ciphertext, nonce, key_epoch FROM design_files \
                     WHERE design_id = $1 AND organisation_id = $2 AND file_id = $3 \
                       AND deleted_at IS NULL",
                    &[&design_text, &tenant, &file_id],
                )
                .await?
            else {
                continue; // erased since the list was read
            };
            let ciphertext: Vec<u8> = sealed.get(0);
            let nonce: Vec<u8> = sealed.get(1);
            let epoch: i32 = sealed.get(2);
            bytes_read += ciphertext.len();
            let Ok(nonce) = <[u8; crate::crypto::NONCE_LEN]>::try_from(nonce) else {
                out.unreadable += 1;
                continue;
            };
            let key = match keys.get(&epoch) {
                Some(key) => Arc::clone(key),
                None => {
                    let key = Arc::new(
                        designs::design_key_at_epoch(tx, auth.ring, auth.ctx, design_id, epoch)
                            .await?,
                    );
                    keys.insert(epoch, Arc::clone(&key));
                    key
                }
            };
            let aad = designs::file_aad(&tenant, &design_text, &file_id, epoch);
            // Opening and cleaning cost real time on a large picture: off the async threads. The
            // bytes live only inside this closure.
            let kind = tokio::task::spawn_blocking(move || {
                crate::crypto::open(&key.key, &nonce, &ciphertext, &aad)
                    .ok()
                    .map(|plain| classify(&plain))
            })
            .await
            .map_err(|_| DesignError::Refused)?;
            match kind {
                None => out.unreadable += 1,
                Some(Kind::Other) => {}
                Some(Kind::SvgText) => out.svg_text += 1,
                Some(Kind::Clean) => out.pictures += 1,
                Some(Kind::CannotClean) => {
                    out.pictures += 1;
                    out.cannot_clean += 1;
                }
                Some(Kind::Metadata) => {
                    out.pictures += 1;
                    out.with_metadata += 1;
                    design_has_metadata = true;
                    if !can_draw {
                        out.no_draw += 1;
                    }
                }
            }
        }
        if design_has_metadata {
            out.designs_with_metadata += 1;
        }

        let more = position + 1 < total;
        if more && (bytes_read >= budget.bytes || started.elapsed() >= budget.time) {
            out.stopped_short = true;
            out.next_after = Some(design_text);
            break;
        }
    }
    Ok(out)
}
