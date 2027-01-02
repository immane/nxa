//! Task 26J.3 runtime callback adapters for one dedicated trusted peer.
//!
//! Only public runtime/runtime-extension APIs are used: a [`ContextSource`]
//! projects admitted contributions, `with_run_hooks` installs bounded
//! `BeforeModelRequest` refresh and required result-review hooks, and
//! [`Server::set_extension_profiles`] installs the external profile resolver.
//! Every peer call is gated by the exact negotiated capability, the live
//! binding and a bounded deadline. Loss or a malformed reply clears cached
//! peer contributions and fails closed.

mod admission;
use admission::*;
mod review;
use review::*;

use std::collections::{BTreeSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nxa_core::hooks::{HookFailure, HookOutcome, HookPoint, HookReason, HookRegistration};
use nxa_core::{RunId, RunOutcome, SessionId, SkillId};
use nxa_extensions::contribution::{
    Attribution, Budget, ContextScope, ContributionAuthority, ContributionDraft, ContributionError,
    ContributionKind, ContributionLimits, ContributionStore, MAX_CONTRIBUTION_BYTES,
    MAX_CONTRIBUTION_CONTENT_BYTES, MAX_CONTRIBUTION_TOKENS, MAX_CONTRIBUTIONS, Trust,
};
use nxa_extensions::control::{GrantView, OperationScope};
use nxa_extensions::profiles::{
    ExternalProfile, MAX_PROFILE_TOOLS, ProfileLimits, ProfileSelection, ResolvedProfile,
    resolve_profile,
};
use nxa_runtime::Runtime;
use nxa_runtime::runtime::{ContextFrame, ContextSource, HookReview, RunHook};
use serde_json::{Value, json};

const CAP_CONTEXT_CONTRIBUTE: &str = "context.contribute.v1";
const CAP_CONTEXT_READ: &str = "context.read.v1";
const CAP_REVIEW_RESULT: &str = "review.result.v1";
const CAP_PROFILE: &str = "profile.constraints.v1";
const CAP_SKILL: &str = "skill.contribute.v1";

/// Inner callback bound. The runtime hook registration gives the gate a 3 s
/// bound, leaving room for runtime bookkeeping around this 2 s peer call.
const CALL_TIMEOUT: Duration = Duration::from_secs(2);
const HOOK_TIMEOUT_MS: u64 = 3_000;

const MAX_ENTRIES_PER_CALL: usize = 16;
const MAX_TTL_MS: u64 = 600_000;
const DEFAULT_SKILL_TTL_MS: u64 = 300_000;
const MAX_INSTRUCTIONS_BYTES: usize = 4 * 1024;
const MAX_SKILL_BODY_BYTES: usize = 8 * 1024;
const MAX_BINDING_FIELD_BYTES: usize = 128;
const MAX_IDENTIFIER_BYTES: usize = 128;
const MAX_RUNS: usize = 8;
const DEFAULT_PROJECT: &str = "default";

const REQUEST_ITEMS: usize = MAX_ENTRIES_PER_CALL;
const REQUEST_BYTES: usize = 16 * 1024;
const REQUEST_TOKENS: u64 = 6_000;

trait PeerBackend: Send + Sync {
    fn configured(&self, capability: &str) -> bool;
    fn has(&self, capability: &str) -> bool;
    fn live(&self) -> bool;
    fn call(&self, capability: &str, payload: Value, timeout: Duration) -> Option<Value>;
    fn call_async<'a>(
        &'a self,
        capability: &'static str,
        payload: Value,
        timeout: Duration,
    ) -> Pin<Box<dyn Future<Output = Option<Value>> + Send + 'a>>;
    fn epoch(&self) -> u64;
    fn connection(&self) -> &str;
    fn project(&self) -> &str;
    fn principal(&self) -> &str;
    fn installation(&self) -> &str;
    fn model(&self) -> &str;
}

impl PeerBackend for super::Peer {
    fn configured(&self, capability: &str) -> bool {
        super::Peer::configured(self, capability)
    }

    fn has(&self, capability: &str) -> bool {
        super::Peer::has(self, capability)
    }

    fn live(&self) -> bool {
        super::Peer::live(self)
    }

