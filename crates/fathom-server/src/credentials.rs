//! **The person's credential**: a password, an app code, ten backup codes, and
//! the two ways back in when one of them is lost.
//!
//! ADR-0055 decision 10 (`docs/decisions/adr-0055-one-person-two-custodies.md`).
//! `migrations/0018_credentials.sql` carries the reasoning for every column,
//! policy and the third `sessions.assurance` value;
//! `migrations/0021_operator_seat_hold.sql` is the hold a reset puts on the
//! operator seat. This file holds the bytes and the order things happen in;
//! `api.rs` is the HTTP surface.
//!
//! # The line this module does not cross
//!
//! **A network device's credential still never arrives.** CLAUDE.md rule 4 and
//! ADR-0045 are untouched: this is the credential a PERSON uses to open their
//! own session, which the redaction gate was never about. `0018`'s header states
//! the same boundary at the schema, and `tests/operators.rs` keeps every other
//! handler forbidden from carrying a password-shaped field.
//!
//! **This reopens `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §4.5 by the owner's
//! decision in ADR-0055's header, and nowhere else.**
//!
//! # What guards what
//!
//! Two capabilities `0018` §E creates, and one it reuses:
//!
//! * `app.credential_custody`: a verified session doing its OWN credential
//!   work. Every route below naming [`crate::api::Signed`] runs under it, for
//!   one transaction, after the session has proved itself.
//! * `app.reset_custody`: the unauthenticated forgot/reset pair. The token
//!   stands in for a session: single use, 24 hours, sealed, bound to an account
//!   the SERVER chose from the address on record.
//! * `app.session_custody`: sign-in's own, reused by `sessions.rs` to read the
//!   password hash and app-code columns in the transaction that writes the
//!   session row.
//!
//! # Four things true of every route here
//!
//! 1. **The acting account comes from the session, never from the body**
//!    (§13 item 1): routes take a [`VerifiedSession`] and read the account off
//!    it.
//! 2. **Every act is a sealed site-chain entry, appended before the row it is
//!    about.** No entry, no act; the order `sessions::attempt_sign_in` uses, for
//!    the same reason.
//! 3. **Nothing here re-displays a secret.** The TOTP secret is shown once, at
//!    enrolment (the person must type it into an application), sealed at rest,
//!    with no route that reads it back. The ten backup codes are returned once,
//!    hashed at rest, single use.
//! 4. **No refusal explains which check it failed**, except the password
//!    policy: that is about the caller's OWN proposed password and tells an
//!    attacker nothing they did not supply.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Algorithm, Argon2, Params, Version};
use deadpool_postgres::{Pool, PoolError, Transaction};
use fathom_canon::Json;
use hmac::digest::KeyInit;
use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::authority::{self, RowFacts};
use crate::chain::EntryType;
use crate::chains::{self, ChainStoreError, CHAIN_KEY_EPOCH};
use crate::crypto::hex;
use crate::crypto::now_unix;
use crate::crypto::{self, Key32};
use crate::grants::{self, AuthorityError};
use crate::ids;
use crate::keys::KeyRing;
use crate::mail::notices::{self, CredentialChange};
use crate::operators::{self, OperatorError};
use crate::sessions::{self, PrincipalKind, SessionError, VerifiedSession};

// ---------------------------------------------------------------------------
// The labels
// ---------------------------------------------------------------------------

/// HKDF `info` from the site chain key → the key the TOTP secret is sealed
/// under. `0018` §B names it.
const KDF_CREDENTIALS_TOTP: &[u8] = b"fathom/credentials/totp/v1";

/// The AEAD's additional data for a sealed TOTP secret.
const AAD_CREDENTIALS_TOTP: &[u8] = b"fathom/credentials/totp/aad/v1";

/// A separate label from [`AAD_CREDENTIALS_TOTP`], so the pending and live
/// secrets cannot be swapped by copying ciphertext between the two columns.
const AAD_CREDENTIALS_TOTP_PENDING: &[u8] = b"fathom/credentials/totp/pending/aad/v1";

/// Hash tag of a backup code. `0018` §C names it.
const TAG_BACKUP_CODE: &[u8] = b"fathom/credentials/backup/code/v1";

/// Hash tag of a password-reset token. `0018` §D names it.
const TAG_RESET_TOKEN: &[u8] = b"fathom/credentials/reset/token/v1";

/// **Every label this module introduces**, for
/// `docs/PHASE-2-STORAGE-DESIGN.md` §12.2's table, which owns them and wins
/// over this file. Same contract as [`crate::sessions::LABELS`] and
/// [`crate::operators::LABELS`]; a unit test asserts every label the code uses
/// is listed.
pub const LABELS: &[(&str, &str)] = &[
    (
        "fathom/credentials/totp/v1",
        "HKDF `info` from the SITE chain key → the key an account's TOTP secret is sealed \
         under (0018 §B). A label separates USES of one key; 0013's departure 2 carries the \
         argument, and `operators::settings_key` is the same shape one setting over",
    ),
    (
        "fathom/credentials/totp/aad/v1",
        "the AEAD's additional data for a sealed TOTP secret: LP(tag) ‖ LP(deployment) ‖ \
         LP(account) ‖ u32(key_epoch), so a secret lifted onto another account's row or \
         another deployment does not open",
    ),
    (
        "fathom/credentials/totp/pending/aad/v1",
        "the AEAD's additional data for a PENDING TOTP secret, drawn but not yet confirmed \
         (ADR-0057 decision 3): its own label so a ciphertext cannot be swapped between the \
         pending and live slots and still open",
    ),
    (
        "fathom/credentials/backup/code/v1",
        "hash tag of a backup code: H(LP(tag) ‖ LP(code)) (0018 §C). A database read hands an \
         attacker a hash and a hash cannot be signed in with",
    ),
    (
        "fathom/credentials/reset/token/v1",
        "hash tag of a password-reset token: H(LP(tag) ‖ LP(token)) (0018 §D). The token \
         itself is returned once, in the mailed link, and never stored",
    ),
];

// ---------------------------------------------------------------------------
// The numbers, every one of them cited
// ---------------------------------------------------------------------------

/// The shortest password this server accepts.
///
/// **Fifteen**, ADR-0055 decision 10, citing NIST SP 800-63B rev 4 §3.1.1.2 as
/// read 2026-09-21: at least fifteen characters when a password is used alone,
/// at least eight beside a second factor. This build takes the higher for every
/// account: the account holding the operator custody most needs the floor, and
/// two rules would mean the weaker applies somewhere.
pub const PASSWORD_MIN: usize = 15;

/// The longest (ADR-0055 decision 10: *"at least 15 characters and at most
/// 128"*). The hash is memory-hard, so an unbounded input would be unbounded
/// work chosen by an unauthenticated caller.
pub const PASSWORD_MAX: usize = 128;

/// Argon2id's memory cost, in kibibytes.
///
/// **Looked up, not fixed from memory** (ADR-0055 decision 10; CLAUDE.md rule
/// 1). Source: OWASP Password Storage Cheat Sheet (`Password_Storage_Cheat_Sheet.md`
/// in `OWASP/CheatSheetSeries`), read 2026-09-21: Argon2id with at least 19 MiB
/// of memory, iteration count 2, parallelism 1, listed among five settings it
/// calls an equal level of defense (a CPU/RAM trade-off).
///
/// The headline minimum is taken because a server answering many sign-ins pays
/// the memory figure per concurrent hash.
pub const ARGON2_M_COST: u32 = 19456;

/// Argon2id's iteration count. Same source, same line: `t=2`.
pub const ARGON2_T_COST: u32 = 2;

/// Argon2id's degree of parallelism. Same source, same line: `p=1`.
pub const ARGON2_P_COST: u32 = 1;

/// RFC 6238's time step, in seconds. ADR-0055 decision 10: *"30-second step"*.
pub const TOTP_STEP_SECONDS: i64 = 30;

/// How many digits a code has. RFC 4226 §5.3's truncation, six of them, which
/// is what every authenticator application produces.
pub const TOTP_DIGITS: u32 = 6;

/// How many steps either side of the current one are accepted. ADR-0055
/// decision 10: *"one step of skew"*.
pub const TOTP_SKEW_STEPS: i64 = 1;

/// How many bytes of secret. RFC 4226 §4 R6 requires at least 128 bits and
/// recommends 160; 160 is what a SHA-1 HMAC's block structure wants and what
/// every authenticator application is tested against.
pub const TOTP_SECRET_LEN: usize = 20;

/// Ten backup codes, ADR-0055 decision 10: *"Ten single-use backup codes,
/// hashed, shown once at enrolment, for the lost phone."*
pub const BACKUP_CODE_COUNT: usize = 10;

/// Sixteen Crockford base32 characters: **eighty bits**, rendered
/// `xxxx-xxxx-xxxx-xxxx`. Eighty bits of a single-use secret behind a rate limit
/// is far past what guessing reaches, and the alphabet avoids characters a
/// person misreads off paper.
pub const BACKUP_CODE_CHARS: usize = 16;

/// Crockford base32's alphabet: digits and letters less `I`, `L`, `O` (misread
/// as `1`, `1`, `0`) and `U` (which turns a random string into a word).
const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// RFC 4648 §6's alphabet, for the `otpauth://` secret. **Not Crockford** —
/// an authenticator application parses RFC 4648 and nothing else.
const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// How long a reset token lives. ADR-0055 decision 7: *"at least 128 bits,
/// single use, 24 hours"*.
pub const RESET_TOKEN_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

/// How many bytes of reset token: **32, wider than decision 7's 128-bit
/// floor**, matching `enrolment_tokens`' 32-byte convention.
pub const RESET_TOKEN_LEN: usize = 32;

/// How long a reset holds the operator seat shut.
///
/// ADR-0055 decision 7: a mailed reset *"does not restore that custody by
/// itself: the seat waits for another operator's confirmation or the 24-hour
/// delay with notice to every operator, so a colleague who controls the mail
/// server cannot reset their way into a second seat."*
/// `0021_operator_seat_hold.sql` is the column.
pub const OPERATOR_KEY_HOLD: Duration = Duration::from_secs(24 * 60 * 60);

/// How long a start's setup password stays live. ADR-0057 decision 1: open 30
/// minutes after the server starts, then closed until a restart.
///
/// Also the token's own row expiry: [`operators::OperatorStore::issue_setup_token`]
/// mints [`SetupSecret`]'s token at this lifetime rather than
/// `operators::ENROLMENT_TOKEN_LIFETIME`'s, so the in-memory window matches
/// what the row answers to after this process exits.
pub const SETUP_SECRET_WINDOW: Duration = Duration::from_secs(30 * 60);

/// **How many live keys one account's browser keyring may hold: ten.**
///
/// `POST /credentials/key` appends a sealed `authenticator_registered` entry and
/// an `account_keys` row per call, and `grants::verify_by_any_live_key` verifies
/// every live row seal at each sign-in presenting a signature. Uncapped, one
/// session could grow the audit and per-sign-in work without bound. An
/// authenticated caller choosing how fast the audit grows is an amplifier
/// whether or not it is an attack (`0014` §B, `0015` §F).
///
/// Ten, because ADR-0055 decision 6 is *"any browser, no pairing"*: laptop,
/// desktop, phone and tablet, one reinstalled twice a year, must not meet the
/// cap by accident. The eleventh registration retires the oldest live key,
/// sealed: the cap evicts, it refuses nobody.
pub const LIVE_ACCOUNT_KEYS_MAX: i64 = 10;

/// The bundled list of the most common passwords, compiled in.
/// `deps/decisions/common-passwords.md` records the URL, licence, fetch date and
/// SHA-256 of these bytes. Compared **lowercased**, because an attacker's
/// dictionary is case-folded and a case-sensitive check would refuse `password`
/// and accept `Password`.
const COMMON_PASSWORDS: &str = include_str!("../data/common-passwords.txt");

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Everything this layer refuses, and why.
///
/// **Only the four policy variants explain themselves**, and are safe to: each
/// is about a password the caller just chose. Every other refusal is uniform,
/// for `SessionError::SignInRefused`'s reason.
#[derive(Debug)]
pub enum CredentialError {
    Db(tokio_postgres::Error),
    Pool(PoolError),
    Chain(ChainStoreError),
    Session(SessionError),
    Authority(AuthorityError),
    Operator(Box<OperatorError>),
    Crypto(crypto::CryptoError),

    /// Shorter than [`PASSWORD_MIN`].
    PasswordTooShort,
    /// Longer than [`PASSWORD_MAX`].
    PasswordTooLong,
    /// On the bundled list of common passwords.
    PasswordIsCommon,
    /// Contains the account's own address. ADR-0055 decision 10.
    PasswordContainsAddress,

    /// A name that is empty once trimmed, longer than [`NAME_MAX`] characters, or
    /// holds a control character (a line break included).
    NameRefused,

    /// The current password did not verify, on `/credentials/password` or on
    /// an authenticator change (ADR-0057 decision 3, ASVS 6.2.3 and 7.5.1).
    /// Rendered exactly as a wrong sign-in password.
    CurrentPasswordRefused,

    /// The app code did not verify, or has already been used for its own step.
    /// One variant for both, because they are one fact from outside.
    CodeRefused,
    /// This account has no app code enrolled yet, and the act needs one.
    NoTotpEnrolled,
    /// This account already has a confirmed authenticator, so enrolment would
    /// replace a live second factor from inside a session.
    TotpAlreadyEnrolled,
    /// A token — reset or setup — did not name a live row, or did and then
    /// failed a check. One variant for every cause.
    TokenRefused,
    /// This session is not a steward session, so it has no account of its own
    /// to do credential work on.
    NotAnAccountSession,
    /// The account holds the operator custody and has no app code yet: the
    /// session is a setup session and may do nothing but finish the setup.
    TotpRequired,
    /// A stored row does not verify under this deployment's keys.
    Unverifiable(&'static str),
    /// A field of a message was not the shape it must be.
    Malformed(&'static str),
    /// A stored row does not decode as what its column says it is.
    Corrupt(&'static str),
}

impl core::fmt::Display for CredentialError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Db(e) => write!(f, "database error: {e}"),
            Self::Pool(_) => f.write_str("no database connection was available"),
            Self::Chain(e) => write!(f, "{e}"),
            Self::Session(e) => write!(f, "{e}"),
            Self::Authority(e) => write!(f, "{e}"),
            Self::Operator(e) => write!(f, "{e}"),
            Self::Crypto(e) => write!(f, "{e}"),
            Self::PasswordTooShort => write!(
                f,
                "a password must be at least {PASSWORD_MIN} characters. There are no \
                 composition rules and no expiry: length is the whole of the requirement"
            ),
            Self::PasswordTooLong => {
                write!(f, "a password must be at most {PASSWORD_MAX} characters")
            }
            Self::PasswordIsCommon => f.write_str(
                "that is one of the most common passwords in use and is the first thing an \
                 attacker tries. Choose another",
            ),
            Self::PasswordContainsAddress => f.write_str(
                "a password must not contain the address it opens, in any case: the address is \
                 the one thing an attacker already knows",
            ),
            Self::CurrentPasswordRefused => f.write_str(
                "sign-in refused. One message for every cause, so that an attacker cannot tell \
                 a wrong current password from any other refusal",
            ),
            Self::CodeRefused => f.write_str(
                "that code was refused. One message for every cause, so that a caller cannot \
                 tell a wrong code from one that has already been used",
            ),
            Self::NoTotpEnrolled => {
                f.write_str("this account has no authenticator set up, and this act needs one")
            }
            // **ADR-0056 decision 4: "authenticator", not "app code".** This sentence is
            // a 409's body a client may print, so it is user-facing, not an identifier.
            // The client maps the 409 by STATUS and prints its own words.
            //
            // **ADR-0057 decision 3**: a confirmed authenticator no longer needs the host
            // command to replace; `enrol_totp` takes the current password and a current
            // code. What stays refused is a CONFIRM with no enrolment pending, because
            // `enrol_totp` already re-authenticated whoever is replacing one.
            Self::TotpAlreadyEnrolled => f.write_str(
                "this account already has a confirmed authenticator, and there is no new one \
                 pending confirmation. Enrol a replacement first",
            ),
            Self::TokenRefused => f.write_str(
                "that token was refused. One message for every cause: unknown, already spent, \
                 expired, or for a different purpose",
            ),
            Self::NotAnAccountSession => f.write_str(
                "an operator session has no account of its own, so it has no credential to \
                 change here. The operator custody is exercised through /admin",
            ),
            Self::TotpRequired => f.write_str(
                "this account holds the operator custody and has no authenticator yet, so its \
                 session may do nothing but finish the setup (ADR-0055 decision 10)",
            ),
            Self::Unverifiable(what) => write!(
                f,
                "the {what} does not verify under this deployment's keys, so it was not written \
                 by this server. This is not a permission error and must never render as one"
            ),
            Self::Malformed(what) => write!(f, "the {what} is not the shape it must be"),
            Self::NameRefused => write!(f, "a name must be 1 to {NAME_MAX} characters on one line"),
            Self::Corrupt(what) => write!(f, "a stored {what} is not consistent"),
        }
    }
}

impl std::error::Error for CredentialError {}

impl From<tokio_postgres::Error> for CredentialError {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Db(e)
    }
}
impl From<PoolError> for CredentialError {
    fn from(e: PoolError) -> Self {
        Self::Pool(e)
    }
}
impl From<ChainStoreError> for CredentialError {
    fn from(e: ChainStoreError) -> Self {
        Self::Chain(e)
    }
}
impl From<SessionError> for CredentialError {
    fn from(e: SessionError) -> Self {
        Self::Session(e)
    }
}
impl From<AuthorityError> for CredentialError {
    fn from(e: AuthorityError) -> Self {
        Self::Authority(e)
    }
}
impl From<OperatorError> for CredentialError {
    fn from(e: OperatorError) -> Self {
        Self::Operator(Box::new(e))
    }
}
impl From<crypto::CryptoError> for CredentialError {
    fn from(e: crypto::CryptoError) -> Self {
        Self::Crypto(e)
    }
}

// ---------------------------------------------------------------------------
// The password
// ---------------------------------------------------------------------------

/// Argon2id at the parameters [`ARGON2_M_COST`] and its two neighbours name.
/// Built per call: constructing it is nothing beside the memory-hard hash.
/// memory-hard hash it is about to run.
fn hasher() -> Result<Argon2<'static>, CredentialError> {
    let params = Params::new(ARGON2_M_COST, ARGON2_T_COST, ARGON2_P_COST, None)
        .map_err(|_| CredentialError::Corrupt("argon2 parameters"))?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// Hash a password into the PHC string `accounts.password_hash` holds.
///
/// **The salt comes from `getrandom`**, the one generator this crate draws from
/// (`crypto::Key32::random`'s rule), never a userspace generator with its own
/// state; hence `argon2`'s `rand` feature is off.
pub fn hash_password(password: &str) -> Result<String, CredentialError> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|_| CredentialError::Corrupt("random source"))?;
    // `password-hash 0.6` takes the salt as bytes and encodes it itself.
    Ok(hasher()?
        .hash_password_with_salt(password.as_bytes(), &salt)
        .map_err(|_| CredentialError::Corrupt("password hash"))?
        .to_string())
}

