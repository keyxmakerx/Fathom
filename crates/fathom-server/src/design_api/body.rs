//! Reading a signed JSON body's fields, for the routers under `design_api`: the one copy of
//! each reader (`.context/conventions.md`, one copy of each rule). Each takes the field out of
//! the body, so a field read twice is a refusal, and any field of the wrong type is
//! "malformed request body".

use std::collections::BTreeMap;

use fathom_canon::Json;

use super::{str_field, RouteError};
use crate::crypto::unhex;
use crate::sessions::SessionError;

pub(super) fn malformed(what: &'static str) -> RouteError {
    SessionError::Malformed(what).into()
}

/// A field that is a string or absent (`null` counts as absent).
pub(super) fn opt_str(
    m: &mut BTreeMap<String, Json>,
    key: &str,
) -> Result<Option<String>, RouteError> {
    match m.remove(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(s)) => Ok(Some(s)),
        Some(_) => Err(malformed("request body")),
    }
}

/// A field that must be a string.
pub(super) fn need_str(m: &mut BTreeMap<String, Json>, key: &str) -> Result<String, RouteError> {
    str_field(m, key)?.ok_or_else(|| malformed("request body"))
}

/// A field that must be a whole number.
pub(super) fn need_int(m: &mut BTreeMap<String, Json>, key: &str) -> Result<i64, RouteError> {
    match m.remove(key) {
        Some(Json::Int(n)) => Ok(n),
        _ => Err(malformed("request body")),
    }
}

/// A field that must be `true` or `false`.
pub(super) fn need_bool(m: &mut BTreeMap<String, Json>, key: &str) -> Result<bool, RouteError> {
    match m.remove(key) {
        Some(Json::Bool(b)) => Ok(b),
        _ => Err(malformed("request body")),
    }
}

/// A key fingerprint: 32 bytes as hex.
pub(super) fn fpr(text: &str) -> Result<[u8; 32], RouteError> {
    unhex(text)
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .ok_or_else(|| malformed("key fingerprint"))
}

/// The body's `signature`: 64 bytes as hex.
pub(super) fn signature(m: &mut BTreeMap<String, Json>) -> Result<Vec<u8>, RouteError> {
    unhex(&need_str(m, "signature")?)
        .filter(|s| s.len() == 64)
        .ok_or_else(|| malformed("signature"))
}
