//! **The person's credential**, against a real PostgreSQL and — where the
//! claim is about what a caller can tell from an answer — through the real
//! router over a real socket.
//!
//! ADR-0055 decision 10, `migrations/0018_credentials.sql`,
//! `migrations/0021_operator_seat_hold.sql`, and stream (a) of
//! `docs/archive/2026-09-21-adr-0055-build-contracts.md`.
//!
//! **Every test here is written against a claim, and its name is the claim**
//! (CLAUDE.md rule 2). Two consequences, stated before anybody reads the file,
//! because they are the difference between this suite and one that passes
//! while proving nothing:
//!
//! - **the passwords are real passwords.** Fifteen to twenty characters of the
//!   shape a person actually chooses — a four-word passphrase, not a synthetic
//!   string tuned to whatever the policy happens to check. A credential leak
//!   once survived four reviews in this project because the test used a
//!   password longer than any real device would take, and CLAUDE.md rule 2 is
//!   that finding written down.
//! - **the replayed code is a genuine, currently-valid six-digit code**,
//!   computed from the enrolled secret at the step the clock is actually in,
//!   and presented twice inside that same thirty-second step. A test that
//!   replayed an expired code would prove the skew window and not the replay
//!   refusal, and the replay refusal is the `<=` in
//!   `credentials::verify_totp`.

#[path = "support/authenticator.rs"]
mod authenticator;
mod support;

use std::sync::Arc;
use std::time::Duration;

use deadpool_postgres::Pool;
use fathom_server::api::{self, ApiState, CredentialApiState};
use fathom_server::authority::SoftwareKey;
use fathom_server::chains;
use fathom_server::client_address::ClientAddress;
use fathom_server::credentials::{self, CredentialError, CredentialStore};
use fathom_server::crypto::Key32;
use fathom_server::grants::EpochWatch;
use fathom_server::keys::KeyRing;
use fathom_server::operators::{OperatorStore, Purpose};
use fathom_server::repo;
use fathom_server::sessions::{
    self, Assurance, PrincipalKind, SessionError, SessionStore, SignInAttempt, SignInLimits,
    SignedIn, VerifiedSession,
};

/// The same master key every other suite uses: ADR-0043 §4 stamps the
/// configured key's id per database and refuses a second.
const MASTER: [u8; 32] = [21; 32];

/// **This binary gets a deployment of its own.** Its tag is `cred`, so its
/// database is `fathom_isolated_<fingerprint>_cred` and the other ADR-0055
/// streams' databases are somebody else's to drop.
///
/// It needs one for the reason `tests/operators.rs` gives for its own: §6.3's
/// first operator is minted once per deployment, the setup-token test below
/// bootstraps one, and the shared test database is one deployment several
/// binaries write to.
const TAG: &str = "cred";

static DEPLOYMENT: tokio::sync::OnceCell<Pool> = tokio::sync::OnceCell::const_new();

/// One test at a time inside this binary: several count site-chain entries of
/// a type across the whole chain, and the deployment is this binary's alone.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn ring() -> Arc<KeyRing> {
    Arc::new(KeyRing::from_keys(
        Key32::from_bytes(MASTER),
        Key32::from_bytes(support::SITE_CHAIN_MASTER),
    ))
}

async fn deployment() -> Pool {
    DEPLOYMENT
        .get_or_init(|| async {
            let pool = support::isolated_deployment(TAG).await;
            let client = pool.get().await.expect("connection");
            chains::register_deployment(&**client)
                .await
                .expect("stamp the deployment id, exactly as main.rs does at startup");
            pool.clone()
        })
        .await
        .clone()
}

async fn superuser() -> tokio_postgres::Client {
    support::superuser_on_isolated(TAG).await
}

use fathom_server::crypto::now_unix;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn unique(prefix: &str) -> String {
    format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
}

/// A source address this call and no other will ever use: the sign-in rate
/// limit counts per source string, and a suite that shared one would trip its
/// own cap on the third run.
fn a_source_of_its_own() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "198.51.100.44-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

// ---------------------------------------------------------------------------
// The passwords these tests use
// ---------------------------------------------------------------------------

/// **A real password**: four words, twenty-eight characters, the shape the
/// XKCD-passphrase advice every password manager now repeats produces. Not
/// fifteen `a`s, and not a string built to satisfy the check.
const A_REAL_PASSWORD: &str = "harbour-lantern-copper-nine";

/// A second one, for the reset that has to change it to something.
const ANOTHER_REAL_PASSWORD: &str = "quarry-signal-velvet-eleven";

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

async fn sessions_store(pool: &Pool, ring: Arc<KeyRing>) -> SessionStore {
    let client = pool.get().await.expect("connection");
    let deployment = chains::deployment_id(&**client)
        .await
        .expect("this deployment is stamped at startup");
    SessionStore::new(pool.clone(), ring, deployment, SignInLimits::defaults())
}

async fn credential_store(pool: &Pool, ring: Arc<KeyRing>) -> CredentialStore {
    let client = pool.get().await.expect("connection");
    let deployment = chains::deployment_id(&**client)
        .await
        .expect("this deployment is stamped at startup");
    CredentialStore::new(pool.clone(), ring, deployment)
}

async fn operator_store(pool: &Pool, ring: Arc<KeyRing>) -> OperatorStore {
    let client = pool.get().await.expect("connection");
    let deployment = chains::deployment_id(&**client)
        .await
        .expect("this deployment is stamped at startup");
    OperatorStore::with_delay(pool.clone(), ring, deployment, Duration::from_secs(1))
}

/// One account and the key it would sign with if it had one enrolled.
#[derive(Clone)]
struct Person {
    account: repo::AccountId,
    address: String,
}

async fn an_account(pool: &Pool, name: &str) -> Person {
    let address = unique(name);
    let account = repo::create_account(pool, &address, name)
        .await
        .expect("create account")
        .id;
    Person { account, address }
}

/// Sign in with a password, and whatever second factor is handed over.
async fn sign_in_with(
    store: &SessionStore,
    person: &Person,
    password: &str,
    code: &str,
) -> Result<(SignedIn, SoftwareKey), SessionError> {
    let session_key = SoftwareKey::random().expect("a session keypair");
    let pubkey = session_key.public_key();
    let source = a_source_of_its_own();
    let challenge = store
        .issue_challenge(PrincipalKind::Account, &person.address, &pubkey, &source)
        .await?;
    let signed_in = store
        .sign_in_with_credentials(&SignInAttempt {
            kind: PrincipalKind::Account,
            session_pubkey: &pubkey,
            nonce: &challenge.nonce,
            evidence_sig: b"",
            password,
            totp_code: code,
            source: &source,
            account_session_id: "",
            account_session_sig: b"",
            grace_token: b"",
            user_agent: "",
        })
        .await?;
    Ok((signed_in, session_key))
}

async fn verify(
    store: &SessionStore,
    signed_in: &SignedIn,
    session_key: &SoftwareKey,
    method: &str,
    path: &str,
    body: &[u8],
) -> VerifiedSession {
    try_verify(store, signed_in, session_key, method, path, body)
        .await
        .expect("a live session verifies its own signed request")
}

async fn try_verify(
    store: &SessionStore,
    signed_in: &SignedIn,
    session_key: &SoftwareKey,
    method: &str,
    path: &str,
    body: &[u8],
) -> Result<VerifiedSession, SessionError> {
    let counter = next_counter(&signed_in.session_id).await;
    try_verify_with_counter(store, signed_in, session_key, method, path, body, counter).await
}

/// [`try_verify`], with the counter given: for a test on a pool of its own,
/// where `next_counter`'s hardcoded, shared-deployment superuser cannot reach it.
async fn try_verify_with_counter(
    store: &SessionStore,
    signed_in: &SignedIn,
    session_key: &SoftwareKey,
    method: &str,
    path: &str,
    body: &[u8],
    counter: i64,
) -> Result<VerifiedSession, SessionError> {
    let nonce = store
        .issue_request_nonce(&signed_in.session_id, &signed_in.token)
        .await?;
    let unix_ms = now_ms();
    let message = sessions::request_bytes(
        &signed_in.session_id,
        method,
        path,
        &sessions::body_digest(body),
        &nonce,
        unix_ms,
        counter,
    );
    store
        .verify_request(&sessions::SignedRequest {
            session_id: &signed_in.session_id,
            method,
            path,
            body,
            nonce,
            unix_ms,
            counter,
            signature: session_key.sign(&message),
        })
        .await
}

/// [`verify`], over [`try_verify_with_counter`].
async fn verify_with_counter(
    store: &SessionStore,
    signed_in: &SignedIn,
    session_key: &SoftwareKey,
    method: &str,
    path: &str,
    body: &[u8],
    counter: i64,
) -> VerifiedSession {
    try_verify_with_counter(store, signed_in, session_key, method, path, body, counter)
        .await
        .expect("a live session verifies its own signed request")
}

async fn next_counter(session_id: &str) -> i64 {
    next_counter_on("cred", session_id).await
}

/// [`next_counter`], against an isolated deployment of its own rather than
/// the SHARED one `superuser()`'s hardcoded `TAG` reaches.
async fn next_counter_on(tag: &str, session_id: &str) -> i64 {
    let mark: i64 = support::superuser_on_isolated(tag)
        .await
        .query_one(
            "SELECT request_counter FROM sessions WHERE id = $1",
            &[&session_id],
        )
        .await
        .expect("the session row")
        .get(0);
    mark + 1
}

/// The secret this account's app code is computed from, opened as the server
/// opens it.
///
/// **Read through the real key derivation, not off the column**, because the
/// claim these tests make is that a code a real authenticator would produce is
/// accepted — and an authenticator computes from the secret the server showed
/// it, which is this.
///
/// The PENDING secret, not the live one — read between `enrol_totp` and `confirm_totp`.
async fn totp_secret_of(pool: &Pool, ring: &KeyRing, account: &str) -> Vec<u8> {
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    tx.execute("SELECT set_config('app.session_custody', 'yes', true)", &[])
        .await
        .expect("session custody");
    let deployment: String = tx
        .query_one("SELECT id FROM deployments", &[])
        .await
        .expect("this deployment is stamped at startup")
        .get(0);
    let row = credentials::read_credentials(&tx, ring, account)
        .await
        .expect("read")
        .expect("the account exists");
    let key = credentials::totp_key_for(&tx, ring)
        .await
        .expect("the credential key");
    let secret = row
        .totp_pending_secret(&key, &deployment, account)
        .expect("open the pending secret")
        .expect("a secret is pending confirmation");
    tx.rollback().await.expect("rollback");
    secret
}

/// The code a real authenticator application would be showing right now.
fn a_live_code(secret: &[u8]) -> String {
    credentials::totp_code(secret, credentials::totp_step(now_unix()))
}

/// An account with a password and a confirmed app code: the state every
/// ordinary sign-in test starts from.
struct Enrolled {
    person: Person,
    secret: Vec<u8>,
    backup_codes: Vec<String>,
}

async fn an_enrolled_account(
    pool: &Pool,
    ring: &Arc<KeyRing>,
    sessions: &SessionStore,
    credentials_store: &CredentialStore,
    name: &str,
) -> Enrolled {
    let person = an_account(pool, name).await;

    // The password is set through the account's own session, which needs a
    // session — so the first one is set straight on the store, exactly as the
    // setup route does for the first operator.
    set_password_directly(pool, ring, credentials_store, &person, A_REAL_PASSWORD).await;

    // Sign in with the password and no app code: `A0`, which for a steward
    // holding no operator custody is a full session (design §5.1).
    let (signed_in, session_key) = sign_in_with(sessions, &person, A_REAL_PASSWORD, "")
        .await
        .expect("a password-only steward signs in");
    assert_eq!(
        assurance_of(&signed_in.session_id).await,
        "A0",
        "a password and no app code is A0"
    );

    let session = verify(
        sessions,
        &signed_in,
        &session_key,
        "POST",
        "/credentials/totp/enrol",
        b"",
    )
    .await;
    credentials_store
        .enrol_totp(&session, "", "")
        .await
        .expect("enrol an app code");

    let secret = totp_secret_of(pool, ring, &person.account.to_string()).await;
    let session = verify(
        sessions,
        &signed_in,
        &session_key,
        "POST",
        "/credentials/totp/confirm",
        b"",
    )
    .await;
    let backup_codes = credentials_store
        .confirm_totp(&session, &a_live_code(&secret))
        .await
        .expect("a real six-digit code confirms the enrolment");

    Enrolled {
        person,
        secret,
        backup_codes,
    }
}

