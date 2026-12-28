//! Shared revision-1 extension schema validation and strict JSON parsing.

use crate::Error;
use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;
use std::sync::OnceLock;

/// Revision of the embedded extension protocol schema.
pub const SCHEMA_VERSION: u64 = 1;

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
const SCHEMA_JSON: &str = include_str!("../../../protocol/v1.schema.json");

struct StrictValue(Value);

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(ValueVisitor)
    }
}

struct ValueVisitor;

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = StrictValue;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Null))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Null))
    }

    fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        StrictValue::deserialize(deserializer)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Bool(value)))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Number(value.into())))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Number(value.into())))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        serde_json::Number::from_f64(value)
            .map(|number| StrictValue(Value::Number(number)))
            .ok_or_else(|| de::Error::custom("invalid JSON number"))
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::String(value.to_owned())))
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::String(value)))
    }

    fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut values = Vec::new();
        while let Some(element) = sequence.next_element::<StrictValue>()? {
            values.push(element.0);
        }
        Ok(StrictValue(Value::Array(values)))
    }

    fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut object = Map::new();
        while let Some(key) = access.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(de::Error::custom("duplicate JSON key"));
            }
            let value = access.next_value::<StrictValue>()?;
            object.insert(key, value.0);
        }
        Ok(StrictValue(Value::Object(object)))
    }
}

/// Parse UTF-8 JSON while rejecting duplicate object keys at every depth.
pub(crate) fn parse(bytes: &[u8]) -> Result<Value, Error> {
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let value = StrictValue::deserialize(&mut deserializer).map_err(|_| Error::Protocol)?;
    deserializer.end().map_err(|_| Error::Protocol)?;
    Ok(value.0)
}

fn schema() -> &'static Value {
    static SCHEMA: OnceLock<Value> = OnceLock::new();
    SCHEMA.get_or_init(|| {
        parse(SCHEMA_JSON.as_bytes())
            .expect("embedded extension protocol schema must be valid JSON")
    })
}

fn definitions() -> &'static Map<String, Value> {
    schema()
        .get("definitions")
        .and_then(Value::as_object)
        .expect("embedded extension protocol schema must define definitions")
}

fn fail() -> Error {
    Error::Protocol
}

fn is_safe_integer(value: &Value) -> bool {
    if let Some(number) = value.as_i64() {
        return (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&number);
    }
    value
        .as_u64()
        .is_some_and(|number| number <= MAX_SAFE_INTEGER as u64)
}

fn is_nonnegative_safe_integer(value: &Value) -> bool {
    value
        .as_u64()
        .is_some_and(|number| number <= MAX_SAFE_INTEGER as u64)
}

fn matches_type(kind: &str, value: &Value) -> bool {
    match kind {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "integer" => is_safe_integer(value),
        "number" => value
            .as_number()
            .and_then(serde_json::Number::as_f64)
            .is_some_and(f64::is_finite),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => false,
    }
}

/// Validate one JSON value against the closed schema subset used by revision 1.
pub fn validate_schema(schema: &Value, value: &Value) -> Result<(), Error> {
    let rules = schema.as_object().ok_or_else(fail)?;

    if let Some(reference) = rules.get("$ref") {
        let reference = reference.as_str().ok_or_else(fail)?;
        let name = reference.strip_prefix("#/definitions/").ok_or_else(fail)?;
        return validate_definition(name, value).map(|_| ());
    }

    if let Some(choices) = rules.get("enum") {
        let choices = choices.as_array().ok_or_else(fail)?;
        return if choices.iter().any(|choice| choice == value) {
            Ok(())
        } else {
            Err(Error::Protocol)
        };
    }

    if let Some(branches) = rules.get("oneOf") {
        let branches = branches.as_array().ok_or_else(fail)?;
        let mut matches = 0usize;
        for branch in branches {
            match validate_schema(branch, value) {
                Ok(()) => matches += 1,
                Err(Error::Protocol) => {}
                Err(error) => return Err(error),
            }
        }
        return if matches == 1 {
            Ok(())
        } else {
            Err(Error::Protocol)
        };
    }

    let types: Vec<&str> = match rules.get("type") {
        Some(Value::String(kind)) => vec![kind.as_str()],
        Some(Value::Array(kinds)) => {
            let mut types = Vec::with_capacity(kinds.len());
            for kind in kinds {
                types.push(kind.as_str().ok_or_else(fail)?);
            }
            types
        }
        Some(_) => return Err(fail()),
        None => Vec::new(),
    };
    if !types.iter().any(|kind| matches_type(kind, value)) {
        return Err(fail());
    }

    if let Value::Array(items) = value
        && let Some(item_schema) = rules.get("items")
    {
        for item in items {
            validate_schema(item_schema, item)?;
        }
    }

    if let Value::Object(object) = value {
        if let Some(required) = rules.get("required") {
            for key in required.as_array().ok_or_else(fail)? {
                let key = key.as_str().ok_or_else(fail)?;
                if !object.contains_key(key) {
                    return Err(fail());
                }
            }
        }
        let properties = match rules.get("properties") {
            Some(Value::Object(properties)) => Some(properties),
            Some(_) => return Err(fail()),
            None => None,
        };
        let closed = rules.get("additionalProperties") == Some(&Value::Bool(false));
        for (key, child_value) in object {
            match properties.and_then(|properties| properties.get(key)) {
                Some(child_schema) => validate_schema(child_schema, child_value)?,
                None if closed => return Err(fail()),
                None => {}
            }
        }
    }

    Ok(())
}

