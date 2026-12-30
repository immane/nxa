//! Stdio backend implementation and the client-facing backend dispatcher.
//!
//! The in-process implementation lives in `nxa-tui-local` and is linked only
//! through the default `in-process` feature. This module keeps the stdio
//! transport and the enum dispatch the presentation layer programs against.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nxa_config::PermissionMode;
use nxa_core::{
    AgentError, Command, CommandResponse, ErrorCategory, GetSnapshotCommand, RetryGuidance,
    RunEvent, RunId, SessionId, SkillId, Snapshot, SubmitCommand,
};
use nxa_frontend::{
    CONTROL_CAPACITY, DATA_CAPACITY, EventStreams, ExecutionMode, SessionConfig, is_control_payload,
};
pub(crate) use nxa_frontend::{LiveSelection, RunSelection};
#[cfg(all(test, feature = "in-process"))]
pub(crate) use nxa_frontend::{take_selection_for_run, wiring_notice};
use nxa_wire::{
    ConfigSnapshot, ExecutionReport, Op, ReadyInfo, Reply, StdioClient, decode_command_response,
    decode_snapshot,
};
use tokio::sync::mpsc;

#[cfg(all(test, feature = "in-process"))]
pub(crate) use nxa_tui_local::demo_session;

/// Bounded wait for one backend command.
const STDIO_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Best-effort bound for the session close sent when a slot is dropped.
const STDIO_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// Capability advertised by children that accept live-run steering.
const STEER_CAPABILITY: &str = "steer-v1";
const STEER_UNSUPPORTED: &str =
    "steering requires a paired nxa-headless with the steer-v1 capability";
/// Additive child capability carrying the resolved execution report.
pub(crate) const EXECUTION_REPORT_CAPABILITY: &str = "execution-report-v1";

/// Why a stdio configuration operation did not apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfigOpFailureKind {
    /// The child applied the change in memory but could not save it.
    SaveFailed,
    /// The child refused the request, for example for an unknown model.
    Rejected,
    /// The request never produced a usable reply.
    Transport,
}

/// Refused configuration operation with the latest safe snapshot when one
/// was available.
#[derive(Debug, Clone)]
pub(crate) struct ConfigOpFailure {
    pub(crate) kind: ConfigOpFailureKind,
    pub(crate) snapshot: Option<Box<ConfigSnapshot>>,
}

impl ConfigOpFailure {
    fn transport() -> Self {
        Self {
            kind: ConfigOpFailureKind::Transport,
            snapshot: None,
        }
    }
}

/// Child-backed configuration channel used only by `--backend stdio`.
#[derive(Clone)]
pub(crate) struct ConfigClient {
    inner: Arc<ConfigClientInner>,
}

enum ConfigClientInner {
    Stdio(Arc<StdioClient>),
    #[cfg(all(test, feature = "in-process"))]
    Test(Arc<TestConfigClient>),
}

impl ConfigClient {
    pub(crate) fn stdio(client: Arc<StdioClient>) -> Self {
        Self {
            inner: Arc::new(ConfigClientInner::Stdio(client)),
        }
    }

    pub(crate) fn get(&self) -> Result<ConfigSnapshot, ConfigOpFailure> {
        Self::finish(self.request(Op::ConfigGet)?)
    }

    pub(crate) fn reload(&self) -> Result<ConfigSnapshot, ConfigOpFailure> {
        Self::finish(self.request(Op::ConfigReload)?)
    }

    pub(crate) fn record_use(&self, model: &str) -> Result<ConfigSnapshot, ConfigOpFailure> {
        Self::finish(self.request(Op::ConfigRecordUse {
            model: model.to_owned(),
        })?)
    }

    pub(crate) fn set_show_reasoning(&self, show: bool) -> Result<ConfigSnapshot, ConfigOpFailure> {
        Self::finish(self.request(Op::ConfigSetShowReasoning { show })?)
    }

    fn request(&self, op: Op) -> Result<Reply, ConfigOpFailure> {
        match &*self.inner {
            ConfigClientInner::Stdio(client) => {
                block_on_client(client.request(op, STDIO_REQUEST_TIMEOUT))
                    .map_err(|_| ConfigOpFailure::transport())
            }
            #[cfg(all(test, feature = "in-process"))]
            ConfigClientInner::Test(test) => Ok(test.handle(&op)),
        }
    }

    fn finish(reply: Reply) -> Result<ConfigSnapshot, ConfigOpFailure> {
        let snapshot = reply
            .result
            .as_ref()
            .and_then(|result| nxa_wire::decode_config_snapshot(result).ok());
        if reply.reply == nxa_core::CommandReply::Accepted {
            snapshot.ok_or(ConfigOpFailure {
                kind: ConfigOpFailureKind::Rejected,
                snapshot: None,
            })
        } else {
            let kind = if reply
                .error
                .as_ref()
                .is_some_and(|error| error.code == "config-save-failed")
            {
                ConfigOpFailureKind::SaveFailed
            } else {
                ConfigOpFailureKind::Rejected
            };
            Err(ConfigOpFailure {
                kind,
                snapshot: snapshot.map(Box::new),
            })
        }
    }
}

/// Deterministic in-memory child substitute for TUI unit tests.
#[cfg(all(test, feature = "in-process"))]
#[derive(Default)]
pub(crate) struct TestConfigClient {
    calls: Mutex<Vec<String>>,
    snapshot: Mutex<Option<ConfigSnapshot>>,
    fail_save: Mutex<bool>,
}

#[cfg(all(test, feature = "in-process"))]
impl TestConfigClient {
    pub(crate) fn new(snapshot: ConfigSnapshot) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            snapshot: Mutex::new(Some(snapshot)),
            fail_save: Mutex::new(false),
        }
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .expect("test config calls lockable")
            .clone()
    }

    pub(crate) fn fail_next_save(&self) {
        *self.fail_save.lock().expect("test config failure lockable") = true;
    }

    fn handle(&self, op: &Op) -> Reply {
        let name = match op {
            Op::ConfigGet => "config.get",
            Op::ConfigRecordUse { .. } => "config.record-use",
            Op::ConfigSetShowReasoning { .. } => "config.set-show-reasoning",
            _ => "unexpected",
        };
        self.calls
            .lock()
            .expect("test config calls lockable")
            .push(name.to_owned());
        let snapshot = self
            .snapshot
            .lock()
            .expect("test config snapshot lockable")
            .clone();
        let result = snapshot.as_ref().map(nxa_wire::encode_config_snapshot);
        let fail_save =
            std::mem::take(&mut *self.fail_save.lock().expect("test config failure lockable"));
        if fail_save {
            return Reply {
                reply: nxa_core::CommandReply::Rejected,
                error: Some(nxa_wire::WireError {
                    category: nxa_core::ErrorCategory::StorageFailure,
                    code: "config-save-failed".to_owned(),
                    message: Some("configuration could not be saved".to_owned()),
                    retry: nxa_core::RetryGuidance::DoNotRetry,
                }),
                result,
            };
        }
        if matches!(op, Op::ConfigRecordUse { model } if model == "unknown") {
            return Reply {
                reply: nxa_core::CommandReply::Rejected,
                error: Some(nxa_wire::WireError {
                    category: nxa_core::ErrorCategory::InvalidInput,
                    code: "unknown-model".to_owned(),
                    message: Some("selected model is unknown".to_owned()),
                    retry: nxa_core::RetryGuidance::DoNotRetry,
                }),
                result,
            };
        }
        Reply {
            reply: nxa_core::CommandReply::Accepted,
            error: None,
            result,
        }
    }
}

#[cfg(all(test, feature = "in-process"))]
impl ConfigClient {
    pub(crate) fn test(snapshot: ConfigSnapshot) -> (Self, Arc<TestConfigClient>) {
        let test = Arc::new(TestConfigClient::new(snapshot));
        (
            Self {
                inner: Arc::new(ConfigClientInner::Test(Arc::clone(&test))),
            },
            test,
        )
    }
}

/// Child-backed runtime diagnostics status, used only by `--backend stdio`.
#[derive(Clone)]
pub(crate) struct DiagnosticsClient {
    inner: Arc<DiagnosticsClientInner>,
}

enum DiagnosticsClientInner {
    Stdio(Arc<StdioClient>),
    #[cfg(all(test, feature = "in-process"))]
    Test(Arc<TestDiagnosticsClient>),
}

impl DiagnosticsClient {
    fn stdio(client: Arc<StdioClient>) -> Self {
        Self {
            inner: Arc::new(DiagnosticsClientInner::Stdio(client)),
        }
    }

