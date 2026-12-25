//! **Fathom's own AI: the request to each provider and the reading of its answer** (ADR-0109).
//!
//! Pure functions, no network. [`build`] makes the one HTTP request a call is; [`read_answer`]
//! takes the text out of the answer. What is pinned here, and tested to the byte in
//! `tests` below, because a header an admin could set or a provider could change under us is a
//! way to leak a key or to talk to the wrong API:
//!
//! - the scheme (`https`, port 443, from `OutsideUrl`), the path, and the method;
//! - every header: name, and for the version headers their value. An admin gives a provider, a
//!   model, a host (compatible kind only) and a key, and nothing else reaches a header;
//! - the key goes in **one header** and nowhere else, never the URL and never the body.
//!   Anthropic and OpenAI take `Authorization: Bearer`; Gemini takes `x-goog-api-key`.
//!   Sources, read 2026-12-25: platform.claude.com/docs/en/api/overview, developers.openai.com
//!   chat completions reference, ai.google.dev/api/generate-content (the docs' own examples put
//!   the key in the URL; Fathom does not).
//!
//! The model is given **no tools**, no tool results and no URL to fetch: one user message in,
//! text out. Any answer block that is not plain text is dropped, and an answer that stops for a
//! reason other than finishing is reported as stopped, never as an answer.

use fathom_canon::Json;

use crate::in_app_ai::{AiSettings, Provider};
use crate::vault_outside::{HttpAnswer, HttpRequest, OutsideUrl};

/// `anthropic-version`, pinned (platform.claude.com/docs/en/api/overview, read 2026-12-25).
pub const ANTHROPIC_VERSION: &str = "2026-10-21";

/// What one call reads back.
#[derive(Debug, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// Why no answer was taken, in words a person reads. Never carries the key or the body.
#[derive(Debug, PartialEq, Eq)]
pub struct CallFailure(pub String);

fn fail(s: &str) -> CallFailure {
    CallFailure(s.to_string())
}

/// The request for `prompt`, asking for at most `max_tokens` back.
pub fn build(s: &AiSettings, prompt: &str, max_tokens: u32) -> HttpRequest {
    let url = OutsideUrl {
        host: s.host.clone(),
        port: 443,
        prefix: String::new(),
    };
    let key = s.key.expose().clone();
    let obj = |pairs: Vec<(&str, Json)>| {
        Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    };
    let user = |content: Json| {
        obj(vec![
            ("role", Json::Str("user".into())),
            ("content", content),
        ])
    };
    let max = Json::Int(i64::from(max_tokens));
    let (path, headers, body) = match s.provider {
        Provider::Anthropic => (
            "/v1/messages".to_string(),
            vec![
                ("authorization", format!("Bearer {key}")),
                ("anthropic-version", ANTHROPIC_VERSION.to_string()),
                ("content-type", "application/json".to_string()),
            ],
            obj(vec![
                ("model", Json::Str(s.model.clone())),
                ("max_tokens", max),
                (
                    "messages",
                    Json::Arr(vec![user(Json::Str(prompt.to_string()))]),
                ),
            ]),
        ),
        Provider::OpenAi | Provider::Compatible => (
            "/v1/chat/completions".to_string(),
            vec![
                ("authorization", format!("Bearer {key}")),
                ("content-type", "application/json".to_string()),
            ],
            obj(vec![
                ("model", Json::Str(s.model.clone())),
                // OpenAI's current name; a compatible server that wants `max_tokens` is the
                // admin's to choose a different server for, not a setting.
                ("max_completion_tokens", max),
                (
                    "messages",
                    Json::Arr(vec![user(Json::Str(prompt.to_string()))]),
                ),
            ]),
        ),
        Provider::Gemini => (
            format!("/v1beta/models/{}:generateContent", s.model),
            vec![
                ("x-goog-api-key", key),
                ("content-type", "application/json".to_string()),
            ],
            obj(vec![
                (
                    "contents",
                    Json::Arr(vec![obj(vec![
                        ("role", Json::Str("user".into())),
                        (
                            "parts",
                            Json::Arr(vec![obj(vec![("text", Json::Str(prompt.to_string()))])]),
                        ),
                    ])]),
                ),
                ("generationConfig", obj(vec![("maxOutputTokens", max)])),
            ]),
        ),
    };
    HttpRequest {
        method: "POST",
        url,
        path,
        headers,
        body: body.to_canonical_bytes(),
    }
}

fn get<'a>(j: &'a Json, k: &str) -> Option<&'a Json> {
    match j {
        Json::Obj(m) => m.get(k),
        _ => None,
    }
}

fn num(j: Option<&Json>) -> u64 {
    match j {
        Some(Json::Int(i)) if *i >= 0 => *i as u64,
        _ => 0,
    }
}

