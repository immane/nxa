use super::*;

impl Frontend {
    /// Adopts the accepted submit reply before any event is merged. `Busy`
    /// and rejected replies adopt nothing; the caller keeps the draft.
    pub(super) fn adopt_accepted(&mut self, reply: &CommandResponse) -> bool {
        if reply.reply() != CommandReply::Accepted {
            return false;
        }
        if let Some(run) = reply.run() {
            self.merger.adopt(run);
        }
        true
    }
    pub(super) async fn check_finalized(&mut self, backend: &BackendSession) -> bool {
        if !self.merger.is_finalized() {
            return false;
        }
        let Some(run) = self.merger.active_run().cloned() else {
            return false;
        };
        if self.checked_run.as_ref() == Some(&run) {
            return false;
        }
        let command = GetSnapshotCommand {
            request: self.next_request(),
            run: run.clone(),
        };
        let result = tokio::time::timeout(SNAPSHOT_TIMEOUT, backend.get_snapshot(command)).await;
        self.snapshot_completeness = match result {
            Ok((reply, Some(snapshot)))
                if reply.reply() == CommandReply::Accepted
                    && reply.run() == Some(&run)
                    && snapshot.run() == &run
                    && snapshot.session() == &self.session
                    && self
                        .terminal_outcome
                        .as_ref()
                        .is_some_and(|(terminal_run, outcome)| {
                            terminal_run == &run
                                && snapshot.lifecycle() == RunLifecycle::Finalized(*outcome)
                        }) =>
            {
                if snapshot.is_content_truncated() {
                    self.state
                        .notice("runtime content was truncated; transcript may be incomplete");
                    SnapshotCompleteness::Truncated
                } else {
                    SnapshotCompleteness::Clean
                }
            }
            _ => {
                self.state.notice(
                    "runtime content completeness is unknown; transcript may be incomplete",
                );
                SnapshotCompleteness::Unknown
            }
        };
        self.incomplete_run_seen |= self.snapshot_completeness != SnapshotCompleteness::Clean;
        if backend.report_diagnostics_failure().await {
            self.state.notice(
                "local runtime diagnostic write failed; diagnostics may be missing (redirected stderr remains a fallback)",
            );
        }
        self.checked_run = Some(run);
        true
    }
    /// Applies merged events in order. Returns true when the terminal
    /// outcome was applied; the run is never reopened afterwards. A
    /// terminal outcome returns keyboard focus to the composer so the
    /// next task can be typed immediately. A newly arrived approval takes
    /// focus at once -- the card is modal, so its decision keys must work
    /// without Tab-hunting -- but later events never steal focus back
    /// once the user has deliberately moved away.
    pub(super) fn apply_events(&mut self, events: impl IntoIterator<Item = RunEvent>) -> bool {
        let had_pending = self.state.pending_approval().is_some();
        for event in events {
            let terminal = event.is_terminal();
            self.note_approval(&event);
            if !self.state.apply_event(&event) {
                self.state_rejected += 1;
            } else if let EventPayload::UserSteered { request, .. } = event.payload() {
                self.prompts.consumed(request);
            } else if let EventPayload::RunFinished(finished) = event.payload() {
                self.terminal_outcome = Some((event.run().clone(), finished.outcome()));
                if self
                    .active_model
                    .as_deref()
                    .and_then(nxa_config::presets::free_model)
                    .is_some()
                    && self.run_models.get(event.run()) == self.active_model.as_ref()
                    && finished.error().is_some_and(|error| {
                        error.category() == nxa_core::ErrorCategory::RateLimited
                            || error.correlation().iter().any(|(k, v)| {
                                k == "http_status" && matches!(v.as_str(), "404" | "503")
                            })
                    })
                {
                    if let Some(next) = self.free_alternatives.pop() {
                        self.state
                            .notice(&format!("Free model unavailable. Next message: {next}"));
                        self.active_model = Some(next);
                        self.sync_model_display();
                        self.sync_live_binding();
                    } else {
                        self.state
                            .notice("Free unavailable. Retry later or use :connect.");
                    }
                }
            }
            if terminal {
                self.focus = Focus::Composer;
                self.state.clear_colon();
                // The run completed, so this model is genuinely "used":
                // record it before the notice history moves on.
                self.record_model_use(event.run());
                // A run can be cancelled or fail before its provider's first
                // call consumes the selection snapshot. Do not let that
                // abandoned identity leak into the next accepted run.
                self.clear_unconsumed_selection(event.run());
                return true;
            }
        }
        if !had_pending && self.state.pending_approval().is_some() {
            // A newly arrived approval takes keyboard focus at once; any
            // open dialog steps aside so its keys cannot shadow the
            // decision shortcuts.
            self.state.dismiss_overlay();
            self.state.clear_colon();
            self.focus = Focus::ApprovalCard;
        }
        false
    }
    /// Tracks the exact runtime approval identity from merged events; the
    /// presentation card is display-only and is never used to infer a target.
    pub(super) fn note_approval(&mut self, event: &RunEvent) {
        match event.payload() {
            EventPayload::ApprovalRequired(notice) => {
                self.live_approval = Some((event.run().clone(), notice.clone()));
            }
            EventPayload::ToolFinished(info) => {
                if self
                    .live_approval
                    .as_ref()
                    .is_some_and(|(_, notice)| notice.call == info.call)
                {
                    self.live_approval = None;
                }
            }
            EventPayload::RunFinished(_) => self.live_approval = None,
            _ => {}
        }
    }
    /// Surfaces merge truncation and rejections as explicit, bounded notices
    /// instead of silently losing presentation content.
    pub(super) fn report_merger(&mut self) {
        let gaps = self.merger.gaps();
        if gaps > self.reported_gaps {
            let delta = gaps - self.reported_gaps;
            self.reported_gaps = gaps;
            self.incomplete_run_seen = true;
            self.state.notice(&format!(
                "presentation gap: {delta} event(s) missing from the data channel"
            ));
        }
        if self.merger.rejected() > 0 && !self.rejected_reported {
            self.rejected_reported = true;
            self.state.notice(&format!(
                "{} old, duplicate, or post-terminal event(s) rejected",
                self.merger.rejected()
            ));
        }
        if self.state_rejected > 0 && !self.state_rejected_reported {
            self.state_rejected_reported = true;
            self.incomplete_run_seen = true;
            self.state.notice(&format!(
                "{} event(s) rejected by presentation state",
                self.state_rejected
            ));
        }
    }
    pub(super) fn next_request(&mut self) -> RequestId {
        self.request_counter += 1;
        RequestId::new(format!("req-tui-{}", self.request_counter))
            .expect("counter request id is valid")
    }
}

