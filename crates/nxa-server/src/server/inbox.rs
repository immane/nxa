use super::*;

impl Server {
    pub(super) fn start_inbox_head(self: &Arc<Self>, session: &Arc<Session>, id: &str) -> Response {
        let mut inbox = session.inbox.lock().expect("inbox lockable");
        inbox.expire_children(Instant::now());
        self.withdraw_revoked_prompts(session, &mut inbox);
        if let Some(PromptReceipt {
            state: PromptReceiptState::Started { run, .. },
            ..
        }) = inbox.receipts.iter().find(|entry| entry.id.as_str() == id)
        {
            return json_response(
                201,
                body_json(serde_json::json!({ "reply": "accepted", "run": run.as_str() })),
            );
        }
        let Some(entry) = inbox
            .waiting
            .front()
            .filter(|entry| entry.id.as_str() == id && entry.steering.is_none())
        else {
            return error_response(409, "only the current inbox head can start");
        };
        let extension_scope = entry.extension_scope.clone();
        if let Some(scope) = &extension_scope
            && !self.extension_queue_live(session, scope)
        {
            return error_response(409, "extension grant no longer authorizes queued work");
        }
        if *session.streaming.lock().expect("stream flag lockable") {
            return error_response(409, "earlier event stream is still attached");
        }
        let input = entry.input.clone();
        let id = entry.id.clone();
        let response = self.launch_run(
            session,
            session.model.clone(),
            input,
            &mut inbox,
            Some(id),
            false,
            extension_scope,
        );
        if response.status == 201 {
            inbox.started_head();
            session.inbox_changed.notify_waiters();
            self.watch_inbox_run(session, &mut inbox);
        }
        response
    }
    pub(super) fn watch_inbox_run(
        self: &Arc<Self>,
        session: &Arc<Session>,
        inbox: &mut SessionInbox,
    ) {
        let Some(run) = session.last_run.lock().expect("last run lockable").clone() else {
            return;
        };
        if !inbox.watch(&run) {
            return;
        }
        let runtime = session.runtime.lock().expect("runtime lockable").clone();
        let session_id = session.session.as_str().to_owned();
        let session = Arc::downgrade(session);
        let server = Arc::downgrade(self);
        self.handle.spawn(async move {
            let outcome = runtime.wait_for_terminal(&run).await;
            tokio::task::spawn_blocking(move || {
                let Some(server) = server.upgrade() else {
                    return;
                };
                let Some(entry) = server.session(&session_id) else {
                    return;
                };
                if !session.ptr_eq(&Arc::downgrade(&entry)) {
                    return;
                }
                let session = entry;
                let mut inbox = session.inbox.lock().expect("inbox lockable");
                let ready = inbox.terminal(&run, outcome);
                if ready {
                    server.drain_inbox_locked(&session, &mut inbox);
                } else if inbox.paused.is_some() {
                    // A refused run pauses dispatch, not grant revocation.
                    server.withdraw_revoked_prompts(&session, &mut inbox);
                    logging::event(
                        "inbox.paused",
                        format_args!(
                            "session={} run={} outcome={outcome:?} waiting={}",
                            session.session.as_str(),
                            run.as_str(),
                            inbox.waiting.len(),
                        ),
                    );
                }
            });
        });
    }
    pub(super) fn drain_ready_inbox(self: &Arc<Self>, session: &Arc<Session>) {
        // Both legacy and scoped readers reach here after releasing the slot.
        // Finish interrupted streams before trying to dispatch queued work.
        if self.resume_scoped_drain(session) {
            return;
        }
        let mut inbox = session.inbox.lock().expect("inbox lockable");
        self.drain_inbox_locked(session, &mut inbox);
    }
    pub(super) fn withdraw_revoked_prompts(
        &self,
        session: &Arc<Session>,
        inbox: &mut SessionInbox,
    ) {
        let mut removed = Vec::new();
        inbox.waiting.retain(|entry| {
            if entry
                .extension_scope
                .as_ref()
                .is_some_and(|scope| !self.extension_queue_live(session, scope))
            {
                removed.push(entry.id.clone());
                return false;
            }
            true
        });
        if !removed.is_empty() {
            for id in removed {
                inbox.remember(id, PromptReceiptState::Removed);
            }
            inbox.paused = Some("Extension grant no longer authorizes queued work.");
            inbox.ready = false;
            session.inbox_changed.notify_waiters();
        }
    }
    pub(super) fn extension_queue_live(
        &self,
        session: &Arc<Session>,
        scope: &ExtensionQueueScope,
    ) -> bool {
        self.session(&scope.session)
            .is_some_and(|current| Arc::ptr_eq(&current, session))
            && Self::extension_owned(session, &scope.token)
            && self
                .extension_control
                .as_ref()
                .is_some_and(|adapter| adapter.live(scope))
    }
    pub(super) fn extension_insertion_authorized(
        &self,
        session: &Arc<Session>,
        scope: Option<&ExtensionQueueScope>,
    ) -> bool {
        #[cfg(test)]
        if let Some(gate) = &self.extension_before_insert {
            gate();
        }
        scope.is_none_or(|scope| self.extension_queue_live(session, scope))
    }
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    pub(super) fn bind_command_handoff(self: &Arc<Self>, session: &Arc<Session>) {
        let Some(schedule) = session
            .commands
            .as_ref()
            .and_then(nxa_tools::SessionTasks::schedule)
        else {
            return;
        };
        let server = Arc::downgrade(self);
        let owner = Arc::downgrade(session);
        let handle = self.handle.clone();
        let pending = session.pending_handoffs.clone();
        let scheduler = Arc::downgrade(schedule);
        schedule.bind(move || {
            // Completion can race parent finalization under the Runtime lock.
            // Enter the host only on a separate worker, never synchronously.
            pending.fetch_add(1, Ordering::AcqRel);
            let guard = PendingChildHandoff(pending.clone());
            let (server, owner, scheduler) = (server.clone(), owner.clone(), scheduler.clone());
            handle.spawn_blocking(move || {
                let _guard = guard;
                let (Some(server), Some(session), Some(schedule)) =
                    (server.upgrade(), owner.upgrade(), scheduler.upgrade())
                else {
                    return;
                };
                if !session
                    .commands
                    .as_ref()
                    .is_some_and(nxa_tools::SessionTasks::authorized)
                {
                    for notice in schedule.take_eligible() {
                        notice.collect();
                    }
                    return;
                }
                if !server
                    .session(session.session.as_str())
                    .is_some_and(|entry| Arc::ptr_eq(&entry, &session))
                {
                    return;
                }
                let mut inbox = session.inbox.lock().expect("inbox lockable");
                let now = Instant::now();
                inbox.expire_children(now);
                inbox.settle_steering(false);
                let mut admitted = false;
                for notice in schedule.take_eligible() {
                    admitted |= notice.offer(now, |result, expires| {
                        inbox.admit_child(session.request_id(), result, expires)
                    });
                }
                if admitted {
                    server.watch_inbox_run(&session, &mut inbox);
                    server.drain_inbox_locked(&session, &mut inbox);
                }
            });
        });
    }
    #[cfg(unix)]
    pub(super) fn bind_child_handoff(self: &Arc<Self>, session: &Arc<Session>) {
        let Some(controls) = &session.exploration else {
            return;
        };
        let server = Arc::downgrade(self);
        let session = Arc::downgrade(session);
        let handle = self.handle.clone();
        controls.bind_handoff(move |parent, job, handoff| {
            let Some(entry) = session.upgrade() else {
                return;
            };
            let pending = entry.pending_handoffs.clone();
            let changed = entry.inbox_changed.clone();
            pending.fetch_add(1, Ordering::AcqRel);
            let pending = PendingChildHandoff(pending);
            drop(entry);
            let server = server.clone();
            let session = session.clone();
            handle.spawn(async move {
                let _pending = pending;
                if !handoff.ready().await {
                    return;
                }
                let expires = Instant::now() + CHILD_RESULT_RETENTION;
                loop {
                    let next = changed.notified();
                    tokio::pin!(next);
                    next.as_mut().enable();
                    let (server, session) = (server.clone(), session.clone());
                    let expired_session = session.clone();
                    let tracker = handoff.clone();
                    let (parent, job) = (parent.clone(), job.clone());
                    let retry = tokio::task::spawn_blocking(move || {
                        let (Some(server), Some(session)) = (server.upgrade(), session.upgrade())
                        else {
                            return false;
                        };
                        server.enqueue_child_handoff(&session, parent, job, tracker, expires)
                    })
                    .await
                    .unwrap_or(false);
                    if !retry {
                        return;
                    }
                    if tokio::time::timeout_at(expires.into(), next).await.is_err() {
                        if handoff.expire()
                            && let Some(session) = expired_session.upgrade()
                        {
                            let _ = tokio::task::spawn_blocking(move || {
                                let mut inbox = session.inbox.lock().expect("inbox lockable");
                                inbox.expired_children = inbox.expired_children.saturating_add(1);
                            })
                            .await;
                        }
                        return;
                    }
                }
            });
        });
    }
    #[cfg(unix)]
    pub(super) fn enqueue_child_handoff(
        self: &Arc<Self>,
        session: &Arc<Session>,
        parent: RunId,
        job: RequestId,
        handoff: nxa_runtime::ExplorationHandoff,
        expires: Instant,
    ) -> bool {
        if !self
            .session(session.session.as_str())
            .is_some_and(|entry| Arc::ptr_eq(&entry, session))
        {
            return false;
        }
        let mut inbox = session.inbox.lock().expect("inbox lockable");
        let now = Instant::now();
        inbox.expire_children(now);
        if now >= expires {
            if handoff.expire() {
                inbox.expired_children = inbox.expired_children.saturating_add(1);
            }
            return false;
        }
        inbox.settle_steering(false);
        let id = session.request_id();
        let claim = handoff.offer(|result| {
            let Ok(mut child) = nxa_core::provider::ChildCompletion::new(
                parent,
                job,
                result.status(),
                result.text.clone(),
                result.truncated,
            ) else {
                return false;
            };
            if let Some(usage) = result.usage {
                child = child.with_usage(usage);
            }
            inbox.admit_child(id, child, expires)
        });
        if claim == nxa_runtime::ExplorationClaim::Accepted {
            self.watch_inbox_run(session, &mut inbox);
            self.drain_inbox_locked(session, &mut inbox);
        }
        claim == nxa_runtime::ExplorationClaim::Deferred
    }
    pub(super) fn drain_inbox_locked(
        self: &Arc<Self>,
        session: &Arc<Session>,
        inbox: &mut SessionInbox,
    ) {
        inbox.expire_children(Instant::now());
        self.withdraw_revoked_prompts(session, inbox);
        if !inbox.ready || *session.streaming.lock().expect("stream flag lockable") {
            return;
        }
        inbox.ready = false;
        let Some(entry) = inbox.waiting.front() else {
            return;
        };
        if let Some(scope) = entry.extension_scope.clone()
            && !self.extension_queue_live(session, &scope)
        {
            if let Some(removed) = inbox.waiting.pop_front() {
                inbox.remember(removed.id, PromptReceiptState::Removed);
            }
            inbox.paused = Some("Extension grant no longer authorizes queued work.");
            return;
        }
        let response = self.launch_run(
            session,
            session.model.clone(),
            entry.input.clone(),
            inbox,
            Some(entry.id.clone()),
            false,
            entry.extension_scope.clone(),
        );
        if response.status == 201 {
            inbox.started_head();
            session.inbox_changed.notify_waiters();
            self.watch_inbox_run(session, inbox);
        } else {
            inbox
                .paused
                .get_or_insert("Could not start the next queued prompt.");
            logging::event(
                "inbox.start_failed",
                format_args!(
                    "session={} status={} waiting={}",
                    session.session.as_str(),
                    response.status,
                    inbox.waiting.len(),
                ),
            );
        }
    }
}

