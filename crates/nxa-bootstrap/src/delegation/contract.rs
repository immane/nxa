//! Contract checks for Bootstrap's shared Helper controls and verifiers.

use super::*;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use nxa_config::ToolsSettings;
use nxa_core::{
    ApprovedScope, CallId, CancellationToken, Limits, ModelRequest, ProviderCapabilities,
    ProviderContext, ProviderEvent, RunOutcome, SessionId, TurnId,
};
use nxa_runtime::{ExplorationResult, Policy, RuntimeConfig};

struct ContractRoot(std::path::PathBuf);

impl ContractRoot {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let path = std::env::temp_dir().join(format!(
            "nxa-bootstrap-contract-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir(&path).expect("contract root creates");
        Self(path)
    }
}

impl Drop for ContractRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn context(
    scope: &str,
    parent: &RunId,
    session: &SessionId,
    token: CancellationToken,
) -> ToolContext {
    ToolContext::new(
        4096,
        Duration::ZERO,
        false,
        ApprovedScope::new(scope).expect("scope validates"),
    )
    .expect("context validates")
    .with_control(token, std::time::Instant::now() + Duration::from_secs(5))
    .with_source_scope(session.clone(), parent.clone())
}

fn call(parent: &RunId, id: &str, tool: &str, args: Value) -> ToolCall {
    ToolCall::new(
        parent.clone(),
        TurnId::new("contract-turn").expect("turn id"),
        CallId::new(id).expect("call id"),
        ToolId::new(tool, M0_REVISION).expect("tool id"),
        NormalizedArgs::new(args.to_string()).expect("arguments normalize"),
    )
}

fn proposal_result(
    text: &str,
    role: ExplorationRole,
    outcome: RunOutcome,
    truncated: bool,
) -> ExplorationResult {
    ExplorationResult {
        outcome,
        timed_out: false,
        text: text.to_owned(),
        truncated,
        role,
        usage: None,
        edits: Vec::new(),
    }
}

#[test]
fn proposal_verifier_requires_one_exact_match_inside_the_project() {
    let root = ContractRoot::new("proposal");
    let project = root.0.join("project");
    std::fs::create_dir_all(&project).expect("project creates");
    std::fs::write(project.join("target.txt"), "before one\nbefore two\n").expect("target writes");
    std::fs::write(
        project.join("large.txt"),
        format!("prefix-{}", "x".repeat(17_000)),
    )
    .expect("large target writes");
    std::fs::write(root.0.join("outside.txt"), "secret\n").expect("outside writes");
    let tools =
        nxa_tools::project_read_tools(&project, &ToolsSettings::default()).expect("read tools");
    let parent = RunId::new("verifier-parent").expect("run id");
    let session = SessionId::new("verifier-session").expect("session id");
    let token = CancellationToken::new();
    let active = context("delegate:explore", &parent, &session, token.clone());
    let parent_call = call(&parent, "host-read", "host_read", json!({}));
    let proposal = |path: &str, old: &str| ExplorationProposal {
        path: path.to_owned(),
        old_text: old.to_owned(),
        new_text: "after".to_owned(),
    };

    assert!(proposal_matches_project(
        &tools,
        &proposal("target.txt", "before one"),
        &parent_call,
        &active
    ));
    assert!(!proposal_matches_project(
        &tools,
        &proposal("target.txt", "missing"),
        &parent_call,
        &active
    ));
    assert!(!proposal_matches_project(
        &tools,
        &proposal("target.txt", "before"),
        &parent_call,
        &active
    ));
    assert!(!proposal_matches_project(
        &tools,
        &proposal("../outside.txt", "secret"),
        &parent_call,
        &active
    ));
    assert!(!proposal_matches_project(
        &tools,
        &proposal("missing.txt", "secret"),
        &parent_call,
        &active
    ));
    assert!(!proposal_matches_project(
        &tools,
        &proposal("large.txt", "prefix-"),
        &parent_call,
        &active
    ));
    assert!(!proposal_matches_project(
        &[],
        &proposal("target.txt", "before one"),
        &parent_call,
        &active
    ));
    token.cancel();
    assert!(!proposal_matches_project(
        &tools,
        &proposal("target.txt", "before one"),
        &parent_call,
        &active
    ));
}

#[test]
fn proposal_parser_rejects_invalid_shapes_and_paths() {
    let valid = json!({"path":"target.txt","old_text":"before","new_text":"after"}).to_string();
    let parsed = proposal_result(
        &valid,
        ExplorationRole::Propose,
        RunOutcome::Completed,
        false,
    )
    .proposal()
    .expect("valid proposal");
    assert_eq!(
        (
            parsed.path.as_str(),
            parsed.old_text.as_str(),
            parsed.new_text.as_str()
        ),
        ("target.txt", "before", "after")
    );
    for invalid in [
        "not-json".to_owned(),
        json!({"path":"target.txt","old_text":"same","new_text":"same"}).to_string(),
        json!({"path":"../target.txt","old_text":"before","new_text":"after"}).to_string(),
        json!({"path":"/target.txt","old_text":"before","new_text":"after"}).to_string(),
        json!({"path":"target.txt","old_text":"","new_text":"after"}).to_string(),
        json!({"path":"target.txt","old_text":"before"}).to_string(),
        json!({"path":"target.txt","old_text":"before","new_text":"after","extra":true})
            .to_string(),
    ] {
        assert!(
            proposal_result(
                &invalid,
                ExplorationRole::Propose,
                RunOutcome::Completed,
                false
            )
            .proposal()
            .is_none(),
            "{invalid}"
        );
    }
    assert!(
        proposal_result(
            &valid,
            ExplorationRole::Explore,
            RunOutcome::Completed,
            false
        )
        .proposal()
        .is_none()
    );
    assert!(
        proposal_result(
            &valid,
            ExplorationRole::Propose,
            RunOutcome::Completed,
            true
        )
        .proposal()
        .is_none()
    );
    assert!(
        proposal_result(&valid, ExplorationRole::Propose, RunOutcome::Failed, false)
            .proposal()
            .is_none()
    );
}

#[test]
fn bounded_json_truncates_utf8_and_rejects_an_impossible_budget() {
    let large = json!({"status":"completed","text":"中".repeat(120),"truncated":false});
    let (encoded, truncated) = bounded_json(large, 220).expect("budgeted response");
    assert!(truncated);
    assert!(encoded.len() <= 220, "{}", encoded.len());
    let decoded: Value = serde_json::from_str(&encoded).expect("valid JSON");
    assert_eq!(decoded["truncated"], true);
    assert!(!decoded["text"].as_str().expect("text").is_empty());

    let fits = json!({"status":"completed","text":"ok","truncated":false});
    let expected = fits.to_string();
    assert_eq!(bounded_json(fits, expected.len()), Ok((expected, false)));
    assert_eq!(
        bounded_json(json!({"status":"completed","text":""}), 10),
        Err("delegation output budget is too small")
    );
}

struct InertProvider;

impl ProviderPort for InertProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            text: true,
            streaming: true,
            tool_calls: true,
            structured_output: false,
            usage_reporting: true,
            max_context_items: None,
            max_output_bytes: None,
        }
    }

    fn stream(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
        Vec::new()
    }
}