/// Verify a password against a stored PHC string.
///
/// **The parameters come from the stored hash, not this file** (`0018` §A stores
/// the whole encoded string), so changing [`ARGON2_M_COST`] strands no existing
/// row.
///
/// A stored string this build cannot parse is `false`, not an error: the same
/// answer as a wrong password, so a caller cannot learn which accounts have an
/// unreadable hash.
pub fn verify_password(stored: &str, password: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// How many argon2id runs this process does at once, at [`ARGON2_M_COST`] each.
///
/// **Off the async runtime, and bounded.** An argon2id run is tens of
/// milliseconds of CPU on a tokio worker thread, and a worker that is hashing
/// answers nothing else: a handful of sign-ins at once, from anyone, stalled
/// every other request and every live stream on the server. tokio's own
/// documentation names this ("CPU-bound tasks and blocking code", docs.rs/tokio,
/// read 2026-10-30) and points to `spawn_blocking`. Its pool grows to 512
/// threads, though, and 512 hashes in memory is ten gibibytes, so a counter
/// holds the runs to this many; the rest wait their turn on their own blocking
/// thread, holding no hash memory while they wait.
pub const ARGON2_AT_ONCE: usize = 4;

static ARGON2_RUNNING: (std::sync::Mutex<usize>, std::sync::Condvar) =
    (std::sync::Mutex::new(0), std::sync::Condvar::new());

/// Run `f` once fewer than [`ARGON2_AT_ONCE`] runs are under way. Blocking: call
/// it on a `spawn_blocking` thread.
fn with_argon2_turn<T>(f: impl FnOnce() -> T) -> T {
    let (count, freed) = &ARGON2_RUNNING;
    {
        let mut n = count.lock().unwrap_or_else(|p| p.into_inner());
        while *n >= ARGON2_AT_ONCE {
            n = freed.wait(n).unwrap_or_else(|p| p.into_inner());
        }
        *n += 1;
    }
    // Given back even if `f` panics, or one panic would close a slot for good.
    struct Turn;
    impl Drop for Turn {
        fn drop(&mut self) {
            let (count, freed) = &ARGON2_RUNNING;
            let mut n = count.lock().unwrap_or_else(|p| p.into_inner());
            *n -= 1;
            freed.notify_one();
        }
    }
    let _turn = Turn;
    f()
}

/// [`verify_password`], off the async runtime and in turn (see
/// [`ARGON2_AT_ONCE`]). The same answer: a run that could not finish is `false`.
pub async fn verify_password_blocking(stored: &str, password: &str) -> bool {
    let (stored, password) = (stored.to_owned(), password.to_owned());
    tokio::task::spawn_blocking(move || with_argon2_turn(|| verify_password(&stored, &password)))
        .await
        .unwrap_or(false)
}

/// [`hash_password`], off the async runtime and in turn (see [`ARGON2_AT_ONCE`]).
pub async fn hash_password_blocking(password: &str) -> Result<String, CredentialError> {
    let password = password.to_owned();
    tokio::task::spawn_blocking(move || with_argon2_turn(|| hash_password(&password)))
        .await
        .map_err(|_| CredentialError::Corrupt("password hash"))?
}

/// ADR-0055 decision 10's policy, whole: **15 to 128 characters, no
/// composition rules, no expiry, not on the bundled common list, and not
/// containing the address it opens.**
///
/// The length is counted in `char`s, not bytes, so a passphrase in a language
/// spelled in more bytes is not wrongly called too long.
pub fn check_password(password: &str, address: &str) -> Result<(), CredentialError> {
    let length = password.chars().count();
    if length < PASSWORD_MIN {
        return Err(CredentialError::PasswordTooShort);
    }
    if length > PASSWORD_MAX {
        return Err(CredentialError::PasswordTooLong);
    }
    let lowered = password.to_lowercase();
    if is_common_password(&lowered) {
        return Err(CredentialError::PasswordIsCommon);
    }
    // The whole address, and the local part on its own: `alice@example.org`
    // and `alice` are both things an attacker reads off the sign-in form.
    let address = address.to_lowercase();
    if !address.is_empty() && lowered.contains(&address) {
        return Err(CredentialError::PasswordContainsAddress);
    }
    if let Some((local, _)) = address.split_once('@') {
        if local.chars().count() >= 3 && lowered.contains(local) {
            return Err(CredentialError::PasswordContainsAddress);
        }
    }
    Ok(())
}

/// Is this (already lowercased) on the bundled list, **as itself, as its stem,
/// or with a list entry buried inside it?**
///
/// # The rule, stated once
///
/// A password is common when, lowercased:
///
/// 1. it **equals** a list entry; or
/// 2. **with trailing digits and punctuation stripped** it equals a list
///    entry (`password123456789`, `Password1234567!`); or
/// 3. it **contains** a list entry of **eight or more characters**
///    (`passwordpassword`, `qwertyuiopasdfgh`, `iloveyouiloveyou`).
///
/// Rules 2 and 3 exist because rule 1 alone was **inert**, CLAUDE.md rule 2's
/// failure mode: [`PASSWORD_MIN`] is fifteen and 10,000 of the list's 10,001
/// lines are shorter, so the length rule already refused them. Only one entry
/// could ever fire. Over the wire, `passwordpassword`, `iloveyouiloveyou`,
/// `Password1234567!` and similar were ACCEPTED for the account holding the
/// operator custody.
///
/// Eight in rule 3 is NIST SP 800-63B rev 4 §3.1.1.2's floor for a password
/// with a second factor, read as the shortest string that is a password rather
/// than a syllable: below it, `123456` inside `correct123456horse` would refuse
/// a passphrase in no dictionary.
///
/// **What this does not claim.** It is not a breach check (decision 10's online
/// option is separate, off by default because Fathom may run air-gapped) and
/// does not catch every leet variant. It catches the concatenations and
/// paddings of common words that a fifteen-character floor pushes people
/// toward.
///
/// A linear scan is fine: this path is about to run a 19 MiB memory-hard hash.
fn is_common_password(lowered: &str) -> bool {
    // Rule 2's stem. `trim_end_matches`, not a regex: the dependency ceiling is
    // real (ADR-0055's dependency note).
    let stem = lowered.trim_end_matches(|c: char| c.is_ascii_digit() || c.is_ascii_punctuation());
    COMMON_PASSWORDS.lines().any(|line| {
        if line.is_empty() {
            return false;
        }
        line.eq_ignore_ascii_case(lowered)
            || (!stem.is_empty() && line.eq_ignore_ascii_case(stem))
            || (line.chars().count() >= COMMON_PASSWORD_SUBSTRING_MIN
                && lowered.contains(&line.to_ascii_lowercase()))
    })
}

/// How long a list entry must be before rule 3 of [`is_common_password`] —
/// "contains" — applies to it. Eight, and that function carries the citation.
const COMMON_PASSWORD_SUBSTRING_MIN: usize = 8;

// ---------------------------------------------------------------------------
// The app code — RFC 6238
// ---------------------------------------------------------------------------

/// RFC 6238's `T`: the number of [`TOTP_STEP_SECONDS`] steps since the epoch.
pub fn totp_step(unix_seconds: i64) -> i64 {
    unix_seconds.div_euclid(TOTP_STEP_SECONDS)
}

/// One code: RFC 4226 §5.3's dynamic truncation over `HMAC-SHA-1(K, C)` with
/// `C` the step counter, which is all of RFC 6238 once `C` comes from a clock
/// (§4).
///
/// SHA-1 is RFC 6238 §1.2's default and what every authenticator application
/// implements; `deps/decisions/sha1.md` argues why it is sound as the HMAC
/// inside a one-time code, and the RFC 4226 Appendix D vectors are pinned in
/// `tests/credentials.rs`.
pub fn totp_code(secret: &[u8], step: i64) -> String {
    // Through `KeyInit` explicitly, as `crypto::mac` does, because `Mac`'s own
    // `new_from_slice` is not the one in scope.
    let mut mac =
        <Hmac<Sha1> as KeyInit>::new_from_slice(secret).expect("HMAC takes a key of any length");
    mac.update(&(step as u64).to_be_bytes());
    let tag = mac.finalize().into_bytes();

    let offset = (tag[tag.len() - 1] & 0x0f) as usize;
    let binary = ((tag[offset] & 0x7f) as u32) << 24
        | (tag[offset + 1] as u32) << 16
        | (tag[offset + 2] as u32) << 8
        | (tag[offset + 3] as u32);
    let modulus = 10u32.pow(TOTP_DIGITS);
    format!("{:0width$}", binary % modulus, width = TOTP_DIGITS as usize)
}

/// Which step, if any, this code is for, **refusing any step at or below
/// `last_step`.**
///
/// ADR-0055 decision 10: *"a code accepted once"*. `0018` §B makes that a
/// column, not a cache. The comparison is `<=` on purpose: a code replayed
/// inside its OWN thirty-second step still verifies, and the stored high-water
/// mark is what refuses it. `tests/credentials.rs` drives exactly that with a
/// real six-digit code (CLAUDE.md rule 2).
pub fn verify_totp(
    secret: &[u8],
    code: &str,
    now_unix: i64,
    last_step: Option<i64>,
) -> Option<i64> {
    if code.chars().count() != TOTP_DIGITS as usize || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let current = totp_step(now_unix);
    // Newest first, so a code valid for two steps is recorded at the higher one
    // and the window closes behind it.
    for step in ((current - TOTP_SKEW_STEPS)..=(current + TOTP_SKEW_STEPS)).rev() {
        if let Some(last) = last_step {
            if step <= last {
                continue;
            }
        }
        if constant_time_eq(totp_code(secret, step).as_bytes(), code.as_bytes()) {
            return Some(step);
        }
    }
    None
}

/// Compare two byte strings without leaking their difference in timing:
/// `crypto::mac_verify` under a fresh random key per call, so timing reveals
/// only a MAC under a key that exists for one call.
///
/// `sessions::same_bytes` is the same construction; this is a second copy
/// because it is four lines and a public general-purpose comparison does not
/// belong in that module.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let Ok(key) = Key32::random() else {
        return false;
    };
    crypto::mac_verify(key.expose(), a, &crypto::mac(key.expose(), b))
}