/// Set a password without a session, the way `/enrolment/operator/setup` and
/// `/credentials/reset/redeem` do — used only to bootstrap a fixture into the
/// state a test is actually about.
async fn set_password_directly(
    pool: &Pool,
    ring: &Arc<KeyRing>,
    _store: &CredentialStore,
    person: &Person,
    password: &str,
) {
    let hash = credentials::hash_password(password).expect("hash");
    let mut client = pool.get().await.expect("connection");
    let tx = client.transaction().await.expect("begin");
    tx.execute("SELECT set_config('app.reset_custody', 'yes', true)", &[])
        .await
        .expect("reset custody");
    // **The hash and its seal in ONE statement**, which is the shape `0025`
    // §B's constraint trigger requires of anything that puts a first
    // credential on a row — `credentials::seal_for_write`'s own doc is the
    // rule and `CredentialStore::set_password` is the worked example. A
    // fixture that wrote the hash alone would be writing the tier-2 state
    // `a_credential_column_changed_outside_this_server_is_unverifiable` is
    // about, and the database refuses it.
    let account = person.account.to_string();
    let mut next = credentials::read_credentials(&tx, ring, &account)
        .await
        .expect("read")
        .expect("the account exists");
    next.password_hash = Some(hash.clone());
    let seal = credentials::seal_for_write(&tx, ring, &account, &mut next, None)
        .await
        .expect("seal the credential columns");
    tx.execute(
        "UPDATE accounts SET password_hash = $2, credential_seal = $3, \
                credential_row_version = $4, credential_seq = $5 \
          WHERE id = $1",
        &[
            &account,
            &hash,
            &seal,
            &next.credential_row_version,
            &next.seq_column(),
        ],
    )
    .await
    .expect("set the password");
    tx.commit().await.expect("commit");
}

async fn assurance_of(session_id: &str) -> String {
    superuser()
        .await
        .query_one(
            "SELECT assurance FROM sessions WHERE id = $1",
            &[&session_id],
        )
        .await
        .expect("the session row")
        .get(0)
}

async fn site_entries_of(entry_type: &str) -> i64 {
    superuser()
        .await
        .query_one(
            "SELECT count(*) FROM chain_entries WHERE chain_kind = 'site' AND entry_type = $1",
            &[&entry_type],
        )
        .await
        .expect("count entries")
        .get(0)
}

// ---------------------------------------------------------------------------
// The round trip
// ---------------------------------------------------------------------------

/// **A real password and a real six-digit code open a session, and the session
/// says which two factors made it.**
#[tokio::test]
async fn a_password_and_a_real_app_code_make_an_a0t_session() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "steward").await;

    assert_eq!(
        enrolled.backup_codes.len(),
        10,
        "ADR-0055 decision 10: ten single-use backup codes, shown once"
    );
    for code in &enrolled.backup_codes {
        assert_eq!(
            code.chars().filter(|c| *c != '-').count(),
            16,
            "sixteen Crockford base32 characters is eighty bits: {code}"
        );
    }

    // **A code from a step the confirmation did not spend.** Confirming the
    // enrolment spent the step it was made in — that is `totp_last_step` doing
    // its job — so a test that is not ABOUT the replay has to wait for the
    // step to turn over rather than pretend it did not happen.
    let code = wait_for_a_fresh_code(&enrolled.secret).await;
    assert_eq!(code.len(), 6, "a real app code is six digits: {code}");
    let (signed_in, _key) = sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, &code)
        .await
        .expect("a password and a live app code sign in");
    assert_eq!(
        assurance_of(&signed_in.session_id).await,
        "A0T",
        "a password plus a verified app code is A0T (migration 0018 §B2)"
    );

    // And the two acts are on the site chain under 0018 §F's own names.
    assert!(site_entries_of("totp_enrolled").await >= 1);
    assert!(site_entries_of("account_signin").await >= 1);
}

/// **A code that verifies is refused the SECOND time, inside its own
/// thirty-second step.**
///
/// The claim is the `<=` in `credentials::verify_totp` and `0018` §B's
/// `totp_last_step`, and the only way to test it is with a code that is
/// genuinely valid at the moment it is replayed — CLAUDE.md rule 2. A test
/// that waited for the step to turn over would be testing the skew window.
#[tokio::test]
async fn a_real_app_code_replayed_inside_its_own_step_is_refused() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "replay").await;

    // One step, held for the whole test, so both attempts are the same code at
    // the same step and the second is a replay and not an expiry. It has to be
    // a step the confirmation did not already spend — otherwise the FIRST use
    // is the replay and the test proves nothing about the second.
    let code = wait_for_a_fresh_code(&enrolled.secret).await;
    let step = credentials::totp_step(now_unix());

    let first = sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, &code).await;
    assert!(first.is_ok(), "the first use of a live code: {first:?}");

    let second = sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, &code).await;
    assert!(
        matches!(second, Err(SessionError::PasswordRefused)),
        "a code accepted once must be refused the second time even though it still verifies: \
         {second:?}"
    );

    // And the refusal is not the clock catching up: the same secret at the
    // NEXT step is still accepted, so what refused the replay was the stored
    // high-water mark.
    let next = credentials::totp_code(&enrolled.secret, step + 1);
    if next != code {
        let third = sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, &next).await;
        assert!(
            third.is_ok(),
            "the next step's code must still work, or the replay refusal is a lockout: {third:?}"
        );
    }
}

/// **A backup code stands in for the app code, once.**
///
/// ADR-0055 decision 10's *"Ten single-use backup codes ... for the lost
/// phone"*, and the lead's resolution 3: six digits is a TOTP code, anything
/// else is tried as a backup code, so there is one field on the form.
#[tokio::test]
async fn a_backup_code_signs_in_once_and_then_never_again() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "lostphone").await;

    let code = enrolled.backup_codes[0].clone();
    // Typed as a person would type it off paper: hyphens and all, and in the
    // lower case a keyboard produces without a shift key.
    let typed = code.to_lowercase();
    let first = sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, &typed).await;
    assert!(
        first.is_ok(),
        "a backup code typed as it was printed must work: {first:?}"
    );

    let second = sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, &typed).await;
    assert!(
        matches!(second, Err(SessionError::PasswordRefused)),
        "a backup code is single use: {second:?}"
    );

    // A DIFFERENT one of the ten still works, so the first spend did not burn
    // the batch.
    let another = enrolled.backup_codes[1].clone();
    assert!(
        sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, &another)
            .await
            .is_ok(),
        "spending one code must not spend the other nine"
    );
    assert!(site_entries_of("backup_code_used").await >= 2);
}

/// **A wrong password is refused, and a right password with no code opens
/// nothing once a code is enrolled.**
///
/// **Amended 2026-09-22 by ADR-0056 decision 3.** The empty-code case was
/// `PasswordRefused` — one sentence, and the client had no way to tell "ask
/// for the code" from "that was wrong". It is now the typed
/// `SecondFactorNeeded`, which is what makes sign-in two steps. What the claim
/// in the name says is unchanged and is what this still asserts: **no session
/// is issued** by the password alone. The ADR names what the second step gives
/// up — it tells whoever typed the right password that it was right — and why
/// every surveyed product makes the same trade.
#[tokio::test]
async fn once_an_app_code_is_enrolled_the_password_alone_is_not_enough() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "twofactor").await;

    let refused = sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, "").await;
    assert!(
        matches!(refused, Err(SessionError::SecondFactorNeeded)),
        "the app code is required once enrolled, and the client is told which screen comes \
         next rather than being told its credential was wrong: {refused:?}"
    );

    let code = a_live_code(&enrolled.secret);
    let wrong = sign_in_with(
        &sessions,
        &enrolled.person,
        "harbour-lantern-copper-ten",
        &code,
    )
    .await;
    assert!(
        matches!(wrong, Err(SessionError::PasswordRefused)),
        "a wrong password is refused however good the code is: {wrong:?}"
    );
}

// ---------------------------------------------------------------------------
// Anti-enumeration — decision 7 / ASVS 5.0.0 6.3.8
// ---------------------------------------------------------------------------

/// **A wrong password on a known address and an address that belongs to nobody
/// answer identically, over the wire.**
///
/// Status, every header and every byte of the body. The account oracle `0014`
/// §A closed was read off a HEADER and not off a status, so a test about two
/// answers being the same has to compare the whole of both.
///
/// **What is NOT claimed** is that the two take the same time. An address that
/// resolves goes on to run a memory-hard hash; one that does not stops
/// earlier. That difference is real, it is not measured here, and
/// `credentials::CredentialStore::request_reset` and
/// `SessionError::SignInRefused` both say so in the same words.
#[tokio::test]
async fn a_wrong_password_and_an_unknown_address_answer_identically() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = Arc::new(sessions_store(&pool, Arc::clone(&ring)).await);
    let creds = credential_store(&pool, Arc::clone(&ring)).await;

    let person = an_account(&pool, "known").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;

    let addr = serve(api::router(ApiState {
        sessions: Arc::clone(&sessions),
        watch: Arc::new(EpochWatch::new()),
        ring: Arc::clone(&ring),
        client_address: ClientAddress::peer(),
    }))
    .await;

    let known = one_failed_sign_in(addr, &person.address).await;
    let unknown = one_failed_sign_in(addr, &unique("nobody@example.org")).await;

    assert_eq!(
        known, unknown,
        "a wrong password on a real address and an address that belongs to nobody must be one \
         answer: status, headers and body"
    );
    assert_eq!(known.0, "401", "and it is a refusal: {known:?}");
}

/// **`POST /credentials/reset` answers the same for every address**, including
/// one that belongs to nobody. Decision 7's *"the same answer ... for every
/// address"*.
#[tokio::test]
async fn forgot_my_password_answers_the_same_for_an_address_that_belongs_to_nobody() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = Arc::new(sessions_store(&pool, Arc::clone(&ring)).await);
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let person = an_account(&pool, "forgetful").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;
    support::give_password_and_app_code(&pool, &ring, &person.account.to_string(), None).await;

    let addr = credential_surface(&pool, &ring, Arc::clone(&sessions)).await;

    let mut body = Vec::new();
    lp(&mut body, person.address.as_bytes());
    let real = post_full(addr, "/credentials/reset", &body).await;

    let mut body = Vec::new();
    lp(&mut body, unique("ghost@example.org").as_bytes());
    let ghost = post_full(addr, "/credentials/reset", &body).await;

    assert_eq!(
        real, ghost,
        "the forgot-password route must answer the same for an address that exists and one that \
         does not"
    );
    assert_eq!(real.0, "200", "and it is a 200 either way: {real:?}");

    // And the act is not vacuous: a token was really written for the address
    // that exists, and none for the one that does not. It is written after the
    // answer has left, so it is waited for.
    assert_eq!(
        reset_tokens_of(&person, 1).await,
        1,
        "the real address gets a token"
    );
    assert!(site_entries_of("reset_requested").await >= 1);
}