    fn call(&self, capability: &str, payload: Value, timeout: Duration) -> Option<Value> {
        super::Peer::call(self, capability, payload, timeout)
    }

    fn call_async<'a>(
        &'a self,
        capability: &'static str,
        payload: Value,
        timeout: Duration,
    ) -> Pin<Box<dyn Future<Output = Option<Value>> + Send + 'a>> {
        Box::pin(async move { super::Peer::call_async(self, capability, payload, timeout).await })
    }

    fn epoch(&self) -> u64 {
        super::Peer::epoch(self)
    }

    fn connection(&self) -> &str {
        super::Peer::connection(self)
    }

    fn project(&self) -> &str {
        super::Peer::project(self)
    }

    fn principal(&self) -> &str {
        super::Peer::principal(self)
    }

    fn installation(&self) -> &str {
        super::Peer::installation(self)
    }

    fn model(&self) -> &str {
        super::Peer::model(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Binding {
    principal: String,
    installation: String,
    connection: String,
    project: String,
    epoch: u64,
    model: String,
}

impl Binding {
    fn capture<P: PeerBackend>(peer: &P) -> Option<Self> {
        let principal = peer.principal();
        let installation = peer.installation();
        let connection = peer.connection();
        let project = peer.project();
        let model = peer.model();
        let epoch = peer.epoch();
        if epoch == 0
            || project != DEFAULT_PROJECT
            || !valid_bounded_text(principal, MAX_BINDING_FIELD_BYTES)
            || !valid_bounded_text(installation, MAX_BINDING_FIELD_BYTES)
            || !valid_bounded_text(connection, MAX_BINDING_FIELD_BYTES)
            || !valid_bounded_text(project, MAX_BINDING_FIELD_BYTES)
            || !valid_bounded_text(model, MAX_BINDING_FIELD_BYTES)
        {
            return None;
        }
        Some(Self {
            principal: principal.to_owned(),
            installation: installation.to_owned(),
            connection: connection.to_owned(),
            project: project.to_owned(),
            epoch,
            model: model.to_owned(),
        })
    }

    fn matches<P: PeerBackend>(&self, peer: &P) -> bool {
        peer.epoch() == self.epoch
            && peer.principal() == self.principal
            && peer.installation() == self.installation
            && peer.connection() == self.connection
            && peer.project() == self.project
            && peer.model() == self.model
    }

    fn attribution(&self, source: &str) -> Option<Attribution> {
        Attribution::for_engine(
            OperationScope {
                principal: self.principal.clone(),
                installation: self.installation.clone(),
                generation: self.epoch,
            },
            self.connection.clone(),
            source,
        )
        .ok()
    }
}

struct PendingEntry {
    kind: ContributionKind,
    key: String,
    revision: u64,
    content: String,
    priority: u8,
    expires_in_ms: u64,
}

struct SkillContribution {
    instructions: Option<String>,
    skill: Option<(String, String)>,
    expires_in_ms: u64,
}

struct RunState {
    run: String,
    store: ContributionStore,
    skill_loaded: bool,
    contribute_loaded: bool,
}

fn mark_contribute_loaded(state: &mut RunState) {
    state.contribute_loaded = true;
}

struct PeerContext<P: PeerBackend> {
    peer: Arc<P>,
    session: SessionId,
    binding: Option<Binding>,
    runs: Mutex<VecDeque<RunState>>,
}

impl<P: PeerBackend + 'static> PeerContext<P> {
    fn fresh_store(&self, run: &str) -> Option<ContributionStore> {
        let binding = self.binding.as_ref()?;
        ContributionStore::new(
            ContextScope {
                project: binding.project.clone(),
                session: self.session.as_str().to_owned(),
                run: run.to_owned(),
            },
            ContributionLimits::default(),
        )
        .ok()
    }

    fn clear_run(&self, run: &str) {
        let Ok(mut runs) = self.runs.lock() else {
            return;
        };
        let Some(state) = runs.iter_mut().find(|state| state.run == run) else {
            return;
        };
        state.skill_loaded = false;
        state.contribute_loaded = false;
        if let Some(store) = self.fresh_store(run) {
            state.store = store;
        }
    }

    async fn request(
        &self,
        capability: &'static str,
        payload: Value,
    ) -> Result<Value, HookFailure> {
        if !self.peer.live() {
            return Err(HookFailure::Disconnected);
        }
        let Some(value) = self
            .peer
            .call_async(capability, payload, CALL_TIMEOUT)
            .await
        else {
            return Err(HookFailure::Disconnected);
        };
        if !self.peer.live()
            || !self.peer.has(capability)
            || !self
                .binding
                .as_ref()
                .is_some_and(|binding| binding.matches(self.peer.as_ref()))
        {
            return Err(HookFailure::Disconnected);
        }
        Ok(value)
    }

    fn apply_entries(
        &self,
        run: &RunId,
        capability: &'static str,
        attribution_source: &str,
        value: &Value,
        mark: Option<fn(&mut RunState)>,
    ) -> Result<(), HookFailure> {
        let binding = self.binding.as_ref().ok_or(HookFailure::Disconnected)?;
        if !self.peer.live() || !self.peer.has(capability) || !binding.matches(self.peer.as_ref()) {
            return Err(HookFailure::Disconnected);
        }
        let attribution = binding
            .attribution(attribution_source)
            .ok_or(HookFailure::Invalid)?;
        let entries =
            parse_entries_response(value, capability).map_err(|()| HookFailure::Invalid)?;
        let now = now_ms();
        let mut runs = self.runs.lock().map_err(|_| HookFailure::Unavailable)?;
        let state = runs
            .iter_mut()
            .find(|state| state.run == run.as_str())
            .ok_or(HookFailure::Unavailable)?;
        admit_entries(&mut state.store, &entries, &attribution, now)
            .map_err(|()| HookFailure::Invalid)?;
        if let Some(mark) = mark {
            mark(state);
        }
        Ok(())
    }

    fn apply_skill(
        &self,
        run: &RunId,
        binding: &Binding,
        value: &Value,
    ) -> Result<(), HookFailure> {
        if !self.peer.live() || !self.peer.has(CAP_SKILL) || !binding.matches(self.peer.as_ref()) {
            return Err(HookFailure::Disconnected);
        }
        let attribution = binding
            .attribution("peer-skill")
            .ok_or(HookFailure::Invalid)?;
        let contribution = parse_skill_response(value).map_err(|()| HookFailure::Invalid)?;
        let now = now_ms();
        let mut runs = self.runs.lock().map_err(|_| HookFailure::Unavailable)?;
        let state = runs
            .iter_mut()
            .find(|state| state.run == run.as_str())
            .ok_or(HookFailure::Unavailable)?;
        admit_skill(&mut state.store, &contribution, &attribution, now)
            .map_err(|()| HookFailure::Invalid)?;
        state.skill_loaded = true;
        Ok(())
    }

    async fn refresh(&self, run: &RunId) -> Result<(), HookFailure> {
        let binding = match (&self.binding, self.peer.live()) {
            (Some(binding), true) if binding.matches(self.peer.as_ref()) => binding.clone(),
            _ => {
                self.clear_run(run.as_str());
                return Err(HookFailure::Disconnected);
            }
        };
        let has_read = self.peer.has(CAP_CONTEXT_READ);
        let has_contribute = self.peer.has(CAP_CONTEXT_CONTRIBUTE);
        let has_skill = self.peer.has(CAP_SKILL);
        if !has_read && !has_contribute && !has_skill {
            self.clear_run(run.as_str());
            return Ok(());
        }
        let (need_contribute, need_skill) = {
            let Some(fresh) = self.fresh_store(run.as_str()) else {
                self.clear_run(run.as_str());
                return Err(HookFailure::Disconnected);
            };
            let mut runs = self.runs.lock().map_err(|_| HookFailure::Unavailable)?;
            let index = match runs.iter().position(|state| state.run == run.as_str()) {
                Some(index) => index,
                None => {
                    if runs.len() >= MAX_RUNS {
                        runs.pop_front();
                    }
                    runs.push_back(RunState {
                        run: run.as_str().to_owned(),
                        store: fresh,
                        skill_loaded: false,
                        contribute_loaded: false,
                    });
                    runs.len() - 1
                }
            };
            let state = &runs[index];
            (
                has_contribute && !state.contribute_loaded,
                has_skill && !state.skill_loaded,
            )
        };

        if need_skill {
            let payload = callback_payload(CAP_SKILL, &binding, Some(&self.session), Some(run));
            let value = match self.request(CAP_SKILL, payload).await {
                Ok(value) => value,
                Err(error) => {
                    self.clear_run(run.as_str());
                    return Err(error);
                }
            };
            if let Err(error) = self.apply_skill(run, &binding, &value) {
                self.clear_run(run.as_str());
                return Err(error);
            }
        }
        if need_contribute {
            let mut payload = callback_payload(
                CAP_CONTEXT_CONTRIBUTE,
                &binding,
                Some(&self.session),
                Some(run),
            );
            payload
                .as_object_mut()
                .expect("callback payload is an object")
                .insert("budget".into(), request_budget());
            let value = match self.request(CAP_CONTEXT_CONTRIBUTE, payload).await {
                Ok(value) => value,
                Err(error) => {
                    self.clear_run(run.as_str());
                    return Err(error);
                }
            };
            if let Err(error) = self.apply_entries(
                run,
                CAP_CONTEXT_CONTRIBUTE,
                "peer-contribute",
                &value,
                Some(mark_contribute_loaded),
            ) {
                self.clear_run(run.as_str());
                return Err(error);
            }
        }
        if has_read {
            let mut payload =
                callback_payload(CAP_CONTEXT_READ, &binding, Some(&self.session), Some(run));
            payload
                .as_object_mut()
                .expect("callback payload is an object")
                .insert("budget".into(), request_budget());
            let value = match self.request(CAP_CONTEXT_READ, payload).await {
                Ok(value) => value,
                Err(error) => {
                    self.clear_run(run.as_str());
                    return Err(error);
                }
            };
            if let Err(error) = self.apply_entries(run, CAP_CONTEXT_READ, "peer-read", &value, None)
            {
                self.clear_run(run.as_str());
                return Err(error);
            }
        }
        Ok(())
    }

    async fn review(
        &self,
        session: &SessionId,
        run: &RunId,
        review: HookReview,
    ) -> Result<HookOutcome, HookFailure> {
        // A frozen task hook runs on the child's own session/run instance; a
        // parent response review is bound to this runtime's exact session.
        let parent_review = matches!(review, HookReview::Turn { .. });
        if parent_review && session != &self.session {
            return Err(HookFailure::Unavailable);
        }
        let binding = match (&self.binding, self.peer.live()) {
            (Some(binding), true) if binding.matches(self.peer.as_ref()) => binding,
            _ => return Err(HookFailure::Disconnected),
        };
        if !self.peer.has(CAP_REVIEW_RESULT) {
            return Err(HookFailure::Unavailable);
        }
        let detail = match review {
            HookReview::Turn {
                requests_tools: true,
            } => return Ok(HookOutcome::Continue),
            HookReview::Turn {
                requests_tools: false,
            } => json!({"kind": "turn", "requests_tools": false}),
            HookReview::Task(outcome) => {
                json!({"kind": "task", "outcome": outcome_name(outcome)})
            }
            _ => return Err(HookFailure::Invalid),
        };
        let mut payload = callback_payload(CAP_REVIEW_RESULT, binding, Some(session), Some(run));
        payload
            .as_object_mut()
            .expect("callback payload is an object")
            .insert("review".into(), detail);
        let value = self.request(CAP_REVIEW_RESULT, payload).await?;
        parse_review_response(&value)
    }
}

impl<P: PeerBackend + 'static> ContextSource for PeerContext<P> {
    fn select(
        &self,
        session: &SessionId,
        run: &RunId,
        _bytes: usize,
        _tokens: u64,
    ) -> Vec<ContextFrame> {
        if session != &self.session {
            return Vec::new();
        }
        let Some(binding) = &self.binding else {
            return Vec::new();
        };
        if !self.peer.live() || !binding.matches(self.peer.as_ref()) {
            return Vec::new();
        }
        let read = self.peer.has(CAP_CONTEXT_READ);
        let contribute = self.peer.has(CAP_CONTEXT_CONTRIBUTE);
        let skill = self.peer.has(CAP_SKILL);
        if !read && !contribute && !skill {
            return Vec::new();
        }
        let now = now_ms();
        let Ok(mut runs) = self.runs.lock() else {
            return Vec::new();
        };
        let Some(state) = runs.iter_mut().find(|state| state.run == run.as_str()) else {
            return Vec::new();
        };
        state.store.prune(now);
        let budget = Budget {
            max_bytes: MAX_CONTRIBUTION_BYTES,
            max_tokens: MAX_CONTRIBUTION_TOKENS,
        };
        let selection = state.store.select(now, budget);
        let mut frames = Vec::new();
        for entry in selection.contributions {
            let allowed = match entry.attribution().source() {
                "peer-read" => read,
                "peer-contribute" => contribute,
                "peer-skill" => skill,
                _ => false,
            };
            if !allowed {
                continue;
            }
            match (entry.kind(), entry.trust()) {
                (ContributionKind::Instructions, Trust::Trusted) => {
                    frames.push(ContextFrame::TrustedInstruction(entry.framed()));
                }
                _ => frames.push(ContextFrame::Data(entry.framed())),
            }
        }
        debug_assert!(frames.len() <= MAX_CONTRIBUTIONS);
        frames
    }

    fn contribute(&self, _: &SessionId, _: &RunId, _: &str, _: &str) -> bool {
        false
    }
}

