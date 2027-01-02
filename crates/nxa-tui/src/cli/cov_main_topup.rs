mod commands;
mod events;
mod input;
mod session;
mod startup;
mod streaming;

use super::*;
use crate::state::ApprovalGeometry;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use nxa_core::{
    ApprovalId, AssistantText, CallId, PersistenceState, RunFinished, RunOutcome, TurnId,
};
use ratatui::layout::Rect;
use ratatui::{TerminalOptions, Viewport};

fn session() -> SessionId {
    SessionId::new("sess-topup").expect("valid")
}

fn run_id(id: &str) -> RunId {
    RunId::new(id).expect("valid")
}

fn request(id: &str) -> RequestId {
    RequestId::new(id).expect("valid")
}

fn started(run: &RunId, seq: u64) -> RunEvent {
    RunEvent::new(
        session(),
        run.clone(),
        seq,
        EventPayload::RunStarted {
            request: request("req-topup"),
        },
    )
}

fn text(run: &RunId, seq: u64, body: &str) -> RunEvent {
    RunEvent::new(
        session(),
        run.clone(),
        seq,
        EventPayload::AssistantTextDelta(
            AssistantText::new(TurnId::new("t1-0").expect("valid"), "item-0", body)
                .expect("fragment builds"),
        ),
    )
}

fn finished(run: &RunId, seq: u64) -> RunEvent {
    RunEvent::new(
        session(),
        run.clone(),
        seq,
        EventPayload::RunFinished(
            RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None)
                .expect("terminal record builds"),
        ),
    )
}

/// Exact runtime approval request published on the control channel.
fn approval(run: &RunId, seq: u64, call: &str) -> RunEvent {
    let notice = ApprovalNotice::new(
        ApprovalId::new("a1-0").expect("valid approval id"),
        CallId::new(call).expect("valid call id"),
        "run tool host_write",
        "project scope",
        Duration::from_secs(120),
    )
    .expect("notice builds");
    RunEvent::new(
        session(),
        run.clone(),
        seq,
        EventPayload::ApprovalRequired(notice),
    )
}

fn interval() -> tokio::time::Interval {
    let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval
}

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::empty())
}

fn ctrl(char: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(char), KeyModifiers::CONTROL)
}

/// Streams whose senders are already gone: every read reports closed.
fn closed_streams() -> EventStreams {
    let (data_tx, data_rx) = mpsc::channel::<RunEvent>(1);
    let (control_tx, control_rx) = mpsc::channel::<RunEvent>(1);
    drop(data_tx);
    drop(control_tx);
    EventStreams {
        data: data_rx,
        control: control_rx,
    }
}

/// A frontend holding a run the runtime never issued, so a cancel reply
/// can never produce a terminal outcome for it.
fn adopted_orphan() -> (RunId, Frontend) {
    let run = run_id("run-orphan-topup");
    let mut front = Frontend::new(session());
    front.merger.adopt(&run);
    (run, front)
}

/// One fixed-size terminal over the real stdout backend. `Viewport::Fixed`
/// skips the backend size query, so no real terminal is needed and the
/// frame size is the same on every run.
fn fixed_terminal() -> Terminal<CrosstermBackend<io::Stdout>> {
    Terminal::with_options(
        CrosstermBackend::new(io::stdout()),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 80, 24)),
        },
    )
    .expect("a fixed viewport needs no terminal size")
}

fn user_line_count(front: &Frontend) -> usize {
    front
        .state
        .transcript()
        .iter()
        .filter(|line| line.starts_with("[User]"))
        .count()
}

fn transcript(front: &Frontend) -> String {
    front.state.transcript().join("\n")
}

/// An empty startup configuration with no write-back path, for tests that
/// exercise the loop rather than persistence.
fn defaults_config() -> SessionConfig {
    SessionConfig {
        diagnostics: None,
        user_config: shared_user_config(UserConfig::default_config(), None),
        settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap(),
        active_model: None,
        tools_root: None,
        demo: false,
        strict_tools: true,
        execution: ExecutionMode::Local,
        gateway_image: None,
        workload_image: None,
    }
}