/// How many reset tokens an account has, waiting up to five seconds for at least
/// `want`: the route issues a token after it has answered.
async fn reset_tokens_of(person: &Person, want: i64) -> i64 {
    let db = superuser().await;
    let mut tokens = 0;
    for _ in 0..100 {
        tokens = db
            .query_one(
                "SELECT count(*) FROM password_reset_tokens WHERE account_id = $1",
                &[&person.account.to_string()],
            )
            .await
            .expect("count")
            .get(0);
        if tokens >= want {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokens
}

/// **The system account (`0074`) signs in to nothing and resets nothing.** Its
/// address answers a password sign-in and a forgotten-password request exactly
/// as an address that belongs to nobody does, and no reset token is minted.
#[tokio::test]
async fn the_system_accounts_address_answers_as_an_address_that_belongs_to_nobody() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = Arc::new(sessions_store(&pool, Arc::clone(&ring)).await);
    let creds = credential_store(&pool, Arc::clone(&ring)).await;

    let addr = serve(api::router(ApiState {
        sessions: Arc::clone(&sessions),
        watch: Arc::new(EpochWatch::new()),
        ring: Arc::clone(&ring),
        client_address: ClientAddress::peer(),
    }))
    .await;
    let system = one_failed_sign_in(addr, "system@fathom.invalid").await;
    let nobody = one_failed_sign_in(addr, &unique("nobody@example.org")).await;
    assert_eq!(system, nobody, "the system account's address names nobody");

    let token = creds
        .issue_reset_token("system@fathom.invalid", "198.51.100.1")
        .await
        .expect("answers");
    assert!(token.is_none(), "no reset token for the system account");
    let tokens: i64 = superuser()
        .await
        .query_one(
            "SELECT count(*) FROM password_reset_tokens WHERE account_id = $1",
            &[&fathom_server::system_account::SYSTEM_ACCOUNT_ID],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(tokens, 0);
}

// ---------------------------------------------------------------------------
// Reset — decision 7
// ---------------------------------------------------------------------------

/// **A reset token is single use, and a wrong password on a live one still
/// spends it.**
#[tokio::test]
async fn a_reset_token_is_spent_by_the_first_attempt_whatever_the_outcome() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let person = an_account(&pool, "resetter").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;

    // Two tokens: one to spend properly, and one older that the new password retires.
    let older = a_reset_token(&pool, &ring, &creds, &person).await;
    let good = a_reset_token(&pool, &ring, &creds, &person).await;

    creds
        .redeem_reset(&good, ANOTHER_REAL_PASSWORD)
        .await
        .expect("a live token and a real password");
    let again = creds.redeem_reset(&good, ANOTHER_REAL_PASSWORD).await;
    assert!(
        matches!(again, Err(CredentialError::TokenRefused)),
        "a reset token is single use: {again:?}"
    );
    let retired = creds.redeem_reset(&older, A_REAL_PASSWORD).await;
    assert!(
        matches!(retired, Err(CredentialError::TokenRefused)),
        "a link issued before the password changed no longer works: {retired:?}"
    );

    // One more, to spend on a refused password.
    let wasted = a_reset_token(&pool, &ring, &creds, &person).await;

    // A password the policy refuses: the token is spent anyway, which the
    // contracts are explicit about — "a wrong password on a live token is a
    // typed refusal, not a second chance".
    let refused = creds.redeem_reset(&wasted, &a_long_common_password()).await;
    assert!(
        matches!(refused, Err(CredentialError::PasswordIsCommon)),
        "the policy refusal is told to the caller, who chose the password: {refused:?}"
    );
    let retry = creds.redeem_reset(&wasted, ANOTHER_REAL_PASSWORD).await;
    assert!(
        matches!(retry, Err(CredentialError::TokenRefused)),
        "and the token is gone: {retry:?}"
    );

    assert!(site_entries_of("reset_spent").await >= 2);
    assert!(site_entries_of("password_set").await >= 1);
}

/// **Asking for a new link ends the older one at once**, before any password changes: A, then
/// B, and A no longer works while B does.
#[tokio::test]
async fn a_new_reset_link_ends_the_older_unused_one() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let person = an_account(&pool, "twolinks").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;

    let a = a_reset_token(&pool, &ring, &creds, &person).await;
    let b = a_reset_token(&pool, &ring, &creds, &person).await;
    let old = creds.redeem_reset(&a, ANOTHER_REAL_PASSWORD).await;
    assert!(
        matches!(old, Err(CredentialError::TokenRefused)),
        "the older link stopped working when the newer one was issued: {old:?}"
    );
    creds
        .redeem_reset(&b, ANOTHER_REAL_PASSWORD)
        .await
        .expect("the newest link still works");
}

/// **No reset for an account without a password and a confirmed app code.** The mailed link
/// would be a way in by itself (ADR-0055 decision 7, ADR-0085 "Keeps"), so such an address
/// takes the same branch as one that belongs to nobody.
#[tokio::test]
async fn no_reset_token_for_an_account_without_an_app_code() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let password_only = an_account(&pool, "nocode").await;
    set_password_directly(&pool, &ring, &creds, &password_only, A_REAL_PASSWORD).await;
    let no_password = an_account(&pool, "keyonly").await;
    for person in [&password_only, &no_password] {
        let token = creds
            .issue_reset_token(&person.address, "198.51.100.1")
            .await
            .expect("answers");
        assert!(token.is_none(), "no token for {}", person.address);
    }
}

/// **A reset token stops working when its lifetime runs out, and that
/// lifetime is twenty-four hours.**
///
/// Decision 7: *"at least 128 bits, single use, 24 hours"*. **Two claims, and
/// they need two instruments.** The twenty-four hours is read off the constant
/// and off the row a real issue writes; the expiry REFUSAL is driven by a
/// store built with a one-second lifetime, because the row's own seal covers
/// `expires_at` and moving it in SQL would make the test prove the seal
/// instead. `SessionStore::with_lifetime` set this precedent for a session's
/// expiry and its doc comment carries the argument.
#[tokio::test]
async fn a_reset_token_stops_working_when_its_twenty_four_hours_run_out() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let person = an_account(&pool, "stale").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;

    // Claim one: a real issue writes a token that expires one lifetime out,
    // and the lifetime is decision 7's twenty-four hours.
    let lifetime = credentials::RESET_TOKEN_LIFETIME.as_secs() as i64;
    assert_eq!(lifetime, 24 * 60 * 60, "decision 7's 24 hours");
    let _ = a_reset_token(&pool, &ring, &creds, &person).await;
    let expires: i64 = superuser()
        .await
        .query_one(
            "SELECT EXTRACT(EPOCH FROM expires_at)::bigint FROM password_reset_tokens \
              WHERE account_id = $1",
            &[&person.account.to_string()],
        )
        .await
        .expect("the token row")
        .get(0);
    assert!(
        (expires - now_unix() - lifetime).abs() <= 5,
        "a fresh token expires one lifetime from now, not sooner or later"
    );

    // Claim two: once that moment passes, the token is refused — and the seal
    // is still the server's own, so what refuses it is the clock.
    let brief =
        short_lived_credential_store(&pool, Arc::clone(&ring), Duration::from_secs(1)).await;
    let person = an_account(&pool, "shortlived").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;
    support::give_password_and_app_code(&pool, &ring, &person.account.to_string(), None).await;
    let token = brief
        .issue_reset_token(&person.address, "198.51.100.1")
        .await
        .expect("issue")
        .expect("the address belongs to an account");
    tokio::time::sleep(Duration::from_secs(2)).await;

    let refused = creds.redeem_reset(&token, ANOTHER_REAL_PASSWORD).await;
    assert!(
        matches!(refused, Err(CredentialError::TokenRefused)),
        "an expired reset token is refused, and not as an integrity alarm: {refused:?}"
    );
}

/// **A reset of an account that holds the operator custody puts a
/// twenty-four-hour hold on the operator seat, and ends every other session.**
///
/// Decision 7: *"On an account that holds the operator custody it does not
/// restore that custody by itself: the seat waits for another operator's
/// confirmation or the 24-hour delay ... so a colleague who controls the mail
/// server cannot reset their way into a second seat."* `0021` is the column and
/// the lead's resolution 11 is the interval.
///
/// The binding row is written here as the superuser with a placeholder seal:
/// **stream (b) owns `operator_account_bindings`' seal**, and nothing this
/// stream reads verifies it — the read is a membership lookup whose only
/// consequence is a REFUSAL, so a forged binding locks its own holder out
/// rather than letting anybody in.
#[tokio::test]
async fn a_reset_holds_the_operator_seat_for_a_day_and_ends_every_other_session() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let person = an_account(&pool, "custodian").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;

    // A live session of this account, which the reset has to end.
    let (signed_in, _key) = sign_in_with(&sessions, &person, A_REAL_PASSWORD, "")
        .await
        .expect("sign in before the reset");

    bind_to_a_new_operator(&pool, &person).await;

    let token = a_reset_token(&pool, &ring, &creds, &person).await;
    creds
        .redeem_reset(&token, ANOTHER_REAL_PASSWORD)
        .await
        .expect("redeem");

    let hold: Option<i64> = superuser()
        .await
        .query_one(
            "SELECT EXTRACT(EPOCH FROM operator_key_hold_until)::bigint FROM accounts \
              WHERE id = $1",
            &[&person.account.to_string()],
        )
        .await
        .expect("the account row")
        .get(0);
    let hold = hold.expect("the hold is written for an account holding the operator custody");
    let expected = credentials::OPERATOR_KEY_HOLD.as_secs() as i64;
    assert_eq!(expected, 24 * 60 * 60, "resolution 11's 24 hours");
    assert!(
        (hold - now_unix() - expected).abs() <= 5,
        "the hold runs a day from the redemption, not from anywhere else"
    );

    // Every other session of the account is gone, AND recorded as gone —
    // `0014` §D's whole argument is that a delete is undone by a restore and a
    // revocation row is not.
    let left: i64 = superuser()
        .await
        .query_one(
            "SELECT count(*) FROM sessions WHERE id = $1",
            &[&signed_in.session_id],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(left, 0, "a reset ends the account's other sessions");
    let revoked: i64 = superuser()
        .await
        .query_one(
            "SELECT count(*) FROM session_revocations WHERE session_id = $1",
            &[&signed_in.session_id],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(revoked, 1, "and records that it did");

    // The new password works and the old one does not.
    assert!(
        sign_in_with(&sessions, &person, A_REAL_PASSWORD, "")
            .await
            .is_err(),
        "the old password must be gone"
    );
}

// ---------------------------------------------------------------------------
// The first operator's setup — decision 10's last bullet
// ---------------------------------------------------------------------------

/// **The setup token sets a password, once, and returns no session.**
///
/// The lead's resolution 4: `/enrolment/operator/setup` returns no session and
/// the client signs in with `POST /session` right afterwards.
#[tokio::test]
async fn a_setup_token_sets_a_password_once_and_hands_back_no_session() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let operators = operator_store(&pool, Arc::clone(&ring)).await;

    let person = an_account(&pool, "firstoperator").await;
    let operator = bind_to_a_new_operator(&pool, &person).await;
    let token = a_setup_token(&operators, &operator).await;

    creds
        .redeem_setup(&operators, None, &token, A_REAL_PASSWORD, "198.51.100.1")
        .await
        .expect("the setup token sets the first operator's password");

    let again = creds
        .redeem_setup(
            &operators,
            None,
            &token,
            ANOTHER_REAL_PASSWORD,
            "198.51.100.1",
        )
        .await;
    assert!(
        matches!(again, Err(CredentialError::TokenRefused)),
        "a setup token is single use: {again:?}"
    );

    // And the password it set is the one that works.
    let (signed_in, _key) = sign_in_with(&sessions, &person, A_REAL_PASSWORD, "")
        .await
        .expect("the password the setup token set opens a session");
    assert_eq!(
        assurance_of(&signed_in.session_id).await,
        "A0",
        "an account holding the operator custody with no app code gets an A0 setup session"
    );
}

