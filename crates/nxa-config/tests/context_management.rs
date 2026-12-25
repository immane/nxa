#![forbid(unsafe_code)]

//! Offline configuration-only context-management regression tests.

use nxa_config::{
    AdapterKind, ConfigErrorKind, CredentialRef, ModelEntry, ProviderProfile, UserConfig,
};
use nxa_core::{ContextCompactionStrategy, ContextManagementPolicy, ContextWindowSource};
use serde_json::{Value, json};

fn document() -> Value {
    json!({
        "revision": 2,
        "providers": [{
            "id": "acme", "display_name": "Acme", "adapter": "direct",
            "protocol": "chat_completions", "credential": {"env": "ACME_KEY"},
            "default_model": "default-model"
        }],
        "models": [
            {"id": "default", "provider": "acme", "name": "default-model"},
            {"id": "other", "provider": "acme", "name": "other-model"}
        ],
        "favourites": [], "recent": []
    })
}

fn parse(value: &Value) -> UserConfig {
    UserConfig::from_json(&value.to_string()).expect("valid configuration")
}

fn policy(trigger: u8, target: u8, strategy: ContextCompactionStrategy) -> ContextManagementPolicy {
    ContextManagementPolicy::new(trigger, target, strategy).expect("valid policy")
}

#[test]
fn legacy_documents_and_constructors_keep_default_settings() {
    for revision in [1, 2] {
        let mut value = document();
        value["revision"] = json!(revision);
        if revision == 1 {
            value["providers"][0]
                .as_object_mut()
                .unwrap()
                .remove("protocol");
        }
        let config = parse(&value);
        assert_eq!(
            config.context_management(),
            ContextManagementPolicy::default()
        );
        let settings = config.context_management_for("acme", None).unwrap();
        assert_eq!(settings.policy.trigger_percent(), 80);
        assert_eq!(settings.policy.target_percent(), 10);
        assert_eq!(
            settings.policy.strategy(),
            ContextCompactionStrategy::Summarize
        );
        assert!(settings.window.is_none());
        assert_eq!(settings.max_output_tokens, None);
        assert_eq!(settings.output_reserve_tokens(131_072), 32_768);
        assert_eq!(
            config
                .context_management_for("acme", Some("default"))
                .unwrap()
                .max_output_tokens,
            None
        );
        let encoded: Value = serde_json::from_str(&config.to_json()).unwrap();
        assert!(encoded.get("context_management").is_none());
        assert!(
            encoded["providers"][0]
                .get("context_window_tokens")
                .is_none()
        );
        assert!(encoded["models"][0].get("context_window_tokens").is_none());
        assert!(encoded["models"][0].get("context_management").is_none());
        assert!(encoded["models"][0].get("max_output_tokens").is_none());
        assert_eq!(parse(&encoded), config);
    }
    let profile = ProviderProfile::new(
        "acme",
        "Acme",
        AdapterKind::Direct,
        None,
        CredentialRef::env_var("ACME_KEY").unwrap(),
        "default-model",
    )
    .unwrap();
    assert!(profile.context_window_tokens.is_none());
    let entry = ModelEntry::new("default", "acme", "default-model").unwrap();
    assert!(entry.context_window_tokens.is_none());
    assert!(entry.context_management.is_none());
    assert!(entry.max_output_tokens.is_none());
}

#[test]
fn output_caps_round_trip_and_resolve_only_for_selected_models() {
    let mut doc = document();
    doc["providers"][0]["context_window_tokens"] = json!(100_000);
    doc["models"][0]["max_output_tokens"] = json!(32_768);
    doc["models"][1]["max_output_tokens"] = json!(u32::MAX);
    let config = parse(&doc);
    let settings = config
        .context_management_for("acme", Some("default"))
        .unwrap();
    assert_eq!(settings.max_output_tokens, Some(32_768));
    assert_eq!(settings.window.unwrap().tokens(), 100_000);
    assert_eq!(settings.output_reserve_tokens(100_000), 32_768);
    let other = config
        .context_management_for("acme", Some("other"))
        .unwrap();
    assert_eq!(other.max_output_tokens, Some(u32::MAX));
    assert!(other.window.is_none(), "provider window must not leak");
    assert_eq!(
        config
            .context_management_for("acme", None)
            .unwrap()
            .max_output_tokens,
        None,
        "selecting a provider alone must not inherit a model-entry cap"
    );
    let encoded: Value = serde_json::from_str(&config.to_json()).unwrap();
    assert_eq!(encoded["models"][0]["max_output_tokens"], json!(32_768));
    assert_eq!(parse(&encoded), config);

    // An explicit model window takes precedence over the provider default.
    doc["providers"][0]["context_window_tokens"] = json!(16_384);
    doc["models"][0]["context_window_tokens"] = json!(65_536);
    assert_eq!(
        parse(&doc)
            .context_management_for("acme", Some("default"))
            .unwrap()
            .max_output_tokens,
        Some(32_768)
    );
}