    async fn write_failed(&self) -> Option<bool> {
        match &*self.inner {
            DiagnosticsClientInner::Stdio(client) => {
                let reply = client
                    .request(Op::DiagnosticsStatus, STDIO_REQUEST_TIMEOUT)
                    .await
                    .ok()?;
                if reply.reply != nxa_core::CommandReply::Accepted {
                    return None;
                }
                reply
                    .result
                    .as_ref()
                    .and_then(|result| result.get("write_failed"))
                    .and_then(serde_json::Value::as_bool)
            }
            #[cfg(all(test, feature = "in-process"))]
            DiagnosticsClientInner::Test(test) => test.next(),
        }
    }

    #[cfg(all(test, feature = "in-process"))]
    fn test(statuses: Vec<bool>) -> Self {
        Self {
            inner: Arc::new(DiagnosticsClientInner::Test(Arc::new(
                TestDiagnosticsClient::new(statuses),
            ))),
        }
    }
}

#[cfg(all(test, feature = "in-process"))]
#[derive(Default)]
pub(crate) struct TestDiagnosticsClient {
    statuses: Mutex<std::collections::VecDeque<bool>>,
}

#[cfg(all(test, feature = "in-process"))]
impl TestDiagnosticsClient {
    fn new(statuses: Vec<bool>) -> Self {
        Self {
            statuses: Mutex::new(statuses.into()),
        }
    }

    fn next(&self) -> Option<bool> {
        self.statuses
            .lock()
            .expect("test diagnostics statuses lockable")
            .pop_front()
    }
}

/// Failure to produce one Skills catalog result through a stdio child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CatalogOpFailure {
    /// The identity is not a valid source-qualified Skill ID.
    InvalidSkill,
    /// The identity is valid but the Skill is missing or unavailable.
    UnknownSkill,
    /// The child rejected the request or the transport failed.
    Unavailable,
}

/// Child-backed Skills and project-completion channel used only by
/// `--backend stdio`. The in-process TUI keeps calling the shared local
/// functions directly.
#[derive(Clone)]
pub(crate) struct CatalogClient {
    inner: Arc<CatalogClientInner>,
}

enum CatalogClientInner {
    Stdio(Arc<StdioClient>),
    #[cfg(all(test, feature = "in-process"))]
    Test(Arc<TestCatalogClient>),
}

impl CatalogClient {
    pub(crate) fn stdio(client: Arc<StdioClient>) -> Self {
        Self {
            inner: Arc::new(CatalogClientInner::Stdio(client)),
        }
    }

    /// Fetches the child's Skill list through `skills.list`.
    pub(crate) fn skill_list(&self) -> Result<nxa_wire::SkillList, CatalogOpFailure> {
        Self::finish(self.request(Op::SkillsList)?)
    }

    /// Fetches one Skill preview through `skills.preview`.
    pub(crate) fn skill_preview(
        &self,
        skill: &str,
    ) -> Result<nxa_wire::SkillPreview, CatalogOpFailure> {
        let reply = self.request(Op::SkillsPreview {
            skill: skill.to_owned(),
        })?;
        if reply.reply != nxa_core::CommandReply::Accepted {
            return Err(
                match reply.error.as_ref().map(|error| error.code.as_str()) {
                    Some("invalid-skill") => CatalogOpFailure::InvalidSkill,
                    Some("unknown-skill") => CatalogOpFailure::UnknownSkill,
                    _ => CatalogOpFailure::Unavailable,
                },
            );
        }
        reply
            .result
            .as_ref()
            .and_then(|result| nxa_wire::decode_skill_preview(result).ok())
            .ok_or(CatalogOpFailure::Unavailable)
    }

    /// Requests one bounded `@path` completion from the child. The caller
    /// drops a reply that belongs to an older prefix.
    pub(crate) async fn complete_paths(
        &self,
        prefix: &str,
        limit: usize,
    ) -> Result<nxa_wire::ProjectCompletion, CatalogOpFailure> {
        match &*self.inner {
            CatalogClientInner::Stdio(client) => {
                let reply = client
                    .request(
                        Op::ProjectComplete {
                            prefix: prefix.to_owned(),
                            limit,
                        },
                        STDIO_REQUEST_TIMEOUT,
                    )
                    .await
                    .map_err(|_| CatalogOpFailure::Unavailable)?;
                Self::finish_completion(reply)
            }
            #[cfg(all(test, feature = "in-process"))]
            CatalogClientInner::Test(test) => Ok(test.complete(prefix, limit)),
        }
    }

    fn request(&self, op: Op) -> Result<Reply, CatalogOpFailure> {
        match &*self.inner {
            CatalogClientInner::Stdio(client) => {
                block_on_client(client.request(op, STDIO_REQUEST_TIMEOUT))
                    .map_err(|_| CatalogOpFailure::Unavailable)
            }
            #[cfg(all(test, feature = "in-process"))]
            CatalogClientInner::Test(test) => Ok(test.handle(&op)),
        }
    }

    fn finish(reply: Reply) -> Result<nxa_wire::SkillList, CatalogOpFailure> {
        if reply.reply != nxa_core::CommandReply::Accepted {
            return Err(CatalogOpFailure::Unavailable);
        }
        reply
            .result
            .as_ref()
            .and_then(|result| nxa_wire::decode_skill_list(result).ok())
            .ok_or(CatalogOpFailure::Unavailable)
    }

    fn finish_completion(reply: Reply) -> Result<nxa_wire::ProjectCompletion, CatalogOpFailure> {
        if reply.reply != nxa_core::CommandReply::Accepted {
            return Err(CatalogOpFailure::Unavailable);
        }
        reply
            .result
            .as_ref()
            .and_then(|result| nxa_wire::decode_project_completion(result).ok())
            .ok_or(CatalogOpFailure::Unavailable)
    }
}

/// Deterministic in-memory catalog child substitute for TUI unit tests.
#[cfg(all(test, feature = "in-process"))]
pub(crate) struct TestCatalogClient {
    calls: Mutex<Vec<String>>,
    list: Mutex<nxa_wire::SkillList>,
    preview: Mutex<Option<nxa_wire::SkillPreview>>,
    completion: Mutex<nxa_wire::ProjectCompletion>,
}

#[cfg(all(test, feature = "in-process"))]
impl TestCatalogClient {
    pub(crate) fn new(
        list: nxa_wire::SkillList,
        preview: Option<nxa_wire::SkillPreview>,
        completion: nxa_wire::ProjectCompletion,
    ) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            list: Mutex::new(list),
            preview: Mutex::new(preview),
            completion: Mutex::new(completion),
        }
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .expect("test catalog calls lockable")
            .clone()
    }

    fn complete(&self, _prefix: &str, _limit: usize) -> nxa_wire::ProjectCompletion {
        self.calls
            .lock()
            .expect("test catalog calls lockable")
            .push("project.complete".to_owned());
        self.completion
            .lock()
            .expect("test catalog completion lockable")
            .clone()
    }

    fn handle(&self, op: &Op) -> Reply {
        let name = match op {
            Op::SkillsList => "skills.list",
            Op::SkillsPreview { .. } => "skills.preview",
            Op::ProjectComplete { .. } => "project.complete",
            _ => "unexpected",
        };
        self.calls
            .lock()
            .expect("test catalog calls lockable")
            .push(name.to_owned());
        let (reply, error, result) = match op {
            Op::SkillsList => (
                nxa_core::CommandReply::Accepted,
                None,
                Some(nxa_wire::encode_skill_list(
                    &self.list.lock().expect("test catalog list lockable"),
                )),
            ),
            Op::SkillsPreview { skill } => {
                if skill == "invalid" {
                    (
                        nxa_core::CommandReply::Rejected,
                        Some(nxa_wire::WireError {
                            category: nxa_core::ErrorCategory::InvalidInput,
                            code: "invalid-skill".to_owned(),
                            message: Some("skill identity is invalid".to_owned()),
                            retry: nxa_core::RetryGuidance::DoNotRetry,
                        }),
                        None,
                    )
                } else if skill == "missing" {
                    (
                        nxa_core::CommandReply::StaleOrUnknownTarget,
                        Some(nxa_wire::WireError {
                            category: nxa_core::ErrorCategory::InvalidInput,
                            code: "unknown-skill".to_owned(),
                            message: Some("skill is unavailable".to_owned()),
                            retry: nxa_core::RetryGuidance::DoNotRetry,
                        }),
                        None,
                    )
                } else {
                    let preview = self
                        .preview
                        .lock()
                        .expect("test catalog preview lockable")
                        .clone();
                    match preview {
                        Some(preview) => (
                            nxa_core::CommandReply::Accepted,
                            None,
                            Some(nxa_wire::encode_skill_preview(&preview)),
                        ),
                        None => (nxa_core::CommandReply::StaleOrUnknownTarget, None, None),
                    }
                }
            }
            Op::ProjectComplete { .. } => (
                nxa_core::CommandReply::Accepted,
                None,
                Some(nxa_wire::encode_project_completion(
                    &self
                        .completion
                        .lock()
                        .expect("test catalog completion lockable"),
                )),
            ),
            _ => (
                nxa_core::CommandReply::Rejected,
                Some(nxa_wire::WireError {
                    category: nxa_core::ErrorCategory::UnsupportedCapability,
                    code: "unsupported".to_owned(),
                    message: None,
                    retry: nxa_core::RetryGuidance::DoNotRetry,
                }),
                None,
            ),
        };
        Reply {
            reply,
            error,
            result,
        }
    }
}