/// **A setup session may finish its setup and do nothing else.**
///
/// ADR-0055 decision 10: an account holding the operator custody *"is taken to
/// the enrolment screen before anything else until it has"* an app code. The
/// lead's resolution 1 makes that a typed `TotpRequired` on every signed route
/// but `/credentials/*`, rather than a redirect a client could ignore.
///
/// **This replaces `tests/sessions.rs`'s deleted
/// `the_operator_sign_in_surface_accepts_no_password_shaped_input`**, which the
/// contracts name.
#[tokio::test]
async fn an_operator_session_requires_totp_before_it_is_usable() {
    // Its own deployment: `confirm_totp` fails whole on an unverifiable
    // operator lookup, so this needs a real, chain-verified operator.
    let ring = ring();
    let pool = support::isolated_deployment("cred_totp_gate").await;
    {
        let client = pool.get().await.expect("connection");
        chains::register_deployment(&**client)
            .await
            .expect("stamp the deployment id, exactly as main.rs does at startup");
    }
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let operators = operator_store(&pool, Arc::clone(&ring)).await;

    let address = unique("midsetup");
    let bootstrap = operators
        .bootstrap_first_operator(&address, &address)
        .await
        .expect("a first start with no operator mints one, sealed and chain-verified");
    let person = Person {
        account: bootstrap
            .account_id
            .parse()
            .expect("the bootstrap's own account id parses"),
        address,
    };
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;

    let (signed_in, session_key) = sign_in_with(&sessions, &person, A_REAL_PASSWORD, "")
        .await
        .expect("the setup session exists — it has to, or the setup screen is unreachable");
    // Not `assurance_of`: that reads the SHARED deployment, not this isolated one.
    let assurance: String = support::superuser_on_isolated("cred_totp_gate")
        .await
        .query_one(
            "SELECT assurance FROM sessions WHERE id = $1",
            &[&signed_in.session_id],
        )
        .await
        .expect("the session row")
        .get(0);
    assert_eq!(assurance, "A0");

    // Every route that is not the credentials surface refuses it.
    for path in [
        "/organisations/x/capability",
        "/admin/operators",
        "/session",
        "/designs",
    ] {
        let counter = next_counter_on("cred_totp_gate", &signed_in.session_id).await;
        let refused = try_verify_with_counter(
            &sessions,
            &signed_in,
            &session_key,
            "GET",
            path,
            b"",
            counter,
        )
        .await;
        assert!(
            matches!(refused, Err(SessionError::TotpRequired)),
            "{path} must refuse a setup session with a typed TotpRequired: {refused:?}"
        );
    }

    // The credentials surface accepts it, which is how the app code is
    // enrolled at all.
    let counter = next_counter_on("cred_totp_gate", &signed_in.session_id).await;
    let session = verify_with_counter(
        &sessions,
        &signed_in,
        &session_key,
        "POST",
        "/credentials/totp/enrol",
        b"",
        counter,
    )
    .await;
    assert_eq!(session.assurance(), Assurance::A0);
    creds.enrol_totp(&session, "", "").await.expect("enrol");

    // Registering a long-term key is refused WHILE the setup is unfinished —
    // the second factor has to exist before a key that outlives the session
    // does.
    let counter = next_counter_on("cred_totp_gate", &signed_in.session_id).await;
    let session = verify_with_counter(
        &sessions,
        &signed_in,
        &session_key,
        "POST",
        "/credentials/key",
        b"",
        counter,
    )
    .await;
    let browser = SoftwareKey::random().expect("a keypair");
    let refused = creds.register_key(&session, &browser.public_key()).await;
    assert!(
        matches!(refused, Err(CredentialError::TotpRequired)),
        "a key may not be registered while the seat is in setup: {refused:?}"
    );

    // Confirm the code, and the SAME session becomes ordinary — the gate is a
    // live re-read, not a flag baked into the session row.
    let secret = totp_secret_of(&pool, &ring, &person.account.to_string()).await;
    let counter = next_counter_on("cred_totp_gate", &signed_in.session_id).await;
    let session = verify_with_counter(
        &sessions,
        &signed_in,
        &session_key,
        "POST",
        "/credentials/totp/confirm",
        b"",
        counter,
    )
    .await;
    creds
        .confirm_totp(&session, &a_live_code(&secret))
        .await
        .expect("confirm");

    let counter = next_counter_on("cred_totp_gate", &signed_in.session_id).await;
    let now_usable = try_verify_with_counter(
        &sessions,
        &signed_in,
        &session_key,
        "GET",
        "/organisations/x/capability",
        b"",
        counter,
    )
    .await;
    assert!(
        now_usable.is_ok(),
        "once the app code is enrolled the same session is ordinary: {now_usable:?}"
    );

    // And the key it could not register a moment ago is registered now.
    let counter = next_counter_on("cred_totp_gate", &signed_in.session_id).await;
    let session = verify_with_counter(
        &sessions,
        &signed_in,
        &session_key,
        "POST",
        "/credentials/key",
        b"",
        counter,
    )
    .await;
    creds
        .register_key(&session, &browser.public_key())
        .await
        .expect("a finished setup may register the browser's key");
}

// ---------------------------------------------------------------------------
// The password policy — decision 10
// ---------------------------------------------------------------------------

/// **A password from the bundled common list is refused at the route, not only
/// in the unit test.**
///
/// The entry is taken from the vendored file itself rather than typed here, so
/// the test cannot drift from the list it is about;
/// `deps/decisions/common-passwords.md` records where the file came from, its
/// licence and its SHA-256.
#[tokio::test]
async fn a_password_from_the_bundled_list_is_refused_at_the_route() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let person = an_account(&pool, "commonpw").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;

    let (signed_in, session_key) = sign_in_with(&sessions, &person, A_REAL_PASSWORD, "")
        .await
        .expect("sign in");
    let session = verify(
        &sessions,
        &signed_in,
        &session_key,
        "POST",
        "/credentials/password",
        b"",
    )
    .await;

    // The longest entry on the bundled list that is also long enough to pass
    // the length rule — so the refusal under test is the LIST and not the
    // fifteen-character floor.
    let common = a_long_common_password();
    assert!(
        common.chars().count() >= credentials::PASSWORD_MIN,
        "the fixture must clear the length rule or it proves the wrong thing: {common:?}"
    );
    let refused = creds
        .set_password(&session, A_REAL_PASSWORD, &common, false)
        .await;
    assert!(
        matches!(refused, Err(CredentialError::PasswordIsCommon)),
        "a password on the bundled list is refused however long it is: {refused:?}"
    );

    // ...and a real one of the same length is accepted, so the refusal is the
    // list and not the length.
    let session = verify(
        &sessions,
        &signed_in,
        &session_key,
        "POST",
        "/credentials/password",
        b"",
    )
    .await;
    creds
        .set_password(&session, A_REAL_PASSWORD, ANOTHER_REAL_PASSWORD, false)
        .await
        .expect("a real passphrase of the same shape is accepted");
}

/// **A password that contains the address it opens is refused.**
#[tokio::test]
async fn a_password_containing_its_own_address_is_refused() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let person = an_account(&pool, "selfnamer").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;
    let (signed_in, session_key) = sign_in_with(&sessions, &person, A_REAL_PASSWORD, "")
        .await
        .expect("sign in");
    let session = verify(
        &sessions,
        &signed_in,
        &session_key,
        "POST",
        "/credentials/password",
        b"",
    )
    .await;

    let refused = creds
        .set_password(
            &session,
            A_REAL_PASSWORD,
            &format!("{}-and-then-some", person.address),
            false,
        )
        .await;
    assert!(
        matches!(refused, Err(CredentialError::PasswordContainsAddress)),
        "the address is the one thing an attacker already knows: {refused:?}"
    );
}

// ---------------------------------------------------------------------------
// Any live key — the lead's resolution 1
// ---------------------------------------------------------------------------

/// **Two browsers, two keys, and either one signs in.**
///
/// The lead's resolution 1: *"Any live key of the account must be accepted
/// wherever sign-in evidence or grant signatures are verified (no LIMIT 1 on
/// the newest)."* Before this, `grants::signing_key_of`'s
/// `ORDER BY enrolled_seq DESC LIMIT 1` meant the older browser was refused,
/// which reads as a stolen key rather than as a second machine.
#[tokio::test]
async fn a_second_browsers_key_signs_in_and_so_does_the_first() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "twobrowsers").await;

    // Two browsers register their own keys through the route resolution 1
    // creates.
    let mut keys = Vec::new();
    for _ in 0..2 {
        let code = wait_for_a_fresh_code(&enrolled.secret).await;
        let (signed_in, session_key) =
            sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, &code)
                .await
                .expect("sign in");
        let session = verify(
            &sessions,
            &signed_in,
            &session_key,
            "POST",
            "/credentials/key",
            b"",
        )
        .await;
        let browser = SoftwareKey::random().expect("a keypair");
        creds
            .register_key(&session, &browser.public_key())
            .await
            .expect("register this browser's key");
        keys.push(browser);
    }

    // The OLDER key — the one `LIMIT 1` would never resolve — signs in.
    let older = &keys[0];
    let session_key = SoftwareKey::random().expect("a session keypair");
    let pubkey = session_key.public_key();
    let source = a_source_of_its_own();
    let challenge = sessions
        .issue_challenge(
            PrincipalKind::Account,
            &enrolled.person.address,
            &pubkey,
            &source,
        )
        .await
        .expect("challenge");
    let digest = sessions::session_challenge(&pubkey, &challenge.nonce, &challenge.deployment_id);
    let code = wait_for_a_fresh_code(&enrolled.secret).await;
    let signed_in = sessions
        .sign_in_with_credentials(&SignInAttempt {
            kind: PrincipalKind::Account,
            session_pubkey: &pubkey,
            nonce: &challenge.nonce,
            evidence_sig: &older.sign(&digest),
            password: A_REAL_PASSWORD,
            totp_code: &code,
            source: &source,
            account_session_id: "",
            account_session_sig: b"",
            grace_token: b"",
            user_agent: "",
        })
        .await
        .expect("the FIRST browser's key must still sign in after the second registered one");
    assert_eq!(
        assurance_of(&signed_in.session_id).await,
        "A1",
        "a valid evidence signature outranks the app code (decision 6, resolution 1)"
    );
}

// ---------------------------------------------------------------------------
// The seal over the credential columns — `0025`, the ADR-0055 fix of
// 2026-09-21
// ---------------------------------------------------------------------------

/// **Switching the app code off with one `UPDATE` no longer produces a
/// password-only sign-in; it produces an integrity refusal.**
///
/// The reviewer's reproduction, run verbatim: on the account holding the
/// operator custody,
///
/// ```sql
/// UPDATE accounts SET totp_secret_ct = NULL, totp_secret_nonce = NULL,
///        totp_secret_key_epoch = NULL, totp_enrolled_at = NULL,
///        totp_last_step = NULL;
/// ```
///
/// answered the next password-only sign-in with a session and no alarm
/// anywhere. `accounts.totp_last_step` is what `totp_confirmed()` reads, it is
/// not in `0018`'s `accounts_totp_secret_is_whole` CHECK, and before `0025` no
/// seal covered any credential column — so the one fact this build decides a
/// second factor on had no integrity cover at all, while every table beside it
/// had one.
///
/// The superuser stands in for the tier-2 writer `0025`'s header describes.
/// What is asserted is the REFUSAL and its kind: `SessionError::Corrupt` is
/// the integrity alarm, which `sessions.rs` renders as a 500 and never as a
/// permission error — `CredentialError::Unverifiable`'s own doc says that
/// distinction must survive to the surface.
#[tokio::test]
async fn a_credential_column_changed_outside_this_server_is_unverifiable() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "sealed").await;
    let account = enrolled.person.account.to_string();

    // It is sealed at rest before anything is touched.
    let (seal, version): (Option<Vec<u8>>, i32) = {
        let row = superuser()
            .await
            .query_one(
                "SELECT credential_seal, credential_row_version FROM accounts WHERE id = $1",
                &[&account],
            )
            .await
            .expect("the account row");
        (row.get(0), row.get(1))
    };
    assert!(
        seal.is_some(),
        "an account with a password and an app code must carry a credential seal"
    );
    assert!(
        version >= 2,
        "the seal is rewritten at every credential act"
    );

    // The downgrade.
    superuser()
        .await
        .execute(
            "UPDATE accounts SET totp_secret_ct = NULL, totp_secret_nonce = NULL, \
                    totp_secret_key_epoch = NULL, totp_enrolled_at = NULL, \
                    totp_last_step = NULL \
              WHERE id = $1",
            &[&account],
        )
        .await
        .expect("a writer holding a database credential needs nothing else");

    let refused = sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, "").await;
    match refused {
        Err(SessionError::Corrupt(_)) => {}
        Ok(_) => panic!(
            "clearing the app-code columns must not hand back a password-only session: \
             that is the whole finding"
        ),
        Err(other) => panic!("the refusal must be the integrity alarm, not {other:?}"),
    }
}

/// **A credential copied onto another account's row does not open it.**
///
/// The second half of the same reproduction: `password_hash` plus the four
/// secret columns copied onto a freshly created account signed in with the
/// known password alone. Two things refuse it now — the seal is over the
/// account id it was written for (`0025` §A), and a row that carries a
/// credential with NO seal is refused outright (`0025` §B), which is what a
/// copy that leaves the seal behind produces.
#[tokio::test]
async fn a_credential_copied_onto_another_account_does_not_open_it() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "donor").await;
    let thief = an_account(&pool, "thief").await;
    let donor = enrolled.person.account.to_string();
    let thief_id = thief.account.to_string();

    // (a) the columns alone, seal left behind. **The database refuses the
    // write**: `0025` §B's constraint trigger asks at every row image whether
    // a credential is sitting there with no seal over it, and the writer is a
    // superuser — row-level security exempts them and a trigger does not.
    let refused = superuser()
        .await
        .execute(
            "UPDATE accounts \
                SET password_hash = (SELECT password_hash FROM accounts WHERE id = $2) \
              WHERE id = $1",
            &[&thief_id, &donor],
        )
        .await;
    let refused = refused.expect_err("an unsealed credential must not be writable at all");
    let said = refused
        .as_db_error()
        .map(|e| e.message().to_string())
        .unwrap_or_default();
    assert!(
        said.contains("no seal over it"),
        "the refusal must name the rule: {said:?}"
    );

    // (b) the columns AND the seal, which is the copy a thorough writer makes
    // once the refusal above has told them a seal exists. The write goes
    // through — the row now carries one — and the SEAL is what refuses,
    // because it names the account it was written for.
    superuser()
        .await
        .execute(
            "UPDATE accounts \
                SET password_hash = (SELECT password_hash FROM accounts WHERE id = $2), \
                    credential_seal = (SELECT credential_seal FROM accounts WHERE id = $2), \
                    credential_row_version = \
                        (SELECT credential_row_version FROM accounts WHERE id = $2), \
                    credential_seq = (SELECT credential_seq FROM accounts WHERE id = $2) \
              WHERE id = $1",
            &[&thief_id, &donor],
        )
        .await
        .expect("the whole credential, seal and all");
    match sign_in_with(&sessions, &thief, A_REAL_PASSWORD, "").await {
        Err(SessionError::Corrupt(_)) => {}
        Ok(_) => {
            panic!("the seal names the account it was written for, so a copied one must not verify")
        }
        Err(other) => panic!("the refusal must be the integrity alarm, not {other:?}"),
    }
}