fn fail_closed(runtime: Runtime) -> Runtime {
    runtime.with_authority(|| false)
}

fn compose_with<P: PeerBackend + 'static>(
    session: &SessionId,
    runtime: Runtime,
    peer: Arc<P>,
) -> Runtime {
    // Mandatory gates are selected from the immutable launch configuration.
    // Revocation or disconnect keeps them installed so newly composed runtimes
    // fail closed instead of silently dropping the required review hook.
    let has_context = peer.configured(CAP_CONTEXT_READ)
        || peer.configured(CAP_CONTEXT_CONTRIBUTE)
        || peer.configured(CAP_SKILL);
    let has_review = peer.configured(CAP_REVIEW_RESULT);
    if !has_context && !has_review {
        return runtime;
    }
    let binding = Binding::capture(peer.as_ref());
    let context = Arc::new(PeerContext {
        peer,
        session: session.clone(),
        binding,
        runs: Mutex::new(VecDeque::new()),
    });
    let mut runtime = runtime;
    let mut hooks = Vec::new();
    if has_context {
        let source: Arc<dyn ContextSource> = context.clone();
        runtime = runtime.with_context_source(source);
        let Ok(registration) = HookRegistration::new(
            "peer-context",
            HookPoint::BeforeModelRequest,
            false,
            HOOK_TIMEOUT_MS,
        ) else {
            return fail_closed(runtime);
        };
        let context = Arc::clone(&context);
        let expected = session.clone();
        hooks.push(RunHook {
            registration,
            invoke: Arc::new(move |session, run, _, _| {
                let context = Arc::clone(&context);
                let expected: SessionId = expected.clone();
                let session: SessionId = session.clone();
                let run: RunId = run.clone();
                Box::pin(async move {
                    if session != expected {
                        return Err(HookFailure::Unavailable);
                    }
                    context.refresh(&run).await.map(|()| HookOutcome::Continue)
                })
            }),
        });
    }
    if has_review {
        for (id, point) in [
            ("peer-review-turn", HookPoint::AfterTurnResult),
            ("peer-review-task", HookPoint::AfterTaskResult),
        ] {
            let Ok(registration) = HookRegistration::new(id, point, true, HOOK_TIMEOUT_MS) else {
                return fail_closed(runtime);
            };
            let context = Arc::clone(&context);
            hooks.push(RunHook {
                registration,
                invoke: Arc::new(move |session, run, _, review| {
                    let context = Arc::clone(&context);
                    let session: SessionId = session.clone();
                    let run: RunId = run.clone();
                    Box::pin(async move { context.review(&session, &run, review).await })
                }),
            });
        }
    }
    let fallback = runtime.clone();
    match runtime.with_run_hooks(hooks) {
        Ok(runtime) => runtime,
        Err(_) => fail_closed(fallback),
    }
}

