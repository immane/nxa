use super::*;

pub(super) fn decode_continuation(value: &Value) -> Result<ContinuationData, AgentError> {
    let object = value.as_object().ok_or_else(invalid)?;
    only_allowed_keys(object, &["adapter", "scope", "bytes_hex"], &[]).ok_or_else(invalid)?;
    let adapter = string_field(object, "adapter")?;
    let scope = string_field(object, "scope")?;
    let bytes_hex = string_field(object, "bytes_hex")?;
    if bytes_hex.len() > nxa_core::MAX_CONTINUATION_BYTES.saturating_mul(2) {
        return Err(limit_error("peer provider continuation exceeds its bound"));
    }
    let bytes = hex_decode(bytes_hex).ok_or_else(invalid)?;
    ContinuationData::new(adapter, scope, bytes).map_err(|_| invalid())
}
pub(super) fn encode_continuation(continuation: &ContinuationData) -> Value {
    json!({
        "adapter": continuation.adapter(),
        "scope": continuation.scope(),
        "bytes_hex": hex_encode(continuation.bytes()),
    })
}
