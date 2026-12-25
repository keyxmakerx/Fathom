//! **Fathom's own AI: the settings an admin saves, and nothing that calls a model** (ADR-0109,
//! first step: the switch and the key slot).
//!
//! # What is here
//!
//! One site setting, `ai`, saved through the same §5.3 path as `smtp` (`POST /admin/settings`):
//! sealed under the site settings key, the first version at once and every later one after the
//! delay, with a second operator where one can sign (§5.3, as for `smtp`; ADR-0109 decision 7). Its value is
//!
//! ```text
//! LP("1") ‖ LP(provider) ‖ LP(host) ‖ LP(model) ‖ LP(key)
//! ```
//!
//! or, to take the setup away (the key included), the one field `LP("0")` ([`REMOVE`]). A removal is
//! a later version like any other: it waits the delay and is cancelled the same way.
//!
//! **Off is the default and needs no row.** The stop-at-once switch is the one that already
//! exists: Admin › AI's "No AI on this server" ([`crate::ai::Switch`]) stops this too, so there
//! is one place to stop every AI and nothing here can outlast it.
//!
//! # Rules this file keeps
//!
//! - **The key is a [`Secret`] from parse onward.** It is never in a status, a log line or a
//!   refusal; a refusal names the field.
//! - **No default model and no default host.** The admin names the model. A hosted provider's
//!   host is fixed here, so the admin cannot point a vendor's name at another server; the
//!   `compatible` kind takes a host only from the operator's `FATHOM_AI_HOSTS` list, exact
//!   match, port 443, no path.
//! - **Mistral is not offered** until its retention and training are established from its own
//!   page (director, 2026-12-25; `briefs/in-app-ai/lookups-2026-12-25.md`).
//! - **Nothing here opens a connection.** The status says what would run, not whether it works.

use std::collections::BTreeMap;

use fathom_canon::Json;

use crate::crypto;
use crate::operators::OperatorError;
use crate::secret::Secret;

/// The `site_settings_versions` key.
pub const SETTING_KEY: &str = "ai";
/// The value layout's first byte-string, so a later layout is told apart.
const LAYOUT: &str = "1";
/// The layout word of a removal: the whole value is `LP("0")`.
const REMOVED: &str = "0";

/// The longest model name, in bytes. Real ones are under 60.
const MAX_MODEL: usize = 100;
/// A key is at least this long (a typo guard) and at most this long.
const MIN_KEY: usize = 8;
const MAX_KEY: usize = 512;

/// Who is called. `Compatible` is any server that speaks OpenAI's chat-completions shape, a
/// self-hosted one included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Anthropic,
    OpenAi,
    Gemini,
    Compatible,
}

impl Provider {
    pub const ALL: [Provider; 4] = [
        Provider::Anthropic,
        Provider::OpenAi,
        Provider::Gemini,
        Provider::Compatible,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
            Self::Gemini => "gemini",
            Self::Compatible => "compatible",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "Anthropic",
            Self::OpenAi => "OpenAI",
            Self::Gemini => "Google Gemini",
            Self::Compatible => "OpenAI-compatible server",
        }
    }

    /// The host a hosted provider is reached at: fixed here, never taken from the admin.
    /// `None` for `Compatible`, whose host the operator lists.
    pub fn fixed_host(self) -> Option<&'static str> {
        match self {
            Self::Anthropic => Some("api.anthropic.com"),
            Self::OpenAi => Some("api.openai.com"),
            Self::Gemini => Some("generativelanguage.googleapis.com"),
            Self::Compatible => None,
        }
    }

    fn parse(word: &str) -> Result<Self, OperatorError> {
        match word {
            "anthropic" => Ok(Self::Anthropic),
            "openai" => Ok(Self::OpenAi),
            "gemini" => Ok(Self::Gemini),
            "compatible" => Ok(Self::Compatible),
            // Named so the refusal is plain; it stays out until its terms are read.
            "mistral" => Err(OperatorError::Malformed(
                "ai provider (Mistral is not offered yet: its retention and training are not established)",
            )),
            _ => Err(OperatorError::Malformed("ai provider")),
        }
    }
}