fn resolve_from_peer<P: PeerBackend>(
    peer: &P,
    binding: &Binding,
    view: &GrantView,
    profile: &str,
    model: &str,
) -> Option<ResolvedProfile> {
    if !peer.live()
        || !peer.has(CAP_PROFILE)
        || !binding.matches(peer)
        || profile.is_empty()
        || profile.len() > MAX_BINDING_FIELD_BYTES
        || model != binding.model
        // The authenticated controller and profile provider have separate
        // principals, installations and epochs. Only the workload is shared.
        || !view.read_only
        || view.project != binding.project
        || view.models.len() > 128
        || !view.models.iter().any(|allowed| allowed == model)
    {
        return None;
    }
    let mut models = BTreeSet::new();
    for allowed in &view.models {
        if !valid_bounded_text(allowed, MAX_BINDING_FIELD_BYTES) {
            return None;
        }
        models.insert(allowed.clone());
    }
    let mut payload = callback_payload(CAP_PROFILE, binding, None, None);
    let object = payload
        .as_object_mut()
        .expect("callback payload is an object");
    object.insert("profile".into(), Value::String(profile.to_owned()));
    object.insert("model".into(), Value::String(model.to_owned()));
    object.insert("read_only".into(), Value::Bool(view.read_only));
    object.insert(
        "models".into(),
        Value::Array(view.models.iter().cloned().map(Value::String).collect()),
    );
    let value = peer.call(CAP_PROFILE, payload, CALL_TIMEOUT)?;
    if !peer.live() || !peer.has(CAP_PROFILE) || !binding.matches(peer) {
        return None;
    }
    let external = parse_profile_response(&value, profile)?;
    // Tool IDs are validated syntactically by resolve_profile and become the
    // run's allowlist. The runtime still intersects them with the session's
    // registered tools, so an unknown ID cannot create authority and host
    // tools installed after this resolver still work.
    let allowed_tools: BTreeSet<String> = external.tools.iter().cloned().collect();
    let host = ProfileLimits {
        // The scoped extension submit path is always read-only. Delegation and
        // an external profile can only narrow this initiating ceiling.
        read_only: true,
        delegate: false,
        allowed_models: models,
        allowed_tools: allowed_tools.clone(),
    };
    let caller = ProfileLimits {
        read_only: true,
        delegate: false,
        allowed_models: BTreeSet::from([model.to_owned()]),
        allowed_tools,
    };
    let resolved =
        resolve_profile(ProfileSelection::External(external), &host, &caller, model).ok()?;
    (resolved.identity().as_str() == profile && resolved.model() == model).then_some(resolved)
}