#[cfg(all(test, feature = "in-process"))]
impl CatalogClient {
    pub(crate) fn test(
        list: nxa_wire::SkillList,
        preview: Option<nxa_wire::SkillPreview>,
        completion: nxa_wire::ProjectCompletion,
    ) -> (Self, Arc<TestCatalogClient>) {
        let test = Arc::new(TestCatalogClient::new(list, preview, completion));
        (
            Self {
                inner: Arc::new(CatalogClientInner::Test(Arc::clone(&test))),
            },
            test,
        )
    }
}

/// One slot's backend session. The in-process variant is compiled only when
/// the client links the local implementation; the stdio variant always exists.
#[derive(Clone)]
pub(crate) enum BackendSession {
    #[cfg(feature = "in-process")]
    InProcess(nxa_tui_local::InProcessSession),
    Stdio(StdioSession),
}

impl BackendSession {
    /// Test-only construction over an already assembled runtime.
    #[cfg(all(test, feature = "in-process"))]
    pub(crate) fn from_runtime(runtime: nxa_tui_local::Runtime) -> Self {
        Self::InProcess(nxa_tui_local::InProcessSession::from_runtime(runtime))
    }

    /// A child-issued session must be addressed by the ID in its reply.
    pub(crate) fn issued_id(&self) -> Option<&SessionId> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => None,
            Self::Stdio(session) => Some(&session.session),
        }
    }

    pub(crate) async fn handle(&self, command: Command) -> CommandResponse {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(session) => session.handle(command).await,
            Self::Stdio(session) => session.handle(command).await,
        }
    }

    pub(crate) async fn submit_with_skill(
        &self,
        command: SubmitCommand,
        skill: &nxa_core::SkillId,
        text: &str,
    ) -> CommandResponse {
        #[cfg(not(feature = "in-process"))]
        let _ = text;
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(session) => session.submit_with_skill(command, skill, text).await,
            Self::Stdio(session) => session.submit_with_skill(command, skill).await,
        }
    }

    /// Stages bounded user text for one live run. The in-process backend uses
    /// the shared runtime; a stdio child must advertise `steer-v1`.
    pub(crate) async fn steer(
        &self,
        run: &RunId,
        request: nxa_core::RequestId,
        text: &str,
    ) -> Result<(), &'static str> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(session) => session.steer(run, request, text).await,
            Self::Stdio(session) => session.steer(run, request, text).await,
        }
    }

    pub(crate) async fn get_snapshot(
        &self,
        command: GetSnapshotCommand,
    ) -> (CommandResponse, Option<Snapshot>) {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(session) => session.get_snapshot(command).await,
            Self::Stdio(session) => session.get_snapshot(command).await,
        }
    }

    pub(crate) fn selection(&self) -> RunSelection {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(session) => session.selection(),
            Self::Stdio(session) => session.selection.clone(),
        }
    }

    /// Best-effort close when a slot is dropped. In-process sessions drop
    /// their runtime; a stdio child is told to release the live session.
    pub(crate) fn close(&self) {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => {}
            Self::Stdio(session) => session.close(),
        }
    }

    /// Returns a static backend notice once, for the frontend transcript.
    pub(crate) fn take_backend_notice(&self) -> Option<String> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => None,
            Self::Stdio(session) => session
                .notice
                .lock()
                .expect("backend notice lockable")
                .take(),
        }
    }

    /// Queries a child's shared diagnostics sink and reports a write failure
    /// at most once per process. The in-process backend keeps its existing
    /// local diagnostics failure check.
    pub(crate) async fn report_diagnostics_failure(&self) -> bool {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => false,
            Self::Stdio(session) => session.report_diagnostics_failure().await,
        }
    }

    /// Task-view client bound to this live stdio session, when the child
    /// negotiated task views on a new local development session. Restored,
    /// in-process, and older-peer sessions return `None`.
    #[cfg(feature = "session-tasks-internal")]
    pub(crate) fn task_client(&self) -> Option<TaskClient> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(_) => None,
            Self::Stdio(session) => session.task_client(),
        }
    }
}

/// Process-level backend selector. The default variant is the in-process
/// composition; the stdio variant owns one child for the whole TUI process.
#[derive(Clone)]
pub(crate) enum InProcessBackend {
    #[cfg(feature = "in-process")]
    InProcess(nxa_tui_local::InProcessProcess),
    Stdio(StdioProcess),
    /// Placeholder used only when a build without the in-process feature
    /// replaces a backend during quit reconciliation.
    Empty(SessionConfig),
}

/// New children report `ready.workspace`; older ones cannot restore a
/// session into its saved identity.
pub(crate) fn ready_supports_restore(ready: &ReadyInfo) -> bool {
    ready.workspace.is_some()
}

/// Effective local permission mode represented by an already-resolved launch.
pub(crate) fn effective_permission_mode(config: &SessionConfig) -> Option<PermissionMode> {
    if config.execution != ExecutionMode::Local || config.tools_root.is_none() {
        return None;
    }
    Some(if config.strict_tools {
        PermissionMode::Strict
    } else {
        config
            .settings
            .permission_mode()
            .unwrap_or(PermissionMode::Development)
    })
}

/// Resolved execution report for an already-validated session configuration.
pub(crate) fn session_execution_report(config: &SessionConfig) -> ExecutionReport {
    match config.execution {
        ExecutionMode::Container => ExecutionReport::Container,
        ExecutionMode::Local if config.tools_root.is_none() => ExecutionReport::None,
        ExecutionMode::Local => {
            match effective_permission_mode(config).unwrap_or(PermissionMode::Development) {
                PermissionMode::Strict => ExecutionReport::Strict,
                PermissionMode::Development => ExecutionReport::Development,
                PermissionMode::Unrestricted => ExecutionReport::Unrestricted,
            }
        }
    }
}

/// Child-reported execution when the additive capability was negotiated.
/// Missing capability, workspace, or report means unknown.
pub(crate) fn ready_execution_report(ready: &ReadyInfo) -> Option<ExecutionReport> {
    ready
        .supports(EXECUTION_REPORT_CAPABILITY)
        .then(|| {
            ready
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.report)
        })
        .flatten()
}