pub(super) fn completeness_warning(completeness: SnapshotCompleteness) -> Option<&'static str> {
    match completeness {
        SnapshotCompleteness::Clean => None,
        SnapshotCompleteness::Truncated => {
            Some("runtime content was truncated; transcript may be incomplete")
        }
        SnapshotCompleteness::Unknown => {
            Some("runtime content completeness is unknown; transcript may be incomplete")
        }
    }
}
pub(super) fn closed_stream_outcome(front: &Frontend) -> (io::Result<()>, Option<&'static str>) {
    let Some(run) = front.merger.active_run() else {
        return (Ok(()), None);
    };
    if !front.merger.is_finalized() {
        return (
            Err(io::Error::other(
                "event stream closed before the run reached a terminal outcome; runtime content completeness is unknown; transcript may be incomplete",
            )),
            None,
        );
    }
    let completeness = if front.checked_run.as_ref() == Some(run) {
        front.snapshot_completeness
    } else {
        SnapshotCompleteness::Unknown
    };
    (Ok(()), completeness_warning(completeness))
}
pub(super) fn permission_mode_policy_text(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Strict => {
            "permission_mode=strict (project-jailed reads; writes/exec require approval; sandbox required)"
        }
        PermissionMode::Development => {
            "permission_mode=development (automatic project/temp writes and sandboxed exec; external paths require approval)"
        }
        PermissionMode::Unrestricted => {
            "permission_mode=unrestricted (native file access and commands without sandbox or approvals)"
        }
    }
}
pub(super) fn execution_report_policy_text(
    report: Option<ExecutionReport>,
    tools_root: Option<&Path>,
) -> String {
    match report {
        None => "execution report unavailable (unknown)".to_owned(),
        Some(ExecutionReport::None) => "workspace tools disabled".to_owned(),
        Some(ExecutionReport::Container) => match tools_root {
            Some(root) => format!(
                "UNVALIDATED container tools at {} (workspace is writable; isolation is not established)",
                root.display()
            ),
            None => "UNVALIDATED container tools (workspace unavailable)".to_owned(),
        },
        Some(report) => match report_permission_mode(report) {
            Some(mode) => match tools_root {
                Some(root) => format!(
                    "real file tools + exec at {}; {}",
                    root.display(),
                    permission_mode_policy_text(mode)
                ),
                None => "local tools unavailable (workspace unavailable)".to_owned(),
            },
            None => "execution report unavailable (unknown)".to_owned(),
        },
    }
}
/// Waits for the next data/control event or the next tick. The interval is
/// borrowed so its deadline persists across iterations: continuously ready
/// events can delay a tick only until its scheduled instant, never restart
/// the wait.
pub(super) async fn next_loop_step(
    interval: &mut tokio::time::Interval,
    data: &mut mpsc::Receiver<RunEvent>,
    control: &mut mpsc::Receiver<RunEvent>,
) -> LoopStep {
    // Closure is learned only from recv(): a closed receiver can still have
    // outstanding permits. These flags belong to this wait, so cancelling it
    // for input or switching sessions cannot transfer state to another stream.
    let mut data_done = false;
    let mut control_done = false;
    loop {
        if data_done && control_done {
            return LoopStep::Closed;
        }
        tokio::select! {
            biased;
            _ = interval.tick() => return LoopStep::Tick,
            result = async {
                tokio::select! {
                    event = data.recv(), if !data_done => (true, event),
                    event = control.recv(), if !control_done => (false, event),
                }
            } => match result {
                (_, Some(event)) => return LoopStep::Event(Box::new(event)),
                (true, None) => data_done = true,
                (false, None) => control_done = true,
            },
        }
    }
}
pub(super) async fn next_interactive_step(
    interval: &mut tokio::time::Interval,
    input_interval: &mut tokio::time::Interval,
    data: &mut mpsc::Receiver<RunEvent>,
    control: &mut mpsc::Receiver<RunEvent>,
    input_ready: &mut InputReady,
) -> io::Result<Option<LoopStep>> {
    tokio::select! {
        step = next_loop_step(interval, data, control) => Ok(Some(step)),
        _ = input_interval.tick() => {
            input_ready.arm();
            Ok(None)
        },
        ready = input_ready.ready() => {
            ready?;
            input_ready.defer(input_interval);
            Ok(None)
        },
    }
}
/// Run the interactive session registry until quit or disconnect.
pub(super) async fn interactive(
    mut session_config: SessionConfig,
    stdio: Option<StdioLaunch>,
    session_source: crate::session_source::ResolvedSessionSource,
    catalog: Option<Catalog>,
) -> io::Result<InteractiveReport> {
    // The stdio child opens the runtime log itself; opening it here too would
    // create a second sink the child never writes to.
    if stdio.is_none() {
        session_config.diagnostics = Some(diagnostics::DiagnosticLog::open_default()?);
    }
    let terminal_backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(terminal_backend).map_err(io::Error::other)?;
    let workspace_added = Arc::new(AtomicBool::new(false));
    let process_backend = match &stdio {
        Some(launch) => {
            let mut options = nxa_wire::SpawnOptions::default();
            session_source.apply_stdio_env(&mut options);
            let added = Arc::clone(&workspace_added);
            let stderr_is_terminal = io::stderr().is_terminal();
            options.stderr = Some(Box::new(move |line| {
                if line == nxa_config::TUI_WORKSPACE_ADDED_MARKER {
                    added.store(true, Ordering::Relaxed);
                } else if !stderr_is_terminal {
                    // Preserve the default sink for redirected stderr while a
                    // terminal UI never paints child diagnostics over itself.
                    eprintln!("nxa-headless: {line}");
                }
            }));
            let (client, ready) = nxa_wire::StdioClient::spawn_with_options(
                &launch.child,
                &stdio_child_args(launch),
                options,
            )
            .map_err(|error| io::Error::other(format!("stdio backend failed to start: {error}")))?;
            backend::validate_ready_execution(
                &session_config,
                launch.execution_set || launch.permission_mode.is_some(),
                &ready,
            )
            .map_err(|message| io::Error::new(io::ErrorKind::InvalidData, message))?;
            InProcessBackend::stdio(Arc::new(client), ready, session_config.clone())
        }
        None => {
            #[cfg(feature = "in-process")]
            {
                let (store, added) = if session_source.scoped {
                    nxa_tui_local::application_session_store_with_source_and_onboarding(
                        &session_config,
                        session_source.shared_store,
                        session_source.projects_path,
                        session_source.default_project_root,
                    )?
                } else {
                    (nxa_tui_local::application_session_store()?, false)
                };
                workspace_added.store(added, Ordering::Relaxed);
                InProcessBackend::new(session_config.clone(), Some(store))
            }
            #[cfg(not(feature = "in-process"))]
            {
                return Err(io::Error::other(
                    "the in-process backend is unavailable in this build; launch with --backend stdio",
                ));
            }
        }
    };
    let session = new_tui_session_id()?;
    let mut front = Frontend::with_config(session, session_config.clone());
    front.execution = session_config.execution;
    attach_backend_capabilities(&mut front, &process_backend);
    if let Some(config) = process_backend.config_client() {
        front.stdio_config = Some(config.clone());
        match config.get() {
            Ok(snapshot) => {
                front.use_config_snapshot(snapshot, true);
                // The first child session, and later snapshots, inherit the
                // child-owned document rather than the startup local copy.
                session_config.user_config = Arc::clone(&front.user_config);
                session_config.active_model = front.active_model.clone();
            }
            Err(_) => front
                .state
                .notice("stdio backend configuration is unavailable"),
        }
    }
    front.state.set_session_label("s1");
    if stdio.is_some() {
        front.state.notice(
            "experimental stdio backend: the conversation runs in the sibling nxa-headless child",
        );
    }
    #[cfg(feature = "container")]
    let (backend_session, streams) =
        if session_config.execution == ExecutionMode::Container && stdio.is_none() {
            let Some((built, resolved_config)) = prepare_live_runtime_with_progress(
                session_config.clone(),
                process_backend.clone(),
                &mut terminal,
                &mut front,
            )
            .await?
            else {
                return Ok(InteractiveReport {
                    result: Ok(()),
                    unresolved_blocking: false,
                    close_warnings: Vec::new(),
                });
            };
            session_config = resolved_config;
            session_config.active_model = front.active_model.clone();
            front
                .state
                .set_toast("Container ready".to_owned(), TOAST_TTL);
            built
        } else {
            process_backend.create_session(&session_config)?
        };
    #[cfg(not(feature = "container"))]
    let (backend_session, streams) = process_backend.create_session(&session_config)?;
    if let Some(session) = backend_session.issued_id() {
        front.session = session.clone();
    }
    let process_backend = process_backend.with_template(session_config.clone());
    front.attach_live(
        backend_session.selection(),
        session_config.tools_root.as_deref(),
        session_config.execution,
    );
    let mut sessions = SessionRegistry::with_backend(
        SessionSlot {
            label: "s1".to_owned(),
            backend: backend_session,
            streams,
            front,
        },
        process_backend,
    );
    sessions.shared_history = session_source.scoped;
    sessions.catalog = catalog;
    sessions.workspace_added = workspace_added;
    if sessions.catalog.is_some() && sessions.active().front.active_model.is_none() {
        sessions.active_mut().front.catalog = sessions.catalog;
        connect::open(&mut sessions.active_mut().front);
    }
    let mut gate = RefreshGate::new(Duration::from_millis(
        sessions
            .active()
            .front
            .state
            .settings()
            .render
            .redraw_interval_ms,
    ));
    let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    gate.request();

    let result = interactive_loop(&mut sessions, &mut gate, &mut terminal, &mut interval).await;

    // Quit, terminal, and error exits all pass through here: every slot
    // with no terminal outcome cancels and reconciles within a bounded
    // window before the terminal is restored.
    sessions.poll_maintenance();
    let mut unresolved_blocking = sessions.maintenance.is_some();
    let cancel_unknown = cancel_slots_before_reconcile(&mut sessions.slots).await;
    for slot in &mut sessions.slots {
        unresolved_blocking |=
            reconcile_events_after_stop(&slot.backend, &mut slot.streams, &mut slot.front).await;
    }
    let mut close_warnings: Vec<_> = sessions
        .slots
        .iter()
        .filter_map(|slot| exit_warning(&slot.front).map(|warning| (slot.label.clone(), warning)))
        .collect();
    for (slot, unknown) in sessions.slots.iter().zip(cancel_unknown) {
        if unknown {
            close_warnings.push((
                slot.label.clone(),
                "cancel outcome is unknown; do not blindly retry",
            ));
            unresolved_blocking = true;
        }
    }
    let report = InteractiveReport {
        result,
        unresolved_blocking,
        close_warnings,
    };
    // Close stdin, wait briefly, then kill and reap the child. Dropping the
    // slots first removes every session receiver and backend session clone.
    let backend = std::mem::replace(
        &mut sessions.backend,
        InProcessBackend::shutdown_placeholder(session_config.clone()),
    );
    drop(sessions);
    backend.shutdown(Duration::from_secs(5));
    Ok(report)
}
pub(super) async fn interactive_loop(
    sessions: &mut SessionRegistry,
    gate: &mut RefreshGate,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    interval: &mut tokio::time::Interval,
) -> io::Result<()> {
    let mut event_since_tick = false;
    let mut input_interval =
        tokio::time::interval_at(tokio::time::Instant::now() + INPUT_POLL, INPUT_POLL);
    input_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut input_ready = match InputReady::new() {
        Ok(input_ready) => input_ready,
        Err(_) => {
            sessions
                .active_mut()
                .front
                .state
                .notice("native input readiness unavailable; using periodic terminal polling");
            InputReady::default()
        }
    };
    loop {
        let mut dirty = false;
        #[cfg(feature = "session-tasks-internal")]
        {
            let slot = sessions.active_mut();
            dirty |= slot.front.tasks.poll(&mut slot.front.state, &slot.backend);
        }
        if sessions.workspace_added.swap(false, Ordering::Relaxed) {
            sessions
                .active_mut()
                .front
                .state
                .notice(crate::session_source::TUI_WORKSPACE_ADDED_NOTICE);
            dirty = true;
        }
        if let Some(notice) = sessions.active().backend.take_backend_notice() {
            sessions.active_mut().front.state.notice(&notice);
            dirty = true;
        }
        if sessions
            .backend
            .template()
            .diagnostics
            .as_ref()
            .is_some_and(|log| log.take_failure())
        {
            sessions.active_mut().front.state.notice(
                "local runtime diagnostic write failed; diagnostics may be missing (redirected stderr remains a fallback)",
            );
            dirty = true;
        }
        // Only the active slot is polled and drawn; background slots keep
        // buffering in their bounded channels until switched back to. The
        // borrow ends before the step is handled so a session switch inside
        // key handling can move the active index freely.
        draw_pending(gate, Instant::now(), || {
            draw(terminal, &mut sessions.active_mut().front)
        })?;
        let step = {
            let slot = sessions.active_mut();
            next_interactive_step(
                interval,
                &mut input_interval,
                &mut slot.streams.data,
                &mut slot.streams.control,
                &mut input_ready,
            )
            .await?
        };
        match step {
            // Both channels have reached their final closure.
            Some(LoopStep::Closed) => {
                let slot = sessions.active_mut();
                if let Some(notice) = slot.backend.take_backend_notice() {
                    slot.front.state.notice(&notice);
                }
                let drained = drain_available(
                    &mut slot.streams.data,
                    &mut slot.streams.control,
                    &mut slot.front.merger,
                );
                slot.front.apply_events(drained);
                let flushed = slot.front.merger.flush();
                slot.front.apply_events(flushed);
                slot.front.report_merger();
                slot.front.check_finalized(&slot.backend).await;
                let (result, warning) = closed_stream_outcome(&slot.front);
                slot.front.close_warning = warning;
                result?;
                draw(terminal, &mut slot.front)?;
                return Ok(());
            }
            Some(LoopStep::Event(event)) => {
                event_since_tick = true;
                // A terminal outcome stays on screen and the loop keeps
                // serving: the next `Accepted` submit adopts a new run.
                // Only quit, close, or an I/O error ends the loop. Stream
                // updates render through the gate at the end of the
                // iteration: drawing here as well would paint terminal
                // outcomes twice in one pass under output load.
                let slot = sessions.active_mut();
                if absorb(&mut slot.front, *event, &mut slot.streams) {
                    gate.request_terminal();
                }
                dirty = true;
            }
            None => {
                dirty |= sessions.poll_maintenance();
                let storage_busy = sessions.maintenance.is_some();
                let catalog = sessions.catalog;
                let batch = {
                    let slot = sessions.active_mut();
                    slot.front.catalog = catalog;
                    slot.front.storage_busy = storage_busy;
                    handle_key_batch(
                        &mut slot.front,
                        &slot.backend,
                        read_input,
                        MAX_KEYS_PER_TICK,
                    )
                    .await?
                };
                if batch.quit {
                    return Ok(());
                }
                if batch.handled > 0 {
                    dirty = true;
                    gate.request_input();
                    input_ready.defer(&mut input_interval);
                }
                dirty |= sessions.active_mut().front.poll_file_completions();
                let cmds = sessions.active_mut().front.take_session_cmds();
                for cmd in &cmds {
                    execute_session_command(sessions, cmd).await;
                    dirty = true;
                }
            }
            Some(LoopStep::Tick) => {
                dirty |= connect::poll(&mut sessions.active_mut().front);
                dirty |= sessions.poll_maintenance();
                dirty |= sessions.active_mut().front.poll_file_completions();
                // A just-expired copy toast needs one last frame to vanish;
                // without input the loop would otherwise hold it forever.
                dirty |= sessions.active_mut().front.state.poll_toast_expired();
                dirty |= sessions.active_mut().front.state.tick_tool_animation();
                dirty |= sessions.active_mut().front.state.tick_caret();
                let slot = sessions.active_mut();
                if !event_since_tick && slot.front.merger.has_pending() {
                    let flushed = slot.front.merger.flush();
                    slot.front.report_merger();
                    if !flushed.is_empty() {
                        // As above: leave the actual frame to the gate so a
                        // terminal outcome behind a reorder gap is painted
                        // once, not twice.
                        let terminal = slot.front.apply_events(flushed);
                        if terminal {
                            gate.request_terminal();
                        }
                        dirty = true;
                    }
                }
                event_since_tick = false;
            }
        }
        let slot = sessions.active_mut();
        if slot.front.check_finalized(&slot.backend).await {
            slot.front.finish_prompts();
            dirty = true;
        }
        dirty |= slot.front.drain_prompt(&slot.backend).await;
        if dirty {
            gate.request();
        }
        draw_pending(gate, Instant::now(), || {
            draw(terminal, &mut sessions.active_mut().front)
        })?;
    }
}
pub(super) fn draw_pending(
    gate: &mut RefreshGate,
    now: Instant,
    draw_frame: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    if gate.ready(now) {
        draw_frame()?;
        gate.mark_drawn(now);
    }
    Ok(())
}
/// Merges one received event; when the terminal outcome is pending behind a
/// reorder gap, drains the remaining channel traffic first (every earlier
/// send is already queued), force-flushes missing sequences as counted gaps,
/// and applies the run's preceding text in order before the final outcome.
/// Returns true when the terminal was applied.
pub(super) fn absorb(front: &mut Frontend, event: RunEvent, streams: &mut EventStreams) -> bool {
    let pushed = front.merger.push(event);
    let mut terminal = front.apply_events(pushed);
    if front.merger.has_terminal() {
        let drained = drain_available(&mut streams.data, &mut streams.control, &mut front.merger);
        terminal |= front.apply_events(drained);
        let flushed = front.merger.flush();
        terminal |= front.apply_events(flushed);
    }
    front.report_merger();
    terminal
}
/// Non-blocking drain of everything currently queued on both channels. The
/// runtime sends every event before the terminal outcome, so once the
/// terminal is observed this collects all preceding sends (or the channel
/// drops that created the gap).
pub(super) fn drain_available(
    data: &mut mpsc::Receiver<RunEvent>,
    control: &mut mpsc::Receiver<RunEvent>,
    merger: &mut EventMerger,
) -> Vec<RunEvent> {
    let mut ready = Vec::new();
    while let Ok(event) = data.try_recv() {
        ready.extend(merger.push(event));
    }
    while let Ok(event) = control.try_recv() {
        ready.extend(merger.push(event));
    }
    ready
}
/// Cancels the live run (if any) and waits a bounded window for its terminal
/// outcome, applying merged events in order. Returns true when the run still
/// has no terminal outcome: native provider/tool work may still be running,
/// and no rollback or cleanup is claimed.
#[cfg(all(test, feature = "in-process"))]
pub(super) async fn reconcile_after_stop(
    backend: &BackendSession,
    streams: &mut EventStreams,
    front: &mut Frontend,
    reason: &str,
) -> bool {
    let cancel_unknown = if let Some(command) = stop_cancel_command(front) {
        match tokio::time::timeout(RECONCILE_TIMEOUT, backend.handle(command)).await {
            Ok(reply) => {
                front
                    .state
                    .notice(&format!("{reason}: cancel reply {:?}", reply.reply()));
                false
            }
            Err(_) => {
                front.state.notice(&format!(
                    "{reason}: cancel outcome is unknown; do not blindly retry"
                ));
                true
            }
        }
    } else {
        false
    };
    cancel_unknown | reconcile_events_after_stop(backend, streams, front).await
}
pub(super) fn stop_cancel_command(front: &mut Frontend) -> Option<nxa_core::Command> {
    if front.merger.is_finalized() {
        return None;
    }
    let run = front
        .merger
        .active_run()
        .cloned()
        .or_else(|| front.state.active_run().cloned())?;
    Some(cancel_command(front.next_request(), &run))
}
pub(super) async fn reconcile_events_after_stop(
    backend: &BackendSession,
    streams: &mut EventStreams,
    front: &mut Frontend,
) -> bool {
    if front.merger.is_finalized() {
        front.check_finalized(backend).await;
        return false;
    }
    if front.merger.active_run().is_none() && front.state.active_run().is_none() {
        return false;
    }
    let deadline = Instant::now() + RECONCILE_TIMEOUT;
    let mut data_done = false;
    let mut control_done = false;
    while !front.merger.is_finalized() {
        if data_done && control_done {
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::select! {
            biased;
            () = tokio::time::sleep(remaining) => break,
            result = async {
                tokio::select! {
                    event = streams.data.recv(), if !data_done => (true, event),
                    event = streams.control.recv(), if !control_done => (false, event),
                }
            } => match result {
                (_, Some(event)) => { let _ = absorb(front, event, streams); }
                (true, None) => data_done = true,
                (false, None) => control_done = true,
            }
        }
    }
    if !front.merger.is_finalized() {
        let flushed = front.merger.flush();
        front.report_merger();
        let _ = front.apply_events(flushed);
    }
    front.check_finalized(backend).await;
    !front.merger.is_finalized()
}
pub(super) fn draw(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    front: &mut Frontend,
) -> io::Result<()> {
    let focus = front.focus;
    terminal
        .draw(|frame| {
            if let Some(dialog) = &front.connect {
                dialog.draw(frame, &front.state.settings().theme);
            } else {
                render(&mut front.state, frame.size(), frame.buffer_mut(), focus);
            }
        })
        .map_err(io::Error::other)?;
    Ok(())
}
pub(super) fn exit_warning(front: &Frontend) -> Option<&'static str> {
    if let Some(warning) = front.close_warning {
        return Some(warning);
    }
    let current = front.merger.active_run().and_then(|run| {
        let completeness = if front.merger.is_finalized() && front.checked_run.as_ref() == Some(run)
        {
            front.snapshot_completeness
        } else {
            SnapshotCompleteness::Unknown
        };
        completeness_warning(completeness)
    });
    current.or(front
        .incomplete_run_seen
        .then_some("one or more run transcripts may be incomplete"))
}
/// Non-terminal fallback: drains the scripted run, denies any approval
/// (no user can confirm it), and prints the sanitized presentation
/// transcript with no escape codes. Deliberately demo-only wiring: this
/// path fires without a user present, so it must never resolve a live
/// adapter or touch the network. Callers pass [`build_runtime`], never
/// [`build_live_runtime`].
#[cfg(all(test, feature = "in-process"))]
pub(super) async fn headless(
    backend: BackendSession,
    mut streams: EventStreams,
    session_config: SessionConfig,
) -> io::Result<()> {
    let session =
        SessionId::new(DEMO_SESSION).map_err(|_| io::Error::other("demo session id rejected"))?;
    let mut front = Frontend::with_config(session, session_config);
    let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let submit = submit_command(
        front.next_request(),
        front.session.clone(),
        DEMO_INPUT,
        DEMO_PROFILE,
        false,
    )
    .map_err(io::Error::other)?;
    let owns_pending_selection = front.prepare_run_selection();
    let reply = backend.handle(submit).await;
    settle_submit(&mut front, DEMO_INPUT, &reply, owns_pending_selection);

    let timed_out = tokio::time::timeout(HEADLESS_TIMEOUT, async {
        let mut event_since_tick = false;
        loop {
            match next_loop_step(&mut interval, &mut streams.data, &mut streams.control).await {
                LoopStep::Closed => {
                    let drained =
                        drain_available(&mut streams.data, &mut streams.control, &mut front.merger);
                    apply_headless(&backend, &mut front, drained).await;
                    let flushed = front.merger.flush();
                    apply_headless(&backend, &mut front, flushed).await;
                    front.report_merger();
                    break;
                }
                LoopStep::Event(event) => {
                    event_since_tick = true;
                    let pushed = front.merger.push(*event);
                    if apply_headless(&backend, &mut front, pushed).await {
                        break;
                    }
                    if front.merger.has_terminal() {
                        let drained = drain_available(
                            &mut streams.data,
                            &mut streams.control,
                            &mut front.merger,
                        );
                        if apply_headless(&backend, &mut front, drained).await {
                            break;
                        }
                        let flushed = front.merger.flush();
                        front.report_merger();
                        if apply_headless(&backend, &mut front, flushed).await {
                            break;
                        }
                    } else {
                        front.report_merger();
                    }
                }
                LoopStep::Tick => {
                    if !event_since_tick && front.merger.has_pending() {
                        let flushed = front.merger.flush();
                        front.report_merger();
                        if apply_headless(&backend, &mut front, flushed).await {
                            break;
                        }
                    }
                    event_since_tick = false;
                }
            }
        }
    })
    .await;

    let mut unresolved = false;
    if timed_out.is_err() {
        front.state.notice("headless drain timed out");
        unresolved =
            reconcile_after_stop(&backend, &mut streams, &mut front, "headless timeout").await;
    }
    ensure_headless_completeness(&mut front);
    if unresolved {
        eprintln!(
            "nxa-tui headless: run did not reconcile after cancellation; native provider/tool \
             work may still be running (no rollback claim)"
        );
    }
    println!("TEST-ONLY transcript (non-terminal fallback; approvals denied):");
    for line in front.state.transcript() {
        println!("{line}");
    }
    Ok(())
}
#[cfg(all(test, feature = "in-process"))]
pub(super) fn ensure_headless_completeness(front: &mut Frontend) {
    if !front.merger.is_finalized()
        || front
            .merger
            .active_run()
            .is_none_or(|run| front.checked_run.as_ref() != Some(run))
    {
        front
            .state
            .notice("runtime content completeness is unknown; transcript may be incomplete");
    }
}
/// Applies merged headless events in order. Approvals are denied through the
/// runtime command path (no user can confirm them); returns true when the
/// terminal outcome was applied.
#[cfg(all(test, feature = "in-process"))]
pub(super) async fn apply_headless(
    backend: &BackendSession,
    front: &mut Frontend,
    events: Vec<RunEvent>,
) -> bool {
    for event in events {
        if let EventPayload::ApprovalRequired(notice) = event.payload() {
            let reply = backend
                .handle(deny_notice_command(
                    front.next_request(),
                    event.run(),
                    notice,
                ))
                .await;
            front
                .state
                .notice(&format!("approval denied (no user): {:?}", reply.reply()));
        }
        let terminal = event.is_terminal();
        front.note_approval(&event);
        if !front.state.apply_event(&event) {
            front.state_rejected += 1;
        } else if let EventPayload::RunFinished(finished) = event.payload() {
            front.terminal_outcome = Some((event.run().clone(), finished.outcome()));
        }
        if terminal {
            front.record_model_use(event.run());
            front.report_merger();
            front.check_finalized(backend).await;
            return true;
        }
    }
    false
}