/// A configuration with `count` models named `m0`.. in admission order and
/// an optional pre-set `recent`/`favourites` list, plus the path to write
/// back to. The provider profile is minimal but valid so model entries
/// resolve.
fn configured(count: usize, recent: &[&str], favourites: &[&str]) -> SessionConfig {
    let mut config = UserConfig::default_config();
    let profile = nxa_config::ProviderProfile::new(
        "demo-provider",
        "Demo provider",
        nxa_config::AdapterKind::Direct,
        Some("https://example.invalid".to_owned()),
        nxa_config::CredentialRef::env_var("NXA_TUI_TEST_KEY")
            .expect("credential reference is valid"),
        "demo-model",
    )
    .expect("test provider profile is valid");
    config.add_provider(profile).expect("provider admits");
    for index in 0..count {
        let entry = nxa_config::ModelEntry::new(format!("m{index}"), "demo-provider", "demo-model")
            .expect("test model entry is valid");
        config.add_model(entry).expect("model admits");
    }
    for id in favourites {
        config
            .add_favourite(id)
            .expect("favourite is a known model");
    }
    for id in recent {
        config.record_use(id).expect("recent is a known model");
    }
    let active_model = boot_model(&config);
    SessionConfig {
        diagnostics: None,
        user_config: shared_user_config(config, None),
        settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap(),
        active_model,
        tools_root: None,
        demo: false,
        strict_tools: true,
        execution: ExecutionMode::Local,
        gateway_image: None,
        workload_image: None,
    }
}

/// A frontend over `config`, with its state owned by an adopted run so a
/// terminal outcome can be applied.
fn frontend_with(config: SessionConfig) -> (RunId, Frontend) {
    let run = run_id("run-config");
    let mut front = Frontend::with_config(session(), config);
    front.merger.adopt(&run);
    (run, front)
}

fn test_config_snapshot() -> nxa_wire::ConfigSnapshot {
    nxa_wire::ConfigSnapshot {
        models: vec![
            nxa_wire::ConfigModel {
                id: "m0".to_owned(),
                provider: "p1".to_owned(),
                name: "demo-model".to_owned(),
                context_window_tokens: Some(32768),
                max_output_tokens: Some(2048),
                task_reasoning_effort: Some("low".to_owned()),
            },
            nxa_wire::ConfigModel {
                id: "m1".to_owned(),
                provider: "p1".to_owned(),
                name: "demo-model".to_owned(),
                context_window_tokens: None,
                max_output_tokens: None,
                task_reasoning_effort: None,
            },
            nxa_wire::ConfigModel {
                id: "m2".to_owned(),
                provider: "p2".to_owned(),
                name: "other-model".to_owned(),
                context_window_tokens: None,
                max_output_tokens: None,
                task_reasoning_effort: None,
            },
        ],
        providers: vec![
            nxa_wire::ConfigProvider {
                id: "p1".to_owned(),
                display_name: "Provider One".to_owned(),
                enabled: true,
            },
            nxa_wire::ConfigProvider {
                id: "p2".to_owned(),
                display_name: "Provider Two".to_owned(),
                enabled: false,
            },
        ],
        favourites: vec!["m0".to_owned()],
        recent: vec!["m2".to_owned(), "m1".to_owned()],
        modes: vec![nxa_wire::ConfigMode {
            id: "review".to_owned(),
            label: "Review".to_owned(),
            read_only: true,
        }],
        default_mode: Some("review".to_owned()),
        show_reasoning: true,
        revision: 2,
    }
}

/// One registry slot over the demo wiring, labelled for the header.
fn slot(label: &str, session: &str, template: &SessionConfig) -> SessionSlot {
    let (runtime, streams) = build_runtime().expect("demo wiring builds");
    let mut front = Frontend::with_config(
        SessionId::new(session).expect("test session id is valid"),
        template.clone(),
    );
    front.state.set_session_label(label);
    SessionSlot {
        label: label.to_owned(),
        backend: runtime,
        streams,
        front,
    }
}

/// Wraps one front+backend+streams triple into a single-slot registry so
/// loop-level tests exercise the production entry point.
fn registry_with(
    label: &str,
    front: Frontend,
    runtime: BackendSession,
    streams: EventStreams,
) -> SessionRegistry {
    SessionRegistry::with_backend(
        SessionSlot {
            label: label.to_owned(),
            backend: runtime,
            streams,
            front,
        },
        InProcessBackend::new(defaults_config(), None),
    )
}

