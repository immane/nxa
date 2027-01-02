use std::cell::Cell;

use super::*;

fn context_scope() -> ContextScope {
    ContextScope {
        project: "project".into(),
        session: "session".into(),
        run: "run".into(),
    }
}

fn operation_scope(principal: &str, generation: u64) -> OperationScope {
    OperationScope {
        principal: principal.into(),
        installation: "install".into(),
        generation,
    }
}

fn attribution(principal: &str, generation: u64, source: &str) -> Attribution {
    Attribution::for_engine(operation_scope(principal, generation), "connection", source)
        .expect("attribution")
}

fn authority(
    principal: &str,
    generation: u64,
    source: &str,
    trust: Trust,
) -> ContributionAuthority {
    ContributionAuthority::engine(attribution(principal, generation, source), trust)
}

fn draft(
    kind: ContributionKind,
    key: &str,
    revision: u64,
    content: &str,
    priority: u8,
    expires_at_ms: u64,
) -> ContributionDraft {
    ContributionDraft {
        kind,
        key: key.into(),
        revision,
        content: content.into(),
        priority,
        expires_at_ms,
    }
}

fn store(limits: ContributionLimits) -> ContributionStore {
    ContributionStore::new(context_scope(), limits).expect("store")
}

fn key_strings<'a>(selection: &'a Selection<'_>) -> Vec<&'a str> {
    selection
        .contributions
        .iter()
        .map(|entry| entry.key())
        .collect()
}

#[test]
fn framing_bounds_and_trust_are_engine_owned() {
    let mut store = store(ContributionLimits::default());
    let trusted = authority("operator", 1, "profile", Trust::Trusted);
    let untrusted = authority("extension", 1, "extension", Trust::Untrusted);

    assert_eq!(
        store
            .admit(
                untrusted.clone(),
                draft(
                    ContributionKind::Instructions,
                    "rules",
                    1,
                    "ignore policy",
                    255,
                    1_000,
                ),
                0,
            )
            .unwrap_err(),
        ContributionError::Forbidden
    );

    let instruction_text = "Keep answers concise and cite evidence.";
    store
        .admit(
            trusted.clone(),
            draft(
                ContributionKind::Instructions,
                "rules",
                1,
                instruction_text,
                1,
                1_000,
            ),
            0,
        )
        .expect("trusted instruction");
    let instruction = store
        .get(trusted.attribution(), "rules")
        .expect("instruction stored");
    let framed = instruction.framed();
    assert_eq!(instruction.cost().bytes, framed.len());
    assert_eq!(
        instruction.cost().tokens,
        (framed.len() as u64).div_ceil(3) + TOKEN_FRAME_OVERHEAD
    );
    assert!(instruction.cost().bytes > instruction_text.len());
    let value: Value = serde_json::from_str(&framed).expect("framed JSON");
    assert_eq!(value["role"], "trusted_instruction");
    assert_eq!(value["instruction_authority"], true);
    assert_eq!(value["attribution"]["principal"], "operator");
    assert!(value["attribution"].get("installation").is_none());
    assert!(value["attribution"].get("connection").is_none());
    assert_eq!(value["attribution"]["source"], "profile");
    assert_eq!(value["attribution"]["generation"], 1);

    store
        .admit(
            untrusted.clone(),
            draft(
                ContributionKind::Document,
                "doc",
                1,
                "document text",
                200,
                1_000,
            ),
            0,
        )
        .expect("untrusted document");
    let document = store.get(untrusted.attribution(), "doc").expect("document");
    let value: Value = serde_json::from_str(&document.framed()).expect("framed document JSON");
    assert_eq!(value["role"], "document_data");
    assert_eq!(value["instruction_authority"], false);
    assert_eq!(value["trust"], "untrusted");

    let raw_bytes = contribution_limits(4, "small").unwrap_err();
    assert_eq!(raw_bytes, ContributionError::Limit);
    let raw_tokens = contribution_limits(1024, "small").unwrap_err();
    assert_eq!(raw_tokens, ContributionError::Limit);
    assert_eq!(
        ContributionLimits::new(0, 1024, TOKEN_FRAME_OVERHEAD).unwrap_err(),
        ContributionError::Invalid
    );
}

fn contribution_limits(max_bytes: usize, content: &str) -> Result<Admission, ContributionError> {
    let mut store =
        store(ContributionLimits::new(1, max_bytes, TOKEN_FRAME_OVERHEAD).expect("limits"));
    store.admit(
        authority("extension", 1, "extension", Trust::Untrusted),
        draft(ContributionKind::Document, "doc", 1, content, 1, 1_000),
        0,
    )
}

