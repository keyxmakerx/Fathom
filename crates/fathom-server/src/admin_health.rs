//! Admin › Health and Admin › Security (ADR-0108), merged by `admin_console::router`.
//!
//! - `GET  /admin/health` — the server, the database, the save history (a links-only walk,
//!   cached for [`HISTORY_WALK_EVERY`]), mail, and the newest key-file tick, as JSON. Backups
//!   come from `GET /admin/backups`, which already reads the backup service's status.
//! - `POST /admin/health/checks/{what}` — empty body: "I checked the copy".
//! - `GET  /admin/security` — the four signals, whether each is on, and what they flag.
//! - `POST /admin/security/flags/{flag}` — `LP(signal) ‖ LP(decision)`: an admin's word on a flag the
//!   history raises now, never on one about themselves.
//!
//! Turning a signal off is a settings change (`security_signals`), so it waits for a second
//! admin like every other: switching off an alarm is what someone in the wrong seat would do.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use fathom_canon::Json;
use tokio::sync::Mutex;

use crate::admin::{ok, verify_session, AdminRefusal};
use crate::admin_console::{json, AdminConsoleState};
use crate::api::{Refusal, Signed};
use crate::chain::Outcome;
use crate::chains::SiteActivity;
use crate::crypto::now_unix;
use crate::operators::OperatorError;
use crate::wire::{field_text, obj, read_fields, str_or_null};

/// How long a save-history walk is trusted before Health walks it again. It reads every entry.
pub const HISTORY_WALK_EVERY: i64 = 10 * 60;

/// How many of the newest site entries the security signals read.
pub const SECURITY_SCAN: i64 = 2000;

/// How far back a signal looks.
pub const SIGNAL_WINDOW: i64 = 7 * 24 * 3600;

/// Failed sign-ins inside one clock hour that make a flag.
pub const FAILED_PER_HOUR: usize = 10;

/// An admin's sign-ins at other hours before an hour is called unusual for them.
pub const USUAL_HOURS_BASELINE: usize = 5;

/// The signals, in the order the page lists them.
pub const SIGNALS: &[&str] = &[
    "failed_signins",
    "new_address",
    "unusual_hours",
    "new_admin",
];

#[derive(Clone, Debug)]
struct HistoryWalk {
    at_unix: i64,
    intact: bool,
    entries: usize,
    summary: String,
}

#[derive(Clone)]
pub struct HealthState {
    console: AdminConsoleState,
    started_at_unix: i64,
    walk: Arc<Mutex<Option<HistoryWalk>>>,
}

impl crate::signed::SignedRoutes for HealthState {
    fn sessions(&self) -> &crate::sessions::SessionStore {
        &self.console.sessions
    }
    fn client_address(&self) -> &crate::client_address::ClientAddress {
        &self.console.client_address
    }
}

pub fn router(console: AdminConsoleState) -> Router {
    let state = HealthState {
        console,
        started_at_unix: now_unix(),
        walk: Arc::new(Mutex::new(None)),
    };
    Router::new()
        .route("/admin/health", get(health))
        .route("/admin/health/checks/{what}", post(record_check))
        .route("/admin/security", get(security))
        .route("/admin/security/flags/{flag}", post(decide_flag))
        .with_state(state)
}

