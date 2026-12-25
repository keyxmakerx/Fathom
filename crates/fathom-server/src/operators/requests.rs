//! What waits for a second admin, and the two acts the console was missing (ADR-0108).
//!
//! - [`OperatorStore::pending_for_console`]: every operator request and settings change still
//!   open, with what a second admin would sign and whether the caller may sign it.
//! - [`OperatorStore::cancel_operator_request`]: ADR-0055 decision 3's cancel button, the
//!   operator twin of [`OperatorStore::cancel_setting`].
//! - [`OperatorStore::hand_over_setup_code`]: a new admin's setup code, shown once to the admin
//!   who asked for them (Sign-offs, admin rework choice 1 A). Never mailed: ADR-0055 decision 7
//!   keeps mail out of the way into an admin seat.
//!
//! A child of `operators` so the row seals and token helpers stay private to it; the parent
//! file does not grow (`.context/conventions.md`, "One copy of each rule" item 5).

use super::*;

/// One open operator request, as the console shows it.
#[derive(Clone, Debug)]
pub struct PendingOperatorRequest {
    pub id: String,
    pub display_name: String,
    pub address: String,
    pub requested_by: String,
    pub requested_at_unix: i64,
    pub effective_at_unix: i64,
    pub seconded_by: Option<String>,
    /// The live quorum for this requester is two: nothing happens until someone signs.
    pub needs_second: bool,
    /// The caller could sign it now: not the requester, and every clause of `0015` §G's
    /// seconder rule holds for them ([`Operator::is_eligible_to_second`]).
    pub caller_may_sign: bool,
}

/// One open settings change. `value_digest` is what `setting_second_bytes` covers.
#[derive(Clone, Debug)]
pub struct PendingSettingChange {
    pub id: String,
    pub key: String,
    pub requested_by: String,
    pub effective_at_unix: i64,
    pub seconded_by: Option<String>,
    pub needs_second: bool,
    pub caller_may_sign: bool,
    pub value_digest: [u8; 32],
    /// What the change sets, in words, without any secret it carries ("smtp.example.org:587,
    /// STARTTLS, as mailer"). Empty for a key with no reader here.
    pub summary: String,
}

