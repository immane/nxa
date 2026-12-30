//! Minimal trusted external model catalog. A trusted host registers bounded
//! discovered models bound to live provider leases and may withdraw them; a
//! selection freezes one provider instance and refuses invocation/delivery
//! after lease revocation without falling back to another registration.

use std::collections::BTreeMap;
use std::sync::Arc;

use nxa_core::{
    AgentError, ContextManagementSettings, ContextWindowDiscovery, ErrorCategory, ModelRequest,
    ProviderCapabilities, ProviderContext, ProviderEvent, ProviderPort, ReasoningReplayPolicy,
    RetryGuidance, RunId,
};

pub const MAX_PROVIDERS: usize = 8;
pub const MAX_MODELS_PER_PROVIDER: usize = 32;
pub const MAX_CATALOG_MODELS: usize = 64;
pub const MAX_IDENTIFIER_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogError {
    Invalid,
    Limit,
    Conflict,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RegistrationId(u64);

impl RegistrationId {
    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }
}

/// Shared revocation handle for one registered provider connection.
#[derive(Clone, Debug, Default)]
pub struct ProviderLease {
    revoked: nxa_core::CancellationToken,
}

impl ProviderLease {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revoke(&self) {
        self.revoked.cancel();
    }

    #[must_use]
    pub fn is_revoked(&self) -> bool {
        self.revoked.is_cancelled()
    }
}

/// One discovered model and the provider adapter bound to it.
pub struct ModelOffer {
    pub id: String,
    pub provider: Arc<dyn ProviderPort + Send + Sync>,
}

impl ModelOffer {
    pub fn new(id: impl Into<String>, provider: Arc<dyn ProviderPort + Send + Sync>) -> Self {
        Self {
            id: id.into(),
            provider,
        }
    }
}

struct ProviderEntry {
    registration: RegistrationId,
    lease: ProviderLease,
    models: BTreeMap<String, Arc<dyn ProviderPort + Send + Sync>>,
}

/// Host-owned catalog. Registration and withdrawal are host API operations;
/// model IDs are unique across live registrations so selection is unambiguous.
pub struct ModelCatalog {
    providers: BTreeMap<String, ProviderEntry>,
    model_owners: BTreeMap<String, String>,
}

impl Default for ModelCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl ModelCatalog {
    #[must_use]
    pub fn new() -> Self {
        Self {
            providers: BTreeMap::new(),
            model_owners: BTreeMap::new(),
        }
    }

    /// Registers one trusted provider's bounded discovery result. The batch is
    /// capped at [`MAX_MODELS_PER_PROVIDER`], duplicate or invalid IDs fail,
    /// and a revoked lease is refused.
    pub fn register_provider(
        &mut self,
        provider_id: impl Into<String>,
        lease: ProviderLease,
        discovered: impl IntoIterator<Item = ModelOffer>,
    ) -> Result<RegistrationId, CatalogError> {
        let provider_id = provider_id.into();
        if !valid_identifier(&provider_id) {
            return Err(CatalogError::Invalid);
        }
        if lease.is_revoked() {
            return Err(CatalogError::Unavailable);
        }
        if self.providers.contains_key(&provider_id) {
            return Err(CatalogError::Conflict);
        }
        let mut models = BTreeMap::new();
        for offer in discovered {
            if !valid_identifier(&offer.id) {
                return Err(CatalogError::Invalid);
            }
            if models.len() >= MAX_MODELS_PER_PROVIDER {
                return Err(CatalogError::Limit);
            }
            if models.insert(offer.id, offer.provider).is_some() {
                return Err(CatalogError::Conflict);
            }
        }
        if models.is_empty() {
            return Err(CatalogError::Invalid);
        }
        if self.providers.len() >= MAX_PROVIDERS
            || self
                .model_owners
                .len()
                .checked_add(models.len())
                .is_none_or(|total| total > MAX_CATALOG_MODELS)
        {
            return Err(CatalogError::Limit);
        }
        if models
            .keys()
            .any(|model| self.model_owners.contains_key(model))
        {
            return Err(CatalogError::Conflict);
        }
        // A stale withdrawal from a replaced catalog must not revoke the
        // first provider in the new catalog. Never recycle an ID on overflow.
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let registration = RegistrationId(
            NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
                .map_err(|_| CatalogError::Limit)?,
        );
        for model in models.keys() {
            self.model_owners.insert(model.clone(), provider_id.clone());
        }
        self.providers.insert(
            provider_id,
            ProviderEntry {
                registration,
                lease,
                models,
            },
        );
        Ok(registration)
    }

