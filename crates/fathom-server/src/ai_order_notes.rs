//! **An AI's words on an order job** (ADR-0086 decisions 1 and 5; sign-off ai-drafts-2, order
//! mode A: words first).
//!
//! A connection that may send ideas can leave a few words on an order job its person has picked
//! up (`suggest_on_work` on the connector). The job is found through [`crate::orders::ai_jobs`],
//! so it is checked against the live pick-up at every call: a job picked up by someone else, one
//! already finished and one that does not exist are the same `NotFound`.
//!
//! A note moves nothing. The engine never sees it (ADR-0086 decision 5: "no AI idea or proposal
//! counts as a job move"); the person reads it beside the job and dismisses it, and dismissing
//! seals what the AI wrote over with nothing. Only the person the connection acts for reads it:
//! a colleague on the same order sees nothing of it. Applying a suggestion through the engine as
//! the person (order mode B) is not built.
//!
//! What it may send: plain words, 1 to [`MAX_CHARS`] characters, with no text that reads as a
//! password or key (the redaction gate's bare check refuses the whole note) and no control
//! characters. Limits: the connection's own per-minute and per-day idea limits, counted over these
//! notes, at most [`MAX_PER_JOB`] waiting on one job and [`MAX_OPEN`] in an organisation.

use std::collections::BTreeMap;

use deadpool_postgres::Transaction;
use fathom_canon::Json;

use crate::ai::{AiError, AiSession};
use crate::ai_change::{PER_DAY, PER_MINUTE};
use crate::crypto;
use crate::grants::Authority;
use crate::keys;

/// The longest note, in characters.
pub const MAX_CHARS: usize = 600;
/// The most notes waiting on one job.
pub const MAX_PER_JOB: i64 = 5;
/// The most notes waiting in one organisation.
pub const MAX_OPEN: i64 = 100;

const AAD: &[u8] = b"fathom/ai/order-note/v1";

fn aad(
    tenant: &str,
    id: &str,
    order: &str,
    job: &str,
    key_id: &str,
    owner: &str,
    epoch: i32,
) -> Vec<u8> {
    let mut a = Vec::new();
    crypto::lp(&mut a, AAD);
    for part in [tenant, id, order, job, key_id, owner] {
        crypto::lp(&mut a, part.as_bytes());
    }
    crypto::u32_le(&mut a, epoch as u32);
    a
}

/// The words as they may be kept, or the refusal.
fn clean(text: &str) -> Result<String, AiError> {
    let t = text.trim();
    if t.is_empty() {
        return Err(AiError::Malformed("a note needs some words"));
    }
    if t.chars().count() > MAX_CHARS {
        return Err(AiError::Malformed("a note is at most 600 characters"));
    }
    if t.chars().any(|c| c.is_control() && c != '\n') {
        return Err(AiError::Malformed("a note is plain words"));
    }
    if fathom_ingest::redact::looks_like_credential_bare(t) {
        return Err(AiError::LooksSecret);
    }
    Ok(t.to_string())
}

/// `order:<order>:<job>` into its two halves.
fn split(work: &str) -> Option<(&str, &str)> {
    let rest = work.strip_prefix("order:")?;
    let (order, job) = rest.split_once(':')?;
    (!order.is_empty() && !job.is_empty()).then_some((order, job))
}

/// Leave a note on an order job the connection's person has picked up. Returns what was kept.
pub async fn suggest(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    session: &AiSession,
    work: &str,
    text: &str,
) -> Result<Json, AiError> {
    if !session.key.may_recommend {
        return Err(AiError::NotAllowed(
            "this key may read but not send ideas; its owner can change that",
        ));
    }
    if !session.levels.any_ideas() {
        return Err(AiError::NotAllowed(
            "AI ideas are off for this connection; its owner or a Steward can change that",
        ));
    }
    // A connection that is not shown order jobs (a folder-limited one, one below the notes level,
    // one in an organisation with a no-AI folder) cannot leave a note on one either.
    if !crate::ai::order_jobs_allowed(
        &session.key.scopes,
        &crate::ai::tiers(&session.key, &session.policy),
        &session.policy.no_ai_scopes,
    ) {
        return Err(AiError::NotFound);
    }
    keep(
        tx,
        auth,
        &session.key.id,
        (
            session.policy.per_minute as i64,
            session.policy.per_day as i64,
        ),
        work,
        text,
    )
    .await
}