/// RFC 4648 §6 base32, upper case, **no padding** — which is what an
/// `otpauth://` URI carries and what every authenticator application parses.
fn base32_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let mut buffer: u16 = 0;
    let mut bits: u32 = 0;
    for byte in bytes {
        buffer = (buffer << 8) | *byte as u16;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32[((buffer >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32[((buffer << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
}

/// The `otpauth://` URI the enrolment screen puts on the page.
///
/// ADR-0056 decision 5: the screen draws the QR code itself as inline SVG from
/// a zero-dependency encoder in `client/src/qr`, so the Content-Security-Policy
/// does not move. The setup key and this URI stay on the page for manual entry.
///
/// The algorithm, digit count and period are explicit rather than left to an
/// application's defaults: an application silently using others would produce
/// codes this server refuses, with no way for the person to tell why.
fn otpauth_uri(deployment: &str, address: &str, secret: &[u8]) -> String {
    let issuer = percent_encode("Fathom");
    let label = percent_encode(address);
    let _ = deployment;
    format!(
        "otpauth://totp/{issuer}:{label}?secret={}&issuer={issuer}&algorithm=SHA1&digits={}&period={}",
        base32_encode(secret),
        TOTP_DIGITS,
        TOTP_STEP_SECONDS,
    )
}

/// Percent-encode everything that is not unreserved (RFC 3986 §2.3), so an
/// address with a `#`, a `&` or a space cannot change the shape of the URI it
/// is placed in.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Backup codes
// ---------------------------------------------------------------------------

/// One fresh backup code, as the person reads it: `xxxx-xxxx-xxxx-xxxx`.
///
/// [`BACKUP_CODE_CHARS`] Crockford base32 characters (eighty bits from the OS
/// CSPRNG) in fours. The hyphens are presentation: [`normalise_code`] strips
/// them and the stored hash is over the normalised form.
fn new_backup_code() -> Result<String, CredentialError> {
    let mut bytes = [0u8; BACKUP_CODE_CHARS * 5 / 8];
    getrandom::fill(&mut bytes).map_err(|_| CredentialError::Corrupt("random source"))?;

    let mut raw = String::with_capacity(BACKUP_CODE_CHARS);
    let mut buffer: u16 = 0;
    let mut bits: u32 = 0;
    for byte in bytes {
        buffer = (buffer << 8) | byte as u16;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            raw.push(CROCKFORD[((buffer >> bits) & 0x1f) as usize] as char);
        }
    }

    let mut out = String::with_capacity(BACKUP_CODE_CHARS + 3);
    for (i, c) in raw.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push('-');
        }
        out.push(c);
    }
    Ok(out)
}

/// The form a backup code is hashed in: hyphens and spaces gone, upper case,
/// and Crockford's confusable letters folded onto the digits they are read as
/// (`I` and `L` to `1`, `O` to `0`).
///
/// Folding is part of Crockford base32: the alphabet excludes those letters so
/// a person who writes `1` as a serif `I` is still read correctly. Without it
/// the server would hand out codes people cannot type back.
pub fn normalise_code(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c.to_ascii_uppercase() {
            'I' | 'L' => '1',
            'O' => '0',
            other => other,
        })
        .collect()
}

/// `H(LP("fathom/credentials/backup/code/v1") ‖ LP(code))`. `0018` §C's shape,
/// and `operators::token_hash`'s construction one label over.
pub fn backup_code_hash(code: &str) -> [u8; 32] {
    let mut msg = Vec::with_capacity(64);
    crypto::lp(&mut msg, TAG_BACKUP_CODE);
    crypto::lp(&mut msg, normalise_code(code).as_bytes());
    Sha256::digest(&msg).into()
}

/// `H(LP("fathom/credentials/reset/token/v1") ‖ LP(token))`. `0018` §D.
pub fn reset_token_hash(token: &[u8]) -> [u8; 32] {
    let mut msg = Vec::with_capacity(64);
    crypto::lp(&mut msg, TAG_RESET_TOKEN);
    crypto::lp(&mut msg, token);
    Sha256::digest(&msg).into()
}

// ---------------------------------------------------------------------------
// The sealed TOTP secret
// ---------------------------------------------------------------------------

/// The key an account's TOTP secret is sealed under.
///
/// Derived from the **site chain key**, in the shape of `operators::settings_key`
/// and `sessions::claimed_address_key`, for `0018` §B's reason: a label
/// separates USES of one key, and sealing one more site-scoped secret is not a
/// new use (`0013`'s departure 2).
pub async fn totp_key_for(tx: &Transaction<'_>, ring: &KeyRing) -> Result<Key32, CredentialError> {
    let site = grants::site_chain_key(tx, ring).await?;
    Ok(crypto::hkdf_expand(&site, KDF_CREDENTIALS_TOTP))
}

/// The AEAD's additional data, binding a sealed secret to this deployment,
/// this account and this key epoch. A row lifted onto another account does not
/// open.
fn totp_aad(deployment: &str, account: &str, epoch: i32) -> Vec<u8> {
    let mut aad = Vec::with_capacity(96);
    crypto::lp(&mut aad, AAD_CREDENTIALS_TOTP);
    crypto::lp(&mut aad, deployment.as_bytes());
    crypto::lp(&mut aad, account.as_bytes());
    crypto::u32_le(&mut aad, epoch as u32);
    aad
}

/// [`totp_aad`], for the PENDING secret slot (ADR-0057 decision 3).
fn totp_pending_aad(deployment: &str, account: &str, epoch: i32) -> Vec<u8> {
    let mut aad = Vec::with_capacity(96);
    crypto::lp(&mut aad, AAD_CREDENTIALS_TOTP_PENDING);
    crypto::lp(&mut aad, deployment.as_bytes());
    crypto::lp(&mut aad, account.as_bytes());
    crypto::u32_le(&mut aad, epoch as u32);
    aad
}

/// The credential columns of one account, as every path here reads them.
#[derive(Clone, Debug, Default)]
pub struct CredentialRow {
    pub address: String,
    pub password_hash: Option<String>,
    pub totp_secret_ct: Option<Vec<u8>>,
    pub totp_secret_nonce: Option<Vec<u8>>,
    pub totp_secret_key_epoch: Option<i32>,
    pub totp_enrolled: bool,
    pub totp_last_step: Option<i64>,
    pub operator_key_hold_until_unix: i64,
    /// `totp_enrolled_at` as seconds since the epoch, zero when unset. Carried
    /// beside [`CredentialRow::totp_enrolled`] because the seal covers the instant,
    /// not only the fact (`0025` §A).
    pub totp_enrolled_at_unix: i64,
    /// A secret drawn by `enrol_totp`, not yet proven by `confirm_totp` —
    /// separate from the live columns above so an abandoned draw cannot touch them.
    pub totp_pending_secret_ct: Option<Vec<u8>>,
    pub totp_pending_secret_nonce: Option<Vec<u8>>,
    pub totp_pending_secret_key_epoch: Option<i32>,
    /// `totp_pending_enrolled_at` as seconds since the epoch, zero when
    /// unset.
    pub totp_pending_enrolled_at_unix: i64,
    /// `0025` §A. `None` is "this account has never had a credential", which
    /// is legal and is what every account created before `0018` is.
    pub credential_seal: Option<Vec<u8>>,
    pub credential_row_version: i32,
    /// The `chain_entries.seq` of the entry that last changed these columns, zero
    /// when none has (see [`credential_state_bytes`] for the one act that changes
    /// them without an entry).
    pub credential_seq: i64,
}

impl CredentialRow {
    /// **Has the app code been confirmed?**
    ///
    /// `totp_last_step`, not `totp_enrolled_at`. `0018` §B's
    /// `accounts_totp_secret_is_whole` CHECK correlates all four secret columns, so
    /// enrolment writes `totp_enrolled_at` with the ciphertext, one request before
    /// the person has proved they can produce a code. `totp_last_step` is what the
    /// confirming code sets, so it is the column that means "this app code is
    /// real".
    ///
    /// This departs from the contracts' one-transaction assumption: two round trips
    /// is what pointing a phone at a screen needs, and the shipped schema cannot
    /// hold a pending secret any other way.
    pub fn totp_confirmed(&self) -> bool {
        self.totp_last_step.is_some()
    }

    /// `credential_seq` as the column holds it: `NULL` rather than zero.
    pub fn seq_column(&self) -> Option<i64> {
        seq_column(self.credential_seq)
    }

    /// The secret, opened. `None` when none is enrolled.
    pub fn totp_secret(
        &self,
        key: &Key32,
        deployment: &str,
        account: &str,
    ) -> Result<Option<Vec<u8>>, CredentialError> {
        let (Some(ct), Some(nonce), Some(epoch)) = (
            self.totp_secret_ct.as_ref(),
            self.totp_secret_nonce.as_ref(),
            self.totp_secret_key_epoch,
        ) else {
            return Ok(None);
        };
        let nonce: [u8; crypto::NONCE_LEN] = nonce
            .as_slice()
            .try_into()
            .map_err(|_| CredentialError::Corrupt("totp secret nonce"))?;
        let aad = totp_aad(deployment, account, epoch);
        Ok(Some(crypto::open(key, &nonce, ct, &aad)?))
    }

    /// The PENDING secret, opened. `None` when nothing has been drawn since
    /// the live one (if any) was last confirmed.
    pub fn totp_pending_secret(
        &self,
        key: &Key32,
        deployment: &str,
        account: &str,
    ) -> Result<Option<Vec<u8>>, CredentialError> {
        let (Some(ct), Some(nonce), Some(epoch)) = (
            self.totp_pending_secret_ct.as_ref(),
            self.totp_pending_secret_nonce.as_ref(),
            self.totp_pending_secret_key_epoch,
        ) else {
            return Ok(None);
        };
        let nonce: [u8; crypto::NONCE_LEN] = nonce
            .as_slice()
            .try_into()
            .map_err(|_| CredentialError::Corrupt("totp pending secret nonce"))?;
        let aad = totp_pending_aad(deployment, account, epoch);
        Ok(Some(crypto::open(key, &nonce, ct, &aad)?))
    }
}

/// Everything `accounts.credential_seal` covers, canonically. `0025` §A is the
/// schema's statement of this list and wins over this comment. Two choices:
///
/// * **`totp_last_step` is sealed as a BOOLEAN: whether it is set.** Being set
///   is what [`CredentialRow::totp_confirmed`] means, so it is the authority
///   fact; the value moves on every sign-in and sealing it would mean a fresh
///   seal each time. "A code accepted once" is enforced by the guarded `UPDATE`
///   when it advances, a concurrency control, not an integrity one.
/// * **The chain seq is the entry that last CHANGED these columns**, and one
///   act changes them without an entry: drawing an unconfirmed TOTP secret
///   (`enrol_totp`), because `0018` §B's `CHECK` forces the secret to rest
///   before the person proves they can read a code; the `totp_enrolled` entry
///   is written at confirmation. That state keeps the previous seq and the
///   confirmation sets its own.
fn credential_state_bytes(row: &CredentialRow) -> Vec<u8> {
    let mut map = BTreeMap::new();
    map.insert(
        "password_hash".to_string(),
        match &row.password_hash {
            Some(hash) => Json::Str(hash.clone()),
            None => Json::Null,
        },
    );
    map.insert(
        "totp_secret_ct".to_string(),
        match &row.totp_secret_ct {
            Some(ct) => Json::Str(hex(ct)),
            None => Json::Null,
        },
    );
    map.insert(
        "totp_secret_nonce".to_string(),
        match &row.totp_secret_nonce {
            Some(nonce) => Json::Str(hex(nonce)),
            None => Json::Null,
        },
    );
    map.insert(
        "totp_secret_key_epoch".to_string(),
        match row.totp_secret_key_epoch {
            Some(epoch) => Json::Int(epoch as i64),
            None => Json::Null,
        },
    );
    map.insert(
        "totp_enrolled_at_unix".to_string(),
        Json::Int(row.totp_enrolled_at_unix),
    );
    map.insert(
        "totp_confirmed".to_string(),
        Json::Bool(row.totp_confirmed()),
    );
    map.insert(
        "operator_key_hold_until_unix".to_string(),
        Json::Int(row.operator_key_hold_until_unix),
    );
    // Left OUT of the map when empty, not written as null: an old seal
    // must still recompute unchanged after these columns arrive.
    if let Some(ct) = &row.totp_pending_secret_ct {
        map.insert("totp_pending_secret_ct".to_string(), Json::Str(hex(ct)));
        map.insert(
            "totp_pending_secret_nonce".to_string(),
            Json::Str(hex(row.totp_pending_secret_nonce.as_deref().unwrap_or(&[]))),
        );
        map.insert(
            "totp_pending_secret_key_epoch".to_string(),
            Json::Int(row.totp_pending_secret_key_epoch.unwrap_or(0) as i64),
        );
        map.insert(
            "totp_pending_enrolled_at_unix".to_string(),
            Json::Int(row.totp_pending_enrolled_at_unix),
        );
    }
    Json::Obj(map).to_canonical_bytes()
}

/// The seal on one account's credential columns.
///
/// `authority::row_seal` under `grants::site_row_key`, as for `account_keys`,
/// `backup_codes` and `password_reset_tokens`: the account plane is
/// site-scoped. The account id is the seal's `row_id`, so a credential lifted
/// onto another account's row does not verify (the property `0018` §B's AAD
/// gives the TOTP secret, extended to the columns beside it).
fn credential_seal(row_key: &Key32, account: &str, row: &CredentialRow) -> [u8; 32] {
    authority::row_seal(
        row_key,
        &RowFacts {
            table: "accounts",
            row_id: account,
            chain_seq: row.credential_seq,
            row_version: row.credential_row_version,
            row_state: &credential_state_bytes(row),
        },
    )
}

/// Is any credential column set at all?
///
/// `operator_key_hold_until` is deliberately not in this list (`0025` §B): the
/// hold is a fact about a seat, a reset writes it on accounts that may have no
/// credential, and a hold with no password is not a state anybody can sign in
/// with. It is INSIDE the seal; it does not by itself REQUIRE one.
fn has_a_credential(row: &CredentialRow) -> bool {
    row.password_hash.is_some()
        || row.totp_secret_ct.is_some()
        || row.totp_secret_nonce.is_some()
        || row.totp_secret_key_epoch.is_some()
        || row.totp_enrolled
        || row.totp_last_step.is_some()
        || row.totp_pending_secret_ct.is_some()
        || row.totp_pending_secret_nonce.is_some()
        || row.totp_pending_secret_key_epoch.is_some()
}

/// **The refusal.** A credential state this server did not write is
/// `Unverifiable` (`0025`'s header): the act the row would have authorised is
/// refused rather than performed.
///
/// Three outcomes:
///
/// 1. no seal and no credential: the pre-credential state, legal (every
///    account created before `0018`);
/// 2. **no seal and a credential set: refused**, the shape of a writer putting
///    a password hash or app-code secret into the table from outside;
/// 3. a seal: recomputed over the row as it stands, and compared.
fn verify_credential_seal(
    row_key: &Key32,
    account: &str,
    row: &CredentialRow,
) -> Result<(), CredentialError> {
    match &row.credential_seal {
        None if has_a_credential(row) => Err(CredentialError::Unverifiable("credential seal")),
        None => Ok(()),
        Some(stored) => {
            if stored.as_slice() == credential_seal(row_key, account, row).as_slice() {
                Ok(())
            } else {
                Err(CredentialError::Unverifiable("credential seal"))
            }
        }
    }
}

/// Read one account's credential columns **and verify the seal over them**.
///
/// **Every caller reads through this one function**, so no path can quietly
/// omit the hold, the replay mark or the seal (`0025`).
pub async fn read_credentials(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
) -> Result<Option<CredentialRow>, CredentialError> {
    let Some(row) = read_credentials_unverified(tx, account).await? else {
        return Ok(None);
    };
    let row_key = grants::site_row_key(tx, ring).await?;
    verify_credential_seal(&row_key, account, &row)?;
    Ok(Some(row))
}

/// The columns, without the check. **Private, and it stays private**: its
/// callers are the verification above and the re-sealing below, which reads a
/// row it has just changed and whose seal is stale by construction.
async fn read_credentials_unverified(
    tx: &Transaction<'_>,
    account: &str,
) -> Result<Option<CredentialRow>, CredentialError> {
    let row = tx
        .query_opt(
            "SELECT email, password_hash, totp_secret_ct, totp_secret_nonce, \
                    totp_secret_key_epoch, totp_enrolled_at IS NOT NULL, totp_last_step, \
                    COALESCE(EXTRACT(EPOCH FROM operator_key_hold_until)::bigint, 0), \
                    COALESCE(EXTRACT(EPOCH FROM totp_enrolled_at)::bigint, 0), \
                    credential_seal, credential_row_version, COALESCE(credential_seq, 0), \
                    totp_pending_secret_ct, totp_pending_secret_nonce, \
                    totp_pending_secret_key_epoch, \
                    COALESCE(EXTRACT(EPOCH FROM totp_pending_enrolled_at)::bigint, 0) \
               FROM accounts WHERE id = $1",
            &[&account],
        )
        .await?;
    let Some(row) = row else { return Ok(None) };
    Ok(Some(CredentialRow {
        address: row.get(0),
        password_hash: row.get(1),
        totp_secret_ct: row.get(2),
        totp_secret_nonce: row.get(3),
        totp_secret_key_epoch: row.get(4),
        totp_enrolled: row.get(5),
        totp_last_step: row.get(6),
        operator_key_hold_until_unix: row.get(7),
        totp_enrolled_at_unix: row.get(8),
        credential_seal: row.get(9),
        credential_row_version: row.get(10),
        credential_seq: row.get(11),
        totp_pending_secret_ct: row.get(12),
        totp_pending_secret_nonce: row.get(13),
        totp_pending_secret_key_epoch: row.get(14),
        totp_pending_enrolled_at_unix: row.get(15),
    }))
}

/// The seal for the state a transaction is **about to write**, with the
/// version bumped and the seq recorded.
///
/// `next` is the row as it will stand after the `UPDATE`; this mutates its two
/// bookkeeping fields so the caller can splice them into the same statement.
/// **One statement, columns and seal together**: `0025` §B's constraint trigger
/// checks every row image a transaction leaves behind, and a credential written
/// in one statement and sealed in the next leaves an unsealed image between
/// them.
///
/// `seq` is the entry that made the change, or `None` to keep the one on the
/// row (see [`credential_state_bytes`]).
fn next_seal(
    row_key: &Key32,
    account: &str,
    next: &mut CredentialRow,
    seq: Option<i64>,
) -> Vec<u8> {
    next.credential_row_version = next.credential_row_version.saturating_add(1);
    if let Some(seq) = seq {
        next.credential_seq = seq;
    }
    credential_seal(row_key, account, next).to_vec()
}

/// `credential_seq` as the column holds it: `NULL` rather than zero.
fn seq_column(seq: i64) -> Option<i64> {
    (seq != 0).then_some(seq)
}

/// [`next_seal`], for a caller outside this module.
///
/// **The shape a path writing a FIRST credential must take**: read the row,
/// change the fields, take the seal, and put columns and seal in ONE `UPDATE`.
/// `0025` §B's constraint trigger refuses a row image carrying a credential and
/// no seal; [`CredentialStore::set_password`] is the worked example.
///
/// `next` comes back with `credential_row_version` bumped and `credential_seq`
/// set; [`CredentialRow::seq_column`] is the value the column takes.
pub async fn seal_for_write(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    next: &mut CredentialRow,
    seq: Option<i64>,
) -> Result<Vec<u8>, CredentialError> {
    let row_key = grants::site_row_key(tx, ring).await?;
    Ok(next_seal(&row_key, account, next, seq))
}

/// **Re-seal an account's credential columns, in the transaction that changed
/// them.** `0025` §A.
///
/// Reads the row back as it now stands, so the seal is over what is at rest and
/// not what the caller believes it wrote; bumps `credential_row_version` and
/// records `seq` as the entry that made the change (`None` keeps the seq
/// already there).
///
/// **For a row that already carries a seal**, which is every case outside this
/// module: the caller's statement already left an image satisfying `0025` §B,
/// and this only brings the seal up to date. A path putting a FIRST credential
/// on an unsealed row writes both in one statement ([`next_seal`]).
///
/// **`pub` because three transactions outside this module change a column the
/// seal covers**, and a seal not rewritten there is an integrity alarm on an
/// honest act:
///
/// * `sessions::check_second_factor` advances `totp_last_step` (via
///   [`reseal_after_totp_step`]);
/// * `operators::confirm_recovery` clears `operator_key_hold_until`;
/// * any later path that writes one of `0025` §A's columns.
pub async fn reseal_credentials(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    seq: Option<i64>,
) -> Result<(), CredentialError> {
    let Some(current) = read_credentials_unverified(tx, account).await? else {
        return Err(CredentialError::Corrupt("account"));
    };
    let sealed = CredentialRow {
        credential_row_version: current.credential_row_version.saturating_add(1),
        credential_seq: seq.unwrap_or(current.credential_seq),
        ..current
    };
    let row_key = grants::site_row_key(tx, ring).await?;
    let seal = credential_seal(&row_key, account, &sealed);
    let updated = tx
        .execute(
            "UPDATE accounts \
                SET credential_seal = $2, credential_row_version = $3, credential_seq = $4 \
              WHERE id = $1",
            &[
                &account,
                &seal.to_vec(),
                &sealed.credential_row_version,
                &seq_column(sealed.credential_seq),
            ],
        )
        .await?;
    if updated != 1 {
        return Err(CredentialError::Corrupt("account"));
    }
    Ok(())
}

/// What `sessions::check_second_factor` calls once its guarded `UPDATE` has
/// advanced `totp_last_step` to `step`.
///
/// **In the steady state this changes nothing in the sealed bytes** (the seal
/// covers whether `totp_last_step` is set, not its value), so a sign-in
/// re-seals the same state at the next version. It matters when the column goes
/// from NULL to set outside `confirm_totp`: a secret at rest but unconfirmed,
/// whose first accepted code arrives at sign-in.
///
/// `step` is checked, so a caller resealing after an `UPDATE` that did NOT take
/// effect (rowcount 0: another request won the race) is told so instead of
/// sealing a state it did not produce.
pub async fn reseal_after_totp_step(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    account: &str,
    step: i64,
) -> Result<(), CredentialError> {
    let Some(current) = read_credentials_unverified(tx, account).await? else {
        return Err(CredentialError::Corrupt("account"));
    };
    if current.totp_last_step != Some(step) {
        return Err(CredentialError::CodeRefused);
    }
    reseal_credentials(tx, ring, account, None).await
}

/// Does this account hold the operator custody? `0019`'s binding table, read
/// as a lookup.
///
/// **The binding's own seal is verified by the code that writes and reads it**
/// (stream (b)). This is a membership question, and what it feeds is a
/// REFUSAL: an account with a binding and no app code is refused everywhere but
/// the setup screen. A forged binding locks its own holder out rather than
/// letting anybody in: fail-closed.
pub async fn holds_operator_custody(
    tx: &Transaction<'_>,
    account: &str,
) -> Result<bool, CredentialError> {
    Ok(tx
        .query_opt(
            "SELECT 1 FROM operator_account_bindings WHERE account_id = $1",
            &[&account],
        )
        .await?
        .is_some())
}

/// Spend one backup code, if this is one of this account's live ones.
///
/// The guarded `UPDATE ... WHERE used_at IS NULL RETURNING` is what makes it
/// single use against a concurrent second attempt; the seal is what makes it
/// single use against whoever holds the database. Called from sign-in, inside
/// `app.session_custody`, and from nowhere else.
pub async fn spend_backup_code(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    deployment: &str,
    account: &str,
    code: &str,
) -> Result<bool, CredentialError> {
    let hash = backup_code_hash(code);
    let row = tx
        .query_opt(
            "SELECT id, account_id, COALESCE(EXTRACT(EPOCH FROM used_at)::bigint, 0), \
                    COALESCE(used_seq, 0), row_version, row_seal \
               FROM backup_codes WHERE code_hash = $1",
            &[&hash.to_vec()],
        )
        .await?;
    let Some(row) = row else { return Ok(false) };
    let id: String = row.get(0);
    let owner: String = row.get(1);
    let used_at_unix: i64 = row.get(2);
    let used_seq: i64 = row.get(3);
    let row_version: i32 = row.get(4);
    let stored_seal: Vec<u8> = row.get(5);

    // The code names its own account. A code is eighty random bits, so this is
    // not how an attacker gets here, but a code opening a session on somebody
    // else's account would be a takeover, and the check costs one comparison.
    if owner != account {
        return Ok(false);
    }

    // **The seal is recomputed at whichever version the row claims**, so an
    // ALREADY-spent code verifies as spent and is refused, not mistaken for a
    // forged one. Otherwise "you have used this code" becomes an integrity alarm,
    // and an alarm that fires on ordinary misuse gets dismissed (ADR-0055's
    // `reencrypt` note).
    let key = grants::site_row_key(tx, ring).await?;
    let expected = backup_code_seal(
        &key,
        &id,
        &owner,
        &hash,
        if used_at_unix == 0 { 0 } else { used_seq },
        row_version,
        used_at_unix,
    );
    if stored_seal != expected {
        return Err(CredentialError::Unverifiable("backup code row seal"));
    }
    if used_at_unix != 0 {
        return Ok(false);
    }

    let appended = chains::append_site(
        tx,
        ring,
        deployment,
        EntryType::BackupCodeUsed,
        &entry_metadata(
            EntryType::BackupCodeUsed,
            &[
                ("account", Json::Str(account.to_string())),
                ("code", Json::Str(id.clone())),
            ],
        ),
    )
    .await?;

    let now = now_unix();
    let seal = backup_code_seal(&key, &id, &owner, &hash, appended.seq, 2, now);
    let updated = tx
        .execute(
            "UPDATE backup_codes \
                SET used_at = to_timestamp($2::bigint), used_seq = $3, row_version = 2, \
                    row_seal = $4 \
              WHERE id = $1 AND used_at IS NULL",
            &[&id, &now, &appended.seq, &seal.to_vec()],
        )
        .await?;
    Ok(updated == 1)
}

/// The seal on one `backup_codes` row.
///
/// **`chain_seq` is zero at version 1 and the spending entry's seq at version
/// 2**: `0018` §C gives the table no `issued_seq`, since the batch of ten is
/// part of the ONE `totp_enrolled` entry. Spending carries its own entry and
/// version 2's seal names it, so a spent code cannot be un-spent by clearing
/// `used_at` (`0018` §D).
fn backup_code_seal(
    row_key: &Key32,
    id: &str,
    account: &str,
    code_hash: &[u8; 32],
    chain_seq: i64,
    row_version: i32,
    used_at_unix: i64,
) -> [u8; 32] {
    let mut map = BTreeMap::new();
    map.insert("account_id".to_string(), Json::Str(account.to_string()));
    map.insert("code_hash".to_string(), Json::Str(hex(code_hash)));
    map.insert(
        "used_at_unix".to_string(),
        Json::Str(used_at_unix.to_string()),
    );
    authority::row_seal(
        row_key,
        &RowFacts {
            table: "backup_codes",
            row_id: id,
            chain_seq,
            row_version,
            row_state: &Json::Obj(map).to_canonical_bytes(),
        },
    )
}

/// Everything one `password_reset_tokens` row's seal covers.
///
/// **A struct, not nine arguments**, as `authority::RowFacts` and
/// `sessions::RevocationFacts`: same-typed positional values can be passed out
/// of order unnoticed, and a seal that disagrees reads as tampering.
pub struct ResetTokenFacts<'a> {
    pub id: &'a str,
    pub account_id: &'a str,
    pub token_hash: &'a [u8; 32],
    pub source: &'a str,
    pub issued_seq: i64,
    pub expires_at_unix: i64,
    pub row_version: i32,
    /// Zero until the token is spent, which is what makes a cleared `spent_at`
    /// an unverifiable row rather than a re-openable one (`0018` §D).
    pub spent_at_unix: i64,
}

/// The seal on one `password_reset_tokens` row. `issued_seq` is a real column
/// here, so the seal names it at both versions and `spent_at` is what moves.
fn reset_token_seal(row_key: &Key32, facts: &ResetTokenFacts<'_>) -> [u8; 32] {
    let mut map = BTreeMap::new();
    map.insert(
        "account_id".to_string(),
        Json::Str(facts.account_id.to_string()),
    );
    map.insert(
        "expires_at_unix".to_string(),
        Json::Str(facts.expires_at_unix.to_string()),
    );
    map.insert("source".to_string(), Json::Str(facts.source.to_string()));
    map.insert(
        "spent_at_unix".to_string(),
        Json::Str(facts.spent_at_unix.to_string()),
    );
    map.insert("token_hash".to_string(), Json::Str(hex(facts.token_hash)));
    authority::row_seal(
        row_key,
        &RowFacts {
            table: "password_reset_tokens",
            row_id: facts.id,
            chain_seq: facts.issued_seq,
            row_version: facts.row_version,
            row_state: &Json::Obj(map).to_canonical_bytes(),
        },
    )
}

// ---------------------------------------------------------------------------
// The store
// ---------------------------------------------------------------------------

/// What every credential act needs, carried together as `SessionStore` does:
/// each field is a control, and one value means no path can quietly omit one.
pub struct CredentialStore {
    pool: Pool,
    ring: Arc<KeyRing>,
    deployment: String,
    reset_lifetime: Duration,
    /// ADR-0085: where reset links point. `None` writes no reset mail.
    mail: Option<Arc<crate::mail::Mail>>,
}

/// Whether this deployment's first operator has finished setting up.
///
/// ADR-0056 decision 1. `GET /setup/state` answers `as_str()` and nothing
/// else, so a client reads one word and never parses a document.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SetupState {
    /// The first operator has no stored credential yet. The client shows the
    /// setup flow and nothing else (decision 2).
    Pending,
    /// Setup is finished, or there is nothing to set up. For ever after.
    Done,
}

impl SetupState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Done => "done",
        }
    }
}

/// How long [`CredentialStore::setup_state`] may answer from memory.
///
/// Five seconds, ADR-0056 decision 1's number: a burst of page loads is one
/// query, and a second browser watching a setup sees it finish without a
/// reload.
pub const SETUP_STATE_CACHE: Duration = Duration::from_secs(5);

/// The remembered answer, **per process and not per store**.
///
/// ADR-0056 decision 1 calls the bit a fact about the deployment. The acts that
/// can move it, `operators::bootstrap_first_operator` and
/// `operators::adopt_first_operator_from_install`, run at startup against an
/// `OperatorStore` holding no `CredentialStore`, so a per-store cache would be
/// unreachable to them and a browser at the door right after first start would
/// be told the wrong thing. A static is what both can reach.
///
/// **Keyed by deployment id.** One process serves one deployment in the
/// product, but `cargo test` drives several databases side by side; an unkeyed
/// slot would answer one deployment's question with another's fact.
///
/// Two locks, not interchangeable:
///
/// * `answers` is a `std::sync::Mutex` because nothing is awaited while it is
///   held, so it cannot make one request wait on another's database round trip.
///   A poisoned lock means no cached answer; the query is the truth.
/// * `refresh` is a `tokio::sync::Mutex` held ACROSS the query, which is its
///   point: see [`CredentialStore::setup_state`].
#[derive(Default)]
struct SetupStateCache {
    answers: std::sync::Mutex<HashMap<String, Slot>>,
    /// How many times the query has actually run, per deployment. See
    /// [`setup_state_queries`].
    queries: std::sync::Mutex<HashMap<String, u64>>,
    /// The single-flight gate: one refresh in flight at a time. It bounds
    /// concurrent unauthenticated callers, and a gate per deployment would be a map
    /// they could grow.
    refresh: tokio::sync::Mutex<()>,
}