async fn health(State(state): State<HealthState>, signed: Signed) -> Result<Response, Refusal> {
    let operators = &state.console.operators;
    let session = verify_session(&state.console, &signed).await?;
    let now = now_unix();

    // One walk at a time; a second caller waits and reads the first one's answer.
    let mut walk = state.walk.lock().await;
    let stale = walk
        .as_ref()
        .is_none_or(|w| now - w.at_unix >= HISTORY_WALK_EVERY);
    let facts = operators
        .health_facts(&session, stale)
        .await
        .map_err(AdminRefusal)?;
    if let Some(report) = &facts.history {
        let (intact, entries) = match report.outcome {
            Outcome::Verified { entries } => (report.coverage.is_none(), entries),
            _ => (false, 0),
        };
        *walk = Some(HistoryWalk {
            at_unix: now,
            intact,
            entries,
            summary: report.summary(),
        });
    }
    let history = match walk.as_ref() {
        Some(w) => obj([
            ("intact", Json::Bool(w.intact)),
            ("entries", Json::Int(w.entries as i64)),
            ("checkedAt", Json::Int(w.at_unix)),
            ("summary", Json::Str(w.summary.clone())),
        ]),
        None => Json::Null,
    };
    drop(walk);

    let mail = {
        let (set_up, problem) = match crate::mail::applied_settings(operators).await {
            Ok(_) => (true, None),
            Err(why) => (false, Some(why)),
        };
        let counts = operators.mail_counts().await;
        obj([
            ("setUp", Json::Bool(set_up)),
            ("problem", str_or_null(problem.as_deref())),
            ("waiting", counts.map_or(Json::Null, |c| Json::Int(c.0))),
            (
                "failedThisWeek",
                counts.map_or(Json::Null, |c| Json::Int(c.1)),
            ),
        ])
    };

    let key_file = match &facts.key_file_checked {
        Some(c) => obj([
            ("at", Json::Int(c.at_unix)),
            ("by", Json::Str(c.by.clone())),
        ]),
        None => Json::Null,
    };

    Ok(json(obj([
        ("version", Json::Str(env!("CARGO_PKG_VERSION").to_string())),
        ("startedAt", Json::Int(state.started_at_unix)),
        ("databaseBytes", Json::Int(facts.database_bytes)),
        ("databaseMillis", Json::Int(facts.database_millis)),
        ("history", history),
        ("mail", mail),
        ("keyFile", key_file),
    ])))
}

async fn record_check(
    State(state): State<HealthState>,
    Path(what): Path<String>,
    signed: Signed,
) -> Result<Response, Refusal> {
    let session = verify_session(&state.console, &signed).await?;
    read_fields(&signed.body, 0)?;
    state
        .console
        .operators
        .record_admin_check(&session, &what)
        .await
        .map_err(AdminRefusal)?;
    Ok(ok())
}

async fn security(State(state): State<HealthState>, signed: Signed) -> Result<Response, Refusal> {
    let operators = &state.console.operators;
    let session = verify_session(&state.console, &signed).await?;
    let on = match operators.effective_setting("security_signals").await {
        Ok(Some(value)) => parse_signals(&value).unwrap_or_else(|_| all_signals()),
        Ok(None) => all_signals(),
        Err(e) => return Err(AdminRefusal(e).into()),
    };
    let entries = operators
        .security_entries(&session, SECURITY_SCAN)
        .await
        .map_err(AdminRefusal)?;
    let scanned = entries.len();
    let read = read_entries(entries);
    let found = flags(&read, now_unix(), &on);
    let decided = decisions(&read);

    let signals = SIGNALS
        .iter()
        .map(|s| {
            obj([
                ("key", Json::Str(s.to_string())),
                ("on", Json::Bool(on.contains(*s))),
            ])
        })
        .collect();
    let flags = found
        .iter()
        .map(|f| {
            // An answer dated before its flag is about something else and is not shown.
            let decision = match answer_to(&decided, f) {
                Some(d) => obj([
                    ("decision", Json::Str(d.decision.clone())),
                    ("by", Json::Str(d.by.clone())),
                    ("at", Json::Int(d.at_unix)),
                ]),
                None => Json::Null,
            };
            obj([
                ("id", Json::Str(f.id.clone())),
                ("signal", Json::Str(f.signal.to_string())),
                ("at", Json::Int(f.at_unix)),
                ("account", Json::Str(f.account.clone())),
                ("name", Json::Str(f.name.clone())),
                ("from", Json::Str(f.from.clone())),
                ("count", Json::Int(f.count as i64)),
                ("decided", decision),
            ])
        })
        .collect();
    Ok(json(obj([
        ("signals", Json::Arr(signals)),
        ("scanned", Json::Int(scanned as i64)),
        ("flags", Json::Arr(flags)),
    ])))
}

