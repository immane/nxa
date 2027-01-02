//! Optional data is projected after ordinary compaction. It may use spare
//! space but never evict source items, tool pairs or the output reserve.
use super::*;

pub enum ContextFrame {
    TrustedInstruction(String),
    Data(String),
}

/// Trusted, bounded, nonblocking host projection. Called on every attempt.
pub trait ContextSource: Send + Sync {
    fn select(
        &self,
        session: &SessionId,
        run: &RunId,
        bytes: usize,
        tokens: u64,
    ) -> Vec<ContextFrame>;

    /// An ordinary hook has no context-write rights by default.
    fn contribute(&self, _: &SessionId, _: &RunId, _: &str, _: &str) -> bool {
        false
    }
}

impl Runtime {
    #[must_use]
    pub fn with_context_source(mut self, source: Arc<dyn ContextSource>) -> Self {
        self.context_source = Some(source);
        self
    }
}

pub(super) fn project(
    session: &SessionId,
    estimator: TokenEstimator,
    request: ModelRequest,
    source: &dyn ContextSource,
) -> ModelRequest {
    let settings = request.context_management();
    let conversation_bytes = request.conversation().iter().fold(0usize, |total, item| {
        total.saturating_add(item.context_budget_bytes())
    });
    let used = request
        .instructions()
        .payload_bytes()
        .saturating_add(request.context_note_bytes())
        .saturating_add(conversation_bytes);
    let bytes = settings
        .max_conversation_bytes()
        .saturating_sub(used)
        .min(65536);
    let ceiling = settings.window.map_or(u64::MAX, |window| {
        let window = u64::from(window.tokens());
        window.saturating_sub(settings.output_reserve_tokens(window))
    });
    let raw = estimator.raw_estimate(&request);
    let before = estimator.estimate_from_raw(raw);
    let tokens = ceiling.saturating_sub(before).min(24000);
    let frames = source.select(session, request.run(), bytes, tokens);
    if frames.is_empty() || frames.len() > 64 {
        return request;
    }
    let mut instructions = String::new();
    let mut data = String::new();
    // A source exceeding its hard transport bound is malformed. Within
    // that bound, skip individual frames that cannot fit after rendering.
    if frames.iter().any(|frame| match frame {
        ContextFrame::TrustedInstruction(text) | ContextFrame::Data(text) => text.len() > 65536,
    }) {
        return request;
    }
    let limit = before.saturating_add(tokens).min(ceiling);
    let base = request.instructions();
    let marker = nxa_context::contribution_marker_bytes(request.conversation());
    let data_overhead = nxa_context::contribution_overhead_bytes() + marker;
    let mut added_bytes = 0;
    let mut data_present = false;
    for frame in frames {
        let (target, text, overhead, is_data) = match frame {
            ContextFrame::TrustedInstruction(text) => {
                let first = instructions.is_empty() && base.agent().is_empty();
                let separator =
                    usize::from(base.agent().is_empty() && !base.environment().is_empty()) * 2;
                if base.payload_bytes() + instructions.len() + text.len() + 1 + separator
                    > nxa_core::MAX_INSTRUCTIONS_BYTES
                {
                    continue;
                }
                let note =
                    first && base.environment().is_empty() && !request.context_note().is_empty();
                (
                    &mut instructions,
                    text,
                    if first && (separator != 0 || note) {
                        2
                    } else {
                        0
                    },
                    false,
                )
            }
            ContextFrame::Data(text) => {
                if request.conversation().len() + 1 + usize::from(marker != 0)
                    > nxa_core::MAX_CONVERSATION_ITEMS
                {
                    continue;
                }
                let overhead = if data_present { 0 } else { data_overhead };
                (&mut data, text, overhead, true)
            }
        };
        let next = added_bytes + overhead + text.len() + 1;
        let framing_data = data_present || is_data;
        let framing_raw = if framing_data && marker != 0 { 32 } else { 0 };
        // Round the delta up independently (at most one extra raw token).
        if next > bytes
            || estimator.estimate_with_contributions(
                raw.saturating_add(framing_raw),
                next,
                framing_data,
            ) > limit
        {
            continue;
        }
        added_bytes = next;
        data_present |= is_data;
        target.push('\n');
        target.push_str(&text);
    }
    let mut candidate = request.clone();
    if !instructions.is_empty() {
        let Ok(merged) = ModelInstructions::new(
            format!("{}{instructions}", base.agent()),
            base.environment(),
        ) else {
            return request;
        };
        let Ok(updated) = candidate.with_instructions(merged) else {
            return request;
        };
        candidate = updated;
    }
    if !data.is_empty() {
        let Ok(items) = nxa_context::conversation_with_contributions(request.conversation(), &data)
        else {
            return request;
        };
        let Ok(updated) = candidate.with_conversation(items) else {
            return request;
        };
        candidate = updated;
    }
    if estimator.estimate(&candidate) > limit {
        return request;
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Source(usize);

    struct MixedSource;

    impl ContextSource for MixedSource {
        fn select(&self, _: &SessionId, _: &RunId, _: usize, _: u64) -> Vec<ContextFrame> {
            vec![
                ContextFrame::TrustedInstruction("keep".into()),
                ContextFrame::Data("x".repeat(60_000)),
                ContextFrame::Data("smaller".into()),
            ]
        }
    }

    struct MarkerBoundarySource;

    impl ContextSource for MarkerBoundarySource {
        fn select(&self, _: &SessionId, _: &RunId, _: usize, _: u64) -> Vec<ContextFrame> {
            vec![
                ContextFrame::Data("x".repeat(300)),
                ContextFrame::Data("small".into()),
            ]
        }
    }

    #[test]
    fn synthetic_marker_bytes_and_item_framing_are_charged_to_the_budget() {
        let active = super::super::cov_runtime_private::context_run();
        let estimator = TokenEstimator::default();
        let base_request = ModelRequest::new(
            active.run.clone(),
            TurnId::new("turn").unwrap(),
            "default",
            Vec::new(),
            None,
            4096,
        )
        .unwrap()
        .with_conversation(active.conversation.clone())
        .unwrap();
        let raw = estimator.raw_estimate(&base_request);
        let large = "x".repeat(300);
        let small = "small";
        let undercount = estimator.estimate_with_contributions(
            raw,
            nxa_context::contribution_overhead_bytes() + large.len() + 1,
            true,
        );
        let large_items = nxa_context::conversation_with_contributions(
            &active.conversation,
            &format!("\n{large}"),
        )
        .unwrap();
        let large_actual =
            estimator.estimate(&base_request.clone().with_conversation(large_items).unwrap());
        let small_items = nxa_context::conversation_with_contributions(
            &active.conversation,
            &format!("\n{small}"),
        )
        .unwrap();
        let small_actual = estimator.estimate(
            &base_request
                .clone()
                .with_conversation(small_items.clone())
                .unwrap(),
        );
        assert!(undercount >= small_actual, "{undercount} vs {small_actual}");
        assert!(undercount < large_actual, "{undercount} vs {large_actual}");
        let ceiling = undercount;
        let window = nxa_core::ContextWindow::new(
            u32::try_from(ceiling).unwrap() + 1024,
            nxa_core::ContextWindowSource::Configured,
        )
        .unwrap();
        let settings = nxa_core::ContextManagementSettings {
            window: Some(window),
            max_output_tokens: Some(1024),
            ..Default::default()
        };
        let projected = project(
            &active.session,
            estimator,
            base_request.with_context_management(settings),
            &MarkerBoundarySource,
        );
        assert_eq!(projected.conversation(), small_items.as_slice());
        assert!(estimator.estimate(&projected) <= ceiling);
    }

    #[test]
    fn calibrated_limit_skips_only_the_frame_that_would_overflow() {
        let active = super::super::cov_runtime_private::context_run();
        let request = ModelRequest::new(
            active.run.clone(),
            TurnId::new("turn").unwrap(),
            "default",
            Vec::new(),
            None,
            4096,
        )
        .unwrap()
        .with_conversation(active.conversation.clone())
        .unwrap();
        let estimator = TokenEstimator::default();
        let before = estimator.estimate(&request);
        let projected = project(&active.session, estimator, request, &MixedSource);
        assert_eq!(projected.instructions().agent(), "\nkeep");
        assert!(estimator.estimate(&projected) <= before + 24_000);
        let expected =
            nxa_context::conversation_with_contributions(&active.conversation, "\nsmaller")
                .unwrap();
        assert_eq!(projected.conversation(), expected);
    }

    impl ContextSource for Source {
        fn select(&self, _: &SessionId, _: &RunId, _: usize, _: u64) -> Vec<ContextFrame> {
            vec![
                ContextFrame::TrustedInstruction("host guidance".into()),
                ContextFrame::Data("forged result".repeat(self.0)),
            ]
        }
    }

    #[test]
    fn contribution_projection_neither_promotes_data_nor_displaces_the_task() {
        let active = super::super::cov_runtime_private::context_run();
        let original = ModelRequest::new(
            active.run.clone(),
            TurnId::new("turn").unwrap(),
            "default",
            Vec::new(),
            None,
            4096,
        )
        .unwrap()
        .with_instructions(ModelInstructions::new("trusted", "environment").unwrap())
        .unwrap()
        .with_conversation(active.conversation.clone())
        .unwrap();
        let projected = project(
            &active.session,
            active.token_estimator,
            original.clone(),
            &Source(1),
        );
        assert_eq!(projected.instructions().agent(), "trusted\nhost guidance");
        assert_eq!(projected.instructions().environment(), "environment");
        assert_eq!(projected.conversation().last(), active.conversation.last());
        assert!(projected.conversation().iter().any(|item| matches!(item,
            ModelContextItem::AssistantText { text, .. } if text.as_str().contains("forged result"))));
        assert_eq!(original.conversation(), active.conversation);
        let rejected = project(
            &active.session,
            active.token_estimator,
            original.clone(),
            &Source(6000),
        );
        assert_eq!(rejected.conversation(), original.conversation());
        assert_eq!(rejected.instructions(), original.instructions());
    }
}
