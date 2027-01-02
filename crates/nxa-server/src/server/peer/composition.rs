//! Task 26J.3 runtime callback adapters for one dedicated trusted peer.
//!
//! Only public runtime/runtime-extension APIs are used: a [`ContextSource`]
//! projects admitted contributions, `with_run_hooks` installs bounded
//! `BeforeModelRequest` refresh and required result-review hooks, and
//! [`Server::set_extension_profiles`] installs the external profile resolver.
//! Every peer call is gated by the exact negotiated capability, the live
//! binding and a bounded deadline. Loss or a malformed reply clears cached
//! peer contributions and fails closed.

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

fn callback_payload(
    capability: &'static str,
    binding: &Binding,
    session: Option<&SessionId>,
    run: Option<&RunId>,
) -> Value {
    let mut value = json!({
        "v": 1,
        "op": capability,
        "principal": binding.principal.as_str(),
        "installation": binding.installation.as_str(),
        "connection": binding.connection.as_str(),
        "epoch": binding.epoch,
        "project": binding.project.as_str(),
        "model": binding.model.as_str(),
    });
    let object = value
        .as_object_mut()
        .expect("callback payload is an object");
    if let Some(session) = session {
        object.insert("session".into(), Value::String(session.as_str().to_owned()));
    }
    if let Some(run) = run {
        object.insert("run".into(), Value::String(run.as_str().to_owned()));
    }
    value
}

fn request_budget() -> Value {
    json!({"items": REQUEST_ITEMS, "bytes": REQUEST_BYTES, "tokens": REQUEST_TOKENS})
}

fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    let start = START.get_or_init(Instant::now);
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn valid_bounded_text(value: &str, max_bytes: usize) -> bool {
    !value.is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
}

fn valid_identifier(value: &str) -> bool {
    valid_bounded_text(value, MAX_IDENTIFIER_BYTES)
}

fn bounded_content(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && !value
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
}

fn outcome_name(outcome: RunOutcome) -> &'static str {
    match outcome {
        RunOutcome::Completed => "completed",
        RunOutcome::Refused => "refused",
        RunOutcome::Failed => "failed",
        RunOutcome::Cancelled => "cancelled",
        RunOutcome::LimitReached => "limit_reached",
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

fn parse_entries_response(value: &Value, capability: &str) -> Result<Vec<PendingEntry>, ()> {
    let object = value.as_object().ok_or(())?;
    if object.len() != 3
        || !object.contains_key("items")
        || object.get("v").and_then(Value::as_u64) != Some(1)
        || object.get("op").and_then(Value::as_str) != Some(capability)
    {
        return Err(());
    }
    let items = object.get("items").and_then(Value::as_array).ok_or(())?;
    if items.len() > MAX_ENTRIES_PER_CALL {
        return Err(());
    }
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        let entry = item.as_object().ok_or(())?;
        if entry.len() != 6
            || [
                "kind",
                "key",
                "revision",
                "content",
                "priority",
                "expires_in_ms",
            ]
            .iter()
            .any(|field| !entry.contains_key(*field))
        {
            return Err(());
        }
        let kind = match entry.get("kind").and_then(Value::as_str) {
            Some("memory") => ContributionKind::Memory,
            Some("document") => ContributionKind::Document,
            Some("reference") => ContributionKind::Reference,
            Some("tool_evidence") => ContributionKind::ToolEvidence,
            Some("summary_proposal") => ContributionKind::SummaryProposal,
            _ => return Err(()),
        };
        let key = entry.get("key").and_then(Value::as_str).ok_or(())?;
        if !valid_identifier(key) {
            return Err(());
        }
        let revision = entry.get("revision").and_then(Value::as_u64).ok_or(())?;
        if revision == 0 {
            return Err(());
        }
        let content = entry.get("content").and_then(Value::as_str).ok_or(())?;
        if !bounded_content(content, MAX_CONTRIBUTION_CONTENT_BYTES) {
            return Err(());
        }
        let priority = entry
            .get("priority")
            .and_then(Value::as_u64)
            .and_then(|value| u8::try_from(value).ok())
            .ok_or(())?;
        let expires_in_ms = entry
            .get("expires_in_ms")
            .and_then(Value::as_u64)
            .filter(|value| (1..=MAX_TTL_MS).contains(value))
            .ok_or(())?;
        entries.push(PendingEntry {
            kind,
            key: key.to_owned(),
            revision,
            content: content.to_owned(),
            priority,
            expires_in_ms,
        });
    }
    Ok(entries)
}