/// The checks that do not depend on the connection's settings, then the note: the job must be
/// one its person has picked up now, the words clean, the limits not used up.
pub async fn keep(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    key_id: &str,
    limits: (i64, i64),
    work: &str,
    text: &str,
) -> Result<Json, AiError> {
    let (order, job) = split(work).ok_or(AiError::NotFound)?;
    let words = clean(text)?;
    let owner = auth.ctx.actor().to_string();
    // The live pick-up, every call. Not found for anything that is not theirs, as `read_work`.
    let held = crate::orders::ai_jobs(tx, auth, &owner, Some(work))
        .await
        .map_err(|_| AiError::NotFound)?;
    if held.items.len() != 1 {
        return Err(AiError::NotFound);
    }
    let tenant = auth.ctx.tenant().to_string();
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext($1))",
        &[&format!("ai_order_notes:{tenant}")],
    )
    .await?;
    let counts = tx
        .query_one(
            "SELECT count(*) FILTER (WHERE state = 'open'), \
                    count(*) FILTER (WHERE state = 'open' AND order_id = $2 AND job_id = $3), \
                    count(*) FILTER (WHERE key_id = $4 AND created_at > now() - interval '1 minute'), \
                    count(*) FILTER (WHERE key_id = $4 AND created_at > now() - interval '1 day') \
             FROM ai_order_notes WHERE organisation_id = $1",
            &[&tenant, &order, &job, &key_id],
        )
        .await?;
    let (open, here, minute, day): (i64, i64, i64, i64) =
        (counts.get(0), counts.get(1), counts.get(2), counts.get(3));
    let per_minute = (limits.0).clamp(1, PER_MINUTE);
    let per_day = (limits.1).clamp(1, PER_DAY);
    if minute >= per_minute {
        return Err(AiError::LimitReached(format!(
            "this connection sent {per_minute} notes in the last minute; try again in a minute"
        )));
    }
    if day >= per_day {
        return Err(AiError::LimitReached(format!(
            "this connection sent {per_day} notes today; the limit frees as the day passes"
        )));
    }
    if here >= MAX_PER_JOB {
        return Err(AiError::NotAllowed(
            "this job has 5 AI notes waiting; the person needs to read them first",
        ));
    }
    if open >= MAX_OPEN {
        return Err(AiError::NotAllowed(
            "this organisation has 100 AI notes waiting; they need reading first",
        ));
    }
    let id = crate::ids::new_ulid().to_string();
    let key = keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?;
    let nonce = crypto::random_nonce()?;
    let ciphertext = crypto::seal(
        &key.key,
        &nonce,
        words.as_bytes(),
        &aad(&tenant, &id, order, job, key_id, &owner, key.epoch),
    )?;
    keys::count_write_under_org_content_key(tx, &tenant, key.epoch).await?;
    tx.execute(
        "INSERT INTO ai_order_notes (organisation_id, id, order_id, job_id, key_id, owner, \
             ciphertext, nonce, key_epoch) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        &[
            &tenant,
            &id,
            &order,
            &job,
            &key_id,
            &owner,
            &ciphertext,
            &nonce.to_vec(),
            &key.epoch,
        ],
    )
    .await?;
    Ok(note_json(&id, job, &words, 0))
}

fn note_json(id: &str, job: &str, text: &str, created: i64) -> Json {
    let mut m = BTreeMap::new();
    m.insert("id".into(), Json::Str(id.to_string()));
    m.insert("job".into(), Json::Str(job.to_string()));
    m.insert("text".into(), Json::Str(text.to_string()));
    m.insert("created".into(), Json::Int(created));
    Json::Obj(m)
}

/// The waiting notes the signed-in person's own connections left on `order`, oldest first.
pub async fn for_order(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    order: &str,
) -> Result<Json, AiError> {
    let tenant = auth.ctx.tenant().to_string();
    let me = auth.ctx.actor().to_string();
    let rows = tx
        .query(
            "SELECT id, job_id, key_id, ciphertext, nonce, key_epoch, \
                    extract(epoch FROM created_at)::bigint, \
                    coalesce((SELECT k.label FROM ai_keys k WHERE k.id = n.key_id), '') \
             FROM ai_order_notes n \
             WHERE organisation_id = $1 AND order_id = $2 AND owner = $3 AND state = 'open' \
             ORDER BY created_at, id",
            &[&tenant, &order, &me],
        )
        .await?;
    let mut epochs: BTreeMap<i32, crypto::Key32> = BTreeMap::new();
    let mut out = Vec::new();
    for row in &rows {
        let (id, job, key_id): (String, String, String) = (row.get(0), row.get(1), row.get(2));
        let epoch: i32 = row.get(5);
        let key = match epochs.entry(epoch) {
            std::collections::btree_map::Entry::Occupied(o) => o.into_mut(),
            std::collections::btree_map::Entry::Vacant(v) => v.insert(
                keys::org_content_key_at_epoch(tx, auth.ctx, auth.tenant_key, epoch).await?,
            ),
        };
        let nonce: [u8; crypto::NONCE_LEN] = row
            .get::<_, Vec<u8>>(4)
            .try_into()
            .map_err(|_| AiError::Unverifiable("order note nonce"))?;
        let plain = crypto::open(
            key,
            &nonce,
            &row.get::<_, Vec<u8>>(3),
            &aad(&tenant, &id, order, &job, &key_id, &me, epoch),
        )
        .map_err(|_| AiError::Unverifiable("order note body"))?;
        let text =
            String::from_utf8(plain).map_err(|_| AiError::Unverifiable("order note text"))?;
        let Json::Obj(mut m) = note_json(&id, &job, &text, row.get(6)) else {
            continue;
        };
        m.insert("from".into(), Json::Str(row.get(7)));
        out.push(Json::Obj(m));
    }
    Ok(Json::Arr(out))
}

