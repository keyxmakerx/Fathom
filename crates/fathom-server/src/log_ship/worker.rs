//! The worker that sends each organisation's spooled trail entries (sign-off d49).
//!
//! One server sends, whichever holds [`LOG_SHIP_LOCK_KEY`] (`audit::ShipperLock`), so entries reach
//! a log server in `spool_seq` order. A batch leaves the spool only after the log server took it:
//! syslog over TLS when the bytes were written and flushed, HTTPS when the answer was 2xx. A failed
//! batch is sent again whole, so the far end can see a duplicate (the `seq` is in every entry).
//! `seq` is one sequence for the whole server, so gaps between one organisation's entries are
//! normal and say nothing; it orders entries, it is not tamper evidence (the organisation's own
//! chain is). Past the operator's bound an entry is removed unsent and counted (`dropped`).
//!
//! A log server shipping was turned off for, or moved away from, is still sent the entries that
//! waited for it, for at most [`super::LEAVING_FOR`] (`log_ship_leaving`, migration 0308). The last
//! of them says `off` or `moved`. The settings in force go first, each pass.
//!
//! The HTTPS token is the sealed copy the Steward's save made, used only while the vault login it
//! came from still lets Fathom use it at the same epoch: turning Mode B off in the vault stops it.

use std::sync::Arc;
use std::time::Duration;

use deadpool_postgres::{Pool, Transaction};
use fathom_canon::Json;
use tokio::io::AsyncWriteExt;

use super::{load, open, ship_key, Leaving, LogShipConfig, Settings, Transport};
use crate::invitations::InviteError;
use crate::keys::KeyRing;

/// The advisory-lock key the sending server holds ("FATHMLSH"), beside `audit::SHIPPER_LOCK_KEY`.
pub const LOG_SHIP_LOCK_KEY: i64 = 0x4641_5448_4d4c_5348;

/// How often the worker tries.
pub const INTERVAL: Duration = Duration::from_secs(5);

/// How many entries one send carries.
const BATCH: i64 = 64;

/// Facility 13 (log audit) times 8, plus severity 6 (informational): RFC 5424 §6.2.1.
const PRI: u8 = 13 * 8 + 6;
const APP_NAME: &str = "fathom-trail";

/// How PostgreSQL renders `queued_at`, as `audit` does.
const TIMESTAMP_FORMAT: &str = "YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"";

/// One entry ready to send: its spool number, when it was queued, and its body.
pub struct Ready {
    pub seq: i64,
    pub at: String,
    pub body: Json,
}

impl Ready {
    /// The body with `at` and `seq` added: what the log server receives.
    fn shipped(&self) -> Json {
        let mut m = match &self.body {
            Json::Obj(m) => m.clone(),
            other => std::collections::BTreeMap::from([("body".to_string(), other.clone())]),
        };
        m.insert("at".to_string(), Json::Str(self.at.clone()));
        m.insert("seq".to_string(), Json::Int(self.seq));
        Json::Obj(m)
    }

    fn kind(&self) -> String {
        match &self.body {
            Json::Obj(m) => match m.get("kind") {
                Some(Json::Str(k)) => k.clone(),
                _ => "entry".to_string(),
            },
            _ => "entry".to_string(),
        }
    }
}

/// One RFC 5425 frame: `MSG-LEN SP SYSLOG-MSG` (§4.3), the message RFC 5424's (§6), its MSG the
/// entry as JSON in UTF-8 with the byte-order mark §6.4 asks of a UTF-8 MSG. STRUCTURED-DATA is
/// the nil value for the reason `audit` gives: an SD-ID needs a Private Enterprise Number.
pub fn syslog_frame(entry: &Ready) -> Vec<u8> {
    let mut msg = format!(
        "<{PRI}>1 {ts} - {APP_NAME} - {msgid} - \u{FEFF}",
        ts = crate::audit::sanitise(&entry.at, 64),
        msgid = crate::audit::sanitise(&entry.kind(), 32),
    )
    .into_bytes();
    msg.extend_from_slice(&fitted(entry.shipped()).to_canonical_bytes());
    let mut frame = format!("{} ", msg.len()).into_bytes();
    frame.extend_from_slice(&msg);
    frame
}

