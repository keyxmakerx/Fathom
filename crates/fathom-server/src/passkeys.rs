//! Passkeys as a second factor beside the app code (ADR-0100, migration 0100).
//!
//! The ceremonies' byte checks are `webauthn.rs`; this module is the record: adding, listing
//! and retiring an account's passkeys, and the one call sign-in makes to check an assertion.
//!
//! * **Beside the app code, never instead of it.** A passkey is added only once the app code is
//!   confirmed, so backup codes still cover a lost device and the "has a second factor" gate
//!   (`sessions::verify_inside`) is unchanged.
//! * **Every row is sealed** under the site row key and filed against its chain entry, so a
//!   database writer cannot put their own public key on someone's account.
//! * **Adding and removing need the current app code**, checked and charged by the route before
//!   these functions run (ASVS 5.0.0 6.4.? re-authentication before a factor changes; the same
//!   budget `POST /sessions/end` spends).

use deadpool_postgres::{Pool, PoolError, Transaction};
use fathom_canon::Json;

use crate::authority::{self, RowFacts};
use crate::chain::EntryType;
use crate::chains::{self, ChainStoreError};
use crate::credentials;
use crate::crypto::{self, hex, now_unix, Key32};
use crate::grants::{self, AuthorityError};
use crate::ids;
use crate::keys::KeyRing;
use crate::mail::notices::{self, CredentialChange};
use crate::sessions::{PrincipalKind, VerifiedSession};
use crate::webauthn::{self, RelyingParty, StoredCredential};

/// The most live passkeys one account keeps. Enough for a phone, a laptop, two security keys
/// and spares; a cap so one session cannot grow the table without limit.
pub const MAX_PASSKEYS: i64 = 10;

/// How long a registration challenge lives (the Recommendation's §15.1 recommends 300 s to
/// 600 s for a ceremony's `timeout`).
pub const CHALLENGE_SECONDS: i64 = 300;

/// The longest name a person gives a passkey, in characters.
pub const NAME_MAX: usize = 64;

/// The table a row seal names.
const TABLE: &str = "account_passkeys";

#[derive(Debug)]
pub enum PasskeyError {
    /// `FATHOM_PUBLIC_URL` is unset or cannot be an RP ID.
    Unavailable,
    /// The account has no confirmed app code yet.
    AppCodeFirst,
    TooMany,
    /// The registration challenge is unknown, spent, expired or another session's.
    ChallengeRefused,
    /// The browser's answer did not verify.
    Refused(webauthn::Refused),
    /// This credential id is already registered, to this account or another.
    AlreadyRegistered,
    NoSuchPasskey,
    /// The current password, asked when adding a passkey, did not verify.
    CurrentPasswordRefused,
    Name,
    NotAnAccountSession,
    /// A stored row does not verify against its seal: an integrity alarm.
    Unverifiable(&'static str),
    Corrupt(&'static str),
    Db(tokio_postgres::Error),
    Pool(PoolError),
}

impl std::fmt::Display for PasskeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => f.write_str("passkeys need FATHOM_PUBLIC_URL"),
            Self::AppCodeFirst => f.write_str("set up your authenticator app first"),
            Self::TooMany => f.write_str("this account already has the most passkeys it may keep"),
            Self::ChallengeRefused => f.write_str("the passkey request expired; start again"),
            Self::Refused(r) => write!(f, "passkey refused ({})", r.label()),
            Self::AlreadyRegistered => f.write_str("that passkey is already added"),
            Self::NoSuchPasskey => f.write_str("no such passkey"),
            Self::CurrentPasswordRefused => f.write_str("current password refused"),
            Self::Name => f.write_str("a passkey's name is one line of 1 to 64 characters"),
            Self::NotAnAccountSession => f.write_str("not an account session"),
            Self::Unverifiable(what) => write!(f, "a stored passkey does not verify: {what}"),
            Self::Corrupt(what) => write!(f, "corrupt: {what}"),
            Self::Db(e) => write!(f, "database: {e}"),
            Self::Pool(e) => write!(f, "pool: {e}"),
        }
    }
}

impl std::error::Error for PasskeyError {}

