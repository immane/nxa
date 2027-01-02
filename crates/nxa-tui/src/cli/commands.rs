use super::*;

impl Frontend {
    pub(super) fn refresh_command_completions(&mut self) {
        let Some(input) = self.state.command_line() else {
            self.state.clear_completions();
            return;
        };
        let mut candidates: Vec<(String, String)> = vec![
            (
                "help".into(),
                "Show desktop commands and keyboard help".into(),
            ),
            ("m".into(), "Open the model picker".into()),
            ("model".into(), "Select or inspect the active model".into()),
            ("connect".into(), "Connect a provider".into()),
            (
                "usage".into(),
                "Show observed input/output token usage".into(),
            ),
            ("session".into(), "Show or manage local sessions".into()),
            ("skills".into(), "List or preview local Skills".into()),
            ("q".into(), "Quit the TUI".into()),
            ("quit".into(), "Quit the TUI".into()),
            ("queue".into(), "Review waiting prompts".into()),
            ("queue resume".into(), "Resume waiting prompts".into()),
            ("queue clear".into(), "Remove all waiting prompts".into()),
            #[cfg(feature = "session-tasks-internal")]
            ("tasks".into(), "Inspect or stop background commands".into()),
            ("s".into(), "List sessions".into()),
        ];
        if input.starts_with("model ") {
            candidates.clear();
            candidates.push((
                "model set ".into(),
                "Set an exact configured model ID".into(),
            ));
            if let Some(prefix) = input.strip_prefix("model set ") {
                candidates.extend(
                    self.config_snapshot()
                        .models()
                        .iter()
                        .map(|model| {
                            (
                                format!("model set {}", model.id),
                                format!("Use model from {}", model.provider),
                            )
                        })
                        .filter(|(candidate, _)| {
                            candidate.starts_with(&format!("model set {prefix}"))
                        }),
                );
            }
        } else if input == "s" {
            candidates = vec![
                ("s".into(), "List sessions".into()),
                ("session".into(), "Show or manage local sessions".into()),
            ];
        } else if input.starts_with("session ") {
            candidates = vec![
                (
                    "session new".into(),
                    "Create and switch to a new session".into(),
                ),
                ("session list".into(), "List available sessions".into()),
                (
                    "session delete ".into(),
                    "Delete an old saved session".into(),
                ),
                (
                    "session restore ".into(),
                    "Restore a saved session by ID".into(),
                ),
                (
                    "session switch ".into(),
                    "Switch to a session by index or ID".into(),
                ),
                ("session help".into(), "Show session command usage".into()),
                ("session usage".into(), "Show session command usage".into()),
            ];
        }
        candidates.retain(|(candidate, _)| candidate.starts_with(input));
        self.state.set_completion_items(
            candidates
                .into_iter()
                .map(|(insert, info)| CompletionItem {
                    label: insert.clone(),
                    insert,
                    info,
                })
                .collect(),
        );
    }
    /// Takes queued session intents in recording order, clearing the queue
    /// so each executes exactly once.
    pub(super) fn take_session_cmds(&mut self) -> Vec<SessionArgs> {
        std::mem::take(&mut self.pending_session_cmds)
    }
}