/// An admin whose seat exists but who has never set a password: their setup code is the
/// requester's to hand over.
#[derive(Clone, Debug)]
pub struct SeatAwaitingSetup {
    pub operator_id: String,
    pub display_name: String,
    pub address: String,
    pub requested_by: String,
    pub caller_may_hand_over: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ConsolePending {
    pub operators: Vec<PendingOperatorRequest>,
    pub settings: Vec<PendingSettingChange>,
    pub seats: Vec<SeatAwaitingSetup>,
}

/// How long a handed-over setup code lives: an account invitation's lifetime, since a person
/// carries it to a colleague (ADR-0108).
pub const HANDOVER_LIFETIME: Duration = ENROLMENT_TOKEN_LIFETIME;

impl OperatorStore {
    /// Everything open that the console lists on Health and in Accounts.
    ///
    /// Each row's seal is checked before it is shown: a row that does not verify is an integrity
    /// alarm, never a line in a list someone might sign.
    pub async fn pending_for_console(
        &self,
        session: &VerifiedSession,
    ) -> Result<ConsolePending, OperatorError> {
        let acting = self.acting_operator(session)?;
        let now = now_unix();

        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_operator_custody(&tx).await?;
        self.check_operator_live(&tx, &acting).await?;
        let me = read_operator(&tx, &acting)
            .await?
            .ok_or(OperatorError::NotAnOperator)?;

        let mut out = ConsolePending::default();

        let ids = tx
            .query(
                "SELECT id, EXTRACT(EPOCH FROM requested_at)::bigint FROM operator_requests \
                  WHERE applied_at IS NULL AND cancelled_at IS NULL ORDER BY requested_at",
                &[],
            )
            .await?;
        for row in &ids {
            let id: String = row.get(0);
            let requested_at_unix: i64 = row.get(1);
            let facts = self.read_operator_request(&tx, &id).await?;
            let stored: Vec<u8> = tx
                .query_one(
                    "SELECT row_seal FROM operator_requests WHERE id = $1",
                    &[&id],
                )
                .await?
                .get(0);
            let recomputed = self
                .request_seal(&tx, &facts.as_ref(), facts.chain_seq, facts.row_version)
                .await?;
            if stored.as_slice() != recomputed.as_slice() {
                return Err(OperatorError::Unverifiable("operator request row seal"));
            }
            let needs_second = quorum_for(&tx, &self.ring, &facts.requested_by).await? >= 2;
            out.operators.push(PendingOperatorRequest {
                caller_may_sign: facts.seconded_by.is_none()
                    && needs_second
                    && me.is_eligible_to_second(
                        &verify_operator_row(&tx, &self.ring, &facts.requested_by).await?,
                        now,
                    ),
                id: facts.id,
                display_name: facts.display_name,
                address: facts.address,
                requested_by: facts.requested_by,
                requested_at_unix,
                effective_at_unix: facts.effective_at_unix,
                seconded_by: facts.seconded_by,
                needs_second,
            });
        }

        let ids = tx
            .query(
                "SELECT id FROM site_settings_versions \
                  WHERE applied_at IS NULL AND cancelled_at IS NULL ORDER BY effective_at",
                &[],
            )
            .await?;
        for row in &ids {
            let id: String = row.get(0);
            let setting = self.read_setting_row(&tx, &id).await?;
            let recomputed = self
                .setting_seal(
                    &tx,
                    &setting.facts.as_ref(),
                    setting.chain_seq,
                    setting.row_version,
                )
                .await?;
            if setting.stored_seal != recomputed {
                return Err(OperatorError::Unverifiable("settings row seal"));
            }
            let summary = self.setting_summary(&tx, &setting).await;
            let needs_second = quorum_for(&tx, &self.ring, &setting.facts.requested_by).await? >= 2;
            out.settings.push(PendingSettingChange {
                caller_may_sign: setting.facts.seconded_by.is_none()
                    && needs_second
                    && me.is_eligible_to_second(
                        &verify_operator_row(&tx, &self.ring, &setting.facts.requested_by).await?,
                        now,
                    ),
                id: setting.facts.id.clone(),
                key: setting.facts.key.clone(),
                requested_by: setting.facts.requested_by.clone(),
                effective_at_unix: setting.facts.effective_at_unix,
                seconded_by: setting.facts.seconded_by.clone(),
                needs_second,
                value_digest: setting.facts.value_digest,
                summary,
            });
        }

        // Seats made by a request whose bound account nobody has set up yet (ADR-0108 decision 6).
        tx.execute("SELECT set_config('app.account_custody', 'yes', true)", &[])
            .await?;
        let seats = tx
            .query(
                "SELECT r.created_operator_id, r.display_name, r.address, r.requested_by, b.account_id \
                   FROM operator_requests r \
                   JOIN operators o ON o.id = r.created_operator_id \
                   JOIN operator_account_bindings b ON b.operator_id = o.id \
                  WHERE r.applied_at IS NOT NULL AND o.disabled_at IS NULL \
                  ORDER BY r.applied_at",
                &[],
            )
            .await?;
        tx.execute("SELECT set_config('app.account_custody', 'no', true)", &[])
            .await?;
        for row in &seats {
            let account: String = row.get(4);
            if !account_never_set_up(&tx, &account).await? {
                continue;
            }
            let operator_id: String = row.get(0);
            let requested_by: String = row.get(3);
            out.seats.push(SeatAwaitingSetup {
                caller_may_hand_over: requested_by == acting,
                operator_id,
                display_name: row.get(1),
                address: row.get(2),
                requested_by,
            });
        }

        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(out)
    }