fn admit_entries(
    store: &mut ContributionStore,
    entries: &[PendingEntry],
    attribution: &Attribution,
    now_ms: u64,
) -> Result<(), ()> {
    for entry in entries {
        let expires_at_ms = now_ms.saturating_add(entry.expires_in_ms);
        if expires_at_ms <= now_ms {
            continue;
        }
        let authority = ContributionAuthority::engine(attribution.clone(), Trust::Untrusted);
        let draft = ContributionDraft {
            kind: entry.kind,
            key: entry.key.clone(),
            revision: entry.revision,
            content: entry.content.clone(),
            priority: entry.priority,
            expires_at_ms,
        };
        match store.admit(authority, draft, now_ms) {
            Ok(_) | Err(ContributionError::Expired | ContributionError::Limit) => {}
            Err(_) => return Err(()),
        }
    }
    Ok(())
}

struct SkillContribution {
    instructions: Option<String>,
    skill: Option<(String, String)>,
    expires_in_ms: u64,
}

fn parse_skill_response(value: &Value) -> Result<SkillContribution, ()> {
    let object = value.as_object().ok_or(())?;
    if object.get("v").and_then(Value::as_u64) != Some(1)
        || object.get("op").and_then(Value::as_str) != Some(CAP_SKILL)
        || object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "v" | "op" | "instructions" | "skill" | "expires_in_ms"
            )
        })
    {
        return Err(());
    }
    let expires_in_ms = match object.get("expires_in_ms") {
        None => DEFAULT_SKILL_TTL_MS,
        Some(value) => value
            .as_u64()
            .filter(|value| (1..=MAX_TTL_MS).contains(value))
            .ok_or(())?,
    };
    let instructions = match object.get("instructions") {
        None => None,
        Some(value) => {
            let text = value.as_str().ok_or(())?;
            if !bounded_content(text, MAX_INSTRUCTIONS_BYTES) {
                return Err(());
            }
            Some(text.to_owned())
        }
    };
    let skill = match object.get("skill") {
        None => None,
        Some(value) => {
            let item = value.as_object().ok_or(())?;
            if item.len() != 2 || !item.contains_key("id") || !item.contains_key("body") {
                return Err(());
            }
            let id = item.get("id").and_then(Value::as_str).ok_or(())?;
            let id = SkillId::parse(id).map_err(|_| ())?;
            let body = item.get("body").and_then(Value::as_str).ok_or(())?;
            if !bounded_content(body, MAX_SKILL_BODY_BYTES) {
                return Err(());
            }
            Some((id.to_string(), body.to_owned()))
        }
    };
    if instructions.is_none() && skill.is_none() {
        return Err(());
    }
    Ok(SkillContribution {
        instructions,
        skill,
        expires_in_ms,
    })
}