/// Paired startup validation: always reject a known report that disagrees
/// with the locally resolved selection, and reject an unknown report when the
/// operator explicitly requested the mode/backend.
pub(crate) fn validate_ready_execution(
    config: &SessionConfig,
    explicit_execution: bool,
    ready: &ReadyInfo,
) -> Result<Option<ExecutionReport>, &'static str> {
    let expected = session_execution_report(config);
    let reported = ready_execution_report(ready);
    match reported {
        Some(actual) if actual == expected => Ok(Some(actual)),
        Some(_) => Err("stdio child execution report does not match the requested execution mode"),
        None if explicit_execution || config.settings.permission_mode().is_some() => {
            Err("stdio child execution report is unavailable for the requested execution mode")
        }
        None => Ok(None),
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

#[derive(Clone)]
pub(crate) struct StdioProcess {
    client: Arc<StdioClient>,
    ready: Arc<ReadyInfo>,
    template: SessionConfig,
    /// One child per process: report a shared sink failure at most once.
    diagnostics_reported: Arc<AtomicBool>,
}

const HELPERS_UNAVAILABLE_NOTICE: &str = "Helpers are unavailable in stdio mode";

/// Request explicit collection only for a live local project. Before model
/// selection the child must also advertise late registration and submit-model.
pub(crate) fn helpers_requested(ready: &ReadyInfo, session_config: &SessionConfig) -> bool {
    #[cfg(test)]
    if session_config.demo {
        return false;
    }
    if session_config.execution != ExecutionMode::Local || session_config.tools_root.is_none() {
        return false;
    }
    if session_config.active_model.is_some() {
        ready.supports("helpers")
    } else {
        ready.supports_late_helpers()
    }
}

/// The existing Helpers notice when the child did not enable them or does not
/// advertise the capability at all.
pub(crate) fn helpers_notice(
    ready: &ReadyInfo,
    result: Option<&serde_json::Value>,
) -> Option<String> {
    let enabled = result
        .and_then(|result| result.get("helpers"))
        .and_then(serde_json::Value::as_bool);
    if ready.supports("helpers") && enabled == Some(true) {
        None
    } else {
        Some(HELPERS_UNAVAILABLE_NOTICE.to_owned())
    }
}

/// Advertised child capability for session-scoped background task views.
#[cfg(feature = "session-tasks-internal")]
const TASK_VIEWS_CAPABILITY: &str = "task-views-v1";

/// A new session may request task views only on a local development workspace
/// whose child advertises `task-views-v1`. Restores and other backends never
/// acquire task-view authority.
#[cfg(feature = "session-tasks-internal")]
pub(crate) fn task_views_requested(ready: &ReadyInfo, session_config: &SessionConfig) -> bool {
    #[cfg(test)]
    if session_config.demo {
        return false;
    }
    ready.supports(TASK_VIEWS_CAPABILITY)
        && ready_execution_report(ready) == Some(ExecutionReport::Development)
        && session_config.execution == ExecutionMode::Local
        && session_config.tools_root.is_some()
        && !session_config.strict_tools
        && session_config
            .settings
            .permission_mode()
            .is_none_or(|mode| mode == PermissionMode::Development)
}

/// Picks the child create operation and whether that request may enable task
/// views. Older children and non-development sessions keep `SessionCreate`.
fn session_create_op(ready: &ReadyInfo, session_config: &SessionConfig) -> (Op, bool) {
    let model = session_config.active_model.clone();
    let helpers = helpers_requested(ready, session_config);
    #[cfg(feature = "session-tasks-internal")]
    if task_views_requested(ready, session_config) {
        return (
            Op::TaskSessionCreate {
                model,
                project_root: None,
                helpers,
            },
            true,
        );
    }
    (
        Op::SessionCreate {
            model,
            project_root: None,
            helpers,
        },
        false,
    )
}

/// Task views require a create request that negotiated them and a reply that
/// explicitly enables them with a JSON boolean `true`.
#[cfg(feature = "session-tasks-internal")]
fn negotiated_task_views(requested: bool, result: Option<&serde_json::Value>) -> bool {
    requested
        && result
            .and_then(|result| result.get("task_views"))
            .and_then(serde_json::Value::as_bool)
            == Some(true)
}

impl StdioProcess {
    fn create_session(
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

    async fn restore_session(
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

    fn session_handle(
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

#[derive(Clone)]
pub(crate) struct StdioSession {
    /// `None` only in unit tests that exercise close-on-drop without a child.
    client: Option<Arc<StdioClient>>,
    session: SessionId,
    selection: RunSelection,
    notice: Arc<Mutex<Option<String>>>,
    /// True when the child accepts a per-run `submit.model` field.
    submit_model: bool,
    /// True when the child advertised `steer-v1` at handshake.
    supports_steer: bool,
    diagnostics: Option<nxa_config::DiagnosticLog>,
    /// Child-backed `diagnostics.status`, when advertised.
    diagnostics_status: Option<DiagnosticsClient>,
    /// Shared with the process so one sink failure is reported once.
    diagnostics_reported: Arc<AtomicBool>,
    /// True only for a new local development session whose create reply
    /// explicitly enabled task views.
    #[cfg(feature = "session-tasks-internal")]
    task_views: bool,
    #[cfg(all(test, feature = "in-process"))]
    close_recorder: Option<Arc<Mutex<Vec<SessionId>>>>,
}

impl StdioSession {
    fn client(&self) -> &StdioClient {
        self.client
            .as_deref()
            .expect("live stdio session has a client")
    }

    async fn handle(&self, command: Command) -> CommandResponse {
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

    async fn submit_with_skill(&self, command: SubmitCommand, skill: &SkillId) -> CommandResponse {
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

    async fn steer(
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

    async fn get_snapshot(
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
    fn close(&self) {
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

    fn log_close_failure(&self, failure: &str) {
        if let Some(diagnostics) = &self.diagnostics {
            let mut log = diagnostics.clone();
            let _ = writeln!(
                log,
                "nxa-tui: stdio session.close failed for {}: {failure}",
                self.session.as_str()
            );
        }
    }

    async fn report_diagnostics_failure(&self) -> bool {
        let Some(diagnostics) = &self.diagnostics_status else {
            return false;
        };
        if diagnostics.write_failed().await != Some(true) {
            return false;
        }
        !self.diagnostics_reported.swap(true, Ordering::SeqCst)
    }

    #[cfg(feature = "session-tasks-internal")]
    fn task_client(&self) -> Option<TaskClient> {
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

/// Child-backed task inspection bound to one live stdio session.
#[cfg(feature = "session-tasks-internal")]
#[derive(Clone)]
pub(crate) struct TaskClient {
    client: Arc<StdioClient>,
    session: SessionId,
}

/// A UI-driven task poll is bounded like one browser poll rather than left to
/// wait indefinitely on a stalled child.
#[cfg(feature = "session-tasks-internal")]
const TASK_INSPECT_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(feature = "session-tasks-internal")]
const MAX_TASK_ID_BYTES: usize = 128;
#[cfg(feature = "session-tasks-internal")]
const MAX_TASK_STATUS_BYTES: usize = 64;
#[cfg(feature = "session-tasks-internal")]
const MAX_TASK_LIST_ENTRIES: usize = 256;
#[cfg(feature = "session-tasks-internal")]
const MAX_TASK_PAGE_TEXT_BYTES: usize = 64 * 1024;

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

#[cfg(feature = "session-tasks-internal")]
fn task_inspect_op(
    session: &SessionId,
    action: &str,
    task_id: Option<&str>,
    stream: Option<&str>,
    offset: u64,
) -> Op {
    Op::TaskInspect {
        session: session.clone(),
        action: action.to_owned(),
        task_id: task_id.map(str::to_owned),
        stream: stream.map(str::to_owned),
        offset,
    }
}

#[cfg(feature = "session-tasks-internal")]
fn task_client_error(error: nxa_wire::ClientError) -> &'static str {
    match error {
        nxa_wire::ClientError::Timeout => "task request timed out",
        nxa_wire::ClientError::UnsupportedVersion { .. } => "task views unavailable",
        nxa_wire::ClientError::BackendExited
        | nxa_wire::ClientError::Exited { .. }
        | nxa_wire::ClientError::Io(_) => "task backend unavailable",
        nxa_wire::ClientError::StartupFailed { .. } | nxa_wire::ClientError::Protocol(_) => {
            "task protocol error"
        }
    }
}

#[cfg(feature = "session-tasks-internal")]
fn task_id_is_valid(task_id: &str) -> bool {
    !task_id.is_empty()
        && task_id.len() <= MAX_TASK_ID_BYTES
        && !task_id.chars().any(char::is_control)
}

#[cfg(feature = "session-tasks-internal")]
fn validate_task_request(
    action: &str,
    task_id: Option<&str>,
    stream: Option<&str>,
    offset: u64,
) -> Result<(), &'static str> {
    match action {
        "list" => {
            if task_id.is_some() || stream.is_some() || offset != 0 {
                return Err("invalid task arguments");
            }
        }
        "stop" => {
            if !task_id.is_some_and(task_id_is_valid) || stream.is_some() || offset != 0 {
                return Err("invalid task arguments");
            }
        }
        "output" => {
            if !task_id.is_some_and(task_id_is_valid) {
                return Err("invalid task arguments");
            }
            if !matches!(stream, None | Some("stdout" | "stderr")) {
                return Err("invalid task arguments");
            }
        }
        _ => return Err("invalid task action"),
    }
    Ok(())
}

#[cfg(feature = "session-tasks-internal")]
fn finish_task_reply(action: &str, reply: Reply) -> Result<serde_json::Value, &'static str> {
    if reply.reply != nxa_core::CommandReply::Accepted {
        return Err("task request rejected");
    }
    if reply.error.is_some() {
        return Err("invalid task response");
    }
    let result = reply.result.ok_or("invalid task response")?;
    validate_task_result(action, &result)?;
    Ok(result)
}

#[cfg(feature = "session-tasks-internal")]
fn validate_task_result(action: &str, result: &serde_json::Value) -> Result<(), &'static str> {
    match action {
        "list" => validate_task_list(result),
        "stop" => validate_task_snapshot(result),
        "output" => validate_task_page(result),
        _ => Err("invalid task action"),
    }
}

#[cfg(feature = "session-tasks-internal")]
fn validate_task_list(result: &serde_json::Value) -> Result<(), &'static str> {
    let entries = result.as_array().ok_or("invalid task response")?;
    if entries.len() > MAX_TASK_LIST_ENTRIES {
        return Err("invalid task response");
    }
    for entry in entries {
        validate_task_snapshot(entry)?;
    }
    Ok(())
}

#[cfg(feature = "session-tasks-internal")]
fn validate_task_snapshot(snapshot: &serde_json::Value) -> Result<(), &'static str> {
    let object = snapshot.as_object().ok_or("invalid task response")?;
    if !object
        .get("task_id")
        .and_then(serde_json::Value::as_str)
        .is_some_and(task_id_is_valid)
    {
        return Err("invalid task response");
    }
    let status = object
        .get("status")
        .and_then(serde_json::Value::as_str)
        .ok_or("invalid task response")?;
    if status.is_empty()
        || status.len() > MAX_TASK_STATUS_BYTES
        || status.chars().any(char::is_control)
    {
        return Err("invalid task response");
    }
    for field in ["run", "call"] {
        if let Some(value) = object.get(field)
            && !value.as_str().is_some_and(|text| {
                !text.is_empty()
                    && text.len() <= MAX_TASK_ID_BYTES
                    && !text.chars().any(char::is_control)
            })
        {
            return Err("invalid task response");
        }
    }
    for field in ["exit_code", "signal"] {
        if let Some(value) = object.get(field)
            && !value.is_null()
            && value.as_u64().is_none()
        {
            return Err("invalid task response");
        }
    }
    Ok(())
}

#[cfg(feature = "session-tasks-internal")]
fn validate_task_page(page: &serde_json::Value) -> Result<(), &'static str> {
    let object = page.as_object().ok_or("invalid task response")?;
    let offset = object
        .get("offset")
        .and_then(serde_json::Value::as_u64)
        .ok_or("invalid task response")?;
    let next = object
        .get("next")
        .and_then(serde_json::Value::as_u64)
        .ok_or("invalid task response")?;
    let end = object
        .get("end")
        .and_then(serde_json::Value::as_u64)
        .ok_or("invalid task response")?;
    let discarded = object
        .get("discarded")
        .and_then(serde_json::Value::as_u64)
        .ok_or("invalid task response")?;
    let truncated = object
        .get("truncated")
        .and_then(serde_json::Value::as_bool)
        .ok_or("invalid task response")?;
    let text = object
        .get("text")
        .and_then(serde_json::Value::as_str)
        .ok_or("invalid task response")?;
    if discarded > offset
        || offset > next
        || next > end
        || (truncated && (discarded == 0 || offset != discarded))
        || text.len() > MAX_TASK_PAGE_TEXT_BYTES
    {
        return Err("invalid task response");
    }
    Ok(())
}

/// Decodes the `{session, restored}` result of a new-child `history.restore`.
/// `restored` is the in-process restore reply encoding, so both transports
/// build the transcript through the same decoder.
pub(crate) fn decode_restore_result(
    result: &serde_json::Value,
) -> Option<(SessionId, CommandResponse)> {
    let session = result
        .get("session")
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| SessionId::new(raw).ok())?;
    let response = decode_command_response(result.get("restored")?).ok()?;
    Some((session, response))
}

fn reply_to_response(request: nxa_core::RequestId, reply: Reply) -> CommandResponse {
    if let Some(result) = &reply.result
        && let Some(restored) = result.get("restored")
        && let Ok(decoded) = decode_command_response(restored)
    {
        return decoded;
    }
    if let Some(result) = &reply.result
        && result.get("request").is_some()
        && result.get("reply").is_some()
        && let Ok(decoded) = decode_command_response(result)
    {
        return decoded;
    }
    let run = reply
        .result
        .as_ref()
        .and_then(|result| result.get("run"))
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| RunId::new(raw).ok());
    let mut response = CommandResponse::new(request, reply.reply, run);
    if let Some(model) = reply
        .result
        .as_ref()
        .and_then(|result| result.get("model"))
        .and_then(serde_json::Value::as_str)
    {
        response = response.with_run_model(model.to_owned());
    }
    if let Some(error) = &reply.error
        && let Ok(agent) = error.to_agent_error()
    {
        response = response.with_error(agent);
    }
    response
}

fn error_response(request: nxa_core::RequestId, error: &nxa_wire::ClientError) -> CommandResponse {
    CommandResponse::new(request, nxa_core::CommandReply::Rejected, None)
        .with_error(client_agent_error(error))
}

fn client_agent_error(error: &nxa_wire::ClientError) -> AgentError {
    let (category, message) = match error {
        nxa_wire::ClientError::UnsupportedVersion { .. } => (
            ErrorCategory::UnsupportedCapability,
            "stdio backend does not support this operation",
        ),
        nxa_wire::ClientError::StartupFailed { .. } => {
            (ErrorCategory::Internal, "stdio backend startup failed")
        }
        nxa_wire::ClientError::Protocol(_) => {
            (ErrorCategory::Protocol, "stdio backend protocol error")
        }
        nxa_wire::ClientError::Exited { .. } | nxa_wire::ClientError::BackendExited => (
            ErrorCategory::UncertainOutcome,
            "backend exited; outcome unknown",
        ),
        nxa_wire::ClientError::Timeout => (ErrorCategory::Timeout, "stdio backend timed out"),
        nxa_wire::ClientError::Io(_) => (ErrorCategory::Internal, "stdio backend I/O failed"),
    };
    AgentError::new(category, message, RetryGuidance::DoNotRetry)
        .expect("static stdio error message builds")
}

fn steer_client_error(error: nxa_wire::ClientError) -> &'static str {
    match error {
        nxa_wire::ClientError::Timeout => "steering request timed out",
        nxa_wire::ClientError::UnsupportedVersion { .. } => STEER_UNSUPPORTED,
        nxa_wire::ClientError::BackendExited
        | nxa_wire::ClientError::Exited { .. }
        | nxa_wire::ClientError::Io(_) => "steering backend unavailable",
        nxa_wire::ClientError::StartupFailed { .. } | nxa_wire::ClientError::Protocol(_) => {
            "steering protocol error"
        }
    }
}

fn steer_reply_error(reply: &Reply) -> &'static str {
    match reply.error.as_ref() {
        Some(error) if error.category == ErrorCategory::UnsupportedCapability => STEER_UNSUPPORTED,
        Some(error) if error.code == "invalid-steer-request" => "steering input is invalid",
        Some(error) if error.code == "unknown-target" => "the run no longer accepts steering",
        _ => "steering was rejected",
    }
}

