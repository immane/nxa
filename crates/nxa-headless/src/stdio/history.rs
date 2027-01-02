use super::*;

pub(super) async fn history_list(
    shared: &Arc<Shared>,
    id: &str,
    command: ListSessionsCommand,
    cursor: Option<String>,
) -> Value {
    let Some(store) = shared.history.clone() else {
        return history_unavailable(id);
    };
    let request = command.request.clone();
    let limit = command.limit;
    if store.indexed() {
        let cursor = match cursor {
            Some(token) => match nxa_core::store::SessionCursor::decode(&token) {
                Some(cursor) => Some(cursor),
                None => return stale_reply(id, "invalid history cursor"),
            },
            None => None,
        };
        let page = match tokio::task::spawn_blocking(move || {
            store.list_page(cursor.as_ref(), limit)
        })
        .await
        {
            Ok(Ok(page)) => page,
            Ok(Err(error)) => return history_error_reply(id, Some(&error)),
            Err(_) => return history_failure(id),
        };
        let response = nxa_core::CommandResponse::new(request, CommandReply::Accepted, None)
            .with_sessions(page.sessions)
            .with_session_titles(page.titles);
        let mut result = nxa_wire::encode_command_response(&response);
        if let Some(next) = page.next {
            result["cursor"] = json!(next.encode())
        }
        return response_reply(id, response, Some(result));
    }
    let response = {
        let sessions = shared.sessions.lock().expect("sessions lockable");
        sessions.values().next().map(|entry| entry.runtime.clone())
    };
    let response = match response {
        Some(runtime) => {
            let (response, _) = runtime.handle(Command::ListSessions(command)).await;
            Some(response)
        }
        None => {
            let listed = tokio::task::spawn_blocking(move || store.session_listing(limit)).await;
            match listed {
                Ok(Ok(listing)) => Some(
                    nxa_core::CommandResponse::new(request, CommandReply::Accepted, None)
                        .with_session_listing(listing),
                ),
                Ok(Err(error)) => Some(
                    nxa_core::CommandResponse::new(request, CommandReply::Rejected, None)
                        .with_error(error),
                ),
                Err(_) => None,
            }
        }
    };
    match response {
        Some(response) => {
            let mut result = nxa_wire::encode_command_response(&response);
            if let Some(cursor) = cursor {
                result["cursor"] = json!(cursor);
            }
            response_reply(id, response, Some(result))
        }
        None => history_failure(id),
    }
}
pub(super) async fn history_restore(shared: &Arc<Shared>, id: &str, target: &SessionId) -> Value {
    if shared.history.is_none() {
        return history_unavailable(id);
    }
    if shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .contains_key(target)
    {
        return already_open_reply(id);
    }
    let reservation = match SessionReservation::reserve(shared) {
        Some(reservation) => reservation,
        None => return session_limit_reply(id),
    };
    // A restore has no default model. Wire the workspace's live provider so
    // a later explicit submit can choose one without resolving it on restore.
    let live_provider = shared.tools_root.is_some();
    #[cfg(any(test, feature = "testing"))]
    let live_provider = live_provider && !shared.scripted_provider;
    let assembled =
        match assemble_session(shared, target.clone(), live_provider, None, false, false).await {
            Ok(assembled) => assembled,
            Err(error) => return create_failure(id, error),
        };
    let request = RequestId::new(format!(
        "req-restore-{}",
        shared.next_request.fetch_add(1, Ordering::SeqCst)
    ))
    .expect("counter request id is valid");
    let response = restore_history(&assembled.runtime, request, target.clone()).await;
    if response.reply() != CommandReply::Accepted {
        return history_error_reply(id, response.error());
    }
    if !reservation.commit(target.clone(), None, assembled) {
        return already_open_reply(id);
    }
    history_restore_reply(id, target, &response)
}
pub(super) fn history_restore_reply(
    id: &str,
    target: &SessionId,
    response: &nxa_core::CommandResponse,
) -> Value {
    let mut restored = nxa_wire::encode_command_response(response);
    // Size the envelope with the largest possible omission count. Only the
    // display suffix is frame-limited; the runtime keeps its own projection.
    let history = response.restored_history();
    let omitted = response.restored_omitted_items();
    let mut items = if history.is_empty() {
        Vec::new()
    } else {
        restored["restored_omitted_items"] = json!(omitted + history.len());
        std::mem::take(
            restored["restored_history"]
                .as_array_mut()
                .expect("encoded history"),
        )
    };
    let mut frame = reply(
        id,
        CommandReply::Accepted,
        None,
        Some(json!({
            "session": target.as_str(),
            "restored": restored,
        })),
    );
    if items.is_empty() {
        return frame;
    }
    let mut bytes = frame.to_string().len() + 1; // terminating newline
    let mut start = items.len();
    for (index, item) in items.iter().enumerate().rev() {
        bytes += item.to_string().len() + usize::from(index + 1 < items.len());
        if bytes > nxa_wire::MAX_FRAME_BYTES {
            break;
        }
        if history[index].starts_exchange() {
            start = index;
        }
    }
    items.drain(..start);
    let restored = &mut frame["result"]["restored"];
    restored["restored_history"] = Value::Array(items);
    restored["restored_omitted_items"] = json!(omitted + start);
    frame
}
pub(super) fn history_status(shared: &Arc<Shared>, id: &str) -> Value {
    if shared.history.is_none() {
        return history_unavailable(id);
    }
    reply(
        id,
        CommandReply::Accepted,
        None,
        Some(json!({ "legacy_present": shared.history_legacy_present })),
    )
}
pub(super) fn already_open_reply(id: &str) -> Value {
    rejected(
        id,
        ErrorCategory::InvalidInput,
        "already-open",
        "session is already open",
    )
}
pub(super) async fn history_import(shared: &Arc<Shared>, id: &str) -> Value {
    if shared.history.is_none() {
        return history_unavailable(id);
    }
    rejected(
        id,
        ErrorCategory::UnsupportedCapability,
        "migration-required",
        "unified history does not support legacy import",
    )
}
pub(super) async fn history_delete(shared: &Arc<Shared>, id: &str, target: &SessionId) -> Value {
    let Some(store) = shared.history.clone() else {
        return history_unavailable(id);
    };
    let target = target.clone();
    match tokio::task::spawn_blocking(move || store.delete_session(&target)).await {
        Ok(Ok(())) => reply(id, CommandReply::Accepted, None, None),
        Ok(Err(error)) => history_error_reply(id, Some(&error)),
        Err(_) => history_failure(id),
    }
}
pub(super) fn history_unavailable(id: &str) -> Value {
    rejected(
        id,
        ErrorCategory::UnsupportedCapability,
        "history-unavailable",
        "history is not enabled",
    )
}
pub(super) fn history_failure(id: &str) -> Value {
    rejected(
        id,
        ErrorCategory::StorageFailure,
        "history-unavailable",
        "history operation failed",
    )
}
pub(super) fn history_error_reply(id: &str, error: Option<&AgentError>) -> Value {
    let Some(error) = error else {
        return history_failure(id);
    };
    if error.category() == ErrorCategory::InvalidInput {
        return stale_reply(id, "saved session is unknown");
    }
    let code = match error.category() {
        ErrorCategory::ResourceLimit => "session-limit",
        _ if error.retry() == nxa_core::RetryGuidance::RetryAfterBackoff => "session-busy",
        _ => "history-unavailable",
    };
    reply(
        id,
        CommandReply::Rejected,
        Some(WireError::from_agent_error(error).with_code(code)),
        None,
    )
}
