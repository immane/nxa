//! Transport-neutral helpers for the closed experimental extension protocol.
//!
//! HTTP framing, authentication headers and Session ownership remain in the
//! adapter that calls these helpers.

use serde_json::{Map, Value};

use crate::control::ControlError;

/// Returns `(session, run)` for the scoped extension event stream path.
#[must_use]
pub fn events_target(path: &str) -> Option<(&str, &str)> {
    let segments: Vec<&str> = path.split('/').collect();
    match segments.as_slice() {
        [
            "",
            "extensions",
            "v1",
            "sessions",
            session,
            "runs",
            run,
            "events",
        ] if !session.is_empty() && !run.is_empty() => Some((*session, *run)),
        _ => None,
    }
}

/// Strictly parses one closed extension JSON object, rejecting duplicate keys,
/// trailing content and non-object roots.
#[must_use]
pub fn parse_json_object(body: &[u8], max_bytes: usize) -> Option<Map<String, Value>> {
    let text = std::str::from_utf8(body).ok()?;
    let value = nxa_validation::parse_document_object(text, max_bytes).ok()?;
    value.as_object().cloned()
}

/// Maps one control failure to the adapter's stable HTTP status and static
/// safe message. No caller text or secret is ever included.
#[must_use]
pub fn error_reply(error: ControlError) -> (u16, &'static str) {
    match error {
        ControlError::Invalid => (400, "invalid extension request"),
        ControlError::Unauthorized => (401, "extension grant is invalid"),
        ControlError::Expired | ControlError::Forbidden => {
            (403, "extension grant cannot perform operation")
        }
        ControlError::Limit => (429, "extension grant budget is exhausted"),
        ControlError::Conflict => (409, "extension operation conflicts"),
        ControlError::Storage => (503, "extension control storage is unavailable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_target_requires_exact_nonempty_session_and_run() {
        assert_eq!(
            events_target("/extensions/v1/sessions/sess-1/runs/run-1/events"),
            Some(("sess-1", "run-1"))
        );
        for path in [
            "/extensions/v1/sessions//runs/run-1/events",
            "/extensions/v1/sessions/sess-1/runs//events",
            "/extensions/v1/sessions/sess-1/runs/run-1/events?cursor=0",
            "/extensions/v1/sessions/sess-1/runs/run-1/cancel",
        ] {
            assert_eq!(events_target(path), None, "{path}");
        }
    }

    #[test]
    fn parse_json_object_rejects_non_objects_duplicates_and_oversize() {
        assert!(parse_json_object(br#"{"input":"hello"}"#, 64).is_some());
        assert!(parse_json_object(br#"["hello"]"#, 64).is_none());
        assert!(parse_json_object(br#"{"input":"one","input":"two"}"#, 64).is_none());
        assert!(parse_json_object(br#"{"input":"hello"} trailing"#, 64).is_none());
        assert!(parse_json_object(br#"{"input":"hello"}"#, 4).is_none());
    }

    #[test]
    fn error_reply_is_stable_and_static() {
        assert_eq!(
            error_reply(ControlError::Invalid),
            (400, "invalid extension request")
        );
        assert_eq!(
            error_reply(ControlError::Unauthorized),
            (401, "extension grant is invalid")
        );
        assert_eq!(
            error_reply(ControlError::Expired),
            (403, "extension grant cannot perform operation")
        );
        assert_eq!(
            error_reply(ControlError::Forbidden),
            (403, "extension grant cannot perform operation")
        );
        assert_eq!(
            error_reply(ControlError::Limit),
            (429, "extension grant budget is exhausted")
        );
        assert_eq!(
            error_reply(ControlError::Conflict),
            (409, "extension operation conflicts")
        );
        assert_eq!(
            error_reply(ControlError::Storage),
            (503, "extension control storage is unavailable")
        );
    }
}