    /// Cancel an operator request before it applies. Any live admin may, as with a settings
    /// change (§5.3): a cancel only stops something, and every one is a sealed entry.
    pub async fn cancel_operator_request(
        &self,
        session: &VerifiedSession,
        request_id: &str,
    ) -> Result<(), OperatorError> {
        let acting = self.acting_operator(session)?;

        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_operator_custody(&tx).await?;
        self.check_operator_live(&tx, &acting).await?;

        let row = self.read_operator_request(&tx, request_id).await?;
        if row.applied_at_unix != 0 || row.cancelled_at_unix != 0 {
            return Err(OperatorError::NotYetEffective);
        }

        let appended = chains::append_site(
            &tx,
            &self.ring,
            &self.deployment,
            EntryType::OperatorRequestCancelled,
            &entry_metadata(
                EntryType::OperatorRequestCancelled,
                &[
                    ("request", Json::Str(request_id.to_string())),
                    ("display_name", Json::Str(row.display_name.clone())),
                    ("cancelled_by", Json::Str(acting)),
                ],
            ),
        )
        .await?;

        let now = now_unix();
        let mut next = row.clone();
        next.cancelled_at_unix = now;
        let version = row.row_version + 1;
        let seal = self
            .request_seal(&tx, &next.as_ref(), row.chain_seq, version)
            .await?;
        let updated = tx
            .execute(
                "UPDATE operator_requests \
                    SET cancelled_at = to_timestamp($2::bigint), cancelled_seq = $3, \
                        row_version = $4, row_seal = $5 \
                  WHERE id = $1 AND cancelled_at IS NULL AND applied_at IS NULL \
                    AND row_version = $6",
                &[
                    &request_id,
                    &now,
                    &appended.seq,
                    &version,
                    &seal.to_vec(),
                    &row.row_version,
                ],
            )
            .await?;
        if updated != 1 {
            return Err(OperatorError::NotYetEffective);
        }

        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// A fresh setup code for a new admin, answered once, to the admin who asked for them.
    ///
    /// Refused alike (`NotFound`) unless: the caller requested this seat, the seat is live, and
    /// its account has never set a password. That last rule is the safety: an admin seat bound
    /// to someone's existing account has nothing to hand over (they sign in with their own
    /// password), and a code from a colleague must never replace a person's password. The
    /// redemption holds the same line ([`SpentSetup::first_setup_only`]).
    ///
    /// Every earlier unspent setup code for the seat is expired first, so one code is alive.
    pub async fn hand_over_setup_code(
        &self,
        session: &VerifiedSession,
        operator_id: &str,
    ) -> Result<Invitation, OperatorError> {
        let acting = self.acting_operator(session)?;
        const REFUSED: OperatorError =
            OperatorError::NotFound("an admin seat waiting for its setup code");

        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_operator_custody(&tx).await?;
        enter_enrolment_custody(&tx).await?;
        self.check_operator_live(&tx, &acting).await?;

        let Some(seat) = read_operator(&tx, operator_id).await? else {
            return Err(REFUSED);
        };
        if seat.disabled_at_unix != 0 || seat.created_by.as_deref() != Some(acting.as_str()) {
            return Err(REFUSED);
        }
        let account: Option<String> = tx
            .query_opt(
                "SELECT account_id FROM operator_account_bindings WHERE operator_id = $1",
                &[&operator_id],
            )
            .await?
            .map(|r| r.get(0));
        // A live account takes its seat by signing in with its own credential: a code here
        // would set a password beside (or instead of) one it already has.
        match account {
            Some(account) if account_never_set_up(&tx, &account).await? => {}
            _ => return Err(REFUSED),
        }

        self.expire_live_tokens(&tx, Purpose::Setup, operator_id, "setup_code_handed_over")
            .await?;
        let invitation = self
            .issue_token(
                &tx,
                Purpose::Setup,
                operator_id,
                &acting,
                "setup_code_handed_over",
                HANDOVER_LIFETIME,
            )
            .await?;
        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(invitation)
    }

    /// A settings change in words, never with its secret. Unknown keys and values that do not
    /// open say nothing rather than guess.
    async fn setting_summary(&self, tx: &Transaction<'_>, row: &SettingRow) -> String {
        if row.facts.key != "smtp"
            && row.facts.key != "security_signals"
            && row.facts.key != crate::in_app_ai::SETTING_KEY
        {
            return String::new();
        }
        let Ok(sealing_key) = self.settings_key(tx).await else {
            return String::new();
        };
        let Ok(nonce) = <[u8; crypto::NONCE_LEN]>::try_from(row.value_nonce.as_slice()) else {
            return String::new();
        };
        let aad = self.settings_aad(&row.facts.id, &row.facts.key, row.value_key_epoch);
        let Ok(value) = crypto::open(&sealing_key, &nonce, &row.value_ct, &aad) else {
            return String::new();
        };
        if row.facts.key == "security_signals" {
            return crate::admin_health::signals_summary(&value);
        }
        if row.facts.key == crate::in_app_ai::SETTING_KEY {
            return crate::in_app_ai::summary(&value);
        }
        match crate::placement::parse_smtp_value(&value) {
            Ok(s) => {
                let user = if s.user.is_empty() {
                    String::new()
                } else {
                    format!(", as {}", s.user)
                };
                format!(
                    "{}:{}, {}{user}, from {}",
                    s.host,
                    s.port,
                    s.tls_mode.as_str(),
                    s.from_address
                )
            }
            Err(_) => String::new(),
        }
    }
}

/// What spending a setup code says beyond whose seat it opens.
pub struct SpentSetup {
    pub operator: String,
    /// The code came from another admin (a request's apply, or a hand-over), not from this
    /// server's own start or its host (`recover-operator`). Such a code may only set a first
    /// password: it never replaces one a person already chose.
    pub first_setup_only: bool,
}

/// ADR-0108 decision 6: an account nobody has set up. No password, no app code, no passkey, no
/// browser key, and no session on record. Only such an account takes a setup code another admin
/// issued; a live one takes its admin seat by signing in with what it already has.
///
/// Reads under the custodies each table asks for, and puts every setting back as it found it,
/// so a caller's own custody is unchanged.
pub(crate) async fn account_never_set_up(
    tx: &Transaction<'_>,
    account: &str,
) -> Result<bool, OperatorError> {
    const SETTINGS: [&str; 4] = [
        "app.account_custody",
        "app.session_custody",
        "app.credential_custody",
        "app.account_id",
    ];
    let mut before = Vec::with_capacity(SETTINGS.len());
    for name in SETTINGS {
        let value: Option<String> = tx
            .query_one("SELECT current_setting($1, true)", &[&name])
            .await?
            .get(0);
        before.push(value.unwrap_or_default());
        let on = if name == "app.account_id" {
            account
        } else {
            "yes"
        };
        tx.execute("SELECT set_config($1, $2, true)", &[&name, &on])
            .await?;
    }
    let row = tx
        .query_opt(
            "SELECT a.password_hash IS NULL AND a.totp_enrolled_at IS NULL \
                AND NOT EXISTS (SELECT 1 FROM account_passkeys p WHERE p.account_id = a.id) \
                AND NOT EXISTS (SELECT 1 FROM account_keys k WHERE k.account_id = a.id) \
                AND NOT EXISTS (SELECT 1 FROM sessions s \
                                 WHERE s.principal_id = a.id AND s.principal_kind = 'steward') \
               FROM accounts a WHERE a.id = $1",
            &[&account],
        )
        .await?;
    for (name, value) in SETTINGS.iter().zip(&before) {
        tx.execute("SELECT set_config($1, $2, true)", &[name, value])
            .await?;
    }
    Ok(row.map(|r| r.get::<_, bool>(0)).unwrap_or(false))
}

impl OperatorStore {
    /// [`sponsor_pair`], read from the register in the act's own transaction: refused as
    /// [`OperatorError::SeconderNotIndependent`], the answer `0015` §G's trigger gives.
    pub(crate) async fn refuse_sponsor_pair(
        &self,
        tx: &Transaction<'_>,
        seconder: &str,
        requester: &str,
    ) -> Result<(), OperatorError> {
        let a = verify_operator_row(tx, &self.ring, seconder).await?;
        let b = verify_operator_row(tx, &self.ring, requester).await?;
        if sponsor_pair(&a, &b) {
            return Err(OperatorError::SeconderNotIndependent);
        }
        Ok(())
    }
}
