//! Configuration, read from the environment once at startup.
//!
//! `43` §5.4's container runs read-only with all capabilities dropped, so the
//! environment is where configuration comes from.
//!
//! 1. **Read it once, at startup, and fail loudly.** An environment variable read
//!    on a request path lets two requests behave differently with no deployment
//!    between them, which makes an incident unreproducible.
//! 2. **The database URL is a [`Secret`]**, so no `{:?}` can print the password
//!    (`secret.rs`, WO-11 §6 G6).

use core::fmt;
use core::time::Duration;

use crate::audit::{SpoolBounds, SyslogTarget};
use crate::keyprovider::KeySource;
use crate::secret::{redact_database_url, Secret};
use crate::sessions::SignInLimits;

/// Everything the server needs to start.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where to listen. `FATHOM_BIND`, default `127.0.0.1:8080`.
    ///
    /// **Loopback, not `0.0.0.0`.** `43` §5.4 puts Caddy in front terminating TLS; a
    /// default on every interface would let a misconfigured deployment serve
    /// plaintext HTTP unnoticed, because it would work.
    pub bind: String,

    /// `DATABASE_URL`. Required; a default would start against the wrong database.
    ///
    /// **This is the RUNTIME role's connection string**
    /// (`docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §15.0): data privileges only, no
    /// ownership, no DDL, no `CREATEROLE`. See [`Config::migrate_database_url`] for
    /// the other half.
    pub database_url: Secret<String>,

    /// The runtime role's password, from the file named by
    /// `FATHOM_DB_PASSWORD_FILE`. Overrides whatever `DATABASE_URL` carries.
    ///
    /// **The application's database password must never appear in the compose file
    /// or the environment** (`docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §0.1, §1.4).
    /// Whoever writes `compose.yaml` holds the Docker socket and is a host-level
    /// attacker. The password is generated at first start into the key volume
    /// (`deploy/init-db/10-app-role.sh`), so "the operator role cannot read design
    /// data" holds against an attacker with the operator credential.
    ///
    /// `None` when unset, the shape tests and local developers use.
    pub database_password: Option<Secret<String>>,

    /// `FATHOM_MIGRATE_DATABASE_URL`. The migration role's connection string: owns
    /// the schema, holds `CREATEROLE`, used once at startup (`migrate::run`) and then
    /// not held (`docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §15.0).
    ///
    /// **`None` is a supported shape, not an error.** The server still starts if the
    /// schema is already at the expected version, and refuses only when it would need
    /// to migrate and cannot. That is checked on the runtime connection by
    /// `migrate::verify_current`, not here.
    pub migrate_database_url: Option<Secret<String>>,

    /// The migration role's password, from `FATHOM_MIGRATE_DB_PASSWORD_FILE`.
    /// Overrides `migrate_database_url`'s, as `database_password` does for
    /// `database_url`, for the same §1.4 reason.
    pub migrate_database_password: Option<Secret<String>>,

    /// `FATHOM_LOG`, default `info`. One level, not a filter expression (see
    /// `deps/decisions/tracing-subscriber.md`).
    pub log_level: LogLevel,

    /// How long `/health` waits for the database before answering unhealthy.
    /// `FATHOM_HEALTH_TIMEOUT_MS`, default 2000.
    pub health_timeout: Duration,

    /// Maximum pooled connections. `FATHOM_DB_POOL_SIZE`, default 8.
    pub pool_size: usize,

    /// Where the `schema/` tree lives. `FATHOM_SCHEMA_ROOT`, default `schema`
    /// (`engine::DEFAULT_ROOT`), relative to the working directory.
    ///
    /// `deploy/Dockerfile`'s runtime stage copies only the binary, so without an
    /// override an operator could not point the server elsewhere.
    pub schema_root: String,

    /// Where the **master key** comes from. `FATHOM_MASTER_KEY`, default
    /// `file:///var/lib/fathom/keys/master.key`.
    ///
    /// ADR-0043 §1 and §3: 32 bytes in a file on the server, owned by the Fathom
    /// user, mode 0400, **in its own volume, not the PostgreSQL volume and not in any
    /// database backup**. `command://` lets any key service plug in without an SDK;
    /// `env://` is supported but discouraged (OWASP: avoid storing keys in
    /// environment variables).
    ///
    /// Parsed at startup, so a mistyped scheme fails before the listener binds.
    pub master_key: KeySource,

    /// Where the **chain master** comes from. `FATHOM_CHAIN_KEY`, default
    /// `file:///var/lib/fathom/keys/chain.key`.
    ///
    /// `docs/PHASE-2-STORAGE-DESIGN.md` §6's B5 fix: distinct from the master
    /// hierarchy, behind the same provider interface, never in PostgreSQL. Being
    /// separate means the ability to verify a history is not the ability to open the
    /// designs.
    pub chain_key: KeySource,

    /// Where **`vault.key`** comes from: the root of Fathom's own copies of the logins people
    /// let it use (the vault's Mode B, ADR-0071). `FATHOM_VAULT_KEY`, default
    /// `file:///var/lib/fathom/keys/vault.key`, generated at first start like the other two.
    /// A key of its own, so the database and the master key together still open no login.
    pub vault_key: KeySource,

    /// ADR-0071 part four. `FATHOM_OUTSIDE_VAULT_CA`: a PEM file of certificates to trust,
    /// beside Mozilla's roots, when reaching a person's outside vault (a home network's own
    /// CA). Unset means Mozilla's roots alone.
    pub outside_vault_ca: Option<std::path::PathBuf>,
    /// `FATHOM_OUTSIDE_VAULT_HOSTS`: comma-separated host names (or `[v6]` literals). When set,
    /// people may connect outside vaults at these hosts only. Unset means any host over HTTPS
    /// whose every address is a public one; a vault on a private network must be listed.
    pub outside_vault_hosts: Option<Vec<String>>,
    /// ADR-0109. `FATHOM_AI_HOSTS`: comma-separated host names (no scheme, port or path; port 443
    /// is used) of OpenAI-compatible servers, a self-hosted one included, that Admin may choose
    /// for Fathom's own AI. Unset offers none. Hosted providers need no entry.
    pub ai_hosts: Vec<String>,
    /// ADR-0109. `FATHOM_AI_DAILY_CALLS`: the most calls Fathom's own AI makes in a day, for the whole
    /// server. 1 to 100000; unset is 100.
    pub ai_daily_calls: u32,
    /// ADR-0109. `FATHOM_AI_CA`: a PEM file of certificates to trust beside Mozilla's roots, for a
    /// self-hosted AI server behind a private CA. There is no switch that skips verification.
    pub ai_ca: Option<std::path::PathBuf>,
    /// ADR-0109 step 4. `FATHOM_AI_PERSON_DAILY_ASKS` (default 20) and `FATHOM_AI_ORG_DAILY_ASKS`
    /// (default 200): the most questions about designs one person, and one organisation, may put to
    /// Fathom's own AI in a day (UTC). 1 to 100000.
    pub ai_person_daily_asks: u32,
    pub ai_org_daily_asks: u32,
    /// ADR-0116. `FATHOM_API_KEY_DAILY` (default 20000, at most 20000) and `FATHOM_API_ORG_DAILY` (default
    /// 100000, at most 100000): the most API calls one key, and one organisation, may make in a day (UTC).
    pub api_key_daily: u32,
    pub api_org_daily: u32,
    /// Sign-off d49. `FATHOM_LOG_SHIPPING_HOSTS`: comma-separated entries, `host` or
    /// `ORGANISATION_ID=host` (a name or IPv4 address, never an IPv6 literal), a Steward may
    /// ship the organisation's trail to; unset offers none.
    /// `FATHOM_LOG_SHIPPING_MAX_AGE_DAYS` (default 7) and `FATHOM_LOG_SHIPPING_MAX_ENTRIES`
    /// (default 100 000 per organisation) bound what waits while a log server is down.
    pub log_ship: crate::log_ship::LogShipConfig,
    /// `FATHOM_PASSBOLT_HELPER`: the Unix socket of the Passbolt helper (`helpers/passbolt/`),
    /// when the operator runs one (the compose `passbolt` profile). Unset means Passbolt is not
    /// offered.
    pub passbolt_helper: Option<std::path::PathBuf>,

    /// Where sealed audit entries are shipped. `FATHOM_AUDIT_SYSLOG`, a bare
    /// `host:port`, TCP, RFC 5424.
    ///
    /// **`None` means spool-only**, not partial failure: entries accumulate in
    /// `audit_spool` and every act still applies.
    /// `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` §9 requires that absence to be
    /// visibly marked `unwitnessed`; the startup log line (`src/main.rs`) is the part
    /// that exists today.
    ///
    /// Parsed at startup, so a mistyped destination fails before the listener binds.
    /// A scheme is REFUSED, not stripped: `audit::TargetError::HasScheme`.
    pub audit_syslog: Option<SyslogTarget>,

    /// Where the access lines (`access_log.rs`: operator console and sign-in
    /// requests, with the client's real address) are also sent. `FATHOM_ACCESS_SYSLOG`,
    /// the same bare `host:port`, TCP, RFC 5424. Separate from the audit destination
    /// because these lines carry addresses and paths and the audit lines carry
    /// neither; the two may name the same server.
    ///
    /// Best effort: a line that cannot be sent is dropped and counted, never spooled.
    /// The sealed history keeps the same addresses (`chains::append_site`).
    pub access_syslog: Option<SyslogTarget>,

    /// §9's two bounds on the audit spool: `FATHOM_AUDIT_SPOOL_MAX_AGE` (seconds,
    /// default 72 hours) and `FATHOM_AUDIT_SPOOL_MAX_BYTES` (default 1 GiB),
    /// *whichever comes first*.
    ///
    /// Parsed here so a malformed bound fails at startup instead of silently
    /// defaulting. `audit::SpoolBounds::from_env` reads the same variables on the
    /// design write path, which has no config handle; same parser.
    pub audit_spool_bounds: SpoolBounds,

    /// §13 item 7's rate limit and lockout, which
    /// `docs/PHASE-2-ADMIN-AND-AUDIT-DESIGN.md` does not specify.
    /// `FATHOM_SIGNIN_WINDOW_SECONDS` (default 900), `FATHOM_SIGNIN_MAX_PER_ACCOUNT`
    /// (failures, default 10), `FATHOM_SIGNIN_MAX_PER_SOURCE` (attempts, default 30).
    ///
    /// Configurable because a deployment behind one NAT differs from one on the open
    /// internet. Parsed at startup, like `audit_spool_bounds`. **A zero is refused**:
    /// it would lock every account out and read as "no limit".
    pub sign_in_limits: SignInLimits,

    /// `FATHOM_SESSION_ADDRESS_CHECK`, default `site`. ADR-0057 decision 7:
    /// `site` ends only the operator plane on an address change and records
    /// it on an account session; `all` ends both; `off` checks neither.
    pub session_address_check: crate::sessions::AddressCheckMode,

    /// Which request header carries the real client address, for the source half of
    /// the sign-in rate limit. `FATHOM_TRUSTED_CLIENT_IP_HEADER`, **unset by
    /// default**.
    ///
    /// Unset means the peer address: a header a client can set is a rate limit a
    /// client can evade. But behind Caddy (`43` §5.4) every request comes from the
    /// proxy, so unset means one source bucket for the site and one attacker
    /// rate-limits everybody. **Set it only when the proxy you control overwrites the
    /// header on every request.** The deployment chooses which failure it is not in.
    pub trusted_client_ip_header: Option<String>,
    /// `FATHOM_TRUSTED_PROXIES`. Addresses and ranges, comma-separated, or the word
    /// `private`, from which the header above is believed; from any other peer it is
    /// ignored and the peer is the address (`src/client_address.rs`). Setting this
    /// without the header selects `X-Forwarded-For`. Setting the header without this
    /// is refused: a header believed from every peer lets any client evade the rate
    /// limit.
    pub trusted_proxies: Vec<String>,
    /// `FATHOM_FORWARDED_HOPS`, default `1`: which entry of the forwarding header,
    /// counted from the right, is the client. `1` is the one the trusted proxy
    /// appended; `2` when that proxy sits behind one more appending hop
    /// (`src/client_address.rs`).
    pub forwarded_hops: usize,

    /// `FATHOM_SINGLE_OPERATOR`. **Retired by ADR-0055 decision 3; still parsed so
    /// the refusal can name what was set.**
    ///
    /// ADR-0055 decision 3 replaced it with `min(2, live independent operators)`
    /// counted off the register. **Nothing reads this field's VALUE for behaviour.**
    /// `main.rs` refuses to start when it is set at all, naming the variable and the
    /// ADR: a stale switch someone believes still works is worse than a refusal.
    ///
    /// Anything but `1`/`true`/`yes` means false, so a fumbled value starts the
    /// server rather than refusing on a typo.
    pub single_operator: bool,

    /// `FATHOM_OPERATOR_NOTICE_ADDRESS`. Where operator notices go, and the address
    /// the first operator is created against on a first start.
    ///
    /// **Read at every start and used only at the first.** No default: an operator
    /// bootstrapped against a guessed address would be unreachable, and admin design
    /// §5.5's notices are how a second operator learns a settings change was
    /// requested.
    pub operator_notice_address: Option<String>,

    /// ADR-0057 decision 1: a temporary setup password, set in `.env`.
    /// `FATHOM_SETUP_PASSWORD`, unset by default. This field only reads it; the
    /// account password policy check and logging are in `main.rs`.
    ///
    /// A [`Secret`]. Not trimmed: the client sends what was typed, so it must match
    /// `.env` exactly. Empty is `None`, since `compose.yaml`'s
    /// `${FATHOM_SETUP_PASSWORD:-}` passes an unset variable as `""`.
    pub setup_password: Option<Secret<String>>,

    /// Where the first operator's enrolment token is written, by a first start and by
    /// `fathom-server reissue-bootstrap-token`. `FATHOM_BOOTSTRAP_TOKEN_FILE`,
    /// default [`DEFAULT_BOOTSTRAP_TOKEN_FILE`].
    ///
    /// **Chosen by the deployment, not derived from the master key's path.**
    /// ADR-0043 §3 gives the key its own volume, mounted READ-ONLY on the server, so
    /// a derived path pointed at a filesystem this process cannot write: the first
    /// operator existed with a token nobody could read and the server exited.
    ///
    /// **The default is deliberately outside the key volume**, for the same reason.
    /// It is relative to the working directory; in a read-only container (`43` §5.4)
    /// it fails loudly at the write, with the path in the message, rather than
    /// quietly leaving a bearer token somewhere unannounced. The shipped
    /// `compose.yaml` sets it to a writable volume.
    pub bootstrap_token_file: String,

    /// `FATHOM_FIRMWARE_DIR`. Where staged firmware images live (ADR-0045).
    ///
    /// **Absent means the feature is off and its routes are not mounted**, not
    /// mounted and failing: a route that answers is a route an attacker can probe.
    pub firmware_dir: Option<String>,
    /// True when `firmware_dir` is [`DEFAULT_FIRMWARE_DIR`] because `FATHOM_FIRMWARE_DIR` was
    /// unset or empty (owner, 2026-11-01: firmware is not set up in a file). A defaulted folder
    /// that does not exist means firmware is off, quietly, as on a host with no image; one that was
    /// named and does not exist refuses the start.
    pub firmware_dir_defaulted: bool,
    /// `FATHOM_CLIENT_ROOT`. A directory of built web client files, served for every
    /// path no API route claims (`src/client.rs`). The image sets `/srv/www`.
    /// **Absent means API only**, which is what the Vite dev server wants.
    pub client_root: Option<String>,
    /// `FATHOM_ADMIN_HOSTS`. Comma-separated host names on which the operator console
    /// (`/admin/*`, `/enrolment/operator`) answers; on any other host those paths are
    /// 404 (`src/admin_exposure.rs`). Empty means every host.
    pub admin_hosts: Vec<String>,
    /// `FATHOM_ADMIN_SOURCES`. Comma-separated addresses and CIDR ranges the operator
    /// console may be used from, judged as the rate limiter judges a client address
    /// (`FATHOM_TRUSTED_CLIENT_IP_HEADER`, else the peer). Empty means every address.
    /// Refused at startup if an entry does not parse.
    pub admin_sources: Vec<String>,

    /// `FATHOM_FIRMWARE_MAX_BYTES`. The largest image that may be staged. A fetch
    /// streams, so this is disk, not memory. Default two gibibytes.
    pub firmware_max_bytes: u64,

    /// `FATHOM_FIRMWARE_ORGANISATION_MAX_BYTES`. What one organisation's staged and
    /// arriving images may add up to. Default twenty gibibytes (sign-off r62).
    pub firmware_organisation_max_bytes: u64,

    /// `FATHOM_FIRMWARE_TOTAL_MAX_BYTES`. What every image file in the staging
    /// directory may add up to. Default fifty gibibytes. Set it below what the
    /// volume holds, so firmware can never fill a disk the database shares.
    pub firmware_total_max_bytes: u64,

    /// `FATHOM_FIRMWARE_FETCH_BASE_URL`. **The origin a SWITCH can reach**, often not
    /// the one an operator's browser used.
    ///
    /// The server cannot discover it: behind a proxy, NAT or management VLAN, the
    /// address a request arrived on says nothing about what a device can resolve. It
    /// is rendered into the `file copy` line an operator pastes into a switch, so a
    /// wrong value fails visibly on the device. Required whenever `firmware_dir` is
    /// set.
    pub firmware_fetch_base_url: Option<String>,

    /// ADR-0072 decision 13: the AI connector. `FATHOM_AI_PUBLIC_URL`, the address AI apps
    /// reach this server at (`https://`, or `http://` to a loopback host); unset means no
    /// `/mcp` and no `/oauth/*` at all. `FATHOM_AI_SIGN_IN_URL`, where a person's browser
    /// signs in when that is a company address the app cannot reach (default: the public
    /// one). `FATHOM_AI_CLAUDE_RANGES`, the addresses Claude's hosted apps call from
    /// (unset or empty: Anthropic's published `160.79.104.0/21`; `off` switches the check
    /// off).
    /// A malformed value is refused at startup.
    pub ai_connector: Option<crate::oauth::Connector>,

    /// ADR-0078: `FATHOM_TERMIX_URL`, the one Termix whose origin the client may call
    /// (`https://`, or `http://` to a loopback host; an origin, no path). Unset means no Termix
    /// buttons and the content security policy unchanged. A malformed value is refused at
    /// startup, because it is written into a response header.
    pub termix: Option<crate::termix::Termix>,

    /// ADR-0082 §4.4: `FATHOM_DEVICE_READ=on` lets this server read devices at all, through the
    /// reader helper whose Unix socket is `FATHOM_DEVICE_READER` (default
    /// `/run/fathom-reader/reader.sock`, the compose `reader` profile). Unset, empty or `off`
    /// means no organisation can turn reading on and nothing is sent to the reader. Any other
    /// value is refused at startup, so a typo never reads as on.
    pub device_reader: Option<std::path::PathBuf>,

    /// ADR-0085: `FATHOM_PUBLIC_URL`, the address people open Fathom at (`https://`, or
    /// `http://` to a loopback host; an origin, no path). Every link in a mail is built from
    /// it, never from a request's `Host`. Unset means no mail with a link is written: no reset
    /// by mail and no invitation by mail. A malformed value is refused at startup.
    pub public_url: Option<String>,

    /// ADR-0085 decision 10: `FATHOM_SMTP_CA`, a PEM file of certificates to trust for the
    /// mail relay beside Mozilla's roots, for a relay with a private CA.
    pub smtp_ca: Option<std::path::PathBuf>,
}

