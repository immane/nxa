use super::*;

pub(super) fn parse_review_response(value: &Value) -> Result<HookOutcome, HookFailure> {
    let object = value.as_object().ok_or(HookFailure::Invalid)?;
    if object.get("v").and_then(Value::as_u64) != Some(1)
        || object.get("op").and_then(Value::as_str) != Some(CAP_REVIEW_RESULT)
    {
        return Err(HookFailure::Invalid);
    }
    let action = object
        .get("action")
        .and_then(Value::as_str)
        .ok_or(HookFailure::Invalid)?;
    let outcome = match action {
        "continue" if object.len() == 3 => HookOutcome::Continue,
        "suggest" if object.len() == 4 => {
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .ok_or(HookFailure::Invalid)?;
            HookOutcome::Suggest {
                text: text.to_owned(),
            }
        }
        "deny" if object.len() == 4 => {
            let reason = object
                .get("reason")
                .and_then(Value::as_str)
                .ok_or(HookFailure::Invalid)?;
            HookOutcome::Deny {
                reason: HookReason::new(reason).map_err(|_| HookFailure::Invalid)?,
            }
        }
        _ => return Err(HookFailure::Invalid),
    };
    outcome
        .validate(HookPoint::AfterTaskResult)
        .map_err(|_| HookFailure::Invalid)?;
    Ok(outcome)
}
pub(super) fn parse_profile_response(
    value: &Value,
    expected_profile: &str,
) -> Option<ExternalProfile> {
    let object = value.as_object()?;
    if object.get("v").and_then(Value::as_u64) != Some(1)
        || object.get("op").and_then(Value::as_str) != Some(CAP_PROFILE)
        || object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "v" | "op" | "id" | "read_only" | "delegate" | "tools" | "model"
            )
        })
        || ["v", "op", "id", "read_only", "delegate", "tools"]
            .iter()
            .any(|field| !object.contains_key(*field))
    {
        return None;
    }
    let id = object.get("id").and_then(Value::as_str)?;
    if id != expected_profile {
        return None;
    }
    let read_only = object.get("read_only").and_then(Value::as_bool)?;
    let delegate = object.get("delegate").and_then(Value::as_bool)?;
    let tools = object.get("tools").and_then(Value::as_array)?;
    if tools.len() > MAX_PROFILE_TOOLS {
        return None;
    }
    let tools = tools
        .iter()
        .map(|value| value.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    let model = match object.get("model") {
        None => None,
        Some(value) => Some(value.as_str()?.to_owned()),
    };
    Some(ExternalProfile {
        id: id.to_owned(),
        read_only,
        delegate,
        tools,
        model,
    })
}