async fn decide_flag(
    State(state): State<HealthState>,
    Path(flag): Path<String>,
    signed: Signed,
) -> Result<Response, Refusal> {
    let session = verify_session(&state.console, &signed).await?;
    let fields = read_fields(&signed.body, 2)?;
    let signal = field_text(&fields[0], "signal")?;
    let decision = field_text(&fields[1], "decision")?;
    // A flag id is `signal:number`, as `flags` makes it; nothing else is sealed.
    let well_formed = SIGNALS.contains(&signal.as_str())
        && flag
            .strip_prefix(&signal)
            .and_then(|r| r.strip_prefix(':'))
            .is_some_and(|n| {
                !n.is_empty() && n.len() <= 20 && n.bytes().all(|b| b.is_ascii_digit())
            });
    if !well_formed {
        return Err(AdminRefusal(OperatorError::NotFound("a security flag of that name")).into());
    }
    // Only a flag the history raises now may be answered: an id guessed ahead of its event
    // would otherwise arrive already cleared. And nobody clears a flag about themselves.
    let operators = &state.console.operators;
    let entries = operators
        .security_entries(&session, SECURITY_SCAN)
        .await
        .map_err(AdminRefusal)?;
    let raised = flags(&read_entries(entries), now_unix(), &all_signals());
    may_decide(&raised, &flag, &signal, &session.principal_id()).map_err(AdminRefusal)?;
    operators
        .decide_security_flag(&session, &flag, &signal, &decision)
        .await
        .map_err(AdminRefusal)?;
    Ok(ok())
}

// ---------------------------------------------------------------------------
// The signals: pure, so they are tested without a server
// ---------------------------------------------------------------------------

fn all_signals() -> BTreeSet<String> {
    SIGNALS.iter().map(|s| s.to_string()).collect()
}

/// `security_signals`'s value: the signals that are on, comma-separated. Empty means all off.
pub fn parse_signals(value: &[u8]) -> Result<BTreeSet<String>, OperatorError> {
    let text = std::str::from_utf8(value)
        .map_err(|_| OperatorError::NotFound("a security signal of that name"))?;
    let mut on = BTreeSet::new();
    for s in text.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !SIGNALS.contains(&s) {
            return Err(OperatorError::NotFound("a security signal of that name"));
        }
        on.insert(s.to_string());
    }
    Ok(on)
}

/// What a pending `security_signals` change does, in words, for the signing step.
pub fn signals_summary(value: &[u8]) -> String {
    match parse_signals(value) {
        Ok(on) => {
            let off: Vec<&str> = SIGNALS
                .iter()
                .copied()
                .filter(|s| !on.contains(*s))
                .collect();
            if off.is_empty() {
                "every security signal on".to_string()
            } else {
                format!("turns off: {}", off.join(", "))
            }
        }
        Err(_) => String::new(),
    }
}

/// One site entry as the signals read it. `meta` is empty when the entry did not verify: an
/// entry that does not verify is the save history's alarm, not a signal's.
#[derive(Clone, Debug)]
pub struct Read {
    pub seq: i64,
    pub kind: String,
    pub at_unix: i64,
    pub meta: BTreeMap<String, Json>,
}

impl Read {
    fn text(&self, key: &str) -> Option<&str> {
        match self.meta.get(key) {
            Some(Json::Str(s)) => Some(s),
            _ => None,
        }
    }
}

