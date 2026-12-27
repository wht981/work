use crate::Error;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::collections::HashSet;
use std::fmt;

pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

pub(super) fn id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

pub(super) fn text(value: &Value) -> Result<&str, Error> {
    value.as_str().filter(|s| id(s)).ok_or(Error::Malformed)
}

/// serde_json::Value alone would silently retain the last duplicate identity.
/// Inspect every object before projection, including nested approval fields.
struct Unique;

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(Unique)
    }
}

impl<'de> Visitor<'de> for Unique {
    type Value = Self;
    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("one JSON value without duplicate keys")
    }
    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self, M::Error> {
        let mut keys = HashSet::new();
        while let Some(k) = map.next_key::<String>()? {
            if !keys.insert(k) {
                return Err(de::Error::custom("duplicate key"));
            }
            map.next_value::<Unique>()?;
        }
        Ok(self)
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Self, S::Error> {
        while seq.next_element::<Unique>()?.is_some() {}
        Ok(self)
    }
    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }
}

pub(super) fn parse(raw: &[u8]) -> Result<Value, Error> {
    if raw.len() > MAX_FRAME_BYTES {
        return Err(Error::Limit);
    }
    serde_json::from_slice::<Unique>(raw).map_err(|_| Error::Malformed)?;
    let v: Value = serde_json::from_slice(raw).map_err(|_| Error::Malformed)?;
    let kinds = ["method", "result", "error"]
        .iter()
        .filter(|k| v.get(**k).is_some())
        .count();
    if v["jsonrpc"] != "2.0" || kinds != 1 || v.get("method").is_some() != v.get("params").is_some()
    {
        return Err(Error::Malformed);
    }
    Ok(v)
}

pub(super) fn request_id(value: &Value) -> bool {
    value.is_i64() || value.as_str().is_some_and(id)
}

pub(super) fn check_error(error: &Value) -> Result<(), Error> {
    if error["code"].as_i64().is_none() || !error["message"].is_string() {
        return Err(Error::Malformed);
    }
    Ok(())
}

// On malformed envelopes inspect only the top-level request identities.
// Duplicated ids must all be fenced, never projected to only the final value.
// Replies use a separate id namespace. No permission is issued on this path.
struct RequestIds;

impl<'de> Visitor<'de> for RequestIds {
    type Value = Vec<Value>;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a JSON-RPC envelope")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let mut ids = Vec::new();
        let mut request = false;
        let mut response = false;
        while let Some(k) = map.next_key::<String>()? {
            match k.as_str() {
                "id" => ids.push(map.next_value::<Value>()?),
                key => {
                    request |= matches!(key, "method" | "params");
                    response |= matches!(key, "result" | "error");
                    map.next_value::<de::IgnoredAny>()?;
                }
            }
        }
        if response && !request {
            ids.clear();
        }
        Ok(ids)
    }
}

pub(super) fn invalid_request_ids(raw: &[u8]) -> Vec<Value> {
    if raw.len() > MAX_FRAME_BYTES {
        return vec![];
    }
    let mut decoder = serde_json::Deserializer::from_slice(raw);
    decoder.deserialize_map(RequestIds).unwrap_or_default()
}

/// Reject contradictions even inside error or update metadata. The alias
/// observed in tests/kimi_code/conflicts.rs can veto, never establish, a
/// session. The required canonical field is checked separately. parse bounds depth.
pub(super) fn check_session_hints(value: &Value, session: Option<&str>) -> Result<(), Error> {
    match value {
        Value::Object(object) => {
            for (key, item) in object {
                if matches!(key.as_str(), "sessionId" | "session_id") {
                    if session.is_none() || item.as_str() != session {
                        return Err(Error::Mismatch);
                    }
                } else {
                    check_session_hints(item, session)?;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                check_session_hints(item, session)?;
            }
        }
        _ => {}
    }
    Ok(())
}
