use super::*;

pub(super) fn projection_tail(items: &[ModelContextItem], key: &str, label: &str) -> bool {
    items.iter().all(|item| {
        is_retained_evidence(item)
            || is_context_notice(item)
            || matches!(item, ModelContextItem::AssistantText { item_key, text, .. }
                if item_key.as_str() == key && text.as_str().starts_with(label))
    })
}
pub(super) fn conversation_with_projection(
    items: &[ModelContextItem],
    key: &str,
    label: &str,
    memory: Option<&str>,
) -> Result<Vec<ModelContextItem>, AgentError> {
    let mut conversation = items.to_vec();
    if let Some(memory) = memory {
        let index = conversation
            .iter()
            .position(ModelContextItem::starts_exchange)
            .map_or(0, |index| index + 1);
        conversation.insert(
            index,
            ModelContextItem::assistant_text(key, format!("{label}{memory}"))?,
        );
    }
    // A trailing assistant message can be interpreted as a response prefill.
    // Frame a projection-only tail as a separate exchange before the real
    // prompt. Keep the source order, tool pairs and history cursor untouched.
    if let Some(index) = conversation
        .iter()
        .rposition(ModelContextItem::starts_exchange)
        && index + 1 < conversation.len()
        && projection_tail(&conversation[index + 1..], key, label)
    {
        conversation[index..].rotate_left(1);
        conversation.insert(index, ModelContextItem::user_text(PROJECTION_MARKER)?);
    }
    Ok(conversation)
}
pub(super) fn is_assistant_context_item(item: &ModelContextItem) -> bool {
    matches!(
        item,
        ModelContextItem::AssistantText { .. }
            | ModelContextItem::AssistantCall { .. }
            | ModelContextItem::AssistantDeniedCall { .. }
            | ModelContextItem::AssistantReasoning { .. }
    )
}
pub(super) fn valid_context_calls(items: &[ModelContextItem], allow_pending: bool) -> bool {
    let mut seen = HashSet::new();
    let mut pending = HashSet::new();
    for item in items {
        match item {
            ModelContextItem::AssistantCall { call, .. } => {
                if !seen.insert(call.call()) || !pending.insert(call.call()) {
                    return false;
                }
            }
            ModelContextItem::AssistantDeniedCall { call, .. } => {
                if !seen.insert(call) || !pending.insert(call) {
                    return false;
                }
            }
            ModelContextItem::ToolResult { call, .. } if !pending.remove(call) => return false,
            item if allow_pending && item.starts_exchange() && !pending.is_empty() => return false,
            _ => {}
        }
    }
    allow_pending || pending.is_empty()
}
pub(super) fn project_tool_outputs_with(
    items: &[ModelContextItem],
    output_bytes: usize,
    emergency: bool,
    mut budget: impl FnMut(&nxa_core::ToolId, bool) -> Option<usize>,
) -> Result<Vec<ModelContextItem>, AgentError> {
    let mut projected = items.to_vec();
    if output_bytes == 0 || !valid_context_calls(items, emergency) {
        return Ok(projected);
    }
    let mut pending = HashSet::new();
    let mut latest_start = 0;
    let mut group_start = 0;
    for (index, item) in items.iter().enumerate() {
        match item {
            ModelContextItem::AssistantCall { call, .. } => {
                if pending.is_empty() {
                    group_start = index;
                }
                pending.insert(call.call());
            }
            ModelContextItem::AssistantDeniedCall { call, .. } => {
                if pending.is_empty() {
                    group_start = index;
                }
                pending.insert(call);
            }
            ModelContextItem::ToolResult { call, .. } => {
                pending.remove(call);
                if pending.is_empty() {
                    latest_start = group_start;
                }
            }
            _ => {}
        }
    }
    for (index, item) in projected.iter_mut().enumerate() {
        let ModelContextItem::ToolResult {
            call,
            tool,
            outcome,
            ..
        } = item
        else {
            continue;
        };
        if emergency && !pending.is_empty() && index >= group_start {
            continue;
        }
        let latest = index >= latest_start;
        let Some(limit) = budget(tool, latest) else {
            continue;
        };
        if limit == 0 || outcome.content().len() <= limit
            || (outcome.is_truncated() && outcome.content().contains("\n[nxa model-context projection: middle of tool output omitted; not a complete result. output_ref="))
        {
            continue;
        }
        let mut prefix_end = limit / 2;
        while !outcome.content().is_char_boundary(prefix_end) {
            prefix_end -= 1;
        }
        let mut suffix_start = outcome.content().len() - limit / 2;
        while !outcome.content().is_char_boundary(suffix_start) {
            suffix_start += 1;
        }
        let diagnostics = if !emergency && tool.name() == "host_exec" {
            diagnostic_digest(&outcome.content()[prefix_end..suffix_start])
        } else {
            String::new()
        };
        let content = format!(
            "{}\n[nxa model-context projection: middle of tool output omitted; not a complete result. output_ref={} status={:?} effect={:?} evidence={:?} original_output_truncated={}. Use host_archive with this output_ref when available to read or search the original captured output. Unknown effects remain unresolved; do not blindly retry.]\n{diagnostics}{}",
            &outcome.content()[..prefix_end],
            call.as_str(),
            outcome.status(),
            outcome.effect(),
            outcome.evidence(),
            outcome.is_truncated(),
            &outcome.content()[suffix_start..]
        );
        if content.len() >= outcome.content().len() {
            continue;
        }
        *outcome = nxa_core::ToolOutcome::from_bounded_content(
            outcome.status(),
            outcome.effect(),
            outcome.evidence(),
            content,
            true,
        )?;
    }
    Ok(projected)
}