fn client_io_error(error: nxa_wire::ClientError) -> io::Error {
    io::Error::other(error.to_string())
}

fn history_backend_error() -> AgentError {
    AgentError::new(
        ErrorCategory::StorageFailure,
        "history operation failed",
        RetryGuidance::DoNotRetry,
    )
    .expect("static history error message builds")
}

fn history_reply_error(reply: &Reply) -> AgentError {
    reply
        .error
        .as_ref()
        .and_then(|error| error.to_agent_error().ok())
        .unwrap_or_else(history_backend_error)
}

fn accepted_or_history_error(reply: &Reply) -> Result<(), AgentError> {
    if reply.reply == nxa_core::CommandReply::Accepted {
        Ok(())
    } else {
        Err(history_reply_error(reply))
    }
}

/// The model a stdio submit carries: the selection frozen before dispatch,
/// but only when the child advertises `submit-model`. Older children keep
/// their bind-at-create behavior and receive no per-run field.
pub(crate) fn frozen_submit_model(selection: &RunSelection, supported: bool) -> Option<String> {
    if supported {
        selection.frozen_model()
    } else {
        None
    }
}

fn selection_from_config(session_config: &SessionConfig) -> RunSelection {
    RunSelection::from_handle(Arc::new(Mutex::new(LiveSelection::from_session(
        session_config,
    ))))
}

/// Runs a client future on a private runtime. Used only where the existing
/// synchronous TUI boundary requires a blocking call.
fn block_on_client<F>(future: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                    .expect("private stdio runtime builds");
                runtime.block_on(future)
            })
            .join()
            .expect("private stdio runtime thread joins")
    })
}