/// **No seal and no credential is the pre-credential state, and it is legal.**
///
/// Every account created before `0018` is in it, and `0025` §B says so. The
/// same test watches the seal appear at the moment a password is set through
/// the route, naming the `password_set` entry that set it.
#[tokio::test]
async fn an_account_with_no_credential_carries_no_seal_until_it_has_one() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let person = an_account(&pool, "nocred").await;

    let seal: Option<Vec<u8>> = superuser()
        .await
        .query_one(
            "SELECT credential_seal FROM accounts WHERE id = $1",
            &[&person.account.to_string()],
        )
        .await
        .expect("the account row")
        .get(0);
    assert!(seal.is_none(), "a fresh account has no credential to seal");

    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;
    let (signed_in, session_key) = sign_in_with(&sessions, &person, A_REAL_PASSWORD, "")
        .await
        .expect("a sealed password opens a session");
    let session = verify(
        &sessions,
        &signed_in,
        &session_key,
        "POST",
        "/credentials/password",
        b"",
    )
    .await;
    creds
        .set_password(&session, A_REAL_PASSWORD, ANOTHER_REAL_PASSWORD, false)
        .await
        .expect("change the password through the route");

    let row = superuser()
        .await
        .query_one(
            "SELECT credential_seal, credential_seq FROM accounts WHERE id = $1",
            &[&person.account.to_string()],
        )
        .await
        .expect("the account row");
    let seal: Option<Vec<u8>> = row.get(0);
    let seq: Option<i64> = row.get(1);
    assert_eq!(
        seal.map(|s| s.len()),
        Some(32),
        "setting a password writes the seal in the same transaction"
    );
    let seq = seq.expect("and names the entry that changed it");
    let entry: String = superuser()
        .await
        .query_one(
            "SELECT entry_type FROM chain_entries WHERE chain_kind = 'site' AND seq = $1",
            &[&seq],
        )
        .await
        .expect("the entry the seal names")
        .get(0);
    assert_eq!(entry, "password_set", "the seq is the act's own entry");
}

// ---------------------------------------------------------------------------
// The common-password list — CLAUDE.md rule 2, and the fix of 2026-09-21
// ---------------------------------------------------------------------------

/// **A common password padded to the fifteen-character floor is refused.**
///
/// The bundled list was inert: 10,000 of its 10,001 lines are shorter than
/// [`credentials::PASSWORD_MIN`], so the length rule already refused them and
/// exactly one entry could ever fire the list rule. Driven over the wire on
/// 2026-09-21, every fixture below was ACCEPTED as the password of the account
/// holding the operator custody.
///
/// These are real inputs, not synthetic ones: each is what a person actually
/// types when a form asks for fifteen characters and they have `password` in
/// their head. `credentials::is_common_password` states the three rules.
#[tokio::test]
async fn a_common_password_padded_to_the_length_floor_is_refused() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let person = an_account(&pool, "padder").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;
    let (signed_in, session_key) = sign_in_with(&sessions, &person, A_REAL_PASSWORD, "")
        .await
        .expect("sign in");

    for candidate in [
        // The two the brief names.
        "password123456789",
        "qwertyuiop1234567",
        // And the rest of what the reviewer got accepted.
        "passwordpassword",
        "iloveyouiloveyou",
        "qwertyuiopasdfgh",
        "password12345678",
        "Password1234567!",
        "trustno1trustno1",
        "123456789012345",
    ] {
        assert!(
            candidate.chars().count() >= credentials::PASSWORD_MIN,
            "{candidate:?} must clear the length rule or it proves the wrong thing"
        );
        let session = verify(
            &sessions,
            &signed_in,
            &session_key,
            "POST",
            "/credentials/password",
            b"",
        )
        .await;
        let refused = creds
            .set_password(&session, A_REAL_PASSWORD, candidate, false)
            .await;
        assert!(
            matches!(refused, Err(CredentialError::PasswordIsCommon)),
            "{candidate:?} is a common password with padding on it: {refused:?}"
        );
    }

    // And a real passphrase of the same length is still accepted, so what
    // refuses the nine above is the list and not the rule's appetite.
    let session = verify(
        &sessions,
        &signed_in,
        &session_key,
        "POST",
        "/credentials/password",
        b"",
    )
    .await;
    creds
        .set_password(&session, A_REAL_PASSWORD, ANOTHER_REAL_PASSWORD, false)
        .await
        .expect("a four-word passphrase is not on any list");
}

// ---------------------------------------------------------------------------
// "Forgot my password" — decision 7's "the same answer AND TIMING"
// ---------------------------------------------------------------------------

/// **The forgot-password route takes as long for an address that has an account as
/// for one that has none** (ADR-0055 decision 7; OWASP ASVS 5.0.0 6.3.8, *"no
/// account enumeration through messages, codes or timing"*).
///
/// Measured over the route, which is what a caller can time. The work that
/// differs (the found branch appends a sealed entry and inserts a row, behind
/// the site chain's lock) is done after the answer has left, so neither probe
/// waits for it. Before that it was waited for, and the gap grew with load:
/// 1.7 ms at rest, 4.1 ms beside one other writer and 11.7 ms beside four
/// (2026-11-12, forty interleaved probes each).
#[tokio::test]
async fn forgot_my_password_takes_about_as_long_for_an_address_that_belongs_to_nobody() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    // Budgets wide enough that no probe is turned away: a probe over budget does
    // nothing, and this measures the ones that do something.
    let client = pool.get().await.expect("connection");
    let deployment_id = chains::deployment_id(&**client)
        .await
        .expect("this deployment is stamped at startup");
    drop(client);
    let sessions = Arc::new(SessionStore::new(
        pool.clone(),
        Arc::clone(&ring),
        deployment_id,
        SignInLimits {
            max_per_account: 100_000,
            max_per_source: 100_000,
            ..SignInLimits::defaults()
        },
    ));
    let person = an_account(&pool, "timed").await;
    support::give_password_and_app_code(
        &pool,
        &ring,
        &person.account.to_string(),
        Some(A_REAL_PASSWORD),
    )
    .await;
    let nobody = unique("nobody-at-all");
    // Counted under a source of its own, so these probes spend nobody else's budget.
    let addr = serve(api::credential_router(CredentialApiState {
        sessions,
        credentials: Arc::new(credential_store(&pool, Arc::clone(&ring)).await),
        operators: Arc::new(operator_store(&pool, Arc::clone(&ring)).await),
        setup_secret: None,
        client_address: ClientAddress::header("x-test-source"),
        watch: Arc::new(EpochWatch::new()),
        passkeys: None,
    }))
    .await;
    let source = a_source_of_its_own();

    let ask = |address: &str| {
        let mut body = Vec::new();
        lp(&mut body, address.as_bytes());
        let source = source.clone();
        async move {
            let at = std::time::Instant::now();
            let (status, _, _) = raw_post(
                addr,
                "/credentials/reset",
                &body,
                &[("x-test-source", &source)],
            )
            .await;
            assert_eq!(status, "200");
            at.elapsed().as_micros() as u64
        }
    };

    // Warm the pool and the plan cache, so the first call's connection setup
    // is not counted as a property of the branch it happened to be in.
    for _ in 0..3 {
        ask(&person.address).await;
        ask(&nobody).await;
    }

    const PROBES: usize = 20;
    let mut known = Vec::with_capacity(PROBES);
    let mut unknown = Vec::with_capacity(PROBES);
    for _ in 0..PROBES {
        // Interleaved, so a machine that gets busy halfway through spoils both
        // samples equally rather than one of them.
        known.push(ask(&person.address).await);
        unknown.push(ask(&nobody).await);
    }
    known.sort_unstable();
    unknown.sort_unstable();
    let known_median = known[PROBES / 2] as f64;
    let unknown_median = unknown[PROBES / 2] as f64;

    assert!(
        known_median <= unknown_median * TIMING_RATIO_MAX,
        "an address that exists must not be tellable from one that does not by the clock: \
         known median {known_median} µs, unknown median {unknown_median} µs"
    );
    // The answers did not skip the work: every request for the real address
    // left a token behind.
    let want = (PROBES + 3) as i64;
    assert_eq!(reset_tokens_of(&person, want).await, want);
}

/// How much longer the route may take for an address that has an account than
/// for one that has none, before this suite calls it an enumeration channel.
///
/// Both do the same work before the answer, so the ratio sits at 1; the room is
/// for a busy machine. Waiting for the token put it at 1.6 at rest and 4.0
/// under load, which this fails.
const TIMING_RATIO_MAX: f64 = 1.4;

// ---------------------------------------------------------------------------
// A reset ends the OPERATOR's sessions too — decision 7's "every other
// session of the account ends"
// ---------------------------------------------------------------------------

/// **A password reset ends the bound operator's sessions, not only the
/// account's.**
///
/// `end_every_session_of` selected `principal_kind = 'steward'` only, so an
/// operator-kind session of the operator bound to the account whose password
/// was just reset survived it — and the operator principal has an id of its
/// own, so no filter on `principal_id` would ever have caught it. Decision 7
/// says *"Every other session of the account ends"*, with no plane on it.
///
/// The operator session row is written as the superuser, for the reason
/// `bind_to_a_new_operator` gives about the binding: opening a real one needs
/// the operator plane's key enrolment, which is another stream's, and nothing
/// under test here reads the row's MAC — what is under test is which rows the
/// sweep selects.
#[tokio::test]
async fn a_reset_ends_the_bound_operators_sessions_too() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let person = an_account(&pool, "twoplanes").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;
    let operator = bind_to_a_new_operator(&pool, &person).await;

    let (signed_in, _key) = sign_in_with(&sessions, &person, A_REAL_PASSWORD, "")
        .await
        .expect("the account's own session");
    let operator_session = an_operator_session_row(&operator).await;

    let before = site_entries_of("operator_signed_out").await;
    let token = a_reset_token(&pool, &ring, &creds, &person).await;
    creds
        .redeem_reset(&token, ANOTHER_REAL_PASSWORD)
        .await
        .expect("redeem");

    for (session, whose) in [
        (signed_in.session_id.as_str(), "the account's"),
        (operator_session.as_str(), "the bound operator's"),
    ] {
        let left: i64 = superuser()
            .await
            .query_one("SELECT count(*) FROM sessions WHERE id = $1", &[&session])
            .await
            .expect("count")
            .get(0);
        assert_eq!(left, 0, "{whose} session must be gone after a reset");
        let revoked: i64 = superuser()
            .await
            .query_one(
                "SELECT count(*) FROM session_revocations WHERE session_id = $1",
                &[&session],
            )
            .await
            .expect("count")
            .get(0);
        assert_eq!(revoked, 1, "and {whose} ending must be recorded");
    }
    assert_eq!(
        site_entries_of("operator_signed_out").await,
        before + 1,
        "the operator plane's own entry type says which plane ended"
    );
}

// ---------------------------------------------------------------------------
// The keyring cap — `credentials::LIVE_ACCOUNT_KEYS_MAX`
// ---------------------------------------------------------------------------

