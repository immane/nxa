use super::*;

fn authority() -> AuthorityContext {
    AuthorityContext {
        principal: "principal-1".into(),
        installation: "install-1".into(),
        connection: "conn-1".into(),
        epoch: 1,
        grant_generation: 4,
        project: "project-1".into(),
        budget_owner: "owner-1".into(),
    }
}

fn provider() -> ProviderBinding {
    ProviderBinding {
        principal: "provider-1".into(),
        installation: "install-2".into(),
        connection: "conn-2".into(),
        epoch: 2,
        grant_generation: 5,
        designated: true,
        capability_granted: true,
    }
}

fn binding() -> DecisionBinding {
    DecisionBinding {
        initiator: authority(),
        provider: provider(),
        session: "session-1".into(),
        run: "run-1".into(),
        call: "call-1".into(),
        tool: "host_exec".into(),
        tool_revision: "rev-1".into(),
        arguments_digest: normalized_arguments_digest(br#"{"argv":["true"]}"#),
        scope: "project-read".into(),
        policy_revision: 7,
        operation: "tool.execute".into(),
        dependencies: vec![
            DependencyBinding {
                kind: "policy".into(),
                id: "default".into(),
                revision: "rev-7".into(),
            },
            DependencyBinding {
                kind: "parent".into(),
                id: "grant-1".into(),
                revision: "rev-2".into(),
            },
        ],
    }
}

fn request(id: &str) -> DecisionRequest {
    DecisionRequest {
        id: id.into(),
        tool: "host_exec".into(),
        action: ToolAction::Execute,
        resources: vec!["workspace-1".into()],
        effects: vec![
            DecisionEffect::Process,
            DecisionEffect::Read,
            DecisionEffect::Write,
        ],
        context_ref: None,
        preview: "Run tests".into(),
        timeout_ms: 5_000,
    }
}

fn facts() -> PolicyFacts {
    PolicyFacts {
        hard_denied: false,
        read_only: false,
        action: ToolAction::Mutate,
        approval_required: true,
        approval_policy: ApprovalPolicy::External,
        operator_available: true,
        human_only: false,
        externally_delegated: true,
        provider: ProviderReadiness::Available,
    }
}

fn new_pending(now_ms: u64) -> PendingDecision {
    PendingDecision::bind(
        PendingDecisionSpec::new(request("d1"), binding(), now_ms + 10_000),
        now_ms,
    )
    .expect("valid pending binding")
}

fn allow() -> DecisionReply {
    DecisionReply::new("d1", DecisionValue::Allow, None).expect("valid reply")
}

#[test]
fn policy_routing_follows_first_matching_candidate_row() {
    let mut case = facts();
    case.hard_denied = true;
    case.read_only = true;
    case.action = ToolAction::Read;
    case.approval_required = false;
    assert_eq!(
        route_policy(&case),
        PolicyRoute::Deny(DenialReason::HardDenied)
    );

    let mut case = facts();
    case.read_only = true;
    case.action = ToolAction::Mutate;
    case.approval_required = false;
    assert_eq!(
        route_policy(&case),
        PolicyRoute::Deny(DenialReason::ReadOnly)
    );

    let mut case = facts();
    case.read_only = true;
    case.action = ToolAction::Read;
    case.approval_required = true;
    assert_eq!(
        route_policy(&case),
        PolicyRoute::Deny(DenialReason::ReadOnly)
    );

    let mut case = facts();
    case.read_only = true;
    case.action = ToolAction::Unknown;
    case.approval_required = false;
    assert_eq!(
        route_policy(&case),
        PolicyRoute::Deny(DenialReason::ReadOnly)
    );

    let mut case = facts();
    case.read_only = true;
    case.action = ToolAction::Read;
    case.approval_required = false;
    assert_eq!(route_policy(&case), PolicyRoute::Proceed);

    let mut case = facts();
    case.approval_required = false;
    case.approval_policy = ApprovalPolicy::Deny;
    assert_eq!(route_policy(&case), PolicyRoute::Proceed);

    let mut case = facts();
    case.approval_policy = ApprovalPolicy::Deny;
    assert_eq!(
        route_policy(&case),
        PolicyRoute::Deny(DenialReason::PolicyDeny)
    );

    let mut case = facts();
    case.approval_policy = ApprovalPolicy::Manual;
    case.operator_available = false;
    assert_eq!(
        route_policy(&case),
        PolicyRoute::Deny(DenialReason::OperatorUnavailable)
    );
    case.operator_available = true;
    assert_eq!(route_policy(&case), PolicyRoute::AskOperator);

    let mut case = facts();
    assert_eq!(route_policy(&case), PolicyRoute::AskDecisionProvider);
    case.human_only = true;
    assert_eq!(
        route_policy(&case),
        PolicyRoute::Deny(DenialReason::HumanOnly)
    );
    case.human_only = false;
    case.externally_delegated = false;
    assert_eq!(
        route_policy(&case),
        PolicyRoute::Deny(DenialReason::NotDelegated)
    );
    case.externally_delegated = true;
    case.provider = ProviderReadiness::Unauthorized;
    assert_eq!(
        route_policy(&case),
        PolicyRoute::Deny(DenialReason::ProviderUnauthorized)
    );
    case.provider = ProviderReadiness::Unavailable;
    assert_eq!(
        route_policy(&case),
        PolicyRoute::Deny(DenialReason::ProviderUnavailable)
    );
}

#[test]
fn binding_clamps_timeout_deadline_and_validates_provider_and_evidence() {
    let now = 100;
    let pending = PendingDecision::bind(
        PendingDecisionSpec::new(request("d1"), binding(), 1_000),
        now,
    )
    .expect("valid binding");
    assert_eq!(pending.expires_at_ms(), 1_000);
    assert_eq!(pending.request().timeout_ms, 900);
    assert_eq!(pending.remaining_timeout_ms(999), Some(1));
    assert_eq!(pending.remaining_timeout_ms(1_000), None);
    assert!(pending.is_expired(1_000));

    let mut bad = request("d2");
    bad.timeout_ms = MAX_TIMEOUT_MS + 1;
    assert_eq!(
        PendingDecision::bind(PendingDecisionSpec::new(bad, binding(), now + 1_000), now,)
            .unwrap_err(),
        BindError::InvalidRequest
    );

    let mut spec = PendingDecisionSpec::new(request("d3"), binding(), now + 10);
    spec.request.timeout_ms = MAX_TIMEOUT_MS;
    let capped = PendingDecision::bind(spec, now).expect("valid");
    assert_eq!(capped.request().timeout_ms, 10);
    assert_eq!(capped.expires_at_ms(), now + 10);

    assert_eq!(
        PendingDecision::bind(PendingDecisionSpec::new(request("d4"), binding(), now), now,)
            .unwrap_err(),
        BindError::Expired
    );

    let mut spec = PendingDecisionSpec::new(request("d5"), binding(), now + 10);
    spec.evidence = EvidenceState::Insufficient;
    assert_eq!(
        PendingDecision::bind(spec, now).unwrap_err(),
        BindError::InsufficientEvidence
    );

    let mut spec = PendingDecisionSpec::new(
        DecisionRequest {
            context_ref: Some("ctx-1".into()),
            ..request("d6")
        },
        binding(),
        now + 10,
    );
    assert_eq!(
        PendingDecision::bind(spec.clone(), now).unwrap_err(),
        BindError::ContextUnavailable
    );
    spec.context_access_granted = true;
    assert!(PendingDecision::bind(spec, now).is_ok());

    let mut unauthorized = binding();
    unauthorized.provider.designated = false;
    assert_eq!(
        PendingDecision::bind(
            PendingDecisionSpec::new(request("d7"), unauthorized, now + 10),
            now,
        )
        .unwrap_err(),
        BindError::ProviderUnauthorized
    );
}

#[test]
fn request_validation_enforces_closed_schema_bounds_and_output_shape() {
    let invalid_requests: &[fn(&mut DecisionRequest)] = &[
        |r| r.id = "/private/file".into(),
        |r| r.tool = "bad tool".into(),
        |r| r.resources = vec!["/private/file".into()],
        |r| r.resources = vec!["r1".into(), "r1".into()],
        |r| {
            r.resources = (0..=MAX_RESOURCES)
                .map(|index| format!("r{index}"))
                .collect();
        },
        |r| r.effects = Vec::new(),
        |r| r.effects = vec![DecisionEffect::Read, DecisionEffect::Read],
        |r| r.context_ref = Some("bad/ctx".into()),
        |r| r.preview = String::new(),
        |r| r.preview = "x".repeat(MAX_PREVIEW_CHARS + 1),
        |r| r.timeout_ms = 0,
    ];
    for mutate in invalid_requests {
        let mut bad = request("d1");
        mutate(&mut bad);
        assert_eq!(
            PendingDecision::bind(PendingDecisionSpec::new(bad, binding(), 1_000), 0,).unwrap_err(),
            BindError::InvalidRequest
        );
    }

    let mut mismatch = binding();
    mismatch.tool = "host_read".into();
    assert_eq!(
        PendingDecision::bind(PendingDecisionSpec::new(request("d1"), mismatch, 1_000), 0,)
            .unwrap_err(),
        BindError::InvalidRequest
    );

    let value = request("d1").to_json();
    assert_eq!(value["id"], "d1");
    assert_eq!(value["action"], "execute");
    assert_eq!(value["timeout_ms"], 5_000);
    assert_eq!(value["effects"][0], "process");
    assert!(value.get("context_ref").is_none());

    let with_context = DecisionRequest {
        context_ref: Some("ctx-1".into()),
        ..request("d1")
    };
    assert_eq!(with_context.to_json()["context_ref"], "ctx-1");
}

#[test]
fn dependencies_are_canonical_and_invalid_duplicates_are_rejected() {
    let mut first = binding();
    first.dependencies = vec![
        DependencyBinding {
            kind: "tool".into(),
            id: "host_exec".into(),
            revision: "rev-3".into(),
        },
        DependencyBinding {
            kind: "policy".into(),
            id: "default".into(),
            revision: "rev-7".into(),
        },
    ];
    let mut second = binding();
    second.dependencies = first.dependencies.iter().rev().cloned().collect();
    let one = PendingDecision::bind(PendingDecisionSpec::new(request("d1"), first, 100), 0)
        .expect("valid");
    let two = PendingDecision::bind(PendingDecisionSpec::new(request("d2"), second, 100), 0)
        .expect("valid");
    assert_eq!(one.binding().dependencies, two.binding().dependencies);

    let mut duplicate = binding();
    duplicate.dependencies.push(DependencyBinding {
        kind: "policy".into(),
        id: "default".into(),
        revision: "rev-8".into(),
    });
    assert_eq!(
        PendingDecision::bind(PendingDecisionSpec::new(request("d3"), duplicate, 100), 0,)
            .unwrap_err(),
        BindError::InvalidDependency
    );
}

#[test]
fn valid_allow_is_one_shot_and_second_resolution_denies() {
    let mut pending = new_pending(100);
    let outcome = pending.resolve(200, &allow(), &CurrentState::healthy(binding()));
    let GateOutcome::Allow(authorization) = outcome else {
        panic!("allow authorizes once");
    };
    assert_eq!(authorization.decision_id(), "d1");
    assert_eq!(authorization.record().source, DecisionSource::Provider);
    assert_eq!(authorization.record().outcome, DecisionOutcome::Allowed);
    assert_eq!(
        authorization.record().reason.code(),
        OutcomeReason::AllowedProvider
    );
    assert!(pending.is_settled());

    let second = pending.resolve(201, &allow(), &CurrentState::healthy(binding()));
    let GateOutcome::Deny(record) = second else {
        panic!("second resolution must deny");
    };
    assert_eq!(record.outcome, DecisionOutcome::Denied);
    assert_eq!(record.source, DecisionSource::Engine);
    assert_eq!(
        record.reason.code(),
        OutcomeReason::Denied(DenialReason::AlreadySettled)
    );
}

#[test]
fn provider_deny_and_unsafe_reason_are_redacted_and_settle() {
    let mut pending = new_pending(100);
    let reply = DecisionReply::new(
        "d1",
        DecisionValue::Deny,
        Some("Denied \u{1b}[31m /private/key token=abc123 ghp_1234567890secret "),
    )
    .expect("bounded reply");
    let detail = reply.reason().expect("redacted detail");
    assert!(!detail.contains('\u{1b}'));
    assert!(!detail.contains("/private"));
    assert!(!detail.contains("token"));
    assert!(!detail.contains("ghp_"));
    assert!(detail.contains("[path]"));
    assert!(detail.contains("[redacted]"));

    let outcome = pending.resolve(200, &reply, &CurrentState::healthy(binding()));
    let GateOutcome::Deny(record) = outcome else {
        panic!("provider deny must deny");
    };
    assert_eq!(record.source, DecisionSource::Provider);
    assert_eq!(record.outcome, DecisionOutcome::Denied);
    assert_eq!(
        record.reason.code(),
        OutcomeReason::Denied(DenialReason::ProviderDenied)
    );
    assert_eq!(record.reason.detail(), Some(detail));

    let retry = pending.resolve(201, &allow(), &CurrentState::healthy(binding()));
    assert!(!retry.is_allowed());

    let long = "a".repeat(MAX_REASON_CHARS + 1);
    assert_eq!(
        DecisionReply::new("d1", DecisionValue::Allow, Some(&long)).unwrap_err(),
        ReplyError::InvalidReason
    );
    assert_eq!(
        DecisionReply::new("d1", DecisionValue::Allow, Some("")).unwrap_err(),
        ReplyError::InvalidReason
    );
}

#[test]
fn safe_reason_redacts_controls_bidi_paths_secrets_and_caps_length() {
    let reason = SafeReason::with_detail(
        OutcomeReason::Denied(DenialReason::ProviderDenied),
        Some("ok\u{202e}\n/secret/file sk-abcdef123456 password:hunter2"),
    );
    let detail = reason.detail().expect("detail");
    assert!(!detail.contains('\u{202e}'));
    assert!(!detail.contains('\n'));
    assert!(!detail.contains("/secret"));
    assert!(!detail.contains("sk-"));
    assert!(!detail.contains("hunter2"));
    assert_eq!(
        reason.code(),
        OutcomeReason::Denied(DenialReason::ProviderDenied)
    );

    let capped = SafeReason::with_detail(
        OutcomeReason::Denied(DenialReason::ProviderDenied),
        Some(&"word ".repeat(200)),
    );
    assert!(capped.detail().unwrap().chars().count() <= MAX_REASON_CHARS);
    assert_eq!(
        super::redact_reason("[path] [redacted]"),
        "[path] [redacted]",
        "redaction is idempotent for already-redacted tokens"
    );
}

#[test]
fn reply_json_parsing_is_closed_and_validates_bounds() {
    let allow = DecisionReply::parse_json(br#"{"id":"d1","decision":"allow","reason":"safe"}"#)
        .expect("valid");
    assert_eq!(allow.id(), "d1");
    assert_eq!(allow.decision(), DecisionValue::Allow);
    assert_eq!(allow.reason(), Some("safe"));

    let deny = DecisionReply::parse_json(br#"{"id":"d2","decision":"deny"}"#).expect("valid");
    assert_eq!(deny.decision(), DecisionValue::Deny);
    assert_eq!(deny.reason(), None);

    for (bytes, error) in [
        (
            br#"{"id":"d1","id":"d1","decision":"allow"}"#.as_slice(),
            ReplyError::Malformed,
        ),
        (
            br#"{"id":"d1","decision":"allow","extra":true}"#.as_slice(),
            ReplyError::UnknownField,
        ),
        (
            br#"{"id":"d1","decision":"allow-session"}"#.as_slice(),
            ReplyError::InvalidDecision,
        ),
        (
            br#"{"id":"/private","decision":"allow"}"#.as_slice(),
            ReplyError::InvalidId,
        ),
        (
            br#"{"id":"d1","decision":"allow","reason":""}"#.as_slice(),
            ReplyError::InvalidReason,
        ),
        (
            br#"{"id":"d1","decision":"allow","reason":3}"#.as_slice(),
            ReplyError::InvalidReason,
        ),
        (
            br#"{"id":"d1","decision":"allow"} trailing"#.as_slice(),
            ReplyError::Malformed,
        ),
        (br#"[]"#.as_slice(), ReplyError::Malformed),
        (b"\xff", ReplyError::Malformed),
    ] {
        assert_eq!(DecisionReply::parse_json(bytes).unwrap_err(), error);
    }
    let escaped = DecisionReply::parse_json(br#"{"id":"d1","decision":"deny","reason":"why"}"#)
        .expect("valid");
    assert_eq!(escaped.reason(), Some("why"));
    assert_eq!(ReplyError::InvalidId.denial_reason(), DenialReason::WrongId);
    assert_eq!(
        ReplyError::UnknownField.denial_reason(),
        DenialReason::MalformedReply
    );
}

#[test]
fn expiry_wrong_id_and_malformed_reply_fail_closed() {
    let mut pending = new_pending(100);
    let outcome = pending.resolve(5_100, &allow(), &CurrentState::healthy(binding()));
    assert_eq!(
        outcome.record().reason.code(),
        OutcomeReason::Denied(DenialReason::Expired)
    );

    let mut pending = new_pending(100);
    let wrong = DecisionReply::new("d2", DecisionValue::Allow, None).expect("valid");
    let outcome = pending.resolve(200, &wrong, &CurrentState::healthy(binding()));
    assert!(!outcome.is_allowed());
    assert_eq!(
        outcome.record().reason.code(),
        OutcomeReason::Denied(DenialReason::WrongId)
    );

    let malformed =
        DecisionReply::parse_json(br#"{"id":"d1","decision":"allow","extra":1}"#).unwrap_err();
    let record = DecisionRecord::denied("d1", DecisionSource::Engine, malformed.denial_reason());
    assert_eq!(
        record.reason.code(),
        OutcomeReason::Denied(DenialReason::MalformedReply)
    );
}

#[test]
fn changed_dependencies_each_deny_without_dispatch() {
    let base = binding();
    type DecisionMutation = Box<dyn Fn(&mut DecisionBinding)>;
    let cases: Vec<(DecisionMutation, DenialReason)> = vec![
        (
            Box::new(|b| b.initiator.epoch += 1),
            DenialReason::ChangedAuthority,
        ),
        (
            Box::new(|b| b.initiator.project = "project-2".into()),
            DenialReason::ChangedProject,
        ),
        (
            Box::new(|b| b.initiator.budget_owner = "owner-2".into()),
            DenialReason::ChangedBudgetOwner,
        ),
        (
            Box::new(|b| b.provider.epoch += 1),
            DenialReason::ChangedProvider,
        ),
        (
            Box::new(|b| b.provider.capability_granted = false),
            DenialReason::ProviderUnauthorized,
        ),
        (
            Box::new(|b| b.session = "session-2".into()),
            DenialReason::ChangedSession,
        ),
        (
            Box::new(|b| b.run = "run-2".into()),
            DenialReason::ChangedRun,
        ),
        (
            Box::new(|b| b.call = "call-2".into()),
            DenialReason::ChangedCall,
        ),
        (
            Box::new(|b| b.tool_revision = "rev-2".into()),
            DenialReason::ChangedTool,
        ),
        (
            Box::new(|b| b.arguments_digest = normalized_arguments_digest(b"changed")),
            DenialReason::ChangedArguments,
        ),
        (
            Box::new(|b| b.scope = "other-scope".into()),
            DenialReason::ChangedScope,
        ),
        (
            Box::new(|b| b.policy_revision += 1),
            DenialReason::ChangedPolicy,
        ),
        (
            Box::new(|b| b.operation = "tool.other".into()),
            DenialReason::ChangedOperation,
        ),
        (
            Box::new(|b| b.dependencies[0].revision = "rev-99".into()),
            DenialReason::ChangedDependencies,
        ),
    ];
    for (mutate, expected) in cases {
        let mut changed = base.clone();
        mutate(&mut changed);
        let mut pending = new_pending(100);
        let outcome = pending.resolve(200, &allow(), &CurrentState::healthy(changed));
        let GateOutcome::Deny(record) = outcome else {
            panic!("changed dependency must deny: {expected}");
        };
        assert_eq!(
            record.reason.code(),
            OutcomeReason::Denied(expected),
            "expected {expected}"
        );
        assert_eq!(record.source, DecisionSource::Engine);
    }
}

#[test]
fn revocation_cancellation_disconnect_evidence_context_and_budget_deny() {
    let base = binding();
    type StateMutation = Box<dyn Fn(&mut CurrentState)>;
    let cases: Vec<(StateMutation, DenialReason)> = vec![
        (
            Box::new(|s| s.initiator_revoked = true),
            DenialReason::InitiatorRevoked,
        ),
        (
            Box::new(|s| s.provider_revoked = true),
            DenialReason::ProviderRevoked,
        ),
        (Box::new(|s| s.cancelled = true), DenialReason::Cancelled),
        (
            Box::new(|s| s.disconnected = true),
            DenialReason::Disconnected,
        ),
        (
            Box::new(|s| s.evidence = EvidenceState::Insufficient),
            DenialReason::InsufficientEvidence,
        ),
        (
            Box::new(|s| s.budget_available = false),
            DenialReason::BudgetUnavailable,
        ),
    ];
    for (mutate, expected) in cases {
        let mut current = CurrentState::healthy(base.clone());
        mutate(&mut current);
        let mut pending = new_pending(100);
        let outcome = pending.resolve(200, &allow(), &current);
        let GateOutcome::Deny(record) = outcome else {
            panic!("must deny: {expected}");
        };
        assert_eq!(record.reason.code(), OutcomeReason::Denied(expected));
    }

    let mut context_request = request("d1");
    context_request.context_ref = Some("ctx-1".into());
    let mut spec = PendingDecisionSpec::new(context_request, base.clone(), 10_000);
    spec.context_access_granted = true;
    let mut pending = PendingDecision::bind(spec, 100).expect("valid");
    let mut current = CurrentState::healthy(base);
    current.context_access_granted = false;
    let outcome = pending.resolve(200, &allow(), &current);
    assert_eq!(
        outcome.record().reason.code(),
        OutcomeReason::Denied(DenialReason::ContextUnavailable)
    );

    let mut pending = new_pending(100);
    let mut current = CurrentState::healthy(binding());
    current.initiator_revoked = true;
    let outcome = pending.resolve(200, &allow(), &current);
    assert!(!outcome.is_allowed());
}

#[test]
fn abort_settles_as_engine_denial_once() {
    let mut pending = new_pending(100);
    let record = pending.abort(DenialReason::Cancelled);
    assert_eq!(record.source, DecisionSource::Engine);
    assert_eq!(record.outcome, DecisionOutcome::Denied);
    assert_eq!(
        record.reason.code(),
        OutcomeReason::Denied(DenialReason::Cancelled)
    );
    assert_eq!(
        pending.abort(DenialReason::Disconnected).reason.code(),
        OutcomeReason::Denied(DenialReason::AlreadySettled)
    );
}

#[test]
fn gate_enforces_unique_active_ids_resolves_by_id_and_bounds_capacity() {
    let mut gate = DecisionGate::new();
    let bound_request = gate
        .bind(
            PendingDecisionSpec::new(request("d1"), binding(), 10_000),
            100,
        )
        .expect("binds");
    assert_eq!(bound_request.timeout_ms, 5_000);
    assert_eq!(gate.len(), 1);

    assert_eq!(
        gate.bind(
            PendingDecisionSpec::new(request("d1"), binding(), 10_000),
            100,
        )
        .unwrap_err(),
        BindError::DuplicateId
    );

    let stale = DecisionReply::new("unknown", DecisionValue::Allow, None).expect("valid");
    let outcome = gate.resolve(200, &stale, &CurrentState::healthy(binding()));
    assert_eq!(
        outcome.record().reason.code(),
        OutcomeReason::Denied(DenialReason::Stale)
    );
    assert_eq!(gate.len(), 1, "unrelated pending binding remains");

    let outcome = gate.resolve(200, &allow(), &CurrentState::healthy(binding()));
    assert!(outcome.is_allowed());
    assert!(gate.is_empty());

    let duplicate = gate.resolve(201, &allow(), &CurrentState::healthy(binding()));
    assert_eq!(
        duplicate.record().reason.code(),
        OutcomeReason::Denied(DenialReason::Stale)
    );

    for index in 1..=MAX_PENDING {
        gate.bind(
            PendingDecisionSpec::new(request(&format!("p{index}")), binding(), 10_000),
            100,
        )
        .expect("capacity available");
    }
    assert_eq!(
        gate.bind(
            PendingDecisionSpec::new(request("overflow"), binding(), 10_000),
            100,
        )
        .unwrap_err(),
        BindError::Capacity
    );
    let aborted = gate
        .abort("p1", DenialReason::ProviderRevoked)
        .expect("pending removed");
    assert_eq!(
        aborted.reason.code(),
        OutcomeReason::Denied(DenialReason::ProviderRevoked)
    );
    assert!(gate.abort("missing", DenialReason::Disconnected).is_none());
}

#[test]
fn provider_readiness_and_bind_errors_are_safe() {
    let mut provider = provider();
    assert_eq!(provider.readiness(true), ProviderReadiness::Available);
    assert_eq!(provider.readiness(false), ProviderReadiness::Unavailable);
    provider.capability_granted = false;
    assert_eq!(provider.readiness(true), ProviderReadiness::Unauthorized);
    assert!(!provider.is_authorized());

    for error in [
        BindError::InvalidRequest,
        BindError::InvalidBinding,
        BindError::InvalidDependency,
        BindError::ProviderUnauthorized,
        BindError::InsufficientEvidence,
        BindError::ContextUnavailable,
        BindError::Expired,
        BindError::DuplicateId,
        BindError::Capacity,
    ] {
        let reason = error.safe_reason();
        assert_eq!(reason.detail(), None);
        assert!(matches!(reason.code(), OutcomeReason::Denied(_)));
    }
    assert_eq!(
        BindError::InsufficientEvidence.denial_reason(),
        DenialReason::InsufficientEvidence
    );
}

#[test]
fn allowed_record_constructor_exposes_only_safe_codes() {
    for (source, expected) in [
        (DecisionSource::Policy, OutcomeReason::AllowedDirect),
        (DecisionSource::Operator, OutcomeReason::AllowedOperator),
        (DecisionSource::Provider, OutcomeReason::AllowedProvider),
        (DecisionSource::Engine, OutcomeReason::AllowedDirect),
    ] {
        let record = DecisionRecord::allowed("d1", source);
        assert_eq!(record.source, source);
        assert_eq!(record.outcome, DecisionOutcome::Allowed);
        assert_eq!(record.reason.code(), expected);
        assert_eq!(record.reason.detail(), None);
    }
    let record = DecisionRecord::denied("d1", DecisionSource::Policy, DenialReason::HardDenied);
    assert_eq!(record.reason.code().as_str(), "hard-denied");
    assert_eq!(OutcomeReason::AllowedProvider.as_str(), "allowed-provider");
    assert_eq!(DenialReason::AlreadySettled.to_string(), "already-settled");
}