    /// Withdraws one provider registration, removes its models from discovery
    /// and revokes its lease so already-frozen selections fail closed.
    pub fn withdraw(&mut self, registration: RegistrationId) -> bool {
        let Some(provider_id) = self
            .providers
            .iter()
            .find(|(_, entry)| entry.registration == registration)
            .map(|(provider_id, _)| provider_id.clone())
        else {
            return false;
        };
        let Some(entry) = self.providers.remove(&provider_id) else {
            return false;
        };
        for model in entry.models.keys() {
            if self.model_owners.get(model) == Some(&provider_id) {
                self.model_owners.remove(model);
            }
        }
        entry.lease.revoke();
        true
    }

    /// Freezes one model's exact provider instance and lease. There is no
    /// alias or replacement lookup after withdrawal or lease revocation.
    pub fn select(&self, model_id: &str) -> Result<FrozenProvider, CatalogError> {
        let provider_id = self
            .model_owners
            .get(model_id)
            .ok_or(CatalogError::Unavailable)?;
        let entry = self
            .providers
            .get(provider_id)
            .ok_or(CatalogError::Unavailable)?;
        if entry.lease.is_revoked() {
            return Err(CatalogError::Unavailable);
        }
        let provider = entry
            .models
            .get(model_id)
            .cloned()
            .ok_or(CatalogError::Unavailable)?;
        Ok(FrozenProvider {
            registration: entry.registration,
            provider_id: provider_id.clone(),
            model_id: model_id.to_owned(),
            lease: entry.lease.clone(),
            capabilities: provider.capabilities(),
            provider,
        })
    }

    pub fn model_ids(&self) -> impl Iterator<Item = &str> {
        self.model_owners.iter().filter_map(|(model, owner)| {
            self.providers
                .get(owner)
                .filter(|entry| !entry.lease.is_revoked())
                .map(|_| model.as_str())
        })
    }
}

/// Exact provider/model/lease choice frozen at admission.
#[derive(Clone)]
pub struct FrozenProvider {
    registration: RegistrationId,
    provider_id: String,
    model_id: String,
    lease: ProviderLease,
    capabilities: ProviderCapabilities,
    provider: Arc<dyn ProviderPort + Send + Sync>,
}

impl FrozenProvider {
    #[must_use]
    pub fn registration(&self) -> RegistrationId {
        self.registration
    }

    #[must_use]
    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }

    #[must_use]
    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    #[must_use]
    pub fn lease(&self) -> &ProviderLease {
        &self.lease
    }
}

fn revoked_event() -> ProviderEvent {
    ProviderEvent::Failed(
        AgentError::new(
            ErrorCategory::Unavailable,
            "trusted provider lease was revoked",
            RetryGuidance::DoNotRetry,
        )
        .expect("static lease revocation error"),
    )
}