fn read_entries(entries: Vec<SiteActivity>) -> Vec<Read> {
    entries
        .into_iter()
        .map(|e| Read {
            meta: match e.metadata.as_deref().map(Json::parse_canonical) {
                Some(Ok(Json::Obj(m))) => m,
                _ => BTreeMap::new(),
            },
            seq: e.seq,
            kind: e.entry_type,
            at_unix: e.at_unix,
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flag {
    /// `signal:number`: the hour for failed sign-ins, the entry's `seq` otherwise.
    pub id: String,
    pub signal: &'static str,
    pub at_unix: i64,
    /// The operator or account the flag is about; empty for failed sign-ins.
    pub account: String,
    /// The new admin's name, for `new_admin`.
    pub name: String,
    /// The address a sign-in came from, as the entry recorded it; empty when it did not.
    pub from: String,
    /// Failed sign-ins in the hour, for `failed_signins`; 1 otherwise.
    pub count: usize,
}

/// Every flag the switched-on signals raise over `entries` (any order), newest first.
pub fn flags(entries: &[Read], now: i64, on: &BTreeSet<String>) -> Vec<Flag> {
    let mut sorted: Vec<&Read> = entries.iter().filter(|e| !e.meta.is_empty()).collect();
    sorted.sort_by_key(|e| e.seq);
    let recent = |e: &Read| now - e.at_unix <= SIGNAL_WINDOW;
    let mut out = Vec::new();

    if on.contains("failed_signins") {
        let mut hours: BTreeMap<i64, usize> = BTreeMap::new();
        for e in sorted.iter().filter(|e| recent(e)) {
            if e.kind == "account_signin_failed" || e.kind == "operator_signin_failed" {
                *hours.entry(e.at_unix.div_euclid(3600)).or_default() += 1;
            }
        }
        for (hour, count) in hours {
            if count >= FAILED_PER_HOUR {
                out.push(Flag {
                    id: format!("failed_signins:{hour}"),
                    signal: "failed_signins",
                    at_unix: hour * 3600,
                    account: String::new(),
                    name: String::new(),
                    from: String::new(),
                    count,
                });
            }
        }
    }

    // Each admin's own past: the addresses they signed in from (`chains::with_origin` stamps the
    // request's own address on every site entry), and the hours they sign in at.
    let mut addresses: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut hours: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
    for e in sorted.iter().filter(|e| e.kind == "operator_signin") {
        let Some(account) = e.text("account") else {
            continue;
        };
        let hour = e.at_unix.div_euclid(3600).rem_euclid(24);
        let seen = addresses.entry(account).or_default();
        let usual = hours.entry(account).or_default();
        if recent(e) {
            let flag = |signal: &'static str| Flag {
                id: format!("{signal}:{}", e.seq),
                signal,
                at_unix: e.at_unix,
                account: account.to_string(),
                name: String::new(),
                from: e.text("client").unwrap_or_default().to_string(),
                count: 1,
            };
            if let Some(from) = e.text("client") {
                if on.contains("new_address") && !seen.is_empty() && !seen.contains(from) {
                    out.push(flag("new_address"));
                }
            }
            let near = |h: &i64| {
                let d = (h - hour).rem_euclid(24);
                d.min(24 - d) <= 1
            };
            if on.contains("unusual_hours")
                && usual.len() >= USUAL_HOURS_BASELINE
                && !usual.iter().any(near)
            {
                out.push(flag("unusual_hours"));
            }
        }
        if let Some(from) = e.text("client") {
            seen.insert(from);
        }
        usual.push(hour);
    }

    if on.contains("new_admin") {
        for e in sorted
            .iter()
            .filter(|e| recent(e) && e.kind == "operator_created")
        {
            // The applied entry names the new seat; the request's entry does not.
            if let Some(operator) = e.text("operator") {
                out.push(Flag {
                    id: format!("new_admin:{}", e.seq),
                    signal: "new_admin",
                    at_unix: e.at_unix,
                    account: operator.to_string(),
                    name: e.text("display_name").unwrap_or_default().to_string(),
                    from: String::new(),
                    count: 1,
                });
            }
        }
    }

    out.sort_by(|a, b| b.at_unix.cmp(&a.at_unix).then(b.id.cmp(&a.id)));
    out
}

#[derive(Clone, Debug)]
pub struct Decision {
    pub decision: String,
    pub by: String,
    pub at_unix: i64,
}

/// Whether `me` may answer `flag`: only a flag the history raises now (an id guessed ahead of
/// its event would otherwise arrive already answered), and never one about themselves.
pub fn may_decide(
    raised: &[Flag],
    flag: &str,
    signal: &str,
    me: &str,
) -> Result<(), OperatorError> {
    let Some(found) = raised.iter().find(|f| f.id == flag && f.signal == signal) else {
        return Err(OperatorError::NotFound("a security flag of that name"));
    };
    if found.account == me {
        return Err(OperatorError::NotFound("a flag about someone else"));
    }
    Ok(())
}

/// The answer that stands on `flag`: the newest, unless it is dated before the flag, when it
/// was about something else.
pub fn answer_to<'a>(decided: &'a BTreeMap<String, Decision>, flag: &Flag) -> Option<&'a Decision> {
    decided.get(&flag.id).filter(|d| d.at_unix >= flag.at_unix)
}