/// ADR-0043 §9's path, as stated in the operator's register: the master key is 32
/// bytes in `/var/lib/fathom/keys/master.key`, readable only by the `fathom` user,
/// not in the database, an environment variable, or any backup Fathom takes.
pub const DEFAULT_MASTER_KEY: &str = "file:///var/lib/fathom/keys/master.key";

/// The chain master's default path: beside the master key, deliberately a
/// different file.
pub const DEFAULT_CHAIN_KEY: &str = "file:///var/lib/fathom/keys/chain.key";

/// Where the first operator's enrolment token goes by default: the working
/// directory.
///
/// **Not in the key volume**, though the token is as sensitive as what lives
/// there while it is live. That volume is read-only to the server in the shipped
/// deployment (ADR-0043 §3), so a default inside it would fail where it matters.
/// See [`Config::bootstrap_token_file`].
pub const DEFAULT_BOOTSTRAP_TOKEN_FILE: &str = "first-operator-token";

/// Two gibibytes. A Junos install package is one to two gigabytes.
/// Where the image keeps staged firmware (`deploy/Dockerfile`, the `firmware` volume's mount).
pub const DEFAULT_FIRMWARE_DIR: &str = "/var/lib/fathom/firmware";

pub const DEFAULT_FIRMWARE_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// The five levels `tracing` has, parsed by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "error" => Some(Self::Error),
            "warn" | "warning" => Some(Self::Warn),
            "info" => Some(Self::Info),
            "debug" => Some(Self::Debug),
            "trace" => Some(Self::Trace),
            _ => None,
        }
    }

    /// The `tracing` level this names.
    pub fn to_tracing(self) -> tracing::Level {
        match self {
            Self::Error => tracing::Level::ERROR,
            Self::Warn => tracing::Level::WARN,
            Self::Info => tracing::Level::INFO,
            Self::Debug => tracing::Level::DEBUG,
            Self::Trace => tracing::Level::TRACE,
        }
    }
}