/// Installs a session store on the registry's in-process backend.
fn install_store(sessions: &mut SessionRegistry, store: SessionStoreHandle) {
    let template = sessions.backend.template().clone();
    sessions.backend = InProcessBackend::new(template, Some(store));
}

/// A one-slot registry over the empty startup document.
fn registry() -> SessionRegistry {
    let template = defaults_config();
    let first = slot("s1", "sess-test-1", &template);
    SessionRegistry::new(first, template)
}

fn session_store_test_directory() -> std::path::PathBuf {
    let nonce = SESSION_NONCE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "nxa-tui-session-commands-{}-{nonce}",
        std::process::id()
    ))
}

fn saved_checkpoint(id: &str) -> nxa_core::SessionCheckpoint {
    nxa_core::SessionCheckpoint::new(
        SessionId::new(id).expect("valid saved session id"),
        nxa_core::STORE_FORMAT_REVISION,
        1,
        vec![nxa_core::store::StoredMessage {
            source: "user".to_owned(),
            text: "saved conversation".to_owned(),
            complete: true,
        }],
        DEMO_PROFILE,
    )
    .expect("valid saved checkpoint")
}

fn open_saved_store(
    directory: &std::path::Path,
    checkpoints: &[nxa_core::SessionCheckpoint],
) -> SessionStoreHandle {
    use nxa_core::SessionStore;
    let save = |store: &mut dyn SessionStore, checkpoint: &nxa_core::SessionCheckpoint| {
        store.initialize_session(checkpoint).expect("save history");
        let items: Vec<_> = checkpoint
            .messages()
            .iter()
            .filter(|message| message.complete && message.source == "user")
            .map(|message| {
                nxa_core::provider::ModelContextItem::user_text(message.text.as_str())
                    .expect("valid saved message")
            })
            .collect();
        if !items.is_empty() {
            let run = nxa_core::RunId::new(format!("run-{}", checkpoint.session().as_str()))
                .expect("valid saved run id");
            store
                .append_source_items(checkpoint.session(), &run, &items)
                .expect("save source history");
        }
    };
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let mut store = nxa_session::DirectorySessionStore::open_unified(directory)
            .expect("store opens")
            .for_project("default")
            .expect("default project opens");
        for checkpoint in checkpoints {
            save(&mut store, checkpoint);
            store.close_session(checkpoint.session());
        }
        SessionStoreHandle::new(Box::new(store))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let local = directory.join("local-app-data");
        let project = directory.join("project");
        std::fs::create_dir_all(&local).expect("local app data directory");
        std::fs::create_dir_all(&project).expect("project checkout directory");
        let mut store = nxa_session::WindowsManagedStore::open_at_for_tests(&local, &project)
            .expect("Windows revision-6 store opens");
        for checkpoint in checkpoints {
            save(&mut store, checkpoint);
            store.close_session(checkpoint.session());
        }
        SessionStoreHandle::new(Box::new(store))
    }
}

