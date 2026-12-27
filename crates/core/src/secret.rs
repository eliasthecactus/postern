//! A string that is wiped on drop, never printed, and marked in JSON so it can be stripped.
//!
//! In the vault payload a secret is `{"$secret": "value"}`. Before a document leaves the core for
//! the UI, [`redact`] turns each one into `{"$secret": true}` (set) or `{"$secret": false}` (empty).
//! When the UI sends an edited object back, [`restore`] puts the stored value behind every
//! untouched `true`. The UI therefore edits records without ever holding their secrets.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser::SerializeMap};
use serde_json::Value;
use zeroize::{Zeroize, ZeroizeOnDrop};

pub const MARKER: &str = "$secret";

#[derive(Clone, Default, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn some(&self) -> Option<&str> {
        (!self.0.is_empty()).then_some(self.0.as_str())
    }
}

impl From<String> for Secret {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for Secret {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_empty() { "Secret(empty)" } else { "Secret(***)" })
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry(MARKER, &self.0)?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::Null => Ok(Secret::default()),
            Value::String(s) => Ok(Secret(s)),
            Value::Object(mut map) => match map.remove(MARKER) {
                Some(Value::String(s)) => Ok(Secret(s)),
                None | Some(Value::Null | Value::Bool(false)) => Ok(Secret::default()),
                _ => Err(de::Error::custom("unresolved secret placeholder")),
            },
            _ => Err(de::Error::custom("expected a secret")),
        }
    }
}

fn marker(value: &Value) -> Option<&Value> {
    value.as_object().filter(|m| m.len() == 1).and_then(|m| m.get(MARKER))
}

/// Replaces every secret with a flag that says only whether one is set.
pub fn redact(value: &mut Value) {
    if let Some(inner) = marker(value) {
        let set = matches!(inner, Value::String(s) if !s.is_empty()) || inner == &Value::Bool(true);
        *value = serde_json::json!({ MARKER: set });
        return;
    }
    match value {
        Value::Object(map) => map.values_mut().for_each(redact),
        Value::Array(items) => items.iter_mut().for_each(redact),
        _ => {}
    }
}

/// Fills `{"$secret": true}` placeholders in `incoming` from the same path in `stored`.
pub fn restore(incoming: &mut Value, stored: Option<&Value>) {
    if let Some(inner) = marker(incoming) {
        if inner == &Value::Bool(true) {
            let kept = stored.and_then(marker).and_then(Value::as_str).unwrap_or_default();
            *incoming = serde_json::json!({ MARKER: kept });
        } else if !inner.is_string() {
            *incoming = serde_json::json!({ MARKER: "" });
        }
        return;
    }
    match incoming {
        Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                restore(value, stored.and_then(|s| s.get(key)));
            }
        }
        Value::Array(items) => {
            for (index, value) in items.iter_mut().enumerate() {
                restore(value, stored.and_then(|s| s.get(index)));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redaction_keeps_only_presence() {
        let mut v = json!({"a": {"$secret": "hunter2"}, "b": [{"c": {"$secret": ""}}]});
        redact(&mut v);
        assert_eq!(v, json!({"a": {"$secret": true}, "b": [{"c": {"$secret": false}}]}));
    }

    #[test]
    fn restore_keeps_replaces_and_clears() {
        let stored = json!({"keep": {"$secret": "k"}, "swap": {"$secret": "s"}, "wipe": {"$secret": "w"}});
        let mut edited = json!({"keep": {"$secret": true}, "swap": {"$secret": "new"}, "wipe": {"$secret": false}});
        restore(&mut edited, Some(&stored));
        assert_eq!(edited, json!({"keep": {"$secret": "k"}, "swap": {"$secret": "new"}, "wipe": {"$secret": ""}}));
    }

    #[test]
    fn restore_without_a_stored_value_is_empty() {
        let mut edited = json!({"p": {"$secret": true}});
        restore(&mut edited, None);
        assert_eq!(edited, json!({"p": {"$secret": ""}}));
    }

    #[test]
    fn debug_output_hides_the_value() {
        assert_eq!(format!("{:?}", Secret::new("hunter2")), "Secret(***)");
    }
}