/// A saved, checked setting. Debug-printing it prints the key as `[redacted]`.
#[derive(Debug)]
pub struct AiSettings {
    pub provider: Provider,
    /// The host the provider is reached at: the fixed one, or the operator-listed one.
    pub host: String,
    pub model: String,
    pub key: Secret<String>,
}

/// Build the value a client sends. Used by tests and by anything else that writes one.
pub fn encode(provider: &str, host: &str, model: &str, key: &str) -> Vec<u8> {
    let mut v = Vec::new();
    for f in [LAYOUT, provider, host, model, key] {
        crypto::lp(&mut v, f.as_bytes());
    }
    v
}

/// The value that takes the setup, key included, away.
pub fn remove_value() -> Vec<u8> {
    let mut v = Vec::new();
    crypto::lp(&mut v, REMOVED.as_bytes());
    v
}

fn is_removal(value: &[u8]) -> bool {
    matches!(crypto::read_lp(value), Some((f, rest)) if f == REMOVED.as_bytes() && rest.is_empty())
}

fn text(field: &[u8], what: &'static str) -> Result<String, OperatorError> {
    String::from_utf8(field.to_vec()).map_err(|_| OperatorError::Malformed(what))
}

/// Check a value and return it. `listed` is the operator's `FATHOM_AI_HOSTS`. Every refusal
/// names a field and never a value: the key is inside this envelope.
pub fn parse_value(value: &[u8], listed: &[String]) -> Result<AiSettings, OperatorError> {
    if is_removal(value) {
        return Err(OperatorError::Malformed("ai settings (that is a removal)"));
    }
    let mut rest = value;
    let mut fields: Vec<&[u8]> = Vec::with_capacity(5);
    for _ in 0..5 {
        let (field, remainder) =
            crypto::read_lp(rest).ok_or(OperatorError::Malformed("ai settings"))?;
        fields.push(field);
        rest = remainder;
    }
    if !rest.is_empty() {
        return Err(OperatorError::Malformed("ai settings"));
    }
    if text(fields[0], "ai settings")? != LAYOUT {
        return Err(OperatorError::Malformed("ai settings version"));
    }
    let provider = Provider::parse(text(fields[1], "ai provider")?.trim())?;

    let given_host = text(fields[2], "ai host")?;
    let host = match provider.fixed_host() {
        Some(fixed) => {
            // A hosted provider has one address, and it is ours to name.
            if !given_host.is_empty() {
                return Err(OperatorError::Malformed(
                    "ai host (a hosted provider's address is fixed; leave it empty)",
                ));
            }
            fixed.to_string()
        }
        None => {
            let host = given_host;
            check_listed_host(&host, listed)?;
            host
        }
    };

    let model = text(fields[3], "ai model")?;
    check_model(&model, provider)?;

    let key = text(fields[4], "ai key")?;
    if key.len() < MIN_KEY || key.len() > MAX_KEY || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(OperatorError::Malformed("ai key"));
    }
    Ok(AiSettings {
        provider,
        host,
        model,
        key: Secret::new(key),
    })
}

/// What the admin door checks: a removal, or a full setting. Refusals name a field, never the key.
pub fn check_value(value: &[u8], listed: &[String]) -> Result<(), OperatorError> {
    if is_removal(value) {
        return Ok(());
    }
    parse_value(value, listed).map(|_| ())
}

