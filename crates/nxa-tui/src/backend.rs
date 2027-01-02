//! Stdio backend implementation and the client-facing backend dispatcher.
//!
//! The in-process implementation lives in `nxa-tui-local` and is linked only
//! through the default `in-process` feature. This module keeps the stdio
//! transport and the enum dispatch the presentation layer programs against.

#[path = "backend/session.rs"]
mod session;

#[path = "backend/validation.rs"]
mod validation;
pub(crate) use validation::event_channel;
#[allow(unused_imports)]
use validation::*;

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

impl InProcessBackend {}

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

impl StdioProcess {}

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

impl StdioSession {}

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
impl TaskClient {}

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

/// Event channel selected for one session event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventChannel {
    Control,
    Data,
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
#[path = "backend/task_tests.rs"]
mod task_tests;

#[cfg(all(test, feature = "in-process"))]
#[path = "backend/steer_tests.rs"]
mod steer_tests;

#[cfg(test)]
#[path = "backend/execution_report_tests.rs"]
mod execution_report_tests;