/// Resolves the Skills dialog text through the child when it advertises
/// `skills-catalog`; otherwise the local catalog remains authoritative when
/// the in-process implementation is linked.
pub(super) fn skills_document(
    front: &Frontend,
    id: Option<&str>,
) -> Result<(String, String), &'static str> {
    if let Some(client) = &front.stdio_skills {
        return match id {
            Some(id) => client
                .skill_preview(id)
                .map(|preview| (preview.title, preview.text))
                .map_err(|error| match error {
                    CatalogOpFailure::InvalidSkill => "Usage: :skills [user:<name>]",
                    CatalogOpFailure::UnknownSkill => "This local user Skill could not be read.",
                    CatalogOpFailure::Unavailable => "stdio backend Skills are unavailable.",
                }),
            None => client
                .skill_list()
                .map(|list| {
                    (
                        "Skills".to_owned(),
                        skill_list_text(
                            list.entries
                                .iter()
                                .map(|entry| (entry.id.as_str(), entry.description.as_str())),
                        ),
                    )
                })
                .map_err(|_| "stdio backend Skills are unavailable."),
        };
    }
    #[cfg(feature = "in-process")]
    {
        let path = front
            .user_config
            .lock()
            .expect("user configuration lockable")
            .path
            .clone();
        nxa_tui_local::local_skill_document(path.as_deref(), id)
    }
    #[cfg(not(feature = "in-process"))]
    {
        let _ = (front, id);
        Err("Skills require a paired nxa-headless with the skills-catalog capability")
    }
}
/// Executes a local desktop command. Returns true only when the loop must
/// exit (`:quit`); everything else answers inline or opens a dialog and keeps the session
/// alive. Model switches reuse the same admission-order selection as the
/// `m` key, so both paths always agree on what is active. Session commands
/// borrow the registry; every other command answers on the active front.
pub(super) fn handle_slash(front: &mut Frontend, command: SlashCommand) -> bool {
    match command {
        SlashCommand::Queue(action) => {
            front.queue_command(&action);
            false
        }
        #[cfg(feature = "session-tasks-internal")]
        SlashCommand::Tasks => {
            front.tasks.open(&mut front.state);
            false
        }
        SlashCommand::Connect => {
            connect::open(front);
            false
        }
        SlashCommand::Help => {
            front.state.open_help();
            false
        }
        SlashCommand::Model(None) => {
            // Bare `:model` opens the searchable picker; the exact-name
            // form below stays for direct switches.
            front.open_model_picker();
            false
        }
        SlashCommand::Model(Some(name)) => {
            front.select_model(&name);
            false
        }
        SlashCommand::Usage => {
            match front.state.last_usage() {
                Some(usage) => front.state.notice(&format!(
                    "tokens in:{} out:{}",
                    usage
                        .input_tokens()
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "?".to_owned()),
                    usage
                        .output_tokens()
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "?".to_owned()),
                )),
                None => front.state.notice("no usage observed yet"),
            }
            false
        }
        SlashCommand::Skills(id) => {
            if id.as_deref() == Some("clear") {
                front.draft_skill = None;
                front.state.notice("Skill removed from the next task.");
                return false;
            }
            if let Some(id) = id.as_deref().and_then(|value| value.strip_prefix("use ")) {
                match SkillId::parse(id.trim()) {
                    Ok(id) if id.is_user() => {
                        front.state.notice(&format!(
                            "Skill {id} selected for the next task. Use :skills clear to remove it."
                        ));
                        front.draft_skill = Some(id);
                    }
                    _ => front.state.notice("Usage: :skills use user:<name>"),
                }
                return false;
            }
            match skills_document(front, id.as_deref()) {
                Ok((title, text)) => front.state.open_local_document(&title, &text),
                Err(message) => front.state.notice(message),
            }
            false
        }
        SlashCommand::Quit => true,
        SlashCommand::Unknown(word) => {
            front
                .state
                .notice(&format!("unknown command :{word} — type :help"));
            false
        }
        SlashCommand::Session(args) => {
            // Registry-owned work (create/switch/list) cannot run on a bare
            // front: queue the intent and let the loop execute it against
            // the registry after the batch. Usage answers inline.
            if args == SessionArgs::Usage {
                front.state.notice(SessionArgs::usage_text());
            } else {
                front.pending_session_cmds.push(args);
            }
            false
        }
    }
}
/// Executes a `:session` command against the registry. Returns true only
/// when the loop must exit (never for session commands: they always answer
/// inline and keep every session alive).
pub(super) fn handle_session_command(sessions: &mut SessionRegistry, args: &SessionArgs) -> bool {
    match args {
        SessionArgs::Pick => {
            let choices = live_session_choices(sessions);
            sessions
                .active_mut()
                .front
                .state
                .open_session_picker(choices);
            false
        }
        SessionArgs::Show => {
            let line = {
                let active = sessions.active();
                format!(
                    "session {} ({}) — {} ({} of {})",
                    active.label,
                    active.front.session.as_str(),
                    active.front.state.status(),
                    sessions.active + 1,
                    sessions.len(),
                )
            };
            sessions.active_mut().front.state.notice(&line);
            false
        }
        SessionArgs::New => {
            if sessions.len() >= MAX_SESSIONS {
                sessions
                    .active_mut()
                    .front
                    .state
                    .notice("session limit reached (16 live sessions)");
                return false;
            }
            match sessions.create() {
                Ok(_) => false,
                Err(error) => {
                    let label = sessions.active().label.clone();
                    sessions.active_mut().front.state.notice(&format!(
                        "session creation failed ({error}); still on {label}"
                    ));
                    false
                }
            }
        }
        SessionArgs::List => {
            for line in sessions.describe() {
                sessions.active_mut().front.state.notice(&line);
            }
            false
        }
        SessionArgs::Restore(_) => {
            sessions
                .active_mut()
                .front
                .state
                .notice("restore requires the persistent interactive session store");
            false
        }
        SessionArgs::Delete(_) => {
            sessions
                .active_mut()
                .front
                .state
                .notice("delete requires the persistent interactive session store");
            false
        }
        SessionArgs::Switch(target) => match sessions.resolve_target(target) {
            None => {
                sessions
                    .active_mut()
                    .front
                    .state
                    .notice(&format!("unknown session {target} — type :session list"));
                false
            }
            Some(index) => {
                if sessions.switch(index) {
                    let label = sessions.active().label.clone();
                    let position = sessions.active + 1;
                    let total = sessions.len();
                    sessions.active_mut().front.state.notice(&format!(
                        "switched to session {label} ({position} of {total})"
                    ));
                } else {
                    let label = sessions.active().label.clone();
                    sessions
                        .active_mut()
                        .front
                        .state
                        .notice(&format!("already on session {label}"));
                }
                false
            }
        },
        SessionArgs::Usage => {
            sessions
                .active_mut()
                .front
                .state
                .notice(SessionArgs::usage_text());
            false
        }
    }
}
pub(super) async fn execute_session_command(sessions: &mut SessionRegistry, args: &SessionArgs) {
    sessions.poll_maintenance();
    if sessions.maintenance.is_some()
        && matches!(
            args,
            SessionArgs::Delete(_)
                | SessionArgs::List
                | SessionArgs::Restore(_)
                | SessionArgs::Pick
        )
    {
        sessions.active_mut().front.state.notice("session maintenance is still running; no additional storage command was started; quitting does not roll it back");
        return;
    }
    match args {
        SessionArgs::Pick => {
            let mut choices = live_session_choices(sessions);
            if sessions.backend.has_store() {
                let request = sessions.active_mut().front.next_request();
                let reply = sessions
                    .active()
                    .backend
                    .handle(nxa_core::Command::ListSessions(
                        ListSessionsCommand::new(request, nxa_core::commands::MAX_LIST_LIMIT)
                            .expect("finite session list bound is valid"),
                    ))
                    .await;
                if reply.reply() == CommandReply::Accepted && reply.has_sessions() {
                    if reply.shared_history_unavailable() {
                        sessions
                            .active_mut()
                            .front
                            .state
                            .notice(PARTIAL_HISTORY_NOTICE);
                    }
                    let titles = reply.session_titles();
                    for entry in reply.sessions() {
                        if choices
                            .iter()
                            .any(|choice| choice.id == entry.session.as_str())
                        {
                            continue;
                        }
                        choices.push(nxa_tui::state::SessionChoice {
                            id: entry.session.as_str().to_owned(),
                            label: titles
                                .get(&entry.session)
                                .filter(|title| !title.is_empty())
                                .cloned()
                                .unwrap_or_else(|| "Saved session".to_owned()),
                            saved: true,
                        });
                    }
                } else {
                    let notice =
                        saved_listing_failure(reply.error(), "; showing live sessions only");
                    sessions.active_mut().front.state.notice(&notice);
                }
            }
            sessions
                .active_mut()
                .front
                .state
                .open_session_picker(choices);
        }
        SessionArgs::Delete(id) if sessions.backend.is_stdio() && sessions.backend.has_store() => {
            let active = sessions
                .slots
                .iter()
                .any(|slot| slot.front.session.as_str() == id);
            if active {
                sessions.active_mut().front.state.notice(
                    "cannot delete a session open in this TUI; restart the TUI before deleting it",
                );
                return;
            }
            let session = match SessionId::new(id.clone()) {
                Ok(session) => session,
                Err(_) => {
                    sessions
                        .active_mut()
                        .front
                        .state
                        .notice("invalid session id");
                    return;
                }
            };
            let message = match sessions.backend.delete_session_async(&session).await {
                Ok(()) => format!("deleted saved session {id}"),
                Err(error) => delete_failure_notice(id, &error),
            };
            sessions.active_mut().front.state.notice(&message);
        }
        SessionArgs::Delete(id) if sessions.backend.has_store() => {
            let active = sessions
                .slots
                .iter()
                .any(|slot| slot.front.session.as_str() == id);
            if active {
                sessions.active_mut().front.state.notice(
                    "cannot delete a session open in this TUI; restart the TUI before deleting it",
                );
                return;
            }
            let session = match SessionId::new(id.clone()) {
                Ok(session) => session,
                Err(_) => {
                    sessions
                        .active_mut()
                        .front
                        .state
                        .notice("invalid session id");
                    return;
                }
            };
            let backend = sessions.backend.clone();
            let (sender, receiver) = tokio::sync::oneshot::channel();
            sessions.maintenance = Some((sessions.active().front.session.clone(), receiver));
            sessions.active_mut().front.state.notice(
                "deleting saved session in background; quitting does not roll back this operation",
            );
            let id = id.clone();
            tokio::task::spawn_blocking(move || {
                let message = match backend.delete_session(&session) {
                    Ok(()) => format!("deleted saved session {id}"),
                    Err(error) => delete_failure_notice(&id, &error),
                };
                let _ = sender.send(message);
            });
        }
        SessionArgs::List if sessions.backend.has_store() => {
            for line in sessions.describe() {
                sessions.active_mut().front.state.notice(&line);
            }
            let request = sessions.active_mut().front.next_request();
            let reply = sessions
                .active()
                .backend
                .handle(nxa_core::Command::ListSessions(
                    ListSessionsCommand::new(request, nxa_core::commands::MAX_LIST_LIMIT)
                        .expect("finite session list bound is valid"),
                ))
                .await;
            if reply.reply() == CommandReply::Accepted && reply.has_sessions() {
                if reply.shared_history_unavailable() {
                    sessions
                        .active_mut()
                        .front
                        .state
                        .notice(PARTIAL_HISTORY_NOTICE);
                }
                if reply.sessions().is_empty() {
                    sessions.active_mut().front.state.notice(
                        if reply.shared_history_unavailable() {
                            "no verified sessions available for this project"
                        } else {
                            "no saved sessions"
                        },
                    );
                } else {
                    let titles = reply.session_titles();
                    for entry in reply.sessions() {
                        if sessions
                            .slots
                            .iter()
                            .any(|slot| slot.front.session == entry.session)
                        {
                            continue;
                        }
                        let label = titles
                            .get(&entry.session)
                            .filter(|title| !title.is_empty())
                            .map(String::as_str)
                            .unwrap_or("Saved session");
                        sessions.active_mut().front.state.notice(&format!(
                            "saved {} (revision {})",
                            label, entry.logical_revision
                        ));
                    }
                }
            } else {
                let notice = saved_listing_failure(reply.error(), "");
                sessions.active_mut().front.state.notice(&notice);
            }
        }
        SessionArgs::Restore(id) => restore_persisted_session(sessions, id).await,
        _ => {
            handle_session_command(sessions, args);
        }
    }
}
pub(super) fn saved_listing_failure(error: Option<&nxa_core::AgentError>, suffix: &str) -> String {
    match error {
        Some(error) => format!("saved session listing failed: {}{suffix}", error.message()),
        None => format!("saved session listing failed{suffix}"),
    }
}
pub(super) fn delete_failure_notice(id: &str, error: &nxa_core::AgentError) -> String {
    if error.category() == nxa_core::ErrorCategory::StorageFailure {
        format!(
            "could not delete saved session {id}: {error}; restart the TUI to reconcile storage before retrying"
        )
    } else {
        format!("could not delete saved session {id}: {error}")
    }
}
pub(super) fn live_session_choices(
    sessions: &SessionRegistry,
) -> Vec<nxa_tui::state::SessionChoice> {
    sessions
        .slots
        .iter()
        .enumerate()
        .map(|(index, slot)| nxa_tui::state::SessionChoice {
            id: slot.front.session.as_str().to_owned(),
            label: format!(
                "{}{} · {}",
                slot.label,
                if index == sessions.active {
                    " [active]"
                } else {
                    ""
                },
                slot.front.state.status()
            ),
            saved: false,
        })
        .collect()
}
pub(super) async fn restore_persisted_session(sessions: &mut SessionRegistry, id: &str) {
    if let Some(index) = sessions.resolve_target(id) {
        if sessions.switch(index) {
            let label = sessions.active().label.clone();
            sessions
                .active_mut()
                .front
                .state
                .notice(&format!("switched to already loaded session {label}"));
        }
        return;
    }
    if !sessions.backend.has_store() {
        sessions
            .active_mut()
            .front
            .state
            .notice("persistent session storage is unavailable");
        return;
    }
    if sessions.len() >= MAX_SESSIONS {
        sessions
            .active_mut()
            .front
            .state
            .notice("session limit reached (16 live sessions)");
        return;
    }
    let session = match SessionId::new(id) {
        Ok(session) => session,
        Err(_) => {
            sessions
                .active_mut()
                .front
                .state
                .notice("saved session id is invalid");
            return;
        }
    };
    let config = sessions.backend.template().clone();
    let (backend_session, streams, adopted, reply) = if sessions.backend.is_stdio() {
        if !sessions.backend.supports_stdio_restore() {
            sessions.active_mut().front.state.notice(
                "session restore is unavailable with this stdio backend; update nxa-headless",
            );
            return;
        }
        match sessions
            .backend
            .restore_stdio_session(&session, &config)
            .await
        {
            Ok(restored) => restored,
            Err(error) => {
                sessions
                    .active_mut()
                    .front
                    .state
                    .notice(&format!("saved session could not be restored: {error}"));
                return;
            }
        }
    } else {
        let (backend_session, streams) = match sessions.backend.create_session(&config) {
            Ok(session) => session,
            Err(_) => {
                sessions
                    .active_mut()
                    .front
                    .state
                    .notice("session runtime could not be created");
                return;
            }
        };
        let request = RequestId::new(format!(
            "req-restore-{}",
            SESSION_NONCE.fetch_add(1, Ordering::SeqCst)
        ));
        let Ok(request) = request else {
            sessions
                .active_mut()
                .front
                .state
                .notice("session restore request could not be created");
            return;
        };
        let reply = backend_session
            .handle(nxa_core::Command::RestoreSession(RestoreSessionCommand {
                request,
                session: session.clone(),
            }))
            .await;
        if reply.reply() != CommandReply::Accepted {
            let notice = match reply.error() {
                Some(error) => {
                    format!("saved session could not be restored: {}", error.message())
                }
                None => "saved session could not be restored".to_owned(),
            };
            sessions.active_mut().front.state.notice(&notice);
            return;
        }
        (backend_session, streams, session, reply)
    };
    let number = sessions.slots.len() + 1;
    let label = format!("s{number}");
    let mut front = Frontend::with_config(adopted, config.clone());
    attach_backend_capabilities(&mut front, &sessions.backend);
    front.state.set_session_label(&label);
    front
        .state
        .record_restored_history(reply.restored_history());
    front.attach_live(
        backend_session.selection(),
        config.tools_root.as_deref(),
        config.execution,
    );
    if reply.restored_omitted_items() > 0 {
        front.state.notice(&format!(
            "restored recent history; {} older context items omitted",
            reply.restored_omitted_items()
        ));
    }
    front.state.notice(
        "saved history is loaded into model context; interrupted calls remain uncertain and are not replayed",
    );
    sessions.slots.push(SessionSlot {
        label,
        backend: backend_session,
        streams,
        front,
    });
    sessions.active = sessions.slots.len() - 1;
}
/// Applies a submit reply to the frontend. Only `Accepted` adopts the run
/// identity and records the draft; `Busy`/rejections keep the draft and
/// report the reply. Returns true when the draft was accepted.
pub(super) fn settle_submit(
    front: &mut Frontend,
    draft: &str,
    reply: &CommandResponse,
    owns_pending_selection: bool,
) -> bool {
    if !front.adopt_accepted(reply) {
        front.clear_unaccepted_selection(owns_pending_selection);
        front.state.notice(&format!(
            "submit not accepted ({:?}); draft preserved",
            reply.reply()
        ));
        return false;
    }
    if owns_pending_selection && let Some(run) = reply.run() {
        front.bind_pending_selection(run);
    }
    if let Some(run) = reply.run() {
        let model = if front.backend_is_stdio && front.stdio_submit_model {
            reply.run_model().map(str::to_owned)
        } else {
            front.active_model.clone()
        };
        if let Some(model) = model {
            front.run_models.insert(run.clone(), model);
        }
    }
    front.state.record_submitted(draft);
    true
}