#[test]
fn output_caps_reject_null_zero_wrong_types_and_overflow() {
    for value in [
        json!(null),
        json!(0),
        json!(-1),
        json!(1.0),
        json!("32768"),
        json!(true),
        json!([]),
        json!({}),
        json!(4_294_967_296_u64),
    ] {
        let mut doc = document();
        doc["models"][0]["max_output_tokens"] = value.clone();
        assert_eq!(
            UserConfig::from_json(&doc.to_string()).unwrap_err().kind(),
            ConfigErrorKind::Invalid,
            "{value}"
        );
    }
    for scope in ["providers", "context_management"] {
        let mut doc = document();
        if scope == "providers" {
            doc[scope][0]["max_output_tokens"] = json!(32_768);
        } else {
            doc[scope] = json!({"max_output_tokens": 32_768});
        }
        assert!(UserConfig::from_json(&doc.to_string()).is_err());
    }
    let mut doc = document();
    doc["models"][0]["max_output_tokens"] = json!(1);
    assert_eq!(parse(&doc).models()[0].max_output_tokens, Some(1));
}

#[test]
fn output_caps_must_leave_input_space_in_explicit_or_inherited_windows() {
    for scope in ["providers", "models"] {
        for cap in [32_768, 32_769] {
            let mut doc = document();
            doc[scope][0]["context_window_tokens"] = json!(32_768);
            doc["models"][0]["max_output_tokens"] = json!(cap);
            assert_eq!(
                UserConfig::from_json(&doc.to_string()).unwrap_err().kind(),
                ConfigErrorKind::Invalid,
                "{scope}: {cap}"
            );
        }
    }
    let mut config = parse(&document());
    let mut entry = ModelEntry::new("invalid", "acme", "model").unwrap();
    entry.max_output_tokens = Some(0);
    assert!(entry.validate().is_err());
    assert!(config.add_model(entry.clone()).is_err());
    entry.context_window_tokens = Some(32_768);
    entry.max_output_tokens = Some(32_768);
    assert!(entry.validate().is_err());
    assert!(config.add_model(entry.clone()).is_err());
    entry.max_output_tokens = Some(32_767);
    assert!(entry.validate().is_ok());
    assert!(config.add_model(entry).is_ok());
}

#[test]
fn partial_policies_use_core_defaults_and_round_trip() {
    for (value, expected) in [
        (json!({}), ContextManagementPolicy::default()),
        (
            json!({"trigger_percent": 80}),
            policy(80, 10, ContextCompactionStrategy::Summarize),
        ),
        (
            json!({"target_percent": 20}),
            policy(80, 20, ContextCompactionStrategy::Summarize),
        ),
        (
            json!({"strategy": "truncate"}),
            policy(80, 10, ContextCompactionStrategy::Truncate),
        ),
        (
            json!({"trigger_percent": 99, "target_percent": 1}),
            policy(99, 1, ContextCompactionStrategy::Summarize),
        ),
    ] {
        let mut doc = document();
        doc["context_management"] = value.clone();
        doc["models"][0]["context_management"] = value;
        let config = parse(&doc);
        assert_eq!(config.context_management(), expected);
        assert_eq!(
            config.model("default").unwrap().context_management,
            Some(expected)
        );
        assert_eq!(UserConfig::from_json(&config.to_json()).unwrap(), config);
    }
}