/// Event channel selected for one session event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventChannel {
    Control,
    Data,
}

/// Routes one decoded event to the control or data stream using the runtime's
/// authoritative classification, so EventMerger and reconciliation are reused.
pub(crate) fn event_channel(event: &RunEvent) -> EventChannel {
    if is_control_payload(event.payload()) {
        EventChannel::Control
    } else {
        EventChannel::Data
    }
}

async fn forward_events(
    mut receiver: mpsc::Receiver<RunEvent>,
    data: mpsc::Sender<RunEvent>,
    control: mpsc::Sender<RunEvent>,
    notice: Arc<Mutex<Option<String>>>,
) {
    while let Some(event) = receiver.recv().await {
        let sender = match event_channel(&event) {
            EventChannel::Control => &control,
            EventChannel::Data => &data,
        };
        if sender.send(event).await.is_err() {
            break;
        }
    }
    *notice.lock().expect("backend notice lockable") =
        Some("backend exited; outcome unknown".to_owned());
}

#[cfg(all(test, feature = "in-process", unix))]
pub(crate) use nxa_tui_local::tui_mutation_ownership;
#[cfg(all(test, feature = "in-process"))]
pub(crate) use nxa_tui_local::{
    ActiveProvider, LiveResolve, PerRunProvider, adapter_satisfies_tui_requirements, admit_adapter,
    build_demo_runtime, build_live_runtime, build_live_runtime_with_store, live_failure,
    live_resolve_for_session_error, resolve_live_adapter, resolve_live_adapter_with_config,
    tui_provider_capabilities,
};

#[cfg(all(test, feature = "session-tasks-internal"))]
mod task_tests {
    use super::*;
    use nxa_config::{PermissionMode, UserConfig};
    use nxa_core::CommandReply;
    use nxa_frontend::shared_user_config;
    use serde_json::json;

    fn ready_with(capabilities: &[&str]) -> ReadyInfo {
        ReadyInfo {
            protocol: 1,
            server: "nxa-headless/test".to_owned(),
            capabilities: capabilities
                .iter()
                .map(|capability| (*capability).to_owned())
                .collect(),
            limits: nxa_wire::Limits {
                max_frame_bytes: 1_048_576,
                max_pending_requests: 64,
                max_sessions: 8,
            },
            workspace: None,
        }
    }

    fn ready_with_report(capabilities: &[&str], report: Option<ExecutionReport>) -> ReadyInfo {
        let (root, execution) = match report {
            Some(ExecutionReport::None) => (None, Some("local".to_owned())),
            Some(ExecutionReport::Container) => {
                (Some("/workspace".to_owned()), Some("container".to_owned()))
            }
            Some(_) => (Some("/workspace".to_owned()), Some("local".to_owned())),
            None => (None, None),
        };
        ReadyInfo {
            workspace: Some(nxa_wire::WorkspaceInfo {
                root,
                execution,
                report: if capabilities.contains(&EXECUTION_REPORT_CAPABILITY) {
                    report
                } else {
                    None
                },
            }),
            ..ready_with(capabilities)
        }
    }

    fn task_config(
        active_model: Option<&str>,
        root: Option<&str>,
        execution: ExecutionMode,
        strict_tools: bool,
        demo: bool,
    ) -> SessionConfig {
        SessionConfig {
            diagnostics: None,
            user_config: shared_user_config(UserConfig::default_config(), None),
            settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
                .expect("test settings load"),
            active_model: active_model.map(str::to_owned),
            tools_root: root.map(std::path::PathBuf::from),
            strict_tools,
            execution,
            gateway_image: None,
            workload_image: None,
            demo,
        }
    }

    fn task_config_with_mode(
        active_model: Option<&str>,
        root: Option<&str>,
        execution: ExecutionMode,
        strict_tools: bool,
        demo: bool,
        permission_mode: PermissionMode,
    ) -> SessionConfig {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("nxa-tui-task-mode-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("temporary directory");
        let base = directory.join("base.json");
        std::fs::write(
            &base,
            format!(
                r#"{{"revision":1,"profiles":{{"tui":{{"tools":{{"permission_mode":"{}"}}}}}}}}"#,
                permission_mode.as_str()
            ),
        )
        .expect("temporary settings");
        let settings =
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, Some(&base), &[])
                .expect("test settings load");
        std::fs::remove_dir_all(directory).expect("temporary directory removed");
        let mut config = task_config(active_model, root, execution, strict_tools, demo);
        config.settings = settings;
        config
    }

    #[test]
    fn task_views_requested_requires_capability_and_local_development() {
        let capable = ready_with_report(
            &["task-views-v1", EXECUTION_REPORT_CAPABILITY],
            Some(ExecutionReport::Development),
        );
        let old = ready_with(&["helpers"]);
        let unknown = ready_with(&["task-views-v1"]);
        let missing_report =
            ready_with_report(&["task-views-v1", EXECUTION_REPORT_CAPABILITY], None);
        let local_dev = task_config(
            Some("model-a"),
            Some("/workspace"),
            ExecutionMode::Local,
            false,
            false,
        );
        assert!(task_views_requested(&capable, &local_dev));
        assert!(!task_views_requested(&old, &local_dev));
        assert!(!task_views_requested(&unknown, &local_dev));
        assert!(!task_views_requested(&missing_report, &local_dev));
        for (label, config) in [
            (
                "demo",
                task_config(
                    Some("model-a"),
                    Some("/workspace"),
                    ExecutionMode::Local,
                    false,
                    true,
                ),
            ),
            (
                "container",
                task_config(
                    Some("model-a"),
                    Some("/workspace"),
                    ExecutionMode::Container,
                    false,
                    false,
                ),
            ),
            (
                "no root",
                task_config(None, None, ExecutionMode::Local, false, false),
            ),
            (
                "strict tools",
                task_config(
                    Some("model-a"),
                    Some("/workspace"),
                    ExecutionMode::Local,
                    true,
                    false,
                ),
            ),
            (
                "unrestricted",
                task_config_with_mode(
                    Some("model-a"),
                    Some("/workspace"),
                    ExecutionMode::Local,
                    false,
                    false,
                    PermissionMode::Unrestricted,
                ),
            ),
        ] {
            assert!(!task_views_requested(&capable, &config), "{label}");
        }
    }

    #[test]
    fn session_create_op_selects_task_session_only_when_requested() {
        let ready = ready_with_report(
            &["task-views-v1", "helpers", EXECUTION_REPORT_CAPABILITY],
            Some(ExecutionReport::Development),
        );
        let dev = task_config(
            Some("model-a"),
            Some("/workspace"),
            ExecutionMode::Local,
            false,
            false,
        );
        let (op, requested) = session_create_op(&ready, &dev);
        assert!(requested);
        assert_eq!(
            op,
            Op::TaskSessionCreate {
                model: Some("model-a".to_owned()),
                project_root: None,
                helpers: true,
            }
        );

        let old = ready_with(&["helpers"]);
        let (op, requested) = session_create_op(&old, &dev);
        assert!(!requested);
        assert_eq!(
            op,
            Op::SessionCreate {
                model: Some("model-a".to_owned()),
                project_root: None,
                helpers: true,
            }
        );

        let strict = task_config(
            Some("model-a"),
            Some("/workspace"),
            ExecutionMode::Local,
            true,
            false,
        );
        let (op, requested) = session_create_op(&ready, &strict);
        assert!(!requested);
        assert_eq!(
            op,
            Op::SessionCreate {
                model: Some("model-a".to_owned()),
                project_root: None,
                helpers: true,
            }
        );
    }

    #[test]
    fn negotiated_task_views_require_requested_create_and_boolean_true() {
        assert!(negotiated_task_views(
            true,
            Some(&json!({"task_views": true}))
        ));
        assert!(!negotiated_task_views(
            false,
            Some(&json!({"task_views": true}))
        ));
        for result in [
            None,
            Some(json!({})),
            Some(json!({"task_views": false})),
            Some(json!({"task_views": "true"})),
            Some(json!({"task_views": 1})),
            Some(json!({"task_views": null})),
        ] {
            assert!(!negotiated_task_views(true, result.as_ref()), "{result:?}");
        }
    }