impl ProviderPort for FrozenProvider {
    fn can_reduce_reasoning(&self, run: &RunId) -> bool {
        !self.lease.is_revoked() && self.provider.can_reduce_reasoning(run)
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    fn context_management(&self) -> ContextManagementSettings {
        self.provider.context_management()
    }

    fn context_management_for_run(
        &self,
    ) -> (ContextManagementSettings, Option<ContextWindowDiscovery>) {
        let (settings, discovery) = self.provider.context_management_for_run();
        let lease = self.lease.clone();
        let discovery: Option<ContextWindowDiscovery> = discovery.map(|discover| {
            Box::new(move || {
                if lease.is_revoked() {
                    return None;
                }
                discover().filter(|_| !lease.is_revoked())
            }) as ContextWindowDiscovery
        });
        (settings, discovery)
    }

    fn reasoning_replay_policy(&self) -> ReasoningReplayPolicy {
        self.provider.reasoning_replay_policy()
    }

    fn stream_summary(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
    ) -> Vec<ProviderEvent> {
        if self.lease.is_revoked() {
            return vec![revoked_event()];
        }
        let context = context.clone().with_dependency(self.lease.revoked.clone());
        let events = self.provider.stream_summary(request, &context);
        if self.lease.is_revoked() {
            vec![revoked_event()]
        } else {
            events
        }
    }

    fn stream_summary_with_sink(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Vec<ProviderEvent> {
        if self.lease.is_revoked() {
            return vec![revoked_event()];
        }
        let context = context.clone().with_dependency(self.lease.revoked.clone());
        let guarded = |event: ProviderEvent| {
            if context.check_active().is_ok() {
                sink(event);
            }
        };
        let events = self
            .provider
            .stream_summary_with_sink(request, &context, &guarded);
        if self.lease.is_revoked() {
            vec![revoked_event()]
        } else {
            events
        }
    }

    fn supports_incremental_summary_streaming(&self) -> bool {
        self.provider.supports_incremental_summary_streaming()
    }

    fn summary_max_output_tokens(&self) -> Option<u32> {
        self.provider.summary_max_output_tokens()
    }

    fn summary_max_output_tokens_for_run(&self, run: &RunId) -> Option<u32> {
        self.provider.summary_max_output_tokens_for_run(run)
    }

    fn summary_context_management(&self) -> Option<ContextManagementSettings> {
        self.provider.summary_context_management()
    }

    fn summary_context_management_for_run(&self, run: &RunId) -> Option<ContextManagementSettings> {
        self.provider.summary_context_management_for_run(run)
    }

    fn supports_native_compaction(&self) -> bool {
        self.provider.supports_native_compaction()
    }

    fn native_compaction(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
    ) -> Option<Vec<ProviderEvent>> {
        if self.lease.is_revoked() {
            return Some(vec![revoked_event()]);
        }
        let context = context.clone().with_dependency(self.lease.revoked.clone());
        let events = self.provider.native_compaction(request, &context);
        if self.lease.is_revoked() {
            Some(vec![revoked_event()])
        } else {
            events
        }
    }

    fn stream(&self, request: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
        if self.lease.is_revoked() {
            return vec![revoked_event()];
        }
        let context = context.clone().with_dependency(self.lease.revoked.clone());
        let events = self.provider.stream(request, &context);
        if self.lease.is_revoked() {
            vec![revoked_event()]
        } else {
            events
        }
    }

    fn stream_with_sink(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Vec<ProviderEvent> {
        if self.lease.is_revoked() {
            return vec![revoked_event()];
        }
        let context = context.clone().with_dependency(self.lease.revoked.clone());
        let guarded = |event: ProviderEvent| {
            if context.check_active().is_ok() {
                sink(event);
            }
        };
        let events = self.provider.stream_with_sink(request, &context, &guarded);
        if self.lease.is_revoked() {
            vec![revoked_event()]
        } else {
            events
        }
    }

    fn supports_incremental_streaming(&self) -> bool {
        self.provider.supports_incremental_streaming()
    }

    fn adapter_identity(&self) -> &str {
        self.provider.adapter_identity()
    }

    fn continuation_scope(&self, profile: &str) -> String {
        self.provider.continuation_scope(profile)
    }
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_IDENTIFIER_BYTES && !value.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use nxa_core::{CancellationToken, TurnId};

    struct FakeProvider {
        capabilities: ProviderCapabilities,
        events: Vec<ProviderEvent>,
        calls: AtomicUsize,
        sinked: AtomicUsize,
        saw_cancel: AtomicBool,
        revoke_on_call: Option<ProviderLease>,
        revoke_during_sink: Option<(usize, ProviderLease)>,
    }

    impl FakeProvider {
        fn new(events: Vec<ProviderEvent>) -> Self {
            Self {
                capabilities: ProviderCapabilities {
                    text: true,
                    streaming: true,
                    tool_calls: false,
                    structured_output: false,
                    usage_reporting: false,
                    max_context_items: None,
                    max_output_bytes: None,
                },
                events,
                calls: AtomicUsize::new(0),
                sinked: AtomicUsize::new(0),
                saw_cancel: AtomicBool::new(false),
                revoke_on_call: None,
                revoke_during_sink: None,
            }
        }
    }

    impl ProviderPort for FakeProvider {
        fn capabilities(&self) -> ProviderCapabilities {
            self.capabilities.clone()
        }

        fn stream(&self, _request: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.saw_cancel
                .store(context.is_cancelled(), Ordering::SeqCst);
            if let Some(lease) = &self.revoke_on_call {
                lease.revoke();
            }
            self.events.clone()
        }

        fn stream_with_sink(
            &self,
            _request: &ModelRequest,
            context: &ProviderContext,
            sink: &(dyn Fn(ProviderEvent) + Send + Sync),
        ) -> Vec<ProviderEvent> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            for (index, event) in self.events.iter().enumerate() {
                if event.is_terminal() {
                    continue;
                }
                if let Some((trigger, lease)) = &self.revoke_during_sink
                    && index == *trigger
                {
                    lease.revoke();
                    self.saw_cancel
                        .store(context.is_cancelled(), Ordering::SeqCst);
                }
                self.sinked.fetch_add(1, Ordering::SeqCst);
                sink(event.clone());
            }
            self.events.clone()
        }

        fn supports_incremental_streaming(&self) -> bool {
            true
        }

        fn adapter_identity(&self) -> &str {
            "fake-external"
        }
    }

    fn text(value: &str) -> ProviderEvent {
        ProviderEvent::TextDelta {
            item_key: "item-1".into(),
            text: value.into(),
        }
    }

    fn terminal() -> ProviderEvent {
        ProviderEvent::Failed(
            AgentError::new(
                ErrorCategory::Protocol,
                "fake turn ended",
                RetryGuidance::DoNotRetry,
            )
            .expect("fake error"),
        )
    }

    fn request() -> ModelRequest {
        ModelRequest::new(
            RunId::new("run-1").unwrap(),
            TurnId::new("turn-1").unwrap(),
            "profile",
            Vec::new(),
            None,
            1024,
        )
        .unwrap()
    }

    fn context() -> ProviderContext {
        ProviderContext::new(Duration::ZERO, false, None)
    }

    fn offered(provider: &Arc<FakeProvider>) -> ModelOffer {
        ModelOffer::new("m1", provider.clone())
    }

    #[test]
    fn catalog_bounds_discovery_and_withdrawal_revokes_frozen_selection() {
        let provider = Arc::new(FakeProvider::new(vec![text("old"), terminal()]));
        let mut catalog = ModelCatalog::new();
        let lease = ProviderLease::new();
        let registration = catalog
            .register_provider("ext-1", lease.clone(), [offered(&provider)])
            .unwrap();
        let mut other = ModelCatalog::new();
        other
            .register_provider("ext-1", ProviderLease::new(), [offered(&provider)])
            .unwrap();
        assert!(!other.withdraw(registration));
        assert!(other.select("m1").is_ok());
        assert_eq!(
            catalog.model_ids().collect::<Vec<_>>(),
            ["m1"],
            "bounded discovery exposes only registered model IDs"
        );
        assert_eq!(
            catalog
                .register_provider(
                    "ext-1",
                    ProviderLease::new(),
                    [ModelOffer::new("m2", provider.clone())]
                )
                .unwrap_err(),
            CatalogError::Conflict
        );
        assert_eq!(
            catalog
                .register_provider(
                    "other",
                    ProviderLease::new(),
                    [ModelOffer::new("m1", provider.clone())]
                )
                .unwrap_err(),
            CatalogError::Conflict
        );
        let provider_port: Arc<dyn ProviderPort + Send + Sync> = provider.clone();
        let too_many: Vec<_> = (0..=MAX_MODELS_PER_PROVIDER)
            .map(|index| ModelOffer::new(format!("model-{index}"), provider_port.clone()))
            .collect();
        assert_eq!(
            catalog
                .register_provider("too-many", ProviderLease::new(), too_many)
                .unwrap_err(),
            CatalogError::Limit
        );
        assert_eq!(
            catalog
                .register_provider("empty", ProviderLease::new(), [])
                .unwrap_err(),
            CatalogError::Invalid
        );

        let frozen = catalog.select("m1").unwrap();
        assert_eq!(frozen.provider_id(), "ext-1");
        assert_eq!(frozen.model_id(), "m1");
        assert_eq!(frozen.registration(), registration);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 0);

        lease.revoke();
        assert_eq!(catalog.select("m1").err(), Some(CatalogError::Unavailable));
        let revoked = frozen.stream(&request(), &context());
        assert_eq!(revoked.len(), 1);
        assert!(
            matches!(&revoked[0], ProviderEvent::Failed(e) if e.category() == ErrorCategory::Unavailable)
        );
        assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
        assert!(catalog.withdraw(registration));
        assert!(!catalog.withdraw(registration));
        assert_eq!(catalog.model_ids().count(), 0);

        // A replacement registration may serve future selections, while the
        // old frozen selection stays permanently bound to its revoked lease.
        let replacement = Arc::new(FakeProvider::new(vec![text("new"), terminal()]));
        catalog
            .register_provider(
                "ext-2",
                ProviderLease::new(),
                [ModelOffer::new("m1", replacement.clone())],
            )
            .unwrap();
        let fresh = catalog.select("m1").unwrap();
        let events = fresh.stream(&request(), &context());
        assert_eq!(events[0], text("new"));
        assert_eq!(replacement.calls.load(Ordering::SeqCst), 1);
        let old = frozen.stream(&request(), &context());
        assert!(matches!(&old[0], ProviderEvent::Failed(_)));
        assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn frozen_selection_forwards_streaming_cancellation_and_delivery_checks() {
        let provider = Arc::new(FakeProvider::new(vec![text("a"), text("b"), terminal()]));
        let mut catalog = ModelCatalog::new();
        catalog
            .register_provider("ext-1", ProviderLease::new(), [offered(&provider)])
            .unwrap();
        let frozen = catalog.select("m1").unwrap();
        let original = provider.events.clone();
        assert!(frozen.supports_incremental_streaming());
        assert_eq!(frozen.adapter_identity(), "fake-external");
        assert!(frozen.capabilities().streaming);

        let events = frozen.stream(&request(), &context());
        assert_eq!(events, original);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
        assert!(!provider.saw_cancel.load(Ordering::SeqCst));

        let token = CancellationToken::new();
        token.cancel();
        let cancelled = ProviderContext::new(Duration::ZERO, false, None)
            .with_control(token, Instant::now() + Duration::from_secs(60));
        let _ = frozen.stream(&request(), &cancelled);
        assert!(
            provider.saw_cancel.load(Ordering::SeqCst),
            "existing provider cancellation context is forwarded unchanged"
        );
    }

    #[test]
    fn delivery_stops_at_revocation_without_forwarding_later_events() {
        let lease = ProviderLease::new();
        let provider = Arc::new(FakeProvider {
            revoke_during_sink: Some((1, lease.clone())),
            ..FakeProvider::new(vec![text("first"), text("second"), terminal()])
        });
        let mut catalog = ModelCatalog::new();
        catalog
            .register_provider("ext-1", lease, [offered(&provider)])
            .unwrap();
        let frozen = catalog.select("m1").unwrap();
        let delivered = Mutex::new(Vec::new());
        let events = frozen.stream_with_sink(&request(), &context(), &|event| {
            delivered.lock().unwrap().push(event);
        });
        assert_eq!(
            delivered.lock().unwrap().as_slice(),
            &[text("first")],
            "revocation suppresses delivery of later provisional events"
        );
        assert!(provider.saw_cancel.load(Ordering::SeqCst));
        assert_eq!(events.len(), 1);
        assert!(
            matches!(&events[0], ProviderEvent::Failed(e) if e.category() == ErrorCategory::Unavailable)
        );
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
        assert_eq!(provider.sinked.load(Ordering::SeqCst), 2);

        let before = frozen.stream(&request(), &context());
        assert!(matches!(&before[0], ProviderEvent::Failed(_)));
        assert_eq!(
            provider.calls.load(Ordering::SeqCst),
            1,
            "revoked selection is not invoked again"
        );
    }
}