/// One deployment's slot: what is remembered, and **which generation of the
/// fact it is remembered from**.
/// The generation closes a race: a reader queries, the act that flips the bit
/// commits and calls [`forget_setup_state`], and only then does the reader store
/// what it read, putting `pending` back over a finished setup for the whole
/// [`SETUP_STATE_CACHE`] and sending the browser that just finished back to step
/// one. Forgetting bumps the generation; a put carries the generation its query
/// was issued under and is dropped if stale. The counter only moves forward,
/// under the lock the answer is stored under.
#[derive(Default, Clone, Copy)]
struct Slot {
    generation: u64,
    answer: Option<(std::time::Instant, SetupState)>,
}

/// The one cache, made on first use.
static SETUP_STATE_CACHE_CELL: OnceLock<SetupStateCache> = OnceLock::new();

fn setup_state_cache() -> &'static SetupStateCache {
    SETUP_STATE_CACHE_CELL.get_or_init(SetupStateCache::default)
}

/// **Forget this deployment's remembered setup state**, because the act that
/// changes it has just committed.
///
/// Called by [`CredentialStore::redeem_setup`], the act that finishes setup, and
/// by the two startup acts in `operators.rs` that create the operator the bit is
/// about. A missed call is wrong for at most [`SETUP_STATE_CACHE`]; a needless
/// one costs a query.
///
/// **It bumps the generation as well as dropping the answer**, so a query
/// already in flight cannot store its stale reading afterwards ([`Slot`]).
pub fn forget_setup_state(deployment: &str) {
    if let Ok(mut held) = setup_state_cache().answers.lock() {
        let slot = held.entry(deployment.to_string()).or_default();
        slot.generation = slot.generation.wrapping_add(1);
        slot.answer = None;
    }
}

/// How many times the setup-state query has actually run for one deployment.
///
/// **It exists so the single-flight claim can be measured**, more reliably than
/// a statistics view PostgreSQL updates asynchronously. Per deployment, like the
/// cache, so a binary driving several databases does not measure its
/// neighbours.
pub fn setup_state_queries(deployment: &str) -> u64 {
    setup_state_cache()
        .queries
        .lock()
        .ok()
        .and_then(|held| held.get(deployment).copied())
        .unwrap_or(0)
}

impl SetupStateCache {
    fn get(&self, deployment: &str) -> Option<SetupState> {
        let held = self.answers.lock().ok()?;
        let (taken_at, state) = held.get(deployment)?.answer?;
        (taken_at.elapsed() < SETUP_STATE_CACHE).then_some(state)
    }

    /// The generation a reader must carry from **before** its query to the put
    /// after it. Asking creates the slot, so a [`forget_setup_state`] arriving while
    /// the query runs has something to bump.
    fn generation(&self, deployment: &str) -> u64 {
        match self.answers.lock() {
            Ok(mut held) => held.entry(deployment.to_string()).or_default().generation,
            // A poisoned lock is no cache: `put_if_current` cannot take it either, so
            // every caller queries.
            Err(_) => 0,
        }
    }

    /// Remember this answer **only if the fact has not moved since its query was
    /// issued**. `false` means it was dropped (the forget/put race closing).
    fn put_if_current(&self, deployment: &str, state: SetupState, generation: u64) -> bool {
        let Ok(mut held) = self.answers.lock() else {
            return false;
        };
        let slot = held.entry(deployment.to_string()).or_default();
        if slot.generation != generation {
            return false;
        }
        slot.answer = Some((std::time::Instant::now(), state));
        true
    }

    fn count_query(&self, deployment: &str) {
        if let Ok(mut held) = self.queries.lock() {
            *held.entry(deployment.to_string()).or_insert(0) += 1;
        }
    }
}

/// What enrolling an app code hands back, **once**.
pub struct TotpEnrolment {
    pub otpauth_uri: String,
    pub secret_base32: String,
}

impl core::fmt::Debug for TotpEnrolment {
    /// The secret is not printed, by the rule `secret.rs` exists for and that
    /// `sessions::SignedIn` and `operators::Invitation` already follow.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TotpEnrolment")
            .field("otpauth_uri", &"<not printed>")
            .field("secret_base32", &"<not printed>")
            .finish()
    }
}

impl CredentialStore {
    pub fn new(pool: Pool, ring: Arc<KeyRing>, deployment: String) -> Self {
        Self::with_reset_lifetime(pool, ring, deployment, RESET_TOKEN_LIFETIME)
    }

    /// As [`CredentialStore::new`], with a reset-token lifetime other than
    /// [`RESET_TOKEN_LIFETIME`].
    ///
    /// **A property of the store, not a constant read at the point of use**, as
    /// `SessionStore::with_lifetime` does for sessions: otherwise the only way to
    /// observe an expiry is to move `expires_at` in SQL, which breaks the row seal,
    /// so the test would prove the seal and never the expiry.
    /// `tests/credentials.rs` drives both.
    pub fn with_reset_lifetime(
        pool: Pool,
        ring: Arc<KeyRing>,
        deployment: String,
        reset_lifetime: Duration,
    ) -> Self {
        Self {
            pool,
            ring,
            deployment,
            reset_lifetime,
            mail: None,
        }
    }

    /// Write a reset mail with every reset token issued to an account whose sign-in is an
    /// email address (ADR-0055 decision 7, ADR-0085). Without this, or without
    /// `FATHOM_PUBLIC_URL`, the token is drawn and stored and no mail is written, as before.
    pub fn with_mail(mut self, mail: Arc<crate::mail::Mail>) -> Self {
        self.mail = Some(mail);
        self
    }

    pub fn pool(&self) -> &Pool {
        &self.pool
    }

    pub fn deployment(&self) -> &str {
        &self.deployment
    }

    /// The account a credential act is about: **the session's own, always.**
    ///
    /// An operator session has no account of its own (an operator principal is
    /// unrepresentable in a membership, §2, `0004`), so it is refused rather than
    /// given somebody's credential to change.
    fn acting_account(&self, session: &VerifiedSession) -> Result<String, CredentialError> {
        if session.kind() != PrincipalKind::Account {
            return Err(CredentialError::NotAnAccountSession);
        }
        Ok(session.principal_id())
    }

