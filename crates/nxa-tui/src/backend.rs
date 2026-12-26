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
    ConfigSnapshot, Op, ReadyInfo, Reply, StdioClient, decode_command_response, decode_snapshot,
};
use tokio::sync::mpsc;

#[cfg(all(test, feature = "in-process"))]
pub(crate) use nxa_tui_local::demo_session;

/// Bounded wait for one backend command.
const STDIO_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Best-effort bound for the session close sent when a slot is dropped.
const STDIO_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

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

    /// Whether the legacy session file is present beside the history
    /// directory. In-process uses its local data directory; a stdio child
    /// answers `history.status` when it advertises `history`.
    pub(crate) async fn legacy_history_present_async(&self) -> Result<bool, AgentError> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(process) => process.legacy_history_present_async().await,
            Self::Stdio(process) if process.ready.supports("history") => {
                let reply = process
                    .client
                    .request(Op::HistoryStatus, STDIO_REQUEST_TIMEOUT)
                    .await
                    .map_err(|error| client_agent_error(&error))?;
                if reply.reply != nxa_core::CommandReply::Accepted {
                    return Err(history_reply_error(&reply));
                }
                reply
                    .result
                    .as_ref()
                    .and_then(|result| result.get("legacy_present"))
                    .and_then(serde_json::Value::as_bool)
                    .ok_or_else(history_backend_error)
            }
            Self::Stdio(_) | Self::Empty(_) => Err(history_backend_error()),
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

    pub(crate) fn import_legacy_sessions(&self) -> Result<usize, AgentError> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(process) => process.import_legacy_sessions(),
            Self::Stdio(process) => {
                let reply = block_on_client(
                    process
                        .client
                        .request(Op::HistoryImport, STDIO_REQUEST_TIMEOUT),
                )
                .map_err(|error| client_agent_error(&error))?;
                history_import_count(&reply)
            }
            Self::Empty(_) => Err(history_backend_error()),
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

    pub(crate) async fn import_legacy_sessions_async(&self) -> Result<usize, AgentError> {
        match self {
            #[cfg(feature = "in-process")]
            Self::InProcess(process) => process.import_legacy_sessions(),
            Self::Stdio(process) => {
                let reply = process
                    .client
                    .request(Op::HistoryImport, STDIO_REQUEST_TIMEOUT)
                    .await
                    .map_err(|error| client_agent_error(&error))?;
                history_import_count(&reply)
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
    if session_config.demo
        || session_config.execution != ExecutionMode::Local
        || session_config.tools_root.is_none()
    {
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

impl StdioProcess {
    fn create_session(
        &self,
        session_config: &SessionConfig,
    ) -> io::Result<(StdioSession, EventStreams)> {
        let reply = block_on_client(self.client.request(
            Op::SessionCreate {
                model: session_config.active_model.clone(),
                project_root: None,
                helpers: helpers_requested(&self.ready, session_config),
            },
            STDIO_REQUEST_TIMEOUT,
        ))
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
        self.session_handle(session, session_config, notice)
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
        let (session, streams) = self.session_handle(adopted.clone(), session_config, None)?;
        Ok((BackendSession::Stdio(session), streams, adopted, response))
    }

    fn session_handle(
        &self,
        session: SessionId,
        session_config: &SessionConfig,
        initial_notice: Option<String>,
    ) -> io::Result<(StdioSession, EventStreams)> {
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
                diagnostics: session_config.diagnostics.clone(),
                diagnostics_status: self
                    .ready
                    .supports("diagnostics")
                    .then(|| DiagnosticsClient::stdio(Arc::clone(&self.client))),
                diagnostics_reported: Arc::clone(&self.diagnostics_reported),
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
    diagnostics: Option<nxa_config::DiagnosticLog>,
    /// Child-backed `diagnostics.status`, when advertised.
    diagnostics_status: Option<DiagnosticsClient>,
    /// Shared with the process so one sink failure is reported once.
    diagnostics_reported: Arc<AtomicBool>,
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

    #[cfg(all(test, feature = "in-process"))]
    pub(crate) fn for_close_test(session: SessionId, recorder: Arc<Mutex<Vec<SessionId>>>) -> Self {
        Self {
            client: None,
            session,
            selection: RunSelection::demo(),
            notice: Arc::new(Mutex::new(None)),
            submit_model: false,
            diagnostics: None,
            diagnostics_status: None,
            diagnostics_reported: Arc::new(AtomicBool::new(false)),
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
            diagnostics: None,
            diagnostics_status: Some(DiagnosticsClient::test(statuses)),
            diagnostics_reported: Arc::new(AtomicBool::new(false)),
            close_recorder: None,
        }
    }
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

fn history_import_count(reply: &Reply) -> Result<usize, AgentError> {
    if reply.reply != nxa_core::CommandReply::Accepted {
        return Err(history_reply_error(reply));
    }
    reply
        .result
        .as_ref()
        .and_then(|result| result.get("imported"))
        .and_then(serde_json::Value::as_u64)
        .and_then(|count| usize::try_from(count).ok())
        .ok_or_else(history_backend_error)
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
    let (user_config, config_path) = {
        let document = session_config
            .user_config
            .lock()
            .expect("user configuration lockable");
        (document.config.clone(), document.path.clone())
    };
    RunSelection::from_handle(Arc::new(Mutex::new(LiveSelection {
        config: user_config,
        config_path,
        provider_settings: session_config.settings.provider().clone(),
        active_model: session_config.active_model.clone(),
        demo: session_config.demo,
        pending_run: None,
        pending_run_id: None,
    })))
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

#[cfg(all(test, feature = "in-process"))]
pub(crate) use nxa_tui_local::{
    ActiveProvider, LiveResolve, PerRunProvider, adapter_satisfies_tui_requirements, admit_adapter,
    build_demo_runtime, build_live_runtime, build_live_runtime_with_store, live_failure,
    live_resolve_for_session_error, resolve_live_adapter, resolve_live_adapter_with_config,
    tui_mutation_ownership, tui_provider_capabilities,
};