    #[test]
    fn task_inspect_op_binds_its_session_and_arguments() {
        let session = SessionId::new("sess-tasks").expect("test session id");
        assert_eq!(
            task_inspect_op(&session, "output", Some("t1"), Some("stderr"), 42),
            Op::TaskInspect {
                session: session.clone(),
                action: "output".to_owned(),
                task_id: Some("t1".to_owned()),
                stream: Some("stderr".to_owned()),
                offset: 42,
            }
        );
        assert_eq!(
            task_inspect_op(&session, "list", None, None, 0),
            Op::TaskInspect {
                session: session.clone(),
                action: "list".to_owned(),
                task_id: None,
                stream: None,
                offset: 0,
            }
        );
    }

    #[test]
    fn task_inspect_rejects_unknown_actions_and_malformed_arguments() {
        assert_eq!(validate_task_request("list", None, None, 0), Ok(()));
        assert_eq!(validate_task_request("stop", Some("t1"), None, 0), Ok(()));
        assert_eq!(validate_task_request("output", Some("t1"), None, 7), Ok(()));
        assert_eq!(
            validate_task_request("output", Some("t1"), Some("stdout"), 0),
            Ok(())
        );
        assert_eq!(
            validate_task_request("output", Some("t1"), Some("stderr"), 9),
            Ok(())
        );

        assert_eq!(
            validate_task_request("list", Some("t1"), None, 0),
            Err("invalid task arguments")
        );
        assert_eq!(
            validate_task_request("list", None, Some("stdout"), 0),
            Err("invalid task arguments")
        );
        assert_eq!(
            validate_task_request("list", None, None, 1),
            Err("invalid task arguments")
        );
        assert_eq!(
            validate_task_request("stop", None, None, 0),
            Err("invalid task arguments")
        );
        assert_eq!(
            validate_task_request("stop", Some(""), None, 0),
            Err("invalid task arguments")
        );
        assert_eq!(
            validate_task_request("stop", Some("t\0"), None, 0),
            Err("invalid task arguments")
        );
        assert_eq!(
            validate_task_request("stop", Some("t1"), Some("stdout"), 0),
            Err("invalid task arguments")
        );
        assert_eq!(
            validate_task_request("stop", Some("t1"), None, 1),
            Err("invalid task arguments")
        );
        assert_eq!(
            validate_task_request("output", None, Some("stdout"), 0),
            Err("invalid task arguments")
        );
        assert_eq!(
            validate_task_request("output", Some("t1"), Some("combined"), 0),
            Err("invalid task arguments")
        );
        let long = "x".repeat(MAX_TASK_ID_BYTES + 1);
        assert_eq!(
            validate_task_request("stop", Some(long.as_str()), None, 0),
            Err("invalid task arguments")
        );
        assert_eq!(
            validate_task_request("output", Some(long.as_str()), Some("stdout"), 0),
            Err("invalid task arguments")
        );
        for action in ["", "wait", "LIST", "unknown"] {
            assert_eq!(
                validate_task_request(action, None, None, 0),
                Err("invalid task action"),
                "{action}"
            );
        }
    }

    #[test]
    fn task_inspect_validates_task_list_replies() {
        let valid = json!([
            {"task_id": "t1", "status": "running"},
            {
                "task_id": "t2",
                "status": "exited",
                "exit_code": 0,
                "signal": null,
                "run": "r1",
                "call": "c1"
            }
        ]);
        assert_eq!(
            finish_task_reply(
                "list",
                Reply {
                    reply: CommandReply::Accepted,
                    error: None,
                    result: Some(valid.clone()),
                }
            ),
            Ok(valid.clone())
        );
        assert_eq!(
            finish_task_reply(
                "list",
                Reply {
                    reply: CommandReply::Rejected,
                    error: None,
                    result: Some(valid.clone()),
                }
            ),
            Err("task request rejected")
        );
        assert_eq!(
            finish_task_reply(
                "list",
                Reply {
                    reply: CommandReply::Accepted,
                    error: None,
                    result: None,
                }
            ),
            Err("invalid task response")
        );
        assert_eq!(
            finish_task_reply(
                "list",
                Reply {
                    reply: CommandReply::Accepted,
                    error: Some(nxa_wire::WireError {
                        category: ErrorCategory::Internal,
                        code: "unexpected".to_owned(),
                        message: None,
                        retry: RetryGuidance::DoNotRetry,
                    }),
                    result: Some(valid.clone()),
                }
            ),
            Err("invalid task response")
        );
        for bad in [
            json!({}),
            json!([42]),
            json!([{"status": "running"}]),
            json!([{"task_id": "t1"}]),
            json!([{"task_id": "", "status": "running"}]),
            json!([{"task_id": "t1", "status": ""}]),
            json!([{"task_id": "t1", "status": 1}]),
            json!([{"task_id": "t1", "status": "running", "exit_code": "0"}]),
            json!([{"task_id": "t1", "status": "running", "exit_code": -1}]),
            json!([{"task_id": "t1", "status": "running", "run": 7}]),
            json!([{"task_id": "t1", "status": "running", "run": ""}]),
            json!([{"task_id": "t1\n", "status": "running"}]),
        ] {
            assert_eq!(
                validate_task_result("list", &bad),
                Err("invalid task response"),
                "{bad}"
            );
        }
        let too_many = serde_json::Value::Array(
            (0..=MAX_TASK_LIST_ENTRIES)
                .map(|index| json!({"task_id": format!("t{index}"), "status": "running"}))
                .collect(),
        );
        assert_eq!(
            validate_task_result("list", &too_many),
            Err("invalid task response")
        );
    }

    #[test]
    fn task_inspect_validates_stop_snapshots() {
        let snapshot = json!({
            "task_id": "t1",
            "run": "r1",
            "call": "c1",
            "status": "exited",
            "exit_code": 0,
            "signal": null
        });
        assert_eq!(
            finish_task_reply(
                "stop",
                Reply {
                    reply: CommandReply::Accepted,
                    error: None,
                    result: Some(snapshot.clone()),
                }
            ),
            Ok(snapshot.clone())
        );
        assert_eq!(
            validate_task_result("stop", &json!({"task_id": "t2", "status": "running"})),
            Ok(())
        );
        for bad in [
            json!([]),
            json!({"task_id": "t1"}),
            json!({"status": "running"}),
            json!({"task_id": "t1", "status": null}),
            json!({"task_id": "t1", "status": "running", "signal": "SIGTERM"}),
            json!({"task_id": "t1", "status": "running", "exit_code": 1.5}),
            json!({"task_id": "t1", "status": "running", "call": []}),
        ] {
            assert_eq!(
                validate_task_result("stop", &bad),
                Err("invalid task response"),
                "{bad}"
            );
        }
    }

    #[test]
    fn task_inspect_validates_output_pages() {
        let page = json!({
            "offset": 0,
            "next": 3,
            "end": 10,
            "discarded": 0,
            "truncated": false,
            "text": "abc"
        });
        assert_eq!(
            finish_task_reply(
                "output",
                Reply {
                    reply: CommandReply::Accepted,
                    error: None,
                    result: Some(page.clone()),
                }
            ),
            Ok(page.clone())
        );
        let truncated = json!({
            "offset": 5,
            "next": 8,
            "end": 10,
            "discarded": 5,
            "truncated": true,
            "text": "\u{fffd}xyz"
        });
        assert_eq!(validate_task_result("output", &truncated), Ok(()));
        let at_boundary = json!({
            "offset": 5,
            "next": 5,
            "end": 10,
            "discarded": 5,
            "truncated": false,
            "text": ""
        });
        assert_eq!(validate_task_result("output", &at_boundary), Ok(()));
        let extra = json!({
            "offset": 0,
            "next": 3,
            "end": 10,
            "discarded": 0,
            "truncated": false,
            "text": "abc",
            "extra": true
        });
        assert_eq!(validate_task_result("output", &extra), Ok(()));
        for bad in [
            json!([]),
            json!({"offset": 0, "next": 3, "end": 10, "discarded": 0, "truncated": false}),
            json!({"offset": 4, "next": 3, "end": 10, "discarded": 0, "truncated": false, "text": ""}),
            json!({"offset": 0, "next": 11, "end": 10, "discarded": 0, "truncated": false, "text": ""}),
            json!({"offset": 3, "next": 3, "end": 10, "discarded": 5, "truncated": false, "text": ""}),
            json!({"offset": 2, "next": 5, "end": 10, "discarded": 5, "truncated": true, "text": ""}),
            json!({"offset": 6, "next": 6, "end": 10, "discarded": 5, "truncated": true, "text": ""}),
            json!({"offset": 0, "next": 3, "end": 10, "discarded": 0, "truncated": true, "text": ""}),
            json!({"offset": 0, "next": 3, "end": 10, "discarded": 0, "truncated": false, "text": 7}),
            json!({"offset": 0, "next": 3, "end": 10, "discarded": 0, "truncated": true, "text": "abc"}),
        ] {
            assert_eq!(
                validate_task_result("output", &bad),
                Err("invalid task response"),
                "{bad}"
            );
        }
        let huge = json!({
            "offset": 0,
            "next": 3,
            "end": 10,
            "discarded": 0,
            "truncated": false,
            "text": "x".repeat(MAX_TASK_PAGE_TEXT_BYTES + 1)
        });
        assert_eq!(
            validate_task_result("output", &huge),
            Err("invalid task response")
        );
    }