/// Validate a value against a named definition.
pub fn validate_definition<'a>(name: &str, value: &'a Value) -> Result<&'a Value, Error> {
    let target = definitions().get(name).ok_or_else(fail)?;
    validate_schema(target, value)?;
    if matches!(name, "Snapshot" | "StdioSnapshot") {
        validate_snapshot_semantics(value)?;
    }
    Ok(value)
}

/// Validate discovery and require an overlap with protocol revision 1.
pub fn validate_discovery(value: &Value) -> Result<&Value, Error> {
    validate_definition("Discovery", value)?;
    let protocol = value
        .get("protocol")
        .and_then(Value::as_object)
        .ok_or_else(fail)?;
    let min = protocol
        .get("min")
        .and_then(Value::as_i64)
        .ok_or_else(fail)?;
    let max = protocol
        .get("max")
        .and_then(Value::as_i64)
        .ok_or_else(fail)?;
    if min <= 1 && max >= 1 {
        Ok(value)
    } else {
        Err(Error::Protocol)
    }
}

pub fn validate_create_request(value: &Value) -> Result<&Value, Error> {
    validate_definition("CreateRequest", value)
}

pub fn validate_create_response(value: &Value) -> Result<&Value, Error> {
    validate_definition("CreateResponse", value)
}

pub fn validate_submit_request(value: &Value) -> Result<&Value, Error> {
    validate_definition("SubmitRequest", value)
}

pub fn validate_submit_response(value: &Value) -> Result<&Value, Error> {
    validate_definition("SubmitResponse", value)
}

/// Validate snapshot lifecycle, outcome and sequence consistency.
pub fn validate_snapshot_semantics(value: &Value) -> Result<(), Error> {
    let snapshot = value.as_object().ok_or_else(fail)?;
    let lifecycle = snapshot.get("lifecycle").and_then(Value::as_str);
    let outcome = snapshot.get("outcome").ok_or_else(fail)?;
    let last_sequence = snapshot.get("last_sequence").ok_or_else(fail)?;
    let valid = if lifecycle == Some("active") {
        outcome.is_null()
    } else {
        !outcome.is_null() && !last_sequence.is_null()
    };
    if valid { Ok(()) } else { Err(Error::Protocol) }
}

pub fn validate_snapshot(value: &Value) -> Result<&Value, Error> {
    validate_definition("Snapshot", value)
}

pub fn validate_grant_error(value: &Value) -> Result<&Value, Error> {
    validate_definition("GrantError", value)
}

pub fn validate_cancel_request(value: &Value) -> Result<&Value, Error> {
    validate_definition("CancelRequest", value)
}

pub fn validate_cancel_response(value: &Value) -> Result<&Value, Error> {
    validate_definition("CancelResponse", value)
}

