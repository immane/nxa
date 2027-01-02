use super::validation::*;
use super::*;

impl StdioProcess {
    pub(super) fn create_session(
        &self,
        session_config: &SessionConfig,
    ) -> io::Result<(StdioSession, EventStreams)> {
        let (operation, requested_task_views) = session_create_op(&self.ready, session_config);
        let reply = block_on_client(self.client.request(operation, STDIO_REQUEST_TIMEOUT))
            .map_err(client_io_error)?;
        if reply.reply != nxa_core::CommandReply::Accepted {
            return Err(io::Error::other("stdio backend rejected session creation"));
        }
        let session = reply
            .result
            .as_ref()
            .and_then(|result| result.get("session"))
            .and_then(serde_json::Value::as_str)
            .and_then(|raw| SessionId::new(raw).ok())
            .ok_or_else(|| io::Error::other("stdio backend returned an invalid session"))?;
        let notice = helpers_notice(&self.ready, reply.result.as_ref());
        #[cfg(feature = "session-tasks-internal")]
        let task_views = negotiated_task_views(requested_task_views, reply.result.as_ref());
        #[cfg(not(feature = "session-tasks-internal"))]
        let task_views = {
            let _ = requested_task_views;
            false
        };
        self.session_handle(session, session_config, notice, task_views)
    }
    pub(super) async fn restore_session(
        &self,
        target: &SessionId,
        session_config: &SessionConfig,
    ) -> io::Result<(BackendSession, EventStreams, SessionId, CommandResponse)> {
        let reply = self
            .client
            .request(
                Op::HistoryRestore {
                    target: target.clone(),
                },
                STDIO_REQUEST_TIMEOUT,
            )
            .await
            .map_err(client_io_error)?;
        if reply.reply != nxa_core::CommandReply::Accepted {
            let detail = reply
                .error
                .as_ref()
                .and_then(|error| error.message.as_deref())
                .unwrap_or("session restore was rejected");
            return Err(io::Error::other(detail.to_owned()));
        }
        let result = reply
            .result
            .as_ref()
            .ok_or_else(|| io::Error::other("stdio backend returned no restore result"))?;
        let (adopted, response) = decode_restore_result(result)
            .ok_or_else(|| io::Error::other("stdio backend returned invalid restored history"))?;
        let (session, streams) =
            self.session_handle(adopted.clone(), session_config, None, false)?;
        Ok((BackendSession::Stdio(session), streams, adopted, response))
    }
    pub(super) fn session_handle(
        &self,
        session: SessionId,
        session_config: &SessionConfig,
        initial_notice: Option<String>,
        task_views: bool,
    ) -> io::Result<(StdioSession, EventStreams)> {
        #[cfg(not(feature = "session-tasks-internal"))]
        let _ = task_views;
        let receiver = self.client.register_session(session.clone());
        let (data, data_rx) = mpsc::channel(DATA_CAPACITY);
        let (control, control_rx) = mpsc::channel(CONTROL_CAPACITY);
        let notice = Arc::new(Mutex::new(initial_notice));
        let forward_notice = Arc::clone(&notice);
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|_| io::Error::other("stdio backend requires an active Tokio runtime"))?;
        handle.spawn(forward_events(receiver, data, control, forward_notice));
        let selection = selection_from_config(session_config);
        Ok((
            StdioSession {
                client: Some(Arc::clone(&self.client)),
                session,
                selection,
                notice,
                submit_model: self.ready.supports("submit-model"),
                supports_steer: self.ready.supports(STEER_CAPABILITY),
                diagnostics: session_config.diagnostics.clone(),
                diagnostics_status: self
                    .ready
                    .supports("diagnostics")
                    .then(|| DiagnosticsClient::stdio(Arc::clone(&self.client))),
                diagnostics_reported: Arc::clone(&self.diagnostics_reported),
                #[cfg(feature = "session-tasks-internal")]
                task_views,
                #[cfg(all(test, feature = "in-process"))]
                close_recorder: None,
            },
            EventStreams {
                data: data_rx,
                control: control_rx,
            },
        ))
    }
}