impl From<tokio_postgres::Error> for PasskeyError {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Db(e)
    }
}
impl From<PoolError> for PasskeyError {
    fn from(e: PoolError) -> Self {
        Self::Pool(e)
    }
}
impl From<ChainStoreError> for PasskeyError {
    fn from(_: ChainStoreError) -> Self {
        Self::Corrupt("site chain")
    }
}
impl From<AuthorityError> for PasskeyError {
    fn from(_: AuthorityError) -> Self {
        Self::Corrupt("site row key")
    }
}
impl From<crypto::CryptoError> for PasskeyError {
    fn from(_: crypto::CryptoError) -> Self {
        Self::Corrupt("random source")
    }
}

/// What a registration needs from the server: `navigator.credentials.create()`'s options.
#[derive(Debug)]
pub struct Begun {
    pub challenge: [u8; 32],
    pub rp_id: String,
    pub user_handle: [u8; 32],
    pub user_name: String,
    /// Credential ids already on this account (`excludeCredentials`).
    pub exclude: Vec<Vec<u8>>,
}

/// One passkey as its owner sees it in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasskeySummary {
    pub id: String,
    pub name: String,
    pub created_at_unix: i64,
    pub last_used_at_unix: i64,
    /// BE at creation: a passkey a password manager may copy to the owner's other devices.
    pub backup_eligible: bool,
    pub backup_state: bool,
    pub user_verified: bool,
}

/// A stored row, as read.
struct Row {
    id: String,
    account_id: String,
    credential_id: Vec<u8>,
    public_key: Vec<u8>,
    rp_id: String,
    name: String,
    backup_eligible: bool,
    backup_state: bool,
    user_verified: bool,
    sign_count: i64,
    created_at_unix: i64,
    created_seq: i64,
    last_used_at_unix: i64,
    retired_at_unix: i64,
    retired_seq: Option<i64>,
    row_version: i32,
    row_seal: Vec<u8>,
}

const COLUMNS: &str = "id, account_id, credential_id, public_key, rp_id, name, backup_eligible, \
     backup_state, user_verified, sign_count, EXTRACT(EPOCH FROM created_at)::bigint, \
     created_seq, COALESCE(EXTRACT(EPOCH FROM last_used_at)::bigint, 0), \
     COALESCE(EXTRACT(EPOCH FROM retired_at)::bigint, 0), retired_seq, row_version, row_seal";

fn row_from(r: &tokio_postgres::Row) -> Row {
    Row {
        id: r.get(0),
        account_id: r.get(1),
        credential_id: r.get(2),
        public_key: r.get(3),
        rp_id: r.get(4),
        name: r.get(5),
        backup_eligible: r.get(6),
        backup_state: r.get(7),
        user_verified: r.get(8),
        sign_count: r.get(9),
        created_at_unix: r.get(10),
        created_seq: r.get(11),
        last_used_at_unix: r.get(12),
        retired_at_unix: r.get(13),
        retired_seq: r.get(14),
        row_version: r.get(15),
        row_seal: r.get(16),
    }
}

/// Everything a row's seal covers: what decides a sign-in, and whether it is retired.
struct SealFacts<'a> {
    id: &'a str,
    account_id: &'a str,
    credential_id: &'a [u8],
    public_key: &'a [u8],
    rp_id: &'a str,
    name: &'a str,
    backup_eligible: bool,
    user_verified: bool,
    created_at_unix: i64,
    retired_at_unix: i64,
    chain_seq: i64,
    row_version: i32,
}

fn seal(row_key: &Key32, f: &SealFacts<'_>) -> [u8; 32] {
    let mut map = std::collections::BTreeMap::new();
    let mut put = |k: &str, v: String| {
        map.insert(k.to_string(), Json::Str(v));
    };
    put("account_id", f.account_id.to_string());
    put("credential_id", hex(f.credential_id));
    put("public_key", hex(f.public_key));
    put("rp_id", f.rp_id.to_string());
    put("name", f.name.to_string());
    put("backup_eligible", f.backup_eligible.to_string());
    put("user_verified", f.user_verified.to_string());
    put("created_at_unix", f.created_at_unix.to_string());
    put("retired_at_unix", f.retired_at_unix.to_string());
    authority::row_seal(
        row_key,
        &RowFacts {
            table: TABLE,
            row_id: f.id,
            chain_seq: f.chain_seq,
            row_version: f.row_version,
            row_state: &Json::Obj(map).to_canonical_bytes(),
        },
    )
}