/// Validate a projected event and its kind-specific detail invariants.
pub fn validate_projected_event(value: &Value) -> Result<&Value, Error> {
    validate_definition("ProjectedEvent", value)?;
    let event = value.as_object().ok_or_else(fail)?;
    let kind = event.get("kind").and_then(Value::as_str).ok_or_else(fail)?;
    let terminal = event
        .get("terminal")
        .and_then(Value::as_bool)
        .ok_or_else(fail)?;
    if terminal != (kind == "run.finished") {
        return Err(fail());
    }
    let detail = event
        .get("detail")
        .and_then(Value::as_object)
        .ok_or_else(fail)?;
    match kind {
        "run.started" => {
            if !detail
                .get("request")
                .and_then(Value::as_str)
                .is_some_and(|request| !request.is_empty())
            {
                return Err(fail());
            }
        }
        "usage.updated" => {
            for key in ["input", "output", "cache_read", "cache_write"] {
                let valid = detail.get(key).is_some_and(|counter| {
                    counter.is_null() || is_nonnegative_safe_integer(counter)
                });
                if !valid {
                    return Err(fail());
                }
            }
            if !matches!(
                detail.get("finality").and_then(Value::as_str),
                Some("provisional" | "final")
            ) {
                return Err(fail());
            }
        }
        "context.reduced" => {
            if !matches!(
                detail.get("method").and_then(Value::as_str),
                Some(
                    "bounded-history"
                        | "combined"
                        | "initial-history-omission"
                        | "summarize"
                        | "truncate"
                        | "summary-failed"
                )
            ) {
                return Err(fail());
            }
            for key in [
                "removed_items",
                "retained_items",
                "item_limit",
                "retained_bytes",
                "byte_limit",
            ] {
                if !detail.get(key).is_some_and(is_nonnegative_safe_integer) {
                    return Err(fail());
                }
            }
        }
        "approval.required" => {
            if detail.get("pending") != Some(&Value::Bool(true)) {
                return Err(fail());
            }
        }
        "run.finished" => {
            if !matches!(
                detail.get("outcome").and_then(Value::as_str),
                Some("completed" | "failed" | "refused" | "cancelled" | "limit-reached")
            ) {
                return Err(fail());
            }
            if !matches!(
                detail.get("persistence").and_then(Value::as_str),
                Some("ephemeral" | "saved" | "save-failed")
            ) {
                return Err(fail());
            }
            if !detail
                .get("error")
                .is_some_and(|error| error.is_null() || error.is_string())
            {
                return Err(fail());
            }
        }
        _ => return Err(fail()),
    }
    Ok(value)
}

pub fn validate_queue_request(value: &Value) -> Result<&Value, Error> {
    validate_definition("QueueRequest", value)
}

pub fn validate_queue_response(value: &Value) -> Result<&Value, Error> {
    validate_definition("QueueResponse", value)
}

pub fn validate_steer_request(value: &Value) -> Result<&Value, Error> {
    validate_definition("SteerRequest", value)
}

pub fn validate_steer_response(value: &Value) -> Result<&Value, Error> {
    validate_definition("SteerResponse", value)
}

pub fn validate_restore_request(value: &Value) -> Result<&Value, Error> {
    validate_definition("RestoreRequest", value)
}