/// **The eleventh browser retires the first one's key, sealed, and the ring
/// never grows past ten.**
///
/// `POST /credentials/key` had no cap and no rate limit of its own: every call
/// appended a sealed `authenticator_registered` entry and inserted a row, and
/// `grants::verify_by_any_live_key` walks the whole live ring at every signed
/// sign-in. This drives the real route's own function eleven times and reads
/// the ring off the database.
#[tokio::test]
async fn an_eleventh_browser_key_retires_the_oldest_one() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let person = an_account(&pool, "manybrowsers").await;
    set_password_directly(&pool, &ring, &creds, &person, A_REAL_PASSWORD).await;
    let (signed_in, session_key) = sign_in_with(&sessions, &person, A_REAL_PASSWORD, "")
        .await
        .expect("sign in");

    let cap = credentials::LIVE_ACCOUNT_KEYS_MAX;
    let mut registered = Vec::new();
    for i in 0..(cap + 1) {
        let session = verify(
            &sessions,
            &signed_in,
            &session_key,
            "POST",
            "/credentials/key",
            b"",
        )
        .await;
        let browser = SoftwareKey::random().expect("a keypair");
        let id = creds
            .register_key(&session, &browser.public_key())
            .await
            .expect("register this browser's key");
        registered.push(id);

        let live: i64 = superuser()
            .await
            .query_one(
                "SELECT count(*) FROM account_keys \
                  WHERE account_id = $1 AND retired_at IS NULL AND superseded_by IS NULL",
                &[&person.account.to_string()],
            )
            .await
            .expect("count")
            .get(0);
        assert!(
            live <= cap,
            "the live ring must never exceed {cap}: it held {live} after registration {}",
            i + 1
        );
    }

    // The one that went is the OLDEST, and it went by retirement rather than
    // by deletion — `0011`'s keyring rows are never deleted.
    let retired: Option<i64> = superuser()
        .await
        .query_one(
            "SELECT EXTRACT(EPOCH FROM retired_at)::bigint FROM account_keys WHERE id = $1",
            &[&registered[0]],
        )
        .await
        .expect("the first key's row is still there")
        .get(0);
    assert!(
        retired.is_some(),
        "the eleventh registration retires the first browser's key"
    );
    let version: i32 = superuser()
        .await
        .query_one(
            "SELECT row_version FROM account_keys WHERE id = $1",
            &[&registered[0]],
        )
        .await
        .expect("the row")
        .get(0);
    assert_eq!(version, 2, "and re-seals it at the next version");

    // Only as many as the cap requires go: the second-oldest is still live.
    let second_oldest: Option<i64> = superuser()
        .await
        .query_one(
            "SELECT EXTRACT(EPOCH FROM retired_at)::bigint FROM account_keys WHERE id = $1",
            &[&registered[1]],
        )
        .await
        .expect("the row")
        .get(0);
    assert!(
        second_oldest.is_none(),
        "only as many as the cap requires are retired"
    );
}

/// One operator-kind session row, written as the superuser. See
/// [`a_reset_ends_the_bound_operators_sessions_too`] for why.
async fn an_operator_session_row(operator: &str) -> String {
    let id = fathom_server::ids::new_ulid().to_string();
    let mut pubkey = vec![0u8; 65];
    pubkey[0] = 4;
    let mut token_hash = vec![0u8; 32];
    token_hash[0..16].copy_from_slice(&id.as_bytes()[0..16]);
    superuser()
        .await
        .execute(
            "INSERT INTO sessions (id, principal_id, principal_kind, token_hash, session_pubkey, \
                                   session_alg, bound_nonce, assurance, chain_seq, expires_at, \
                                   row_version, row_mac) \
             VALUES ($1, $2, 'operator', $3, $4, 1, $5, 'A0', 1, now() + interval '1 hour', \
                     1, $6)",
            &[
                &id,
                &operator,
                &token_hash,
                &pubkey,
                &vec![7u8; 32],
                &vec![0u8; 32],
            ],
        )
        .await
        .expect("an operator-kind session row");
    id
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// The longest entry on the bundled list that still clears the length rule.
fn a_long_common_password() -> String {
    let file = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/common-passwords.txt"),
    )
    .expect("the vendored common-password list must be on disk");
    file.lines()
        .filter(|l| l.chars().count() >= credentials::PASSWORD_MIN)
        .max_by_key(|l| l.chars().count())
        .expect("the list must hold at least one entry of policy length")
        .to_string()
}

/// A code that has not been used yet.
///
/// `totp_last_step` refuses a code at or below the last accepted step, so a
/// test that signs in twice inside one thirty-second window has to wait for
/// the step to turn over. That is the replay refusal doing its job, and the
/// wait is how a test that is not ABOUT the replay stays honest about it.
async fn wait_for_a_fresh_code(secret: &[u8]) -> String {
    let step = credentials::totp_step(now_unix());
    loop {
        let now = now_unix();
        if credentials::totp_step(now) > step {
            return credentials::totp_code(secret, credentials::totp_step(now));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Issue a reset token and hand back its bytes.
///
/// **The route deliberately does not return one** — decision 7 mails it, and
/// there is no mail path in this build, so a route that returned it would make
/// "forgot my password" a password reset for anybody who knows an address. The
/// token comes from `CredentialStore::issue_reset_token`, which is the whole
/// of what the route does and is what stream 5's mail path will call. It is
/// deliberately not `#[cfg(test)]`: a function that exists only for tests is a
/// second code path, and the point is that this drives the same one.
async fn a_reset_token(
    pool: &Pool,
    ring: &Arc<KeyRing>,
    store: &CredentialStore,
    person: &Person,
) -> Vec<u8> {
    // A reset is only for an account with a password and a confirmed app code.
    support::give_password_and_app_code(pool, ring, &person.account.to_string(), None).await;
    store
        .issue_reset_token(&person.address, "198.51.100.1")
        .await
        .expect("issue a reset token")
        .expect("the address belongs to an account")
}

/// Issue a `purpose = 'setup'` enrolment token for one operator, in the shape
/// a real client sends: `support::recovery_code_text`'s `op_` plus hex.
async fn a_setup_token(operators: &OperatorStore, operator: &str) -> Vec<u8> {
    let token = operators
        .issue_setup_token(operator)
        .await
        .expect("issue a setup token")
        .token;
    support::recovery_code_text(&token)
}

/// Create an operator row and bind it to this account.
///
/// **Written as the superuser with a placeholder seal**, because
/// `operator_account_bindings`' seal is stream (b)'s and does not exist in
/// this worktree. Nothing this stream reads verifies it — see the test above
/// that says so, and `credentials::holds_operator_custody`'s own doc.
async fn bind_to_a_new_operator(pool: &Pool, person: &Person) -> String {
    let _ = pool;
    let su = superuser().await;
    let operator = fathom_server::ids::new_ulid().to_string();
    su.execute(
        "INSERT INTO principals (id, kind) VALUES ($1, 'operator')",
        &[&operator],
    )
    .await
    .expect("principal");
    su.execute(
        "INSERT INTO operators (id, display_name, created_seq, row_version, row_seal) \
         VALUES ($1, $2, 1, 1, $3)",
        &[&operator, &unique("Colleague"), &vec![0u8; 32]],
    )
    .await
    .expect("operator row");
    su.execute(
        "INSERT INTO operator_account_bindings (operator_id, account_id, bound_seq, \
                                                row_version, row_seal) \
         VALUES ($1, $2, 1, 1, $3)",
        &[&operator, &person.account.to_string(), &vec![0u8; 32]],
    )
    .await
    .expect("binding row");
    operator
}

/// A credential store whose reset tokens live for `lifetime` rather than
/// [`credentials::RESET_TOKEN_LIFETIME`] — the one honest way to watch an
/// expiry without breaking the seal that covers it.
async fn short_lived_credential_store(
    pool: &Pool,
    ring: Arc<KeyRing>,
    lifetime: Duration,
) -> CredentialStore {
    let client = pool.get().await.expect("connection");
    let deployment = chains::deployment_id(&**client)
        .await
        .expect("this deployment is stamped at startup");
    CredentialStore::with_reset_lifetime(pool.clone(), ring, deployment, lifetime)
}

/// One complete failed sign-in over HTTP, and the whole of what came back.
async fn one_failed_sign_in(
    addr: std::net::SocketAddr,
    address: &str,
) -> (String, Vec<String>, String) {
    let session_key = SoftwareKey::random().unwrap();
    let pubkey = session_key.public_key();
    let source = a_source_of_its_own();

    let mut body = Vec::new();
    lp(&mut body, b"steward");
    lp(&mut body, address.as_bytes());
    lp(&mut body, &pubkey);
    let (status, _, answer) = raw_post(
        addr,
        "/session/challenge",
        &body,
        &[("x-forwarded-for", &source)],
    )
    .await;
    assert_eq!(
        status, "200",
        "the challenge route answers alike either way"
    );
    let (nonce, rest) = read_lp(&answer);
    let (deployment, _) = read_lp(rest);
    let _ = deployment;
    let nonce: Vec<u8> = nonce.to_vec();

    let mut body = Vec::new();
    lp(&mut body, b"steward");
    lp(&mut body, &pubkey);
    lp(&mut body, &nonce);
    lp(&mut body, b"");
    // A password that is wrong for the known address and means nothing for the
    // unknown one — a real one, of the length a person types.
    lp(&mut body, b"orchard-thimble-marble-four");
    lp(&mut body, b"");
    lp(&mut body, b"");
    lp(&mut body, b"");
    lp(&mut body, b""); // grace_token (ADR-0057 decision 6)
    let (status, headers, answer) =
        raw_post(addr, "/session", &body, &[("x-forwarded-for", &source)]).await;
    (
        status,
        headers,
        String::from_utf8_lossy(&answer).into_owned(),
    )
}

async fn credential_surface(
    pool: &Pool,
    ring: &Arc<KeyRing>,
    sessions: Arc<SessionStore>,
) -> std::net::SocketAddr {
    let creds = Arc::new(credential_store(pool, Arc::clone(ring)).await);
    let operators = Arc::new(operator_store(pool, Arc::clone(ring)).await);
    serve(api::credential_router(CredentialApiState {
        sessions,
        credentials: creds,
        operators,
        setup_secret: None,
        client_address: ClientAddress::peer(),
        watch: Arc::new(EpochWatch::new()),
        passkeys: None,
    }))
    .await
}

async fn post_full(
    addr: std::net::SocketAddr,
    path: &str,
    body: &[u8],
) -> (String, Vec<String>, String) {
    let (status, headers, answer) = raw_post(addr, path, body, &[]).await;
    (
        status,
        headers,
        String::from_utf8_lossy(&answer).into_owned(),
    )
}

async fn serve(router: axum::Router) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral loopback port");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    addr
}

/// Every response header, lower-cased and sorted, with `Date` dropped because
/// it moves on its own and would make every comparison a clock comparison.
async fn raw_post(
    addr: std::net::SocketAddr,
    path: &str,
    body: &[u8],
    headers: &[(&str, &str)],
) -> (String, Vec<String>, Vec<u8>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect to the test router");
    let mut head = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await.expect("write head");
    stream.write_all(body).await.expect("write body");

    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.expect("read response");
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a response has a blank line");
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let answer = buf[split + 4..].to_vec();
    let status = head
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    let mut lines: Vec<String> = head
        .lines()
        .skip(1)
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty() && !l.starts_with("date:"))
        .collect();
    lines.sort();
    (status, lines, answer)
}

fn lp(out: &mut Vec<u8>, field: &[u8]) {
    out.extend_from_slice(&(field.len() as u32).to_le_bytes());
    out.extend_from_slice(field);
}

fn read_lp(bytes: &[u8]) -> (&[u8], &[u8]) {
    let len = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    (&bytes[4..4 + len], &bytes[4 + len..])
}

/// `Purpose::Setup` is named here so that a rename on the operator plane fails
/// this suite rather than leaving it quietly testing nothing.
const _: Purpose = Purpose::Setup;

// ---------------------------------------------------------------------------
// A person's own name (`0049`)
// ---------------------------------------------------------------------------

/// **A person changes their own name, it is stored trimmed, the act is on the
/// site chain, and a name that is empty, too long or on two lines is refused.**
/// Through the runtime role, so `0049`'s column grant is what is tested.
#[tokio::test]
async fn a_person_changes_their_own_name_and_only_their_own() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = sessions_store(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "renamer").await;
    let bystander = an_account(&pool, "bystander").await;

    let code = wait_for_a_fresh_code(&enrolled.secret).await;
    let (signed_in, key) = sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, &code)
        .await
        .expect("a password and a live app code sign in");
    let before = site_entries_of("account_renamed").await;

    let session = verify(&sessions, &signed_in, &key, "GET", "/credentials/name", b"").await;
    assert_eq!(
        creds.display_name(&session).await.expect("read own name"),
        "renamer"
    );

    let session = verify(
        &sessions,
        &signed_in,
        &key,
        "POST",
        "/credentials/name",
        b"",
    )
    .await;
    let stored = creds
        .set_display_name(&session, "  Kim Marsh  ")
        .await
        .expect("a one-line name is accepted");
    assert_eq!(stored, "Kim Marsh", "stored trimmed");
    let session = verify(&sessions, &signed_in, &key, "GET", "/credentials/name", b"").await;
    assert_eq!(
        creds.display_name(&session).await.expect("read own name"),
        "Kim Marsh"
    );
    assert_eq!(site_entries_of("account_renamed").await, before + 1);

    for refused in [
        "",
        "   ",
        "Kim\nMarsh",
        &"x".repeat(credentials::NAME_MAX + 1),
    ] {
        let session = verify(
            &sessions,
            &signed_in,
            &key,
            "POST",
            "/credentials/name",
            b"",
        )
        .await;
        assert!(
            matches!(
                creds.set_display_name(&session, refused).await,
                Err(CredentialError::NameRefused)
            ),
            "refused: {refused:?}"
        );
    }
    assert_eq!(
        site_entries_of("account_renamed").await,
        before + 1,
        "a refused name files nothing"
    );

    let other: String = superuser()
        .await
        .query_one(
            "SELECT display_name FROM accounts WHERE id = $1",
            &[&bystander.account.to_string()],
        )
        .await
        .expect("read the bystander")
        .get(0);
    assert_eq!(other, "bystander", "nobody else's name moved");
}