#[test]
fn resolution_preserves_window_ownership_and_policy_precedence() {
    let mut doc = document();
    doc["context_management"] = json!({"trigger_percent": 80, "target_percent": 20});
    doc["providers"][0]["context_window_tokens"] = json!(100_000);
    doc["models"][1]["context_management"] = json!({"strategy": "truncate"});
    let config = parse(&doc);
    for model in [None, Some("default")] {
        let settings = config.context_management_for("acme", model).unwrap();
        assert_eq!(settings.policy, config.context_management());
        let window = settings.window.unwrap();
        assert_eq!(window.tokens(), 100_000);
        assert_eq!(window.source(), ContextWindowSource::Configured);
    }
    let other = config
        .context_management_for("acme", Some("other"))
        .unwrap();
    assert!(
        other.window.is_none(),
        "provider default limit must not leak"
    );
    assert_eq!(
        other.policy,
        policy(80, 10, ContextCompactionStrategy::Truncate)
    );

    doc["models"][0]["context_window_tokens"] = json!(40_000);
    doc["models"][1]["context_window_tokens"] = json!(u32::MAX);
    let config = parse(&doc);
    assert_eq!(
        config
            .context_management_for("acme", Some("default"))
            .unwrap()
            .window
            .unwrap()
            .tokens(),
        40_000
    );
    assert_eq!(
        config
            .context_management_for("acme", Some("other"))
            .unwrap()
            .window
            .unwrap()
            .tokens(),
        u32::MAX
    );
    assert_eq!(UserConfig::from_json(&config.to_json()).unwrap(), config);
}

#[test]
fn resolution_rejects_invalid_unknown_and_foreign_identities() {
    let mut doc = document();
    let mut second = doc["providers"][0].clone();
    second["id"] = json!("second");
    doc["providers"].as_array_mut().unwrap().push(second);
    let config = parse(&doc);
    for (provider, model) in [
        ("", None),
        ("bad id", None),
        ("missing", None),
        ("acme", Some("")),
        ("acme", Some("bad id")),
        ("acme", Some("missing")),
        ("second", Some("default")),
    ] {
        assert_eq!(
            config
                .context_management_for(provider, model)
                .unwrap_err()
                .kind(),
            ConfigErrorKind::Invalid
        );
    }
}

#[test]
fn policy_parsing_is_strict_at_both_scopes() {
    let invalid = [
        json!(null),
        json!([]),
        json!(true),
        json!("summarize"),
        json!({"unknown": 1}),
        json!({"strategy": "Summarize"}),
        json!({"strategy": "other"}),
        json!({"strategy": null}),
        json!({"strategy": 1}),
        json!({"trigger_percent": 0}),
        json!({"trigger_percent": 100}),
        json!({"trigger_percent": 256}),
        json!({"trigger_percent": -1}),
        json!({"trigger_percent": 65.0}),
        json!({"trigger_percent": "65"}),
        json!({"trigger_percent": true}),
        json!({"trigger_percent": null}),
        json!({"target_percent": 0}),
        json!({"target_percent": 80}),
        json!({"target_percent": 81}),
        json!({"target_percent": 256}),
        json!({"target_percent": -1}),
        json!({"target_percent": 10.0}),
        json!({"target_percent": "10"}),
        json!({"target_percent": null}),
        json!({"trigger_percent": 20, "target_percent": 20}),
        json!({"trigger_percent": 10, "target_percent": 20}),
    ];
    for value in invalid {
        for model_scope in [false, true] {
            let mut doc = document();
            if model_scope {
                doc["models"][0]["context_management"] = value.clone();
            } else {
                doc["context_management"] = value.clone();
            }
            assert_eq!(
                UserConfig::from_json(&doc.to_string()).unwrap_err().kind(),
                ConfigErrorKind::Invalid,
                "{value}"
            );
        }
    }
}