impl Row {
    fn facts(&self) -> Result<SealFacts<'_>, PasskeyError> {
        let chain_seq = match self.row_version {
            1 => self.created_seq,
            _ => self.retired_seq.ok_or(PasskeyError::Unverifiable(
                "retired passkey without its entry",
            ))?,
        };
        Ok(SealFacts {
            id: &self.id,
            account_id: &self.account_id,
            credential_id: &self.credential_id,
            public_key: &self.public_key,
            rp_id: &self.rp_id,
            name: &self.name,
            backup_eligible: self.backup_eligible,
            user_verified: self.user_verified,
            created_at_unix: self.created_at_unix,
            retired_at_unix: self.retired_at_unix,
            chain_seq,
            row_version: self.row_version,
        })
    }

    /// The seal must verify, and a version must match what it says about retirement.
    fn verify(&self, row_key: &Key32) -> Result<(), PasskeyError> {
        let consistent = matches!(
            (self.row_version, self.retired_seq.is_some()),
            (1, false) | (2, true)
        );
        if !consistent || !crypto::ct_eq(&seal(row_key, &self.facts()?), &self.row_seal) {
            return Err(PasskeyError::Unverifiable("account_passkeys row seal"));
        }
        Ok(())
    }

    fn summary(&self) -> PasskeySummary {
        PasskeySummary {
            id: self.id.clone(),
            name: self.name.clone(),
            created_at_unix: self.created_at_unix,
            last_used_at_unix: self.last_used_at_unix,
            backup_eligible: self.backup_eligible,
            backup_state: self.backup_state,
            user_verified: self.user_verified,
        }
    }
}

/// A passkey's name as stored: trimmed, one line, 1 to [`NAME_MAX`] characters.
pub fn checked_name(name: &str) -> Result<String, PasskeyError> {
    let name = name.trim();
    let count = name.chars().count();
    if count == 0 || count > NAME_MAX || name.chars().any(|c| c.is_control()) {
        return Err(PasskeyError::Name);
    }
    Ok(name.to_string())
}

/// The credential custody `credentials.rs` sets for its own acts, reused rather than copied.
async fn enter_custody(tx: &Transaction<'_>, account: &str) -> Result<(), PasskeyError> {
    credentials::enter_credential_custody(tx, account)
        .await
        .map_err(|_| PasskeyError::Corrupt("credential custody"))
}

async fn leave_custody(tx: &Transaction<'_>) -> Result<(), PasskeyError> {
    credentials::leave_custody(tx)
        .await
        .map_err(|_| PasskeyError::Corrupt("credential custody"))
}

async fn live_rows(tx: &Transaction<'_>, account: &str) -> Result<Vec<Row>, PasskeyError> {
    let rows = tx
        .query(
            &format!(
                "SELECT {COLUMNS} FROM account_passkeys \
                  WHERE account_id = $1 AND retired_at IS NULL ORDER BY created_at, id"
            ),
            &[&account],
        )
        .await?;
    Ok(rows.iter().map(row_from).collect())
}

/// The store the credential routes hold.
pub struct PasskeyStore {
    pool: Pool,
    ring: std::sync::Arc<KeyRing>,
    deployment: String,
    rp: Option<RelyingParty>,
}

impl PasskeyStore {
    pub fn new(
        pool: Pool,
        ring: std::sync::Arc<KeyRing>,
        deployment: String,
        rp: Option<RelyingParty>,
    ) -> Self {
        Self {
            pool,
            ring,
            deployment,
            rp,
        }
    }

    pub fn relying_party(&self) -> Option<&RelyingParty> {
        self.rp.as_ref()
    }

    fn acting_account(session: &VerifiedSession) -> Result<String, PasskeyError> {
        if session.kind() != PrincipalKind::Account {
            return Err(PasskeyError::NotAnAccountSession);
        }
        Ok(session.principal_id())
    }