// ---------------------------------------------------------------------------
// Passkeys beside the app code (ADR-0100)
// ---------------------------------------------------------------------------

use authenticator::SoftAuthenticator;
use fathom_server::oauth::b64url;
use fathom_server::passkeys::{PasskeyError, PasskeyStore};
use fathom_server::webauthn::{self, RelyingParty};

const PASSKEY_ORIGIN: &str = "https://fathom.example";

fn passkey_rp() -> RelyingParty {
    RelyingParty::from_public_url(PASSKEY_ORIGIN).expect("a valid origin")
}

async fn passkey_store(pool: &Pool, ring: Arc<KeyRing>) -> PasskeyStore {
    let client = pool.get().await.expect("connection");
    let deployment = chains::deployment_id(&**client)
        .await
        .expect("this deployment is stamped at startup");
    PasskeyStore::new(pool.clone(), ring, deployment, Some(passkey_rp()))
}

async fn passkey_sessions(pool: &Pool, ring: Arc<KeyRing>) -> SessionStore {
    sessions_store(pool, ring)
        .await
        .with_passkeys(Some(passkey_rp()))
}

/// A live account session to add passkeys from: password and a real code.
async fn signed_in_with_code(
    sessions: &SessionStore,
    enrolled: &Enrolled,
) -> (SignedIn, SoftwareKey) {
    sign_in_with(
        sessions,
        &enrolled.person,
        A_REAL_PASSWORD,
        &wait_for_a_fresh_code(&enrolled.secret).await,
    )
    .await
    .expect("password and a live code sign in")
}

/// Add one passkey on `authenticator` through the store, as the two routes do.
async fn add_passkey(
    sessions: &SessionStore,
    store: &PasskeyStore,
    session: &(SignedIn, SoftwareKey),
    authenticator: &SoftAuthenticator,
) -> Result<fathom_server::passkeys::PasskeySummary, PasskeyError> {
    let verified = verify(
        sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/passkeys/begin",
        b"",
    )
    .await;
    let begun = store.begin(&verified, A_REAL_PASSWORD).await?;
    assert_eq!(begun.rp_id, "fathom.example");
    let (cdj, att) =
        authenticator.register(&begun.rp_id, PASSKEY_ORIGIN, &b64url(&begun.challenge));
    let verified = verify(
        sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/passkeys/finish",
        b"",
    )
    .await;
    store
        .finish(&verified, &begun.challenge, &cdj, &att, "Laptop")
        .await
}

fn assertion_blob(cdj: &[u8], auth: &[u8], sig: &[u8], id: &[u8]) -> Vec<u8> {
    let mut blob = Vec::new();
    lp(&mut blob, id);
    lp(&mut blob, cdj);
    lp(&mut blob, auth);
    lp(&mut blob, sig);
    blob
}

/// Step one and two of a passkey sign-in: the probe, then the assertion over the challenge
/// derived from this attempt's own session challenge.
async fn passkey_sign_in(
    store: &SessionStore,
    person: &Person,
    authenticator: &mut SoftAuthenticator,
    counting: bool,
) -> (Result<SignedIn, SessionError>, Vec<Vec<u8>>) {
    let session_key = SoftwareKey::random().expect("a session keypair");
    let pubkey = session_key.public_key();
    let source = a_source_of_its_own();
    let challenge = store
        .issue_challenge(PrincipalKind::Account, &person.address, &pubkey, &source)
        .await
        .expect("a challenge");
    let attempt = SignInAttempt {
        kind: PrincipalKind::Account,
        session_pubkey: &pubkey,
        nonce: &challenge.nonce,
        evidence_sig: b"",
        password: A_REAL_PASSWORD,
        totp_code: "",
        source: &source,
        account_session_id: "",
        account_session_sig: b"",
        grace_token: b"",
        user_agent: "",
    };
    let listed = match store.sign_in_with_credentials(&attempt).await {
        Err(SessionError::SecondFactorNeededWithPasskeys(ids)) => ids,
        other => panic!("the probe should list the passkeys, got {other:?}"),
    };
    let session_challenge =
        sessions::session_challenge(&pubkey, &challenge.nonce, &challenge.deployment_id);
    let webauthn_challenge = webauthn::signin_challenge(&session_challenge);
    let (cdj, auth, sig) = authenticator.assert(
        "fathom.example",
        PASSKEY_ORIGIN,
        &b64url(&webauthn_challenge),
        counting,
    );
    let blob = assertion_blob(&cdj, &auth, &sig, &authenticator.credential_id);
    (
        store.sign_in_with_second_factor(&attempt, &blob).await,
        listed,
    )
}

/// **A passkey is added beside the app code, the second step offers it after the password,
/// and it signs in as the second factor: `A0T`, with the grace token a code would mint.**
#[tokio::test]
async fn a_passkey_beside_the_app_code_signs_in_as_the_second_factor() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = passkey_sessions(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let store = passkey_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "passkey").await;
    let session = signed_in_with_code(&sessions, &enrolled).await;

    let added_before = site_entries_of("passkey_added").await;
    let mut device = SoftAuthenticator::new(31, b"credential-one", authenticator::UV);
    let added = add_passkey(&sessions, &store, &session, &device)
        .await
        .expect("a passkey is added");
    assert_eq!(added.name, "Laptop");
    assert!(added.user_verified && !added.backup_eligible);
    assert_eq!(site_entries_of("passkey_added").await, added_before + 1);

    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "GET",
        "/credentials/passkeys",
        b"",
    )
    .await;
    let listed = store.list(&verified).await.expect("list");
    assert_eq!(listed.len(), 1);

    let (signed, offered) = passkey_sign_in(&sessions, &enrolled.person, &mut device, false).await;
    assert_eq!(offered, vec![b"credential-one".to_vec()]);
    let signed = signed.expect("password and passkey sign in");
    assert_eq!(assurance_of(&signed.session_id).await, "A0T");
    assert!(
        signed.grace_token.is_none(),
        "ADR-0100 decision 11: a passkey answers the sign-in only; the console's Site step and \
         re-authentication still take the app code"
    );

    // A security key that counts: the counter moves on, and a repeat of the same count is
    // refused as a clone signal.
    let mut counting = SoftAuthenticator::new(32, b"credential-two", 0);
    add_passkey(&sessions, &store, &session, &counting)
        .await
        .expect("a second passkey");
    let (first, _) = passkey_sign_in(&sessions, &enrolled.person, &mut counting, true).await;
    first.expect("a counting key signs in");
    let (repeat, _) = passkey_sign_in(&sessions, &enrolled.person, &mut counting, false).await;
    assert!(
        matches!(
            repeat,
            Err(SessionError::SignInRefused) | Err(SessionError::PasswordRefused)
        ),
        "a counter that did not move is refused, got {repeat:?}"
    );
}

/// **An assertion is worth one sign-in with one session key.** The same bytes on a new
/// challenge are refused, and a passkey from another account opens nothing.
#[tokio::test]
async fn a_passkey_assertion_is_bound_to_its_own_sign_in_and_account() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = passkey_sessions(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let store = passkey_store(&pool, Arc::clone(&ring)).await;
    let alice = an_enrolled_account(&pool, &ring, &sessions, &creds, "pk-alice").await;
    let bob = an_enrolled_account(&pool, &ring, &sessions, &creds, "pk-bob").await;
    let alice_session = signed_in_with_code(&sessions, &alice).await;
    let bob_session = signed_in_with_code(&sessions, &bob).await;
    let alice_key = SoftAuthenticator::new(41, b"alice-key", 0);
    let mut bob_key = SoftAuthenticator::new(42, b"bob-key", 0);
    add_passkey(&sessions, &store, &alice_session, &alice_key)
        .await
        .expect("alice's");
    add_passkey(&sessions, &store, &bob_session, &bob_key)
        .await
        .expect("bob's");

    // An assertion made for one challenge, replayed on the next attempt.
    let session_key = SoftwareKey::random().unwrap();
    let pubkey = session_key.public_key();
    let source = a_source_of_its_own();
    let stale = webauthn::signin_challenge(&[0u8; 32]);
    let (cdj, auth, sig) = bob_key.assert("fathom.example", PASSKEY_ORIGIN, &b64url(&stale), false);
    let blob = assertion_blob(&cdj, &auth, &sig, b"bob-key");
    let challenge = sessions
        .issue_challenge(
            PrincipalKind::Account,
            &bob.person.address,
            &pubkey,
            &source,
        )
        .await
        .unwrap();
    let attempt = SignInAttempt {
        kind: PrincipalKind::Account,
        session_pubkey: &pubkey,
        nonce: &challenge.nonce,
        evidence_sig: b"",
        password: A_REAL_PASSWORD,
        totp_code: "",
        source: &source,
        account_session_id: "",
        account_session_sig: b"",
        grace_token: b"",
        user_agent: "",
    };
    assert!(matches!(
        sessions.sign_in_with_second_factor(&attempt, &blob).await,
        Err(SessionError::PasswordRefused) | Err(SessionError::SignInRefused)
    ));

    // Bob's passkey, correctly made for Alice's sign-in, is not Alice's.
    let mut borrowed = SoftAuthenticator::new(42, b"bob-key", 0);
    let session_key = SoftwareKey::random().unwrap();
    let pubkey = session_key.public_key();
    let challenge = sessions
        .issue_challenge(
            PrincipalKind::Account,
            &alice.person.address,
            &pubkey,
            &source,
        )
        .await
        .unwrap();
    let derived = webauthn::signin_challenge(&sessions::session_challenge(
        &pubkey,
        &challenge.nonce,
        &challenge.deployment_id,
    ));
    let (cdj, auth, sig) =
        borrowed.assert("fathom.example", PASSKEY_ORIGIN, &b64url(&derived), false);
    let attempt = SignInAttempt {
        session_pubkey: &pubkey,
        nonce: &challenge.nonce,
        ..attempt
    };
    assert!(matches!(
        sessions
            .sign_in_with_second_factor(&attempt, &assertion_blob(&cdj, &auth, &sig, b"bob-key"))
            .await,
        Err(SessionError::PasswordRefused) | Err(SessionError::SignInRefused)
    ));

    // A passkey and a code together is malformed: one second factor per attempt.
    let both = SignInAttempt {
        totp_code: "123456",
        ..attempt
    };
    assert!(matches!(
        sessions.sign_in_with_second_factor(&both, b"x").await,
        Err(SessionError::Malformed(_))
    ));
}

