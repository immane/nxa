use super::*;

impl Runtime {
    pub(super) async fn list_sessions(&self, command: ListSessionsCommand) -> CommandResponse {
        if command.validate().is_err() {
            return CommandResponse::new(command.request, CommandReply::Rejected, None).with_error(
                runtime_error(
                    ErrorCategory::InvalidInput,
                    "session list request is invalid",
                ),
            );
        }
        if self.shared.store_uncertain.load(Ordering::SeqCst) {
            return CommandResponse::new(command.request, CommandReply::Rejected, None).with_error(
                runtime_error(
                    ErrorCategory::StorageFailure,
                    "session store write is unresolved; reopen the store before listing saved sessions",
                ),
            );
        }
        let Some(store) = self.shared.session_store.clone() else {
            return CommandResponse::new(command.request, CommandReply::Rejected, None).with_error(
                runtime_error(
                    ErrorCategory::StorageFailure,
                    "session store is unavailable",
                ),
            );
        };
        let limit = command.limit;
        let result = tokio::task::spawn_blocking(move || {
            let store = store.lock().map_err(|_| {
                runtime_error(
                    ErrorCategory::StorageFailure,
                    "session store is unavailable",
                )
            })?;
            store.session_listing(limit)
        })
        .await;
        match result {
            Ok(Ok(listing)) if listing.sessions.len() <= limit => {
                CommandResponse::new(command.request, CommandReply::Accepted, None)
                    .with_session_listing(listing)
            }
            Ok(Err(error)) => CommandResponse::new(command.request, CommandReply::Rejected, None)
                .with_error(error),
            Ok(Ok(_)) => CommandResponse::new(command.request, CommandReply::Rejected, None)
                .with_error(runtime_error(
                    ErrorCategory::StorageFailure,
                    "session list exceeded its bound",
                )),
            Err(_) => CommandResponse::new(command.request, CommandReply::Rejected, None)
                .with_error(runtime_error(
                    ErrorCategory::StorageFailure,
                    "session store is unavailable",
                )),
        }
    }
    /// Restores before a host knows the effective model window. Retain history
    /// up to one document's byte budget and the runtime's item limit. The run
    /// projects this cache against the model's request budget after discovery.
    pub async fn restore_before_model_selection(
        &self,
        command: RestoreSessionCommand,
    ) -> CommandResponse {
        self.restore_session(command, Some(nxa_session::MAX_STORE_BYTES))
            .await
    }
    pub(super) async fn restore_session(
        &self,
        command: RestoreSessionCommand,
        retention_override: Option<usize>,
    ) -> CommandResponse {
        let runtime = self.clone();
        let request = command.request.clone();
        tokio::spawn(async move {
            runtime
                .restore_session_inner(command, retention_override)
                .await
        })
        .await
        .unwrap_or_else(|_| {
            CommandResponse::new(request, CommandReply::Rejected, None).with_error(runtime_error(
                ErrorCategory::StorageFailure,
                "session restore task failed",
            ))
        })
    }
    pub(super) async fn restore_session_inner(
        &self,
        command: RestoreSessionCommand,
        retention_override: Option<usize>,
    ) -> CommandResponse {
        let Some(store) = self.shared.session_store.clone() else {
            return CommandResponse::new(command.request, CommandReply::Rejected, None).with_error(
                runtime_error(
                    ErrorCategory::StorageFailure,
                    "session store is unavailable",
                ),
            );
        };
        if self.shared.store_uncertain.load(Ordering::SeqCst) {
            return CommandResponse::new(command.request, CommandReply::Rejected, None).with_error(
                runtime_error(
                    ErrorCategory::StorageFailure,
                    "session store write is unresolved; reopen the store and restore the saved session before continuing",
                ),
            );
        }
        {
            let mut state = self.shared.state.lock().await;
            if state.active.is_some()
                || state.restore_busy
                || !state.quarantine.is_empty()
                || self.shared.outbox_events.load(Ordering::SeqCst) != 0
            {
                return CommandResponse::new(command.request, CommandReply::Busy, None);
            }
            state.restore_busy = true;
        }

        let session = command.session.clone();
        let max_items = self.shared.context_items_bound;
        let max_history_bytes = retention_override.unwrap_or_else(|| {
            self.provider()
                .context_management_for_run()
                .0
                .max_conversation_bytes()
        });
        let shared = self.shared.clone();
        let recovered = tokio::task::spawn_blocking(move || {
            let mut store = store.lock().map_err(|_| {
                runtime_error(
                    ErrorCategory::StorageFailure,
                    "session store is unavailable",
                )
            })?;
            store.prepare_restore(&session)?;
            let result = recover_history(
                store.as_ref(),
                &session,
                max_items,
                max_history_bytes,
                &shared,
            );
            store.finish_restore(&session, result.is_ok());
            result
        })
        .await;
        let (items, omitted_items) = match recovered {
            Ok(Ok(recovered)) => recovered,
            Ok(Err(error)) => {
                self.shared.state.lock().await.restore_busy = false;
                return CommandResponse::new(command.request, CommandReply::Rejected, None)
                    .with_error(error);
            }
            Err(_) => {
                self.shared.state.lock().await.restore_busy = false;
                return CommandResponse::new(command.request, CommandReply::Rejected, None)
                    .with_error(runtime_error(
                        ErrorCategory::StorageFailure,
                        "session store is unavailable",
                    ));
            }
        };
        let mut state = self.shared.state.lock().await;
        if state.active.is_some() {
            state.restore_busy = false;
            return CommandResponse::new(command.request, CommandReply::Busy, None);
        }
        let discarded: Vec<_> = state
            .history
            .iter()
            .filter(|exchange| exchange.session != command.session)
            .map(|exchange| (exchange.session.clone(), exchange.items.len()))
            .collect();
        state.history.clear();
        state
            .history_omissions
            .retain(|omission| omission.session != command.session);
        for (session, removed) in discarded {
            mark_history_omitted(&mut state, session, removed);
        }
        for exchange in split_history_exchanges(&items) {
            state.history.push_back(RetainedExchange {
                session: command.session.clone(),
                items: exchange,
                derived_memory: None,
            });
        }
        if omitted_items > 0 {
            mark_history_omitted(&mut state, command.session.clone(), omitted_items);
        }
        state.durable_sessions.insert(command.session.clone());
        state.restore_busy = false;
        CommandResponse::new(command.request, CommandReply::Accepted, None)
            .with_restored_session(command.session)
            .with_restored_history(items, omitted_items)
    }
}