/// The most a syslog MSG carries as JSON: RFC 5425 §4.3.1 has a receiver take 2048 octets and
/// SHOULD take 8192, so a frame stays under 8192 with the header's room to spare.
pub const MAX_MSG_JSON: usize = 8000;

/// An entry made to fit [`MAX_MSG_JSON`]: past it the old and new values are left out, and the
/// entry says so (`cut`). Without them it fits: each of its three names is clipped to 200
/// characters when it is spooled (`facts::shippable`).
fn fitted(entry: Json) -> Json {
    let Json::Obj(mut m) = entry else {
        return entry;
    };
    if Json::Obj(m.clone()).to_canonical_bytes().len() > MAX_MSG_JSON
        && m.remove("values").is_some()
    {
        m.insert("cut".to_string(), Json::Str("values".to_string()));
    }
    Json::Obj(m)
}

/// The HTTPS body: a JSON array of the entries.
pub fn https_body(entries: &[Ready]) -> Vec<u8> {
    Json::Arr(entries.iter().map(Ready::shipped).collect()).to_canonical_bytes()
}

/// Send `entries` as `settings` say. `token` is the HTTPS bearer token. Answers what failed, in
/// words for the page.
pub async fn deliver(
    settings: &Settings,
    token: Option<&str>,
    entries: &[Ready],
    loopback: bool,
) -> Result<(), String> {
    let pin = settings
        .pin
        .ok_or_else(|| "no certificate is pinned yet".to_string())?;
    let mut tls = crate::outbound_tls::connect_pinned(&settings.host, settings.port, pin, loopback)
        .await
        .map_err(|e| e.0)?;
    match settings.transport {
        Transport::SyslogTls => {
            let mut wire = Vec::new();
            for e in entries {
                wire.extend_from_slice(&syslog_frame(e));
            }
            let write = async {
                tls.write_all(&wire).await?;
                tls.flush().await?;
                tls.shutdown().await
            };
            tokio::time::timeout(crate::outbound_tls::CONNECT_TIMEOUT, write)
                .await
                .map_err(|_| "the log server stopped reading".to_string())?
                .map_err(|_| "the log server closed the connection".to_string())
        }
        Transport::HttpsJson => {
            use tokio::io::AsyncReadExt;
            let token = token.ok_or_else(|| "the vault login's token is not there".to_string())?;
            let url = crate::vault_outside::OutsideUrl {
                host: settings.host.clone(),
                port: settings.port,
                prefix: String::new(),
            };
            let mut out =
                crate::vault_outside::https::request_bytes(&crate::vault_outside::HttpRequest {
                    method: "POST",
                    url,
                    path: settings.path.clone(),
                    headers: vec![
                        ("Content-Type", "application/json".to_string()),
                        ("Authorization", format!("Bearer {token}")),
                    ],
                    body: https_body(entries),
                })
                .map_err(|e| e.0)?;
            let round = async {
                tls.write_all(&out).await?;
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    match tls.read(&mut buf).await {
                        Ok(0) => break,
                        Ok(n) => {
                            raw.extend_from_slice(&buf[..n]);
                            // The status line is all that is read: a server that keeps the
                            // connection open after it is not waited on.
                            if raw.contains(&b'\n') || raw.len() > 64 * 1024 {
                                break;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                        Err(e) => return Err(e),
                    }
                }
                Ok(raw)
            };
            let raw = tokio::time::timeout(crate::outbound_tls::CONNECT_TIMEOUT, round).await;
            out.iter_mut().for_each(|b| *b = 0);
            let raw = raw
                .map_err(|_| "the log server took too long to answer".to_string())?
                .map_err(|_| "the connection to the log server broke".to_string())?;
            // Only the status line is read: the answer's body is the log server's business.
            let status = raw
                .split(|b| *b == b'\n')
                .next()
                .and_then(|l| std::str::from_utf8(l).ok())
                .filter(|l| l.starts_with("HTTP/1."))
                .and_then(|l| l.split(' ').nth(1))
                .and_then(|c| c.parse::<u16>().ok())
                .ok_or_else(|| "the log server's answer was not HTTP".to_string())?;
            if (200..300).contains(&status) {
                Ok(())
            } else {
                Err(format!("the log server answered {status}"))
            }
        }
    }
}

/// The HTTPS token, opened from Fathom's own copy of the vault login, under vault.key, for this
/// batch: as the Steward who chose it, who must still be a member, a Steward and a holder of the
/// login at its current epoch, through the vault's own checks, and filed as a vault read
/// (`vault_fathom::use_login_for_shipping`; director's check, finding 3). Nothing is kept: a
/// login turned off or deleted in the vault is simply refused at the next batch.
pub async fn token_for(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    fathom_key: Option<&crate::vault_fathom::FathomKey>,
    organisation: &str,
    settings: &Settings,
) -> Result<Option<String>, String> {
    let credential = settings
        .credential
        .as_deref()
        .ok_or_else(|| "no vault login is chosen for the token".to_string())?;
    let fk = fathom_key.ok_or_else(|| {
        "this server has no vault.key, so Fathom cannot use the token's vault login".to_string()
    })?;
    let tenant: crate::repo::OrganisationId = organisation
        .parse()
        .map_err(|_| "the organisation id is not one".to_string())?;
    let actor: crate::repo::AccountId = settings
        .set_by
        .parse()
        .map_err(|_| "the Steward's account id is not one".to_string())?;
    let ctx = crate::repo::open_tenant_context(tx, tenant, actor)
        .await
        .map_err(|_| {
            "the Steward who chose the token is no longer in this organisation; a Steward saves the settings again".to_string()
        })?;
    let tenant_key = crate::keys::tenant_key(tx, ring, &ctx)
        .await
        .map_err(|e| e.to_string())?;
    let watch = crate::grants::EpochWatch::new();
    let auth = crate::grants::Authority {
        ring,
        ctx: &ctx,
        tenant_key: &tenant_key,
        watch: &watch,
    };
    crate::vault_fathom::use_login_for_shipping(tx, &auth, fk, credential)
        .await
        .map(|(mut login, _)| Some(std::mem::take(&mut login.password)))
        .map_err(|e| match super::vault_refusal(e) {
            InviteError::NotOpen(why) => format!("the token's vault login: {why}"),
            InviteError::NotFound => {
                "the token's vault login is gone; a Steward chooses another".to_string()
            }
            other => other.to_string(),
        })
}

async fn custody(tx: &Transaction<'_>) -> Result<(), tokio_postgres::Error> {
    tx.execute(
        "SELECT set_config('app.log_ship_custody', 'yes', true)",
        &[],
    )
    .await
    .map(|_| ())
}

/// Remove entries past the bound, and log servers left past their time with what still waited for
/// them, counting the entries on the organisation's row. A log server left stays listed until its
/// time is up, even with nothing waiting: an act that began before the change may still commit an
/// entry meant for it.
async fn prune(tx: &Transaction<'_>, config: &LogShipConfig) -> Result<(), tokio_postgres::Error> {
    tx.execute(
        "WITH ended AS ( \
             SELECT * FROM ( \
               SELECT organisation_id, last_seq, until_at, \
                      COALESCE(lag(last_seq) OVER \
                        (PARTITION BY organisation_id ORDER BY last_seq), 0) AS after \
                 FROM log_ship_leaving) l WHERE l.until_at < now()), \
           gone AS ( \
             DELETE FROM log_ship_spool s USING ended e \
              WHERE s.organisation_id = e.organisation_id \
                AND s.spool_seq > e.after AND s.spool_seq <= e.last_seq \
             RETURNING s.organisation_id), \
           unlisted AS ( \
             DELETE FROM log_ship_leaving l USING ended e WHERE l.last_seq = e.last_seq), \
           counted AS (SELECT organisation_id, count(*) AS n FROM gone GROUP BY organisation_id) \
         UPDATE organisation_log_shipping o SET dropped = o.dropped + c.n \
           FROM counted c WHERE o.organisation_id = c.organisation_id",
        &[],
    )
    .await?;
    let age = config.max_age.as_secs() as f64;
    tx.execute(
        "WITH gone AS ( \
             DELETE FROM log_ship_spool s \
              WHERE s.queued_at < now() - make_interval(secs => $1) \
                 OR s.spool_seq IN ( \
                    SELECT spool_seq FROM ( \
                      SELECT spool_seq, row_number() OVER \
                        (PARTITION BY organisation_id ORDER BY spool_seq DESC) AS n \
                        FROM log_ship_spool) r WHERE r.n > $2) \
             RETURNING s.organisation_id), \
           counted AS (SELECT organisation_id, count(*) AS n FROM gone GROUP BY organisation_id) \
         UPDATE organisation_log_shipping o SET dropped = o.dropped + c.n \
           FROM counted c WHERE o.organisation_id = c.organisation_id",
        &[&age, &config.max_entries],
    )
    .await
    .map(|_| ())
}

/// The next batch of one organisation with a `spool_seq` above `after` and up to `last`, opened. A
/// row that does not open is removed and counted: left, it would stop everything behind it.
async fn batch(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    organisation: &str,
    after: i64,
    last: i64,
) -> Result<Vec<Ready>, String> {
    let rows = tx
        .query(
            &format!(
                "SELECT spool_seq, body_ct, body_nonce, \
                        to_char(queued_at AT TIME ZONE 'UTC', '{TIMESTAMP_FORMAT}') \
                   FROM log_ship_spool \
                  WHERE organisation_id = $1 AND spool_seq > $3 AND spool_seq <= $4 \
                  ORDER BY spool_seq LIMIT $2"
            ),
            &[&organisation, &BATCH, &after, &last],
        )
        .await
        .map_err(|e| e.to_string())?;
    let key = ship_key(tx, ring, organisation)
        .await
        .map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(rows.len());
    let mut broken: Vec<i64> = Vec::new();
    for r in rows {
        let seq: i64 = r.get(0);
        let opened = open(
            &key,
            organisation,
            "entry",
            seq,
            &r.get::<_, Vec<u8>>(1),
            &r.get::<_, Vec<u8>>(2),
        )
        .and_then(|b| Json::parse_canonical(&b).ok());
        match opened {
            Some(body) => out.push(Ready {
                seq,
                at: r.get(3),
                body,
            }),
            None => broken.push(seq),
        }
    }
    if !broken.is_empty() {
        tracing::error!(
            organisation,
            count = broken.len(),
            "log shipping entries did not open; removed"
        );
        tx.execute(
            "DELETE FROM log_ship_spool WHERE spool_seq = ANY($1)",
            &[&broken],
        )
        .await
        .map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE organisation_log_shipping SET dropped = dropped + $2 WHERE organisation_id = $1",
            &[&organisation, &(broken.len() as i64)],
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(out)
}

async fn note(
    tx: &Transaction<'_>,
    organisation: &str,
    result: &Result<(), String>,
) -> Result<(), tokio_postgres::Error> {
    let why: Option<String> = result.as_ref().err().map(|w| w.chars().take(400).collect());
    tx.execute(
        "UPDATE organisation_log_shipping SET last_try_at = now(), last_error = $2, \
                last_sent_at = CASE WHEN $2::text IS NULL THEN now() ELSE last_sent_at END \
          WHERE organisation_id = $1",
        &[&organisation, &why],
    )
    .await
    .map(|_| ())
}

/// One organisation's next batch, sent: to the log server in force, or to `left`, one shipping no
/// longer goes to. Read in one transaction and settled in another, so no transaction is held while
/// the log server answers; a batch removed meanwhile is simply gone when the second one deletes it.
async fn send_one(
    pool: &Pool,
    ring: &KeyRing,
    config: &LogShipConfig,
    fathom_key: Option<&crate::vault_fathom::FathomKey>,
    organisation: &str,
    left: Option<&Leaving>,
) -> Result<usize, String> {
    let mut client = pool.get().await.map_err(|e| e.to_string())?;
    let (settings, entries, token) = {
        let tx = client.transaction().await.map_err(|e| e.to_string())?;
        custody(&tx).await.map_err(|e| e.to_string())?;
        let (settings, after, last) = match left {
            Some(l) => {
                // Noted before the try, so one that stalls goes behind the others next time.
                tx.execute(
                    "UPDATE log_ship_leaving SET last_try_at = now() WHERE last_seq = $1",
                    &[&l.last_seq],
                )
                .await
                .map_err(|e| e.to_string())?;
                (l.settings.clone(), l.after, l.last_seq)
            }
            None => {
                let settings = load(&tx, organisation).await.map_err(|e| e.to_string())?;
                let Some(settings) = settings.filter(|s| s.on && s.pin.is_some()) else {
                    return Ok(0);
                };
                let after = super::last_leaving_seq(&tx, organisation)
                    .await
                    .map_err(|e| e.to_string())?;
                (settings, after, i64::MAX)
            }
        };
        // Each entry at no more than the level chosen now, whatever it was when it was spooled.
        let entries: Vec<Ready> = batch(&tx, ring, organisation, after, last)
            .await?
            .into_iter()
            .map(|mut e| {
                e.body = super::narrow(&e.body, settings.level);
                e
            })
            .collect();
        tx.commit().await.map_err(|e| e.to_string())?;
        // The token's login is opened in a transaction of its own, as the Steward who chose it,
        // so the vault read it files stands even when the send then fails.
        let token = match settings.transport {
            Transport::HttpsJson if !entries.is_empty() => {
                let tx = client.transaction().await.map_err(|e| e.to_string())?;
                let token = token_for(&tx, ring, fathom_key, organisation, &settings).await;
                if token.is_ok() {
                    tx.commit().await.map_err(|e| e.to_string())?;
                }
                token
            }
            _ => Ok(None),
        };
        (settings, entries, token)
    };
    if entries.is_empty() {
        return Ok(0);
    }
    // The operator's list is read at every send, not only when a Steward saved: a host taken off
    // it is not reached again, and what waits stays until a Steward points shipping elsewhere.
    let result = if !config.allows(organisation, &settings.host) {
        Err("that host is no longer one this server's operator lists for log shipping".to_string())
    } else {
        // The connection goes back to the pool while the log server answers.
        drop(client);
        let r = match token {
            Ok(token) => deliver(&settings, token.as_deref(), &entries, config.loopback).await,
            Err(why) => Err(why),
        };
        client = pool.get().await.map_err(|e| e.to_string())?;
        r
    };
    let tx = client.transaction().await.map_err(|e| e.to_string())?;
    custody(&tx).await.map_err(|e| e.to_string())?;
    if result.is_ok() {
        let seqs: Vec<i64> = entries.iter().map(|e| e.seq).collect();
        tx.execute(
            "DELETE FROM log_ship_spool WHERE spool_seq = ANY($1)",
            &[&seqs],
        )
        .await
        .map_err(|e| e.to_string())?;
    }
    // The page's last result is the log server in force's.
    if left.is_none() {
        note(&tx, organisation, &result)
            .await
            .map_err(|e| e.to_string())?;
    }
    tx.commit().await.map_err(|e| e.to_string())?;
    result.map(|()| entries.len())
}

/// One batch for each log server the organisation has left, so one that is down does not hold up
/// another.
async fn send_left(
    pool: &Pool,
    ring: &KeyRing,
    config: &LogShipConfig,
    fathom_key: Option<&crate::vault_fathom::FathomKey>,
    organisation: &str,
) -> Result<usize, String> {
    let left = {
        let mut client = pool.get().await.map_err(|e| e.to_string())?;
        let tx = client.transaction().await.map_err(|e| e.to_string())?;
        custody(&tx).await.map_err(|e| e.to_string())?;
        let left = super::leaving(&tx, organisation)
            .await
            .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        left
    };
    let mut sent = 0;
    for l in &left {
        match send_one(pool, ring, config, fathom_key, organisation, Some(l)).await {
            Ok(n) => sent += n,
            Err(why) => tracing::info!(
                organisation,
                %why,
                "a batch for a log server shipping has left was not sent"
            ),
        }
    }
    Ok(sent)
}

/// How long one organisation's batch may take, the log server's answer included, before the
/// pass moves on to the next organisation; what it held waits for the next pass. A log server
/// that accepts and then stalls holds up only its own organisation (director's check, minor). The
/// log servers an organisation has left share a second budget, so they never use up the first.
const ORGANISATION_BUDGET: Duration = Duration::from_secs(30);

/// One pass: prune, then one batch for each organisation with entries waiting, and one for each
/// log server it has left.
pub async fn tick(
    pool: &Pool,
    ring: &KeyRing,
    config: &LogShipConfig,
    fathom_key: Option<&crate::vault_fathom::FathomKey>,
) -> Result<usize, String> {
    let organisations: Vec<String> = {
        let mut client = pool.get().await.map_err(|e| e.to_string())?;
        let tx = client.transaction().await.map_err(|e| e.to_string())?;
        custody(&tx).await.map_err(|e| e.to_string())?;
        prune(&tx, config).await.map_err(|e| e.to_string())?;
        let rows = tx
            .query("SELECT DISTINCT organisation_id FROM log_ship_spool", &[])
            .await
            .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        rows.iter().map(|r| r.get(0)).collect()
    };
    let mut sent = 0;
    for organisation in organisations {
        let now = send_one(pool, ring, config, fathom_key, &organisation, None);
        let now = tokio::time::timeout(ORGANISATION_BUDGET, now).await;
        let left = send_left(pool, ring, config, fathom_key, &organisation);
        let left = tokio::time::timeout(ORGANISATION_BUDGET, left).await;
        for round in [now, left] {
            match round {
                Ok(Ok(n)) => sent += n,
                Ok(Err(why)) => {
                    tracing::info!(%organisation, %why, "a log shipping batch was not sent")
                }
                Err(_) => tracing::info!(
                    %organisation,
                    "a log shipping batch took longer than its budget; it waits for the next pass"
                ),
            }
        }
    }
    Ok(sent)
}

/// Run the worker until the process ends. Ships only while this server holds the lock.
pub fn spawn(
    pool: Pool,
    ring: Arc<KeyRing>,
    config: Arc<LogShipConfig>,
    leader: Option<tokio_postgres::Config>,
    fathom_key: Option<Arc<crate::vault_fathom::FathomKey>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut lead: Option<crate::audit::ShipperLock> = None;
        loop {
            tokio::time::sleep(INTERVAL).await;
            if let Some(pg) = &leader {
                if let Some(held) = &lead {
                    if !held.still_held().await {
                        lead = None;
                    }
                }
                if lead.is_none() {
                    match crate::audit::ShipperLock::try_take_key(pg, LOG_SHIP_LOCK_KEY).await {
                        Ok(Some(held)) => lead = Some(held),
                        _ => continue,
                    }
                }
            }
            if let Err(e) = tick(&pool, &ring, &config, fathom_key.as_deref()).await {
                tracing::warn!(error = %e, "the log shipping worker could not finish a pass");
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn ready() -> Ready {
        Ready {
            seq: 9,
            at: "2026-12-11T20:41:00.000000Z".to_string(),
            body: Json::Obj(BTreeMap::from([
                ("kind".to_string(), Json::Str("Device removed".to_string())),
                (
                    "thing".to_string(),
                    Json::Str("sw-old\nline two".to_string()),
                ),
            ])),
        }
    }

    /// RFC 5425 §4.3: the length counts the message's octets exactly, so a name with a line break
    /// in it cannot end the frame early.
    #[test]
    fn a_frame_counts_its_own_octets() {
        let frame = syslog_frame(&ready());
        let space = frame.iter().position(|b| *b == b' ').unwrap();
        let len: usize = std::str::from_utf8(&frame[..space])
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(len, frame.len() - space - 1);
        let msg = String::from_utf8(frame[space + 1..].to_vec()).unwrap();
        assert!(msg.starts_with(
            "<110>1 2026-12-11T20:41:00.000000Z - fathom-trail - Device_removed - \u{FEFF}{"
        ));
        assert!(msg.contains("\"seq\":9") && msg.contains("sw-old\\nline two"));
    }

    #[test]
    fn the_https_body_is_an_array_with_time_and_seq() {
        let body = String::from_utf8(https_body(&[ready()])).unwrap();
        assert!(body.starts_with("[{") && body.contains("\"at\":\"2026-12-11T20:41:00.000000Z\""));
    }

    // ---- A real TLS round, against a log server on this machine ----
    //
    // The certificate is made by `openssl` when the test runs, so no key sits in the tree.

    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use tokio::io::AsyncReadExt;

    struct Cert {
        der: CertificateDer<'static>,
        key: PrivateKeyDer<'static>,
    }

    fn self_signed(dir: &std::path::Path) -> Cert {
        std::fs::create_dir_all(dir).unwrap();
        let ok = std::process::Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:prime256v1",
                "-nodes",
                "-days",
                "1",
                "-subj",
                "/CN=logs.test",
                "-addext",
                "subjectAltName=DNS:logs.test,IP:127.0.0.1",
                "-keyout",
            ])
            .arg(dir.join("k.pem"))
            .arg("-out")
            .arg(dir.join("c.pem"))
            .output()
            .expect("openssl is needed to make a test certificate")
            .status
            .success();
        assert!(ok, "openssl made no certificate");
        Cert {
            der: CertificateDer::from_pem_file(dir.join("c.pem")).unwrap(),
            key: PrivateKeyDer::from_pem_file(dir.join("k.pem")).unwrap(),
        }
    }

    /// A log server that accepts one connection and answers with what it read.
    async fn one_round(
        cert: &Cert,
        reply: &'static [u8],
    ) -> (u16, tokio::task::JoinHandle<Vec<u8>>) {
        let config = rustls::ServerConfig::builder_with_provider(crate::outbound_tls::provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der.clone()], cert.key.clone_key())
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let Ok(mut tls) = acceptor.accept(tcp).await else {
                return Vec::new();
            };
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                match tls.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        got.extend_from_slice(&buf[..n]);
                        if !reply.is_empty() && got.windows(4).any(|w| w == b"\r\n\r\n") {
                            let _ = tls.write_all(reply).await;
                            let _ = tls.shutdown().await;
                            break;
                        }
                    }
                }
            }
            got
        });
        (port, task)
    }

    fn settings(transport: Transport, port: u16, pin: Option<[u8; 32]>) -> Settings {
        Settings {
            on: true,
            transport,
            host: "127.0.0.1".to_string(),
            port,
            path: "/api/v1/logs".to_string(),
            level: crate::log_ship::Level::Names,
            pin,
            credential: None,
            set_by: String::new(),
            set_at_ms: 0,
            last_sent_at_ms: None,
            last_try_at_ms: None,
            last_error: None,
            dropped: 0,
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("fathom-log-ship-{name}-{}", std::process::id()))
    }

    #[tokio::test]
    async fn a_look_sees_the_certificate_and_sends_nothing() {
        let cert = self_signed(&scratch("look"));
        let (port, server) = one_round(&cert, b"").await;
        let fp = crate::outbound_tls::look("127.0.0.1", port, true)
            .await
            .unwrap();
        assert_eq!(fp, crate::outbound_tls::fingerprint(cert.der.as_ref()));
        // The handshake was refused by Fathom's side, so the server read no application data.
        assert!(server.await.unwrap().is_empty());
    }

    /// Director's check, finding 4: without the test's own allowance, loopback is refused before
    /// any connection, as every other internal address always is.
    #[tokio::test]
    async fn an_internal_address_is_refused_before_connecting() {
        let cert = self_signed(&scratch("floor"));
        let (port, server) = one_round(&cert, b"").await;
        let refused = crate::outbound_tls::look("127.0.0.1", port, false)
            .await
            .unwrap_err();
        assert!(refused.0.contains("loopback"), "{}", refused.0);
        for (host, why) in [
            ("169.254.169.254", "link-local"),
            ("::ffff:127.0.0.1", "loopback"),
            ("0.0.0.0", "0.0.0.0/8"),
        ] {
            // Allowed loopback lets loopback through, nothing else.
            let refused = crate::outbound_tls::look(host, port, true)
                .await
                .unwrap_err();
            assert!(refused.0.contains(why), "{host}: {}", refused.0);
        }
        // The listener saw nothing; it is still waiting for its one round, so stop it.
        server.abort();
    }

    #[tokio::test]
    async fn syslog_reaches_the_pinned_server_framed_and_in_order() {
        let cert = self_signed(&scratch("syslog"));
        let (port, server) = one_round(&cert, b"").await;
        let pin = crate::outbound_tls::fingerprint(cert.der.as_ref());
        let mut second = ready();
        second.seq = 10;
        deliver(
            &settings(Transport::SyslogTls, port, Some(pin)),
            None,
            &[ready(), second],
            true,
        )
        .await
        .unwrap();
        let got = server.await.unwrap();
        let mut expected = syslog_frame(&ready());
        let mut s2 = ready();
        s2.seq = 10;
        expected.extend_from_slice(&syslog_frame(&s2));
        assert_eq!(got, expected);
    }

    #[tokio::test]
    async fn another_certificate_is_refused_before_anything_is_sent() {
        let cert = self_signed(&scratch("refuse"));
        let (port, server) = one_round(&cert, b"").await;
        let wrong = crate::outbound_tls::fingerprint(b"not this certificate");
        let refused = deliver(
            &settings(Transport::SyslogTls, port, Some(wrong)),
            None,
            &[ready()],
            true,
        )
        .await
        .unwrap_err();
        assert!(!refused.is_empty());
        assert!(server.await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn https_posts_json_with_the_token_and_reads_the_status() {
        let cert = self_signed(&scratch("https"));
        let pin = crate::outbound_tls::fingerprint(cert.der.as_ref());
        let (port, server) = one_round(&cert, b"HTTP/1.1 204 No Content\r\n\r\n").await;
        deliver(
            &settings(Transport::HttpsJson, port, Some(pin)),
            Some("tok-123"),
            &[ready()],
            true,
        )
        .await
        .unwrap();
        let got = String::from_utf8(server.await.unwrap()).unwrap();
        assert!(got.starts_with("POST /api/v1/logs HTTP/1.1\r\n"), "{got}");
        assert!(got.contains("Authorization: Bearer tok-123\r\n"));

        let (port, _server) = one_round(&cert, b"HTTP/1.1 401 Unauthorized\r\n\r\n").await;
        let refused = deliver(
            &settings(Transport::HttpsJson, port, Some(pin)),
            Some("tok-123"),
            &[ready()],
            true,
        )
        .await
        .unwrap_err();
        assert!(refused.contains("401"), "{refused}");
    }

    #[test]
    fn a_long_entry_drops_its_values_before_its_names_to_fit_a_frame() {
        let long = "v".repeat(600);
        let values: Vec<Json> = (0..16)
            .map(|_| {
                Json::Obj(BTreeMap::from([
                    ("field".to_string(), Json::Str("x".to_string())),
                    ("old".to_string(), Json::Str(long.clone())),
                    ("new".to_string(), Json::Str(long.clone())),
                ]))
            })
            .collect();
        let mut r = ready();
        r.body = Json::Obj(BTreeMap::from([
            ("kind".to_string(), Json::Str("Device changed".to_string())),
            ("thing".to_string(), Json::Str("sw-core".to_string())),
            ("values".to_string(), Json::Arr(values)),
        ]));
        let frame = syslog_frame(&r);
        assert!(frame.len() < 8192, "{}", frame.len());
        let text = String::from_utf8(frame).unwrap();
        assert!(text.contains("\"cut\":\"values\"") && text.contains("sw-core"));
    }
}
