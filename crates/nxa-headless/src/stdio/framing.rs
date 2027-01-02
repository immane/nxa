use super::*;

pub(super) fn spawn_reader(sender: mpsc::Sender<Inbound>) {
    let _ = thread::Builder::new()
        .name("nxa-stdio-reader".to_owned())
        .spawn(move || {
            let stdin = io::stdin();
            let mut reader = stdin.lock();
            loop {
                let inbound = match read_frame(&mut reader) {
                    Ok(Some(frame)) => Inbound::Frame(frame),
                    Ok(None) => Inbound::Eof,
                    Err(error) => Inbound::Broken(error),
                };
                let terminal = !matches!(inbound, Inbound::Frame(_));
                if sender.blocking_send(inbound).is_err() || terminal {
                    break;
                }
            }
        });
}
pub(super) async fn handshake(
    inbound: &mut mpsc::Receiver<Inbound>,
    timeout: Duration,
    history: bool,
    workspace_root: Option<String>,
    execution: ExecutionMode,
    permission_mode: Option<PermissionMode>,
) -> Handshake {
    let first = match tokio::time::timeout(timeout, inbound.recv()).await {
        Ok(Some(inbound)) => inbound,
        Ok(None) => return Handshake::Exit(3),
        Err(_) => return Handshake::Exit(3),
    };
    let map = match first {
        Inbound::Frame(map) => map,
        Inbound::Eof => return Handshake::Exit(3),
        Inbound::Broken(error) => {
            write_direct(&frame_error(error));
            return Handshake::Exit(3);
        }
    };
    match nxa_wire::decode(map) {
        Ok(Frame::Hello { min, max, .. }) if min <= WIRE_REVISION && WIRE_REVISION <= max => {
            let mut capabilities = vec![
                "sessions".to_owned(),
                "submit".to_owned(),
                "submit-model".to_owned(),
                "submit-read-only".to_owned(),
                "helpers".to_owned(),
                "helpers-late-model-v1".to_owned(),
                "skills".to_owned(),
                "cancel".to_owned(),
                "approvals".to_owned(),
                "snapshot".to_owned(),
                "config".to_owned(),
                "skills-catalog".to_owned(),
                "project-complete".to_owned(),
                "diagnostics".to_owned(),
                "steer-v1".to_owned(),
                "execution-report-v1".to_owned(),
            ];
            if history {
                capabilities.push("history".to_owned());
            }
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            capabilities.push(TASK_VIEWS_CAPABILITY.to_owned());
            write_direct(&Frame::Ready {
                protocol: WIRE_REVISION,
                server: format!("nxa-headless/{}", env!("CARGO_PKG_VERSION")),
                capabilities,
                limits: nxa_wire::Limits {
                    max_frame_bytes: nxa_wire::MAX_FRAME_BYTES as u64,
                    max_pending_requests: MAX_PENDING_REQUESTS as u64,
                    max_sessions: MAX_SESSIONS as u64,
                },
                workspace: Some(nxa_wire::WorkspaceInfo {
                    report: Some(execution_report(
                        execution,
                        permission_mode,
                        workspace_root.as_deref(),
                    )),
                    root: workspace_root,
                    execution: Some(
                        match execution {
                            ExecutionMode::Local => "local",
                            ExecutionMode::Container => "container",
                        }
                        .to_owned(),
                    ),
                }),
            });
            Handshake::Ready
        }
        Ok(Frame::Hello { .. }) | Err(nxa_wire::DecodeError::InvalidVersion) => {
            write_direct(&Frame::ProtocolError {
                code: "unsupported-version".to_owned(),
                message: None,
                supported: Some(ProtocolRange {
                    min: WIRE_REVISION,
                    max: WIRE_REVISION,
                }),
            });
            Handshake::Exit(3)
        }
        _ => {
            write_direct(&Frame::ProtocolError {
                code: "invalid-frame".to_owned(),
                message: None,
                supported: None,
            });
            Handshake::Exit(3)
        }
    }
}
pub(super) fn frame_error(error: FrameError) -> Frame {
    let code = match error {
        FrameError::TooLarge => "frame-too-large",
        _ => "invalid-frame",
    };
    Frame::ProtocolError {
        code: code.to_owned(),
        message: None,
        supported: None,
    }
}
pub(super) fn spawn_writer(
    mut control: mpsc::Receiver<WriterMsg>,
    mut data: mpsc::Receiver<WriterMsg>,
    status: mpsc::UnboundedSender<WriterStatus>,
    writing: Arc<Mutex<Option<Instant>>>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("nxa-stdio-writer".to_owned())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build();
            let result = match runtime {
                Ok(runtime) => runtime.block_on(async move {
                    let stdout = io::stdout();
                    let mut out = stdout.lock();
                    write_stdout(&mut control, &mut data, &writing, &mut out).await
                }),
                Err(error) => Err(io::Error::other(error)),
            };
            let _ = status.send(match result {
                Ok(()) => WriterStatus::Stopped,
                Err(error) => WriterStatus::WriteError(error),
            });
        })
        .expect("writer thread starts")
}
pub(super) async fn write_stdout<W: Write>(
    control: &mut mpsc::Receiver<WriterMsg>,
    data: &mut mpsc::Receiver<WriterMsg>,
    writing: &Mutex<Option<Instant>>,
    out: &mut W,
) -> io::Result<()> {
    let mut control_open = true;
    let mut data_open = true;
    loop {
        if !control_open && !data_open {
            return Ok(());
        }
        let next = tokio::select! {
            biased;
            msg = control.recv(), if control_open => (true, msg),
            msg = data.recv(), if data_open => (false, msg),
        };
        let message = match next {
            (true, None) => {
                control_open = false;
                continue;
            }
            (false, None) => {
                data_open = false;
                continue;
            }
            (_, Some(message)) => message,
        };
        match message {
            WriterMsg::Frame(value) => write_one(writing, out, &value)?,
            WriterMsg::Barrier(ack) => {
                let _ = ack.send(());
            }
            WriterMsg::Stop => {
                // `shutdown` sends Stop only after it observes no active runs
                // and no pending requests, so every terminal event and reply
                // is already queued. The biased select above gives control
                // priority; drain data here instead of returning with a
                // terminal event stranded behind the control Stop.
                while let Ok(message) = data.try_recv() {
                    match message {
                        WriterMsg::Frame(value) => write_one(writing, out, &value)?,
                        WriterMsg::Barrier(ack) => {
                            let _ = ack.send(());
                        }
                        WriterMsg::Stop => {}
                    }
                }
                return Ok(());
            }
        }
    }
}
pub(super) fn write_one<W: Write>(
    writing: &Mutex<Option<Instant>>,
    out: &mut W,
    value: &Value,
) -> io::Result<()> {
    *writing.lock().expect("stall state lockable") = Some(Instant::now());
    let written = write_frame(out, value);
    *writing.lock().expect("stall state lockable") = None;
    written.map_err(io::Error::other)
}
pub(super) fn spawn_stall_watchdog(
    shared: Arc<Shared>,
    writing: Arc<Mutex<Option<Instant>>>,
    timeout: Duration,
    handle: tokio::runtime::Handle,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("nxa-stdio-watchdog".to_owned())
        .spawn(move || {
            let poll = (timeout / 10).max(Duration::from_millis(10));
            loop {
                thread::sleep(poll);
                let stalled = writing
                    .lock()
                    .expect("stall state lockable")
                    .is_some_and(|started| started.elapsed() > timeout);
                if !stalled {
                    continue;
                }
                shared.shutting_down.store(true, Ordering::Release);
                #[cfg(all(
                    feature = "session-tasks-internal",
                    any(target_os = "macos", target_os = "linux")
                ))]
                request_close_task_owners(&shared);
                for (session, run) in shared.active.snapshot() {
                    if let Some(entry) = shared
                        .sessions
                        .lock()
                        .expect("sessions lockable")
                        .get(&session)
                    {
                        let runtime = entry.runtime.clone();
                        let request = RequestId::new(format!(
                            "req-stall-{}",
                            shared.next_request.fetch_add(1, Ordering::SeqCst)
                        ))
                        .expect("counter request id is valid");
                        handle.spawn(async move {
                            let _ = runtime.cancel(CancelCommand { request, run }).await;
                        });
                    }
                }
                thread::sleep(Duration::from_millis(100));
                // A closed or stalled stdout is a teardown path too: never
                // exit with an owned command process group still unreaped.
                #[cfg(all(
                    feature = "session-tasks-internal",
                    any(target_os = "macos", target_os = "linux")
                ))]
                close_task_owners(&shared);
                std::process::exit(1);
            }
        })
        .expect("watchdog thread starts")
}
pub(super) async fn supervise(
    context: Context,
    inbound: &mut mpsc::Receiver<Inbound>,
    mut status: mpsc::UnboundedReceiver<WriterStatus>,
) -> i32 {
    loop {
        tokio::select! {
            message = inbound.recv() => {
                match message {
                    Some(Inbound::Frame(map)) => {
                        if process_frame(&context, map).await {
                            let code = shutdown(&context, SHUTDOWN_TIMEOUT, true).await;
                            return code;
                        }
                    }
                    Some(Inbound::Broken(error)) => {
                        send_control(&context, encode(&frame_error(error))).await;
                        let _ = shutdown(&context, SHUTDOWN_TIMEOUT, true).await;
                        return 3;
                    }
                    Some(Inbound::Eof) | None => {
                        let _ = shutdown(&context, SHUTDOWN_TIMEOUT, true).await;
                        return 0;
                    }
                }
            }
            message = status.recv() => {
                match message {
                    Some(WriterStatus::WriteError(error)) => {
                        write_stderr_line(&format!("nxa-headless: stdout write failed: {error}"));
                        let _ = shutdown(&context, SHUTDOWN_TIMEOUT, false).await;
                        return 1;
                    }
                    Some(WriterStatus::Stopped) | None => {
                        return 1;
                    }
                }
            }
        }
    }
}
/// Returns true when dispatch must stop after a protocol violation.
pub(super) async fn process_frame(context: &Context, map: Map<String, Value>) -> bool {
    match nxa_wire::decode(map) {
        Ok(Frame::Request { id, op }) => {
            dispatch_request(context, id, Some(op)).await;
            false
        }
        Err(nxa_wire::DecodeError::UnknownOp { id }) => {
            dispatch_request(context, id, None).await;
            false
        }
        Err(_) => {
            send_control(
                context,
                encode(&Frame::ProtocolError {
                    code: "invalid-frame".to_owned(),
                    message: None,
                    supported: None,
                }),
            )
            .await;
            true
        }
        Ok(_) => {
            send_control(
                context,
                encode(&Frame::ProtocolError {
                    code: "invalid-frame".to_owned(),
                    message: None,
                    supported: None,
                }),
            )
            .await;
            true
        }
    }
}
pub(super) async fn dispatch_request(context: &Context, id: String, op: Option<Op>) {
    if context.pending.contains(&id) {
        send_control(
            context,
            rejected(
                &id,
                ErrorCategory::InvalidInput,
                "duplicate-request",
                "request id is already in flight",
            ),
        )
        .await;
        return;
    }
    if context.pending.len() >= MAX_PENDING_REQUESTS {
        send_control(
            context,
            reply(
                &id,
                CommandReply::Busy,
                Some(static_error(
                    ErrorCategory::ResourceLimit,
                    "too-many-requests",
                    "too many unanswered requests",
                    RetryGuidance::RetryAfterBackoff,
                )),
                None,
            ),
        )
        .await;
        return;
    }
    if !context.pending.insert(&id) {
        return;
    }
    let context_control = context.control.clone();
    let shared = Arc::clone(&context.shared);
    let pending = Arc::clone(&context.pending);
    let request_id = id.clone();
    tokio::spawn(async move {
        // Test-only hook: with `--scripted-provider`, hold the handler until
        // the marker named by `NXA_STDIO_TEST_HOLD_REQUESTS` exists so a test
        // can fill the pending-request bound deterministically.
        #[cfg(any(test, feature = "testing"))]
        if let Some(marker) = shared.test_hold_requests.clone() {
            wait_for_test_release(&marker).await;
        }
        let frame = match op {
            Some(op) => process_op(&shared, &request_id, op).await,
            None => rejected(
                &request_id,
                ErrorCategory::UnsupportedCapability,
                "unsupported",
                "request operation is not supported",
            ),
        };
        let _ = context_control.send(WriterMsg::Frame(frame)).await;
        pending.remove(&request_id);
    });
}
/// Test-only bounded release wait for `NXA_STDIO_TEST_HOLD_REQUESTS`.
#[cfg(any(test, feature = "testing"))]
pub(super) async fn wait_for_test_release(marker: &Path) {
    let deadline = Instant::now() + TEST_HOLD_TIMEOUT;
    while !marker.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
pub(super) async fn process_op(shared: &Arc<Shared>, id: &str, op: Op) -> Value {
    match op {
        Op::SessionCreate {
            model,
            project_root,
            helpers,
        } => create_session(shared, id, model, project_root, helpers).await,
        Op::TaskSessionCreate {
            model,
            project_root,
            helpers,
        } => create_task_session(shared, id, model, project_root, helpers).await,
        Op::SessionClose { session } => close_session(shared, id, &session).await,
        Op::Submit {
            command,
            skill,
            model,
        } => submit(shared, id, command, skill, model).await,
        Op::Steer {
            session,
            run,
            request,
            text,
        } => steer(shared, id, &session, &run, request, &text).await,
        Op::Cancel(command) => {
            let Some((_, entry)) = session_for_run(shared, &command.run) else {
                return stale_reply(id, "run is unknown");
            };
            let response = entry.runtime.cancel(command).await;
            response_reply(id, response, None)
        }
        Op::Approve(command) => approval(shared, id, command, ApprovalKind::Approve).await,
        Op::ApproveSessionDirectory(command) => {
            approval(shared, id, command, ApprovalKind::ApproveDirectory).await
        }
        Op::Deny(command) => {
            let Some((_, entry)) = session_for_run(shared, &command.run) else {
                return stale_reply(id, "run is unknown");
            };
            let response = entry.runtime.deny(command).await;
            response_reply(id, response, None)
        }
        Op::Snapshot(command) => {
            let Some((_, entry)) = session_for_run(shared, &command.run) else {
                return stale_reply(id, "run is unknown");
            };
            let (response, snapshot) = entry.runtime.get_snapshot(command).await;
            let result = snapshot.as_ref().map(nxa_wire::encode_snapshot);
            response_reply(id, response, result)
        }
        Op::HistoryList { command, cursor } => history_list(shared, id, command, cursor).await,
        Op::HistoryRestore { target } => history_restore(shared, id, &target).await,
        Op::HistoryStatus => history_status(shared, id),
        Op::HistoryImport => history_import(shared, id).await,
        Op::HistoryDelete { target } => history_delete(shared, id, &target).await,
        Op::ConfigGet => config_get(shared, id),
        Op::ConfigReload => config_reload(shared, id),
        Op::ConfigRecordUse { model } => config_record_use(shared, id, &model),
        Op::ConfigSetShowReasoning { show } => config_set_show_reasoning(shared, id, show),
        Op::SkillsList => skills_list(shared, id),
        Op::SkillsPreview { skill } => skills_preview(shared, id, &skill),
        Op::DiagnosticsStatus => diagnostics_status(shared, id),
        Op::ProjectComplete { prefix, limit } => project_complete(shared, id, &prefix, limit),
        Op::TaskInspect {
            session,
            action,
            task_id,
            stream,
            offset,
        } => {
            task_inspect(
                shared,
                id,
                &session,
                &action,
                task_id.as_deref(),
                stream.as_deref(),
                offset,
            )
            .await
        }
    }
}
pub(super) fn write_stderr_line(line: &str) {
    let mut stderr = io::stderr().lock();
    let _ = writeln!(stderr, "{line}");
    let _ = stderr.flush();
}
pub(super) fn write_direct(frame: &Frame) {
    let mut stdout = io::stdout().lock();
    let _ = write_frame(&mut stdout, &encode(frame));
}