#[derive(Default)]
struct RecordingModels(StdMutex<Vec<(Option<String>, String)>>);

impl ChildModels for RecordingModels {
    fn child_provider(
        &self,
        _: &RunId,
        requested: Option<&str>,
        thinking: &str,
    ) -> Result<Arc<dyn ProviderPort + Send + Sync>, &'static str> {
        self.0
            .lock()
            .expect("model calls lockable")
            .push((requested.map(str::to_owned), thinking.to_owned()));
        Err("child model unavailable")
    }
}

#[test]
fn controls_validate_arguments_and_forward_model_selection() {
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("executor builds");
    let (runtime, _streams) = Runtime::new(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        },
        Arc::new(InertProvider),
        Vec::new(),
    );
    let models = Arc::new(RecordingModels::default());
    let controls = Controls::new(executor.handle().clone(), models.clone(), Vec::new());
    controls.bind(&runtime);
    let tools = controls.registrations();
    let parent = RunId::new("args-parent").expect("run id");
    let session = SessionId::new("args-session").expect("session id");
    let active = context(
        "delegate:explore",
        &parent,
        &session,
        CancellationToken::new(),
    );
    let start = |id: &str, args: Value| {
        tools[0]
            .port()
            .execute(&call(&parent, id, "delegate_start", args), &active)
    };

    let outcome = start("invalid-role", json!({"role":"edit","task":"x"}));
    for extra in [
        json!({"delivery":"steer"}),
        json!({"delivery":"queue"}),
        json!({"delivery":"await"}),
        json!({"files":["other"]}),
    ] {
        let mut args = json!({"role":"explore","task":"x"});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert_eq!(
            start("not-installed", args).status(),
            ExecutionStatus::Failed
        );
    }
    assert_eq!(outcome.status(), ExecutionStatus::Failed);
    assert_eq!(
        outcome.content(),
        "unsupported exploration role; use explore or propose"
    );
    assert_eq!(
        start("missing-task", json!({"role":"explore"})).content(),
        "missing exploration task"
    );
    assert_eq!(
        start("bad-model", json!({"role":"explore","task":"x","model":7})).content(),
        "invalid exploration model"
    );
    assert_eq!(
        start(
            "bad-thinking",
            json!({"role":"explore","task":"x","thinking":"high"})
        )
        .content(),
        "invalid exploration thinking; use inherit, off, or low (or omit thinking)"
    );
    assert_eq!(
        start(
            "propose",
            json!({"role":"PROPOSE","task":"x","model":"child","thinking":"LOW"})
        )
        .content(),
        "child model unavailable"
    );
    assert_eq!(
        start("defaults", json!({"role":"explore","task":"x"})).content(),
        "child model unavailable"
    );
    assert_eq!(
        *models.0.lock().expect("model calls lockable"),
        vec![
            (Some("child".to_owned()), "low".to_owned()),
            (None, "inherit".to_owned()),
        ]
    );
    let missing = tools[1].port().execute(
        &call(&parent, "missing-job", "delegate_await", json!({})),
        &active,
    );
    assert_eq!(missing.status(), ExecutionStatus::Failed);
    assert_eq!(missing.content(), "missing job identity");
}

#[cfg(unix)]
#[test]
fn receipt_encoder_preserves_host_observed_edit_rows() {
    let rows = [
        nxa_runtime::EditEffect {
            path: "frontend.txt".to_owned(),
            applied_patches: 2,
            last_outcome: nxa_runtime::EditOutcome::Applied,
        },
        nxa_runtime::EditEffect {
            path: "backend.txt".to_owned(),
            applied_patches: 0,
            last_outcome: nxa_runtime::EditOutcome::Conflict,
        },
        nxa_runtime::EditEffect {
            path: "unknown.txt".to_owned(),
            applied_patches: 0,
            last_outcome: nxa_runtime::EditOutcome::Unconfirmed,
        },
    ];
    assert_eq!(
        super::edits_json(&rows),
        json!([
            {"path":"frontend.txt","applied_patches":2,"last_outcome":"applied"},
            {"path":"backend.txt","applied_patches":0,"last_outcome":"conflict"},
            {"path":"unknown.txt","applied_patches":0,"last_outcome":"unconfirmed"},
        ])
    );
}