// Match the actual projection, not mere mentions of a label. Consecutive
// assistant items are joined with a newline by Chat Completions.
pub(super) fn projection_echo(active: &ActiveRun, mut text: &str) -> bool {
    if let Some(rest) = text.strip_prefix(nxa_context::MEMORY_LABEL) {
        let Some(rest) = active
            .derived_memory
            .as_deref()
            .and_then(|m| rest.strip_prefix(m))
        else {
            return false;
        };
        if rest.is_empty() {
            return true;
        }
        let Some(rest) = rest.strip_prefix('\n') else {
            return false;
        };
        text = rest;
    }
    if !text.starts_with(nxa_context::EVIDENCE_LABEL) {
        return false;
    }
    for item in &active.conversation {
        if is_retained_evidence(item)
            && let ModelContextItem::AssistantText { text: record, .. } = item
            && let Some(rest) = text.strip_prefix(record.as_str())
        {
            if rest.is_empty() {
                return true;
            }
            let Some(rest) = rest.strip_prefix('\n') else {
                return false;
            };
            text = rest;
        }
    }
    false
}
pub(super) fn append_assistant_text(
    active: &mut ActiveRun,
    text_items: Vec<(String, String)>,
    reasoning: &str,
) -> Result<(), Terminal> {
    let mut trace = (!reasoning.is_empty()).then(|| reasoning.to_owned());
    for (item_key, text) in text_items {
        if text.is_empty() {
            continue;
        }
        let item = ModelContextItem::assistant_text_with_reasoning(item_key, text, trace.take())
            .map_err(Terminal::failed)?;
        active.conversation.push(item);
    }
    Ok(())
}
pub(super) fn retained_input(item: &ModelContextItem) -> ModelContextItem {
    let ModelContextItem::UserImage { text, images } = item else {
        return item.clone();
    };
    if item.payload_bytes() == item.context_budget_bytes() {
        return item.clone();
    }
    let mut projected = text
        .as_ref()
        .map_or_else(String::new, |text| text.as_str().to_owned());
    let mut retained = Vec::new();
    let mut retained_bytes = 0;
    for image in images {
        let bytes = image.base64().len();
        if retained_bytes + bytes <= nxa_core::provider::MAX_REPLAYABLE_IMAGE_BASE64 {
            retained.push(image.clone());
            retained_bytes += bytes;
        } else {
            if !projected.is_empty() {
                projected.push('\n');
            }
            projected.push_str(&format!(
                "[Image attachment: {}; bytes not retained]",
                image.mime()
            ));
        }
    }
    // Preserve intact user input if adding markers would exceed the text bound.
    let text = nxa_core::content::TextContent::new(projected)
        .ok()
        .or_else(|| text.clone());
    if retained.is_empty() {
        ModelContextItem::UserText(text.expect("image marker or original text"))
    } else {
        ModelContextItem::UserImage {
            text,
            images: retained,
        }
    }
}
pub(super) fn outcome_summary_is_certain(outcome: &OutcomeSummary) -> bool {
    outcome.effect != EffectState::Unknown && outcome.evidence != Evidence::Uncertain
}
pub(super) fn mark_history_omitted(state: &mut State, session: SessionId, removed_items: usize) {
    if removed_items == 0 {
        return;
    }
    if let Some(omission) = state
        .history_omissions
        .iter_mut()
        .find(|omission| omission.session == session)
    {
        omission.removed_items = omission.removed_items.saturating_add(removed_items);
    } else if state.history_omissions.len() < MAX_HISTORY_OMISSION_SESSIONS {
        state.history_omissions.push(HistoryOmission {
            session,
            removed_items,
        });
    } else {
        state.history_omission_fallback_items = state
            .history_omission_fallback_items
            .saturating_add(removed_items);
    }
}
pub(super) fn source_is_archived(shared: &Shared, active: &ActiveRun) -> bool {
    shared.session_store.is_some()
        && active.source_cursor == active.conversation.len()
        && active.persistence_error.is_none()
        && !shared.store_uncertain.load(Ordering::SeqCst)
}
pub(super) fn recover_history(
    store: &dyn SessionStore,
    session: &SessionId,
    max_items: usize,
    max_bytes: usize,
    shared: &Shared,
) -> Result<(Vec<ModelContextItem>, usize), AgentError> {
    // Allow one bounded document for normalization: an unanswered image
    // can exceed the model budget but restore as a short text prompt.
    let raw_bytes = max_bytes.max(nxa_session::MAX_STORE_BYTES);
    let (source, skipped) = match store.restore_window(session, max_items, raw_bytes)? {
        Some((window, skipped)) => (restored_image_history(&window), skipped),
        None => {
            let recovered = recover_session(store, session)?;
            (restored_image_history(recovered.source_records()), 0)
        }
    };
    let items = restore_items(source).map_err(|()| {
        runtime_error(
            ErrorCategory::StorageFailure,
            "saved session history is invalid",
        )
    })?;
    let history_items = items.len();
    let history_bytes = items
        .iter()
        .map(ModelContextItem::payload_bytes)
        .sum::<usize>();
    let (items, omitted) = bounded_restored_history(items, max_items, max_bytes).ok_or_else(|| {
        shared.diagnostic(format_args!(
            "nxa-runtime: session restore exceeded retention bounds session={} history_items={history_items} history_bytes={history_bytes} max_items={max_items} max_bytes={max_bytes}",
            session.as_str(),
        ));
        runtime_error(
            ErrorCategory::ResourceLimit,
            "saved history could not be loaded within the retention bounds",
        )
    })?;
    Ok((items, skipped.saturating_add(omitted)))
}
pub(super) fn restored_image_history(
    records: &[nxa_core::store::SourceRecord],
) -> Vec<ModelContextItem> {
    // Source inputs are persisted before the provider call. A run with no
    // durable provider output may have been rejected or interrupted, so do
    // not re-submit its image while rebuilding the active conversation.
    let answered: HashSet<_> = records
        .iter()
        .filter(|record| {
            matches!(
                record.item(),
                ModelContextItem::AssistantText { .. }
                    | ModelContextItem::AssistantReasoning { .. }
                    | ModelContextItem::AssistantCall { .. }
                    | ModelContextItem::AssistantDeniedCall { .. }
                    | ModelContextItem::ToolResult { .. }
            )
        })
        .map(|record| record.run())
        .collect();
    records
        .iter()
        .map(|record| match record.item() {
            ModelContextItem::UserImage { text, .. } if !answered.contains(record.run()) => {
                ModelContextItem::UserText(text.clone().unwrap_or_else(|| {
                    nxa_core::content::TextContent::new("[Previous image was not replayed]")
                        .expect("static input")
                }))
            }
            item => item.clone(),
        })
        .collect()
}
pub(super) fn restore_items(source: Vec<ModelContextItem>) -> Result<Vec<ModelContextItem>, ()> {
    let mut results = HashSet::new();
    for item in &source {
        if let ModelContextItem::ToolResult { call, .. } = item {
            results.insert(call.clone());
        }
    }
    let mut restored = Vec::with_capacity(source.len());
    for item in source {
        match &item {
            ModelContextItem::AssistantCall {
                item_key,
                provider_ref,
                call,
                ..
            } if !results.contains(call.call()) => {
                let call_id = call.call().clone();
                let item_key = item_key.as_str().to_owned();
                let provider_ref = provider_ref.as_str().to_owned();
                let tool = call.tool().clone();
                let uncertain = ToolOutcome::new(
                    ExecutionStatus::Interrupted,
                    EffectState::Unknown,
                    Evidence::Uncertain,
                    "Session ended before this tool call recorded an outcome; effects are unknown.",
                    false,
                )
                .map_err(|_| ())?;
                restored.push(item);
                restored.push(
                    ModelContextItem::tool_result(call_id, item_key, provider_ref, tool, uncertain)
                        .map_err(|_| ())?,
                );
            }
            _ => restored.push(item),
        }
    }
    if !context_calls_are_paired(&restored)
        || restored.first().is_some_and(|item| !item.starts_exchange())
    {
        return Err(());
    }
    Ok(restored)
}
pub(super) fn bounded_restored_history(
    mut items: Vec<ModelContextItem>,
    max_items: usize,
    max_bytes: usize,
) -> Option<(Vec<ModelContextItem>, usize)> {
    if items.is_empty() {
        return Some((items, 0));
    }
    let original_len = items.len();
    // The projection API selects inherited exchanges before a current user
    // turn. A temporary sentinel provides that boundary and is removed before
    // anything is installed into runtime state.
    items.push(ModelContextItem::user_text("restore-boundary").ok()?);
    let projection = bounded_context_projection(
        &items,
        original_len,
        ContextBounds {
            max_items,
            max_bytes,
            reserved_items: 0,
            reserved_bytes: 0,
        },
        true,
    )?;
    let mut retained = projection.items;
    if !matches!(retained.pop(), Some(ModelContextItem::UserText(_))) {
        return None;
    }
    let removed = original_len.saturating_sub(retained.len());
    Some((retained, removed))
}
pub(super) fn split_history_exchanges(items: &[ModelContextItem]) -> Vec<Vec<ModelContextItem>> {
    let mut exchanges: Vec<Vec<ModelContextItem>> = Vec::new();
    for item in items {
        if item.starts_exchange() {
            exchanges.push(Vec::new());
        }
        if let Some(exchange) = exchanges.last_mut() {
            exchange.push(item.clone());
        }
    }
    exchanges
}
pub(super) fn runtime_note_bytes(note: &str, has_host_instructions: bool) -> usize {
    if note.is_empty() {
        return 0;
    }
    note.len()
        .saturating_add("Runtime context note:\n".len())
        .saturating_add(usize::from(has_host_instructions) * 2)
}
pub(super) fn publish_context_reduction(
    shared: &Arc<Shared>,
    active: &mut ActiveRun,
    run: &RunId,
    reduction: ContextReduction,
) {
    shared.diagnostic(format_args!(
        "nxa-runtime: context reduced: removed_items={} retained_items={} max_items={} retained_bytes={} max_bytes={}",
        reduction.removed_items,
        reduction.retained_items,
        shared.context_items_bound,
        reduction.retained_bytes,
        active.context_management.max_conversation_bytes(),
    ));
    let outcome = emit_control(
        shared,
        active,
        run,
        EventPayload::ContextReduced {
            method: reduction.method,
            removed_items: reduction.removed_items,
            retained_items: reduction.retained_items,
            item_limit: shared.context_items_bound,
            retained_bytes: reduction.retained_bytes,
            byte_limit: active.context_management.max_conversation_bytes(),
        },
    );
    apply_control_outcome(active, outcome);
}
