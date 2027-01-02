use super::*;

impl Server {
    /// Accepts a task for the session. Only `Accepted` mints a run; every
    /// other reply keeps the slot untouched.
    ///
    /// The request may repeat the session's bound `provider`/`model` or omit
    /// them. An omitted field uses the binding and any other value is
    /// refused before the runtime is touched, so a conflicting selection
    /// never occupies the session's single run slot, mints a run, or records
    /// a model that did not run. An accepted run with a bound model is
    /// remembered for terminal-time recording.
    pub(super) fn submit_run(
        self: &Arc<Self>,
        session: &Arc<Session>,
        body: &Value,
    ) -> Option<Response> {
        let mut new_work = false;
        self.submit_run_scoped(session, body, None, || Ok(()), &mut new_work)
    }
    pub(super) fn submit_run_scoped(
        self: &Arc<Self>,
        session: &Arc<Session>,
        body: &Value,
        extension_scope: Option<ExtensionQueueScope>,
        prepare_new_work: impl FnOnce() -> Result<(), Response>,
        new_work: &mut bool,
    ) -> Option<Response> {
        let model =
            match resolve_selection(session.provider.as_deref(), session.model.as_deref(), body) {
                Ok(model) => model,
                Err(response) => return Some(response),
            };
        let input = body_str(body, "input").unwrap_or("");
        let (input, images) = if let Some(id) = body.get("attachment_id") {
            match session
                .attachments
                .lock()
                .expect("attachments lockable")
                .input(id, input)
            {
                Ok(input) => input,
                Err((status, message)) => {
                    return Some(error_response(status, message));
                }
            }
        } else {
            (input.to_owned(), Vec::new())
        };
        let profile = body_str(body, "profile").unwrap_or(WEB_PROFILE);
        let steer_run = if body_str(body, "delivery") == Some("steer") {
            let Some(run) = body_str(body, "run").and_then(|id| RunId::new(id).ok()) else {
                return Some(error_response(
                    400,
                    "steering requires a valid active run id",
                ));
            };
            Some(run)
        } else {
            None
        };
        let queue_id = match body.get("delivery") {
            None => None,
            Some(value) if matches!(value.as_str(), Some("queue" | "steer")) => {
                let id = body_str(body, "submission_id").and_then(|id| RequestId::new(id).ok());
                let Some(id) = id else {
                    return Some(error_response(
                        400,
                        "queue delivery requires a valid submission id",
                    ));
                };
                Some(id)
            }
            Some(_) => {
                return Some(error_response(400, "submit delivery is invalid"));
            }
        };
        if !images.is_empty() && steer_run.is_some() {
            return Some(error_response(
                409,
                "send or queue images; steering supports text only",
            ));
        }
        let read_only = match body.get("mode") {
            None => false,
            Some(_) if steer_run.is_some() => {
                return Some(error_response(
                    409,
                    "steering cannot change the active run mode",
                ));
            }
            Some(value) => match value.as_str() {
                Some("auto") => false,
                Some("read_only") => true,
                _ => return Some(error_response(400, "invalid run mode")),
            },
        };
        let allow_helper_edits = match body.get("allow_helper_edits") {
            // Writable Helpers are automatic for eligible Build tasks. Steering
            // and Read only never acquire edit authority.
            None => !read_only && steer_run.is_none() && self.helper_edits_eligible(session),
            Some(value) => {
                let Some(allow) = value.as_bool() else {
                    return Some(error_response(400, "allow_helper_edits must be a boolean"));
                };
                if steer_run.is_some() {
                    return Some(error_response(
                        409,
                        "steering cannot change Helper edit authority",
                    ));
                }
                allow
            }
        };
        if allow_helper_edits && (read_only || !self.helper_edits_eligible(session)) {
            return Some(error_response(
                409,
                "writable Helpers require a writable, teamwork-enabled local project task",
            ));
        }
        #[cfg(not(unix))]
        if body.get("skill_id").is_some() {
            return Some(unavailable_on_windows());
        }
        #[cfg(not(unix))]
        let skill = None;
        #[cfg(unix)]
        let skill = if let Some(value) = body.get("skill_id") {
            let Some(skill) = value
                .as_str()
                .and_then(|id| nxa_tools::skills::SkillId::parse(id).ok())
                .filter(nxa_tools::skills::SkillId::is_user)
            else {
                return Some(error_response(400, "invalid local user skill ID"));
            };
            if self.auth_token.is_none() || session.provider.is_none() || steer_run.is_some() {
                return Some(error_response(
                    409,
                    "skills require a configured model and Send or Queue",
                ));
            }
            Some(skill)
        } else {
            None
        };
        let command = SubmitCommand {
            request: session.request_id(),
            session: session.session.clone(),
            input,
            images,
            profile: profile.to_owned(),
            read_only,
        };
        if command.validate().is_err() {
            return Some(error_response(400, "submit input is invalid"));
        }
        let mut inbox = session.inbox.lock().expect("inbox lockable");
        inbox.settle_steering(false);
        if let (Some(id), Some(scope)) = (&queue_id, extension_scope.as_ref())
            && let Some(operation_id) = scope.operation_id.as_deref()
            && inbox.waiting.iter().any(|waiting| {
                &waiting.id == id
                    && waiting
                        .extension_scope
                        .as_ref()
                        .and_then(|scope| scope.operation_id.as_deref())
                        .is_some_and(|existing| existing != operation_id)
            })
        {
            return Some(error_response(
                409,
                "submission identity conflicts with queued operation",
            ));
        }
        if let Some(id) = &queue_id
            && let Some(decision) = inbox.repeat(
                id,
                &command,
                skill.as_ref(),
                steer_run.as_ref(),
                allow_helper_edits,
            )
        {
            return Some(inbox_decision_response(Some(id), decision));
        }
        if let Err(response) = prepare_new_work() {
            return Some(response);
        }
        if let Some(run) = steer_run {
            let id = queue_id.expect("steering requires an input id");
            if !inbox.has_room(command.input.len()) {
                return Some(error_response(409, INBOX_FULL_MESSAGE));
            }
            if !self.extension_insertion_authorized(session, extension_scope.as_ref()) {
                return Some(error_response(
                    401,
                    "extension grant no longer authorizes queued work",
                ));
            }
            let receipt = {
                let runtime = session.runtime.lock().expect("runtime lockable");
                self.handle
                    .block_on(runtime.steer(&run, id.clone(), &command.input))
            };
            let Some(receipt) = receipt else {
                return Some(error_response(
                    409,
                    "the run no longer accepts steering; send again to queue",
                ));
            };
            if !self.extension_insertion_authorized(session, extension_scope.as_ref())
                && receipt.withdraw()
            {
                return Some(error_response(
                    401,
                    "extension grant no longer authorizes queued work",
                ));
            }
            let response = inbox_steering(&id);
            inbox
                .waiting
                .push_back(PendingPrompt::<ExtensionQueueScope> {
                    id,
                    input: InboxInput::User(command, None, false),
                    steer_run: Some(run),
                    steering: Some(receipt),
                    expires: None,
                    extension_scope: extension_scope.clone(),
                });
            self.watch_inbox_run(session, &mut inbox);
            return Some(response);
        }
        if !inbox.waiting.is_empty()
            || (queue_id.is_some() && *session.streaming.lock().expect("stream flag lockable"))
        {
            let response = match queue_id {
                Some(id) => {
                    if !self.extension_insertion_authorized(session, extension_scope.as_ref()) {
                        return Some(error_response(
                            401,
                            "extension grant no longer authorizes queued work",
                        ));
                    }
                    let decision = inbox.push(
                        id.clone(),
                        InboxInput::User(command, skill, allow_helper_edits),
                        extension_scope.clone(),
                    );
                    let response = inbox_decision_response(Some(&id), decision);
                    if response.status == 202 {
                        self.watch_inbox_run(session, &mut inbox);
                    }
                    response
                }
                None => json_response(
                    409,
                    body_json(
                        serde_json::json!({ "reply": "busy", "error": "session has queued prompts" }),
                    ),
                ),
            };
            if response.status == 202 {
                *new_work = true;
            }
            return Some(response);
        }
        let response = self.launch_run(
            session,
            model,
            InboxInput::User(command, skill, allow_helper_edits),
            &mut inbox,
            queue_id,
            true,
            extension_scope,
        );
        if matches!(response.status, 201 | 202) {
            *new_work = true;
        }
        Some(response)
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn launch_run(
        self: &Arc<Self>,
        session: &Arc<Session>,
        model: Option<String>,
        input: InboxInput,
        inbox: &mut SessionInbox,
        queue_id: Option<RequestId>,
        queue_if_busy: bool,
        extension_scope: Option<ExtensionQueueScope>,
    ) -> Response {
        // Do not acquire the projects mutex under the inbox lock. In-memory
        // catalogs cannot remove live bindings; persisted ones can change
        // independently through another process.
        if let (Some(path), Some(id), Some(root)) = (
            self.projects_path.as_deref(),
            session.project.as_deref(),
            session.project_root.as_deref(),
        ) && !project_binding_live(path, id, root)
        {
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            if let Some(commands) = &session.commands {
                commands.request_close();
            }
            return error_response(409, "project binding changed");
        }
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        if self.shutting_down.load(Ordering::Acquire)
            || (matches!(&input, InboxInput::Child(child) if child.is_command())
                && !session
                    .commands
                    .as_ref()
                    .is_some_and(nxa_tools::SessionTasks::authorized))
        {
            return error_response(409, "command session no longer available");
        }
        if matches!(&input, InboxInput::User(_, _, true)) && !self.helper_edits_eligible(session) {
            if !queue_if_busy {
                inbox.paused = Some(
                    "Writable Helpers are no longer available. Restore eligibility or remove the queued prompt.",
                );
            }
            return error_response(409, "writable Helper authorization is no longer eligible");
        }
        #[cfg(unix)]
        self.bind_child_handoff(session);
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        self.bind_command_handoff(session);
        // Keep the global lock order runtime -> usage map. A run can finish
        // before this request thread resumes from `submit`; holding the map
        // lock ensures its SSE consumer cannot remove a not-yet-registered
        // identity. The same lock enforces a finite association budget.
        let runtime = session.runtime.lock().expect("runtime lockable");
        if !session
            .pending
            .lock()
            .expect("pending lockable")
            .can_receive_more()
        {
            return error_response(409, "session event backlog is full");
        }
        // Before a newer accepted run can replace Runtime's single retained
        // `last` snapshot, settle the previous run's usage association if it
        // has finalized. This is independent of whether the client consumed
        // that run's SSE terminal record.
        // Release `last_run` before a busy submission registers its watcher.
        let previous = session.last_run.lock().expect("last run lockable").clone();
        if let Some(previous) = previous {
            let snapshot = self
                .handle
                .block_on(runtime.get_snapshot(GetSnapshotCommand {
                    request: session.request_id(),
                    run: previous.clone(),
                }));
            if let (response, Some(snapshot)) = snapshot
                && response.reply() == CommandReply::Accepted
            {
                if snapshot.lifecycle() == nxa_core::RunLifecycle::Active {
                    if queue_if_busy && let Some(id) = queue_id {
                        if !self.extension_insertion_authorized(session, extension_scope.as_ref()) {
                            drop(runtime);
                            return error_response(
                                401,
                                "extension grant no longer authorizes queued work",
                            );
                        }
                        let decision = inbox.push(id.clone(), input, extension_scope.clone());
                        let response = inbox_decision_response(Some(&id), decision);
                        drop(runtime);
                        if response.status == 202 {
                            self.watch_inbox_run(session, inbox);
                        }
                        return response;
                    }
                    return json_response(
                        409,
                        body_json(serde_json::json!({ "reply": "busy", "run": previous.as_str() })),
                    );
                }
                self.record_model_use(previous.as_str());
            }
        }
        // IDs remain bound to the session; resolve their current settings for
        // this run without replacing the runtime or any of its session state.
        let host_provider = match session.provider.as_deref() {
            None => None,
            Some(id) => match self.host_provider(id, session.model.as_deref()) {
                Ok(provider) => provider,
                Err(error) => {
                    if !queue_if_busy {
                        inbox.paused = Some(error.message);
                    }
                    return error_response(error.status(), error.message());
                }
            },
        };
        let selection = if host_provider.is_some() {
            None
        } else {
            match session.provider.as_deref() {
                None => None,
                Some(id) => match self.select_provider(id, session.model.as_deref()) {
                    Ok(selection) => Some(selection),
                    Err(error) => {
                        if !queue_if_busy {
                            inbox.paused = Some(error.message);
                        }
                        return error_response(error.status, error.message);
                    }
                },
            }
        };
        #[cfg(unix)]
        let parent = selection
            .as_ref()
            .map(|(adapter, binding)| (binding.clone(), adapter.supports_child_completion()));
        let run_runtime = if let Some(provider) = host_provider {
            match runtime.with_provider(provider) {
                Ok(runtime) => runtime,
                Err(_) => {
                    return error_response(
                        400,
                        "provider capabilities do not satisfy runtime requirements",
                    );
                }
            }
        } else {
            match selection {
                Some((mut adapter, _)) => {
                    #[cfg(all(
                        feature = "session-tasks-internal",
                        any(target_os = "macos", target_os = "linux")
                    ))]
                    if session
                        .commands
                        .as_ref()
                        .and_then(nxa_tools::SessionTasks::schedule)
                        .is_some()
                        && !adapter.supports_child_completion()
                    {
                        return error_response(409, "command completion delivery unavailable");
                    }
                    let mut cache = session
                        .discovery_adapter
                        .lock()
                        .expect("discovery adapter lockable");
                    if let Some(previous) = cache.as_ref() {
                        adapter.reuse_context_discovery(previous);
                    }
                    let adapter = Arc::new(adapter);
                    *cache = Some(adapter.clone());
                    match runtime.with_provider(adapter) {
                        Ok(runtime) => runtime,
                        Err(_) => {
                            return error_response(
                                400,
                                "provider capabilities do not satisfy runtime requirements",
                            );
                        }
                    }
                }
                None => runtime.clone(),
            }
        };
        let mut run_models = self.run_models.lock().expect("run model map lockable");
        if model.is_some() && run_models.len() >= MAX_USAGE_ASSOCIATIONS {
            return error_response(503, "usage association capacity is full");
        }
        let original = queue_id.as_ref().map(|_| input.clone());
        #[cfg(unix)]
        let skill_body = match &input {
            InboxInput::User(_, Some(skill), _) => {
                match nxa_tools::skills::SkillCatalog::for_user_config(self.config_path.as_deref())
                    .load(skill)
                {
                    Ok(body) => Some(body),
                    Err(_) => {
                        if !queue_if_busy {
                            inbox.paused = Some(
                                "Selected Skill is unavailable. Restore it and resume, or remove the queued prompt.",
                            );
                        }
                        return error_response(
                            422,
                            "selected skill is no longer available or could not be read",
                        );
                    }
                }
            }
            _ => None,
        };
        // A Helper may be dispatched before submit returns. Keep it waiting
        // for the matching run's binding instead of exposing a newer choice
        // to an older worker (or adopting settings on a rejected submission).
        #[cfg(unix)]
        let mut parent_slot = session.exploration.as_ref().map(|controls| {
            controls
                .models
                .parent
                .lock()
                .expect("parent model lockable")
        });
        #[cfg(unix)]
        let allows_helper_edits = matches!(&input, InboxInput::User(_, _, true));
        let (run_runtime, projection) = if let Some(scope) = &extension_scope {
            let Some(adapter) = &self.extension_control else {
                return error_response(403, "extension control unavailable");
            };
            match adapter.prepare(scope, run_runtime, session.model.as_deref()) {
                Ok(prepared) => prepared,
                Err(error) => return error,
            }
        } else {
            (run_runtime, None)
        };
        #[cfg(unix)]
        let reply = self.handle.block_on(async {
            match input {
                InboxInput::User(command, skill, allow_helper_edits) => match (skill, skill_body) {
                    (Some(skill), Some(body)) => {
                        run_runtime
                            .submit_task(
                                command,
                                Some((&skill.to_string(), &body)),
                                allow_helper_edits,
                            )
                            .await
                    }
                    (None, None) => {
                        run_runtime
                            .submit_task(command, None, allow_helper_edits)
                            .await
                    }
                    _ => unreachable!("skill body is resolved before admission"),
                },
                InboxInput::Child(child) => {
                    run_runtime
                        .submit_child_completion(
                            session.request_id(),
                            session.session.clone(),
                            child,
                        )
                        .await
                }
            }
        });
        #[cfg(not(unix))]
        let reply = match input {
            InboxInput::User(command, _, allow_helper_edits) => self
                .handle
                .block_on(run_runtime.submit_task(command, None, allow_helper_edits)),
        };
        #[cfg(unix)]
        if let (Some(slot), Some((binding, supports_child_completion)), Some(run)) = (
            parent_slot.as_mut(),
            parent,
            reply
                .run()
                .filter(|_| reply.reply() == CommandReply::Accepted),
        ) {
            **slot = Some(exploration::ParentModel {
                run: run.clone(),
                binding,
                supports_child_completion,
                allows_helper_edits,
            });
        }
        #[cfg(unix)]
        drop(parent_slot);
        if queue_if_busy
            && reply.reply() == CommandReply::Busy
            && let (Some(id), Some(input @ InboxInput::User(..))) = (&queue_id, &original)
        {
            if !self.extension_insertion_authorized(session, extension_scope.as_ref()) {
                drop(run_models);
                drop(runtime);
                return error_response(401, "extension grant no longer authorizes queued work");
            }
            let decision = inbox.push(id.clone(), input.clone(), extension_scope);
            let response = inbox_decision_response(Some(id), decision);
            drop(run_models);
            drop(runtime);
            if response.status == 202 {
                self.watch_inbox_run(session, inbox);
            }
            return response;
        }
        let status = match reply.reply() {
            CommandReply::Accepted => 201,
            CommandReply::Rejected
                if reply.error().is_some_and(|error| {
                    error.category() == nxa_core::ErrorCategory::StorageFailure
                }) =>
            {
                503
            }
            _ => crate::json::reply_status(reply.reply()),
        };
        // Only an accepted run may be recorded: a rejected, busy, or
        // missing reply mints nothing, so there is no run to attribute
        // usage to.
        if reply.reply() == CommandReply::Accepted
            && let (Some(run), Some(model)) = (reply.run(), model.as_deref())
        {
            run_models.insert(run.as_str().to_owned(), model.to_owned());
        }
        if reply.reply() == CommandReply::Accepted
            && let Some(run) = reply.run()
        {
            logging::event(
                "run.accepted",
                format_args!("session={} run={}", session.session.as_str(), run.as_str()),
            );
            *session.last_run.lock().expect("last run lockable") = Some(run.clone());
            if let Some(scope) = extension_scope.as_ref() {
                if let (Some(operation_id), Some(control)) = (
                    scope.operation_id.as_deref(),
                    self.extension_control.as_ref(),
                ) && control
                    .correlate_queued_run(&scope.operation_scope, operation_id, run.as_str())
                    .is_err()
                {
                    // The run is already accepted. Keep the receipt replayable
                    // without redispatch and report the missing correlation.
                    logging::event(
                        "extension.correlation_failed",
                        format_args!("session={}", session.session.as_str()),
                    );
                }
                let mut runs = session
                    .extension_runs
                    .lock()
                    .expect("extension runs lockable");
                runs.push_back((run.clone(), scope.clone()));
                while runs.len() > MAX_EXTENSION_RUNS {
                    runs.pop_front();
                }
                if let Some(projection) = projection {
                    let mut retained = session.projections.lock().expect("projections lockable");
                    retained.push_back((run.clone(), projection));
                    while retained.len() > MAX_RETAINED_STREAMS {
                        retained.pop_front();
                    }
                }
            }
            if let (Some(id), Some(input)) = (queue_id, original) {
                let steer_run = if queue_if_busy {
                    None
                } else {
                    inbox
                        .waiting
                        .front()
                        .and_then(|entry| entry.steer_run.clone())
                };
                inbox.remember(
                    id,
                    PromptReceiptState::Started {
                        input,
                        run: run.clone(),
                        stream_done: false,
                        steer_run,
                    },
                );
            }
            if model.is_some() {
                Self::watch_run_completion(
                    Arc::downgrade(self),
                    Arc::clone(session),
                    run.clone(),
                    self.handle.clone(),
                );
            }
        }
        let mut body = match reply.run() {
            Some(run) => {
                serde_json::json!({ "reply": crate::json::reply_name(reply.reply()), "run": run.as_str() })
            }
            None => serde_json::json!({ "reply": crate::json::reply_name(reply.reply()) }),
        };
        if let Some(error) = reply.error() {
            body["error"] = serde_json::Value::String(error.message().to_owned());
        }
        json_response(status, body_json(body))
    }
    /// Watches a bound-model run independently of its SSE client. The
    /// association is installed before this watcher starts; a later submit
    /// settles the previous finalized run before Runtime replaces its `last`
    /// snapshot, so polling cannot miss a completed run between snapshots.
    pub(super) fn watch_run_completion(
        server: Weak<Self>,
        session: Arc<Session>,
        run: RunId,
        handle: tokio::runtime::Handle,
    ) {
        let Some(server_arc) = server.upgrade() else {
            return;
        };
        let watchers = Arc::clone(&server_arc.completion_watchers);
        drop(server_arc);
        if !try_acquire_watcher(&watchers) {
            return;
        }
        let watcher_count = Arc::clone(&watchers);
        let watcher = std::thread::Builder::new()
            .name("nxa-usage-watch".to_owned())
            .spawn(move || {
                let _watcher = WatcherGuard(watcher_count);
                loop {
                    let Some(server) = server.upgrade() else {
                        return;
                    };
                    let command = GetSnapshotCommand {
                        request: session.request_id(),
                        run: run.clone(),
                    };
                    let snapshot = {
                        let runtime = session.runtime.lock().expect("runtime lockable");
                        handle.block_on(runtime.get_snapshot(command))
                    };
                    match snapshot {
                        (response, Some(snapshot))
                            if response.reply() == CommandReply::Accepted
                                && snapshot.lifecycle() != nxa_core::RunLifecycle::Active =>
                        {
                            server.record_model_use(run.as_str());
                            return;
                        }
                        (response, _) if response.reply() != CommandReply::Accepted => return,
                        _ => std::thread::sleep(Duration::from_millis(100)),
                    }
                }
            });
        if watcher.is_err() {
            watchers.fetch_sub(1, Ordering::AcqRel);
            // The bounded association remains available for SSE or the idle
            // maintenance path to settle; never report fabricated success.
            eprintln!("nxa-server: usage completion watcher could not start");
        }
    }
}