/// Why the configuration could not be read.
///
/// **No variant carries a value read from the environment.** An error type is
/// likely to be formatted into a log line, and `DATABASE_URL` is one of the
/// values it would describe.
#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// `DATABASE_URL` is unset or empty.
    NoDatabaseUrl,
    /// A variable was set to something unparseable. The variable is named; **its
    /// value is not**.
    Unparseable { variable: &'static str },
    /// `FATHOM_TRUSTED_CLIENT_IP_HEADER` without `FATHOM_TRUSTED_PROXIES`: a header
    /// believed from every peer is an address any client chooses.
    HeaderWithoutProxies,
    /// `FATHOM_DB_PASSWORD_FILE` is set and the file could not be read, or held
    /// nothing. **Refusing to start is the only correct shape**: falling back to the
    /// password in `DATABASE_URL` (none, in the shipped deployment) would report a
    /// connection failure naming the wrong cause.
    UnreadableDbPasswordFile,
    /// `FATHOM_MIGRATE_DB_PASSWORD_FILE` is set and unreadable or empty. Same
    /// reasoning as [`ConfigError::UnreadableDbPasswordFile`], for the migration
    /// role.
    UnreadableMigrateDbPasswordFile,
}

/// A comma-separated list of host names (or `[v6]` literals), lower-cased; `None` when unset.
/// Each must read back as the host of `https://<host>`, so no scheme, path, port or user name.
fn host_list<F>(get: &F, variable: &'static str) -> Result<Option<Vec<String>>, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    let Some(v) = get(variable).filter(|v| !v.trim().is_empty()) else {
        return Ok(None);
    };
    let hosts: Vec<String> = v
        .split(',')
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect();
    if hosts.iter().any(|h| {
        crate::vault_outside::OutsideUrl::parse(&format!("https://{h}")).map_or(true, |u| {
            &u.host != h || u.port != 443 || !u.prefix.is_empty()
        })
    }) {
        return Err(ConfigError::Unparseable { variable });
    }
    Ok(Some(hosts))
}