    /// Refuse a session that is mid-setup: the account holds the operator
    /// custody and has no confirmed app code yet.
    /// Such a session is accepted ONLY on `/credentials/*` routes; every other
    /// signed route refuses it with a typed `TotpRequired`
    /// (`sessions::verify_request`). This is the check the `/credentials/` routes
    /// that are NOT part of finishing setup make for themselves.
    async fn refuse_a_setup_session(
        &self,
        tx: &Transaction<'_>,
        account: &str,
        row: &CredentialRow,
    ) -> Result<(), CredentialError> {
        if row.totp_confirmed() {
            return Ok(());
        }
        if holds_operator_custody_here(tx, account).await? {
            return Err(CredentialError::TotpRequired);
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // POST /credentials/password
    // -----------------------------------------------------------------------

    /// The current password, once set, else `fresh_evidence_verified` (decision 3).
    /// Ends this account's other sessions and its operator plane's, in this transaction.
    pub async fn set_password(
        &self,
        session: &VerifiedSession,
        current_password: &str,
        new_password: &str,
        fresh_evidence_verified: bool,
    ) -> Result<(), CredentialError> {
        let account = self.acting_account(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_credential_custody(&tx, &account).await?;

        let Some(row) = read_credentials(&tx, &self.ring, &account).await? else {
            return Err(CredentialError::Corrupt("account"));
        };
        check_password(new_password, &row.address)?;
        match row.password_hash.as_deref() {
            Some(stored) => {
                if !verify_password_blocking(stored, current_password).await {
                    return Err(CredentialError::CurrentPasswordRefused);
                }
            }
            None if !fresh_evidence_verified => {
                return Err(CredentialError::CurrentPasswordRefused);
            }
            None => {}
        }
        let hash = hash_password_blocking(new_password).await?;

        let appended = chains::append_site(
            &tx,
            &self.ring,
            &self.deployment,
            EntryType::PasswordSet,
            &entry_metadata(
                EntryType::PasswordSet,
                &[
                    ("account", Json::Str(account.clone())),
                    ("was_reset", Json::Bool(false)),
                ],
            ),
        )
        .await?;

        // `0025`: the hash and the seal over it, in one statement.
        let mut next = row.clone();
        next.password_hash = Some(hash.clone());
        let row_key = grants::site_row_key(&tx, &self.ring).await?;
        let seal = next_seal(&row_key, &account, &mut next, Some(appended.seq));
        tx.execute(
            "UPDATE accounts \
                SET password_hash = $2, credential_seal = $3, credential_row_version = $4, \
                    credential_seq = $5 \
              WHERE id = $1",
            &[
                &account,
                &hash,
                &seal,
                &next.credential_row_version,
                &seq_column(next.credential_seq),
            ],
        )
        .await?;

        end_other_sessions_after_credential_change(
            &tx,
            &self.ring,
            &self.deployment,
            &account,
            session.id(),
        )
        .await?;

        // Not for a first password: that is part of setting the account up.
        if row.password_hash.is_some() {
            notices::credential_changed(&tx, &self.ring, &account, CredentialChange::Password)
                .await;
        }

        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // GET and POST /credentials/name
    // -----------------------------------------------------------------------

    /// The session's own account's name, as others see it.
    pub async fn display_name(&self, session: &VerifiedSession) -> Result<String, CredentialError> {
        let account = self.acting_account(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_credential_custody(&tx, &account).await?;
        let row = tx
            .query_opt(
                "SELECT display_name FROM accounts WHERE id = $1",
                &[&account],
            )
            .await?
            .ok_or(CredentialError::Corrupt("account"))?;
        let name: String = row.get(0);
        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(name)
    }

    /// Change the session's own account's name. Trimmed; refused when empty,
    /// longer than [`NAME_MAX`] characters, or holding a control character.
    /// Filed on the site chain as `account_renamed`, with the account and not
    /// the name (`0049`). Returns the name as stored.
    pub async fn set_display_name(
        &self,
        session: &VerifiedSession,
        name: &str,
    ) -> Result<String, CredentialError> {
        let account = self.acting_account(session)?;
        let name = checked_name(name)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_credential_custody(&tx, &account).await?;

        let Some(row) = read_credentials(&tx, &self.ring, &account).await? else {
            return Err(CredentialError::Corrupt("account"));
        };
        self.refuse_a_setup_session(&tx, &account, &row).await?;

        chains::append_site(
            &tx,
            &self.ring,
            &self.deployment,
            EntryType::AccountRenamed,
            &entry_metadata(
                EntryType::AccountRenamed,
                &[("account", Json::Str(account.clone()))],
            ),
        )
        .await?;
        let updated = tx
            .execute(
                "UPDATE accounts SET display_name = $2 WHERE id = $1",
                &[&account, &name],
            )
            .await?;
        if updated != 1 {
            return Err(CredentialError::Corrupt("account"));
        }

        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(name)
    }

    // -----------------------------------------------------------------------
    // POST /credentials/totp/enrol
    // -----------------------------------------------------------------------

    /// Draw a fresh app-code secret into the PENDING slot only — replacing a
    /// CONFIRMED one needs the current password and a current code (decision 3).
    pub async fn enrol_totp(
        &self,
        session: &VerifiedSession,
        current_password: &str,
        verification_code: &str,
    ) -> Result<TotpEnrolment, CredentialError> {
        let account = self.acting_account(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_credential_custody(&tx, &account).await?;

        let Some(row) = read_credentials(&tx, &self.ring, &account).await? else {
            return Err(CredentialError::Corrupt("account"));
        };
        if row.totp_confirmed() {
            if let Some(stored) = row.password_hash.as_deref() {
                if !verify_password_blocking(stored, current_password).await {
                    return Err(CredentialError::CurrentPasswordRefused);
                }
            }
            let key = totp_key_for(&tx, &self.ring).await?;
            let live_secret = row
                .totp_secret(&key, &self.deployment, &account)?
                .ok_or(CredentialError::NoTotpEnrolled)?;
            if verify_totp(
                &live_secret,
                verification_code,
                now_unix(),
                row.totp_last_step,
            )
            .is_none()
            {
                return Err(CredentialError::CodeRefused);
            }
        }

        let mut secret = [0u8; TOTP_SECRET_LEN];
        getrandom::fill(&mut secret).map_err(|_| CredentialError::Corrupt("random source"))?;

        let key = totp_key_for(&tx, &self.ring).await?;
        let nonce = crypto::random_nonce()?;
        let aad = totp_pending_aad(&self.deployment, &account, CHAIN_KEY_EPOCH);
        let ciphertext = crypto::seal(&key, &nonce, &secret, &aad)?;

        // An explicit instant, not `now()`: the seal covers it, and a
        // database-chosen value would have to be read back first.
        let enrolled_at = now_unix();
        let mut next = row.clone();
        next.totp_pending_secret_ct = Some(ciphertext.clone());
        next.totp_pending_secret_nonce = Some(nonce.to_vec());
        next.totp_pending_secret_key_epoch = Some(CHAIN_KEY_EPOCH);
        next.totp_pending_enrolled_at_unix = enrolled_at;
        let row_key = grants::site_row_key(&tx, &self.ring).await?;
        let seal = next_seal(&row_key, &account, &mut next, None);
        tx.execute(
            "UPDATE accounts \
                SET totp_pending_secret_ct = $2, totp_pending_secret_nonce = $3, \
                    totp_pending_secret_key_epoch = $4, \
                    totp_pending_enrolled_at = to_timestamp($5::bigint), \
                    credential_seal = $6, credential_row_version = $7, credential_seq = $8 \
              WHERE id = $1",
            &[
                &account,
                &ciphertext,
                &nonce.to_vec(),
                &CHAIN_KEY_EPOCH,
                &enrolled_at,
                &seal,
                &next.credential_row_version,
                &seq_column(next.credential_seq),
            ],
        )
        .await?;

        leave_custody(&tx).await?;
        tx.commit().await?;

        Ok(TotpEnrolment {
            otpauth_uri: otpauth_uri(&self.deployment, &row.address, &secret),
            secret_base32: base32_encode(&secret),
        })
    }

    // -----------------------------------------------------------------------
    // POST /credentials/totp/confirm
    // -----------------------------------------------------------------------

    /// Proves the code against the PENDING secret, swaps it into the live
    /// columns, and ends this account's other sessions, all in this transaction.
    pub async fn confirm_totp(
        &self,
        session: &VerifiedSession,
        code: &str,
    ) -> Result<Vec<String>, CredentialError> {
        let account = self.acting_account(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_credential_custody(&tx, &account).await?;

        let Some(row) = read_credentials(&tx, &self.ring, &account).await? else {
            return Err(CredentialError::Corrupt("account"));
        };
        let key = totp_key_for(&tx, &self.ring).await?;
        let Some(pending_secret) = row.totp_pending_secret(&key, &self.deployment, &account)?
        else {
            // Nothing pending: never drawn, or already swapped in and cleared;
            // `totp_confirmed()` tells the two apart.
            return Err(if row.totp_confirmed() {
                CredentialError::TotpAlreadyEnrolled
            } else {
                CredentialError::NoTotpEnrolled
            });
        };
        let Some(step) = verify_totp(&pending_secret, code, now_unix(), None) else {
            return Err(CredentialError::CodeRefused);
        };

        let appended = chains::append_site(
            &tx,
            &self.ring,
            &self.deployment,
            EntryType::TotpEnrolled,
            &entry_metadata(
                EntryType::TotpEnrolled,
                &[
                    ("account", Json::Str(account.clone())),
                    ("backup_codes", Json::Str(BACKUP_CODE_COUNT.to_string())),
                ],
            ),
        )
        .await?;

        // The advance IS the guard: a racing confirm's row lock serialises
        // it, and the loser gets rowcount 0, which is `CodeRefused`.
        let row_key = grants::site_row_key(&tx, &self.ring).await?;
        // Re-sealed, not copied: the pending ciphertext is bound to a
        // different AAD than the live column's, so it would not open there.
        let live_nonce = crypto::random_nonce()?;
        let live_aad = totp_aad(
            &self.deployment,
            &account,
            row.totp_pending_secret_key_epoch.unwrap_or(CHAIN_KEY_EPOCH),
        );
        let live_ciphertext = crypto::seal(&key, &live_nonce, &pending_secret, &live_aad)?;
        let mut next = row.clone();
        next.totp_secret_ct = Some(live_ciphertext);
        next.totp_secret_nonce = Some(live_nonce.to_vec());
        next.totp_secret_key_epoch = next.totp_pending_secret_key_epoch.take();
        next.totp_pending_secret_ct = None;
        next.totp_pending_secret_nonce = None;
        next.totp_enrolled = true;
        next.totp_enrolled_at_unix = next.totp_pending_enrolled_at_unix;
        next.totp_pending_enrolled_at_unix = 0;
        next.totp_last_step = Some(step);
        let seal = next_seal(&row_key, &account, &mut next, Some(appended.seq));
        let advanced = tx
            .execute(
                "UPDATE accounts \
                    SET totp_secret_ct = $2, totp_secret_nonce = $3, \
                        totp_secret_key_epoch = $4, totp_enrolled_at = to_timestamp($5::bigint), \
                        totp_last_step = $6, totp_pending_secret_ct = NULL, \
                        totp_pending_secret_nonce = NULL, totp_pending_secret_key_epoch = NULL, \
                        totp_pending_enrolled_at = NULL, credential_seal = $7, \
                        credential_row_version = $8, credential_seq = $9 \
                  WHERE id = $1 AND totp_pending_secret_ct IS NOT NULL",
                &[
                    &account,
                    &next.totp_secret_ct,
                    &next.totp_secret_nonce,
                    &next.totp_secret_key_epoch,
                    &next.totp_enrolled_at_unix,
                    &step,
                    &seal,
                    &next.credential_row_version,
                    &seq_column(next.credential_seq),
                ],
            )
            .await?;
        if advanced != 1 {
            return Err(CredentialError::CodeRefused);
        }

        let mut codes = Vec::with_capacity(BACKUP_CODE_COUNT);
        for _ in 0..BACKUP_CODE_COUNT {
            let code = new_backup_code()?;
            let hash = backup_code_hash(&code);
            let id = ids::new_ulid().to_string();
            let seal = backup_code_seal(&row_key, &id, &account, &hash, 0, 1, 0);
            tx.execute(
                "INSERT INTO backup_codes (id, account_id, code_hash, row_version, row_seal) \
                 VALUES ($1, $2, $3, 1, $4)",
                &[&id, &account, &hash.to_vec(), &seal.to_vec()],
            )
            .await?;
            codes.push(code);
        }

        end_other_sessions_after_credential_change(
            &tx,
            &self.ring,
            &self.deployment,
            &account,
            session.id(),
        )
        .await?;

        let first = !row.totp_confirmed();
        notices::credential_changed(&tx, &self.ring, &account, CredentialChange::App { first })
            .await;

        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(codes)
    }

    // -----------------------------------------------------------------------
    // GET /credentials/status
    // -----------------------------------------------------------------------

    /// Does this session's account have a confirmed authenticator? ADR-0057
    /// decision 3: the smallest read for the account screen: one column, no
    /// secret, no key material.
    pub async fn totp_confirmed(&self, session: &VerifiedSession) -> Result<bool, CredentialError> {
        let account = self.acting_account(session)?;
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_credential_custody(&tx, &account).await?;
        let confirmed = read_credentials(&tx, &self.ring, &account)
            .await?
            .map(|row| row.totp_confirmed())
            .unwrap_or(false);
        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(confirmed)
    }

    // -----------------------------------------------------------------------
    // POST /credentials/key
    // -----------------------------------------------------------------------

    /// Register the long-term key this browser will sign grants with.
    ///
    /// A password sign-in yields a session with no long-term key behind it, and
    /// grant signing needs one, so the CLIENT registers a per-browser key here (into
    /// `account_keys`, `key_source 'software'`), in the shape
    /// `operators::redeem_account_enrolment` uses at an invitation.
    ///
    /// **Two departures from the contract's wording.**
    ///
    /// 1. **The entry type is `authenticator_registered`, not
    ///    `account_key_enrolled`.** `0018`'s `chain_entries_type_belongs_to_kind`
    ///    CHECK (a shipped migration, under the checksum gate) files
    ///    `account_key_enrolled` on an ORGANISATION chain only, and a password-only
    ///    account may belong to no organisation yet. `authenticator_registered` is
    ///    the SITE-chain type for this act and
    ///    `grants::enrol_software_key_at_invitation` already writes it, so this
    ///    route reuses that function.
    /// 2. **Allowed at `A0T` and `A1`, read as "not while the seat is in
    ///    setup".** A session whose account holds the operator custody and has no
    ///    confirmed app code may not register a long-term key: the second factor
    ///    must exist before a key that outlives the session.
    ///
    /// **Any live key is accepted afterwards** (`grants::verify_by_any_live_key`):
    /// an account with a key in each of two browsers can sign in and sign grants
    /// from either.
    ///
    /// **At most [`LIVE_ACCOUNT_KEYS_MAX`] are live at once**, so one session cannot
    /// grow the sealed audit and per-sign-in verification work without bound. The
    /// eleventh registration retires the oldest, sealed, rather than refusing the
    /// new browser.
    pub async fn register_key(
        &self,
        session: &VerifiedSession,
        public_key: &[u8],
    ) -> Result<String, CredentialError> {
        let account = self.acting_account(session)?;
        if public_key.len() != authority::PUBLIC_KEY_LEN || public_key[0] != 4 {
            return Err(CredentialError::Malformed("public key"));
        }

        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_credential_custody(&tx, &account).await?;

        let Some(row) = read_credentials(&tx, &self.ring, &account).await? else {
            return Err(CredentialError::Corrupt("account"));
        };
        self.refuse_a_setup_session(&tx, &account, &row).await?;

        // **The cap, before the enrolment.** `grants::retire_oldest_over_cap` retires
        // whatever is over [`LIVE_ACCOUNT_KEYS_MAX`], oldest first, each row re-sealed
        // at its next version, so the eleventh browser costs the first its key
        // instead of costing every later sign-in a verification.
        grants::retire_oldest_over_cap(
            &tx,
            &self.ring,
            &account,
            LIVE_ACCOUNT_KEYS_MAX,
            now_unix(),
        )
        .await?;

        let key = grants::enrol_software_key_at_invitation(
            &tx,
            &self.ring,
            &self.deployment,
            &account,
            public_key,
        )
        .await?;

        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(key.id)
    }

    // -----------------------------------------------------------------------
    // POST /credentials/reset
    // -----------------------------------------------------------------------

    /// *"Forgot my password."* **Always 200, for every address.**
    ///
    /// ADR-0055 decision 7 and OWASP ASVS 5.0.0 6.3.8: *"the same answer and timing
    /// for every address"*, and *"no account enumeration through messages, codes or
    /// timing."*
    ///
    /// **What is closed and what is not, as narrowly as
    /// `SessionError::SignInRefused` states its own version.** Closed: the ANSWER.
    /// Status, headers and body are identical for an address that belongs to an
    /// account and one that belongs to nobody (`tests/credentials.rs` asserts it
    /// over the wire). **Narrowed, not closed**: the timing. Both branches draw the
    /// token, hash it, derive the site row key and compute a token seal, but the
    /// found branch also appends a sealed entry and inserts two rows, which the
    /// other cannot mirror without writing rows for an address that belongs to
    /// nobody. [`CredentialStore::issue_reset_token`] carries the argument.
    /// **Nothing in this file claims this function is constant time.** The route
    /// (`api.rs`, `request_reset_handler`) therefore answers before it calls this,
    /// so a caller cannot time the difference.
    ///
    /// **The token is not returned**: it goes only into the mail to the address of record
    /// (ADR-0085). Returning it would make "forgot my password" a reset for anybody who
    /// knows an address.
    pub async fn request_reset(&self, address: &str, source: &str) -> Result<(), CredentialError> {
        self.issue_reset_token(address, source).await?;
        Ok(())
    }

    /// [`CredentialStore::request_reset`]'s whole body, handing back the token it
    /// drew, or `None` when the address belongs to no live account.
    ///
    /// **This is where the mailed link's token comes from.** The mail is written here, in
    /// the same transaction; the route still discards what this answers.
    ///
    /// `pub` rather than `#[cfg(test)]` deliberately: a `cfg(test)`-only function
    /// is a second code path, and the test must drive the one the route does.
    pub async fn issue_reset_token(
        &self,
        address: &str,
        source: &str,
    ) -> Result<Option<Vec<u8>>, CredentialError> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_reset_custody(&tx).await?;

        // Drawn whether or not an account is found, so the work either side of the
        // branch is as close to equal as this build makes it.
        let mut token = [0u8; RESET_TOKEN_LEN];
        getrandom::fill(&mut token).map_err(|_| CredentialError::Corrupt("random source"))?;
        let hash = reset_token_hash(&token);
        let source: String = source.chars().take(128).collect();

        let found = tx
            .query_opt(
                // The system account (`0074`) holds no password, so its address takes
                // the unknown branch: same answer, and no token row it would refuse.
                // A reset only replaces a password beside a confirmed app code (ADR-0055 d7,
                // ADR-0085 "Keeps"): with no code, or no password to replace, the mailed link
                // would be a way in by itself, so such an account takes the unknown branch.
                "SELECT id FROM accounts WHERE email = $1 AND disabled_at IS NULL \
                   AND id <> fathom_system_account_id() \
                   AND password_hash IS NOT NULL AND totp_last_step IS NOT NULL",
                &[&address],
            )
            .await?;
        let mut issued = None;

        // **Both branches derive the key and compute the seal.** Decision 7 asks for
        // *"the same answer and timing for every address"* and ASVS 5.0.0 6.3.8
        // forbids enumeration *"through messages, codes or timing"*. Before this, an
        // unknown address did one `SELECT` and a measurement over HTTP separated the
        // branches by about 60%.
        //
        // `site_row_key` (a round trip and a key derivation) and the seal (the MAC)
        // are the same work on same-shaped values either way; the id is drawn so the
        // seal is over a string of the same length.
        //
        // **What is still not equal.** The found branch appends a sealed entry and
        // inserts a row: the chain's advisory lock, its tip read and two INSERTs.
        // Mirroring those means either writing rows for an address that belongs to
        // nobody (the audit amplifier `0014` §B exists against) or taking the site
        // chain's writer lock on an unauthenticated route, trading a timing signal for
        // a contention one. **Nothing here claims this route is constant time.**
        // Closing the rest needs decision 7's mail path, where the whole act moves off
        // the request.
        let row_key = grants::site_row_key(&tx, &self.ring).await?;
        let id = ids::new_ulid().to_string();
        let expires = now_unix() + self.reset_lifetime.as_secs() as i64;

        // The mail this will queue, if any, and its place in the day's count, taken in the
        // transaction that queues it: a request that ends without a mail spends nothing. Over
        // the limit there is no token either, so the newest link already mailed keeps working.
        let link = self
            .mail
            .as_ref()
            .and_then(|m| m.reset_link(&token))
            .filter(|_| crate::mail::message::plausible_address(address));
        let found: Option<String> = found.map(|r| r.get(0));
        if let (Some(account), Some(_)) = (&found, &link) {
            if !count_a_reset_mail(&tx, account).await? {
                tracing::info!("a reset mail was not sent: its address has had the day's limit");
                return Ok(None);
            }
        }

        if let Some(account) = found {
            let appended = chains::append_site(
                &tx,
                &self.ring,
                &self.deployment,
                EntryType::ResetRequested,
                &entry_metadata(
                    EntryType::ResetRequested,
                    &[
                        ("account", Json::Str(account.clone())),
                        ("source", Json::Str(source.clone())),
                    ],
                ),
            )
            .await?;

            let seal = reset_token_seal(
                &row_key,
                &ResetTokenFacts {
                    id: &id,
                    account_id: &account,
                    token_hash: &hash,
                    source: &source,
                    issued_seq: appended.seq,
                    expires_at_unix: expires,
                    row_version: 1,
                    spent_at_unix: 0,
                },
            );
            tx.execute(
                "INSERT INTO password_reset_tokens \
                     (id, account_id, token_hash, source, issued_seq, expires_at, row_version, \
                      row_seal) \
                 VALUES ($1, $2, $3, $4, $5, to_timestamp($6::bigint), 1, $7)",
                &[
                    &id,
                    &account,
                    &hash.to_vec(),
                    &source,
                    &appended.seq,
                    &expires,
                    &seal.to_vec(),
                ],
            )
            .await?;

            // ADR-0085: the mail goes to the address of record, which is the address that
            // matched, and is written in this transaction so it exists exactly when the token
            // does. A sign-in name that is not an address (a Steward-invited person's) gets no
            // mail; they ask a Steward, as before. The worker sends it later, so the request
            // does not wait on the relay.
            if let Some(link) = &link {
                let draft = crate::mail::reset_draft(
                    address,
                    link,
                    expires,
                    (self.reset_lifetime.as_secs() / 3600).max(1) as i64,
                );
                crate::mail::outbox::enqueue(&tx, &self.ring, &draft)
                    .await
                    .map_err(|_| CredentialError::Corrupt("reset mail"))?;
            }
            issued = Some(token.to_vec());
        } else {
            // The other half of the equalisation: the same round trips, key and seal, over
            // an account id this deployment does not have.
            //
            // The tip read is `chains::append`'s first query, spelled here rather than
            // called, because what is mirrored is its COST, not its effect. **Its advisory
            // lock is deliberately not mirrored**: taking the site chain's writer lock on
            // an unauthenticated route would let a caller who knows no address serialise
            // every sign-in in the deployment, worse than the milliseconds it buys back.
            let _ = tx
                .query_opt(
                    "SELECT seq, seal FROM chain_entries \
                      WHERE chain_kind = 'site' AND chain_id = $1 ORDER BY seq DESC LIMIT 1",
                    &[&self.deployment],
                )
                .await?;
            let _ = reset_token_seal(
                &row_key,
                &ResetTokenFacts {
                    id: &id,
                    account_id: &id,
                    token_hash: &hash,
                    source: &source,
                    issued_seq: 1,
                    expires_at_unix: expires,
                    row_version: 1,
                    spent_at_unix: 0,
                },
            );

            // And the chain entry's cryptography, the largest single cost in the other
            // branch: canonical metadata, an AEAD, a content hash and a seal. **This is a
            // COST mirror**, deliberately not a second implementation of `chains::append`'s
            // seal (which would drift); it costs what `chains::append_locked` costs with
            // the INSERT taken out.
            let metadata = entry_metadata(
                EntryType::ResetRequested,
                &[
                    ("account", Json::Str(id.clone())),
                    ("source", Json::Str(source.clone())),
                ],
            );
            let nonce = crypto::random_nonce()?;
            // No label on the additional data: a label names a USE, and these bytes are
            // never stored or opened, so `LABELS` stays the four this module writes with.
            let sealed = crypto::seal(&row_key, &nonce, &metadata, b"")?;
            let mut content = Vec::with_capacity(sealed.len() + 64);
            crypto::lp(&mut content, &sealed);
            crypto::lp(&mut content, &nonce);
            let digest: [u8; 32] = Sha256::digest(&content).into();
            let _ = crypto::mac(row_key.expose(), &digest);
        }

        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(issued)
    }

    // -----------------------------------------------------------------------
    // POST /credentials/reset/redeem
    // -----------------------------------------------------------------------

    /// Spend a reset token and set a new password.
    ///
    /// ADR-0055 decision 7, point by point:
    ///
    /// * **single use**: the guarded `UPDATE ... WHERE spent_at IS NULL` holds
    ///   against a concurrent second attempt, and the seal against whoever holds
    ///   the database. A wrong password on a live token still spends it; it is not
    ///   a second chance.
    /// * **24 hours**: `expires_at`, checked here.
    /// * **it never skips the app code**: this sets `password_hash` and touches no
    ///   TOTP column, so the next sign-in still asks for a code.
    /// * **it does not restore the operator custody by itself**: when the account
    ///   holds a binding, `operator_key_hold_until` is set twenty-four hours out
    ///   and operator key registration refuses while it is in the future. *"A
    ///   colleague who controls the mail server cannot reset their way into a
    ///   second seat."*
    /// * **every other session of the account ends**, below, each with a sealed
    ///   `account_signed_out` entry and a `session_revocations` row, so a restore
    ///   cannot quietly put one back.
    pub async fn redeem_reset(
        &self,
        token: &[u8],
        new_password: &str,
    ) -> Result<(), CredentialError> {
        let hash = reset_token_hash(token);
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        enter_reset_custody(&tx).await?;
        // `sessions` and `session_revocations` are `app.session_custody`'s (`0013` §E,
        // `0014` §D) and ending this account's other sessions is part of this act, so
        // this transaction holds both capabilities and drops them together.
        tx.execute("SELECT set_config('app.session_custody', 'yes', true)", &[])
            .await?;

        let row = tx
            .query_opt(
                "SELECT id, account_id, source, issued_seq, \
                        EXTRACT(EPOCH FROM expires_at)::bigint, \
                        COALESCE(EXTRACT(EPOCH FROM spent_at)::bigint, 0), row_version, row_seal \
                   FROM password_reset_tokens WHERE token_hash = $1",
                &[&hash.to_vec()],
            )
            .await?;
        let Some(row) = row else {
            return Err(CredentialError::TokenRefused);
        };
        let id: String = row.get(0);
        let account: String = row.get(1);
        let source: String = row.get(2);
        let issued_seq: i64 = row.get(3);
        let expires_at_unix: i64 = row.get(4);
        let spent_at_unix: i64 = row.get(5);
        let row_version: i32 = row.get(6);
        let stored_seal: Vec<u8> = row.get(7);

        // The seal, before anything else about the row is believed. A token whose
        // `spent_at` was cleared to re-open it fails here, making a guarded flag as
        // strong as a delete (`0015` §E, `0018` §D).
        let row_key = grants::site_row_key(&tx, &self.ring).await?;
        let facts = ResetTokenFacts {
            id: &id,
            account_id: &account,
            token_hash: &hash,
            source: &source,
            issued_seq,
            expires_at_unix,
            row_version,
            spent_at_unix,
        };
        let expected = reset_token_seal(&row_key, &facts);
        if stored_seal != expected {
            return Err(CredentialError::Unverifiable("reset token row seal"));
        }
        if spent_at_unix != 0 || expires_at_unix <= now_unix() {
            return Err(CredentialError::TokenRefused);
        }

        // **The credential state, seal checked, before anything is written over it.**
        // A reset writes a new `password_hash` into the sealed state the app-code
        // columns live in, so a row that does not verify is refused rather than
        // re-sealed with whatever a writer left in it: fail-closed, with ADR-0055
        // decision 8's host command as the way back.
        let Some(row) = read_credentials(&tx, &self.ring, &account).await? else {
            return Err(CredentialError::TokenRefused);
        };
        let address = row.address.clone();
        if address.is_empty() {
            return Err(CredentialError::TokenRefused);
        }
        // Checked again on the sealed row: the code may have gone since the link was mailed.
        if row.password_hash.is_none() || !row.totp_confirmed() {
            return Err(CredentialError::TokenRefused);
        }
        // A credential change after this link was issued (a new password, a finished reset, a
        // new app code) retires it, so an older link left in a mailbox stops working.
        if issued_seq < row.credential_seq {
            return Err(CredentialError::TokenRefused);
        }
        // Issuing a link ends every older one: only the newest link mailed to an account works,
        // so a link left in a mailbox stops working once another is asked for.
        let newer: i64 = tx
            .query_one(
                "SELECT count(*) FROM password_reset_tokens \
                  WHERE account_id = $1 AND issued_seq > $2",
                &[&account, &issued_seq],
            )
            .await?
            .get(0);
        if newer > 0 {
            return Err(CredentialError::TokenRefused);
        }

        // **Spent before the password is checked.** The token is single use whatever
        // happens next, so a live token with a refused password cannot be retried.
        let now = now_unix();
        let spent_entry = chains::append_site(
            &tx,
            &self.ring,
            &self.deployment,
            EntryType::ResetSpent,
            &entry_metadata(
                EntryType::ResetSpent,
                &[
                    ("account", Json::Str(account.clone())),
                    ("token_id", Json::Str(id.clone())),
                ],
            ),
        )
        .await?;
        let spent_seal = reset_token_seal(
            &row_key,
            &ResetTokenFacts {
                row_version: row_version + 1,
                spent_at_unix: now,
                ..facts
            },
        );
        let spent = tx
            .execute(
                "UPDATE password_reset_tokens \
                    SET spent_at = to_timestamp($2::bigint), spent_seq = $3, row_version = $4, \
                        row_seal = $5 \
                  WHERE id = $1 AND spent_at IS NULL",
                &[
                    &id,
                    &now,
                    &spent_entry.seq,
                    &(row_version + 1),
                    &spent_seal.to_vec(),
                ],
            )
            .await?;
        if spent != 1 {
            return Err(CredentialError::TokenRefused);
        }

        // Only now: the policy, and the write.
        //
        // **A refusal here leaves the token SPENT**: fail-closed, and what the
        // contract means by *"token still spends"*. Returning `Err` from inside this
        // transaction would roll the spend back, so the refusal commits first and is
        // returned afterwards. (`operators::record_redemption_refused` solves the same
        // trap with a second transaction; here one commit suffices because the spend
        // and the refusal are one act's two halves.)
        if let Err(refused) = check_password(new_password, &address) {
            leave_custody(&tx).await?;
            tx.commit().await?;
            return Err(refused);
        }
        let password_hash = hash_password_blocking(new_password).await?;

        let password_entry = chains::append_site(
            &tx,
            &self.ring,
            &self.deployment,
            EntryType::PasswordSet,
            &entry_metadata(
                EntryType::PasswordSet,
                &[
                    ("account", Json::Str(account.clone())),
                    ("was_reset", Json::Bool(true)),
                ],
            ),
        )
        .await?;

        // `0025`, over both branches: the hold is inside the seal, so a reset that
        // parks the operator seat seals the parking with the password, in one
        // statement.
        let holds_custody = holds_operator_custody(&tx, &account).await?;
        let mut next = row.clone();
        next.password_hash = Some(password_hash.clone());
        if holds_custody {
            next.operator_key_hold_until_unix = now + OPERATOR_KEY_HOLD.as_secs() as i64;
        }
        let seal = next_seal(&row_key, &account, &mut next, Some(password_entry.seq));
        let version = next.credential_row_version;
        let seq = seq_column(next.credential_seq);
        if holds_custody {
            tx.execute(
                "UPDATE accounts SET password_hash = $2, \
                        operator_key_hold_until = to_timestamp($3::bigint), \
                        credential_seal = $4, credential_row_version = $5, credential_seq = $6 \
                  WHERE id = $1",
                &[
                    &account,
                    &password_hash,
                    &next.operator_key_hold_until_unix,
                    &seal,
                    &version,
                    &seq,
                ],
            )
            .await?;
        } else {
            tx.execute(
                "UPDATE accounts SET password_hash = $2, credential_seal = $3, \
                        credential_row_version = $4, credential_seq = $5 \
                  WHERE id = $1",
                &[&account, &password_hash, &seal, &version, &seq],
            )
            .await?;
        }

        self.end_every_session_of(&tx, &account).await?;

        notices::credential_changed(
            &tx,
            &self.ring,
            &account,
            CredentialChange::PasswordByResetLink,
        )
        .await;

        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // POST /enrolment/operator/setup
    // -----------------------------------------------------------------------

    /// The first operator's setup screen, server half.
    ///
    /// ADR-0057 decision 1: no token file. The first LP field is the **setup
    /// secret**; [`CredentialStore::redeem_setup`] tries it as a live
    /// `purpose = 'setup'` token first (a recovery code from `fathom-server
    /// recover-operator` has that shape) and only on a miss as this start's setup
    /// password. Either way, this sets the password, enrols the app code and saves
    /// the backup codes once the token is proven.
    ///
    /// **Returns no session**: the client signs in with `POST /session` afterwards,
    /// so a token cannot become a session without the password being checked.
    ///
    /// The token is a `purpose = 'setup'` row (`0019` §B), spent through
    /// `operators::spend_setup_token`. `require_pending` is `true` only for the
    /// setup-password-derived call, never a raw token. It guards against two live
    /// `purpose = 'setup'` tokens for one operator both matching
    /// `FATHOM_SETUP_PASSWORD`, where finishing through one could let the other
    /// overwrite the password just set. Two guards:
    ///
    /// 1. **The `UPDATE` is guarded**, `AND password_hash IS NULL`: a caller who
    ///    does not know the row already has a password updates zero rows and gets
    ///    [`CredentialError::TokenRefused`]. Racing transactions serialise on
    ///    Postgres's row lock and MVCC.
    /// 2. **Spending any setup-class token expires every other live one for the
    ///    same operator** ([`operators::OperatorStore::expire_live_tokens`], the
    ///    sweep [`operators::OperatorStore::recover_operator`] runs), so a second
    ///    live token is no longer presentable at all.
    async fn redeem_setup_by_token(
        &self,
        operators: &operators::OperatorStore,
        token: &[u8],
        new_password: &str,
        require_pending: bool,
    ) -> Result<(), CredentialError> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        operators::enter_enrolment_custody(&tx).await?;
        // The binding lookup and the `accounts` write are `app.session_custody`'s and
        // `app.reset_custody`'s (`0019` §A, `0018` §E). This act spans all three
        // capabilities and drops them together.
        tx.execute("SELECT set_config('app.session_custody', 'yes', true)", &[])
            .await?;
        tx.execute("SELECT set_config('app.reset_custody', 'yes', true)", &[])
            .await?;

        let spent = match operators.spend_setup_token(&tx, token).await {
            Ok(spent) => spent,
            // The one real refusal. Anything else (a database error, a deadlock abort)
            // surfaces as an error rather than being told apart from a wrong token.
            Err(OperatorError::EnrolmentRefused) => return Err(CredentialError::TokenRefused),
            Err(e) => return Err(e.into()),
        };
        let operator = spent.operator;
        // ADR-0108: a code another admin handed over sets a first password and nothing more,
        // so it can never take over an account whose owner already chose one.
        let require_pending = require_pending || spent.first_setup_only;
        // Whichever token this was, no OTHER live `purpose = 'setup'` token
        // for this operator survives its spend — see the doc above.
        operators
            .expire_live_tokens(&tx, operators::Purpose::Setup, &operator, "setup_redeemed")
            .await?;

        let account: Option<String> = tx
            .query_opt(
                "SELECT account_id FROM operator_account_bindings WHERE operator_id = $1",
                &[&operator],
            )
            .await?
            .map(|r| r.get(0));
        let Some(account) = account else {
            // No binding means the first start did not create one
            // (`bootstrap_first_operator`). Refused uniformly: a caller holding a real
            // token learns nothing, and an operator reading the site chain sees the
            // redemption that preceded it.
            return Err(CredentialError::TokenRefused);
        };

        let Some(row) = read_credentials(&tx, &self.ring, &account).await? else {
            return Err(CredentialError::TokenRefused);
        };
        let address = row.address.clone();
        if address.is_empty() {
            return Err(CredentialError::TokenRefused);
        }
        // The read half of the guard: a setup-password redemption against an account
        // that already holds a credential is refused before hashing the candidate.
        // The `UPDATE` alone would still be safe, but a caller who cannot win must
        // not pay argon2id's cost to be told so.
        if require_pending && row.password_hash.is_some() {
            return Err(CredentialError::TokenRefused);
        }
        // ADR-0108 decision 6: a code another admin issued sets the first credential of an
        // account nobody has set up, and nothing on a live one (a passkey or a browser key
        // without a password is live). That person takes the seat by signing in.
        if spent.first_setup_only && !operators::account_never_set_up(&tx, &account).await? {
            return Err(CredentialError::TokenRefused);
        }

        check_password(new_password, &address)?;
        let password_hash = hash_password_blocking(new_password).await?;

        let password_entry = chains::append_site(
            &tx,
            &self.ring,
            &self.deployment,
            EntryType::PasswordSet,
            &entry_metadata(
                EntryType::PasswordSet,
                &[
                    ("account", Json::Str(account.clone())),
                    ("was_reset", Json::Bool(false)),
                ],
            ),
        )
        .await?;
        let mut next = row.clone();
        next.password_hash = Some(password_hash.clone());
        let row_key = grants::site_row_key(&tx, &self.ring).await?;
        let seal = next_seal(&row_key, &account, &mut next, Some(password_entry.seq));
        let updated = if require_pending {
            tx.execute(
                "UPDATE accounts SET password_hash = $2, credential_seal = $3, \
                        credential_row_version = $4, credential_seq = $5 \
                  WHERE id = $1 AND password_hash IS NULL",
                &[
                    &account,
                    &password_hash,
                    &seal,
                    &next.credential_row_version,
                    &seq_column(next.credential_seq),
                ],
            )
            .await?
        } else {
            tx.execute(
                "UPDATE accounts SET password_hash = $2, credential_seal = $3, \
                        credential_row_version = $4, credential_seq = $5 \
                  WHERE id = $1",
                &[
                    &account,
                    &password_hash,
                    &seal,
                    &next.credential_row_version,
                    &seq_column(next.credential_seq),
                ],
            )
            .await?
        };
        // The write half of the guard. Rolled back with everything else: the token
        // this call already spent and the `PasswordSet` entry just appended must not
        // stand for an act that did not change the row it was about.
        if require_pending && updated == 0 {
            return Err(CredentialError::TokenRefused);
        }

        leave_custody(&tx).await?;
        tx.commit().await?;
        // The one bit `GET /setup/state` answers has just moved; the cache must not
        // tell the browser that did it "pending" for another five seconds.
        forget_setup_state(&self.deployment);
        Ok(())
    }

    /// `POST /enrolment/operator/setup`: ADR-0057 decision 1's "setup secret" in
    /// front of [`CredentialStore::redeem_setup_by_token`].
    ///
    /// **Compared against the in-memory setup password first; only on a miss is
    /// `candidate` asked whether it is shaped like a recovery code.**
    /// `SetupSecret::token_for` compares two SHA-256 digests in this process, so a
    /// wrong guess never reaches PostgreSQL. On a miss, [`parse_recovery_code`]
    /// decides whether the text is shaped like a token (an `op_` line, tolerant of
    /// case, spaces and hyphens, matching `client/src/api/enrolment.ts`'s
    /// `parseToken`); only a candidate that parses reaches the database.
    ///
    /// `setup_secret` is `None` whenever `FATHOM_SETUP_PASSWORD` is unset, fails the
    /// account password policy, or the first operator has already finished setup
    /// (`main.rs`, at every start): decision 1's "setup is closed", carried as the
    /// absence of anything to match.
    ///
    /// Every refusal is [`CredentialError::TokenRefused`] whichever attempt and
    /// cause (wrong, spent, expired, window closed, setup closed): one fact from
    /// outside, as decision 1 asks.
    ///
    /// `source` is for the process-wide brute-force limit: only logged beside a
    /// refusal, never touching the account or the candidate.
    pub async fn redeem_setup(
        &self,
        operators: &operators::OperatorStore,
        setup_secret: Option<&SetupSecret>,
        candidate: &[u8],
        new_password: &str,
        source: &str,
    ) -> Result<(), CredentialError> {
        let result = self
            .redeem_setup_trying_password_first(operators, setup_secret, candidate, new_password)
            .await;
        if let Err(CredentialError::TokenRefused) = &result {
            log_setup_secret_refusal(&self.deployment, source);
        }
        result
    }

    async fn redeem_setup_trying_password_first(
        &self,
        operators: &operators::OperatorStore,
        setup_secret: Option<&SetupSecret>,
        candidate: &[u8],
        new_password: &str,
    ) -> Result<(), CredentialError> {
        // The brute-force limit closes only this comparison: the raw-token path below
        // is 256 bits and stays open, since a flood of wrong passwords must not close
        // the way a recovery code gets back in.
        //
        // The reservation happens before `token_for`, in the same critical section as
        // the count check ([`reserve_setup_secret_attempt`]), so at most
        // [`SETUP_SECRET_REFUSAL_LIMIT`] concurrent attempts, right or wrong, ever
        // reach a comparison.
        if let Some(secret) = setup_secret {
            if reserve_setup_secret_attempt(&self.deployment) {
                if let Some(token) = secret.token_for(candidate, std::time::Instant::now()) {
                    // The password matched: refund the unit whatever the redemption decides next.
                    refund_setup_secret_attempt(&self.deployment);
                    return self
                        .redeem_setup_by_token(operators, &token, new_password, true)
                        .await;
                }
            }
        }
        // The client sends exactly what was typed, `op_` codes included, so this is
        // the only place that decides whether the text is shaped like a recovery
        // code. Anything else reaches no database.
        match parse_recovery_code(candidate) {
            Some(token) => {
                self.redeem_setup_by_token(operators, &token, new_password, false)
                    .await
            }
            None => Err(CredentialError::TokenRefused),
        }
    }

    // -----------------------------------------------------------------------
    // ADR-0056 decisions 1 and 2 — the two reads the setup screen makes
    // -----------------------------------------------------------------------

    /// **Has this deployment's first operator finished setting up?** One bit about
    /// the deployment, never about an address.
    ///
    /// ADR-0056 decision 1. `pending` while the install's first operator (bound,
    /// `0019` §A, to the account at `site_install.notice_address`, `0015` §C: the
    /// one `bootstrap_first_operator` minted, or the adopted one on an upgrade) has
    /// no stored credential. `done` otherwise, and `done` when there is no install
    /// record or no such account: the setup screen would have nothing to offer.
    ///
    /// **Why it is here and not beside the bootstrap.** The bit is the state of one
    /// column of `accounts`, this module is the only one that reads it, and
    /// `tests/operators.rs` forbids naming it in `operators.rs` outside the
    /// handlers ADR-0055 allowlists.
    ///
    /// **It discloses nothing new.** A visitor to a pending deployment is shown the
    /// setup screen; the answer is what they would see. The per-address answers of
    /// `/session` are untouched in content and time (ASVS 5.0.0 6.3.8).
    ///
    /// **Cached for [`SETUP_STATE_CACHE`], process-wide and single-flight.** The
    /// client asks on every page load. Without the gate, C concurrent callers
    /// arriving on a stale answer each ran the query, so an unauthenticated caller
    /// chose how many pool connections to take. **The first caller through does the
    /// work and the rest wait for its answer**; a waiter re-reads the cache after
    /// taking the gate.
    ///
    /// An error is not cached, so a down database does not hold a wrong answer for
    /// five seconds.
    ///
    /// **Nor is an answer the fact has already moved past**: the put carries the
    /// generation its query was issued under and is dropped if a forget landed in
    /// between ([`Slot`]), or the deployment that just finished setup would answer
    /// `pending` and send its browser back to step one.
    ///
    /// **The route charges the per-source budget as well** (`api.rs`). The cache
    /// bounds the database and the budget bounds the request; with only the first,
    /// one unauthenticated route cost nothing to call.
    pub async fn setup_state(&self) -> Result<SetupState, CredentialError> {
        let cache = setup_state_cache();
        if let Some(state) = cache.get(&self.deployment) {
            return Ok(state);
        }
        // Single flight, held across the query on purpose: what waits here would
        // otherwise be a second copy of the query the holder is running.
        let _refreshing = cache.refresh.lock().await;
        if let Some(state) = cache.get(&self.deployment) {
            return Ok(state);
        }
        // **Read before the query, checked after it** ([`Slot`]): anything that moves
        // the bit between these lines makes this reading stale, and a stale reading
        // must not be remembered.
        let generation = cache.generation(&self.deployment);
        cache.count_query(&self.deployment);
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        // `site_install` is readable under enrolment custody, the binding and account
        // under session custody (`0015` §H, `0019` §A, `0018` §E): the pair
        // `redeem_setup` holds, for the same rows.
        operators::enter_enrolment_custody(&tx).await?;
        tx.execute("SELECT set_config('app.session_custody', 'yes', true)", &[])
            .await?;

        let row = tx
            .query_opt(
                "SELECT a.password_hash IS NULL \
                   FROM site_install s \
                   JOIN accounts a ON a.email = s.notice_address \
                   JOIN operator_account_bindings b ON b.account_id = a.id \
                  WHERE s.id = 'install'",
                &[],
            )
            .await?;

        leave_custody(&tx).await?;
        tx.commit().await?;

        let state = match row {
            Some(row) if row.get::<_, bool>(0) => SetupState::Pending,
            _ => SetupState::Done,
        };
        cache.put_if_current(&self.deployment, state, generation);
        Ok(state)
    }

    /// **Is this a live setup token, and whose address does it open?**
    ///
    /// ADR-0056 decision 1, step 1 of the setup flow: the person pastes the token
    /// line and the server names the address, so the address is never typed and
    /// cannot mismatch.
    ///
    /// **It spends nothing and writes nothing.** `operators::check_setup_token` is
    /// `spend_setup_token`'s checks without the `UPDATE` and the entry.
    ///
    /// `require_pending` is `true` only for the setup-password-derived call
    /// [`CredentialStore::check_setup`] makes: an account that already holds a
    /// credential refuses here too and stops naming the address, as
    /// [`CredentialStore::redeem_setup_by_token`]'s guarded `UPDATE` refuses the
    /// write. The setup password opens a screen for an operator who has not
    /// finished setup, never a way to learn whose account it is afterwards.
    ///
    /// Every refusal is [`CredentialError::TokenRefused`] (wrong, spent, expired and
    /// malformed alike), and the route answers one sentence for all.
    async fn check_setup_by_token(
        &self,
        operators: &operators::OperatorStore,
        token: &[u8],
        require_pending: bool,
    ) -> Result<String, CredentialError> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        // `redeem_setup`'s custodies minus `reset_custody`: nothing here writes a
        // credential column, so nothing asks for the capability that would allow it.
        operators::enter_enrolment_custody(&tx).await?;
        tx.execute("SELECT set_config('app.session_custody', 'yes', true)", &[])
            .await?;

        let operator = match operators.check_setup_token(&tx, token).await {
            Ok(operator) => operator,
            Err(_) => return Err(CredentialError::TokenRefused),
        };
        let account: Option<String> = tx
            .query_opt(
                "SELECT account_id FROM operator_account_bindings WHERE operator_id = $1",
                &[&operator],
            )
            .await?
            .map(|r| r.get(0));
        // No binding, no account, no address: one refusal for each, as `redeem_setup`
        // gives; a caller holding a real token learns nothing from the difference and
        // one holding none must not.
        let Some(account) = account else {
            return Err(CredentialError::TokenRefused);
        };
        let Some(row) = read_credentials(&tx, &self.ring, &account).await? else {
            return Err(CredentialError::TokenRefused);
        };
        if row.address.is_empty() {
            return Err(CredentialError::TokenRefused);
        }
        if require_pending && row.password_hash.is_some() {
            return Err(CredentialError::TokenRefused);
        }

        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(row.address)
    }

    /// `POST /enrolment/operator/setup/check`: ADR-0057 decision 1's "setup secret"
    /// in front of [`CredentialStore::check_setup_by_token`].
    ///
    /// Compared against the in-memory setup password first, exactly as
    /// [`CredentialStore::redeem_setup`]; only a miss asks [`parse_recovery_code`]
    /// whether `candidate` is shaped like a recovery code (what `fathom-server
    /// recover-operator` prints).
    ///
    /// `source` is `redeem_setup`'s, and [`reserve_setup_secret_attempt`] spends the
    /// same process-wide budget: one budget across both routes, so a caller cannot
    /// check for free in a loop a redeem-only limit would not see.
    pub async fn check_setup(
        &self,
        operators: &operators::OperatorStore,
        setup_secret: Option<&SetupSecret>,
        candidate: &[u8],
        source: &str,
    ) -> Result<String, CredentialError> {
        let result = self
            .check_setup_trying_password_first(operators, setup_secret, candidate)
            .await;
        if let Err(CredentialError::TokenRefused) = &result {
            log_setup_secret_refusal(&self.deployment, source);
        }
        result
    }

    async fn check_setup_trying_password_first(
        &self,
        operators: &operators::OperatorStore,
        setup_secret: Option<&SetupSecret>,
        candidate: &[u8],
    ) -> Result<String, CredentialError> {
        // See `redeem_setup_trying_password_first`: the limit closes only
        // this comparison, never the raw-token path a recovery code needs.
        if let Some(secret) = setup_secret {
            if reserve_setup_secret_attempt(&self.deployment) {
                if let Some(token) = secret.token_for(candidate, std::time::Instant::now()) {
                    return self.check_setup_by_token(operators, &token, true).await;
                }
            }
        }
        // See `redeem_setup_trying_password_first`.
        match parse_recovery_code(candidate) {
            Some(token) => self.check_setup_by_token(operators, &token, false).await,
            None => Err(CredentialError::TokenRefused),
        }
    }

    /// **Which operator, if any, should receive a fresh setup secret this start?**
    /// ADR-0057 decision 1: every start while setup is pending (the first operator
    /// has no stored credential) gets one.
    ///
    /// One query rather than three special cases in `main.rs`: the operator bound to
    /// the install's notice address, if that account still holds no stored
    /// password. `None` otherwise: no install record, no binding yet, or a
    /// credential already set.
    ///
    /// The same join as [`CredentialStore::setup_state`] with the operator id
    /// selected, kept here because this module is the one place a `password` column
    /// may be named outside the handlers ADR-0055 allowlists (`tests/operators.rs`).
    pub async fn operator_pending_setup(&self) -> Result<Option<String>, CredentialError> {
        let mut client = self.pool.get().await?;
        let tx = client.transaction().await?;
        operators::enter_enrolment_custody(&tx).await?;
        tx.execute("SELECT set_config('app.session_custody', 'yes', true)", &[])
            .await?;

        let row = tx
            .query_opt(
                "SELECT b.operator_id \
                   FROM site_install s \
                   JOIN accounts a ON a.email = s.notice_address \
                   JOIN operator_account_bindings b ON b.account_id = a.id \
                  WHERE s.id = 'install' AND a.password_hash IS NULL",
                &[],
            )
            .await?;

        leave_custody(&tx).await?;
        tx.commit().await?;
        Ok(row.map(|r| r.get(0)))
    }

    /// End every live session of one account, recording each.
    ///
    /// The shape `sessions::sign_out_in` uses (sealed entry, then the
    /// `session_revocations` row whose MAC covers its seq, then the delete) rather
    /// than a bare `DELETE`, because `0014` §D's argument is that a deleted session
    /// row is undone by a restore and a revocation row is not. Written here because
    /// `sign_out_in` takes a `VerifiedSession` and a reset has none.
    ///
    /// **Both planes.** Decision 7 says *"Every other session of the account
    /// ends"* without qualification. The operator principal has its own id, so no
    /// filter on `principal_id` catches it: it is resolved through
    /// `operator_account_bindings` (`0019` §A), readable because `redeem_reset`
    /// holds `app.session_custody` for the revocation rows anyway.
    ///
    /// Each plane has its own entry type: `account_signed_out` and
    /// `operator_signed_out`, both already on the site chain's list (`0018` §F).
    async fn end_every_session_of(
        &self,
        tx: &Transaction<'_>,
        account: &str,
    ) -> Result<(), CredentialError> {
        self.end_sessions_of_principal(tx, account, PrincipalKind::Account, account)
            .await?;

        // The operator bound to this account, if any (one row, `0019` §A's unique
        // account). Its own seal is the operator plane's to verify; reading it is a
        // membership question and the act it drives is ENDING sessions, so a forged
        // binding costs somebody a sign-out and grants nobody anything.
        let bound: Option<String> = tx
            .query_opt(
                "SELECT operator_id FROM operator_account_bindings WHERE account_id = $1",
                &[&account],
            )
            .await?
            .map(|r| r.get(0));
        if let Some(operator) = bound {
            self.end_sessions_of_principal(tx, &operator, PrincipalKind::Operator, account)
                .await?;
        }
        // An AI app's connection is a session an app holds; a reset ends those too.
        crate::ai::end_connections_of_disabled_account(tx, account).await?;
        Ok(())
    }

    /// One plane's worth of [`CredentialStore::end_every_session_of`].
    ///
    /// `account` is carried into the entry as well as `principal` because on the
    /// operator branch they differ and the sealed record must say whose password
    /// reset ended an operator's session.
    async fn end_sessions_of_principal(
        &self,
        tx: &Transaction<'_>,
        principal: &str,
        kind: PrincipalKind,
        account: &str,
    ) -> Result<(), CredentialError> {
        let (kind_name, entry_type) = match kind {
            PrincipalKind::Account => ("steward", EntryType::AccountSignedOut),
            PrincipalKind::Operator => ("operator", EntryType::OperatorSignedOut),
        };
        let rows = tx
            .query(
                "SELECT id FROM sessions WHERE principal_id = $1 AND principal_kind = $2",
                &[&principal, &kind_name],
            )
            .await?;
        let row_key = grants::site_row_key(tx, &self.ring).await?;
        for row in rows {
            let id: String = row.get(0);
            let appended = chains::append_site(
                tx,
                &self.ring,
                &self.deployment,
                entry_type,
                &entry_metadata(
                    entry_type,
                    &[
                        ("session", Json::Str(id.clone())),
                        ("account", Json::Str(account.to_string())),
                        ("principal", Json::Str(principal.to_string())),
                        ("principal_kind", Json::Str(kind_name.to_string())),
                    ],
                ),
            )
            .await?;
            let facts = crate::sessions::RevocationFacts {
                session_id: &id,
                principal_id: principal,
                // The one value `session_revocations.reason` takes (`0014` §D's `CHECK`); a
                // reset IS a sign-out of every other browser.
                reason: "signed_out",
                chain_seq: appended.seq,
                row_version: 1,
            };
            let mac = crate::sessions::revocation_row_mac(&row_key, &facts);
            tx.execute(
                "INSERT INTO session_revocations \
                     (session_id, principal_id, reason, chain_seq, row_version, row_mac) \
                 VALUES ($1, $2, $3, $4, 1, $5) ON CONFLICT (session_id) DO NOTHING",
                &[&id, &principal, &facts.reason, &appended.seq, &mac.to_vec()],
            )
            .await?;
            tx.execute("DELETE FROM sessions WHERE id = $1", &[&id])
                .await?;
            crate::sessions::notify_session_ended(tx, &id).await?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// ADR-0057 decision 1 — the setup password, held in memory
// ---------------------------------------------------------------------------

/// **One sentence for every refused setup secret**: wrong, an expired window, or
/// setup closed. ADR-0057 decision 1: *"refuse exactly as a bad token is
/// refused: same status, same budget charge, same timing path."* `api.rs`'s
/// check route renders this; the redeem route answers as a bad token always has
/// ([`CredentialError::TokenRefused`]).
pub const SETUP_SECRET_REFUSED: &str = "Setup password is missing, invalid or expired. Setup \
     stays open for 30 minutes after the server starts.";

/// **This start's setup password, and the token it stands in for.**
/// ADR-0057 decision 1: no token file. `main.rs` builds one at every start
/// where `FATHOM_SETUP_PASSWORD` passes the account password policy and the
/// first operator still has no stored password
/// ([`CredentialStore::operator_pending_setup`]), and holds it in
/// [`crate::api::CredentialApiState`] only. With none, `check_setup` and
/// `redeem_setup` have only the recovery-code token path.
///
/// **The password itself is not kept**, only its SHA-256, so
/// [`SetupSecret::token_for`] compares two 32-byte digests (the shape
/// [`constant_time_eq`] wants whatever the typed length) and a `Debug` derive
/// would have nothing to print.
#[derive(Clone)]
pub struct SetupSecret {
    hash: [u8; 32],
    token: [u8; 32],
    /// The instant after which the window is closed, however live the token row
    /// still is. `Instant`, not wall-clock: a clock step must not open or close the
    /// window early or late. Computed by the caller so a test can set it without
    /// controlling a clock.
    closes_at: std::time::Instant,
}

impl SetupSecret {
    /// `token` is [`crate::operators::OperatorStore::issue_setup_token`]'s bytes,
    /// minted once at this start; `closes_at` is ordinarily `Instant::now() + `
    /// [`SETUP_SECRET_WINDOW`], computed by the caller.
    pub fn new(setup_password: &str, token: [u8; 32], closes_at: std::time::Instant) -> Self {
        Self {
            hash: Sha256::digest(setup_password.as_bytes()).into(),
            token,
            closes_at,
        }
    }

    /// The in-memory token, if `candidate` is this start's setup password and the
    /// window is open at `now`. `None` on a mismatch or expired window: one
    /// predicate, so the causes are refused alike.
    fn token_for(&self, candidate: &[u8], now: std::time::Instant) -> Option<[u8; 32]> {
        if now >= self.closes_at {
            return None;
        }
        let candidate_hash: [u8; 32] = Sha256::digest(candidate).into();
        if constant_time_eq(&candidate_hash, &self.hash) {
            Some(self.token)
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Only a recovery-code shape reaches the database as a token
// ---------------------------------------------------------------------------

/// The one place that decides whether typed text is shaped like a recovery
/// code. `FirstRun.tsx`'s `setupSecretBytes` sends exactly what was typed, as
/// UTF-8, `op_` codes included; the client decides nothing about the shape.
///
/// The setup password is compared first, in memory, byte for byte
/// ([`SetupSecret::token_for`]), so a real setup password that looks like a
/// recovery code still matches there and never reaches this function. Anything
/// this says no to is refused without a database query.
///
/// **The same tolerance as the client's `parseToken`**: noise (whitespace, a
/// soft hyphen from a terminal's line wrap, a byte-order mark from a pasted
/// file, a hyphen from hand retyping) is discarded, case is folded, and the `_`
/// after `op` is optional (`TOKEN_PREFIX_RE`'s `(op|inv|org)_?`), because this
/// function replaces the client's decision.
///
/// **Not a length check.** `docs/RUNNING-IT.md` and `.env.example` suggest
/// `openssl rand -base64 24` for the setup password, which is 32 characters;
/// this never compares a length. It looks for one shape, `op`, optionally `_`,
/// then exactly 64 hex digits, and refuses everything else.
fn parse_recovery_code(candidate: &[u8]) -> Option<[u8; 32]> {
    let text = std::str::from_utf8(candidate).ok()?;
    let cleaned: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{00AD}' && *c != '\u{FEFF}' && *c != '-')
        .flat_map(|c| c.to_lowercase())
        .collect();
    let hex = cleaned.strip_prefix("op")?;
    let hex = hex.strip_prefix('_').unwrap_or(hex);
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// The brute-force limit on the setup password
// ---------------------------------------------------------------------------

/// How many attempts against the setup password this process permits, per
/// deployment, before it stops comparing candidates at all.
///
/// Twenty: a person mistyping their own password a few times never trips it,
/// and guessing a human-chosen password never gets near a useful number of
/// tries. Nothing clears the count but a restart, on purpose: a route that
/// could would be a way to keep guessing forever.
///
/// Every attempt spends one unit before the comparison
/// ([`reserve_setup_secret_attempt`]). A match refunds it
/// ([`refund_setup_secret_attempt`]): the caller proved they hold the password,
/// and a new password the policy refuses must not cost the budget a wrong setup
/// password does.
const SETUP_SECRET_REFUSAL_LIMIT: u32 = 20;

/// Setup-secret attempts this process has counted, per deployment, keyed as
/// [`SETUP_STATE_CACHE_CELL`] is and for the same reason.
static SETUP_SECRET_REFUSALS: OnceLock<std::sync::Mutex<HashMap<String, u32>>> = OnceLock::new();

fn setup_secret_refusals() -> &'static std::sync::Mutex<HashMap<String, u32>> {
    SETUP_SECRET_REFUSALS.get_or_init(Default::default)
}

/// Reserve one attempt against `deployment`'s budget, atomically: check and
/// spend are one critical section under the lock, so `true` has already spent
/// its unit before the caller compares anything, and `false` means the budget
/// was gone and the caller must not touch the database on its strength.
///
/// Logged once, loudly, on the call that crosses the limit.
fn reserve_setup_secret_attempt(deployment: &str) -> bool {
    let mut refusals = setup_secret_refusals()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let count = refusals.entry(deployment.to_string()).or_insert(0);
    if *count >= SETUP_SECRET_REFUSAL_LIMIT {
        return false;
    }
    *count += 1;
    let reached_limit = *count == SETUP_SECRET_REFUSAL_LIMIT;
    drop(refusals);
    if reached_limit {
        tracing::warn!(
            deployment,
            limit = SETUP_SECRET_REFUSAL_LIMIT,
            "SETUP PASSWORD CLOSED: {SETUP_SECRET_REFUSAL_LIMIT} setup-secret attempts in this \
             process. The setup password no longer opens anything; a recovery code from \
             `fathom-server recover-operator` still does. Restart the server to open the setup \
             password again."
        );
    }
    true
}

/// Give back one unit [`reserve_setup_secret_attempt`] spent, for a
/// candidate that turned out to be the real setup password. Never takes a
/// deployment below zero.
fn refund_setup_secret_attempt(deployment: &str) {
    let mut refusals = setup_secret_refusals()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(count) = refusals.get_mut(deployment) {
        *count = count.saturating_sub(1);
    }
}

/// Log one refusal at warn level, with the client source address and the count
/// on record for `deployment`.
///
/// **Never the count's writer**: [`reserve_setup_secret_attempt`] is, so the
/// budget closes on its own critical section and this runs afterwards without
/// spending a second unit.
///
/// **Never carries the candidate**: only `source` and the running count. A wrong
/// guess is evidence of nothing but that a guess was made; what would make it
/// evidence must never reach a log.
fn log_setup_secret_refusal(deployment: &str, source: &str) {
    let count = setup_secret_refusals()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(deployment)
        .copied()
        .unwrap_or(0);
    tracing::warn!(source, count, "a setup secret was refused");
}

#[cfg(test)]
/// Put this deployment's counted attempts exactly where the next one would
/// leave it, so a test proves the limit closes the password at twenty
/// without twenty real attempts first.
fn set_setup_secret_refusals_for_test(deployment: &str, count: u32) {
    setup_secret_refusals()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(deployment.to_string(), count);
}

// ---------------------------------------------------------------------------
// The capabilities
// ---------------------------------------------------------------------------

/// `0018` §E's self-service capability, for one transaction. `app.account_id`
/// is set beside it because `accounts_readable`'s first branch and
/// `account_keys`' policy want it; the value is always one read off a verified
/// session, never one a caller supplied.
pub(crate) async fn enter_credential_custody(
    tx: &Transaction<'_>,
    account: &str,
) -> Result<(), CredentialError> {
    tx.execute(
        "SELECT set_config('app.design_capability', 'no', true)",
        &[],
    )
    .await?;
    tx.execute(
        "SELECT set_config('app.credential_custody', 'yes', true)",
        &[],
    )
    .await?;
    tx.execute("SELECT set_config('app.account_id', $1, true)", &[&account])
        .await?;
    Ok(())
}

/// Read the operator binding under `app.session_custody`, **for one statement,
/// and put it back**.
///
/// `operator_account_bindings` is readable under `app.operator_custody` or
/// `app.session_custody`, and under neither capability this module creates
/// (`0019` §A). The setup-only refusal has to read it, and without a capability
/// the read returns no row SILENTLY: the fail-OPEN direction, which is how
/// `register_key` once let a session register a long-term key while its seat
/// was mid-setup (`tests/credentials.rs`'s
/// `an_operator_session_requires_totp_before_it_is_usable`).
///
/// **Taken around the one statement, not the transaction**, because
/// `app.session_custody` also opens `sessions`, `session_nonces`,
/// `sign_in_attempts` and `session_revocations`, and a credential act has no
/// business with them.
async fn holds_operator_custody_here(
    tx: &Transaction<'_>,
    account: &str,
) -> Result<bool, CredentialError> {
    tx.execute("SELECT set_config('app.session_custody', 'yes', true)", &[])
        .await?;
    let held = holds_operator_custody(tx, account).await;
    tx.execute("SELECT set_config('app.session_custody', 'no', true)", &[])
        .await?;
    held
}

/// Ends `account`'s other sessions, and its operator plane's, in the SAME
/// transaction as the change: not bound is a no-op, any OTHER lookup failure fails the whole change.
pub(crate) async fn end_other_sessions_after_credential_change(
    tx: &Transaction<'_>,
    ring: &KeyRing,
    deployment: &str,
    account: &str,
    except_session_id: &str,
) -> Result<(), CredentialError> {
    sessions::end_other_sessions(
        tx,
        ring,
        deployment,
        PrincipalKind::Account,
        account,
        except_session_id,
        None,
    )
    .await?;

    tx.execute("SELECT set_config('app.session_custody', 'yes', true)", &[])
        .await?;
    let operator = operators::operator_of_account(tx, ring, account).await;
    tx.execute("SELECT set_config('app.session_custody', 'no', true)", &[])
        .await?;
    match operator {
        Ok(operator_id) => {
            sessions::end_other_sessions(
                tx,
                ring,
                deployment,
                PrincipalKind::Operator,
                &operator_id,
                "",
                None,
            )
            .await?;
        }
        Err(OperatorError::NotBoundToAnOperator) => {}
        Err(e) => return Err(e.into()),
    }
    // And its AI app connections, as disabling the account ends them.
    crate::ai::end_connections_of_disabled_account(tx, account).await?;
    Ok(())
}

/// How many reset mails one account is sent in a UTC day: the per-window budget
/// (`SessionStore::check_reset_budget`) alone allows 288.
const RESET_MAILS_A_DAY: i32 = 10;

/// Take one of `account`'s reset mails for the day, or answer false when there are none left.
/// Counted in `sign_in_attempts` under the END of the day, so the sweep, which deletes rows
/// older than the current window, leaves it until the day is over.
async fn count_a_reset_mail(tx: &Transaction<'_>, account: &str) -> Result<bool, CredentialError> {
    const DAY: i64 = 24 * 60 * 60;
    let day_ends = (now_unix().div_euclid(DAY) + 1) * DAY;
    tx.execute("SELECT set_config('app.session_custody', 'yes', true)", &[])
        .await?;
    let taken = tx
        .query_opt(
            "INSERT INTO sign_in_attempts (bucket_kind, bucket_key, window_start, attempts) \
             VALUES ('account', 'reset-day:' || $1, to_timestamp($2::bigint), 1) \
             ON CONFLICT (bucket_kind, bucket_key, window_start) \
             DO UPDATE SET attempts = sign_in_attempts.attempts + 1 \
              WHERE sign_in_attempts.attempts < $3 \
             RETURNING attempts",
            &[&account, &day_ends, &RESET_MAILS_A_DAY],
        )
        .await?;
    tx.execute("SELECT set_config('app.session_custody', 'no', true)", &[])
        .await?;
    Ok(taken.is_some())
}

/// `0018` §E's unauthenticated capability. **No `app.account_id`**: the reset
/// pair has no session and resolves its account from the address on record or
/// from the token, never from a caller's claim.
async fn enter_reset_custody(tx: &Transaction<'_>) -> Result<(), CredentialError> {
    tx.execute(
        "SELECT set_config('app.design_capability', 'no', true)",
        &[],
    )
    .await?;
    tx.execute("SELECT set_config('app.reset_custody', 'yes', true)", &[])
        .await?;
    Ok(())
}

/// Close every capability this module opens, before the transaction commits, so
/// a connection handed back to the pool carries none of them.
pub(crate) async fn leave_custody(tx: &Transaction<'_>) -> Result<(), CredentialError> {
    for setting in [
        "app.credential_custody",
        "app.reset_custody",
        "app.session_custody",
        "app.enrolment_custody",
        "app.operator_custody",
    ] {
        tx.execute("SELECT set_config($1, 'no', true)", &[&setting])
            .await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// The longest name a person may give themselves, in characters.
pub const NAME_MAX: usize = 80;

/// A name as it will be stored: trimmed, one line, 1 to [`NAME_MAX`] characters.
pub fn checked_name(name: &str) -> Result<String, CredentialError> {
    let name = name.trim();
    let count = name.chars().count();
    if count == 0 || count > NAME_MAX || name.chars().any(char::is_control) {
        return Err(CredentialError::NameRefused);
    }
    Ok(name.to_string())
}

fn entry_metadata(entry_type: EntryType, fields: &[(&str, Json)]) -> Vec<u8> {
    let mut map = BTreeMap::new();
    map.insert(
        "entry_type".to_string(),
        Json::Str(entry_type.as_str().to_string()),
    );
    for (name, value) in fields {
        map.insert((*name).to_string(), value.clone());
    }
    Json::Obj(map).to_canonical_bytes()
}

// ---------------------------------------------------------------------------
// `backup_code_seal`'s one external caller
//
// `operators::recover_operator` needs the seal on a `backup_codes` row.
// Decision 8's break-glass clears the second factor as well as the password
// (ADR-0055: it lets the person set a new password AND enrol a new app code),
// and ten live backup codes beside a cleared app code is not a cleared second
// factor. `0018` §C gives `fathom_app` no DELETE on this table, so retirement
// is the same guarded `UPDATE` and version-2 seal `spend_backup_code` writes.
//
// **A thin wrapper, not a second seal**: one definition of what a
// `backup_codes` row's seal covers.
// ---------------------------------------------------------------------------

/// [`backup_code_seal`], for `operators::recover_operator`.
///
/// `chain_seq` is the `operator_recovered_from_host` entry's seq and
/// `row_version` is 2, as a spend writes them, so a code retired by a recovery
/// reads back as spent rather than forged, and clearing `used_at` in the
/// database leaves a row that does not verify.
pub fn backup_code_seal_for(
    row_key: &Key32,
    id: &str,
    account: &str,
    code_hash: &[u8; 32],
    chain_seq: i64,
    row_version: i32,
    used_at_unix: i64,
) -> [u8; 32] {
    backup_code_seal(
        row_key,
        id,
        account,
        code_hash,
        chain_seq,
        row_version,
        used_at_unix,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `credential_state_bytes` at 396e7be, frozen, before the pending slot existed.
    fn credential_state_bytes_396e7be(row: &CredentialRow) -> Vec<u8> {
        let mut map = std::collections::BTreeMap::new();
        map.insert(
            "password_hash".to_string(),
            match &row.password_hash {
                Some(hash) => Json::Str(hash.clone()),
                None => Json::Null,
            },
        );
        map.insert(
            "totp_secret_ct".to_string(),
            match &row.totp_secret_ct {
                Some(ct) => Json::Str(hex(ct)),
                None => Json::Null,
            },
        );
        map.insert(
            "totp_secret_nonce".to_string(),
            match &row.totp_secret_nonce {
                Some(nonce) => Json::Str(hex(nonce)),
                None => Json::Null,
            },
        );
        map.insert(
            "totp_secret_key_epoch".to_string(),
            match row.totp_secret_key_epoch {
                Some(epoch) => Json::Int(epoch as i64),
                None => Json::Null,
            },
        );
        map.insert(
            "totp_enrolled_at_unix".to_string(),
            Json::Int(row.totp_enrolled_at_unix),
        );
        map.insert(
            "totp_confirmed".to_string(),
            Json::Bool(row.totp_confirmed()),
        );
        map.insert(
            "operator_key_hold_until_unix".to_string(),
            Json::Int(row.operator_key_hold_until_unix),
        );
        Json::Obj(map).to_canonical_bytes()
    }

    #[test]
    fn a_row_with_no_pending_secret_matches_the_pre_0027_encoding() {
        let row = CredentialRow {
            address: "owner@example.test".to_string(),
            password_hash: Some("$argon2id$fixture$".to_string()),
            totp_enrolled: true,
            totp_last_step: Some(42),
            totp_enrolled_at_unix: 1_760_000_000,
            ..Default::default()
        };
        assert_eq!(
            credential_state_bytes(&row),
            credential_state_bytes_396e7be(&row),
            "an account upgraded from before `0027` must still verify: its seal never covered \
             the pending-slot keys this build now omits too, rather than writing them as null"
        );
    }

    #[test]
    fn the_label_list_names_every_label_this_module_uses() {
        let listed: Vec<&str> = LABELS.iter().map(|(name, _)| *name).collect();
        for label in [
            KDF_CREDENTIALS_TOTP,
            AAD_CREDENTIALS_TOTP,
            AAD_CREDENTIALS_TOTP_PENDING,
            TAG_BACKUP_CODE,
            TAG_RESET_TOKEN,
        ] {
            let label = std::str::from_utf8(label).expect("a label is text");
            assert!(listed.contains(&label), "{label} is not in LABELS");
        }
        assert_eq!(listed.len(), 5, "LABELS lists a label nothing uses");
    }

    #[test]
    fn every_label_this_module_introduces_is_scoped_and_versioned() {
        for (name, _) in LABELS {
            assert!(name.starts_with("fathom/credentials/"), "{name}");
            assert!(name.ends_with("/v1"), "{name}");
        }
    }

    #[test]
    fn the_parameters_are_the_ones_the_cheat_sheet_names() {
        // The figures, not the reasoning (that is in the doc comments). This notices
        // somebody lowering them in a hurry.
        assert_eq!((ARGON2_M_COST, ARGON2_T_COST, ARGON2_P_COST), (19456, 2, 1));
        assert_eq!((PASSWORD_MIN, PASSWORD_MAX), (15, 128));
        assert_eq!(TOTP_STEP_SECONDS, 30);
        assert_eq!(TOTP_DIGITS, 6);
        assert_eq!(TOTP_SKEW_STEPS, 1);
        assert_eq!(BACKUP_CODE_COUNT, 10);
        assert_eq!(BACKUP_CODE_CHARS, 16);
    }

    #[test]
    fn a_backup_code_is_eighty_bits_in_four_groups_of_four() {
        let code = new_backup_code().expect("randomness");
        assert_eq!(code.len(), BACKUP_CODE_CHARS + 3, "{code}");
        assert_eq!(code.matches('-').count(), 3, "{code}");
        let normalised = normalise_code(&code);
        assert_eq!(normalised.chars().count(), BACKUP_CODE_CHARS);
        for c in normalised.chars() {
            assert!(
                CROCKFORD.contains(&(c as u8)),
                "{c} is not Crockford base32"
            );
        }
    }

    #[test]
    fn a_backup_code_is_read_back_however_it_is_typed() {
        // Crockford's whole point: the alphabet has no I, L, O or U, so a
        // person who writes a 1 as a serif I is still read correctly.
        assert_eq!(normalise_code("ab12-cd34"), "AB12CD34");
        assert_eq!(normalise_code("abI2 cdO4"), "AB12CD04");
        assert_eq!(normalise_code("AbL2-Cd04"), "AB12CD04");
    }

    #[test]
    fn the_common_list_is_not_empty_and_is_matched_case_folded() {
        assert!(
            COMMON_PASSWORDS.lines().filter(|l| !l.is_empty()).count() > 1000,
            "the bundled common-password list is empty or truncated; \
             deps/decisions/common-passwords.md records what it should hold"
        );
        assert!(is_common_password("password"));
        assert!(is_common_password("PASSWORD"));
    }

    #[test]
    fn a_common_password_with_padding_on_it_is_still_a_common_password() {
        // **The fixtures are what people type**, not what the check wants: each was
        // ACCEPTED over the wire on 2026-09-21, because the fifteen-character floor had
        // made the bundled list unreachable but for one line. CLAUDE.md rule 2.
        for real in [
            "password123456789",
            "qwertyuiop1234567",
            "passwordpassword",
            "iloveyouiloveyou",
            "qwertyuiopasdfgh",
            "password12345678",
            "password1234567!",
            "trustno1trustno1",
            "123456789012345",
        ] {
            assert!(
                matches!(
                    check_password(real, "nobody@example.org"),
                    Err(CredentialError::PasswordIsCommon)
                ),
                "{real} is a common password with padding on it"
            );
        }

        // And the passphrases people are told to choose are not caught. Each clears
        // fifteen characters, so it is not the length rule passing them.
        for passphrase in [
            "correct-horse-battery-staple",
            "the-quick-brown-fox-jumps",
            "rack-diagram-estate-record",
            "harbour-lantern-copper-nine",
        ] {
            assert!(
                check_password(passphrase, "nobody@example.org").is_ok(),
                "{passphrase} is on no list and must be accepted"
            );
        }
    }

    #[test]
    fn base32_is_rfc_4648_and_not_crockford() {
        // RFC 4648 §10's own test vectors, so the encoder is pinned against
        // the document an authenticator application implements.
        assert_eq!(base32_encode(b""), "");
        assert_eq!(base32_encode(b"f"), "MY");
        assert_eq!(base32_encode(b"fo"), "MZXQ");
        assert_eq!(base32_encode(b"foo"), "MZXW6");
        assert_eq!(base32_encode(b"foob"), "MZXW6YQ");
        assert_eq!(base32_encode(b"fooba"), "MZXW6YTB");
        assert_eq!(base32_encode(b"foobar"), "MZXW6YTBOI");
    }

    #[test]
    fn the_otpauth_uri_states_every_parameter_rather_than_relying_on_a_default() {
        let uri = otpauth_uri("deployment", "alice@example.org", &[0u8; 20]);
        assert!(
            uri.starts_with("otpauth://totp/Fathom:alice%40example.org?"),
            "{uri}"
        );
        assert!(uri.contains("algorithm=SHA1"), "{uri}");
        assert!(uri.contains("digits=6"), "{uri}");
        assert!(uri.contains("period=30"), "{uri}");
        // An address with a URI metacharacter in it cannot change the shape of
        // the query string it sits in.
        let awkward = otpauth_uri("d", "a&b=c#d@example.org", &[0u8; 20]);
        assert!(
            !awkward["otpauth://totp/Fathom:".len()..].contains('&')
                || awkward.matches("&issuer=").count() == 1
        );
        assert!(!awkward.contains("#"), "{awkward}");
    }

    #[test]
    fn hotp_matches_rfc_4226_appendix_d() {
        // `deps/decisions/sha1.md`'s condition of approval (as `argon2.md` sets for
        // Argon2): an unaudited implementation of a SPECIFIED algorithm is pinned
        // against the specification's known-answer tests.
        //
        // RFC 4226 Appendix D, secret "12345678901234567890", counters 0 through 9.
        let secret = b"12345678901234567890";
        let expected = [
            "755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583",
            "399871", "520489",
        ];
        for (counter, want) in expected.iter().enumerate() {
            assert_eq!(
                &totp_code(secret, counter as i64),
                want,
                "counter {counter}"
            );
        }
    }

    #[test]
    fn totp_matches_rfc_6238_appendix_b_for_sha1() {
        // RFC 6238 Appendix B's SHA-1 rows. The RFC prints eight digits; this
        // server produces six, so the comparison is against the last six of
        // each, which is what truncation to six gives.
        let secret = b"12345678901234567890";
        for (unix, want8) in [
            (59i64, "94287082"),
            (1_111_111_109, "07081804"),
            (1_111_111_111, "14050471"),
            (1_234_567_890, "89005924"),
            (2_000_000_000, "69279037"),
        ] {
            let got = totp_code(secret, totp_step(unix));
            assert_eq!(got, want8[2..], "at {unix}");
        }
    }

    #[test]
    fn a_code_is_refused_at_or_below_the_stored_step() {
        // The replay rule, at the unit level; `tests/credentials.rs` drives the
        // same claim through a real sign-in with a real six-digit code.
        let secret = b"12345678901234567890";
        let now = 1_111_111_111i64;
        let step = totp_step(now);
        let code = totp_code(secret, step);
        assert_eq!(verify_totp(secret, &code, now, None), Some(step));
        assert_eq!(verify_totp(secret, &code, now, Some(step)), None);
        assert_eq!(verify_totp(secret, &code, now, Some(step + 5)), None);
    }

    #[test]
    fn one_step_of_skew_either_side_and_no_more() {
        let secret = b"12345678901234567890";
        let now = 1_111_111_111i64;
        let step = totp_step(now);
        assert!(verify_totp(secret, &totp_code(secret, step - 1), now, None).is_some());
        assert!(verify_totp(secret, &totp_code(secret, step + 1), now, None).is_some());
        assert!(verify_totp(secret, &totp_code(secret, step - 2), now, None).is_none());
        assert!(verify_totp(secret, &totp_code(secret, step + 2), now, None).is_none());
    }

    #[test]
    fn anything_that_is_not_six_digits_is_not_a_code() {
        let secret = b"12345678901234567890";
        let now = 1_111_111_111i64;
        for not_a_code in ["", "12345", "1234567", "abcdef", "12 456", "ABCD-EFGH"] {
            assert!(
                verify_totp(secret, not_a_code, now, None).is_none(),
                "{not_a_code}"
            );
        }
    }

    #[test]
    fn the_password_policy_is_length_a_list_and_the_address_and_nothing_else() {
        // A REAL password of the length a person chooses (CLAUDE.md rule 2): a
        // four-word passphrase, not a string tuned to the check.
        assert!(check_password("correct-horse-battery-staple", "alice@example.org").is_ok());
        // No composition rule: fifteen lower-case letters is fine.
        //
        // Not fifteen `a`s: `aaaaaaaa` is on the bundled list, so
        // [`is_common_password`]'s rule 3 refuses a run of them.
        assert!(check_password("fifteenlettersx", "alice@example.org").is_ok());

        assert!(matches!(
            check_password("short-one-1234", "alice@example.org"),
            Err(CredentialError::PasswordTooShort)
        ));
        assert!(matches!(
            check_password(&"a".repeat(PASSWORD_MAX + 1), "alice@example.org"),
            Err(CredentialError::PasswordTooLong)
        ));
        assert!(matches!(
            check_password("alice@example.org-and-more", "alice@example.org"),
            Err(CredentialError::PasswordContainsAddress)
        ));
        assert!(matches!(
            check_password("ALICE@EXAMPLE.ORG-and-more", "alice@example.org"),
            Err(CredentialError::PasswordContainsAddress)
        ));
    }

    #[test]
    fn a_password_from_the_bundled_list_is_refused_however_it_is_cased() {
        // Taken from the vendored file rather than typed here, so the test
        // cannot drift from the list it is about.
        let longest = COMMON_PASSWORDS
            .lines()
            .filter(|l| l.chars().count() >= PASSWORD_MIN)
            .max_by_key(|l| l.chars().count())
            .expect("the list holds at least one entry of policy length");
        assert!(matches!(
            check_password(longest, "nobody@example.org"),
            Err(CredentialError::PasswordIsCommon)
        ));
        assert!(matches!(
            check_password(&longest.to_uppercase(), "nobody@example.org"),
            Err(CredentialError::PasswordIsCommon)
        ));
    }

    #[test]
    fn a_credential_with_no_seal_over_it_is_unverifiable_and_no_credential_is_not() {
        // `0025` §B's three outcomes at the unit level. The database refuses the
        // middle one too (its constraint trigger; `tests/credentials.rs` drives that);
        // this is the half that must hold for a row written before `0025`, which the
        // trigger never saw.
        let key = Key32::from_bytes([9u8; 32]);
        let account = "01ACCOUNT0000000000000000A";

        let empty = CredentialRow::default();
        assert!(
            verify_credential_seal(&key, account, &empty).is_ok(),
            "an account with no credential has nothing to seal"
        );

        let mut with_password = CredentialRow {
            password_hash: Some("$argon2id$v=19$m=19456,t=2,p=1$abc$def".to_string()),
            ..CredentialRow::default()
        };
        assert!(
            matches!(
                verify_credential_seal(&key, account, &with_password),
                Err(CredentialError::Unverifiable(_))
            ),
            "a password hash with no seal over it is not a state this server writes"
        );

        // Sealed, and then the second factor switched off underneath it.
        with_password.totp_last_step = Some(59_666_877);
        with_password.credential_seal =
            Some(credential_seal(&key, account, &with_password).to_vec());
        assert!(verify_credential_seal(&key, account, &with_password).is_ok());
        let downgraded = CredentialRow {
            totp_last_step: None,
            ..with_password.clone()
        };
        assert!(
            matches!(
                verify_credential_seal(&key, account, &downgraded),
                Err(CredentialError::Unverifiable(_))
            ),
            "clearing totp_last_step is what turns a two-factor account into a \
             password-only one, so the seal must cover whether it is set"
        );
        // And the same row under another account's id.
        assert!(
            matches!(
                verify_credential_seal(&key, "01ACCOUNT0000000000000000B", &with_password),
                Err(CredentialError::Unverifiable(_))
            ),
            "the seal names the account it was written for"
        );
    }

    #[test]
    fn a_hash_verifies_and_a_wrong_password_does_not() {
        let hash = hash_password("correct-horse-battery-staple").expect("hash");
        assert!(hash.starts_with("$argon2id$"), "{hash}");
        assert!(verify_password(&hash, "correct-horse-battery-staple"));
        assert!(!verify_password(&hash, "correct-horse-battery-stapl"));
        assert!(!verify_password("not a phc string", "anything at all"));
    }

    #[test]
    fn two_hashes_of_one_password_differ_because_the_salt_does() {
        let a = hash_password("correct-horse-battery-staple").expect("hash");
        let b = hash_password("correct-horse-battery-staple").expect("hash");
        assert_ne!(a, b, "a salt that does not change is not a salt");
        assert!(verify_password(&a, "correct-horse-battery-staple"));
        assert!(verify_password(&b, "correct-horse-battery-staple"));
    }

    /// The audit fix (2026-10-30): at most `ARGON2_AT_ONCE` argon2id runs at once, the
    /// rest waiting their turn, and every one of them still runs.
    #[test]
    fn no_more_than_argon2_at_once_runs_happen_together() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicUsize::new(0));
        let runs = ARGON2_AT_ONCE * 4;
        let threads: Vec<_> = (0..runs)
            .map(|_| {
                let (running, most, done) = (running.clone(), most.clone(), done.clone());
                std::thread::spawn(move || {
                    with_argon2_turn(|| {
                        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(now, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(30));
                        running.fetch_sub(1, Ordering::SeqCst);
                        done.fetch_add(1, Ordering::SeqCst);
                    })
                })
            })
            .collect();
        for t in threads {
            t.join().expect("a run");
        }
        assert_eq!(done.load(Ordering::SeqCst), runs, "every run had its turn");
        let most = most.load(Ordering::SeqCst);
        assert!(most <= ARGON2_AT_ONCE, "{most} ran at once");
        assert!(most > 1, "runs did go side by side ({most})");
    }

    /// A run that panics gives its turn back, or one panic would close a slot for good.
    #[test]
    fn a_run_that_panics_gives_its_turn_back() {
        for _ in 0..ARGON2_AT_ONCE + 1 {
            let caught = std::panic::catch_unwind(|| with_argon2_turn(|| panic!("a run fails")));
            assert!(caught.is_err());
        }
        assert_eq!(with_argon2_turn(|| 7), 7, "a turn is still free");
    }

    // ---- ADR-0057 decision 1: the setup password, held in memory ---------
    //
    // `Instant` cannot be constructed at an arbitrary point, so every test below
    // fixes one `base = Instant::now()` and reasons in `Duration`s from it: never
    // a sleep or the system clock.

    #[test]
    fn a_matching_setup_password_inside_the_window_gives_back_the_token() {
        let token = [7u8; 32];
        let base = std::time::Instant::now();
        let secret = SetupSecret::new(
            "this-is-the-setup-password",
            token,
            base + Duration::from_secs(1_000),
        );
        assert_eq!(
            secret.token_for(
                b"this-is-the-setup-password",
                base + Duration::from_secs(999)
            ),
            Some(token),
            "the last second before the window closes still matches"
        );
    }

    #[test]
    fn the_window_is_injectable_and_closes_at_an_exact_instant() {
        // Decision 1: make the window injectable for tests: no sleeping, no system
        // clock, just calls at a `Duration` from `base`.
        let token = [9u8; 32];
        let base = std::time::Instant::now();
        let secret = SetupSecret::new(
            "open-sesame-and-then-some",
            token,
            base + Duration::from_secs(1_000),
        );
        assert_eq!(
            secret.token_for(b"open-sesame-and-then-some", base),
            Some(token)
        );
        assert_eq!(
            secret.token_for(
                b"open-sesame-and-then-some",
                base + Duration::from_secs(999)
            ),
            Some(token)
        );
        assert_eq!(
            secret.token_for(
                b"open-sesame-and-then-some",
                base + Duration::from_secs(1_000)
            ),
            None,
            "closes_at itself is already closed"
        );
        assert_eq!(
            secret.token_for(
                b"open-sesame-and-then-some",
                base + Duration::from_secs(1_001)
            ),
            None
        );
    }

    #[test]
    fn a_wrong_setup_password_is_refused_inside_the_window() {
        let base = std::time::Instant::now();
        let secret = SetupSecret::new(
            "the-real-setup-password-here",
            [1u8; 32],
            base + Duration::from_secs(1_000),
        );
        assert_eq!(secret.token_for(b"a-wrong-guess-entirely-here", base), None);
        // Close, a prefix, a suffix, different case -- none of them match.
        assert_eq!(secret.token_for(b"the-real-setup-password-her", base), None);
        assert_eq!(
            secret.token_for(b"THE-REAL-SETUP-PASSWORD-HERE", base),
            None
        );
        assert_eq!(secret.token_for(b"", base), None);
    }

    // ---- the setup password's brute-force limit ---------------------------

    #[test]
    fn the_limit_closes_the_password_at_twenty_and_not_before() {
        let deployment = "unit-test-brute-force-not-yet";
        set_setup_secret_refusals_for_test(deployment, SETUP_SECRET_REFUSAL_LIMIT - 1);
        assert!(
            reserve_setup_secret_attempt(deployment),
            "the twentieth attempt is still inside the budget"
        );
        assert!(
            !reserve_setup_secret_attempt(deployment),
            "the twenty-first has nothing left to spend"
        );
    }

    #[test]
    fn counting_a_refusal_never_closes_a_different_deployment() {
        let a = "unit-test-brute-force-deployment-a";
        let b = "unit-test-brute-force-deployment-b";
        set_setup_secret_refusals_for_test(a, SETUP_SECRET_REFUSAL_LIMIT);
        assert!(!reserve_setup_secret_attempt(a));
        assert!(
            reserve_setup_secret_attempt(b),
            "one process serves several deployments in cargo test, and the limit is per \
             deployment or it is not a limit on anything real"
        );
    }

    #[test]
    fn counting_advances_the_stored_count_by_one_each_time() {
        let deployment = "unit-test-brute-force-counts-up";
        for expected in 1..=3u32 {
            assert!(reserve_setup_secret_attempt(deployment));
            let stored = setup_secret_refusals()
                .lock()
                .unwrap()
                .get(deployment)
                .copied();
            assert_eq!(stored, Some(expected));
        }
    }

    /// Two hundred real OS threads racing [`reserve_setup_secret_attempt`]
    /// for the same deployment at once. Exactly [`SETUP_SECRET_REFUSAL_LIMIT`]
    /// may come back `true` — not more (a lost update under the race), not
    /// fewer (a caller refused for budget never actually spent).
    #[test]
    fn two_hundred_real_threads_cannot_reserve_more_than_the_limit_between_them() {
        let deployment = "unit-test-brute-force-thread-burst";
        let successes = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..200)
                .map(|_| scope.spawn(|| reserve_setup_secret_attempt(deployment)))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("the reservation thread did not panic"))
                .filter(|&ok| ok)
                .count()
        });
        assert_eq!(successes, SETUP_SECRET_REFUSAL_LIMIT as usize);
        let stored = setup_secret_refusals()
            .lock()
            .unwrap()
            .get(deployment)
            .copied();
        assert_eq!(stored, Some(SETUP_SECRET_REFUSAL_LIMIT));
    }

    // ---- only a recovery-code shape reaches the database -----------------

    #[test]
    fn an_op_prefixed_sixty_four_hex_parses_whatever_noise_surrounds_it() {
        // Built, not hand-counted: a hand-typed 64-hex literal invites an
        // off-by-a-few separate from whether the function is right.
        let raw: [u8; 32] = std::array::from_fn(|i| i as u8);
        let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex.len(), 64);

        // `op_`, exactly as `formatToken` writes it.
        let typed = format!("op_{hex}");
        assert_eq!(parse_recovery_code(typed.as_bytes()), Some(raw));

        // No underscore -- `TOKEN_PREFIX_RE`'s `_?` is optional client-side,
        // so it has to be optional here too.
        let typed = format!("op{hex}");
        assert_eq!(parse_recovery_code(typed.as_bytes()), Some(raw));

        // Upper case, with hyphens and spaces sprinkled through the hex --
        // the same noise `parseToken` discards, wherever it falls.
        let noisy_hex: String = hex
            .to_uppercase()
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if i > 0 && i % 4 == 0 {
                    format!("{} {c}", if i % 8 == 0 { "-" } else { "" })
                } else {
                    c.to_string()
                }
            })
            .collect();
        let typed = format!("OP-{noisy_hex}");
        assert_eq!(parse_recovery_code(typed.as_bytes()), Some(raw));
    }

    #[test]
    fn a_leading_byte_order_mark_is_noise_too() {
        let raw: [u8; 32] = std::array::from_fn(|i| i as u8);
        let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        // A file saved with a BOM, then pasted whole.
        let typed = format!("\u{FEFF}op_{hex}");
        assert_eq!(parse_recovery_code(typed.as_bytes()), Some(raw));
    }

    #[test]
    fn text_without_the_op_shape_never_parses_as_a_recovery_code() {
        // A real setup password, `openssl rand -base64 24` shaped: 32
        // characters, and not hex.
        assert_eq!(
            parse_recovery_code(b"K9mQ2xVzL7pR4wN8jT6yB3hC1dF5sG0k"),
            None
        );
        // Starts with "op" but is not the shape at all.
        assert_eq!(parse_recovery_code(b"operations-manual-forty-two"), None);
        // The right prefix, the wrong length.
        assert_eq!(parse_recovery_code(b"op_3f9c2a7b"), None);
        // The right prefix and length, not hex.
        assert_eq!(
            parse_recovery_code(
                b"op_zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"
            ),
            None
        );
        assert_eq!(parse_recovery_code(b""), None);
    }
}
