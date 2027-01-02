use super::*;

// A group closes only when all parallel calls have results. Validate the whole
// input before offering any range, including user/history boundaries.
pub(super) fn summary_removable_ranges(
    items: &[ModelContextItem],
    history_len: usize,
    recent_retention_tokens: u64,
) -> Option<Vec<(usize, usize)>> {
    if !items.first().is_some_and(ModelContextItem::starts_exchange)
        || !items
            .get(history_len)
            .is_some_and(ModelContextItem::starts_exchange)
        || !context_calls_are_paired(items)
    {
        return None;
    }
    let mut pending = HashSet::new();
    let mut groups = Vec::new();
    let mut start = 1;
    for (index, item) in items.iter().enumerate() {
        match item {
            item if item.starts_exchange() => {
                if !pending.is_empty() {
                    return None;
                }
                start = index + 1;
            }
            item if is_retained_evidence(item) => {
                // Never include a previous projection in new summary source.
                if !pending.is_empty() {
                    return None;
                }
                start = index + 1;
            }
            ModelContextItem::AssistantCall { call, .. } => {
                pending.insert(call.call());
            }
            ModelContextItem::AssistantDeniedCall { call, .. } => {
                pending.insert(call);
            }
            ModelContextItem::ToolResult { call, .. } => {
                pending.remove(call);
                if pending.is_empty() {
                    groups.push((start, index + 1));
                    start = index + 1;
                }
            }
            _ => {}
        }
    }
    let mut protected_groups = 3usize.min(groups.len());
    if recent_retention_tokens > 0 && !groups.is_empty() {
        let mut retained_tokens =
            groups[groups.len() - protected_groups..]
                .iter()
                .fold(0u64, |total, &(start, end)| {
                    total.saturating_add(estimated_input_tokens_for(0, 0, &items[start..end], 0, 0))
                });
        while protected_groups < groups.len() && retained_tokens < recent_retention_tokens {
            let (start, end) = groups[groups.len() - protected_groups - 1];
            retained_tokens = retained_tokens.saturating_add(estimated_input_tokens_for(
                0,
                0,
                &items[start..end],
                0,
                0,
            ));
            protected_groups += 1;
        }
    }
    let old_groups = groups.len().saturating_sub(protected_groups);
    let mut ranges = Vec::new();
    let mut task_start = 0;
    while task_start < items.len() {
        let end = items[task_start + 1..]
            .iter()
            .position(ModelContextItem::starts_exchange)
            .map_or(items.len(), |offset| task_start + 1 + offset);
        if task_start < history_len
            && end <= history_len
            && !items[task_start..end].iter().any(is_retained_evidence)
            && !groups[old_groups..]
                .iter()
                .any(|&(start, _)| start >= task_start && start < end)
        {
            ranges.push((task_start, end));
        } else {
            ranges.extend(
                groups[..old_groups]
                    .iter()
                    .copied()
                    .filter(|&(start, stop)| start >= task_start && stop <= end),
            );
        }
        task_start = end;
    }
    Some(ranges)
}
// One deterministic record per uncertain result; never retain assistant traces.
// A bounded text constructor failure pins source rather than clipping identities.
pub(super) fn retained_outcome_evidence(
    items: &[ModelContextItem],
) -> Option<Vec<ModelContextItem>> {
    let mut records = Vec::new();
    for item in items {
        let ModelContextItem::ToolResult {
            call,
            item_key,
            provider_ref,
            tool,
            outcome,
        } = item
        else {
            continue;
        };
        if history_exchange_effects_certain(std::slice::from_ref(item)) {
            continue;
        }
        let proposal = items.iter().find(|item| match item {
            ModelContextItem::AssistantCall { call: proposal, .. } => proposal.call() == call,
            ModelContextItem::AssistantDeniedCall { call: proposal, .. } => proposal == call,
            _ => false,
        })?;
        let identity = match proposal {
            ModelContextItem::AssistantCall {
                item_key,
                provider_ref,
                call,
                ..
            } => format!(
                "run={:?} turn={:?} call={:?} tool={:?} item_key={:?} provider_ref={:?} normalized_arguments={:?}",
                call.run().as_str(),
                call.turn().as_str(),
                call.call().as_str(),
                call.tool(),
                item_key.as_str(),
                provider_ref.as_str(),
                call.args().as_str()
            ),
            ModelContextItem::AssistantDeniedCall {
                call, candidate, ..
            } => format!(
                "denied_call={:?} run/turn=unavailable tool={:?} item_key={:?} provider_ref={:?} unvalidated_arguments={:?}",
                call.as_str(),
                candidate.tool_name(),
                candidate.item_key(),
                candidate.provider_ref(),
                candidate.arguments_json()
            ),
            _ => return None,
        };
        let (output_preview, preview_omitted) =
            evidence_output_preview(outcome.content(), EVIDENCE_PREVIEW_BYTES);
        let text = format!(
            "{EVIDENCE_LABEL}{identity}\nresult_call={:?} result_tool={tool:?} result_item_key={:?} result_provider_ref={:?} status={:?} effect={:?} evidence={:?} original_output_truncated={} output_bytes={} preview_omitted={} output_preview={output_preview:?}",
            call.as_str(),
            item_key.as_str(),
            provider_ref.as_str(),
            outcome.status(),
            outcome.effect(),
            outcome.evidence(),
            outcome.is_truncated(),
            outcome.content().len(),
            preview_omitted,
        );
        records.push(ModelContextItem::assistant_text(EVIDENCE_KEY, text).ok()?);
    }
    Some(records)
}
pub(super) fn evidence_output_preview(output: &str, max_bytes: usize) -> (String, bool) {
    if output.len() <= max_bytes {
        return (output.to_owned(), false);
    }
    let head_budget = max_bytes / 2;
    let tail_budget = max_bytes - head_budget;
    let mut head_end = head_budget;
    while !output.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = output.len() - tail_budget;
    while !output.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    (
        format!(
            "{}[middle of archived output omitted]{}",
            &output[..head_end],
            &output[tail_start..]
        ),
        true,
    )
}