impl StdioSession {
    pub(super) fn client(&self) -> &StdioClient {
        self.client
            .as_deref()
            .expect("live stdio session has a client")
    }
    pub(super) async fn handle(&self, command: Command) -> CommandResponse {
        let request = command.request().clone();
        let operation = match command {
            Command::Submit(command) => Op::Submit {
                command,
                skill: None,
                model: frozen_submit_model(&self.selection, self.submit_model),
            },
            Command::Cancel(command) => Op::Cancel(command),
            Command::Approve(command) => Op::Approve(command),
            Command::ApproveSessionDirectory(command) => Op::ApproveSessionDirectory(command),
            Command::Deny(command) => Op::Deny(command),
            Command::GetSnapshot(command) => Op::Snapshot(command),
            Command::ListSessions(command) => {
                let mut cursor = None;
                let mut entries = Vec::new();
                let mut titles = HashMap::new();
                loop {
                    let operation = Op::HistoryList {
                        command: command.clone(),
                        cursor: cursor.clone(),
                    };
                    let reply = match self
                        .client()
                        .request(operation, STDIO_REQUEST_TIMEOUT)
                        .await
                    {
                        Ok(reply) => reply,
                        Err(error) => return error_response(request, &error),
                    };
                    let next = reply
                        .result
                        .as_ref()
                        .and_then(|v| v.get("cursor"))
                        .and_then(|v| v.as_str())
                        .map(str::to_owned);
                    let decoded = reply_to_response(request.clone(), reply);
                    if !decoded.has_sessions() || (cursor.is_none() && next.is_none()) {
                        return decoded;
                    }
                    entries.extend_from_slice(decoded.sessions());
                    titles.extend(
                        decoded
                            .session_titles()
                            .iter()
                            .map(|(id, title)| (id.clone(), title.clone())),
                    );
                    if next.is_none() {
                        return decoded.with_sessions(entries).with_session_titles(titles);
                    }
                    if cursor == next {
                        return CommandResponse::new(
                            request,
                            nxa_core::CommandReply::Rejected,
                            None,
                        )
                        .with_error(history_backend_error());
                    }
                    cursor = next;
                }
            }
            Command::RestoreSession(command) => Op::HistoryRestore {
                target: command.session,
            },
        };
        match self
            .client()
            .request(operation, STDIO_REQUEST_TIMEOUT)
            .await
        {
            Ok(reply) => reply_to_response(request, reply),
            Err(error) => error_response(request, &error),
        }
    }
    pub(super) async fn submit_with_skill(
        &self,
        command: SubmitCommand,
        skill: &SkillId,
    ) -> CommandResponse {
        let request = command.request.clone();
        match self
            .client()
            .request(
                Op::Submit {
                    command,
                    skill: Some(skill.to_string()),
                    model: frozen_submit_model(&self.selection, self.submit_model),
                },
                STDIO_REQUEST_TIMEOUT,
            )
            .await
        {
            Ok(reply) => reply_to_response(request, reply),
            Err(error) => error_response(request, &error),
        }
    }
    pub(super) async fn steer(
        &self,
        run: &RunId,
        request: nxa_core::RequestId,
        text: &str,
    ) -> Result<(), &'static str> {
        if !self.supports_steer {
            return Err(STEER_UNSUPPORTED);
        }
        if text.is_empty() || text.len() > nxa_core::commands::MAX_INPUT_BYTES {
            return Err("steering input is invalid");
        }
        let reply = self
            .client()
            .request(
                Op::Steer {
                    session: self.session.clone(),
                    run: run.clone(),
                    request,
                    text: text.to_owned(),
                },
                STDIO_REQUEST_TIMEOUT,
            )
            .await
            .map_err(steer_client_error)?;
        if reply.reply == nxa_core::CommandReply::Accepted && reply.error.is_none() {
            Ok(())
        } else {
            Err(steer_reply_error(&reply))
        }
    }
    pub(super) async fn get_snapshot(
        &self,
        command: GetSnapshotCommand,
    ) -> (CommandResponse, Option<Snapshot>) {
        let request = command.request.clone();
        match self
            .client()
            .request(Op::Snapshot(command), STDIO_REQUEST_TIMEOUT)
            .await
        {
            Ok(reply) => {
                let snapshot = reply
                    .result
                    .as_ref()
                    .and_then(|result| decode_snapshot(result).ok());
                (reply_to_response(request, reply), snapshot)
            }
            Err(error) => (error_response(request, &error), None),
        }
    }
    /// Best-effort release when a slot is dropped. A failed close is written
    /// to the diagnostics sink and never becomes a run failure.
    pub(super) fn close(&self) {
        #[cfg(all(test, feature = "in-process"))]
        if let Some(recorder) = &self.close_recorder {
            recorder
                .lock()
                .expect("close recorder lockable")
                .push(self.session.clone());
            return;
        }
        let Some(client) = self.client.as_deref() else {
            return;
        };
        let reply = block_on_client(client.request(
            Op::SessionClose {
                session: self.session.clone(),
            },
            STDIO_CLOSE_TIMEOUT,
        ));
        let failure = match reply {
            Ok(reply) if reply.reply == nxa_core::CommandReply::Accepted => return,
            Ok(reply) => format!("close was not accepted ({:?})", reply.reply),
            Err(error) => error.to_string(),
        };
        self.log_close_failure(&failure);
    }
    pub(super) fn log_close_failure(&self, failure: &str) {
        if let Some(diagnostics) = &self.diagnostics {
            let mut log = diagnostics.clone();
            let _ = writeln!(
                log,
                "nxa-tui: stdio session.close failed for {}: {failure}",
                self.session.as_str()
            );
        }
    }
    pub(super) async fn report_diagnostics_failure(&self) -> bool {
        let Some(diagnostics) = &self.diagnostics_status else {
            return false;
        };
        if diagnostics.write_failed().await != Some(true) {
            return false;
        }
        !self.diagnostics_reported.swap(true, Ordering::SeqCst)
    }
    #[cfg(feature = "session-tasks-internal")]
    pub(super) fn task_client(&self) -> Option<TaskClient> {
        if !self.task_views {
            return None;
        }
        let client = self.client.as_ref()?;
        Some(TaskClient {
            client: Arc::clone(client),
            session: self.session.clone(),
        })
    }
    #[cfg(all(test, feature = "in-process"))]
    pub(crate) fn for_close_test(session: SessionId, recorder: Arc<Mutex<Vec<SessionId>>>) -> Self {
        Self {
            client: None,
            session,
            selection: RunSelection::demo(),
            notice: Arc::new(Mutex::new(None)),
            submit_model: false,
            supports_steer: false,
            diagnostics: None,
            diagnostics_status: None,
            diagnostics_reported: Arc::new(AtomicBool::new(false)),
            #[cfg(feature = "session-tasks-internal")]
            task_views: false,
            close_recorder: Some(recorder),
        }
    }
    #[cfg(all(test, feature = "in-process"))]
    pub(crate) fn for_diagnostics_test(statuses: Vec<bool>) -> Self {
        Self {
            client: None,
            session: SessionId::new("sess-diagnostics").expect("test session id is valid"),
            selection: RunSelection::demo(),
            notice: Arc::new(Mutex::new(None)),
            submit_model: false,
            supports_steer: false,
            diagnostics: None,
            diagnostics_status: Some(DiagnosticsClient::test(statuses)),
            diagnostics_reported: Arc::new(AtomicBool::new(false)),
            #[cfg(feature = "session-tasks-internal")]
            task_views: false,
            close_recorder: None,
        }
    }
}