#[test]
fn windows_reject_null_zero_wrong_types_and_overflow_at_both_scopes() {
    for value in [
        json!(null),
        json!(0),
        json!(-1),
        json!(1.0),
        json!("100"),
        json!(true),
        json!([]),
        json!({}),
        json!(4_294_967_296_u64),
    ] {
        for scope in ["providers", "models"] {
            let mut doc = document();
            doc[scope][0]["context_window_tokens"] = value.clone();
            assert_eq!(
                UserConfig::from_json(&doc.to_string()).unwrap_err().kind(),
                ConfigErrorKind::Invalid,
                "{scope}: {value}"
            );
        }
    }
    let mut doc = document();
    doc["providers"][0]["context_window_tokens"] = json!(1);
    doc["models"][0]["context_window_tokens"] = json!(1);
    assert_eq!(
        parse(&doc)
            .context_management_for("acme", Some("default"))
            .unwrap()
            .window
            .unwrap()
            .tokens(),
        1
    );
}

#[test]
fn public_field_admission_validates_windows_and_setter_round_trips() {
    let mut config = parse(&document());
    let mut profile = config.provider("acme").unwrap().clone();
    profile.id = "second".to_owned();
    profile.context_window_tokens = Some(0);
    assert!(profile.validate().is_err());
    assert!(config.add_provider(profile).is_err());
    let mut entry = ModelEntry::new("invalid", "acme", "model").unwrap();
    entry.context_window_tokens = Some(0);
    assert!(entry.validate().is_err());
    assert!(config.add_model(entry).is_err());
    let custom = policy(75, 15, ContextCompactionStrategy::Truncate);
    config.set_context_management(custom);
    assert_eq!(config.context_management(), custom);
    assert_eq!(UserConfig::from_json(&config.to_json()).unwrap(), config);
}