    /// What `begin` would refuse, asked BEFORE the route checks the code, so a refusal never
    /// spends a recovery code. Reads only; asks for no secret.
    pub async fn precheck(&self, session: &VerifiedSession) -> Result<(), PasskeyError> {
        self.rp.as_ref().ok_or(PasskeyError::Unavailable)?;
        let account = Self::acting_account(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_custody(&tx, &account).await?;
        let row = credentials::read_credentials(&tx, &self.ring, &account)
            .await
            .map_err(|_| PasskeyError::Corrupt("account credentials"))?
            .ok_or(PasskeyError::Corrupt("account"))?;
        if !row.totp_confirmed() {
            return Err(PasskeyError::AppCodeFirst);
        }
        if live_rows(&tx, &account).await?.len() as i64 >= MAX_PASSKEYS {
            return Err(PasskeyError::TooMany);
        }
        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// `POST /credentials/passkeys/begin`, after [`Self::precheck`] and the route's code check.
    ///
    /// Asks for the current password too, as replacing the authenticator app does (ADR-0057
    /// decision 3): adding a passkey adds a second factor. The password is checked after the
    /// route's charged code check, so guessing it needs a fresh code each time.
    pub async fn begin(
        &self,
        session: &VerifiedSession,
        current_password: &str,
    ) -> Result<Begun, PasskeyError> {
        let rp = self.rp.as_ref().ok_or(PasskeyError::Unavailable)?;
        let account = Self::acting_account(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_custody(&tx, &account).await?;

        let row = credentials::read_credentials(&tx, &self.ring, &account)
            .await
            .map_err(|_| PasskeyError::Corrupt("account credentials"))?
            .ok_or(PasskeyError::Corrupt("account"))?;
        if !row.totp_confirmed() {
            return Err(PasskeyError::AppCodeFirst);
        }
        let live = live_rows(&tx, &account).await?;
        if live.len() as i64 >= MAX_PASSKEYS {
            return Err(PasskeyError::TooMany);
        }
        if let Some(stored) = row.password_hash.as_deref() {
            if !credentials::verify_password_blocking(stored, current_password).await {
                return Err(PasskeyError::CurrentPasswordRefused);
            }
        }

        tx.execute(
            "DELETE FROM passkey_challenges WHERE expires_at < now()",
            &[],
        )
        .await?;
        let mut challenge = [0u8; 32];
        getrandom::fill(&mut challenge).map_err(|_| PasskeyError::Corrupt("random source"))?;
        tx.execute(
            "INSERT INTO passkey_challenges (challenge, account_id, session_id, expires_at) \
             VALUES ($1, $2, $3, now() + make_interval(secs => $4))",
            &[
                &challenge.to_vec(),
                &account,
                &session.id(),
                &(CHALLENGE_SECONDS as f64),
            ],
        )
        .await?;

        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(Begun {
            challenge,
            rp_id: rp.rp_id.clone(),
            user_handle: webauthn::user_handle(&self.deployment, &account),
            user_name: row.address.clone(),
            exclude: live.into_iter().map(|r| r.credential_id).collect(),
        })
    }

    /// `POST /credentials/passkeys/finish`: spend the challenge, verify the browser's answer,
    /// and keep the credential record.
    pub async fn finish(
        &self,
        session: &VerifiedSession,
        challenge: &[u8],
        client_data_json: &[u8],
        attestation_object: &[u8],
        name: &str,
    ) -> Result<PasskeySummary, PasskeyError> {
        let rp = self.rp.as_ref().ok_or(PasskeyError::Unavailable)?;
        let account = Self::acting_account(session)?;
        let name = checked_name(name)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_custody(&tx, &account).await?;

        // Single use, this account, this session, in time: one fact from here.
        let spent = tx
            .execute(
                "DELETE FROM passkey_challenges \
                  WHERE challenge = $1 AND account_id = $2 AND session_id = $3 \
                    AND expires_at > now()",
                &[&challenge.to_vec(), &account, &session.id()],
            )
            .await?;
        if spent != 1 {
            // The spend is kept even when what follows refuses: a challenge is worth one try.
            leave_custody(&tx).await?;
            tx.commit().await?;
            return Err(PasskeyError::ChallengeRefused);
        }

        let outcome = self
            .keep(
                &tx,
                rp,
                &account,
                challenge,
                client_data_json,
                attestation_object,
                &name,
            )
            .await;
        match outcome {
            Ok(summary) => {
                // A new factor ends the account's other sessions, as a new authenticator app
                // does (ADR-0057 decision 3), in the same transaction.
                credentials::end_other_sessions_after_credential_change(
                    &tx,
                    &self.ring,
                    &self.deployment,
                    &account,
                    session.id(),
                )
                .await
                .map_err(|_| PasskeyError::Corrupt("ending other sessions"))?;
                notices::credential_changed(
                    &tx,
                    &self.ring,
                    &account,
                    CredentialChange::PasskeyAdded,
                )
                .await;
                leave_custody(&tx).await?;
                tx.commit().await?;
                Ok(summary)
            }
            Err(e) => {
                drop(tx);
                // A fresh transaction keeps the challenge spent: the failed one rolled back.
                let tx = client.transaction().await?;
                enter_custody(&tx, &account).await?;
                tx.execute(
                    "DELETE FROM passkey_challenges WHERE challenge = $1 AND account_id = $2",
                    &[&challenge.to_vec(), &account],
                )
                .await?;
                leave_custody(&tx).await?;
                tx.commit().await?;
                Err(e)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn keep(
        &self,
        tx: &Transaction<'_>,
        rp: &RelyingParty,
        account: &str,
        challenge: &[u8],
        client_data_json: &[u8],
        attestation_object: &[u8],
        name: &str,
    ) -> Result<PasskeySummary, PasskeyError> {
        let registered =
            webauthn::verify_registration(rp, challenge, client_data_json, attestation_object)
                .map_err(PasskeyError::Refused)?;

        // Serialised with `recover-operator` before the app code is read: whichever commits
        // second sees the other's work (a cleared app code, or a passkey to retire).
        lock_account_passkeys(tx, account).await?;
        let row = credentials::read_credentials(tx, &self.ring, account)
            .await
            .map_err(|_| PasskeyError::Corrupt("account credentials"))?
            .ok_or(PasskeyError::Corrupt("account"))?;
        if !row.totp_confirmed() {
            return Err(PasskeyError::AppCodeFirst);
        }
        let live = live_rows(tx, account).await?;
        if live.len() as i64 >= MAX_PASSKEYS {
            return Err(PasskeyError::TooMany);
        }

        let id = ids::new_ulid().to_string();
        let appended = chains::append_site(
            tx,
            &self.ring,
            &self.deployment,
            EntryType::PasskeyAdded,
            &grants::entry_metadata(
                EntryType::PasskeyAdded,
                &[
                    ("account", Json::Str(account.to_string())),
                    ("passkey", Json::Str(id.clone())),
                    (
                        "backup_eligible",
                        Json::Str(registered.backup_eligible.to_string()),
                    ),
                    (
                        "user_verified",
                        Json::Str(registered.user_verified.to_string()),
                    ),
                ],
            ),
        )
        .await?;

        let created_at = now_unix();
        let row_key = grants::site_row_key(tx, &self.ring).await?;
        let row_seal = seal(
            &row_key,
            &SealFacts {
                id: &id,
                account_id: account,
                credential_id: &registered.credential_id,
                public_key: &registered.public_key,
                rp_id: &rp.rp_id,
                name,
                backup_eligible: registered.backup_eligible,
                user_verified: registered.user_verified,
                created_at_unix: created_at,
                retired_at_unix: 0,
                chain_seq: appended.seq,
                row_version: 1,
            },
        );
        let inserted = tx
            .execute(
                "INSERT INTO account_passkeys \
                    (id, account_id, credential_id, public_key, rp_id, name, backup_eligible, \
                     backup_state, user_verified, sign_count, created_at, created_seq, \
                     row_version, row_seal) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, to_timestamp($11::bigint), \
                         $12, 1, $13) \
                 ON CONFLICT (credential_id) DO NOTHING",
                &[
                    &id,
                    &account,
                    &registered.credential_id,
                    &registered.public_key.to_vec(),
                    &rp.rp_id,
                    &name,
                    &registered.backup_eligible,
                    &registered.backup_state,
                    &registered.user_verified,
                    &(registered.sign_count as i64),
                    &created_at,
                    &appended.seq,
                    &row_seal.to_vec(),
                ],
            )
            .await?;
        if inserted != 1 {
            // §7.1, "not yet registered for any user". The entry above rolls back with this transaction.
            return Err(PasskeyError::AlreadyRegistered);
        }
        Ok(PasskeySummary {
            id,
            name: name.to_string(),
            created_at_unix: created_at,
            last_used_at_unix: 0,
            backup_eligible: registered.backup_eligible,
            backup_state: registered.backup_state,
            user_verified: registered.user_verified,
        })
    }

    /// `GET /credentials/passkeys`: this account's live passkeys, each checked before it is shown.
    pub async fn list(
        &self,
        session: &VerifiedSession,
    ) -> Result<Vec<PasskeySummary>, PasskeyError> {
        let account = Self::acting_account(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_custody(&tx, &account).await?;
        let rows = live_rows(&tx, &account).await?;
        let row_key = grants::site_row_key(&tx, &self.ring).await?;
        for row in &rows {
            row.verify(&row_key)?;
        }
        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(rows.iter().map(Row::summary).collect())
    }

    /// `POST /credentials/passkeys/remove`, after the route has checked the current app code.
    pub async fn remove(&self, session: &VerifiedSession, id: &str) -> Result<(), PasskeyError> {
        let account = Self::acting_account(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_custody(&tx, &account).await?;
        let found = tx
            .query_opt(
                &format!(
                    "SELECT {COLUMNS} FROM account_passkeys \
                      WHERE id = $1 AND account_id = $2 AND retired_at IS NULL FOR UPDATE"
                ),
                &[&id, &account],
            )
            .await?;
        let Some(found) = found else {
            return Err(PasskeyError::NoSuchPasskey);
        };
        let row = row_from(&found);
        let row_key = grants::site_row_key(&tx, &self.ring).await?;
        row.verify(&row_key)?;
        let appended = chains::append_site(
            &tx,
            &self.ring,
            &self.deployment,
            EntryType::PasskeyRemoved,
            &grants::entry_metadata(
                EntryType::PasskeyRemoved,
                &[
                    ("account", Json::Str(account.clone())),
                    ("passkey", Json::Str(row.id.clone())),
                    ("by", Json::Str("owner".to_string())),
                ],
            ),
        )
        .await?;
        retire(&tx, &row_key, &row, appended.seq, now_unix()).await?;
        // Sessions the removed passkey may have opened end with it.
        credentials::end_other_sessions_after_credential_change(
            &tx,
            &self.ring,
            &self.deployment,
            &account,
            session.id(),
        )
        .await
        .map_err(|_| PasskeyError::Corrupt("ending other sessions"))?;
        notices::credential_changed(&tx, &self.ring, &account, CredentialChange::PasskeyRemoved)
            .await;
        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(())
    }
}

/// Retire one row at version 2, sealed against the entry that retired it.
async fn retire(
    tx: &Transaction<'_>,
    row_key: &Key32,
    row: &Row,
    seq: i64,
    at: i64,
) -> Result<(), PasskeyError> {
    let mut facts = row.facts()?;
    facts.retired_at_unix = at;
    facts.chain_seq = seq;
    facts.row_version = 2;
    let row_seal = seal(row_key, &facts);
    let n = tx
        .execute(
            "UPDATE account_passkeys \
                SET retired_at = to_timestamp($2::bigint), retired_seq = $3, row_version = 2, \
                    row_seal = $4 \
              WHERE id = $1 AND retired_at IS NULL",
            &[&row.id, &at, &seq, &row_seal.to_vec()],
        )
        .await?;
    if n != 1 {
        return Err(PasskeyError::NoSuchPasskey);
    }
    Ok(())
}

/// A transaction-scoped advisory lock on one account's passkeys, so adding one and
/// `recover-operator` retiring them cannot interleave. Needs no table privilege.
async fn lock_account_passkeys(tx: &Transaction<'_>, account: &str) -> Result<(), PasskeyError> {
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtextextended('fathom/passkeys/' || $1, 0))",
        &[&account],
    )
    .await?;
    Ok(())
}

/// `recover-operator`'s dispossession (ADR-0055 decision 8): every live passkey of the account
/// goes with the app code, sealed against the recovery's own entry. Runs under the
/// `app.session_custody` that transaction already holds. Answers how many were retired.
pub async fn retire_all_for_recovery(
    tx: &Transaction<'_>,
    row_key: &Key32,
    account: &str,
    recovery_seq: i64,
    at: i64,
) -> Result<usize, PasskeyError> {
    lock_account_passkeys(tx, account).await?;
    let rows = live_rows(tx, account).await?;
    for row in &rows {
        retire(tx, row_key, row, recovery_seq, at).await?;
    }
    Ok(rows.len())
}

// ---------------------------------------------------------------------------
// Sign-in
// ---------------------------------------------------------------------------

/// An assertion as the sign-in body's tenth field carries it:
/// `LP(credential_id) ‖ LP(clientDataJSON) ‖ LP(authenticatorData) ‖ LP(signature)`.
pub struct Assertion<'a> {
    pub credential_id: &'a [u8],
    pub client_data_json: &'a [u8],
    pub authenticator_data: &'a [u8],
    pub signature: &'a [u8],
}

/// Exactly four fields, each within what a real authenticator sends.
pub fn parse_assertion(blob: &[u8]) -> Option<Assertion<'_>> {
    let (credential_id, rest) = crypto::read_lp(blob)?;
    let (client_data_json, rest) = crypto::read_lp(rest)?;
    let (authenticator_data, rest) = crypto::read_lp(rest)?;
    let (signature, rest) = crypto::read_lp(rest)?;
    let sizes_ok = (1..=webauthn::MAX_CREDENTIAL_ID).contains(&credential_id.len())
        && (1..=4096).contains(&client_data_json.len())
        && (37..=4096).contains(&authenticator_data.len())
        && (8..=72).contains(&signature.len());
    if !rest.is_empty() || !sizes_ok {
        return None;
    }
    Some(Assertion {
        credential_id,
        client_data_json,
        authenticator_data,
        signature,
    })
}

/// A passkey that just signed in.
#[derive(Debug)]
pub struct PasskeyUse {
    pub id: String,
    pub user_verified: bool,
}

/// The credential ids of an account's live passkeys, for the second step's
/// `allowCredentials`. Read inside sign-in, after the password has verified.
pub async fn live_credential_ids(
    tx: &Transaction<'_>,
    account: &str,
) -> Result<Vec<Vec<u8>>, PasskeyError> {
    Ok(live_rows(tx, account)
        .await?
        .into_iter()
        .map(|r| r.credential_id)
        .collect())
}

/// Check an assertion at sign-in, inside the sign-in transaction (`app.session_custody`).
///
/// The outer `Err` is an integrity or database failure; the inner one is a refusal with the
/// label its sealed entry carries. On success the counter, backup state and last use move in
/// this transaction, guarded so a racing sign-in with the same counter loses.
pub async fn verify_at_sign_in(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    rp: Option<&RelyingParty>,
    account: &str,
    session_challenge: &[u8; 32],
    blob: &[u8],
) -> Result<Result<PasskeyUse, &'static str>, PasskeyError> {
    let Some(rp) = rp else {
        return Ok(Err("passkeys_unavailable"));
    };
    let Some(assertion) = parse_assertion(blob) else {
        return Ok(Err("passkey_malformed"));
    };
    let found = tx
        .query_opt(
            &format!(
                "SELECT {COLUMNS} FROM account_passkeys \
                  WHERE account_id = $1 AND credential_id = $2 AND retired_at IS NULL \
                  FOR UPDATE"
            ),
            &[&account, &assertion.credential_id],
        )
        .await?;
    let Some(found) = found else {
        return Ok(Err("passkey_unknown"));
    };
    let row = row_from(&found);
    let row_key = grants::site_row_key(tx, ring).await?;
    row.verify(&row_key)?;

    let challenge = webauthn::signin_challenge(session_challenge);
    let auth = match webauthn::verify_assertion_ceremony(
        rp,
        &StoredCredential {
            public_key: &row.public_key,
            rp_id: &row.rp_id,
            backup_eligible: row.backup_eligible,
        },
        &challenge,
        assertion.client_data_json,
        assertion.authenticator_data,
        assertion.signature,
    ) {
        Ok(auth) => auth,
        Err(refused) => return Ok(Err(refused.label())),
    };

    // §7.2, the signature-counter step. A counter that did not move forward is a clone signal; Fathom refuses it,
    // because the app code is always there as the other way in. Zero on both sides is the
    // ordinary state of a synced passkey.
    let presented = auth.sign_count as i64;
    if (presented != 0 || row.sign_count != 0) && presented <= row.sign_count {
        return Ok(Err("passkey_counter"));
    }
    let moved = tx
        .execute(
            "UPDATE account_passkeys \
                SET sign_count = $2, backup_state = $3, last_used_at = now() \
              WHERE id = $1 AND retired_at IS NULL \
                AND (sign_count < $2 OR (sign_count = 0 AND $2 = 0))",
            &[&row.id, &presented, &auth.backup_state()],
        )
        .await?;
    if moved != 1 {
        return Ok(Err("passkey_counter"));
    }
    Ok(Ok(PasskeyUse {
        id: row.id,
        user_verified: auth.user_verified(),
    }))
}