#[cfg(feature = "session-tasks-internal")]
impl TaskClient {
    /// Sends one `task.inspect` request for this client's session.
    ///
    /// Supported actions are `list`, `stop`, and `output`. The child returns
    /// the array, snapshot, or output page directly in `reply.result`; this
    /// method validates that untrusted value before handing it to the UI.
    pub(crate) async fn inspect(
        &self,
        action: &str,
        task_id: Option<&str>,
        stream: Option<&str>,
        offset: u64,
    ) -> Result<serde_json::Value, &'static str> {
        validate_task_request(action, task_id, stream, offset)?;
        let op = task_inspect_op(&self.session, action, task_id, stream, offset);
        let reply = self
            .client
            .request(op, TASK_INSPECT_TIMEOUT)
            .await
            .map_err(task_client_error)?;
        finish_task_reply(action, reply)
    }
}

impl InProcessBackend {
    #[cfg(feature = "in-process")]
    pub(crate) fn new(
        template: SessionConfig,
        store: Option<nxa_tui_local::SessionStoreHandle>,
    ) -> Self {
        Self::InProcess(nxa_tui_local::InProcessProcess::new(template, store))
    }
    /// Builds an empty placeholder while the real backend is being shut down.
    pub(crate) fn shutdown_placeholder(template: SessionConfig) -> Self {
        #[cfg(feature = "in-process")]
        {
            Self::InProcess(nxa_tui_local::InProcessProcess::new(template, None))
        }
        #[cfg(not(feature = "in-process"))]
        {
            Self::Empty(template)
        }
    }
    pub(crate) fn stdio(
        client: Arc<StdioClient>,
        ready: ReadyInfo,
        template: SessionConfig,
    ) -> Self {
        Self::Stdio(StdioProcess {
            client,
            ready: Arc::new(ready),
            template,
            diagnostics_reported: Arc::new(AtomicBool::new(false)),
        })
    }
    pub(crate) fn template(&self) -> &SessionConfig {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(process) => process.template(),
            Self::Stdio(process) => &process.template,
            Self::Empty(template) => template,
        }
    }
    pub(crate) fn with_template(&self, template: SessionConfig) -> Self {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(process) => Self::InProcess(process.with_template(template)),
            Self::Stdio(process) => Self::Stdio(StdioProcess {
                client: Arc::clone(&process.client),
                ready: Arc::clone(&process.ready),
                template,
                diagnostics_reported: Arc::clone(&process.diagnostics_reported),
            }),
            Self::Empty(_) => Self::Empty(template),
        }
    }
    pub(crate) fn has_store(&self) -> bool {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(process) => process.has_store(),
            Self::Stdio(process) => process.ready.supports("history"),
            Self::Empty(_) => false,
        }
    }
    pub(crate) fn is_stdio(&self) -> bool {
        matches!(self, Self::Stdio(_))
    }
    /// True when the stdio child advertises per-run model selection.
    pub(crate) fn supports_submit_model(&self) -> bool {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => false,
            Self::Stdio(process) => process.ready.supports("submit-model"),
            Self::Empty(_) => false,
        }
    }
    /// Child-backed Skills catalog, when the child advertises
    /// `skills-catalog`. Older children keep the local lookup behavior.
    pub(crate) fn skills_catalog_client(&self) -> Option<CatalogClient> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => None,
            Self::Stdio(process) if process.ready.supports("skills-catalog") => {
                Some(CatalogClient::stdio(Arc::clone(&process.client)))
            }
            Self::Stdio(_) | Self::Empty(_) => None,
        }
    }
    /// Child-backed project completion, when the child advertises
    /// `project-complete`. Older children keep the local lookup behavior.
    pub(crate) fn project_complete_client(&self) -> Option<CatalogClient> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => None,
            Self::Stdio(process) if process.ready.supports("project-complete") => {
                Some(CatalogClient::stdio(Arc::clone(&process.client)))
            }
            Self::Stdio(_) | Self::Empty(_) => None,
        }
    }
    /// Child-owned configuration channel, when the child advertises it. The
    /// in-process backend and older children keep the local document path.
    pub(crate) fn config_client(&self) -> Option<ConfigClient> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => None,
            Self::Stdio(process) if process.ready.supports("config") => {
                Some(ConfigClient::stdio(Arc::clone(&process.client)))
            }
            Self::Stdio(_) | Self::Empty(_) => None,
        }
    }
    /// Workspace binding reported by the child. `None` for the in-process
    /// backend and for older children that omit `ready.workspace`.
    pub(crate) fn reported_workspace_root(&self) -> Option<Option<String>> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => None,
            Self::Stdio(process) => process
                .ready
                .workspace
                .as_ref()
                .map(|workspace| workspace.root.clone()),
            Self::Empty(_) => None,
        }
    }
    /// Resolved execution report for display. `None` means a paired child
    /// omitted the report/capability and the mode must be treated as unknown.
    pub(crate) fn reported_execution_report(&self) -> Option<ExecutionReport> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(process) => Some(session_execution_report(process.template())),
            Self::Stdio(process) => ready_execution_report(&process.ready),
            Self::Empty(template) => Some(session_execution_report(template)),
        }
    }
    /// True when restore can create a live session through this backend.
    /// Older children without `ready.workspace` keep the unavailable notice.
    pub(crate) fn supports_stdio_restore(&self) -> bool {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => true,
            Self::Stdio(process) => ready_supports_restore(&process.ready),
            Self::Empty(_) => false,
        }
    }
    /// Restores one saved session through the child. The child creates a live
    /// session with the saved identity and returns its bounded history.
    pub(crate) async fn restore_stdio_session(
        &self,
        target: &SessionId,
        session_config: &SessionConfig,
    ) -> io::Result<(BackendSession, EventStreams, SessionId, CommandResponse)> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "in-process restore uses its own runtime",
            )),
            Self::Stdio(process) => process.restore_session(target, session_config).await,
            Self::Empty(_) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "in-process restore is unavailable in this build",
            )),
        }
    }
    pub(crate) fn create_session(
        &self,
        session_config: &SessionConfig,
    ) -> io::Result<(BackendSession, EventStreams)> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(process) => {
                let (session, streams) = process.create_session(session_config)?;
                Ok((BackendSession::InProcess(session), streams))
            }
            Self::Stdio(process) => {
                let (session, streams) = process.create_session(session_config)?;
                Ok((BackendSession::Stdio(session), streams))
            }
            Self::Empty(_) => Err(io::Error::other(
                "the in-process backend is unavailable in this build; launch with --backend stdio",
            )),
        }
    }
    pub(crate) fn delete_session(&self, session: &SessionId) -> Result<(), AgentError> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(process) => process.delete_session(session),
            Self::Stdio(process) => {
                let reply = block_on_client(process.client.request(
                    Op::HistoryDelete {
                        target: session.clone(),
                    },
                    STDIO_REQUEST_TIMEOUT,
                ))
                .map_err(|error| client_agent_error(&error))?;
                accepted_or_history_error(&reply)
            }
            Self::Empty(_) => Err(history_backend_error()),
        }
    }
    pub(crate) async fn delete_session_async(&self, session: &SessionId) -> Result<(), AgentError> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(process) => process.delete_session(session),
            Self::Stdio(process) => {
                let reply = process
                    .client
                    .request(
                        Op::HistoryDelete {
                            target: session.clone(),
                        },
                        STDIO_REQUEST_TIMEOUT,
                    )
                    .await
                    .map_err(|error| client_agent_error(&error))?;
                accepted_or_history_error(&reply)
            }
            Self::Empty(_) => Err(history_backend_error()),
        }
    }
    /// Closes the child after quit reconciliation. In-process backends do
    /// nothing (their runtime handles are dropped with the slots).
    pub(crate) fn shutdown(self, timeout: Duration) {
        if let Self::Stdio(process) = self {
            let _ = process.client.shutdown_shared(timeout);
        }
    }
}