/// The text of an answer, and what it cost. A non-200, an answer that stopped for any reason but
/// finishing, or one with no plain text is a failure with a plain reason. A provider's own error
/// message is never repeated back: it can echo the request.
pub fn read_answer(provider: Provider, a: &HttpAnswer) -> Result<Reply, CallFailure> {
    match a.status {
        200 => {}
        401 | 403 => return Err(fail("the provider refused the key")),
        404 => return Err(fail("the provider does not know that model or address")),
        429 => {
            return Err(fail(
                "the provider says it is being asked too much; try again later",
            ))
        }
        s if s >= 500 => return Err(fail("the provider had a problem; try again later")),
        _ => return Err(fail("the provider did not accept the request")),
    }
    // Plain JSON from software we do not control; a fraction is read as null (never read here).
    let j = fathom_canon::outside::parse_with(
        &a.body,
        fathom_canon::outside::Options {
            max_depth: 24,
            fractions: fathom_canon::outside::Fractions::AsNull,
        },
    )
    .map_err(|_| fail("the provider's answer was not JSON"))?;
    let (text, stopped_ok, input, output) = match provider {
        Provider::Anthropic => {
            let mut text = String::new();
            if let Some(Json::Arr(blocks)) = get(&j, "content") {
                for b in blocks {
                    if matches!(get(b, "type"), Some(Json::Str(t)) if t == "text") {
                        if let Some(Json::Str(t)) = get(b, "text") {
                            text.push_str(t);
                        }
                    }
                }
            }
            let ok = matches!(get(&j, "stop_reason"), Some(Json::Str(r)) if r == "end_turn" || r == "stop_sequence");
            let u = get(&j, "usage");
            (
                text,
                ok,
                num(u.and_then(|u| get(u, "input_tokens"))),
                num(u.and_then(|u| get(u, "output_tokens"))),
            )
        }
        Provider::OpenAi | Provider::Compatible => {
            let choice = match get(&j, "choices") {
                Some(Json::Arr(c)) => c.first(),
                _ => None,
            };
            let text = match choice
                .and_then(|c| get(c, "message"))
                .and_then(|m| get(m, "content"))
            {
                Some(Json::Str(t)) => t.clone(),
                _ => String::new(),
            };
            let ok = matches!(choice.and_then(|c| get(c, "finish_reason")), Some(Json::Str(r)) if r == "stop");
            let u = get(&j, "usage");
            (
                text,
                ok,
                num(u.and_then(|u| get(u, "prompt_tokens"))),
                num(u.and_then(|u| get(u, "completion_tokens"))),
            )
        }
        Provider::Gemini => {
            let cand = match get(&j, "candidates") {
                Some(Json::Arr(c)) => c.first(),
                _ => None,
            };
            let mut text = String::new();
            if let Some(Json::Arr(parts)) = cand
                .and_then(|c| get(c, "content"))
                .and_then(|c| get(c, "parts"))
            {
                for p in parts {
                    if let Some(Json::Str(t)) = get(p, "text") {
                        text.push_str(t);
                    }
                }
            }
            let ok = matches!(cand.and_then(|c| get(c, "finishReason")), Some(Json::Str(r)) if r == "STOP");
            let u = get(&j, "usageMetadata");
            (
                text,
                ok,
                num(u.and_then(|u| get(u, "promptTokenCount"))),
                num(u.and_then(|u| get(u, "candidatesTokenCount"))),
            )
        }
    };
    if !stopped_ok {
        return Err(fail("the model stopped before it finished, or declined"));
    }
    if text.trim().is_empty() {
        return Err(fail("the provider's answer held no text"));
    }
    Ok(Reply {
        text,
        input_tokens: input,
        output_tokens: output,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::Secret;

    const KEY: &str = "sk-test-0123456789abcdef";

    fn settings(provider: Provider, host: &str, model: &str) -> AiSettings {
        AiSettings {
            provider,
            host: host.to_string(),
            model: model.to_string(),
            key: Secret::new(KEY.to_string()),
        }
    }

    fn names(r: &HttpRequest) -> Vec<&str> {
        r.headers.iter().map(|(k, _)| *k).collect()
    }

    /// The exact headers, path and method each provider is sent, and the key in one place.
    #[test]
    fn each_provider_is_sent_exactly_these_headers_and_the_key_only_in_one() {
        let r = build(
            &settings(
                Provider::Anthropic,
                "api.anthropic.com",
                "claude-sonnet-5-6",
            ),
            "hi",
            16,
        );
        assert_eq!((r.method, r.path.as_str()), ("POST", "/v1/messages"));
        assert_eq!(
            r.headers,
            vec![
                ("authorization", format!("Bearer {KEY}")),
                ("anthropic-version", "2026-10-21".to_string()),
                ("content-type", "application/json".to_string()),
            ]
        );
        let r = build(
            &settings(Provider::OpenAi, "api.openai.com", "gpt-x"),
            "hi",
            16,
        );
        assert_eq!(r.path, "/v1/chat/completions");
        assert_eq!(names(&r), ["authorization", "content-type"]);
        let r = build(
            &settings(Provider::Compatible, "llm.example.org", "m"),
            "hi",
            16,
        );
        assert_eq!(
            (r.url.host.as_str(), r.url.port, r.path.as_str()),
            ("llm.example.org", 443, "/v1/chat/completions")
        );
        assert_eq!(names(&r), ["authorization", "content-type"]);
        let r = build(
            &settings(
                Provider::Gemini,
                "generativelanguage.googleapis.com",
                "gemini-x",
            ),
            "hi",
            16,
        );
        assert_eq!(r.path, "/v1beta/models/gemini-x:generateContent");
        assert_eq!(
            r.headers,
            vec![
                ("x-goog-api-key", KEY.to_string()),
                ("content-type", "application/json".to_string()),
            ]
        );
    }

    /// The key is in no path, no prefix and no body, for every provider.
    #[test]
    fn the_key_is_never_in_the_address_or_the_body() {
        for (p, host) in [
            (Provider::Anthropic, "api.anthropic.com"),
            (Provider::OpenAi, "api.openai.com"),
            (Provider::Gemini, "generativelanguage.googleapis.com"),
            (Provider::Compatible, "llm.example.org"),
        ] {
            let r = build(&settings(p, host, "m"), "a question", 16);
            let body = String::from_utf8(r.body.clone()).unwrap();
            assert!(
                !r.path.contains(KEY) && !r.url.prefix.contains(KEY) && !body.contains(KEY),
                "{p:?}"
            );
            assert!(!r.path.contains('?'), "no query string at all: {p:?}");
            // No tools, no tool choice, no stream.
            for banned in ["tools", "tool_choice", "stream", "functions"] {
                assert!(!body.contains(banned), "{banned} in {p:?}");
            }
        }
    }

    fn answer(status: u16, body: &str) -> HttpAnswer {
        HttpAnswer {
            status,
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn a_plain_answer_is_read_and_anything_else_is_not() {
        let ok = answer(
            200,
            r#"{"content":[{"type":"thinking","thinking":"x"},{"type":"text","text":"ok"},{"type":"tool_use","name":"t"}],"stop_reason":"end_turn","usage":{"input_tokens":9,"output_tokens":2}}"#,
        );
        assert_eq!(
            read_answer(Provider::Anthropic, &ok),
            Ok(Reply {
                text: "ok".into(),
                input_tokens: 9,
                output_tokens: 2
            })
        );
        let cut = answer(
            200,
            r#"{"content":[{"type":"text","text":"o"}],"stop_reason":"max_tokens"}"#,
        );
        assert!(read_answer(Provider::Anthropic, &cut).is_err());
        let oa = answer(
            200,
            r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":5,"completion_tokens":1}}"#,
        );
        assert_eq!(read_answer(Provider::OpenAi, &oa).unwrap().text, "ok");
        let refused = answer(
            200,
            r#"{"choices":[{"message":{"content":null,"refusal":"no"},"finish_reason":"stop"}]}"#,
        );
        assert!(read_answer(Provider::OpenAi, &refused).is_err());
        let tools = answer(
            200,
            r#"{"choices":[{"message":{"content":"x"},"finish_reason":"tool_calls"}]}"#,
        );
        assert!(read_answer(Provider::Compatible, &tools).is_err());
        let g = answer(
            200,
            r#"{"candidates":[{"content":{"parts":[{"text":"ok"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":4,"candidatesTokenCount":1}}"#,
        );
        assert_eq!(read_answer(Provider::Gemini, &g).unwrap().output_tokens, 1);
        let blocked = answer(200, r#"{"candidates":[{"finishReason":"SAFETY"}]}"#);
        assert!(read_answer(Provider::Gemini, &blocked).is_err());
    }

    /// A provider's own error text is never repeated: it can echo the request, key included.
    #[test]
    fn a_failure_says_why_in_our_words_and_never_repeats_the_provider() {
        let echo = format!(r#"{{"error":{{"message":"bad key {KEY}"}}}}"#);
        for status in [400u16, 401, 403, 404, 429, 500, 503] {
            let e = read_answer(Provider::OpenAi, &answer(status, &echo)).unwrap_err();
            assert!(
                !e.0.contains(KEY) && !e.0.contains("bad key"),
                "{status}: {}",
                e.0
            );
        }
        assert!(read_answer(Provider::Anthropic, &answer(200, "not json")).is_err());
    }
}
