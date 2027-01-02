use super::*;

pub(super) fn prunable_outcome(
    status: ExecutionStatus,
    effect: EffectState,
    evidence: Evidence,
) -> bool {
    effect != EffectState::Unknown
        && evidence != Evidence::Uncertain
        && !matches!(
            status,
            ExecutionStatus::Cancelled | ExecutionStatus::TimedOut | ExecutionStatus::Interrupted
        )
}
pub(super) fn pruned_tool_call(
    call: &nxa_core::ToolCall,
    status: ExecutionStatus,
    effect: EffectState,
    evidence: Evidence,
) -> Result<Option<nxa_core::ToolCall>, AgentError> {
    let Some(reference) = pruned_arguments_json(
        call.tool().name(),
        call.args().as_str(),
        status,
        effect,
        evidence,
    ) else {
        return Ok(None);
    };
    let arguments = nxa_core::NormalizedArgs::new(reference)?;
    Ok(Some(nxa_core::ToolCall::new(
        call.run().clone(),
        call.turn().clone(),
        call.call().clone(),
        call.tool().clone(),
        arguments,
    )))
}
pub(super) fn pruned_arguments_json(
    tool: &str,
    arguments: &str,
    status: ExecutionStatus,
    effect: EffectState,
    evidence: Evidence,
) -> Option<String> {
    if arguments.len() <= PRECOMPACTION_ARGUMENT_THRESHOLD_BYTES {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(arguments).ok()?;
    let object = parsed.as_object()?;
    let path = object
        .get("path")
        .and_then(serde_json::Value::as_str)
        .map(|path| bounded_text(path, 512));
    let content = object.get("content").and_then(serde_json::Value::as_str);
    let mut reference = serde_json::json!({
        PRUNED_ARGUMENTS_KEY: {
            "tool": tool,
            "path": path,
            "original_arguments_bytes": arguments.len(),
            "arguments_digest": format!("fnv1a64:{}", fnv1a64_hex(arguments.as_bytes())),
            "outcome": {
                "status": format!("{status:?}"),
                "effect": format!("{effect:?}"),
                "evidence": format!("{evidence:?}"),
            },
            "note": "Full arguments were pruned from this active model view after an observed outcome. The original source record remains archived; this reference is not an executable tool call.",
        }
    });
    if let Some(content) = content {
        reference[PRUNED_ARGUMENTS_KEY]["content_bytes"] = serde_json::Value::from(content.len());
        reference[PRUNED_ARGUMENTS_KEY]["content_digest"] =
            serde_json::Value::String(format!("fnv1a64:{}", fnv1a64_hex(content.as_bytes())));
    }
    let rendered = serde_json::to_string(&reference).ok()?;
    (rendered.len() < arguments.len()).then_some(rendered)
}
pub(super) fn bounded_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...[path truncated]", &text[..end])
}
/// Non-cryptographic stable fingerprint for local argument references.
pub(super) fn fnv1a64_hex(bytes: &[u8]) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}
/// Selects bounded, deduplicated diagnostic lines from omitted command output.
/// Repetition is reported as a count rather than silently collapsed; the
/// complete capture remains retrievable. Selection is host-side and needs no
/// model call.
pub(super) fn diagnostic_digest(omitted: &str) -> String {
    let mut selected: Vec<(&str, usize)> = Vec::new();
    let mut omitted_distinct = 0usize;
    for line in omitted.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if !DIAGNOSTIC_TOKENS.iter().any(|token| lower.contains(token)) {
            continue;
        }
        if let Some((_, count)) = selected
            .iter_mut()
            .find(|(existing, _)| *existing == trimmed)
        {
            *count = count.saturating_add(1);
            continue;
        }
        if selected.len() >= DIAGNOSTIC_DIGEST_MATCHES {
            omitted_distinct = omitted_distinct.saturating_add(1);
            continue;
        }
        selected.push((trimmed, 1));
    }
    if selected.is_empty() {
        return String::new();
    }
    let mut digest = String::from("[selected diagnostic lines from omitted middle]\n");
    for (index, (line, count)) in selected.iter().enumerate() {
        let line = diagnostic_line(line);
        let numbered = if *count > 1 {
            format!("{line} [repeated {count} times]\n")
        } else {
            format!("{line}\n")
        };
        if digest.len().saturating_add(numbered.len()) > DIAGNOSTIC_DIGEST_BYTES {
            omitted_distinct = omitted_distinct.saturating_add(selected.len() - index);
            break;
        }
        digest.push_str(&numbered);
    }
    if omitted_distinct > 0 {
        digest.push_str(&format!(
            "[{omitted_distinct} additional distinct diagnostic lines not shown; use host_archive to search]\n"
        ));
    }
    digest
}
pub(super) fn diagnostic_line(text: &str) -> String {
    if text.len() <= DIAGNOSTIC_LINE_BYTES {
        return text.to_owned();
    }
    let mut end = DIAGNOSTIC_LINE_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...[line truncated]", &text[..end])
}
