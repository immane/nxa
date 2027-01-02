use super::*;

impl Runtime {
    /// Stages bounded user input for the named run, without waking a provider or tool.
    pub async fn steer(
        &self,
        run: &RunId,
        request: RequestId,
        text: &str,
    ) -> Option<SteeringReceipt> {
        if text.is_empty() || text.len() > nxa_core::commands::MAX_INPUT_BYTES {
            return None;
        }
        let item = ModelContextItem::user_text(text).ok()?;
        let mut state = self.shared.state.lock().await;
        let active = state.active.as_mut()?;
        active.steering.retain(|(_, _, receipt)| receipt.pending());
        if &active.run != run
            || active.terminal.is_some()
            || active.token.is_cancelled()
            || StdInstant::now() >= active.deadline
            || active.steering.len() >= 16
            || active.authority.as_ref().is_some_and(|live| !live())
        {
            return None;
        }
        let receipt = SteeringReceipt::default();
        active.steering.push_back((request, item, receipt.clone()));
        Some(receipt)
    }
    /// Answers a short side question without writing history or exposing tools.
    pub async fn side_question(
        &self,
        session: &SessionId,
        question: &str,
    ) -> Result<(String, Usage), AgentError> {
        const INPUT_BYTES: usize = 4096;
        const CONTEXT_BYTES: usize = 24 * 1024;
        const OUTPUT_BYTES: usize = 8192;
        let question = question.trim();
        if question.is_empty() || question.len() > INPUT_BYTES {
            return Err(runtime_error(
                ErrorCategory::InvalidInput,
                "side question is invalid",
            ));
        }
        if !self.authorized() || (self.authority.is_some() && self.shared.policy.is_unrestricted())
        {
            return Err(runtime_error(
                ErrorCategory::PermissionDenied,
                "execution domain cannot enforce the caller's authority",
            ));
        }
        // A side question bypasses the run loop, so it cannot satisfy
        // required model gates. Refuse instead of silently skipping them.
        if self.hooks.iter().any(|hook| {
            matches!(
                hook.registration.point(),
                HookPoint::BeforeModelRequest | HookPoint::AfterModelResponse
            )
        }) {
            return Err(runtime_error(
                ErrorCategory::UnsupportedCapability,
                "side questions cannot satisfy model gates",
            ));
        }
        if self
            .shared
            .side_question_active
            .swap(true, Ordering::AcqRel)
        {
            return Err(runtime_error(
                ErrorCategory::ResourceLimit,
                "a side question is already running",
            ));
        }
        let guard = SideQuestionGuard(Arc::clone(&self.shared));
        let mut messages = Vec::new();
        {
            let state = self.shared.state.lock().await;
            let mut bytes = question.len();
            let active = state
                .active
                .as_ref()
                .filter(|active| &active.session == session);
            let history: Box<dyn DoubleEndedIterator<Item = &ModelContextItem> + '_> =
                if let Some(active) = active {
                    Box::new(active.conversation.iter())
                } else {
                    Box::new(
                        state
                            .history
                            .iter()
                            .filter(|exchange| &exchange.session == session)
                            .flat_map(|exchange| exchange.items.iter()),
                    )
                };
            for item in history.rev() {
                let text = match item {
                    ModelContextItem::UserText(text)
                    | ModelContextItem::AssistantText { text, .. } => text,
                    _ => continue,
                };
                bytes += text.as_str().len();
                if bytes > CONTEXT_BYTES || messages.len() >= 32 {
                    break;
                }
                let item = match item {
                    ModelContextItem::UserText(_) => ModelContextItem::user_text(text.as_str())?,
                    _ => ModelContextItem::assistant_text(
                        format!("aside-{}", messages.len()),
                        text.as_str(),
                    )?,
                };
                messages.push(item);
            }
        }
        messages.reverse();
        messages.push(ModelContextItem::user_text(question)?);
        let number = self.shared.run_counter.fetch_add(1, Ordering::Relaxed);
        let identity = format!("aside-{:x}-{number}", self.shared.incarnation);
        let run = RunId::new(&identity).expect("generated side question identity");
        let turn = TurnId::new(identity).expect("generated side question turn");
        let request = ModelRequest::new(run, turn, "side-question", Vec::new(), None, OUTPUT_BYTES)?
            .with_session(session.clone())
            .with_instructions(ModelInstructions::new("", "Answer the last question briefly using the provided conversation. Do not execute tasks or call tools.")?)?
            .with_conversation(messages)?
            .with_max_output_tokens(768)?;
        let timeout = Duration::from_secs(30);
        let token = CancellationToken::new();
        let _cancel_on_drop = SideQuestionCancel(token.clone());
        let provider_context = ProviderContext::new(timeout, false, None)
            .with_control(token.clone(), StdInstant::now() + timeout);
        let provider = Arc::clone(self.provider());
        let mut limits = self.shared.limits;
        limits.max_tool_output_bytes = limits.max_tool_output_bytes.min(OUTPUT_BYTES);
        let authority = self.authority.clone();
        let worker_authority = authority.clone();
        let mut worker = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            if worker_authority.as_ref().is_some_and(|check| !check()) {
                return Err(runtime_error(
                    ErrorCategory::PermissionDenied,
                    "side question authority withdrawn",
                ));
            }
            provider_context.check_active()?;
            let events = provider.stream(&request, &provider_context);
            provider_context.check_active()?;
            crate::protocol::validate_batch(&events, &limits)?;
            let mut answer = String::new();
            for event in events {
                if worker_authority.as_ref().is_some_and(|check| !check()) {
                    return Err(runtime_error(
                        ErrorCategory::PermissionDenied,
                        "side question authority withdrawn",
                    ));
                }
                match event {
                    ProviderEvent::TextDelta { text, .. } => answer.push_str(&text),
                    ProviderEvent::TurnFinished(done)
                        if done.reason() == nxa_core::FinishReason::Stop && !answer.is_empty() =>
                    {
                        return Ok((answer, done.usage()));
                    }
                    ProviderEvent::Failed(error) => return Err(error),
                    ProviderEvent::ToolCallReady(_) | ProviderEvent::ToolCallDelta { .. } => break,
                    _ => {}
                }
            }
            Err(runtime_error(
                ErrorCategory::Protocol,
                "side question did not produce a text answer",
            ))
        });
        let deadline = tokio::time::Instant::now() + timeout;
        let outcome = loop {
            if authority.as_ref().is_some_and(|check| !check()) {
                token.cancel();
                return Err(runtime_error(
                    ErrorCategory::PermissionDenied,
                    "side question authority withdrawn",
                ));
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                token.cancel();
                return Err(runtime_error(
                    ErrorCategory::Timeout,
                    "side question timed out",
                ));
            }
            let check_at = (now + APPROVAL_REVOCATION_CHECK).min(deadline);
            tokio::select! {
                result = &mut worker => break result,
                () = tokio::time::sleep_until(check_at) => {}
            }
        };
        if authority.as_ref().is_some_and(|check| !check()) {
            return Err(runtime_error(
                ErrorCategory::PermissionDenied,
                "side question authority withdrawn",
            ));
        }
        match outcome {
            Ok(result) => result,
            Err(_) => Err(runtime_error(
                ErrorCategory::Internal,
                "side question worker failed",
            )),
        }
    }
}