async fn finish_maintenance(sessions: &mut SessionRegistry) {
    assert!(sessions.maintenance.is_some(), "operation started");
    tokio::time::timeout(Duration::from_secs(5), async {
        while !sessions.poll_maintenance() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("maintenance finishes");
}

struct BlockedMaintenanceStore {
    started: Option<tokio::sync::oneshot::Sender<()>>,
    release: std::sync::mpsc::Receiver<()>,
}

impl BlockedMaintenanceStore {
    fn wait(&mut self) -> Result<(), nxa_core::AgentError> {
        self.started
            .take()
            .expect("only one worker")
            .send(())
            .unwrap();
        let _ = self.release.recv();
        Err(nxa_core::AgentError::new(
            nxa_core::ErrorCategory::StorageFailure,
            "injected publication is uncertain; reopen required",
            nxa_core::RetryGuidance::DoNotRetry,
        )
        .unwrap())
    }
}

impl nxa_core::SessionStore for BlockedMaintenanceStore {
    fn delete_session(&mut self, _: &SessionId) -> Result<(), nxa_core::AgentError> {
        self.wait()
    }
    fn list_sessions(
        &self,
        _: usize,
    ) -> Result<Vec<nxa_core::SessionMetadata>, nxa_core::AgentError> {
        panic!("listing must not wait behind maintenance")
    }
    fn load_session(
        &self,
        _: &SessionId,
    ) -> Result<nxa_core::SessionCheckpoint, nxa_core::AgentError> {
        panic!("restore must not wait behind maintenance")
    }
    fn save_checkpoint(
        &mut self,
        _: &nxa_core::SessionCheckpoint,
    ) -> Result<(), nxa_core::AgentError> {
        unreachable!("maintenance test does not submit work")
    }
    fn record_intent(
        &mut self,
        _: &nxa_core::ToolIntentRecord,
    ) -> Result<(), nxa_core::AgentError> {
        unreachable!("maintenance test does not dispatch tools")
    }
    fn record_outcome(
        &mut self,
        _: &nxa_core::ToolOutcomeRecord,
    ) -> Result<(), nxa_core::AgentError> {
        unreachable!("maintenance test does not dispatch tools")
    }
}

/// A unique empty directory under the platform temp dir, removed by the
/// caller. Named from `purpose` so parallel tests never share one.
fn temp_config_dir(purpose: &str) -> std::path::PathBuf {
    let directory = std::env::temp_dir().join(format!("nxa-tui-cfg-{purpose}"));
    std::fs::remove_dir_all(&directory).ok();
    std::fs::create_dir_all(&directory).expect("temporary directory created");
    directory
}

/// A frontend whose state owns `run` and is awaiting a decision on `call`.
fn awaiting_approval(run: &RunId, call: &str) -> Frontend {
    let mut front = Frontend::new(session());
    front.merger.adopt(run);
    assert!(!front.apply_events(vec![started(run, 0), approval(run, 1, call)]));
    front
}

struct BlockedDiscovery {
    started: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl ProviderPort for BlockedDiscovery {
    fn capabilities(&self) -> ProviderCapabilities {
        tui_provider_capabilities()
    }

    fn context_management_for_run(
        &self,
    ) -> (
        nxa_core::ContextManagementSettings,
        Option<nxa_core::ContextWindowDiscovery>,
    ) {
        let started = self.started.lock().unwrap().take().unwrap();
        let release = self.release.lock().unwrap().take().unwrap();
        (
            Default::default(),
            Some(Box::new(move || {
                started.send(()).unwrap();
                release.recv_timeout(Duration::from_secs(5)).unwrap();
                None
            })),
        )
    }

    fn stream(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        panic!("cancelled run must not call the model")
    }
}

/// Types a full draft one char at a time, like the key handler would.
fn type_draft(front: &mut Frontend, text: &str) {
    front.focus = Focus::Composer;
    for char in text.chars() {
        front.state.composer_type(char);
    }
}

fn type_command(front: &mut Frontend, command: &str) {
    front.focus = Focus::Viewport;
    front.state.arm_colon();
    for char in command.chars() {
        front.state.command_line_push(char);
    }
}

fn test_catalog_client(paths: &[&str]) -> (CatalogClient, Arc<backend::TestCatalogClient>) {
    CatalogClient::test(
        nxa_wire::SkillList {
            entries: vec![nxa_wire::SkillListEntry {
                id: "user:review".to_owned(),
                description: "Child review".to_owned(),
            }],
        },
        Some(nxa_wire::SkillPreview {
            title: "Skill preview · user:review".to_owned(),
            text: "Child body".to_owned(),
            truncated: false,
        }),
        nxa_wire::ProjectCompletion {
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            truncated: false,
        },
    )
}

/// Applies queued events until the run finalizes or an approval awaits.
async fn drain_until_settled(
    front: &mut Frontend,
    streams: &mut EventStreams,
    interval: &mut tokio::time::Interval,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !front.merger.is_finalized() && front.live_approval.is_none() && Instant::now() < deadline
    {
        match next_loop_step(interval, &mut streams.data, &mut streams.control).await {
            LoopStep::Closed => break,
            LoopStep::Event(event) => {
                let pushed = front.merger.push(*event);
                front.apply_events(pushed);
            }
            LoopStep::Tick => {}
        }
    }
}
