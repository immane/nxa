use super::*;

#[test]
fn control_budget_exhaustion_marks_active_snapshot_truncated() {
    let run = RunId::new("run-control-limit").expect("valid run id");
    let mut active = active_for(&run);
    apply_control_outcome(&mut active, ControlOutcome::Exhausted);
    assert_eq!(active.force_terminal, Some(RunOutcome::LimitReached));
    assert!(
        snapshot_of_active(&active)
            .expect("active snapshot builds")
            .is_content_truncated()
    );
}
#[test]
fn restored_history_uses_configured_dynamic_byte_budget() {
    let mut active = context_run();
    active.context_management.window = Some(
        nxa_core::ContextWindow::new(1_000_000, nxa_core::ContextWindowSource::Configured).unwrap(),
    );
    let max_bytes = active.context_management.max_conversation_bytes();
    assert!(max_bytes > nxa_core::MAX_CONVERSATION_BYTES);
    let mut items = vec![ModelContextItem::user_text("start").unwrap()];
    for n in 0..20 {
        items.push(ModelContextItem::assistant_text(format!("id{n}"), "a".repeat(60_000)).unwrap());
    }
    let (restored, omitted) = bounded_restored_history(items.clone(), 8192, max_bytes)
        .expect("dynamic restore projection");
    assert_eq!(omitted, 0);
    assert_eq!(restored, items);
    let (legacy, legacy_omitted) =
        bounded_restored_history(items, 8192, nxa_core::MAX_CONVERSATION_BYTES)
            .expect("legacy restore projection");
    assert!(legacy_omitted > 0);
    assert!(legacy.len() < restored.len());
}
#[test]
fn inherited_notices_are_deduplicated_before_budget_accounting() {
    let mut active = context_run();
    active
        .conversation
        .push(context_notice_item().unwrap_or_else(|_| panic!("valid notice")));
    active
        .conversation
        .push(ModelContextItem::user_text("older task").expect("user"));
    active
        .conversation
        .push(context_notice_item().unwrap_or_else(|_| panic!("valid notice")));
    active.history_len = active.conversation.len();
    active
        .conversation
        .push(ModelContextItem::user_text("new task").expect("user"));
    let reduction = compact_context(&mut active, 4)
        .unwrap_or_else(|_| panic!("duplicate notices alone make room"))
        .expect("reduction is visible");
    assert_eq!(active.history_len, 2);
    assert_eq!(
        active
            .conversation
            .iter()
            .filter(|item| is_context_notice(item))
            .count(),
        0
    );
    assert!(!active.context_note.is_empty());
    assert_eq!(reduction.retained_items, active.conversation.len());
    assert_eq!(
        reduction.retained_bytes,
        conversation_bytes(&active.conversation) + active.context_note_bytes
    );
    assert_eq!(
        reduction.removed_items, 2,
        "legacy notices are represented by one out-of-history note"
    );
}
#[test]
fn context_projection_byte_limit_is_inclusive_and_uncompactable_text_fails() {
    let mut active = context_run();
    let remaining = nxa_core::MAX_CONVERSATION_BYTES - conversation_bytes(&active.conversation);
    for n in 0..4 {
        active.conversation.push(
            ModelContextItem::assistant_reasoning(
                "r".repeat(remaining / 4 + usize::from(n < remaining % 4)),
            )
            .expect("bounded reasoning"),
        );
    }
    assert_eq!(
        conversation_bytes(&active.conversation),
        nxa_core::MAX_CONVERSATION_BYTES
    );
    assert!(compact_context(&mut active, 256).is_ok());
    active
        .conversation
        .push(ModelContextItem::assistant_text("k", "x").expect("text"));
    let before = active.conversation.clone();
    let terminal = compact_context(&mut active, 256).expect_err("cannot prune current text");
    assert_eq!(terminal.outcome, RunOutcome::LimitReached);
    assert!(
        terminal
            .error
            .expect("diagnostic")
            .message()
            .contains("max_bytes=1048576")
    );
    assert_eq!(active.conversation, before);
}