    #[test]
    fn task_client_is_clone_and_send() {
        fn assert_clone_send<T: Clone + Send + 'static>() {}
        assert_clone_send::<TaskClient>();
    }
}

#[cfg(all(test, feature = "in-process"))]
mod steer_tests {
    use super::*;

    fn stdio_session(supports_steer: bool) -> StdioSession {
        StdioSession {
            client: None,
            session: SessionId::new("sess-steer-test").expect("test session id"),
            selection: RunSelection::demo(),
            notice: Arc::new(Mutex::new(None)),
            submit_model: false,
            supports_steer,
            diagnostics: None,
            diagnostics_status: None,
            diagnostics_reported: Arc::new(AtomicBool::new(false)),
            #[cfg(feature = "session-tasks-internal")]
            task_views: false,
            close_recorder: None,
        }
    }

    #[tokio::test]
    async fn stdio_steer_without_capability_is_an_explicit_error() {
        let session = BackendSession::Stdio(stdio_session(false));
        let run = RunId::new("run-steer-test").expect("test run id");
        let request = nxa_core::RequestId::new("req-steer-test").expect("test request id");
        assert_eq!(
            session.steer(&run, request, "continue").await,
            Err(STEER_UNSUPPORTED),
            "an older child must be refused, never queued through submit"
        );
    }

    #[tokio::test]
    async fn stdio_steer_checks_text_bounds_before_using_the_client() {
        let session = stdio_session(true);
        let run = RunId::new("run-steer-test").expect("test run id");
        let request = || nxa_core::RequestId::new("req-steer-test").expect("test request id");
        assert_eq!(
            session.steer(&run, request(), "").await,
            Err("steering input is invalid")
        );
        assert_eq!(
            session
                .steer(
                    &run,
                    request(),
                    &"x".repeat(nxa_core::commands::MAX_INPUT_BYTES + 1),
                )
                .await,
            Err("steering input is invalid")
        );
    }

    #[test]
    fn steer_reply_errors_are_explicit_and_static() {
        let error = |category, code: &str| Reply {
            reply: nxa_core::CommandReply::Rejected,
            error: Some(nxa_wire::WireError {
                category,
                code: code.to_owned(),
                message: None,
                retry: RetryGuidance::DoNotRetry,
            }),
            result: None,
        };
        assert_eq!(
            steer_reply_error(&error(ErrorCategory::UnsupportedCapability, "unsupported")),
            STEER_UNSUPPORTED
        );
        assert_eq!(
            steer_reply_error(&error(ErrorCategory::InvalidInput, "invalid-steer-request")),
            "steering input is invalid"
        );
        assert_eq!(
            steer_reply_error(&error(ErrorCategory::InvalidInput, "unknown-target")),
            "the run no longer accepts steering"
        );
        assert_eq!(
            steer_reply_error(&error(ErrorCategory::Internal, "unexpected")),
            "steering was rejected"
        );
    }
}

#[cfg(test)]
mod execution_report_tests {
    use super::*;
    use nxa_config::UserConfig;
    use nxa_frontend::shared_user_config;
    use std::path::PathBuf;

    fn config_with_mode(
        mode: Option<&str>,
        execution: ExecutionMode,
        root: Option<&str>,
        strict_tools: bool,
    ) -> SessionConfig {
        let settings = if let Some(mode) = mode {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos();
            let directory = std::env::temp_dir().join(format!(
                "nxa-tui-exec-report-{}-{nonce}",
                std::process::id()
            ));
            std::fs::create_dir_all(&directory).expect("temporary directory");
            let path = directory.join("base.json");
            std::fs::write(
                &path,
                format!(
                    r#"{{"revision":1,"profiles":{{"tui":{{"tools":{{"permission_mode":"{mode}"}}}}}}}}"#
                ),
            )
            .expect("temporary settings");
            let settings =
                nxa_config::load_settings(nxa_config::SettingsProfile::Tui, Some(&path), &[])
                    .expect("test settings load");
            std::fs::remove_dir_all(directory).expect("temporary directory removed");
            settings
        } else {
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
                .expect("test settings load")
        };
        let mut config = SessionConfig::local(
            shared_user_config(UserConfig::default_config(), None),
            settings,
            None,
        );
        config.tools_root = root.map(PathBuf::from);
        config.strict_tools = strict_tools;
        config.execution = execution;
        config
    }

    fn ready(capability: bool, report: Option<ExecutionReport>) -> ReadyInfo {
        let capabilities = if capability {
            vec![EXECUTION_REPORT_CAPABILITY.to_owned()]
        } else {
            Vec::new()
        };
        let workspace = Some(nxa_wire::WorkspaceInfo {
            root: match report {
                Some(ExecutionReport::None) | None => None,
                Some(_) => Some("/workspace".to_owned()),
            },
            execution: Some(
                match report {
                    Some(ExecutionReport::Container) => "container",
                    Some(_) | None => "local",
                }
                .to_owned(),
            ),
            report: if capability { report } else { None },
        });
        ReadyInfo {
            protocol: 1,
            server: "nxa-headless/test".to_owned(),
            capabilities,
            limits: nxa_wire::Limits {
                max_frame_bytes: 1_048_576,
                max_pending_requests: 64,
                max_sessions: 8,
            },
            workspace,
        }
    }

    #[test]
    fn session_execution_report_maps_resolved_configuration() {
        let default = config_with_mode(None, ExecutionMode::Local, Some("/workspace"), false);
        assert_eq!(
            effective_permission_mode(&default),
            Some(PermissionMode::Development)
        );
        assert_eq!(
            session_execution_report(&default),
            ExecutionReport::Development
        );
        assert_eq!(
            session_execution_report(&config_with_mode(
                None,
                ExecutionMode::Local,
                Some("/workspace"),
                true
            )),
            ExecutionReport::Strict
        );
        assert_eq!(
            session_execution_report(&config_with_mode(
                Some("unrestricted"),
                ExecutionMode::Local,
                Some("/workspace"),
                false
            )),
            ExecutionReport::Unrestricted
        );
        assert_eq!(
            session_execution_report(&config_with_mode(
                None,
                ExecutionMode::Container,
                Some("/workspace"),
                false
            )),
            ExecutionReport::Container
        );
        assert_eq!(
            session_execution_report(&config_with_mode(None, ExecutionMode::Local, None, false)),
            ExecutionReport::None
        );
    }

    #[test]
    fn ready_execution_report_requires_capability_and_workspace_report() {
        let dev = ready(true, Some(ExecutionReport::Development));
        assert_eq!(
            ready_execution_report(&dev),
            Some(ExecutionReport::Development)
        );
        let old = ready(false, Some(ExecutionReport::Development));
        assert_eq!(ready_execution_report(&old), None);
        let missing = ready(true, None);
        assert_eq!(ready_execution_report(&missing), None);
    }

    #[test]
    fn explicit_request_rejects_unknown_or_mismatched_child_report() {
        let explicit_dev = config_with_mode(
            Some("development"),
            ExecutionMode::Local,
            Some("/workspace"),
            false,
        );
        let matching = ready(true, Some(ExecutionReport::Development));
        assert_eq!(
            validate_ready_execution(&explicit_dev, false, &matching),
            Ok(Some(ExecutionReport::Development))
        );
        let mismatch = ready(true, Some(ExecutionReport::Strict));
        assert!(validate_ready_execution(&explicit_dev, false, &mismatch).is_err());
        let unknown = ready(false, None);
        assert!(validate_ready_execution(&explicit_dev, false, &unknown).is_err());

        let legacy = config_with_mode(None, ExecutionMode::Local, Some("/workspace"), false);
        assert_eq!(validate_ready_execution(&legacy, false, &unknown), Ok(None));
        assert!(validate_ready_execution(&legacy, true, &unknown).is_err());
        assert!(validate_ready_execution(&legacy, false, &mismatch).is_err());
    }
}