#[test]
fn duplicate_context_fields_are_rejected() {
    for fragment in [
        r#""context_management":{},"context_management":{}"#,
        r#""context_management":{"trigger_percent":65,"trigger_percent":70}"#,
        r#""context_management":{"target_percent":10,"target_percent":20}"#,
        r#""context_management":{"strategy":"summarize","strategy":"truncate"}"#,
    ] {
        let text = format!(r#"{{"revision":2,"providers":[],"models":[],{fragment}}}"#);
        assert!(UserConfig::from_json(&text).is_err());
    }
    let text = document().to_string().replace(
        "\"default_model\":\"default-model\"",
        "\"default_model\":\"default-model\",\"context_window_tokens\":1,\"context_window_tokens\":2",
    );
    assert!(UserConfig::from_json(&text).is_err());
    let text = document().to_string().replace(
        "\"name\":\"default-model\"",
        "\"name\":\"default-model\",\"max_output_tokens\":1,\"max_output_tokens\":2",
    );
    assert!(UserConfig::from_json(&text).is_err());
}

#[test]
fn summary_model_and_cap_are_optional_validated_and_round_trip() {
    let mut doc = document();
    doc["context_management"] = json!({
        "summary_model": "other",
        "summary_max_output_tokens": 2048
    });
    let config = parse(&doc);
    assert_eq!(config.summary_model(), Some("other"));
    assert_eq!(config.summary_max_output_tokens(), Some(2048));
    let selection = config
        .summary_model_for()
        .unwrap()
        .expect("summary model resolves");
    assert_eq!(selection.provider.id, "acme");
    assert_eq!(selection.model.id, "other");
    assert_eq!(selection.model.name, "other-model");
    assert_eq!(selection.max_output_tokens, Some(2048));
    let encoded: Value = serde_json::from_str(&config.to_json()).unwrap();
    assert_eq!(encoded["context_management"]["summary_model"], "other");
    assert_eq!(
        encoded["context_management"]["summary_max_output_tokens"],
        2048
    );
    assert_eq!(parse(&encoded), config);
    assert!(config.clone().remove_model("other").is_err());

    let mut background = document();
    background["context_management"] = json!({"background_summary": true});
    let config = parse(&background);
    assert!(config.background_summary());
    assert!(
        config
            .context_management_for("acme", Some("default"))
            .unwrap()
            .background_summary
    );
    let encoded: Value = serde_json::from_str(&config.to_json()).unwrap();
    assert_eq!(encoded["context_management"]["background_summary"], true);
    assert_eq!(parse(&encoded), config);
    let mut invalid = document();
    invalid["context_management"] = json!({"background_summary": "yes"});
    assert_eq!(
        UserConfig::from_json(&invalid.to_string())
            .unwrap_err()
            .kind(),
        ConfigErrorKind::Invalid
    );
    let mut model_only = document();
    model_only["models"][0]["context_management"] = json!({"background_summary": true});
    assert_eq!(
        UserConfig::from_json(&model_only.to_string())
            .unwrap_err()
            .kind(),
        ConfigErrorKind::Invalid
    );

    // Mutators validate a candidate before replacing live state so a rejected
    // edit cannot leave a document that serializes but no longer loads.
    let mut config_doc = document();
    config_doc["context_management"] =
        json!({"summary_model": "other", "summary_max_output_tokens": 4096});
    config_doc["models"][1]["context_window_tokens"] = json!(65_536);
    let mut config = parse(&config_doc);
    let before = config.clone();
    let mut entry = config.model("other").unwrap().clone();
    entry.context_window_tokens = Some(4096);
    assert!(config.edit_model("other", entry.clone()).is_err());
    assert_eq!(config, before);
    assert!(UserConfig::from_json(&config.to_json()).is_ok());
    assert!(config.upsert_model(entry).is_err());
    assert_eq!(config, before);
    let mut inherited_doc = document();
    inherited_doc["providers"][0]["context_window_tokens"] = json!(65_536);
    inherited_doc["context_management"] =
        json!({"summary_model": "default", "summary_max_output_tokens": 4096});
    let mut inherited = parse(&inherited_doc);
    let inherited_before = inherited.clone();
    let mut profile = inherited.provider("acme").unwrap().clone();
    profile.context_window_tokens = Some(4096);
    assert!(inherited.upsert_provider(profile).is_err());
    assert_eq!(inherited, inherited_before);
    assert!(UserConfig::from_json(&inherited.to_json()).is_ok());
    assert!(config.set_summary_max_output_tokens(Some(0)).is_err());
    assert_eq!(config, before);
    assert!(config.set_summary_model(None).is_ok());
    assert!(config.set_summary_max_output_tokens(Some(65_536)).is_ok());
    assert_eq!(config.summary_model(), None);
    assert_eq!(config.summary_max_output_tokens(), Some(65_536));
    assert!(UserConfig::from_json(&config.to_json()).is_ok());
    let before_cap = config.clone();
    assert!(config.set_summary_model(Some("other".into())).is_err());
    assert_eq!(config, before_cap);
    assert!(UserConfig::from_json(&config.to_json()).is_ok());

    for field in ["summary_model", "summary_max_output_tokens"] {
        for value in [
            json!(null),
            json!(0),
            json!(-1),
            json!(1.5),
            json!(true),
            json!("x"),
            json!({}),
        ] {
            let mut invalid = document();
            let mut management = serde_json::Map::new();
            if field == "summary_model" {
                management.insert("summary_model".into(), value.clone());
            } else {
                management.insert("summary_max_output_tokens".into(), value.clone());
            }
            invalid["context_management"] = Value::Object(management);
            assert_eq!(
                UserConfig::from_json(&invalid.to_string())
                    .unwrap_err()
                    .kind(),
                ConfigErrorKind::Invalid,
                "{field}={value}"
            );
        }
    }
    let mut unknown = document();
    unknown["context_management"] = json!({"summary_model": "missing"});
    assert_eq!(
        UserConfig::from_json(&unknown.to_string())
            .unwrap_err()
            .kind(),
        ConfigErrorKind::Invalid
    );
    let mut model_only = document();
    model_only["models"][0]["context_management"] = json!({"summary_model": "other"});
    assert_eq!(
        UserConfig::from_json(&model_only.to_string())
            .unwrap_err()
            .kind(),
        ConfigErrorKind::Invalid
    );
    let mut too_large = document();
    too_large["models"][1]["context_window_tokens"] = json!(2048);
    too_large["context_management"] = json!({
        "summary_model": "other",
        "summary_max_output_tokens": 2048
    });
    assert_eq!(
        UserConfig::from_json(&too_large.to_string())
            .unwrap_err()
            .kind(),
        ConfigErrorKind::Invalid
    );
}