/// The change in words for the co-signer and the pending list: provider, host and model, and that a
/// key comes with it, never the key. Empty when the value does not read.
pub fn summary(value: &[u8]) -> String {
    if is_removal(value) {
        return "Remove Fathom's own AI setup, key included".to_string();
    }
    let mut rest = value;
    let mut fields: Vec<&[u8]> = Vec::with_capacity(5);
    for _ in 0..5 {
        let Some((f, r)) = crypto::read_lp(rest) else {
            return String::new();
        };
        fields.push(f);
        rest = r;
    }
    if !rest.is_empty() || fields[0] != LAYOUT.as_bytes() {
        return String::new();
    }
    let Ok(provider) = std::str::from_utf8(fields[1])
        .map_err(|_| ())
        .and_then(|w| Provider::parse(w.trim()).map_err(|_| ()))
    else {
        return String::new();
    };
    let host = match provider.fixed_host() {
        Some(h) => h.to_string(),
        None => String::from_utf8_lossy(fields[2]).into_owned(),
    };
    let model = String::from_utf8_lossy(fields[3]);
    format!(
        "{} at {host}, model {model}, with a new key",
        provider.label()
    )
}

/// A model name is plain: it starts with a letter or digit, holds only letters, digits and `. - _ :`,
/// and never `..`. A `/` (some self-hosted servers name models `org/name`) is allowed only for the
/// compatible kind, because Gemini puts the model in the URL path.
fn check_model(model: &str, provider: Provider) -> Result<(), OperatorError> {
    let slash_ok = provider == Provider::Compatible;
    let bad = model.is_empty()
        || model.len() > MAX_MODEL
        || !model.as_bytes()[0].is_ascii_alphanumeric()
        || model.contains("..")
        || model.contains("//")
        || model.ends_with('/')
        || !model.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'.' | b'-' | b'_' | b':')
                || (slash_ok && b == b'/')
        });
    if bad {
        return Err(OperatorError::Malformed("ai model"));
    }
    Ok(())
}

/// A compatible server's host: exactly one of the operator's listed hosts, lower case, nothing
/// else in it. No substring, suffix, port or path match (OWASP SSRF cheat sheet, 2026-12-24
/// copy).
fn check_listed_host(host: &str, listed: &[String]) -> Result<(), OperatorError> {
    if host.is_empty() || host.len() > 253 || host != host.to_ascii_lowercase() {
        return Err(OperatorError::Malformed("ai host"));
    }
    if !listed.iter().any(|l| l == host) {
        return Err(OperatorError::Malformed(
            "ai host (the server's operator has not listed it in FATHOM_AI_HOSTS)",
        ));
    }
    Ok(())
}

