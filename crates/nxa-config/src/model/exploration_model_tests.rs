use super::*;

fn config() -> UserConfig {
    UserConfig::from_json(
        r#"{
            "revision":2,
            "task_reasoning_effort":"low",
            "providers":[
                {"id":"local","display_name":"Local","adapter":"direct","protocol":"chat_completions","endpoint":"http://localhost:11434/v1","credential":{"env":"NXA_TEST_UNUSED_TOKEN"},"default_model":"parent","task_reasoning_effort":"none"},
                {"id":"other","display_name":"Other","adapter":"direct","protocol":"chat_completions","endpoint":"http://other:11434/v1","credential":{"env":"NXA_TEST_UNUSED_TOKEN"},"default_model":"child"}
            ],
            "models":[
                {"id":"parent","provider":"local","name":"parent"},
                {"id":"child","provider":"other","name":"child","max_output_tokens":512,"task_reasoning_effort":"none"},
                {"id":"global","provider":"other","name":"global"}
            ]
        }"#,
    )
    .unwrap()
}

#[test]
fn exploration_requires_bound_identity_or_explicit_allowlist() {
    let config = config();
    let profile = config.provider("local").unwrap();
    let model = config.model("parent").unwrap();
    let parent = Some((profile, model));
    let allow = ["child".into()];
    let select = |parent, requested, allow: &[String]| {
        config.exploration_model(parent, requested, allow, ExplorationThinking::Inherit)
    };
    assert_eq!(select(parent, None, &[]).unwrap().vendor_model, "parent");
    assert!(select(parent, Some("child"), &[]).is_err());
    assert!(select(None, None, &allow).is_err());
    assert!(select(None, Some("parent"), &[]).is_err());
    let selected = select(None, Some("child"), &allow).unwrap();
    assert_eq!(selected.provider.id, "other");
    assert_eq!(selected.context_management.max_output_tokens, Some(512));
    let mut stale_profile = profile.clone();
    stale_profile.endpoint = Some("http://previous:11434/v1".into());
    assert!(
        config
            .exploration_model(
                Some((&stale_profile, model)),
                None,
                &["parent".into()],
                ExplorationThinking::Inherit,
            )
            .is_err()
    );
    let mut disabled = config.clone();
    disabled.providers[1].enabled = false;
    assert!(
        disabled
            .exploration_model(None, Some("child"), &allow, ExplorationThinking::Off)
            .is_err()
    );
}

#[test]
fn exploration_thinking_overrides_only_the_selected_snapshot() {
    let config = config();
    let allowed = ["parent".into(), "child".into(), "global".into()];
    let select = |id, thinking| {
        config
            .exploration_model(None, Some(id), &allowed, thinking)
            .unwrap()
            .provider
            .task_reasoning_effort
    };
    use ExplorationThinking::{Inherit, Low, Off};
    assert_eq!(select("parent", Inherit), Some(ReasoningEffort::Disabled));
    assert_eq!(select("child", Inherit), Some(ReasoningEffort::Disabled));
    assert_eq!(select("global", Inherit), Some(ReasoningEffort::Low));
    assert_eq!(select("child", Low), Some(ReasoningEffort::Low));
    assert_eq!(select("global", Off), Some(ReasoningEffort::Disabled));
    assert_eq!(select("child", Inherit), Some(ReasoningEffort::Disabled));
}