pub fn validate_restore_response(value: &Value) -> Result<&Value, Error> {
    validate_definition("RestoreResponse", value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;

    fn conformance() -> Value {
        parse(include_bytes!(
            "../../../protocol/fixtures/v1-conformance.json"
        ))
        .expect("conformance fixture is valid JSON")
    }

    fn entry_name(entry: &Value) -> &str {
        entry["name"].as_str().unwrap_or("unnamed")
    }

    #[test]
    fn embedded_schema_is_revision_one() {
        let embedded = schema();
        assert_eq!(
            embedded["$id"].as_str(),
            Some("https://nxa.local/protocol/extensions/v1")
        );
        assert_eq!(embedded["version"].as_u64(), Some(SCHEMA_VERSION));
        assert!(definitions().contains_key("ProjectedEvent"));
        assert!(definitions().contains_key("StdioRequestFrame"));
    }

    #[test]
    fn conformance_fixtures_match_shared_validation() {
        let fixture = conformance();
        assert_eq!(fixture["version"].as_u64(), Some(1));
        let cases = fixture["cases"].as_array().expect("cases");
        assert!(cases.len() >= 10);
        for entry in cases {
            let definition = entry["definition"].as_str().expect("definition");
            validate_definition(definition, &entry["value"])
                .unwrap_or_else(|_| panic!("accepted fixture rejected: {}", entry_name(entry)));
        }
        let rejected = fixture["rejected"].as_array().expect("rejected");
        assert!(rejected.len() >= 8);
        for entry in rejected {
            let definition = entry["definition"].as_str().expect("definition");
            assert!(
                matches!(
                    validate_definition(definition, &entry["value"]),
                    Err(Error::Protocol)
                ),
                "rejected fixture accepted: {}",
                entry_name(entry)
            );
        }
        let wire = fixture["wireFixtures"].as_array().expect("wireFixtures");
        assert!(wire.len() >= 15);
        let fixtures_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join("crates/nxa-wire/tests/fixtures");
        for entry in wire {
            let fixture_name = entry["fixture"].as_str().expect("fixture");
            let definition = entry["definition"].as_str().expect("definition");
            let bytes = fs::read(fixtures_dir.join(format!("{fixture_name}.json")))
                .unwrap_or_else(|_| panic!("missing wire fixture: {fixture_name}"));
            let value = parse(&bytes).expect("wire fixture is valid JSON");
            validate_definition(definition, &value)
                .unwrap_or_else(|_| panic!("wire fixture rejected: {}", entry_name(entry)));
        }
    }

    #[test]
    fn raw_malformed_and_semantic_checks_fail_closed() {
        let fixture = conformance();
        for entry in fixture["rawMalformed"].as_array().expect("rawMalformed") {
            let text = entry["text"].as_str().expect("text");
            match parse(text.as_bytes()) {
                Err(Error::Protocol) => {}
                Ok(value) => assert!(
                    matches!(
                        validate_definition("GrantError", &value),
                        Err(Error::Protocol)
                    ),
                    "malformed input accepted: {}",
                    entry_name(entry)
                ),
                Err(other) => panic!(
                    "unexpected parse error for {}: {other:?}",
                    entry_name(entry)
                ),
            }
        }

        let discovery = fixture["cases"]
            .as_array()
            .expect("cases")
            .iter()
            .find(|entry| entry["name"] == "discovery")
            .expect("discovery case")["value"]
            .clone();
        let mut incompatible = discovery.clone();
        incompatible["protocol"] = json!({"min": 2, "max": 2});
        assert!(matches!(
            validate_discovery(&incompatible),
            Err(Error::Protocol)
        ));
        let mut below = discovery.clone();
        below["protocol"] = json!({"min": 0, "max": 0});
        assert!(matches!(validate_discovery(&below), Err(Error::Protocol)));
        let mut partial = discovery.clone();
        partial["protocol"] = json!({"min": 0, "max": 1});
        assert!(validate_discovery(&partial).is_ok());
        let mut overlapping = discovery.clone();
        overlapping["protocol"] = json!({"min": 1, "max": 2});
        assert!(validate_discovery(&overlapping).is_ok());

        let snapshot = fixture["cases"]
            .as_array()
            .expect("cases")
            .iter()
            .find(|entry| entry["name"] == "snapshot-active")
            .expect("snapshot-active case")["value"]
            .clone();
        let mut active_outcome = snapshot.clone();
        active_outcome["outcome"] = json!("completed");
        assert!(matches!(
            validate_snapshot(&active_outcome),
            Err(Error::Protocol)
        ));
        let mut finalized = snapshot.clone();
        finalized["lifecycle"] = json!("finalized");
        assert!(matches!(
            validate_snapshot(&finalized),
            Err(Error::Protocol)
        ));

        let mut finalized = fixture["cases"]
            .as_array()
            .expect("cases")
            .iter()
            .find(|entry| entry["name"] == "snapshot-finalized")
            .expect("snapshot-finalized case")["value"]
            .clone();
        finalized["last_sequence"] = Value::Null;
        assert!(matches!(
            validate_snapshot(&finalized),
            Err(Error::Protocol)
        ));

        let nullable_array = json!({"type": ["array", "null"], "items": {"type": "string"}});
        assert!(validate_schema(&nullable_array, &Value::Null).is_ok());
        assert!(matches!(
            validate_schema(&nullable_array, &json!(["ok", 7])),
            Err(Error::Protocol)
        ));

        let mut event = json!({
            "epoch": 1,
            "session": "session-one",
            "run": "run-1",
            "cursor": 0,
            "source_sequence": 0,
            "kind": "usage.updated",
            "terminal": false,
            "detail": {"input": 1, "output": 2, "cache_read": null, "cache_write": null, "finality": "final"}
        });
        assert!(validate_projected_event(&event).is_ok());
        event["detail"]["input"] = json!(-1);
        assert!(matches!(
            validate_projected_event(&event),
            Err(Error::Protocol)
        ));
    }

    #[test]
    fn strict_parse_rejects_duplicate_keys_and_malformed_json() {
        assert_eq!(
            parse(br#"{"a":[1,true,null,"x"]}"#).expect("valid JSON"),
            json!({"a": [1, true, null, "x"]})
        );
        assert!(matches!(
            parse(br#"{"error":"a","error":"b"}"#),
            Err(Error::Protocol)
        ));
        assert!(matches!(
            parse(br#"{"outer":{"x":1,"x":2}}"#),
            Err(Error::Protocol)
        ));
        assert!(matches!(
            parse(br#"{"a":1,"\u0061":2}"#),
            Err(Error::Protocol)
        ));
        assert!(matches!(parse(b""), Err(Error::Protocol)));
        assert!(matches!(parse(b"{\"error\":"), Err(Error::Protocol)));
        assert!(matches!(
            parse(br#"{"a":1} trailing"#),
            Err(Error::Protocol)
        ));
        assert!(matches!(parse(b"\"\xff\""), Err(Error::Protocol)));
        assert!(matches!(parse(b"{\"a\":NaN}"), Err(Error::Protocol)));
    }
}