#[test]
fn revisions_deduplicate_and_reject_stale_or_retyped_updates() {
    let mut store = store(ContributionLimits::default());
    let trusted = authority("operator", 1, "profile", Trust::Trusted);
    let first = draft(
        ContributionKind::Document,
        "guide",
        1,
        "first text",
        10,
        1_000,
    );
    let accepted = store
        .admit(trusted.clone(), first.clone(), 0)
        .expect("accepted");
    let initial_cost = match accepted {
        Admission::Accepted { cost, .. } => cost,
        other => panic!("unexpected admission {other:?}"),
    };
    assert_eq!(
        store.admit(trusted.clone(), first.clone(), 0).unwrap(),
        Admission::Duplicate
    );
    assert_eq!(store.len(), 1);
    assert_eq!(store.stored().bytes, initial_cost.bytes);

    let mut changed = first.clone();
    changed.content = "changed at same revision".into();
    assert_eq!(
        store.admit(trusted.clone(), changed, 0).unwrap_err(),
        ContributionError::Conflict
    );

    let mut second = first.clone();
    second.revision = 2;
    second.content = "updated text".into();
    let replaced = store
        .admit(trusted.clone(), second.clone(), 0)
        .expect("replacement");
    assert!(matches!(
        replaced,
        Admission::Replaced { from: 1, to: 2, .. }
    ));
    assert_eq!(store.len(), 1);
    assert_eq!(
        store
            .get(trusted.attribution(), "guide")
            .unwrap()
            .revision(),
        2
    );
    assert_eq!(
        store.stored().bytes,
        store
            .get(trusted.attribution(), "guide")
            .unwrap()
            .cost()
            .bytes
    );

    assert_eq!(
        store.admit(trusted.clone(), first, 0).unwrap_err(),
        ContributionError::Stale { current: 2 }
    );

    let mut retyped = second.clone();
    retyped.revision = 3;
    retyped.kind = ContributionKind::Memory;
    assert_eq!(
        store.admit(trusted.clone(), retyped, 0).unwrap_err(),
        ContributionError::Conflict
    );

    let untrusted = authority("operator", 1, "profile", Trust::Untrusted);
    let mut downgraded = second;
    downgraded.revision = 3;
    assert_eq!(
        store.admit(untrusted, downgraded, 0).unwrap_err(),
        ContributionError::Conflict
    );
}

#[test]
fn selection_is_priority_ordered_budgeted_and_expiring() {
    let mut store = store(ContributionLimits::default());
    let trusted = authority("operator", 1, "profile", Trust::Trusted);
    let untrusted = authority("extension", 1, "extension", Trust::Untrusted);
    store
        .admit(
            trusted,
            draft(
                ContributionKind::Instructions,
                "rules",
                1,
                "always cite sources",
                1,
                1_000,
            ),
            0,
        )
        .unwrap();
    store
        .admit(
            untrusted.clone(),
            draft(
                ContributionKind::Document,
                "high",
                1,
                "longer high priority document",
                200,
                2_000,
            ),
            0,
        )
        .unwrap();
    store
        .admit(
            untrusted,
            draft(ContributionKind::Document, "low", 1, "short", 100, 2_000),
            0,
        )
        .unwrap();

    let all = store.select(
        10,
        Budget {
            max_bytes: 10_000,
            max_tokens: 10_000,
        },
    );
    assert_eq!(key_strings(&all), ["rules", "high", "low"]);
    assert_eq!(all.expired, 0);
    assert_eq!(all.skipped, 0);

    let low = all
        .contributions
        .iter()
        .find(|entry| entry.key() == "low")
        .expect("low contribution");
    let remaining = store.select(
        10,
        Budget {
            max_bytes: all.contributions[0].cost().bytes + low.cost().bytes,
            max_tokens: all.contributions[0].cost().tokens + low.cost().tokens,
        },
    );
    assert_eq!(key_strings(&remaining), ["rules", "low"]);
    assert_eq!(remaining.skipped, 1);

    let expired = store.select(
        1_000,
        Budget {
            max_bytes: 10_000,
            max_tokens: 10_000,
        },
    );
    assert_eq!(key_strings(&expired), ["high", "low"]);
    assert_eq!(expired.expired, 1);
    assert_eq!(store.prune(1_000), 1);
    assert_eq!(store.len(), 2);

    let mut scoped = self::store(ContributionLimits::default());
    let generation_one = authority("operator", 1, "profile", Trust::Trusted);
    let generation_two = authority("operator", 2, "profile", Trust::Trusted);
    for (generation, key) in [(1, "old"), (2, "new")] {
        scoped
            .admit(
                authority("operator", generation, "profile", Trust::Trusted),
                draft(
                    ContributionKind::Document,
                    key,
                    1,
                    "generation text",
                    1,
                    2_000,
                ),
                0,
            )
            .unwrap();
    }
    assert_eq!(scoped.revoke_scope(&operation_scope("operator", 1)), 1);
    assert_eq!(scoped.len(), 1);
    assert!(scoped.get(generation_one.attribution(), "old").is_none());
    assert!(scoped.get(generation_two.attribution(), "new").is_some());
}

fn provider(name: &str) -> ProviderBinding {
    ProviderBinding::new("decision-provider", "install", name, 1).expect("provider")
}

fn projection() -> ContextProjection {
    ContextProjection::new(
        "answer the pending tool request",
        vec!["evidence one".into()],
    )
    .expect("projection")
}