/// `FATHOM_LOG_SHIPPING_HOSTS` (sign-off d49): entries `host` or `ORGANISATION_ID=host`, the
/// host bare (no scheme, port or path) and a name or IPv4 address; an IPv6 literal is refused
/// here rather than accepted and never reached. An organisation id is 26 Crockford characters.
fn ship_host_list<F>(get: &F) -> Result<Vec<String>, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    const VARIABLE: &str = "FATHOM_LOG_SHIPPING_HOSTS";
    let Some(v) = get(VARIABLE).filter(|v| !v.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for entry in v.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let (org, host) = match entry.split_once('=') {
            None => (None, entry.to_ascii_lowercase()),
            Some((org, host)) => (
                Some(org.trim().to_ascii_uppercase()),
                host.trim().to_ascii_lowercase(),
            ),
        };
        let org_ok = org.as_ref().is_none_or(|o| {
            o.len() == 26
                && o.bytes().all(|b| {
                    b.is_ascii_digit() || (b.is_ascii_uppercase() && !b"ILOU".contains(&b))
                })
        });
        let host_ok = !host.starts_with('[')
            && crate::vault_outside::OutsideUrl::parse(&format!("https://{host}"))
                .is_ok_and(|u| u.host == host && u.port == 443 && u.prefix.is_empty());
        if !org_ok || !host_ok {
            return Err(ConfigError::Unparseable { variable: VARIABLE });
        }
        out.push(match org {
            None => host,
            Some(o) => format!("{o}={host}"),
        });
    }
    Ok(out)
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoDatabaseUrl => f.write_str(
                "DATABASE_URL is not set. There is no default: a server that starts \
                 against the wrong database is worse than one that does not start.",
            ),
            Self::HeaderWithoutProxies => f.write_str(
                "FATHOM_TRUSTED_CLIENT_IP_HEADER is set but FATHOM_TRUSTED_PROXIES is not. A \
                 forwarding header believed from every peer is an address any client chooses; \
                 name the proxy that writes it, or unset the header and the peer is the address.",
            ),
            Self::Unparseable { variable } => write!(
                f,
                "{variable} is set to something this program cannot parse. \
                 Its value is not shown here on purpose."
            ),
            Self::UnreadableDbPasswordFile => f.write_str(
                "FATHOM_DB_PASSWORD_FILE is set and the file behind it could not be read, or \
                 was empty. The application's database password is generated at first start \
                 into the key volume rather than typed into the compose file -- see \
                 deploy/init-db/10-app-role.sh. Refusing to start rather than falling back to \
                 a password from somewhere else.",
            ),
            Self::UnreadableMigrateDbPasswordFile => f.write_str(
                "FATHOM_MIGRATE_DB_PASSWORD_FILE is set and the file behind it could not be \
                 read, or was empty. The migration role's database password is generated at \
                 first start into the key volume rather than typed into the compose file -- see \
                 deploy/init-db/10-app-role.sh. Refusing to start rather than falling back to \
                 a password from somewhere else.",
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Read from the process environment and the one file it may point at.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup_and_files(
            |key| std::env::var(key).ok(),
            |path| std::fs::read_to_string(path).ok(),
        )
    }

    /// Read from an arbitrary lookup, so tests do not mutate the global, racy process
    /// environment.
    ///
    /// **Reads no file.** `FATHOM_DB_PASSWORD_FILE` is refused here, not ignored: a
    /// test setting it would silently prove the opposite of what it says.
    pub fn from_lookup<F>(get: F) -> Result<Self, ConfigError>
    where
        F: Fn(&str) -> Option<String>,
    {
        Self::from_lookup_and_files(get, |_| None)
    }

    /// Read from an arbitrary lookup and file reader. The reader returns `None` for
    /// "could not read it", which becomes [`ConfigError::UnreadableDbPasswordFile`],
    /// never a silent fallback.
    pub fn from_lookup_and_files<F, R>(get: F, read: R) -> Result<Self, ConfigError>
    where
        F: Fn(&str) -> Option<String>,
        R: Fn(&str) -> Option<String>,
    {
        let database_url = get("DATABASE_URL")
            .filter(|v| !v.trim().is_empty())
            .ok_or(ConfigError::NoDatabaseUrl)?;

        let bind = get("FATHOM_BIND")
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "127.0.0.1:8080".to_string());

        let log_level = match get("FATHOM_LOG").filter(|v| !v.trim().is_empty()) {
            None => LogLevel::Info,
            Some(v) => LogLevel::parse(&v).ok_or(ConfigError::Unparseable {
                variable: "FATHOM_LOG",
            })?,
        };

        let health_timeout = match get("FATHOM_HEALTH_TIMEOUT_MS").filter(|v| !v.trim().is_empty())
        {
            None => Duration::from_millis(2000),
            Some(v) => v
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|ms| *ms > 0)
                .map(Duration::from_millis)
                .ok_or(ConfigError::Unparseable {
                    variable: "FATHOM_HEALTH_TIMEOUT_MS",
                })?,
        };

        let pool_size = match get("FATHOM_DB_POOL_SIZE").filter(|v| !v.trim().is_empty()) {
            None => 8,
            Some(v) => v.trim().parse::<usize>().ok().filter(|n| *n > 0).ok_or(
                ConfigError::Unparseable {
                    variable: "FATHOM_DB_POOL_SIZE",
                },
            )?,
        };

        let schema_root = get("FATHOM_SCHEMA_ROOT")
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| crate::engine::DEFAULT_ROOT.to_string());

        let master_key = KeySource::parse(
            &get("FATHOM_MASTER_KEY")
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_MASTER_KEY.to_string()),
        )
        .map_err(|_| ConfigError::Unparseable {
            variable: "FATHOM_MASTER_KEY",
        })?;

        let chain_key = KeySource::parse(
            &get("FATHOM_CHAIN_KEY")
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_CHAIN_KEY.to_string()),
        )
        .map_err(|_| ConfigError::Unparseable {
            variable: "FATHOM_CHAIN_KEY",
        })?;

        let vault_key = KeySource::parse(
            &get("FATHOM_VAULT_KEY")
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| crate::vault_fathom::DEFAULT_VAULT_KEY.to_string()),
        )
        .map_err(|_| ConfigError::Unparseable {
            variable: "FATHOM_VAULT_KEY",
        })?;

        let outside_vault_ca = get("FATHOM_OUTSIDE_VAULT_CA")
            .filter(|v| !v.trim().is_empty())
            .map(|v| std::path::PathBuf::from(v.trim()));
        let outside_vault_hosts = host_list(&get, "FATHOM_OUTSIDE_VAULT_HOSTS")?;
        let ai_hosts = host_list(&get, "FATHOM_AI_HOSTS")?.unwrap_or_default();
        let ask_cap = |variable: &'static str, default: u32| -> Result<u32, ConfigError> {
            match get(variable).filter(|v| !v.trim().is_empty()) {
                None => Ok(default),
                Some(v) => v
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|n| (1..=100_000).contains(n))
                    .ok_or(ConfigError::Unparseable { variable }),
            }
        };
        let ai_person_daily_asks = ask_cap("FATHOM_AI_PERSON_DAILY_ASKS", 20)?;
        let ai_org_daily_asks = ask_cap("FATHOM_AI_ORG_DAILY_ASKS", 200)?;
        let api_key_daily = ask_cap("FATHOM_API_KEY_DAILY", 20_000)?;
        if api_key_daily > 20_000 {
            return Err(ConfigError::Unparseable {
                variable: "FATHOM_API_KEY_DAILY",
            });
        }
        let api_org_daily = ask_cap("FATHOM_API_ORG_DAILY", 100_000)?;
        let ai_ca = get("FATHOM_AI_CA")
            .filter(|v| !v.trim().is_empty())
            .map(|v| std::path::PathBuf::from(v.trim()));
        let ai_daily_calls = match get("FATHOM_AI_DAILY_CALLS").filter(|v| !v.trim().is_empty()) {
            None => 100,
            Some(v) => v
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=100_000).contains(n))
                .ok_or(ConfigError::Unparseable {
                    variable: "FATHOM_AI_DAILY_CALLS",
                })?,
        };

        // Sign-off d49: the hosts a Steward may ship the trail to. None listed, none offered.
        let log_ship = {
            let defaults = crate::log_ship::LogShipConfig::default();
            let positive = |variable: &'static str| -> Result<Option<i64>, ConfigError> {
                match get(variable).filter(|v| !v.trim().is_empty()) {
                    None => Ok(None),
                    Some(v) => v
                        .trim()
                        .parse::<i64>()
                        .ok()
                        .filter(|n| *n > 0)
                        .map(Some)
                        .ok_or(ConfigError::Unparseable { variable }),
                }
            };
            crate::log_ship::LogShipConfig {
                hosts: ship_host_list(&get)?,
                max_age: positive("FATHOM_LOG_SHIPPING_MAX_AGE_DAYS")?
                    .map(|d| std::time::Duration::from_secs(d.min(3650) as u64 * 86_400))
                    .unwrap_or(defaults.max_age),
                max_entries: positive("FATHOM_LOG_SHIPPING_MAX_ENTRIES")?
                    .unwrap_or(defaults.max_entries),
                // Never from the environment: loopback stays refused on a real server.
                loopback: false,
            }
        };

        let passbolt_helper = get("FATHOM_PASSBOLT_HELPER")
            .filter(|v| !v.trim().is_empty())
            .map(|v| std::path::PathBuf::from(v.trim()));

        // No default, and absence is not an error: no destination means spool-only. A
        // MALFORMED one is an error, or the server would start, report healthy and ship
        // nothing.
        let audit_syslog = match get("FATHOM_AUDIT_SYSLOG").filter(|v| !v.trim().is_empty()) {
            None => None,
            Some(v) => Some(
                SyslogTarget::parse(&v).map_err(|_| ConfigError::Unparseable {
                    variable: "FATHOM_AUDIT_SYSLOG",
                })?,
            ),
        };

        let access_syslog = match get("FATHOM_ACCESS_SYSLOG").filter(|v| !v.trim().is_empty()) {
            None => None,
            Some(v) => Some(
                SyslogTarget::parse(&v).map_err(|_| ConfigError::Unparseable {
                    variable: "FATHOM_ACCESS_SYSLOG",
                })?,
            ),
        };

        // Both bounds, or the §9 defaults. A malformed value is refused here and
        // nowhere else; the design write path falls back to the default rather than fail
        // a write, since a running server has passed this check.
        let audit_spool_bounds = SpoolBounds::from_lookup(&get)
            .map_err(|variable| ConfigError::Unparseable { variable })?;

        let sign_in_limits = SignInLimits::from_lookup(&get)
            .map_err(|variable| ConfigError::Unparseable { variable })?;

        let session_address_check =
            match get("FATHOM_SESSION_ADDRESS_CHECK").filter(|v| !v.trim().is_empty()) {
                None => crate::sessions::AddressCheckMode::default(),
                Some(v) => crate::sessions::AddressCheckMode::parse(&v).ok_or(
                    ConfigError::Unparseable {
                        variable: "FATHOM_SESSION_ADDRESS_CHECK",
                    },
                )?,
            };

        // `FATHOM_FIRMWARE=off` turns firmware off. Otherwise an unset or EMPTY
        // `FATHOM_FIRMWARE_DIR` means the image's own folder: a compose text pasted into a
        // front end before 2026-11-01 sets it empty, and that must not turn firmware off.
        let firmware_off = get("FATHOM_FIRMWARE")
            .map(|v| v.trim().to_ascii_lowercase())
            .is_some_and(|v| v == "off");
        let named_firmware_dir = get("FATHOM_FIRMWARE_DIR")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let firmware_dir_defaulted = !firmware_off && named_firmware_dir.is_none();
        let firmware_dir = if firmware_off {
            None
        } else {
            Some(named_firmware_dir.unwrap_or_else(|| DEFAULT_FIRMWARE_DIR.to_string()))
        };
        let client_root = get("FATHOM_CLIENT_ROOT")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let admin_hosts: Vec<String> = get("FATHOM_ADMIN_HOSTS")
            .unwrap_or_default()
            .split(',')
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect();
        let admin_sources: Vec<String> = get("FATHOM_ADMIN_SOURCES")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if admin_sources
            .iter()
            .any(|s| crate::admin_exposure::Cidr::parse(s).is_none())
        {
            return Err(ConfigError::Unparseable {
                variable: "FATHOM_ADMIN_SOURCES",
            });
        }
        let firmware_fetch_base_url = get("FATHOM_FIRMWARE_FETCH_BASE_URL")
            .map(|v| v.trim().trim_end_matches('/').to_string())
            .filter(|v| !v.is_empty());
        let firmware_max_bytes =
            match get("FATHOM_FIRMWARE_MAX_BYTES").filter(|v| !v.trim().is_empty()) {
                None => DEFAULT_FIRMWARE_MAX_BYTES,
                Some(v) => v.trim().parse::<u64>().ok().filter(|n| *n > 0).ok_or(
                    ConfigError::Unparseable {
                        variable: "FATHOM_FIRMWARE_MAX_BYTES",
                    },
                )?,
            };
        let byte_limit = |variable: &'static str, default: u64| -> Result<u64, ConfigError> {
            match get(variable).filter(|v| !v.trim().is_empty()) {
                None => Ok(default),
                Some(v) => v
                    .trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or(ConfigError::Unparseable { variable }),
            }
        };
        let firmware_organisation_max_bytes = byte_limit(
            "FATHOM_FIRMWARE_ORGANISATION_MAX_BYTES",
            crate::firmware::DEFAULT_ORGANISATION_MAX_BYTES,
        )?;
        let firmware_total_max_bytes = byte_limit(
            "FATHOM_FIRMWARE_TOTAL_MAX_BYTES",
            crate::firmware::DEFAULT_TOTAL_MAX_BYTES,
        )?;
        // A firmware directory with no download address is allowed (owner, 2026-11-01:
        // firmware is set on the server, not in a file). The admin names the address on
        // Admin › Firmware; until someone does, a download link is refused with a 409
        // that says where to set it, and the page says so.

        let operator_notice_address = get("FATHOM_OPERATOR_NOTICE_ADDRESS")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        // Filtered on emptiness (compose passes an unset variable as `""`), not trimmed:
        // it must match `.env` exactly.
        let setup_password = get("FATHOM_SETUP_PASSWORD")
            .filter(|v| !v.is_empty())
            .map(Secret::new);

        // Trimmed; an all-whitespace value falls back to the default, as
        // `FATHOM_SCHEMA_ROOT` does, so a blank template never makes a file called " ".
        let bootstrap_token_file = get("FATHOM_BOOTSTRAP_TOKEN_FILE")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_BOOTSTRAP_TOKEN_FILE.to_string());

        let single_operator = matches!(
            get("FATHOM_SINGLE_OPERATOR")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "1" | "true" | "yes"
        );

        let trusted_client_ip_header = get("FATHOM_TRUSTED_CLIENT_IP_HEADER")
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty());
        let trusted_proxies: Vec<String> = get("FATHOM_TRUSTED_PROXIES")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if crate::client_address::parse_trusted_proxies(&trusted_proxies.join(",")).is_err() {
            return Err(ConfigError::Unparseable {
                variable: "FATHOM_TRUSTED_PROXIES",
            });
        }
        let trusted_client_ip_header = match (trusted_client_ip_header, trusted_proxies.is_empty())
        {
            (None, false) => Some("X-Forwarded-For".to_string()),
            (Some(_), true) => return Err(ConfigError::HeaderWithoutProxies),
            (h, _) => h,
        };
        let forwarded_hops = match get("FATHOM_FORWARDED_HOPS").filter(|v| !v.trim().is_empty()) {
            None => 1,
            Some(v) => match v.trim().parse::<usize>() {
                Ok(n) if n >= 1 => n,
                _ => {
                    return Err(ConfigError::Unparseable {
                        variable: "FATHOM_FORWARDED_HOPS",
                    })
                }
            },
        };

        let ai_connector = match get("FATHOM_AI_PUBLIC_URL").filter(|v| !v.trim().is_empty()) {
            None => None,
            Some(public) => Some(
                crate::oauth::Connector::new(
                    public.trim(),
                    get("FATHOM_AI_SIGN_IN_URL").as_deref(),
                    get("FATHOM_AI_CLAUDE_RANGES").as_deref(),
                )
                .map_err(|variable| ConfigError::Unparseable { variable })?,
            ),
        };

        let termix = match get("FATHOM_TERMIX_URL").filter(|v| !v.trim().is_empty()) {
            None => None,
            Some(v) => Some(
                crate::termix::Termix::parse(&v)
                    .map_err(|variable| ConfigError::Unparseable { variable })?,
            ),
        };

        let device_reader = crate::device_read::reader_from(
            get("FATHOM_DEVICE_READ").as_deref(),
            get("FATHOM_DEVICE_READER").as_deref(),
        )
        .map_err(|variable| ConfigError::Unparseable { variable })?;

        let public_url = match get("FATHOM_PUBLIC_URL").filter(|v| !v.trim().is_empty()) {
            None => None,
            Some(v) => {
                crate::mail::check_public_url(v.trim()).map_err(|_| ConfigError::Unparseable {
                    variable: "FATHOM_PUBLIC_URL",
                })?;
                Some(v.trim().trim_end_matches('/').to_string())
            }
        };
        let smtp_ca = get("FATHOM_SMTP_CA")
            .filter(|v| !v.trim().is_empty())
            .map(|v| std::path::PathBuf::from(v.trim()));

        // Trailing newline trimmed (a shell script wrote the file); otherwise the
        // password is taken exactly as generated.
        let database_password =
            match get("FATHOM_DB_PASSWORD_FILE").filter(|v| !v.trim().is_empty()) {
                None => None,
                Some(path) => {
                    let value = read(path.trim())
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                        .ok_or(ConfigError::UnreadableDbPasswordFile)?;
                    Some(Secret::new(value))
                }
            };

        // No default and no fallback: unlike `DATABASE_URL`, absence is fine. See
        // `main.rs`'s startup sequence and `migrate::verify_current`.
        let migrate_database_url = get("FATHOM_MIGRATE_DATABASE_URL")
            .filter(|v| !v.trim().is_empty())
            .map(Secret::new);

        let migrate_database_password =
            match get("FATHOM_MIGRATE_DB_PASSWORD_FILE").filter(|v| !v.trim().is_empty()) {
                None => None,
                Some(path) => {
                    let value = read(path.trim())
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                        .ok_or(ConfigError::UnreadableMigrateDbPasswordFile)?;
                    Some(Secret::new(value))
                }
            };

        Ok(Self {
            bind,
            database_url: Secret::new(database_url),
            database_password,
            migrate_database_url,
            migrate_database_password,
            log_level,
            health_timeout,
            pool_size,
            schema_root,
            master_key,
            chain_key,
            vault_key,
            outside_vault_ca,
            outside_vault_hosts,
            ai_hosts,
            ai_daily_calls,
            ai_ca,
            ai_person_daily_asks,
            ai_org_daily_asks,
            api_key_daily,
            api_org_daily,
            log_ship,
            passbolt_helper,
            audit_syslog,
            access_syslog,
            audit_spool_bounds,
            sign_in_limits,
            session_address_check,
            trusted_client_ip_header,
            trusted_proxies,
            forwarded_hops,
            single_operator,
            operator_notice_address,
            setup_password,
            bootstrap_token_file,
            firmware_dir,
            firmware_dir_defaulted,
            client_root,
            admin_hosts,
            admin_sources,
            firmware_max_bytes,
            firmware_organisation_max_bytes,
            firmware_total_max_bytes,
            firmware_fetch_base_url,
            ai_connector,
            termix,
            device_reader,
            public_url,
            smtp_ca,
        })
    }

    /// The database URL with its password removed, for a log line. An operator needs
    /// to know **which** database was unreachable. `redact_database_url` fails safe.
    pub fn database_for_logging(&self) -> String {
        redact_database_url(self.database_url.expose())
    }

    /// The migration database URL with its password removed, for a log line. `None`
    /// when none was configured; logging that is `main.rs`'s job.
    pub fn migrate_database_for_logging(&self) -> Option<String> {
        self.migrate_database_url
            .as_ref()
            .map(|url| redact_database_url(url.expose()))
    }

    /// The password the runtime role is given at startup: the password file's when
    /// set, otherwise the one in `DATABASE_URL` (a from-source start).
    pub fn runtime_login_password(&self) -> Option<Secret<String>> {
        if let Some(password) = &self.database_password {
            return Some(password.clone());
        }
        let parsed: tokio_postgres::Config = self.database_url.expose().parse().ok()?;
        parsed
            .get_password()
            .map(|p| Secret::new(String::from_utf8_lossy(p).into_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_string())
        }
    }

    /// Sign-off d49: no log server unless the operator lists one; a scheme, port or path in the
    /// list is refused rather than read as part of a host.
    #[test]
    fn log_shipping_hosts_are_the_operators_and_bare() {
        let db = ("DATABASE_URL", "postgres://fathom_app:x@db:5432/fathom");
        let none = Config::from_lookup(env(&[db])).unwrap();
        assert!(none.log_ship.hosts.is_empty());
        assert_eq!(none.log_ship.max_entries, 100_000);
        let listed = Config::from_lookup(env(&[
            db,
            (
                "FATHOM_LOG_SHIPPING_HOSTS",
                " Logs.Example.org, 01jabc0000000000000000000a=Ours.example.org ",
            ),
            ("FATHOM_LOG_SHIPPING_MAX_AGE_DAYS", "2"),
        ]))
        .unwrap();
        assert_eq!(
            listed.log_ship.hosts,
            [
                "logs.example.org",
                "01JABC0000000000000000000A=ours.example.org"
            ]
        );
        assert_eq!(listed.log_ship.max_age.as_secs(), 2 * 86_400);
        for bad in [
            "tls://logs.example.org",
            "logs.example.org:6514",
            "logs.example.org/x",
            "a@b",
            "[2001:db8::5]",
            "not-an-org=logs.example.org",
        ] {
            assert!(
                Config::from_lookup(env(&[db, ("FATHOM_LOG_SHIPPING_HOSTS", bad)])).is_err(),
                "{bad}"
            );
        }
        assert!(Config::from_lookup(env(&[db, ("FATHOM_LOG_SHIPPING_MAX_ENTRIES", "0")])).is_err());
    }

    #[test]
    fn the_runtime_login_takes_the_url_password_when_there_is_no_file() {
        let c = Config::from_lookup(env(&[(
            "DATABASE_URL",
            "postgres://fathom_app:from-url@127.0.0.1:5432/fathom",
        )]))
        .unwrap();
        let password = c.runtime_login_password().expect("the URL carries one");
        assert_eq!(password.expose(), "from-url");
    }

    #[test]
    fn the_password_file_wins_over_the_url() {
        let c = Config::from_lookup_and_files(
            env(&[
                (
                    "DATABASE_URL",
                    "postgres://fathom_app:from-url@db:5432/fathom",
                ),
                ("FATHOM_DB_PASSWORD_FILE", "/keys/db_app.pw"),
            ]),
            |_| Some("from-file\n".to_string()),
        )
        .unwrap();
        let password = c.runtime_login_password().expect("the file carries one");
        assert_eq!(password.expose(), "from-file");
    }

    #[test]
    fn no_file_and_no_url_password_means_none() {
        let c = Config::from_lookup(env(&[("DATABASE_URL", "postgres://fathom_app@db/fathom")]))
            .unwrap();
        assert!(c.runtime_login_password().is_none());
    }

    #[test]
    fn the_defaults_are_the_documented_ones() {
        let c = Config::from_lookup(env(&[("DATABASE_URL", "postgres://u@h/db")])).unwrap();
        assert_eq!(c.bind, "127.0.0.1:8080");
        assert_eq!(c.log_level, LogLevel::Info);
        assert_eq!(c.health_timeout, Duration::from_millis(2000));
        assert_eq!(c.pool_size, 8);
        assert_eq!(c.schema_root, "schema");
    }

    #[test]
    fn the_session_address_check_defaults_to_site_and_parses_its_three_words() {
        let c = Config::from_lookup(env(&[("DATABASE_URL", "postgres://u@h/db")])).unwrap();
        assert_eq!(
            c.session_address_check,
            crate::sessions::AddressCheckMode::Site
        );

        for (word, mode) in [
            ("site", crate::sessions::AddressCheckMode::Site),
            ("all", crate::sessions::AddressCheckMode::All),
            ("off", crate::sessions::AddressCheckMode::Off),
            ("ALL", crate::sessions::AddressCheckMode::All),
        ] {
            let c = Config::from_lookup(env(&[
                ("DATABASE_URL", "postgres://u@h/db"),
                ("FATHOM_SESSION_ADDRESS_CHECK", word),
            ]))
            .unwrap();
            assert_eq!(c.session_address_check, mode, "{word}");
        }

        let err = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_SESSION_ADDRESS_CHECK", "sometimes"),
        ]))
        .unwrap_err();
        assert!(
            matches!(
                err,
                ConfigError::Unparseable {
                    variable: "FATHOM_SESSION_ADDRESS_CHECK"
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn firmware_needs_only_its_folder_and_the_address_can_come_from_the_admin() {
        // Owner, 2026-11-01: firmware is set on the server, not in a file. A folder with no
        // address starts; Admin › Firmware names the address.
        let c = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_FIRMWARE_DIR", "/var/lib/fathom/firmware"),
        ]))
        .unwrap();
        assert_eq!(c.firmware_dir.as_deref(), Some("/var/lib/fathom/firmware"));
        assert!(c.firmware_fetch_base_url.is_none());

        // The trailing slash is normalised because the URL is rendered into a command.
        let c = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_FIRMWARE_DIR", "/var/lib/fathom/firmware"),
            ("FATHOM_FIRMWARE_FETCH_BASE_URL", "https://fathom.example/"),
        ]))
        .unwrap();
        assert_eq!(
            c.firmware_fetch_base_url.as_deref(),
            Some("https://fathom.example")
        );
        assert_eq!(c.firmware_max_bytes, DEFAULT_FIRMWARE_MAX_BYTES);
        assert_eq!(
            c.firmware_organisation_max_bytes,
            crate::firmware::DEFAULT_ORGANISATION_MAX_BYTES
        );
        assert_eq!(
            c.firmware_total_max_bytes,
            crate::firmware::DEFAULT_TOTAL_MAX_BYTES
        );

        // Unset or empty: the image's own folder, marked as defaulted, so a host without
        // it starts with firmware off rather than refusing (owner, 2026-11-01). Empty is
        // what a compose text pasted before then passes.
        for lookup in [
            env(&[("DATABASE_URL", "postgres://u@h/db")]),
            env(&[
                ("DATABASE_URL", "postgres://u@h/db"),
                ("FATHOM_FIRMWARE_DIR", ""),
            ]),
        ] {
            let c = Config::from_lookup(lookup).unwrap();
            assert_eq!(c.firmware_dir.as_deref(), Some(DEFAULT_FIRMWARE_DIR));
            assert!(c.firmware_dir_defaulted);
        }

        // Named: not defaulted, so a missing folder refuses the start.
        let named = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_FIRMWARE_DIR", "/srv/firmware"),
        ]))
        .unwrap();
        assert!(!named.firmware_dir_defaulted);

        // `FATHOM_FIRMWARE=off` is the one way to turn it off.
        let off = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_FIRMWARE", "off"),
        ]))
        .unwrap();
        assert!(off.firmware_dir.is_none());
    }

    #[test]
    fn single_operator_mode_is_off_unless_it_is_asked_for_unambiguously() {
        // The safe value is what a fumbled setting gives: `flase` or an empty template
        // value must not enable single-operator mode.
        for absent_or_wrong in ["", "   ", "0", "false", "no", "flase", "off", "2"] {
            let c = Config::from_lookup(env(&[
                ("DATABASE_URL", "postgres://u@h/db"),
                ("FATHOM_SINGLE_OPERATOR", absent_or_wrong),
            ]))
            .unwrap();
            assert!(!c.single_operator, "must be off for {absent_or_wrong:?}");
        }
        for asked in ["1", "true", "TRUE", "yes", " Yes "] {
            let c = Config::from_lookup(env(&[
                ("DATABASE_URL", "postgres://u@h/db"),
                ("FATHOM_SINGLE_OPERATOR", asked),
            ]))
            .unwrap();
            assert!(c.single_operator, "must be on for {asked:?}");
        }
        let c = Config::from_lookup(env(&[("DATABASE_URL", "postgres://u@h/db")])).unwrap();
        assert!(!c.single_operator, "absent means off");
    }

    #[test]
    fn the_bootstrap_token_path_is_the_deployments_choice_and_is_not_in_the_key_volume() {
        // The path was once DERIVED from `FATHOM_MASTER_KEY`, landing in a volume the
        // shipped compose file mounts read-only. Two claims, both must hold.
        let default = Config::from_lookup(env(&[("DATABASE_URL", "postgres://u@h/db")])).unwrap();
        assert_eq!(default.bootstrap_token_file, DEFAULT_BOOTSTRAP_TOKEN_FILE);
        assert!(
            !default.bootstrap_token_file.contains("/keys/"),
            "the default must not land in the key volume: it is read-only to this process \
             in the shipped deployment"
        );

        // It does not move when the master key does.
        let elsewhere = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            (
                "FATHOM_MASTER_KEY",
                "file:///var/lib/fathom/keys/master.key",
            ),
        ]))
        .unwrap();
        assert_eq!(
            elsewhere.bootstrap_token_file, DEFAULT_BOOTSTRAP_TOKEN_FILE,
            "the token path must not be derived from where the master key lives"
        );

        let chosen = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            (
                "FATHOM_BOOTSTRAP_TOKEN_FILE",
                "  /var/lib/fathom/bootstrap/first-operator-token  ",
            ),
        ]))
        .unwrap();
        assert_eq!(
            chosen.bootstrap_token_file,
            "/var/lib/fathom/bootstrap/first-operator-token"
        );

        let blank = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_BOOTSTRAP_TOKEN_FILE", "   "),
        ]))
        .unwrap();
        assert_eq!(
            blank.bootstrap_token_file, DEFAULT_BOOTSTRAP_TOKEN_FILE,
            "a template that filled nothing in falls back to the default"
        );
    }

    #[test]
    fn a_schema_root_override_is_read_from_the_environment() {
        // The distroless runtime stage copies only the binary, so the schema root needs
        // its own `FATHOM_*` override.
        let c = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_SCHEMA_ROOT", "/schema"),
        ]))
        .unwrap();
        assert_eq!(c.schema_root, "/schema");
    }

    #[test]
    fn a_blank_schema_root_override_falls_back_to_the_default() {
        let c = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_SCHEMA_ROOT", "   "),
        ]))
        .unwrap();
        assert_eq!(c.schema_root, "schema");
    }

    #[test]
    fn the_default_bind_is_loopback_not_every_interface() {
        // A default of 0.0.0.0 would let a misconfigured deployment serve plaintext HTTP
        // unnoticed.
        let c = Config::from_lookup(env(&[("DATABASE_URL", "postgres://u@h/db")])).unwrap();
        assert!(c.bind.starts_with("127.0.0.1"), "{}", c.bind);
    }

    #[test]
    fn a_missing_database_url_is_an_error_and_not_a_default() {
        assert_eq!(
            Config::from_lookup(env(&[])).unwrap_err(),
            ConfigError::NoDatabaseUrl
        );
        assert_eq!(
            Config::from_lookup(env(&[("DATABASE_URL", "   ")])).unwrap_err(),
            ConfigError::NoDatabaseUrl
        );
    }

    #[test]
    fn every_level_parses_and_nonsense_does_not() {
        for (text, level) in [
            ("error", LogLevel::Error),
            ("WARN", LogLevel::Warn),
            ("warning", LogLevel::Warn),
            (" info ", LogLevel::Info),
            ("Debug", LogLevel::Debug),
            ("trace", LogLevel::Trace),
        ] {
            let c = Config::from_lookup(env(&[
                ("DATABASE_URL", "postgres://u@h/db"),
                ("FATHOM_LOG", text),
            ]))
            .unwrap();
            assert_eq!(c.log_level, level, "{text}");
        }
        assert_eq!(
            Config::from_lookup(env(&[
                ("DATABASE_URL", "postgres://u@h/db"),
                ("FATHOM_LOG", "verbose"),
            ]))
            .unwrap_err(),
            ConfigError::Unparseable {
                variable: "FATHOM_LOG"
            }
        );
    }

    #[test]
    fn a_zero_timeout_is_refused_rather_than_accepted() {
        // Zero would make /health answer unhealthy before it had asked.
        assert!(Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_HEALTH_TIMEOUT_MS", "0"),
        ]))
        .is_err());
        assert!(Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_DB_POOL_SIZE", "0"),
        ]))
        .is_err());
    }

    // ---- G6, at the type level ----

    #[test]
    fn debug_on_the_whole_config_does_not_print_the_password() {
        let c = Config::from_lookup(env(&[(
            "DATABASE_URL",
            "postgres://fathom:hunter2@db.internal:5432/fathom",
        )]))
        .unwrap();
        for rendered in [format!("{c:?}"), format!("{c:#?}")] {
            assert!(!rendered.contains("hunter2"), "{rendered}");
        }
    }

    #[test]
    fn no_config_error_carries_a_value_from_the_environment() {
        // An error type is likely to be formatted into a log line, so it names variables
        // and never values.
        let err = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://fathom:hunter2@db/fathom"),
            ("FATHOM_LOG", "hunter2-as-a-level"),
        ]))
        .unwrap_err();
        for rendered in [format!("{err:?}"), format!("{err}")] {
            assert!(!rendered.contains("hunter2"), "{rendered}");
            assert!(rendered.contains("FATHOM_LOG"), "{rendered}");
        }
    }

    // ---- §1.4: the app password is not in the environment ----

    #[test]
    fn the_database_password_is_read_from_the_file_the_environment_names() {
        let c = Config::from_lookup_and_files(
            env(&[
                ("DATABASE_URL", "postgres://fathom@db:5432/fathom"),
                ("FATHOM_DB_PASSWORD_FILE", "/var/lib/fathom/keys/db_app.pw"),
            ]),
            |path| {
                assert_eq!(path, "/var/lib/fathom/keys/db_app.pw");
                // As a shell script writes it: with a trailing newline.
                Some("generated-at-first-start\n".to_string())
            },
        )
        .unwrap();
        assert_eq!(
            c.database_password.as_ref().map(|p| p.expose().as_str()),
            Some("generated-at-first-start")
        );
    }

    #[test]
    fn an_unreadable_password_file_refuses_to_start_rather_than_falling_back() {
        // The silent fallback is the dangerous one: the shipped compose URL carries NO
        // password, so it would fail naming the wrong cause, and where the URL did
        // carry one it would keep using the credential §1.4 exists to remove.
        for file in [None, Some(String::new()), Some("   \n".to_string())] {
            let err = Config::from_lookup_and_files(
                env(&[
                    ("DATABASE_URL", "postgres://fathom:fallback@db/fathom"),
                    ("FATHOM_DB_PASSWORD_FILE", "/keys/db_app.pw"),
                ]),
                |_| file.clone(),
            )
            .unwrap_err();
            assert_eq!(err, ConfigError::UnreadableDbPasswordFile);
        }
    }

    #[test]
    fn no_password_file_means_no_override() {
        let c = Config::from_lookup(env(&[("DATABASE_URL", "postgres://u:p@h/db")])).unwrap();
        assert!(c.database_password.is_none());
    }

    #[test]
    fn the_password_read_from_a_file_is_a_secret_like_every_other() {
        // G6 at the type level for the §1.4 value: a `{:?}` on the config is the
        // realistic way a password reaches a log.
        let c = Config::from_lookup_and_files(
            env(&[
                ("DATABASE_URL", "postgres://fathom@db/fathom"),
                ("FATHOM_DB_PASSWORD_FILE", "/keys/db_app.pw"),
            ]),
            |_| Some("hunter2".to_string()),
        )
        .unwrap();
        for rendered in [format!("{c:?}"), format!("{c:#?}")] {
            assert!(!rendered.contains("hunter2"), "{rendered}");
        }
    }

    #[test]
    fn the_lookup_only_entry_point_refuses_a_password_file_rather_than_ignoring_it() {
        // `from_lookup` reads no files; silently ignoring the variable would let a test
        // pass while proving the opposite of its name.
        assert_eq!(
            Config::from_lookup(env(&[
                ("DATABASE_URL", "postgres://u@h/db"),
                ("FATHOM_DB_PASSWORD_FILE", "/keys/db_app.pw"),
            ]))
            .unwrap_err(),
            ConfigError::UnreadableDbPasswordFile
        );
    }

    #[test]
    fn the_loggable_url_names_the_host_and_not_the_password() {
        let c = Config::from_lookup(env(&[(
            "DATABASE_URL",
            "postgres://fathom:hunter2@db.internal:5432/fathom",
        )]))
        .unwrap();
        let logged = c.database_for_logging();
        assert!(!logged.contains("hunter2"), "{logged}");
        assert!(logged.contains("db.internal"), "{logged}");
        assert!(logged.contains("5432"), "{logged}");
    }

    // ---- §15.0: the migration role's connection string is independent and absent by default ----

    #[test]
    fn no_migrate_database_url_means_none_and_that_is_not_an_error() {
        let c = Config::from_lookup(env(&[("DATABASE_URL", "postgres://u@h/db")])).unwrap();
        assert!(c.migrate_database_url.is_none());
        assert!(c.migrate_database_password.is_none());
        assert!(c.migrate_database_for_logging().is_none());
    }

    #[test]
    fn a_blank_migrate_database_url_is_the_same_as_absent() {
        let c = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_MIGRATE_DATABASE_URL", "   "),
        ]))
        .unwrap();
        assert!(c.migrate_database_url.is_none());
    }

    #[test]
    fn a_migrate_database_url_is_read_independently_of_database_url() {
        let c = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://fathom_app@db:5432/fathom"),
            (
                "FATHOM_MIGRATE_DATABASE_URL",
                "postgres://fathom@db:5432/fathom",
            ),
        ]))
        .unwrap();
        assert_eq!(
            c.migrate_database_url.as_ref().map(|u| u.expose().clone()),
            Some("postgres://fathom@db:5432/fathom".to_string())
        );
        // Independent: one must not fall back to the other, or the split is only
        // naming.
        assert_eq!(
            c.database_url.expose(),
            "postgres://fathom_app@db:5432/fathom"
        );
    }

    #[test]
    fn the_migrate_database_password_is_read_from_the_file_the_environment_names() {
        let c = Config::from_lookup_and_files(
            env(&[
                ("DATABASE_URL", "postgres://fathom_app@db:5432/fathom"),
                (
                    "FATHOM_MIGRATE_DATABASE_URL",
                    "postgres://fathom@db:5432/fathom",
                ),
                (
                    "FATHOM_MIGRATE_DB_PASSWORD_FILE",
                    "/var/lib/fathom/keys/db_migrate.pw",
                ),
            ]),
            |path| {
                assert_eq!(path, "/var/lib/fathom/keys/db_migrate.pw");
                Some("generated-at-first-start-too\n".to_string())
            },
        )
        .unwrap();
        assert_eq!(
            c.migrate_database_password
                .as_ref()
                .map(|p| p.expose().as_str()),
            Some("generated-at-first-start-too")
        );
    }

    #[test]
    fn an_unreadable_migrate_password_file_refuses_to_start_rather_than_falling_back() {
        for file in [None, Some(String::new()), Some("   \n".to_string())] {
            let err = Config::from_lookup_and_files(
                env(&[
                    ("DATABASE_URL", "postgres://fathom_app@db/fathom"),
                    (
                        "FATHOM_MIGRATE_DATABASE_URL",
                        "postgres://fathom:fallback@db/fathom",
                    ),
                    ("FATHOM_MIGRATE_DB_PASSWORD_FILE", "/keys/db_migrate.pw"),
                ]),
                |_| file.clone(),
            )
            .unwrap_err();
            assert_eq!(err, ConfigError::UnreadableMigrateDbPasswordFile);
        }
    }

    #[test]
    fn the_lookup_only_entry_point_refuses_a_migrate_password_file_rather_than_ignoring_it() {
        assert_eq!(
            Config::from_lookup(env(&[
                ("DATABASE_URL", "postgres://u@h/db"),
                ("FATHOM_MIGRATE_DB_PASSWORD_FILE", "/keys/db_migrate.pw"),
            ]))
            .unwrap_err(),
            ConfigError::UnreadableMigrateDbPasswordFile
        );
    }

    #[test]
    fn the_migrate_password_is_a_secret_like_every_other() {
        let c = Config::from_lookup_and_files(
            env(&[
                ("DATABASE_URL", "postgres://fathom_app@db/fathom"),
                ("FATHOM_MIGRATE_DATABASE_URL", "postgres://fathom@db/fathom"),
                ("FATHOM_MIGRATE_DB_PASSWORD_FILE", "/keys/db_migrate.pw"),
            ]),
            |_| Some("hunter2".to_string()),
        )
        .unwrap();
        for rendered in [format!("{c:?}"), format!("{c:#?}")] {
            assert!(!rendered.contains("hunter2"), "{rendered}");
        }
    }

    #[test]
    fn the_loggable_migrate_url_names_the_host_and_not_the_password() {
        let c = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://fathom_app@db/fathom"),
            (
                "FATHOM_MIGRATE_DATABASE_URL",
                "postgres://fathom:hunter2@db.internal:5432/fathom",
            ),
        ]))
        .unwrap();
        let logged = c
            .migrate_database_for_logging()
            .expect("a migrate URL was configured");
        assert!(!logged.contains("hunter2"), "{logged}");
        assert!(logged.contains("db.internal"), "{logged}");
    }

    // ---- ADR-0057 decision 1: the setup password ----

    #[test]
    fn no_setup_password_means_none() {
        let c = Config::from_lookup(env(&[("DATABASE_URL", "postgres://u@h/db")])).unwrap();
        assert!(c.setup_password.is_none());
    }

    #[test]
    fn an_empty_setup_password_is_also_none() {
        // compose passes an unset variable through as `""`, not absent.
        let c = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_SETUP_PASSWORD", ""),
        ]))
        .unwrap();
        assert!(c.setup_password.is_none());
    }

    #[test]
    fn the_setup_password_is_read_exactly_as_given_and_not_trimmed() {
        // The client sends what was typed, so the characters must survive unchanged.
        let c = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            (
                "FATHOM_SETUP_PASSWORD",
                " correct horse battery staple padding ",
            ),
        ]))
        .unwrap();
        assert_eq!(
            c.setup_password.as_ref().map(|p| p.expose().as_str()),
            Some(" correct horse battery staple padding ")
        );
    }

    #[test]
    fn the_setup_password_is_a_secret_like_every_other() {
        let c = Config::from_lookup(env(&[
            ("DATABASE_URL", "postgres://u@h/db"),
            ("FATHOM_SETUP_PASSWORD", "hunter2-hunter2-hunter2"),
        ]))
        .unwrap();
        for rendered in [format!("{c:?}"), format!("{c:#?}")] {
            assert!(!rendered.contains("hunter2"), "{rendered}");
        }
    }
}
