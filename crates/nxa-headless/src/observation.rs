#[cfg(any(test, feature = "testing"))]
use super::*;

#[cfg(any(test, feature = "testing"))]
impl RunConsumer {
    pub(super) fn new() -> Self {
        Self {
            ordering: OrderedEventConsumer::new(ORDERED_EVENT_BUFFER_CAPACITY),
            transport_over_limit: false,
            retention: Retention::new(),
            tool_started: 0,
            approval_required: 0,
            tool_finished: 0,
            denied_calls: 0,
        }
    }
    pub(super) fn observe(&mut self, event: RunEvent) {
        if self.ordering.active_run().is_none() {
            self.ordering.adopt_from(event.run(), event.seq());
        }
        let ready = match self.ordering.push(event) {
            Ok(ready) => ready,
            Err(_) => {
                // Unlike TUI presentation, a headless report cannot skip a
                // valid record and still claim success, even if a later
                // predecessor or terminal allows the stream to resume.
                self.transport_over_limit = true;
                return;
            }
        };
        for event in ready {
            self.observe_ordered(event);
        }
    }
    pub(super) fn ensure_report_complete(&self) -> Result<(), HeadlessError> {
        if self.transport_over_limit {
            return Err(HeadlessError::Operation(
                "event ordering buffer saturated; refusing an incomplete report".to_owned(),
            ));
        }
        if self.retention.over_limit {
            return Err(HeadlessError::Operation(
                "mandatory control records exceed the finite report retention budget".to_owned(),
            ));
        }
        Ok(())
    }
    pub(super) fn flush_ordered(&mut self) {
        for event in self.ordering.flush() {
            self.observe_ordered(event);
        }
    }
    pub(super) fn observe_ordered(&mut self, event: RunEvent) {
        match event.payload() {
            EventPayload::ToolStarted(_) => self.tool_started += 1,
            EventPayload::ApprovalRequired(_) => self.approval_required += 1,
            EventPayload::ToolFinished(info) => {
                self.tool_finished += 1;
                if info.outcome.status() == nxa_core::ExecutionStatus::Denied {
                    self.denied_calls += 1;
                }
            }
            _ => {}
        }
        self.retention.retain(event);
    }
}