/// What the admin page shows. Never the key.
///
/// `value` is the applied setting, if any; `switch_allowed` is Admin › AI's server switch.
pub fn status_json(value: Option<&[u8]>, listed: &[String], switch_allowed: bool) -> Json {
    let mut m: BTreeMap<String, Json> = BTreeMap::new();
    m.insert("serverSwitchAllowed".into(), Json::Bool(switch_allowed));
    m.insert(
        "providers".into(),
        Json::Arr(
            Provider::ALL
                .iter()
                .map(|p| {
                    let mut o = BTreeMap::new();
                    o.insert("word".to_string(), Json::Str(p.word().into()));
                    o.insert("label".to_string(), Json::Str(p.label().into()));
                    o.insert(
                        "host".to_string(),
                        p.fixed_host()
                            .map_or(Json::Null, |h| Json::Str(h.to_string())),
                    );
                    Json::Obj(o)
                })
                .collect(),
        ),
    );
    m.insert(
        "listedHosts".into(),
        Json::Arr(listed.iter().map(|h| Json::Str(h.clone())).collect()),
    );
    match value {
        None => {
            m.insert("configured".into(), Json::Bool(false));
            m.insert("wouldRun".into(), Json::Bool(false));
        }
        Some(v) if is_removal(v) => {
            m.insert("configured".into(), Json::Bool(false));
            m.insert("wouldRun".into(), Json::Bool(false));
        }
        Some(v) => {
            m.insert("configured".into(), Json::Bool(true));
            match parse_value(v, listed) {
                Ok(s) => {
                    m.insert("provider".into(), Json::Str(s.provider.word().into()));
                    m.insert("host".into(), Json::Str(s.host.clone()));
                    m.insert("model".into(), Json::Str(s.model.clone()));
                    m.insert("keyOnFile".into(), Json::Bool(true));
                    m.insert("wouldRun".into(), Json::Bool(switch_allowed));
                }
                Err(_) => {
                    // Saved, but no longer valid (for example the operator took the host off
                    // the list). Said plainly, with nothing from the value in it.
                    m.insert("wouldRun".into(), Json::Bool(false));
                    m.insert(
                        "problem".into(),
                        Json::Str(
                            "The saved settings are not usable now. A host may have been taken off the operator's list."
                                .into(),
                        ),
                    );
                }
            }
        }
    }
    Json::Obj(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-test-0123456789abcdef";

    fn listed() -> Vec<String> {
        vec!["llm.example.org".to_string()]
    }

    fn refused(v: Vec<u8>) -> String {
        match parse_value(&v, &listed()) {
            Err(OperatorError::Malformed(w)) => w.to_string(),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_hosted_provider_takes_its_fixed_host() {
        for (word, host) in [
            ("anthropic", "api.anthropic.com"),
            ("openai", "api.openai.com"),
            ("gemini", "generativelanguage.googleapis.com"),
        ] {
            let s = parse_value(&encode(word, "", "some-model", KEY), &listed()).unwrap();
            assert_eq!(s.host, host);
        }
    }

    #[test]
    fn the_admin_cannot_point_a_vendor_name_at_another_host() {
        let w = refused(encode("openai", "evil.example.org", "m", KEY));
        assert!(w.starts_with("ai host"), "{w}");
    }

    #[test]
    fn a_compatible_host_must_be_listed_exactly() {
        assert!(parse_value(
            &encode("compatible", "llm.example.org", "m", KEY),
            &listed()
        )
        .is_ok());
        for bad in [
            "other.example.org",
            "x.llm.example.org",
            "llm.example.org.evil.org",
            "llm.example.org:8443",
            "LLM.example.org",
            "llm.example.org/v1",
            "https://llm.example.org",
            "",
        ] {
            let w = refused(encode("compatible", bad, "m", KEY));
            assert!(w.starts_with("ai host"), "{bad}: {w}");
        }
    }

    #[test]
    fn mistral_is_named_and_refused() {
        let w = refused(encode("mistral", "", "m", KEY));
        assert!(w.contains("Mistral is not offered yet"), "{w}");
    }

    #[test]
    fn a_model_cannot_climb_or_break_a_url_path() {
        for bad in [
            "../x", "a/../b", "a..b", "/m", "m/", "a//b", ".m", "-m", "m?x=1", "m#x", "m%2f", "a b",
        ] {
            assert_eq!(
                refused(encode("compatible", "llm.example.org", bad, KEY)),
                "ai model",
                "{bad}"
            );
        }
        // A slash is for a self-hosted server's `org/name`, and only there: Gemini puts the model in a path.
        assert!(parse_value(
            &encode(
                "compatible",
                "llm.example.org",
                "meta-llama/Llama-3.1-8B",
                KEY
            ),
            &listed()
        )
        .is_ok());
        assert_eq!(refused(encode("gemini", "", "models/x", KEY)), "ai model");
        assert_eq!(refused(encode("openai", "", "a/b", KEY)), "ai model");
        assert!(parse_value(
            &encode("gemini", "", "gemini-3.5-flash-lite", KEY),
            &listed()
        )
        .is_ok());
        assert!(parse_value(
            &encode("compatible", "llm.example.org", "llama3.1:70b", KEY),
            &listed()
        )
        .is_ok());
    }

    #[test]
    fn a_removal_is_one_field_and_the_summary_never_holds_the_key() {
        assert_eq!(
            remove_value(),
            [1, 0, 0, 0, b'0'],
            "the same bytes as the browser's inAppAiRemoveBytes"
        );
        assert!(check_value(&remove_value(), &listed()).is_ok());
        assert!(parse_value(&remove_value(), &listed()).is_err());
        let off = status_json(Some(&remove_value()), &listed(), true).to_canonical_bytes();
        assert!(String::from_utf8_lossy(&off).contains(r#""configured":false"#));
        assert!(summary(&remove_value()).starts_with("Remove"));
        let v = encode("compatible", "llm.example.org", "local-model", KEY);
        let s = summary(&v);
        assert!(
            s.contains("OpenAI-compatible server at llm.example.org, model local-model"),
            "{s}"
        );
        assert!(!s.contains(KEY) && !s.contains("sk-"), "{s}");
        assert_eq!(
            summary(&encode("openai", "", "m", KEY)),
            "OpenAI at api.openai.com, model m, with a new key"
        );
        assert_eq!(summary(b"junk"), "");
    }

    #[test]
    fn there_is_no_default_model_and_the_name_is_plain() {
        assert_eq!(refused(encode("anthropic", "", "", KEY)), "ai model");
        for bad in ["a b", "m;rm", "m\n", &"x".repeat(101)] {
            assert_eq!(refused(encode("anthropic", "", bad, KEY)), "ai model");
        }
    }

    #[test]
    fn a_key_is_required_and_a_refusal_never_holds_it() {
        for bad in ["", "short", "has space in it", "tab\tin-it-12345"] {
            let v = encode("anthropic", "", "m", bad);
            let w = refused(v);
            assert_eq!(w, "ai key");
            assert!(!w.contains(bad) || bad.is_empty());
        }
        assert_eq!(
            refused(encode("anthropic", "", "m", &"k".repeat(513))),
            "ai key"
        );
    }

    #[test]
    fn the_wrong_shape_is_refused() {
        let mut v = encode("anthropic", "", "m", KEY);
        crypto::lp(&mut v, b"extra");
        assert_eq!(refused(v), "ai settings");
        assert_eq!(refused(Vec::new()), "ai settings");
        let mut other = Vec::new();
        for f in ["2", "anthropic", "", "m", KEY] {
            crypto::lp(&mut other, f.as_bytes());
        }
        assert_eq!(refused(other), "ai settings version");
        assert_eq!(refused(encode("unknown", "", "m", KEY)), "ai provider");
    }

    /// The same bytes the browser builds (`inAppAiValueBytes` in `client/src/api/console.ts`,
    /// pinned by the same vector in `console.inAppAi.test.ts`), so the two cannot drift.
    #[test]
    fn the_layout_matches_the_browsers() {
        let want = "010000003109000000616e7468726f70696300000000010000006d0d000000736b2d746573742d3132333435";
        let got: String = encode("anthropic", "", "m", "sk-test-12345")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn the_key_never_prints() {
        let s = parse_value(&encode("anthropic", "", "m", KEY), &listed()).unwrap();
        assert!(!format!("{s:?}").contains(KEY));
        let status = status_json(Some(&encode("anthropic", "", "m", KEY)), &listed(), true);
        let bytes = status.to_canonical_bytes();
        assert!(!String::from_utf8_lossy(&bytes).contains(KEY));
    }

    #[test]
    fn the_status_says_what_would_run() {
        let v = encode("compatible", "llm.example.org", "local-model", KEY);
        let on = status_json(Some(&v), &listed(), true).to_canonical_bytes();
        let off = status_json(Some(&v), &listed(), false).to_canonical_bytes();
        let none = status_json(None, &listed(), true).to_canonical_bytes();
        assert!(String::from_utf8_lossy(&on).contains(r#""wouldRun":true"#));
        assert!(String::from_utf8_lossy(&off).contains(r#""wouldRun":false"#));
        assert!(String::from_utf8_lossy(&none).contains(r#""configured":false"#));
        // A host taken off the operator's list: saved, not usable, nothing leaks.
        let gone = status_json(Some(&v), &[], true).to_canonical_bytes();
        let gone = String::from_utf8_lossy(&gone);
        assert!(gone.contains(r#""wouldRun":false"#) && gone.contains("problem"));
        assert!(!gone.contains(KEY));
    }
}
