//! The small helpers routes use to build answers and read bodies: the one copy of each
//! (`.context/conventions.md`, one copy of each rule). Errors stay each module's own; what is
//! shared here is the shape.

use fathom_canon::Json;

use crate::api::Refusal;
use crate::crypto;
use crate::repo::ScopeId;
use crate::sessions::SessionError;

/// A JSON object from `(key, value)` pairs. A key given twice keeps the last value.
pub fn obj<'a>(entries: impl IntoIterator<Item = (&'a str, Json)>) -> Json {
    Json::Obj(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// A string, or `null` when there is none.
pub fn str_or_null(value: Option<&str>) -> Json {
    value.map_or(Json::Null, |s| Json::Str(s.to_string()))
}

/// A whole number, or `null` when there is none.
pub fn int_or_null(value: Option<i64>) -> Json {
    value.map_or(Json::Null, Json::Int)
}

/// Exactly `n` length-prefixed fields and nothing after them: a signed binary body.
pub fn read_fields(body: &[u8], n: usize) -> Result<Vec<Vec<u8>>, Refusal> {
    let mut rest = body;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let (field, remainder) =
            crypto::read_lp(rest).ok_or(Refusal::from(SessionError::Malformed("request body")))?;
        out.push(field.to_vec());
        rest = remainder;
    }
    if !rest.is_empty() {
        return Err(SessionError::Malformed("request body").into());
    }
    Ok(out)
}

/// One field of [`read_fields`] as UTF-8 text.
pub fn field_text(field: &[u8], what: &'static str) -> Result<String, Refusal> {
    String::from_utf8(field.to_vec()).map_err(|_| SessionError::Malformed(what).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_exactly_n_with_nothing_after() {
        let mut body = Vec::new();
        crypto::lp(&mut body, b"a");
        crypto::lp(&mut body, b"bc");
        assert!(matches!(read_fields(&body, 2), Ok(f) if f == vec![b"a".to_vec(), b"bc".to_vec()]));
        assert!(read_fields(&body, 3).is_err());
        assert!(read_fields(&body, 1).is_err());
        assert!(field_text(&[0xff], "x").is_err());
        assert_eq!(
            obj([("a", Json::Int(1))]),
            Json::Obj([("a".to_string(), Json::Int(1))].into())
        );
        assert_eq!(str_or_null(None), Json::Null);
        assert_eq!(int_or_null(Some(3)), Json::Int(3));
    }
}

/// A scope id that is not one. Each module's error type says what that means to it (a request
/// that is malformed, a stored row that is corrupt) through its own `From<BadScopeId>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadScopeId;

/// A scope id read from text: the one parse every route and read-back shares.
pub fn parse_scope(text: &str) -> Result<ScopeId, BadScopeId> {
    text.parse().map_err(|_| BadScopeId)
}