/// **The rules around adding one**: the app code comes first, a challenge is single use and
/// this session's, the same credential cannot be added twice, and a removed passkey stops
/// signing in.
#[tokio::test]
async fn adding_and_removing_a_passkey_follow_their_rules() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = passkey_sessions(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let store = passkey_store(&pool, Arc::clone(&ring)).await;

    // No app code yet: refused.
    let bare = an_account(&pool, "pk-bare").await;
    set_password_directly(&pool, &ring, &creds, &bare, A_REAL_PASSWORD).await;
    let bare_session = sign_in_with(&sessions, &bare, A_REAL_PASSWORD, "")
        .await
        .unwrap();
    let verified = verify(
        &sessions,
        &bare_session.0,
        &bare_session.1,
        "POST",
        "/credentials/passkeys/begin",
        b"",
    )
    .await;
    assert!(matches!(
        store.begin(&verified, A_REAL_PASSWORD).await,
        Err(PasskeyError::AppCodeFirst)
    ));

    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "pk-rules").await;
    let session = signed_in_with_code(&sessions, &enrolled).await;
    let other = signed_in_with_code(&sessions, &enrolled).await;
    let device = SoftAuthenticator::new(51, b"rules-key", 0);

    // A challenge is this session's, and single use.
    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/passkeys/begin",
        b"",
    )
    .await;
    // Adding a factor asks for the current password, as replacing the app does.
    assert!(matches!(
        store.begin(&verified, ANOTHER_REAL_PASSWORD).await,
        Err(PasskeyError::CurrentPasswordRefused)
    ));
    let begun = store.begin(&verified, A_REAL_PASSWORD).await.unwrap();
    let (cdj, att) = device.register("fathom.example", PASSKEY_ORIGIN, &b64url(&begun.challenge));
    let elsewhere = verify(
        &sessions,
        &other.0,
        &other.1,
        "POST",
        "/credentials/passkeys/finish",
        b"",
    )
    .await;
    assert!(matches!(
        store
            .finish(&elsewhere, &begun.challenge, &cdj, &att, "Phone")
            .await,
        Err(PasskeyError::ChallengeRefused)
    ));
    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/passkeys/finish",
        b"",
    )
    .await;
    store
        .finish(&verified, &begun.challenge, &cdj, &att, "Phone")
        .await
        .expect("added once");
    // A new factor signs out the account's other browsers, as a new authenticator app does: the
    // other session's row is gone.
    let left: i64 = support::superuser_on_isolated("cred")
        .await
        .query_one(
            "SELECT count(*) FROM sessions WHERE id = $1",
            &[&other.0.session_id],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(
        left, 0,
        "adding a passkey ends the account's other sessions"
    );
    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/passkeys/finish",
        b"",
    )
    .await;
    assert!(matches!(
        store
            .finish(&verified, &begun.challenge, &cdj, &att, "Phone")
            .await,
        Err(PasskeyError::ChallengeRefused)
    ));

    // The same credential again, through a fresh challenge.
    assert!(matches!(
        add_passkey(&sessions, &store, &session, &device).await,
        Err(PasskeyError::AlreadyRegistered)
    ));

    // A registration for another origin, and a bad name.
    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/passkeys/begin",
        b"",
    )
    .await;
    let begun = store.begin(&verified, A_REAL_PASSWORD).await.unwrap();
    let fresh = SoftAuthenticator::new(52, b"rules-key-2", 0);
    let (cdj, att) = fresh.register(
        "fathom.example",
        "https://evil.example",
        &b64url(&begun.challenge),
    );
    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/passkeys/finish",
        b"",
    )
    .await;
    assert!(matches!(
        store
            .finish(&verified, &begun.challenge, &cdj, &att, "Phone")
            .await,
        Err(PasskeyError::Refused(webauthn::Refused::ClientData))
    ));
    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/passkeys/begin",
        b"",
    )
    .await;
    let begun = store.begin(&verified, A_REAL_PASSWORD).await.unwrap();
    let (cdj, att) = fresh.register("fathom.example", PASSKEY_ORIGIN, &b64url(&begun.challenge));
    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/passkeys/finish",
        b"",
    )
    .await;
    assert!(matches!(
        store
            .finish(&verified, &begun.challenge, &cdj, &att, "two\nlines")
            .await,
        Err(PasskeyError::Name)
    ));

    // Removed: the second step no longer lists it and it no longer signs in.
    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "GET",
        "/credentials/passkeys",
        b"",
    )
    .await;
    let id = store.list(&verified).await.unwrap()[0].id.clone();
    let removed_before = site_entries_of("passkey_removed").await;
    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/passkeys/remove",
        b"",
    )
    .await;
    store.remove(&verified, &id).await.expect("removed");
    assert_eq!(site_entries_of("passkey_removed").await, removed_before + 1);
    let probe = sign_in_with(&sessions, &enrolled.person, A_REAL_PASSWORD, "").await;
    assert!(
        matches!(probe, Err(SessionError::SecondFactorNeeded)),
        "no live passkey, so the plain probe: {probe:?}"
    );
}

/// **A public key put on an account by whoever holds the database does not verify.** The row
/// seal covers it, so sign-in raises an integrity alarm rather than trusting the new key.
#[tokio::test]
async fn a_passkey_key_changed_outside_this_server_is_unverifiable() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = passkey_sessions(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let store = passkey_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "pk-swap").await;
    let session = signed_in_with_code(&sessions, &enrolled).await;
    add_passkey(
        &sessions,
        &store,
        &session,
        &SoftAuthenticator::new(61, b"swap-key", 0),
    )
    .await
    .expect("added");

    let mut attacker = SoftAuthenticator::new(62, b"swap-key", 0);
    superuser()
        .await
        .execute(
            "UPDATE account_passkeys SET public_key = $1 WHERE credential_id = $2",
            &[
                &authenticator::point(&attacker.key).to_vec(),
                &b"swap-key".to_vec(),
            ],
        )
        .await
        .expect("a tier-2 write");
    let (signed, _) = passkey_sign_in(&sessions, &enrolled.person, &mut attacker, false).await;
    assert!(
        matches!(signed, Err(SessionError::Unverifiable(_))),
        "a substituted key is an alarm, got {signed:?}"
    );
}

/// **Over the wire**: the probe's 401 keeps its first line for older clients and adds the
/// passkey ids, and a ten-field sign-in body is read.
#[tokio::test]
async fn the_sign_in_route_offers_passkeys_and_takes_an_assertion() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = Arc::new(passkey_sessions(&pool, Arc::clone(&ring)).await);
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let store = passkey_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "pk-wire").await;
    let session = signed_in_with_code(&sessions, &enrolled).await;
    let mut device = SoftAuthenticator::new(71, b"wire-key", 0);
    add_passkey(&sessions, &store, &session, &device)
        .await
        .expect("added");

    let addr = serve(api::router(ApiState {
        sessions: Arc::clone(&sessions),
        watch: Arc::new(EpochWatch::new()),
        ring: Arc::clone(&ring),
        client_address: ClientAddress::peer(),
    }))
    .await;
    let session_key = SoftwareKey::random().unwrap();
    let pubkey = session_key.public_key();
    let challenge = sessions
        .issue_challenge(
            PrincipalKind::Account,
            &enrolled.person.address,
            &pubkey,
            "127.0.0.1",
        )
        .await
        .unwrap();
    let body = |code: &str, passkey: Option<&[u8]>| {
        let mut b = Vec::new();
        lp(&mut b, b"steward");
        lp(&mut b, &pubkey);
        lp(&mut b, &challenge.nonce);
        lp(&mut b, b"");
        lp(&mut b, A_REAL_PASSWORD.as_bytes());
        lp(&mut b, code.as_bytes());
        lp(&mut b, b"");
        lp(&mut b, b"");
        lp(&mut b, b"");
        if let Some(p) = passkey {
            lp(&mut b, p);
        }
        b
    };
    let (status, _, answer) = post_full(addr, "/session", &body("", None)).await;
    assert_eq!(status, "401");
    assert_eq!(
        answer,
        format!("second factor needed\npasskeys {}\n", b64url(b"wire-key"))
    );
    let derived = webauthn::signin_challenge(&sessions::session_challenge(
        &pubkey,
        &challenge.nonce,
        &challenge.deployment_id,
    ));
    let (cdj, auth, sig) =
        device.assert("fathom.example", PASSKEY_ORIGIN, &b64url(&derived), false);
    let blob = assertion_blob(&cdj, &auth, &sig, b"wire-key");
    let (status, _, _) = post_full(addr, "/session", &body("", Some(&blob))).await;
    assert_eq!(status, "200", "a ten-field body with a passkey signs in");
}

/// **A disable that commits while a sign-in is in flight refuses that sign-in** (People's attack
/// round, 2026-12-11). The sign-in reads `disabled_at` early; the disable here lands after that
/// read and before the session row is written. The site chain's lock is held from outside so the
/// sign-in stops at its own chain entry, between the two, and the disable is written then.
#[tokio::test]
async fn a_disable_landing_during_a_sign_in_refuses_it() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = Arc::new(sessions_store(&pool, Arc::clone(&ring)).await);
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "disable-race").await;
    let code = wait_for_a_fresh_code(&enrolled.secret).await;

    let holder = superuser().await;
    let deployment_id = chains::deployment_id(&holder).await.expect("deployment");
    holder
        .execute(
            "SELECT pg_advisory_lock(hashtextextended($1, 0))",
            &[&format!("site:{deployment_id}")],
        )
        .await
        .expect("hold the site chain's lock");

    let account_id = enrolled.person.account.to_string();
    let before = sessions_of(&holder, &account_id).await;

    let racing = {
        let sessions = Arc::clone(&sessions);
        let person = enrolled.person.clone();
        let code = code.clone();
        tokio::spawn(async move { sign_in_with(&sessions, &person, A_REAL_PASSWORD, &code).await })
    };
    // Let the sign-in pass its first `disabled_at` read and block on the chain lock.
    let mut waiting = false;
    for _ in 0..100 {
        let n: i64 = holder
            .query_one(
                "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        if n > 0 {
            waiting = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        waiting,
        "the sign-in must reach the chain lock for this test to mean anything"
    );

    holder
        .execute(
            "UPDATE accounts SET disabled_at = now() WHERE id = $1",
            &[&enrolled.person.account.to_string()],
        )
        .await
        .expect("disable the account while the sign-in waits");
    holder
        .execute(
            "SELECT pg_advisory_unlock(hashtextextended($1, 0))",
            &[&format!("site:{deployment_id}")],
        )
        .await
        .unwrap();

    let outcome = racing.await.expect("the sign-in task");
    assert!(
        matches!(outcome, Err(SessionError::SignInRefused)),
        "a sign-in must not open a session for an account disabled before its session row was \
         written, got {:?}",
        outcome.map(|_| ())
    );
    assert_eq!(
        sessions_of(&holder, &account_id).await,
        before,
        "no session row was written"
    );
}

async fn sessions_of(client: &tokio_postgres::Client, account: &str) -> i64 {
    client
        .query_one(
            "SELECT count(*) FROM sessions WHERE principal_id = $1",
            &[&account],
        )
        .await
        .expect("count sessions")
        .get(0)
}

/// **Every change to how an account signs in is mailed to its person**, in the transaction that
/// makes it, and a first password is not (NIST SP 800-63B-4 §4.1.2.1 and §4.6).
#[tokio::test]
async fn each_credential_change_is_mailed_to_its_person() {
    let _serial = SERIAL.lock().await;
    let pool = deployment().await;
    let ring = ring();
    let sessions = passkey_sessions(&pool, Arc::clone(&ring)).await;
    let creds = credential_store(&pool, Arc::clone(&ring)).await;
    let store = passkey_store(&pool, Arc::clone(&ring)).await;
    let enrolled = an_enrolled_account(&pool, &ring, &sessions, &creds, "sam@example.org").await;
    let address = enrolled.person.address.clone();
    let mailed = || async {
        fathom_server::mail::outbox::claim_due(&pool, &ring, 1000)
            .await
            .expect("claim")
            .into_iter()
            .filter(|m| m.to == address)
            .map(|m| (m.subject, m.text))
            .collect::<Vec<_>>()
    };
    let one = |mails: Vec<(String, String)>, subject: &str| {
        assert_eq!(mails.len(), 1, "one mail, {subject}: {mails:?}");
        assert_eq!(mails[0].0, subject);
        for secret in [A_REAL_PASSWORD, ANOTHER_REAL_PASSWORD] {
            assert!(!mails[0].1.contains(secret), "{}", mails[0].1);
        }
    };
    one(
        mailed().await,
        "An authenticator app was added to your Fathom account",
    );

    let session = signed_in_with_code(&sessions, &enrolled).await;
    let device = SoftAuthenticator::new(77, b"credential-mailed", authenticator::UV);
    let added = add_passkey(&sessions, &store, &session, &device)
        .await
        .expect("a passkey is added");
    one(mailed().await, "A passkey was added to your Fathom account");
    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/passkeys/remove",
        b"",
    )
    .await;
    store.remove(&verified, &added.id).await.expect("removed");
    one(
        mailed().await,
        "A passkey was removed from your Fathom account",
    );

    let verified = verify(
        &sessions,
        &session.0,
        &session.1,
        "POST",
        "/credentials/password",
        b"",
    )
    .await;
    let refused = creds
        .set_password(&verified, "not the password", ANOTHER_REAL_PASSWORD, false)
        .await;
    assert!(refused.is_err());
    assert!(mailed().await.is_empty(), "a refused change mails nothing");
    creds
        .set_password(&verified, A_REAL_PASSWORD, ANOTHER_REAL_PASSWORD, false)
        .await
        .expect("changed");
    one(mailed().await, "Your Fathom password was changed");

    let token = a_reset_token(&pool, &ring, &creds, &enrolled.person).await;
    creds
        .redeem_reset(&token, A_REAL_PASSWORD)
        .await
        .expect("reset");
    one(mailed().await, "Your Fathom password was reset");
}