/// The newest word on each flag.
pub fn decisions(entries: &[Read]) -> BTreeMap<String, Decision> {
    let mut out: BTreeMap<String, (i64, Decision)> = BTreeMap::new();
    for e in entries.iter().filter(|e| e.kind == "security_flag_decided") {
        let (Some(flag), Some(decision), Some(by)) =
            (e.text("flag"), e.text("decision"), e.text("by"))
        else {
            continue;
        };
        if out.get(flag).is_some_and(|(seq, _)| *seq > e.seq) {
            continue;
        }
        out.insert(
            flag.to_string(),
            (
                e.seq,
                Decision {
                    decision: decision.to_string(),
                    by: by.to_string(),
                    at_unix: e.at_unix,
                },
            ),
        );
    }
    out.into_iter().map(|(k, (_, d))| (k, d)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn entry(seq: i64, kind: &str, at: i64, meta: &[(&str, &str)]) -> Read {
        let mut m: BTreeMap<String, Json> = meta
            .iter()
            .map(|(k, v)| (k.to_string(), Json::Str(v.to_string())))
            .collect();
        m.insert("entry_type".into(), Json::Str(kind.into()));
        Read {
            seq,
            kind: kind.into(),
            at_unix: at,
            meta: m,
        }
    }

    fn all() -> BTreeSet<String> {
        all_signals()
    }

    #[test]
    fn ten_failed_sign_ins_in_one_hour_flag_and_nine_do_not() {
        let hour = NOW.div_euclid(3600) * 3600 - 3600;
        let nine: Vec<Read> = (0..9)
            .map(|i| entry(i + 1, "account_signin_failed", hour + i * 60, &[]))
            .collect();
        assert!(flags(&nine, NOW, &all()).is_empty());
        let mut ten = nine.clone();
        ten.push(entry(10, "operator_signin_failed", hour + 600, &[]));
        let found = flags(&ten, NOW, &all());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].signal, "failed_signins");
        assert_eq!(found[0].count, 10);
        // Switched off, nothing.
        let off: BTreeSet<String> = ["new_admin".to_string()].into();
        assert!(flags(&ten, NOW, &off).is_empty());
    }

    #[test]
    fn a_new_address_flags_only_against_an_admin_s_own_past() {
        let day = 86_400;
        let es = vec![
            entry(
                1,
                "operator_signin",
                NOW - 3 * day,
                &[("account", "O1"), ("client", "aa")],
            ),
            // First sign-in seen for O2: no past to compare with, no flag.
            entry(
                2,
                "operator_signin",
                NOW - 2 * day,
                &[("account", "O2"), ("client", "bb")],
            ),
            entry(
                3,
                "operator_signin",
                NOW - day,
                &[("account", "O1"), ("client", "aa")],
            ),
            entry(
                4,
                "operator_signin",
                NOW - 60,
                &[("account", "O1"), ("client", "cc")],
            ),
        ];
        let found = flags(&es, NOW, &all());
        let addresses: Vec<&Flag> = found.iter().filter(|f| f.signal == "new_address").collect();
        assert_eq!(addresses.len(), 1);
        assert_eq!(addresses[0].id, "new_address:4");
        assert_eq!(addresses[0].account, "O1");
    }

    #[test]
    fn unusual_hours_need_a_baseline_and_allow_an_hour_either_side() {
        let base = NOW.div_euclid(86_400) * 86_400 - 30 * 86_400; // midnight UTC, 30 days back
        let mut es: Vec<Read> = (0..5)
            .map(|i| {
                entry(
                    i + 1,
                    "operator_signin",
                    base + i * 86_400 + 9 * 3600,
                    &[("account", "O1")],
                )
            })
            .collect();
        let today = NOW.div_euclid(86_400) * 86_400 - 86_400;
        es.push(entry(
            6,
            "operator_signin",
            today + 10 * 3600,
            &[("account", "O1")],
        ));
        es.push(entry(
            7,
            "operator_signin",
            today + 3 * 3600 + 86_400 / 2,
            &[("account", "O1")],
        ));
        let found = flags(&es, NOW, &all());
        let odd: Vec<&str> = found
            .iter()
            .filter(|f| f.signal == "unusual_hours")
            .map(|f| f.id.as_str())
            .collect();
        assert_eq!(odd, vec!["unusual_hours:7"]);
    }

    #[test]
    fn a_new_admin_flags_from_the_applied_entry_and_an_unverified_entry_is_never_read() {
        let mut es = vec![
            entry(
                1,
                "operator_created",
                NOW - 100,
                &[("display_name", "Ben"), ("state", "requested")],
            ),
            entry(
                2,
                "operator_created",
                NOW - 50,
                &[("operator", "O9"), ("display_name", "Ben")],
            ),
        ];
        let mut unverified = entry(3, "operator_created", NOW - 10, &[("operator", "O8")]);
        unverified.meta.clear();
        es.push(unverified);
        let found = flags(&es, NOW, &all());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "new_admin:2");
        assert_eq!(found[0].name, "Ben");
    }

    #[test]
    fn the_newest_decision_on_a_flag_stands() {
        let es = vec![
            entry(
                9,
                "security_flag_decided",
                NOW,
                &[
                    ("flag", "new_admin:2"),
                    ("decision", "looked_into"),
                    ("by", "O2"),
                ],
            ),
            entry(
                5,
                "security_flag_decided",
                NOW - 9,
                &[
                    ("flag", "new_admin:2"),
                    ("decision", "looks_fine"),
                    ("by", "O1"),
                ],
            ),
        ];
        let d = decisions(&es);
        assert_eq!(d["new_admin:2"].decision, "looked_into");
        assert_eq!(d["new_admin:2"].by, "O2");
    }

    #[test]
    fn the_signals_setting_takes_only_known_names() {
        assert_eq!(parse_signals(b"").unwrap().len(), 0);
        assert_eq!(
            parse_signals(b"new_admin, failed_signins").unwrap().len(),
            2
        );
        assert!(parse_signals(b"new_admin,everything").is_err());
        assert_eq!(
            signals_summary(b"new_admin"),
            "turns off: failed_signins, new_address, unusual_hours"
        );
    }

    #[test]
    fn only_a_raised_flag_about_someone_else_may_be_answered() {
        let f = |id: &str, signal: &'static str, account: &str| Flag {
            id: id.into(),
            signal,
            at_unix: NOW,
            account: account.into(),
            name: String::new(),
            from: String::new(),
            count: 1,
        };
        let raised = vec![
            f("new_admin:7", "new_admin", "op-b"),
            f("new_address:9", "new_address", "op-a"),
        ];
        assert!(may_decide(&raised, "new_admin:7", "new_admin", "op-a").is_ok());
        assert!(
            may_decide(&raised, "new_admin:8", "new_admin", "op-a").is_err(),
            "a flag the history has not raised (a guessed id) is refused"
        );
        assert!(
            may_decide(&raised, "new_admin:7", "new_address", "op-a").is_err(),
            "the signal must match the flag"
        );
        assert!(
            may_decide(&raised, "new_address:9", "new_address", "op-a").is_err(),
            "nobody answers a flag about themselves"
        );
        assert!(may_decide(&raised, "new_address:9", "new_address", "op-b").is_ok());
    }

    #[test]
    fn an_answer_dated_before_its_flag_does_not_stand() {
        let flag = Flag {
            id: "new_admin:7".into(),
            signal: "new_admin",
            at_unix: NOW,
            account: "op-b".into(),
            name: String::new(),
            from: String::new(),
            count: 1,
        };
        let mut decided = BTreeMap::new();
        decided.insert(
            "new_admin:7".to_string(),
            Decision {
                decision: "looks_fine".into(),
                by: "op-a".into(),
                at_unix: NOW - 60,
            },
        );
        assert!(
            answer_to(&decided, &flag).is_none(),
            "answered before it happened"
        );
        decided.get_mut("new_admin:7").unwrap().at_unix = NOW + 60;
        assert_eq!(
            answer_to(&decided, &flag).map(|d| d.by.as_str()),
            Some("op-a")
        );
    }
}