/// Dismiss one of the signed-in person's waiting notes: what the AI wrote is sealed over with
/// nothing. Anyone else's note, or one already dismissed, is `NotFound`.
pub async fn dismiss(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    order: &str,
    id: &str,
) -> Result<(), AiError> {
    let tenant = auth.ctx.tenant().to_string();
    let me = auth.ctx.actor().to_string();
    let row = tx
        .query_opt(
            "SELECT job_id, key_id FROM ai_order_notes \
             WHERE organisation_id = $1 AND id = $2 AND order_id = $3 AND owner = $4 \
               AND state = 'open' FOR UPDATE",
            &[&tenant, &id, &order, &me],
        )
        .await?
        .ok_or(AiError::NotFound)?;
    let (job, key_id): (String, String) = (row.get(0), row.get(1));
    let key = keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?;
    let nonce = crypto::random_nonce()?;
    let ciphertext = crypto::seal(
        &key.key,
        &nonce,
        b"",
        &aad(&tenant, id, order, &job, &key_id, &me, key.epoch),
    )?;
    keys::count_write_under_org_content_key(tx, &tenant, key.epoch).await?;
    tx.execute(
        "UPDATE ai_order_notes SET state = 'dismissed', decided_by = $3, decided_at = now(), \
             version = version + 1, ciphertext = $4, nonce = $5, key_epoch = $6 \
         WHERE organisation_id = $1 AND id = $2 AND state = 'open'",
        &[&tenant, &id, &me, &ciphertext, &nonce.to_vec(), &key.epoch],
    )
    .await?;
    Ok(())
}

/// A stopped key's waiting notes close with it, as its waiting ideas do (sign-off r61): each is
/// dismissed in the name of the person who stopped the key, its body sealed empty.
pub async fn close_of_key(
    tx: &Transaction<'_>,
    auth: &Authority<'_>,
    key_id: &str,
) -> Result<(), AiError> {
    let tenant = auth.ctx.tenant().to_string();
    let me = auth.ctx.actor().to_string();
    let rows = tx
        .query(
            "SELECT id, order_id, job_id, owner FROM ai_order_notes \
             WHERE organisation_id = $1 AND key_id = $2 AND state = 'open' ORDER BY id FOR UPDATE",
            &[&tenant, &key_id],
        )
        .await?;
    for row in &rows {
        let (id, order, job, owner): (String, String, String, String) =
            (row.get(0), row.get(1), row.get(2), row.get(3));
        let key = keys::org_content_key(tx, auth.ctx, auth.tenant_key).await?;
        let nonce = crypto::random_nonce()?;
        let ciphertext = crypto::seal(
            &key.key,
            &nonce,
            b"",
            &aad(&tenant, &id, &order, &job, key_id, &owner, key.epoch),
        )?;
        keys::count_write_under_org_content_key(tx, &tenant, key.epoch).await?;
        tx.execute(
            "UPDATE ai_order_notes SET state = 'dismissed', decided_by = $3, decided_at = now(), \
                 version = version + 1, ciphertext = $4, nonce = $5, key_epoch = $6 \
             WHERE organisation_id = $1 AND id = $2 AND state = 'open'",
            &[&tenant, &id, &me, &ciphertext, &nonce.to_vec(), &key.epoch],
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_plain_short_and_never_a_credential() {
        assert_eq!(
            clean("  Check the VLAN first.\nThen the optic. ").unwrap(),
            "Check the VLAN first.\nThen the optic."
        );
        assert!(matches!(clean("   "), Err(AiError::Malformed(_))));
        assert!(matches!(
            clean(&"a ".repeat(400)),
            Err(AiError::Malformed(_))
        ));
        assert!(matches!(clean("bell\u{7}"), Err(AiError::Malformed(_))));
        assert!(matches!(
            clean("enable secret 5 $1$mERr$hx5rVt7rPNoS4wqbXKX7m0"),
            Err(AiError::LooksSecret)
        ));
    }

    #[test]
    fn a_work_id_names_an_order_and_a_job() {
        assert_eq!(split("order:01ABC:check"), Some(("01ABC", "check")));
        assert_eq!(split("order::check"), None);
        assert_eq!(split("plan:01ABC"), None);
    }
}