#[cfg(any(test, feature = "testing"))]
pub(super) fn script_for(task: &str) -> Vec<Vec<nxa_core::ProviderEvent>> {
    if let Some(_rest) = task.strip_prefix("deny:") {
        vec![
            tool_turn(vec![candidate(
                "item-1",
                "prov-ref-1",
                "host_write",
                r#"{"path":"dst"}"#,
            )]),
            stop_turn("done-after-denial"),
        ]
    } else if task.strip_prefix("refuse:").is_some() {
        vec![vec![nxa_core::ProviderEvent::TurnFinished(
            nxa_core::TurnFinished::new(
                nxa_core::FinishReason::Refusal,
                nxa_core::Usage::new(None, None, nxa_core::UsageFinality::Final),
                None,
            ),
        )]]
    } else {
        vec![
            tool_turn(vec![candidate(
                "item-1",
                "prov-ref-1",
                "host_read",
                r#"{"path":"src"}"#,
            )]),
            stop_turn("fake-answer"),
        ]
    }
}
#[cfg(any(test, feature = "testing"))]
pub(super) fn format_event(event: &RunEvent) -> String {
    let head = format!(
        "rev={OUTPUT_REV} type=event seq={} run={} kind=",
        event.seq(),
        event.run().as_str(),
    );
    match event.payload() {
        EventPayload::RunStarted { request } => {
            format!("{head}run-started request={}", request.as_str())
        }
        EventPayload::UserSteered { request, .. } => {
            format!("{head}user-steered request={}", request.as_str())
        }
        EventPayload::ChildDelivered(result) => {
            format!(
                "{head}child-delivered parent={} job={} status={}",
                result.parent(),
                result.job().as_str(),
                result.status().as_str()
            )
        }
        EventPayload::AssistantTextDelta(text) => format!(
            "{}text item={} text-len={} text={}",
            head,
            sanitize(&text.item_key),
            text.text.len(),
            sanitize(&text.text),
        ),
        EventPayload::AssistantReasoningDelta(_) => format!("{head}reasoning-redacted"),
        EventPayload::ContextReduced {
            method,
            removed_items,
            retained_items,
            item_limit,
            retained_bytes,
            byte_limit,
        } => format!(
            "{head}context-reduced method={} removed-items={removed_items} retained-items={retained_items} item-limit={item_limit} retained-bytes={retained_bytes} byte-limit={byte_limit}",
            method.as_str()
        ),
        EventPayload::ModelRequestStarted {
            turn: _,
            purpose,
            estimated_input_tokens,
            raw_estimated_input_tokens,
            estimate_scale_millis,
            context_window_tokens,
            context_trigger_percent,
            context_target_percent,
            compaction_strategy,
            max_output_tokens,
            projected_tool_outputs,
        } => format!(
            "{head}model-request purpose={purpose:?} estimated-input={} raw-estimated-input={} estimate-scale-millis={estimate_scale_millis} window={} trigger={context_trigger_percent} target={context_target_percent} strategy={compaction_strategy:?} max-output={} projected-tool-outputs={projected_tool_outputs}",
            estimated_input_tokens.map_or_else(|| "unknown".to_owned(), |n| n.to_string()),
            raw_estimated_input_tokens.map_or_else(|| "unknown".to_owned(), |n| n.to_string()),
            context_window_tokens.map_or_else(|| "unknown".to_owned(), |n| n.to_string()),
            max_output_tokens.map_or_else(|| "unknown".to_owned(), |n| n.to_string()),
        ),
        EventPayload::ModelRequestFinished {
            turn: _,
            response_validated,
        } => {
            format!("{head}model-response response-validated={response_validated}")
        }
        EventPayload::ModelResponseDiscarded {
            turn,
            output_limit,
            retry,
        } => {
            let mut line = format!("{head}model-response-discarded turn={}", turn.as_str());
            if let Some(output_limit) = output_limit {
                line.push_str(" output-limit=");
                line.push_str(output_limit.as_str());
                line.push_str(" retry=");
                line.push_str(if *retry { "true" } else { "false" });
            } else if *retry {
                line.push_str(" retry=true");
            }
            line
        }
        EventPayload::ModelRequestRetrying {
            turn,
            attempt,
            max_attempts,
            delay_seconds,
            category,
        } => format!(
            "{head}model-retry turn={} attempt={attempt}/{max_attempts} delay-seconds={delay_seconds} category={}",
            turn.as_str(),
            category.as_str(),
        ),
        EventPayload::ToolCallPreview { item_key } => {
            format!("{head}preview item={}", sanitize(item_key))
        }
        EventPayload::ApprovalRequired(notice) => format!(
            "{head}approval-required approval={} call={} scope={} args-preview={}",
            notice.approval.as_str(),
            notice.call.as_str(),
            sanitize(&notice.scope_summary),
            notice
                .args_preview()
                .map_or_else(|| "none".to_owned(), sanitize),
        ),
        EventPayload::ToolStarted(info) => {
            format!("{head}tool-started call={}", info.call.as_str())
        }
        EventPayload::ToolOutput(progress) => format!(
            "{head}tool-output call={} truncated={} preview-len={}",
            progress.call.as_str(),
            progress.truncated,
            progress.preview.len(),
        ),
        EventPayload::ToolFinished(info) => {
            let outcome = &info.outcome;
            format!(
                "{head}tool-finished call={} status={} effect={} evidence={} truncated={} content-len={} content={}",
                info.call.as_str(),
                execution_name(outcome.status()),
                effect_name(outcome.effect()),
                evidence_name(outcome.evidence()),
                outcome.is_truncated(),
                outcome.content().len(),
                sanitize(outcome.content()),
            )
        }
        EventPayload::UsageUpdated(usage) => format!(
            "{head}usage input={} output={} finality={}",
            usage_tokens(usage.input_tokens()),
            usage_tokens(usage.output_tokens()),
            match usage.finality() {
                nxa_core::UsageFinality::Provisional => "provisional",
                nxa_core::UsageFinality::Final => "final",
            },
        ),
        EventPayload::RunFinished(finished) => {
            // Only static category names and bounded, caller-pre-redacted
            // correlation pairs are exposed; free-form message text is never
            // echoed and no `Debug` formatting is used. Core may attach a
            // typed failure with `RunFinished::with_error`.
            let (error, correlation) = match finished.error() {
                Some(error) => (
                    error.category().as_str(),
                    correlation_name(error.correlation()),
                ),
                None => ("none", "none".to_owned()),
            };
            format!(
                "{head}run-finished outcome={} persistence={} error={error} error-correlation={correlation}",
                outcome_name(finished.outcome()),
                match finished.persistence() {
                    nxa_core::PersistenceState::Ephemeral => "ephemeral",
                    nxa_core::PersistenceState::Saved => "saved",
                    nxa_core::PersistenceState::SaveFailed => "save-failed",
                },
            )
        }
    }
}
/// Encodes safe pre-redacted correlation pairs as one reversible token:
/// `key=value` pairs joined with `,`, then percent-encoded so the field
/// stays a single `key=value` token. Empty correlation is `none`.
#[cfg(any(test, feature = "testing"))]
pub(super) fn correlation_name(correlation: &CorrelationData) -> String {
    if correlation.is_empty() {
        return "none".to_owned();
    }
    let joined = correlation
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join(",");
    sanitize(&joined)
}
#[cfg(any(test, feature = "testing"))]
pub(super) fn execution_name(status: nxa_core::ExecutionStatus) -> &'static str {
    match status {
        nxa_core::ExecutionStatus::Succeeded => "succeeded",
        nxa_core::ExecutionStatus::Failed => "failed",
        nxa_core::ExecutionStatus::Denied => "denied",
        nxa_core::ExecutionStatus::Cancelled => "cancelled",
        nxa_core::ExecutionStatus::TimedOut => "timed-out",
        nxa_core::ExecutionStatus::Interrupted => "interrupted",
    }
}
#[cfg(any(test, feature = "testing"))]
pub(super) fn effect_name(effect: nxa_core::EffectState) -> &'static str {
    match effect {
        nxa_core::EffectState::NotStarted => "not-started",
        nxa_core::EffectState::KnownNotApplied => "known-not-applied",
        nxa_core::EffectState::KnownApplied => "known-applied",
        nxa_core::EffectState::Unknown => "unknown",
    }
}
#[cfg(any(test, feature = "testing"))]
pub(super) fn evidence_name(evidence: nxa_core::Evidence) -> &'static str {
    match evidence {
        nxa_core::Evidence::HostObserved => "host-observed",
        nxa_core::Evidence::PluginReported => "plugin-reported",
        nxa_core::Evidence::Uncertain => "uncertain",
    }
}
#[cfg(any(test, feature = "testing"))]
pub(super) fn usage_tokens(tokens: Option<u64>) -> String {
    tokens.map_or_else(|| "unknown".to_owned(), |value| value.to_string())
}