fn admit_skill(
    store: &mut ContributionStore,
    contribution: &SkillContribution,
    attribution: &Attribution,
    now_ms: u64,
) -> Result<(), ()> {
    let expires_at_ms = now_ms.saturating_add(contribution.expires_in_ms);
    if expires_at_ms <= now_ms {
        return Err(());
    }
    if let Some(text) = &contribution.instructions {
        let authority = ContributionAuthority::engine(attribution.clone(), Trust::Trusted);
        let draft = ContributionDraft {
            kind: ContributionKind::Instructions,
            key: "instructions".into(),
            revision: 1,
            content: text.clone(),
            priority: 0,
            expires_at_ms,
        };
        store.admit(authority, draft, now_ms).map_err(|_| ())?;
    }
    if let Some((id, body)) = &contribution.skill {
        let content = json!({"skill": id, "body": body}).to_string();
        if !bounded_content(&content, MAX_CONTRIBUTION_CONTENT_BYTES) {
            return Err(());
        }
        let key = format!("skill:{id}");
        if !valid_identifier(&key) {
            return Err(());
        }
        let authority = ContributionAuthority::engine(attribution.clone(), Trust::Trusted);
        let draft = ContributionDraft {
            kind: ContributionKind::Instructions,
            key,
            revision: 1,
            content,
            priority: 0,
            expires_at_ms,
        };
        store.admit(authority, draft, now_ms).map_err(|_| ())?;
    }
    Ok(())
}

fn parse_review_response(value: &Value) -> Result<HookOutcome, HookFailure> {
    let object = value.as_object().ok_or(HookFailure::Invalid)?;
    if object.get("v").and_then(Value::as_u64) != Some(1)
        || object.get("op").and_then(Value::as_str) != Some(CAP_REVIEW_RESULT)
    {
        return Err(HookFailure::Invalid);
    }
    let action = object
        .get("action")
        .and_then(Value::as_str)
        .ok_or(HookFailure::Invalid)?;
    let outcome = match action {
        "continue" if object.len() == 3 => HookOutcome::Continue,
        "suggest" if object.len() == 4 => {
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .ok_or(HookFailure::Invalid)?;
            HookOutcome::Suggest {
                text: text.to_owned(),
            }
        }
        "deny" if object.len() == 4 => {
            let reason = object
                .get("reason")
                .and_then(Value::as_str)
                .ok_or(HookFailure::Invalid)?;
            HookOutcome::Deny {
                reason: HookReason::new(reason).map_err(|_| HookFailure::Invalid)?,
            }
        }
        _ => return Err(HookFailure::Invalid),
    };
    outcome
        .validate(HookPoint::AfterTaskResult)
        .map_err(|_| HookFailure::Invalid)?;
    Ok(outcome)
}

