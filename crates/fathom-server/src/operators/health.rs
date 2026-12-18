//! What Admin › Health and Admin › Security read and write (ADR-0108).
//!
//! - [`OperatorStore::health_facts`]: the database's size and answer time, the newest
//!   key-file tick, and (when asked) a links-only walk of the save history.
//! - [`OperatorStore::record_admin_check`]: "I checked the copy", a sealed site entry, because
//!   Fathom cannot see where an operator keeps the key file.
//! - [`OperatorStore::security_entries`] and [`OperatorStore::decide_security_flag`]: the site
//!   entries the security signals read, and an admin's "looks fine" on a flag.
//!
//! A child of `operators` for `requests.rs`'s reason: the parent file does not grow.

use super::*;

/// What an admin may tick off on Health. Only the key file today: backups are read from the
/// backup service's own status file.
pub const ADMIN_CHECKS: &[&str] = &["key_file"];

/// What an admin may say about a security flag.
pub const FLAG_DECISIONS: &[&str] = &["looks_fine", "looked_into"];

/// The newest tick of one admin check.
#[derive(Clone, Debug)]
pub struct AdminCheck {
    pub at_unix: i64,
    pub by: String,
}

#[derive(Clone, Debug)]
pub struct HealthFacts {
    /// `pg_database_size` of this database.
    pub database_bytes: i64,
    /// How long one round trip to the database took, in milliseconds.
    pub database_millis: i64,
    pub key_file_checked: Option<AdminCheck>,
    /// The save history's links-only walk, when it was asked for.
    pub history: Option<crate::chain::Report>,
}

impl OperatorStore {
    /// Health's facts that come from the database. `walk_history` runs
    /// [`chains::verify_site`] links-only; the route caches it, since it reads every entry.
    pub async fn health_facts(
        &self,
        session: &VerifiedSession,
        walk_history: bool,
    ) -> Result<HealthFacts, OperatorError> {
        let acting = self.acting_operator(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_operator_custody(&tx).await?;
        self.check_operator_live(&tx, &acting).await?;

        let started = std::time::Instant::now();
        let database_bytes: i64 = tx
            .query_one("SELECT pg_database_size(current_database())", &[])
            .await?
            .get(0);
        let database_millis = started.elapsed().as_millis() as i64;

        let key_file_checked = self.newest_admin_check(&tx, "key_file").await?;
        let history = if walk_history {
            Some(chains::verify_site(&tx, &self.ring, false).await?)
        } else {
            None
        };
        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(HealthFacts {
            database_bytes,
            database_millis,
            key_file_checked,
            history,
        })
    }

    /// The newest verified tick of `what`. Only the newest few entries of that type are opened:
    /// each is checked by [`chains::read_site_entry_verified`] before its metadata is believed.
    async fn newest_admin_check(
        &self,
        tx: &Transaction<'_>,
        what: &str,
    ) -> Result<Option<AdminCheck>, OperatorError> {
        let rows = tx
            .query(
                "SELECT seq, EXTRACT(EPOCH FROM created_at)::bigint FROM chain_entries \
                  WHERE chain_kind = $1 AND chain_id = $2 AND entry_type = $3 \
                  ORDER BY seq DESC LIMIT 20",
                &[
                    &crate::chain::ChainKind::Site.as_str(),
                    &self.deployment,
                    &EntryType::AdminCheckRecorded.as_str(),
                ],
            )
            .await?;
        for row in &rows {
            let seq: i64 = row.get(0);
            let Some(entry) = chains::read_site_entry_verified(tx, &self.ring, seq).await? else {
                continue;
            };
            let Ok(Json::Obj(m)) = Json::parse_canonical(&entry.metadata) else {
                return Err(OperatorError::Unverifiable("admin check entry"));
            };
            let text = |k: &str| match m.get(k) {
                Some(Json::Str(s)) => Some(s.clone()),
                _ => None,
            };
            if text("what").as_deref() == Some(what) {
                return Ok(Some(AdminCheck {
                    at_unix: row.get(1),
                    by: text("by").unwrap_or_default(),
                }));
            }
        }
        Ok(None)
    }

    /// "I checked the copy": a sealed site entry naming the admin.
    pub async fn record_admin_check(
        &self,
        session: &VerifiedSession,
        what: &str,
    ) -> Result<(), OperatorError> {
        if !ADMIN_CHECKS.contains(&what) {
            return Err(OperatorError::NotFound("an admin check of that name"));
        }
        let acting = self.acting_operator(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_operator_custody(&tx).await?;
        self.check_operator_live(&tx, &acting).await?;
        chains::append_site(
            &tx,
            &self.ring,
            &self.deployment,
            EntryType::AdminCheckRecorded,
            &entry_metadata(
                EntryType::AdminCheckRecorded,
                &[
                    ("what", Json::Str(what.to_string())),
                    ("by", Json::Str(acting)),
                ],
            ),
        )
        .await?;
        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// The newest `scan` site entries, each checked before it is opened, for the security
    /// signals to read.
    pub async fn security_entries(
        &self,
        session: &VerifiedSession,
        scan: i64,
    ) -> Result<Vec<chains::SiteActivity>, OperatorError> {
        let acting = self.acting_operator(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_operator_custody(&tx).await?;
        self.check_operator_live(&tx, &acting).await?;
        // `recent_site_entries` answers at most 500 a page.
        let mut entries: Vec<chains::SiteActivity> = Vec::new();
        while (entries.len() as i64) < scan {
            let before = entries.last().map(|e| e.seq);
            let want = (scan - entries.len() as i64).min(500);
            let page = chains::recent_site_entries(&tx, &self.ring, before, want).await?;
            let done = (page.len() as i64) < want;
            entries.extend(page);
            if done {
                break;
            }
        }
        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(entries)
    }

    /// An admin's word on one flag, sealed beside the entries it is about.
    pub async fn decide_security_flag(
        &self,
        session: &VerifiedSession,
        flag: &str,
        signal: &str,
        decision: &str,
    ) -> Result<(), OperatorError> {
        if !FLAG_DECISIONS.contains(&decision) {
            return Err(OperatorError::NotFound("a decision of that name"));
        }
        let acting = self.acting_operator(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_operator_custody(&tx).await?;
        self.check_operator_live(&tx, &acting).await?;
        chains::append_site(
            &tx,
            &self.ring,
            &self.deployment,
            EntryType::SecurityFlagDecided,
            &entry_metadata(
                EntryType::SecurityFlagDecided,
                &[
                    ("flag", Json::Str(flag.to_string())),
                    ("signal", Json::Str(signal.to_string())),
                    ("decision", Json::Str(decision.to_string())),
                    ("by", Json::Str(acting)),
                ],
            ),
        )
        .await?;
        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

impl OperatorStore {
    /// Mail waiting to be sent, and mail that failed this week, across the server. `None` when
    /// the outbox could not be counted; Health says so rather than showing a zero.
    pub async fn mail_counts(&self) -> Option<(i64, i64)> {
        crate::mail::outbox::counts(&self.pool).await.ok()
    }
}