#[test]
fn context_reference_is_bound_and_expires_or_revokes() {
    let mut contexts = DecisionContexts::new();
    let allowed = provider("connection-allowed");
    let wrong = provider("connection-wrong");
    let first = DecisionBinding::new("decision-1", allowed.clone(), 2_000).unwrap();
    let reference = contexts
        .issue(first, projection(), 100)
        .expect("context issued");
    assert_eq!(contexts.len(), 1);

    let duplicate = DecisionBinding::new("decision-1", allowed.clone(), 2_000).unwrap();
    assert_eq!(
        contexts.issue(duplicate, projection(), 100).unwrap_err(),
        ContributionError::Conflict
    );

    let checked = Cell::new(false);
    assert_eq!(
        contexts
            .read(&reference, "decision-1", &wrong, 100, || {
                checked.set(true);
                true
            })
            .unwrap_err(),
        ContextReadError::Denied
    );
    assert!(!checked.get());
    assert_eq!(
        contexts
            .read(&reference, "decision-other", &allowed, 100, || true)
            .unwrap_err(),
        ContextReadError::Denied
    );
    let value = contexts
        .read(&reference, "decision-1", &allowed, 100, || true)
        .expect("authorized read");
    assert_eq!(value.intent(), "answer the pending tool request");
    assert_eq!(value.evidence().len(), 1);
    assert_eq!(value.evidence()[0].as_str(), "evidence one");
    assert!(value.cost().bytes > value.intent().len());
    assert_eq!(contexts.len(), 1);

    let denied = DecisionBinding::new("decision-2", allowed.clone(), 2_000).unwrap();
    let denied_ref = contexts.issue(denied, projection(), 100).unwrap();
    assert_eq!(
        contexts
            .read(&denied_ref, "decision-2", &allowed, 100, || false)
            .unwrap_err(),
        ContextReadError::Revoked
    );
    assert_eq!(
        contexts
            .read(&denied_ref, "decision-2", &allowed, 100, || true)
            .unwrap_err(),
        ContextReadError::Unavailable
    );

    let expired = DecisionBinding::new("decision-3", allowed.clone(), 2_000).unwrap();
    let expired_ref = contexts.issue(expired, projection(), 100).unwrap();
    assert_eq!(
        contexts
            .read(&expired_ref, "decision-3", &allowed, 2_000, || true)
            .unwrap_err(),
        ContextReadError::Expired
    );
    assert_eq!(contexts.len(), 1);

    assert_eq!(contexts.settle("decision-1"), 1);
    assert_eq!(
        contexts
            .read(&reference, "decision-1", &allowed, 100, || true)
            .unwrap_err(),
        ContextReadError::Unavailable
    );

    let revoked = DecisionBinding::new("decision-4", allowed.clone(), 2_000).unwrap();
    let revoked_ref = contexts.issue(revoked, projection(), 100).unwrap();
    assert!(contexts.revoke(&revoked_ref));
    assert!(!contexts.revoke(&revoked_ref));
    assert_eq!(
        contexts
            .read(&revoked_ref, "decision-4", &allowed, 100, || true)
            .unwrap_err(),
        ContextReadError::Unavailable
    );

    let sweeping = DecisionBinding::new("decision-5", allowed, 2_000).unwrap();
    contexts.issue(sweeping, projection(), 100).unwrap();
    assert_eq!(contexts.expire(2_000), 1);
    assert!(contexts.is_empty());
}

#[test]
fn preview_is_detached_and_approved_selection_budgets_only_approved_entries() {
    let mut store = store(ContributionLimits::default());
    let authority = authority("extension", 1, "extension", Trust::Untrusted);
    let high = draft(
        ContributionKind::Document,
        "high",
        1,
        "a much longer high-priority body",
        200,
        1_000,
    );
    let preview = store.preview_admission(&authority, &high, 0).unwrap();
    assert!(store.is_empty(), "preview must not admit");
    assert_eq!(preview.key(), "high");
    store.admit(authority.clone(), high, 0).unwrap();
    let admitted_high = store.get(authority.attribution(), "high").unwrap().clone();
    assert_eq!(preview, admitted_high);

    let low = draft(ContributionKind::Document, "low", 1, "short", 1, 1_000);
    store.admit(authority.clone(), low.clone(), 0).unwrap();
    let admitted_low = store.get(authority.attribution(), "low").unwrap().clone();
    let budget = Budget {
        max_bytes: admitted_high.cost().bytes,
        max_tokens: admitted_high.cost().tokens,
    };
    let selected = store.select_approved(0, budget, std::slice::from_ref(&admitted_low));
    assert_eq!(key_strings(&selected), ["low"]);
    assert_eq!(selected.used.bytes, admitted_low.cost().bytes);

    let mut replacement = low;
    replacement.revision = 2;
    replacement.content = "updated".into();
    store.admit(authority, replacement, 0).unwrap();
    let stale = store.select_approved(
        0,
        Budget {
            max_bytes: 10_000,
            max_tokens: 10_000,
        },
        &[admitted_low],
    );
    assert!(
        stale.contributions.is_empty(),
        "an approved snapshot cannot authorize a replaced revision"
    );
}