pub(super) fn host_api_error(message: &'static str) -> nxa_core::AgentError {
    nxa_core::AgentError::new(
        nxa_core::ErrorCategory::InvalidInput,
        message,
        nxa_core::RetryGuidance::DoNotRetry,
    )
    .expect("static host API diagnostic is valid")
}
pub(super) fn inbox_input_json(input: &InboxInput, id: &RequestId) -> Value {
    match input {
        InboxInput::User(command, skill, allow_helper_edits) => {
            let mut value = serde_json::json!({"id": id.as_str(), "input": command.input});
            if command.read_only {
                value["mode"] = serde_json::json!("read_only");
            }
            if *allow_helper_edits {
                value["allow_helper_edits"] = Value::Bool(true);
            }
            if let Some(skill) = skill {
                value["skill_id"] = serde_json::json!(skill.to_string());
            }
            if !command.images.is_empty() {
                value["input"] = Value::String(format!(
                    "{}\n[Image attachments: {}]",
                    command.input,
                    command.images.len()
                ));
            }
            value
        }
        // The bounded result text lets the Web client show what an adopted
        // follow-up run is about; it is the same untrusted text saved history
        // already returns.
        #[cfg(unix)]
        InboxInput::Child(result) => serde_json::json!({
            "id":id.as_str(), "kind":"child-completion", "job_id":result.job().as_str(),
            "parent_run":result.parent().as_str(), "status":result.status().as_str(),
            "text":result.text(), "truncated":result.truncated(),
        }),
    }
}
pub(super) fn inbox_list(
    inbox: &SessionInbox,
    active_run: Option<&RunId>,
    pending_handoffs: usize,
) -> Response {
    let items: Vec<_> = inbox
        .waiting
        .iter()
        .filter(|entry| {
            !entry
                .steering
                .as_ref()
                .is_some_and(|receipt| receipt.consumed())
        })
        .map(|entry| {
            let mut item = inbox_input_json(&entry.input, &entry.id);
            if entry.steering.is_some() {
                item["delivery"] = Value::String("steer".into());
            }
            item
        })
        .collect();
    let recent: Vec<_> = inbox
        .receipts
        .iter()
        .filter_map(|entry| match &entry.state {
            PromptReceiptState::Started { input, run, .. } => {
                let mut item = inbox_input_json(input, &entry.id);
                item["run"] = serde_json::json!(run.as_str());
                match input {
                    InboxInput::User(command, ..) if !command.images.is_empty() => {
                        item["image_prompt"] = serde_json::json!(command.input);
                    }
                    _ => {}
                }
                Some(item)
            }
            PromptReceiptState::Removed | PromptReceiptState::Steered { .. } => None,
        })
        .collect();
    json_response(
        200,
        body_json(serde_json::json!({
        "items": items, "recent": recent, "paused": inbox.paused,
        "active_run": active_run.map(RunId::as_str),
        "pending_child_results": pending_handoffs,
        "expired_child_results": inbox.expired_children,
        })),
    )
}
pub(super) fn inbox_conflicting_id() -> Response {
    error_response(409, "submission id already identifies another input")
}
pub(super) fn inbox_queued(id: &RequestId) -> Response {
    json_response(
        202,
        body_json(serde_json::json!({"reply": "queued", "id": id.as_str()})),
    )
}
pub(super) fn inbox_steering(id: &RequestId) -> Response {
    json_response(
        202,
        body_json(serde_json::json!({"reply": "steering", "id": id.as_str()})),
    )
}
pub(super) fn inbox_decision_response(id: Option<&RequestId>, decision: InboxDecision) -> Response {
    match decision {
        InboxDecision::Queued => inbox_queued(id.expect("queued decision carries a submission id")),
        InboxDecision::Steering => {
            inbox_steering(id.expect("steering decision carries a submission id"))
        }
        InboxDecision::Started(run) => json_response(
            201,
            body_json(serde_json::json!({"reply": "accepted", "run": run.as_str()})),
        ),
        InboxDecision::Removed => {
            json_response(200, body_json(serde_json::json!({"reply": "removed"})))
        }
        InboxDecision::Conflict => inbox_conflicting_id(),
        InboxDecision::AlreadyRemoved => {
            error_response(409, "submission was removed; use a new id")
        }
        InboxDecision::AlreadyDelivered => {
            error_response(409, "steering input was already delivered")
        }
        InboxDecision::Full => error_response(409, INBOX_FULL_MESSAGE),
        InboxDecision::ImagesFull => error_response(
            409,
            "the inbox's image budget is full; wait for a queued image to start",
        ),
    }
}