fn install_profiles_with<P: PeerBackend + 'static>(
    server: &mut crate::Server,
    peer: Arc<P>,
) -> Result<(), &'static str> {
    if !peer.has(CAP_PROFILE) {
        return Err("profile.constraints.v1 is not granted");
    }
    if !peer.live() {
        return Err("peer connection is not live");
    }
    let Some(binding) = Binding::capture(peer.as_ref()) else {
        return Err("peer binding is invalid for the default project");
    };
    let resolver: Arc<crate::server::ProfileResolver> = Arc::new(move |view, profile, model| {
        resolve_from_peer(peer.as_ref(), &binding, view, profile, model)
    });
    server.set_extension_profiles(resolver);
    Ok(())
}

/// Composes the granted context contribution and result-review adapters onto
/// a newly created session runtime.
pub(super) fn compose(
    session: &nxa_core::SessionId,
    runtime: nxa_runtime::Runtime,
    peer: std::sync::Arc<super::Peer>,
) -> nxa_runtime::Runtime {
    compose_with(session, runtime, peer)
}

/// Installs the scoped-extension external profile resolver backed by the
/// connection's granted `profile.constraints.v1` capability.
pub(super) fn install_profiles(
    server: &mut crate::Server,
    peer: std::sync::Arc<super::Peer>,
) -> Result<(), &'static str> {
    install_profiles_with(server, peer)
}

#[cfg(test)]
mod tests;
