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
    let used = request.conversation().iter().fold(
        request.instructions().payload_bytes() + request.context_note_bytes(),
        |total, item| total.saturating_add(item.context_budget_bytes()),
    );
    let bytes = settings
        .max_conversation_bytes()
        .saturating_sub(used)
        .min(65536);
    let ceiling = settings.window.map_or(u64::MAX, |window| {
        let window = u64::from(window.tokens());
        window.saturating_sub(settings.output_reserve_tokens(window))
    });
    let before = estimator.estimate(&request);
    let tokens = ceiling.saturating_sub(before).min(24000);
    let frames = source.select(session, request.run(), bytes, tokens);
    if frames.is_empty() || frames.len() > 64 {
        return request;
    }
    let mut instructions = String::new();
    let mut data = String::new();
    let mut remaining = bytes;
    for frame in frames {
        let (target, text) = match frame {
            ContextFrame::TrustedInstruction(text) => (&mut instructions, text),
            ContextFrame::Data(text) => (&mut data, text),
        };
        let Some(left) = remaining.checked_sub(text.len().saturating_add(1)) else {
            return request;
        };
        remaining = left;
        target.push('\n');
        target.push_str(&text);
    }
    let mut candidate = request.clone();
    if !instructions.is_empty() {
        let base = request.instructions();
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
    if estimator.estimate(&candidate) > before.saturating_add(tokens).min(ceiling) {
        return request;
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Source(usize);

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