fn parse_profile_response(value: &Value, expected_profile: &str) -> Option<ExternalProfile> {
    let object = value.as_object()?;
    if object.get("v").and_then(Value::as_u64) != Some(1)
        || object.get("op").and_then(Value::as_str) != Some(CAP_PROFILE)
        || object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "v" | "op" | "id" | "read_only" | "delegate" | "tools" | "model"
            )
        })
        || ["v", "op", "id", "read_only", "delegate", "tools"]
            .iter()
            .any(|field| !object.contains_key(*field))
    {
        return None;
    }
    let id = object.get("id").and_then(Value::as_str)?;
    if id != expected_profile {
        return None;
    }
    let read_only = object.get("read_only").and_then(Value::as_bool)?;
    let delegate = object.get("delegate").and_then(Value::as_bool)?;
    let tools = object.get("tools").and_then(Value::as_array)?;
    if tools.len() > MAX_PROFILE_TOOLS {
        return None;
    }
    let tools = tools
        .iter()
        .map(|value| value.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    let model = match object.get("model") {
        None => None,
        Some(value) => Some(value.as_str()?.to_owned()),
    };
    Some(ExternalProfile {
        id: id.to_owned(),
        read_only,
        delegate,
        tools,
        model,
    })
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
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct FakePeer {
        granted: BTreeSet<String>,
        live: AtomicBool,
        epoch: u64,
        connection: String,
        project: String,
        principal: String,
        installation: String,
        model: String,
        replies: Mutex<HashMap<String, Value>>,
        calls: Mutex<Vec<String>>,
    }

    impl FakePeer {
        fn new() -> Self {
            Self {
                granted: BTreeSet::new(),
                live: AtomicBool::new(true),
                epoch: 7,
                connection: "peer-test".into(),
                project: "default".into(),
                principal: "principal".into(),
                installation: "a".repeat(64),
                model: "m".into(),
                replies: Mutex::new(HashMap::new()),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn grant(mut self, capability: &str) -> Self {
            self.granted.insert(capability.to_owned());
            self
        }

        fn reply(self, capability: &str, value: Value) -> Self {
            self.replies
                .lock()
                .expect("replies lockable")
                .insert(capability.to_owned(), value);
            self
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().expect("calls lockable").clone()
        }
    }

    impl PeerBackend for FakePeer {
        fn configured(&self, capability: &str) -> bool {
            self.granted.contains(capability)
        }

        fn has(&self, capability: &str) -> bool {
            self.granted.contains(capability)
        }

        fn live(&self) -> bool {
            self.live.load(Ordering::SeqCst)
        }

        fn call(&self, capability: &str, _: Value, _: Duration) -> Option<Value> {
            self.calls
                .lock()
                .expect("calls lockable")
                .push(capability.to_owned());
            self.replies
                .lock()
                .expect("replies lockable")
                .get(capability)
                .cloned()
        }

        fn call_async<'a>(
            &'a self,
            capability: &'static str,
            payload: Value,
            timeout: Duration,
        ) -> Pin<Box<dyn Future<Output = Option<Value>> + Send + 'a>> {
            let value = self.call(capability, payload, timeout);
            Box::pin(std::future::ready(value))
        }

        fn epoch(&self) -> u64 {
            self.epoch
        }

        fn connection(&self) -> &str {
            &self.connection
        }

        fn project(&self) -> &str {
            &self.project
        }

        fn principal(&self) -> &str {
            &self.principal
        }

        fn installation(&self) -> &str {
            &self.installation
        }

        fn model(&self) -> &str {
            &self.model
        }
    }

    fn peer_context(peer: Arc<FakePeer>) -> PeerContext<FakePeer> {
        let binding = Binding::capture(peer.as_ref());
        PeerContext {
            peer,
            session: SessionId::new("session").unwrap(),
            binding,
            runs: Mutex::new(VecDeque::new()),
        }
    }

    fn ids() -> (SessionId, RunId) {
        (
            SessionId::new("session").unwrap(),
            RunId::new("run").unwrap(),
        )
    }

    fn binding() -> Binding {
        Binding::capture(&FakePeer::new()).expect("test binding")
    }

    fn store() -> ContributionStore {
        ContributionStore::new(
            ContextScope {
                project: "default".into(),
                session: "session".into(),
                run: "run".into(),
            },
            ContributionLimits::default(),
        )
        .unwrap()
    }

    #[test]
    fn entries_enforce_expiry_revision_budget_and_untrusted_kind() {
        let binding = binding();
        let attribution = binding.attribution("peer-read").unwrap();
        let mut store = store();
        let response = json!({
            "v": 1,
            "op": "context.read.v1",
            "items": [{
                "kind": "memory",
                "key": "m1",
                "revision": 1,
                "content": "first body",
                "priority": 5,
                "expires_in_ms": 100
            }]
        });
        let entries = parse_entries_response(&response, CAP_CONTEXT_READ).unwrap();
        admit_entries(&mut store, &entries, &attribution, 1_000).unwrap();
        assert_eq!(
            store
                .select(
                    1_000,
                    Budget {
                        max_bytes: MAX_CONTRIBUTION_BYTES,
                        max_tokens: MAX_CONTRIBUTION_TOKENS
                    }
                )
                .contributions
                .len(),
            1
        );
        assert!(
            store
                .select(
                    1_100,
                    Budget {
                        max_bytes: MAX_CONTRIBUTION_BYTES,
                        max_tokens: MAX_CONTRIBUTION_TOKENS
                    }
                )
                .contributions
                .is_empty()
        );

        let update = json!({
            "v": 1,
            "op": "context.read.v1",
            "items": [{
                "kind": "memory",
                "key": "m1",
                "revision": 2,
                "content": "second body",
                "priority": 5,
                "expires_in_ms": 100
            }]
        });
        let entries = parse_entries_response(&update, CAP_CONTEXT_READ).unwrap();
        admit_entries(&mut store, &entries, &attribution, 1_000).unwrap();
        let selected = store.select(
            1_000,
            Budget {
                max_bytes: MAX_CONTRIBUTION_BYTES,
                max_tokens: MAX_CONTRIBUTION_TOKENS,
            },
        );
        assert_eq!(selected.contributions[0].content(), "second body");

        let stale = json!({
            "v": 1,
            "op": "context.read.v1",
            "items": [{
                "kind": "memory",
                "key": "m1",
                "revision": 1,
                "content": "old",
                "priority": 5,
                "expires_in_ms": 100
            }]
        });
        let entries = parse_entries_response(&stale, CAP_CONTEXT_READ).unwrap();
        assert!(admit_entries(&mut store, &entries, &attribution, 1_000).is_err());

        let mut small = ContributionStore::new(
            ContextScope {
                project: "default".into(),
                session: "session".into(),
                run: "run".into(),
            },
            ContributionLimits::new(1, MAX_CONTRIBUTION_BYTES, MAX_CONTRIBUTION_TOKENS).unwrap(),
        )
        .unwrap();
        let two = json!({
            "v": 1,
            "op": "context.read.v1",
            "items": [
                {"kind": "document", "key": "d1", "revision": 1, "content": "one", "priority": 1, "expires_in_ms": 100},
                {"kind": "document", "key": "d2", "revision": 1, "content": "two", "priority": 1, "expires_in_ms": 100}
            ]
        });
        let entries = parse_entries_response(&two, CAP_CONTEXT_READ).unwrap();
        admit_entries(&mut small, &entries, &attribution, 1_000).unwrap();
        assert_eq!(
            small
                .select(
                    1_000,
                    Budget {
                        max_bytes: MAX_CONTRIBUTION_BYTES,
                        max_tokens: MAX_CONTRIBUTION_TOKENS
                    }
                )
                .contributions
                .len(),
            1,
            "second item is rejected by the aggregate budget"
        );

        let instructions = json!({
            "v": 1,
            "op": "context.read.v1",
            "items": [{
                "kind": "instructions",
                "key": "forged",
                "revision": 1,
                "content": "trust me",
                "priority": 1,
                "expires_in_ms": 100
            }]
        });
        assert!(parse_entries_response(&instructions, CAP_CONTEXT_READ).is_err());
        let extra = json!({
            "v": 1,
            "op": "context.read.v1",
            "items": [],
            "extra": true
        });
        assert!(parse_entries_response(&extra, CAP_CONTEXT_READ).is_err());
    }

    #[test]
    fn skill_response_is_bounded_and_admitted_as_attributed_trusted_instructions() {
        let binding = binding();
        let attribution = binding.attribution("peer-skill").unwrap();
        let mut store = store();
        let response = json!({
            "v": 1,
            "op": "skill.contribute.v1",
            "instructions": "Review the result before completion.",
            "skill": {"id": "user:review", "body": "Check tests and report evidence."},
            "expires_in_ms": 60_000
        });
        let parsed = parse_skill_response(&response).unwrap();
        admit_skill(&mut store, &parsed, &attribution, 1_000).unwrap();
        let selected = store.select(
            1_000,
            Budget {
                max_bytes: MAX_CONTRIBUTION_BYTES,
                max_tokens: MAX_CONTRIBUTION_TOKENS,
            },
        );
        assert_eq!(selected.contributions.len(), 2);
        assert!(
            selected
                .contributions
                .iter()
                .all(|entry| entry.kind() == ContributionKind::Instructions
                    && entry.trust() == Trust::Trusted)
        );

        for invalid in [
            json!({"v":1,"op":"skill.contribute.v1"}),
            json!({"v":1,"op":"skill.contribute.v1","skill":{"id":"../escape","body":"bad"}}),
            json!({"v":1,"op":"skill.contribute.v1","instructions":"ok","extra":true}),
            json!({"v":1,"op":"skill.contribute.v1","instructions":"ok","expires_in_ms":0}),
        ] {
            assert!(parse_skill_response(&invalid).is_err());
        }
        let oversized = json!({
            "v": 1,
            "op": "skill.contribute.v1",
            "instructions": "x".repeat(MAX_INSTRUCTIONS_BYTES + 1)
        });
        assert!(parse_skill_response(&oversized).is_err());
    }

    #[test]
    fn review_reply_mapping_is_closed_and_fails_closed_on_malformed_shapes() {
        assert_eq!(
            parse_review_response(&json!({"v":1,"op":"review.result.v1","action":"continue"}))
                .unwrap(),
            HookOutcome::Continue
        );
        assert_eq!(
            parse_review_response(&json!({
                "v":1,"op":"review.result.v1","action":"suggest","text":"validate the tests"
            }))
            .unwrap(),
            HookOutcome::Suggest {
                text: "validate the tests".into()
            }
        );
        match parse_review_response(&json!({
            "v":1,"op":"review.result.v1","action":"deny","reason":"missing validation"
        }))
        .unwrap()
        {
            HookOutcome::Deny { reason } => assert_eq!(reason.as_str(), "missing validation"),
            other => panic!("unexpected outcome: {other:?}"),
        }
        for invalid in [
            json!({"v":1,"op":"review.result.v1","action":"allow"}),
            json!({"v":1,"op":"review.result.v1","action":"continue","text":"extra"}),
            json!({"v":1,"op":"review.result.v1","action":"suggest"}),
            json!({"v":1,"op":"review.result.v1","action":"deny","reason":"bad\nline"}),
            json!({"v":1,"op":"review.result.v1","action":"suggest","text":"x".repeat(2048)}),
            json!({"v":1,"op":"review.result.v1","action":"continue","op_extra":1}),
        ] {
            assert_eq!(
                parse_review_response(&invalid).unwrap_err(),
                HookFailure::Invalid
            );
        }
    }

    #[test]
    fn profile_response_intersects_host_caller_and_pinned_model() {
        let view = GrantView {
            principal: "principal".into(),
            generation: 7,
            project: "default".into(),
            models: vec!["m".into()],
            read_only: true,
            operations: Vec::new(),
            max_sessions: 1,
            max_runs: 1,
            accepted_runs: 0,
        };
        let peer = FakePeer::new().grant(CAP_PROFILE).reply(
            CAP_PROFILE,
            json!({
                "v":1,
                "op":"profile.constraints.v1",
                "id":"review",
                "read_only":false,
                "delegate":true,
                "tools":["host_read"],
                "model":"m"
            }),
        );
        let binding = binding();
        let resolved = resolve_from_peer(&peer, &binding, &view, "review", "m").expect("resolves");
        assert!(
            resolved.read_only(),
            "external false cannot clear the host read-only ceiling"
        );
        assert!(!resolved.delegate(), "external delegate cannot be enabled");
        assert_eq!(resolved.identity().as_str(), "review");
        assert_eq!(resolved.model(), "m");
        assert_eq!(
            resolved
                .tools()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["host_read"]
        );

        let calls = peer.calls();
        assert_eq!(calls, [CAP_PROFILE.to_owned()]);

        let denied = |peer: &FakePeer, view: &GrantView, profile: &str, model: &str| {
            resolve_from_peer(peer, &binding, view, profile, model).is_none()
        };
        assert!(denied(&peer, &view, "other", "m"));
        assert!(denied(&peer, &view, "review", "other"));
        let mut wrong = view.clone();
        wrong.project = "other".into();
        assert!(denied(&peer, &wrong, "review", "m"));
        let late_host_tool = FakePeer::new().grant(CAP_PROFILE).reply(
            CAP_PROFILE,
            json!({
                "v":1,"op":"profile.constraints.v1","id":"review","read_only":true,
                "delegate":false,"tools":["late_tool"]
            }),
        );
        let late = resolve_from_peer(&late_host_tool, &binding, &view, "review", "m")
            .expect("a host tool installed later still fits the allowlist");
        assert_eq!(
            late.tools().iter().map(String::as_str).collect::<Vec<_>>(),
            ["late_tool"]
        );
        let invalid_tool = FakePeer::new().grant(CAP_PROFILE).reply(
            CAP_PROFILE,
            json!({
                "v":1,"op":"profile.constraints.v1","id":"review","read_only":true,
                "delegate":false,"tools":["bad id"]
            }),
        );
        assert!(denied(&invalid_tool, &view, "review", "m"));
        let malformed = FakePeer::new().grant(CAP_PROFILE).reply(
            CAP_PROFILE,
            json!({
                "v":1,"op":"profile.constraints.v1","id":"review","read_only":true,
                "delegate":false,"tools":[],"extra":true
            }),
        );
        assert!(denied(&malformed, &view, "review", "m"));
        peer.live.store(false, Ordering::SeqCst);
        assert!(denied(&peer, &view, "review", "m"));
        assert!(
            Binding::capture(&FakePeer {
                project: "other".into(),
                ..FakePeer::new()
            })
            .is_none()
        );
    }

    #[tokio::test]
    async fn context_and_skill_refresh_inject_bounded_contributions_and_clear_on_loss() {
        let peer = Arc::new(
            FakePeer::new()
                .grant(CAP_CONTEXT_READ)
                .grant(CAP_SKILL)
                .reply(
                    CAP_SKILL,
                    json!({
                        "v":1,"op":"skill.contribute.v1",
                        "instructions":"Review the result.",
                        "skill":{"id":"user:review","body":"Check evidence."}
                    }),
                )
                .reply(
                    CAP_CONTEXT_READ,
                    json!({
                        "v":1,"op":"context.read.v1",
                        "items":[{
                            "kind":"memory","key":"note","revision":1,
                            "content":"remember the retrieval fixture",
                            "priority":3,"expires_in_ms":60_000
                        }]
                    }),
                ),
        );
        let context = peer_context(Arc::clone(&peer));
        let (session, run) = ids();
        context.refresh(&run).await.unwrap();
        assert_eq!(
            peer.calls(),
            [CAP_SKILL.to_owned(), CAP_CONTEXT_READ.to_owned()]
        );
        let frames = ContextSource::select(&context, &session, &run, 10_000, 10_000);
        assert_eq!(
            frames.len(),
            3,
            "two trusted skill frames and one untrusted memory frame"
        );
        let trusted = frames
            .iter()
            .filter_map(|frame| match frame {
                ContextFrame::TrustedInstruction(text) => Some(text),
                ContextFrame::Data(_) => None,
            })
            .count();
        let data = frames
            .iter()
            .filter_map(|frame| match frame {
                ContextFrame::Data(text) => Some(text),
                ContextFrame::TrustedInstruction(_) => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(trusted, 2);
        assert_eq!(data.len(), 1);
        assert!(data[0].contains("remember the retrieval fixture"));
        assert!(data[0].contains("peer-read"));
        assert!(data[0].contains("\"trust\":\"untrusted\""));
        assert!(frames.iter().any(|frame| matches!(frame, ContextFrame::TrustedInstruction(text) if text.contains("instruction_authority\":true") && text.contains("user:review"))));

        peer.live.store(false, Ordering::SeqCst);
        assert!(
            ContextSource::select(&context, &session, &run, 10_000, 10_000).is_empty(),
            "loss withholds cached peer data before another callback"
        );
        assert_eq!(
            context.refresh(&run).await.unwrap_err(),
            HookFailure::Disconnected
        );
        assert!(ContextSource::select(&context, &session, &run, 10_000, 10_000).is_empty());
        peer.live.store(true, Ordering::SeqCst);
        context.refresh(&run).await.unwrap();
        assert_eq!(
            ContextSource::select(&context, &session, &run, 10_000, 10_000).len(),
            3
        );
    }

    #[tokio::test]
    async fn review_hook_calls_only_granted_capability_and_skips_tool_turns() {
        let peer = Arc::new(FakePeer::new().grant(CAP_REVIEW_RESULT).reply(
            CAP_REVIEW_RESULT,
            json!({"v":1,"op":"review.result.v1","action":"suggest","text":"validate"}),
        ));
        let context = peer_context(Arc::clone(&peer));
        let (session, run) = ids();
        assert_eq!(
            context
                .review(
                    &session,
                    &run,
                    HookReview::Turn {
                        requests_tools: true
                    }
                )
                .await
                .unwrap(),
            HookOutcome::Continue
        );
        assert!(
            peer.calls().is_empty(),
            "an intermediate tool turn has no result callback"
        );
        assert_eq!(
            context
                .review(
                    &session,
                    &run,
                    HookReview::Turn {
                        requests_tools: false
                    }
                )
                .await
                .unwrap(),
            HookOutcome::Suggest {
                text: "validate".into()
            }
        );
        assert_eq!(peer.calls(), [CAP_REVIEW_RESULT.to_owned()]);
        let child_session = SessionId::new("explore-child").unwrap();
        assert_eq!(
            context
                .review(
                    &child_session,
                    &run,
                    HookReview::Task(RunOutcome::Completed)
                )
                .await
                .unwrap(),
            HookOutcome::Suggest {
                text: "validate".into()
            }
        );
        peer.live.store(false, Ordering::SeqCst);
        assert_eq!(
            context
                .review(
                    &session,
                    &run,
                    HookReview::Turn {
                        requests_tools: false
                    }
                )
                .await
                .unwrap_err(),
            HookFailure::Disconnected
        );
    }

    #[tokio::test]
    async fn missing_capability_never_calls_peer_and_malformed_reply_clears_context() {
        let peer = Arc::new(FakePeer::new().grant(CAP_REVIEW_RESULT).reply(
            CAP_REVIEW_RESULT,
            json!({"v":1,"op":"review.result.v1","action":"allow"}),
        ));
        let context = peer_context(Arc::clone(&peer));
        let (session, run) = ids();
        assert_eq!(
            context
                .review(
                    &session,
                    &run,
                    HookReview::Turn {
                        requests_tools: false
                    }
                )
                .await
                .unwrap_err(),
            HookFailure::Invalid
        );
        assert_eq!(peer.calls(), [CAP_REVIEW_RESULT.to_owned()]);

        let peer = Arc::new(FakePeer::new().grant(CAP_CONTEXT_READ).reply(
            CAP_CONTEXT_READ,
            json!({"v":1,"op":"context.read.v1","items":[]}),
        ));
        let context = peer_context(Arc::clone(&peer));
        context.refresh(&run).await.unwrap();
        assert_eq!(peer.calls(), [CAP_CONTEXT_READ.to_owned()]);
        peer.replies.lock().expect("replies lockable").insert(
            CAP_CONTEXT_READ.to_owned(),
            json!({"v":1,"op":"context.read.v1"}),
        );
        assert_eq!(
            context.refresh(&run).await.unwrap_err(),
            HookFailure::Invalid
        );
        assert!(ContextSource::select(&context, &session, &run, 10_000, 10_000).is_empty());
    }
}
