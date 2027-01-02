use super::*;

#[test]
fn comments_are_whitespace_without_changing_offsets_or_utf8() {
    let text = "// 日本語 🦀\r\n{ /* café\n雪 */ \"revision\": /*1*/ 1 } // fin";
    let stripped = strip_comments(text).unwrap();
    assert_eq!(stripped.len(), text.len());
    for (original, replaced) in text.bytes().zip(stripped.bytes()) {
        if matches!(original, b'\r' | b'\n') {
            assert_eq!(original, replaced);
        }
    }
    assert!(!stripped.contains("日本語"));
    assert!(!stripped.contains("café"));
    assert!(!stripped.contains("雪"));
    assert_eq!(
        parse_settings(text).unwrap(),
        serde_json::json!({"revision": 1})
    );
    apply_layer(
        &mut SettingsProfile::Tui.defaults(),
        text,
        SettingsProfile::Tui,
    )
    .unwrap();
    assert_eq!(
        parse_settings("/*one*//*two*/{\"revision\":1}//EOF").unwrap(),
        serde_json::json!({"revision": 1})
    );
}

#[test]
fn scanner_preserves_strings_urls_quotes_backslashes_and_unicode() {
    let text = r#"{"url":"https://example.test/a/*b*/?q=//", "quote":"escaped \" // /* intact", "slash":"\/", "backslash":"\\", "unicode":"雪🦀", "end":"\\"} // removed"#;
    let stripped = strip_comments(text).unwrap();
    let plain = text.strip_suffix(" // removed").unwrap();
    assert_eq!(&stripped[..plain.len()], plain);
    assert_eq!(
        parse_settings(text).unwrap(),
        parse_document(plain).unwrap()
    );
    assert_eq!(
        strip_comments(r#"{"x":"/*unterminated"}"#).unwrap(),
        r#"{"x":"/*unterminated"}"#
    );
}

#[test]
fn jsonc_keeps_strict_json_syntax_and_duplicate_key_checks() {
    for text in [
        r#"{"revision":1,}"#,
        r#"{"revision":1,/*comment*/}"#,
        r#"{"values":[1,/*comment*/]}"#,
        r#"{"revision":1,/*comment*/"revision":1}"#,
        r#"{"revision":1,"revi\u0073ion":1}"#,
        r#"{"nested":{"x":1,/*comment*/"x":2}}"#,
        r#"{"revision":1/*comment*/2}"#,
        r#"{"revision":1} # unsupported comment"#,
        r#"{'revision':1}"#,
        r#"{"revision":1}/"#,
        r#"{"revision":1}/*"#,
        r#"{"revision":1}/*/"#,
        "/* never closed\n雪",
        "// comment only",
        "[]",
        "null",
        "{} {}",
        r#"{"x":"bad\q"}"#,
        r#"{"x":"unterminated // /*"#,
    ] {
        assert!(parse_settings(text).is_err(), "accepted {text}");
    }
    let error = parse_settings("{} /* private text").unwrap_err();
    assert_eq!(error.message(), "settings block comment is unterminated");
    assert!(!error.to_string().contains("private text"));
}

#[test]
fn jsonc_reuses_strict_depth_and_node_budgets() {
    let nested = format!("{{\"x\":{}0{}}}", "[".repeat(64), "]".repeat(64));
    assert!(nested.len() < MAX_DOCUMENT_BYTES);
    assert!(parse_settings(&nested).is_err());
    let at_budget = format!("{{\"x\":[{}]}}", vec!["0"; 4_094].join(","));
    assert!(parse_settings(&at_budget).is_ok());
    let over_budget = format!("{{\"x\":[{}]}}", vec!["0"; 4_095].join(","));
    assert!(over_budget.len() < MAX_DOCUMENT_BYTES);
    assert!(parse_settings(&over_budget).is_err());
}

#[test]
fn profiles_preserve_existing_defaults() {
    let tui = SettingsProfile::Tui.defaults();
    assert_eq!(tui.limits.max_model_turns_per_run, 500);
    assert_eq!(tui.limits.max_tool_calls_per_run, 4096);
    assert_eq!(tui.limits.max_tool_calls_per_turn, 64);
    assert_eq!(tui.limits.run_duration, Duration::from_secs(86400));
    assert_eq!(tui.limits.per_tool_timeout, Duration::from_secs(3600));
    assert_eq!(tui.limits.retained_context_items, 8192);
    let server = SettingsProfile::Server.defaults();
    assert_eq!(server.limits.max_model_turns_per_run, 500);
    assert_eq!(server.limits.max_tool_calls_per_run, 4096);
    assert_eq!(server.limits.max_tool_calls_per_turn, 64);
    assert_eq!(server.limits, tui.limits);
    let benchmark = benchmark_defaults();
    assert_eq!(benchmark.limits.max_model_turns_per_run, 500);
    assert_eq!(benchmark.limits.max_tool_calls_per_run, 4096);
    assert_eq!(benchmark.limits, tui.limits);
    for settings in [tui, server, benchmark] {
        assert_eq!(settings.provider(), &ProviderSettings::default());
        assert_eq!(settings.server(), &ServerSettings::default());
        assert_eq!(settings.tools(), &ToolsSettings::default());
        assert_eq!(settings.tui(), &TuiSettings::default());
        assert_eq!(settings.provider_retry_backoff(), &[1, 2, 5, 10, 30, 60]);
    }
}

#[test]
fn tool_network_defaults_layers_and_cli_override_are_independent_of_budgets() {
    let mut settings = SettingsProfile::Tui.defaults();
    assert!(settings.tools().network_access);
    let limits = settings.limits();
    let provider = settings.provider().clone();
    let offline = r#"{"revision":1,"defaults":{"tools":{"network_access":false}}}"#;
    apply_layer(&mut settings, offline, SettingsProfile::Tui).unwrap();
    assert!(!settings.tools().network_access);
    let budgets = r#"{"revision":1,"defaults":{"tools":{"list_entry_limit":5}}}"#;
    apply_layer(&mut settings, budgets, SettingsProfile::Tui).unwrap();
    assert!(!settings.tools().network_access);
    settings.override_tool_network(None);
    assert!(!settings.tools().network_access);
    settings.override_tool_network(Some(parse_tool_network("enabled").unwrap()));
    assert!(settings.tools().network_access);
    assert_eq!(settings.tools().list_entry_limit, 5);
    assert_eq!(settings.limits(), limits);
    assert_eq!(settings.provider(), &provider);
    assert_eq!(
        serde_json::from_str::<Value>(&settings_json(&settings)).unwrap()["tools"]["network_access"],
        true
    );
    for value in ["null", "1", "\"enabled\""] {
        let invalid =
            format!(r#"{{"revision":1,"defaults":{{"tools":{{"network_access":{value}}}}}}}"#);
        assert!(apply_layer(&mut settings, &invalid, SettingsProfile::Tui).is_err());
    }
    let legacy: ToolsSettings =
        serde_json::from_str(r#"{"list_entry_limit":1,"search_file_bytes":2}"#).unwrap();
    assert!(legacy.network_access);

    assert_eq!(parse_tool_network("disabled"), Some(false));
    for invalid in ["", "Enabled", "off", "true", "enabled "] {
        assert_eq!(parse_tool_network(invalid), None);
    }
}

#[test]
fn overlay_layers_merge_partial_profile_values_in_order() {
    let dir = std::env::temp_dir().join(format!("nxa-settings-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let base = dir.join("arbitrary.data");
    let overlay = dir.join("overrides.without-jsonc-extension");
    std::fs::write(&base, r#"{"revision": 1, "defaults": {"runtime": {"max_model_turns_per_run": 100}}, "profiles": {"tui": {"runtime": {"tool_timeout_seconds": 900}}}}"#).unwrap();
    std::fs::write(
        &overlay,
        r#"{"revision": 1, "profiles": {"tui": {"runtime": {"max_model_turns_per_run": 200}}}}"#,
    )
    .unwrap();
    let actual = load_settings(SettingsProfile::Tui, Some(&base), &[overlay]).unwrap();
    assert_eq!(actual.limits.max_model_turns_per_run, 200);
    assert_eq!(actual.limits.per_tool_timeout, Duration::from_secs(900));
    assert_eq!(actual.limits.max_tool_calls_per_run, 4096);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_or_unknown_settings_fail_closed_including_inactive_profiles() {
    for text in [
        r#"{"revision":2}"#,
        r#"{"revision":1,"unknown":true}"#,
        r#"{"revision":1,"revision":1}"#,
        r#"{"revision":1,"defaults":{},"defaults":{}}"#,
        r#"{"revision":1,"profiles":{"other":{}}}"#,
        r#"{"revision":1,"profiles":{"server":{"runtime":{"unknown":1}}}}"#,
        r#"{"revision":1,"profiles":{"server":{"runtime":{"max_tool_calls_per_run":0}}}}"#,
        r#"{"revision":1,"profiles":{"server":{"provider":{"connect_timeout_seconds":0}}}}"#,
        r#"{"revision":1,"profiles":{"server":{"tui":{"unknown":true}}}}"#,
        r#"{"revision":1,"profiles":{"server":{"tui":{"display":{"tool_preview_lines":0}}}}}"#,
        r#"{"revision":1,"tui":{"theme":{"accent":123}}}"#,
        r#"{"revision":1,"tui":{"theme":{"accent":"not_a_color"}}}"#,
        r#"{"revision":1,"tui":{"theme":"green"}}"#,
        r#"{"revision":1,"defaults":{"runtime":{"max_tool_calls_per_run":-1}}}"#,
        r#"{"revision":1,"defaults":{"runtime":{"max_tool_calls_per_run":1.5}}}"#,
        r#"{"revision":1,"defaults":{"runtime":{"max_tool_calls_per_run":"3"}}}"#,
        r#"{"revision":1,"defaults":{"provider":{"retry_backoff_seconds":[]}}}"#,
        r#"{"revision":1,"defaults":{"provider":{"retry_backoff_seconds":[2,1]}}}"#,
        r#"{"revision":1,"defaults":{"provider":{"retry_backoff_seconds":[true]}}}"#,
        r#"{"revision":1,"defaults":{"provider":{"context_discovery_timeout_seconds":86401}}}"#,
        r#"{"revision":1,"defaults":{"provider":{"connect_timeout_seconds":86401}}}"#,
        r#"{"revision":1,"defaults":{"provider":{"fallback_call_timeout_seconds":"5"}}}"#,
        r#"{"revision":1,"defaults":{"tui":1}}"#,
        r#"{"revision":1,"defaults":{"runtime":[]}}"#,
        "revision = 1",
    ] {
        assert!(
            apply_layer(
                &mut SettingsProfile::Tui.defaults(),
                text,
                SettingsProfile::Tui
            )
            .is_err(),
            "accepted {text}"
        );
    }
}

#[test]
fn argument_budget_defaults_and_overrides() {
    for profile in [SettingsProfile::Server, SettingsProfile::Tui] {
        let mut settings = profile.defaults();
        assert_eq!(settings.limits.max_arg_assembly_bytes, 524_288);
        for bytes in [65_536, 1_048_576, 1_048_577] {
            let layer = serde_json::json!({
                "revision": 1, "defaults": {"runtime": {"max_arg_assembly_bytes": bytes}}
            });
            let result = apply_layer(&mut settings, &layer.to_string(), profile);
            if bytes > Limits::MAX_ARG_ASSEMBLY_BYTES {
                assert!(result.is_err());
            } else {
                result.unwrap();
                assert_eq!(settings.limits.max_arg_assembly_bytes, bytes);
            }
        }
    }
}

#[test]
fn checked_in_base_jsonc_matches_all_default_fields() {
    let text = include_str!("../../../../config/base.jsonc");
    for profile in [SettingsProfile::Tui, SettingsProfile::Server] {
        let mut settings = profile.defaults();
        apply_layer(&mut settings, text, profile).unwrap();
        settings.limits.validate().unwrap();
        assert_eq!(settings, profile.defaults());
        let layer = parse_settings(text).unwrap();
        let printed: Value = serde_json::from_str(&settings_json(&settings)).unwrap();
        assert_eq!(
            layer["profiles"][profile.key()]["runtime"],
            printed["runtime"]
        );
        assert_eq!(layer["defaults"]["provider"], printed["provider"]);
        assert_eq!(layer["defaults"]["server"], printed["server"]);
        assert_eq!(layer["defaults"]["tools"], printed["tools"]);
        assert_eq!(layer["defaults"]["launch"], printed["launch"]);
        assert_eq!(layer["tui"], printed["tui"]);
    }
}

#[test]
fn checked_in_benchmark_jsonc_is_an_ordinary_layer() {
    let text = include_str!("../../../../config/benchmark.jsonc");
    for profile in [
        SettingsProfile::Tui,
        SettingsProfile::Server,
        SettingsProfile::Benchmark,
    ] {
        let mut settings = profile.defaults();
        apply_layer(&mut settings, text, profile).unwrap();
        assert_eq!(settings, benchmark_defaults());
    }
    let dir = std::env::temp_dir().join(format!("nxa-renamed-settings-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("anything.custom");
    std::fs::write(&path, text).unwrap();
    assert_eq!(
        load_settings(SettingsProfile::Server, Some(&path), &[]).unwrap(),
        benchmark_defaults()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn settings_size_budget_applies_before_parsing_and_during_reads() {
    let prefix = "{\"revision\": 1}\n//";
    let boundary = format!("{prefix}{}", "x".repeat(MAX_DOCUMENT_BYTES - prefix.len()));
    apply_layer(
        &mut SettingsProfile::Tui.defaults(),
        &boundary,
        SettingsProfile::Tui,
    )
    .unwrap();
    let text = format!("{prefix}{}", "x".repeat(MAX_DOCUMENT_BYTES));
    assert!(
        apply_layer(
            &mut SettingsProfile::Tui.defaults(),
            &text,
            SettingsProfile::Tui
        )
        .is_err()
    );
    let dir = std::env::temp_dir().join(format!("nxa-large-settings-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("large.jsonc");
    std::fs::write(&path, text).unwrap();
    assert!(load_settings(SettingsProfile::Tui, Some(&path), &[]).is_err());
    let base = dir.join("base.jsonc");
    std::fs::write(&base, r#"{"revision":1}"#).unwrap();
    assert!(load_settings(SettingsProfile::Tui, Some(&base), &[path]).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn output_is_plain_pretty_json_with_complete_effective_sections() {
    let settings = SettingsProfile::Tui.defaults();
    let text = settings_json(&settings);
    assert!(text.starts_with("{\n  "));
    let output: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        output["provider"],
        serde_json::to_value(settings.provider()).unwrap()
    );
    assert_eq!(output["tui"], serde_json::to_value(settings.tui()).unwrap());
    assert_eq!(
        output["server"],
        serde_json::to_value(settings.server()).unwrap()
    );
    assert_eq!(output["runtime"].as_object().unwrap().len(), 12);
    assert_eq!(
        output["tools"],
        serde_json::to_value(settings.tools()).unwrap()
    );
}

#[test]
fn tools_layers_merge_defaults_profiles_and_overlays_in_order() {
    for profile in [
        SettingsProfile::Tui,
        SettingsProfile::Server,
        SettingsProfile::Benchmark,
    ] {
        let mut settings = profile.defaults();
        apply_layer(&mut settings, r#"{"revision":1,"defaults":{"tools":{"list_entry_limit":100,"search_file_bytes":1000}},"profiles":{"tui":{"tools":{"list_entry_limit":50}},"server":{"tools":{"list_entry_limit":25}}}}"#, profile).unwrap();
        assert_eq!(
            settings.tools().list_entry_limit,
            if profile == SettingsProfile::Tui {
                50
            } else {
                25
            }
        );
        assert_eq!(settings.tools().search_file_bytes, 1000);
        apply_layer(
            &mut settings,
            r#"{"revision":1,"defaults":{"tools":{"search_file_bytes":500}}}"#,
            profile,
        )
        .unwrap();
        assert_eq!(settings.tools().search_file_bytes, 500);
        assert_eq!(
            settings.tools().list_entry_limit,
            if profile == SettingsProfile::Tui {
                50
            } else {
                25
            }
        );
        let output: Value = serde_json::from_str(&settings_json(&settings)).unwrap();
        assert_eq!(
            output["tools"],
            serde_json::to_value(settings.tools()).unwrap()
        );
    }
}

#[test]
fn tools_bounds_types_and_unknown_fields_fail_closed_in_all_profiles() {
    assert_eq!(ToolsSettings::default().list_entry_limit, LIST_ENTRY_LIMIT);
    assert_eq!(
        ToolsSettings::default().search_file_bytes,
        SEARCH_FILE_BYTES
    );
    ToolsSettings::default().validate().unwrap();
    let search_max = usize::try_from(SEARCH_FILE_BYTES).unwrap();
    for (key, upper) in [
        ("list_entry_limit", LIST_ENTRY_LIMIT),
        ("search_file_bytes", search_max),
    ] {
        for value in [serde_json::json!(1), serde_json::json!(upper)] {
            let mut settings = SettingsProfile::Tui.defaults();
            let document = serde_json::json!({"revision":1,"defaults":{"tools":{key:value}}});
            apply_layer(&mut settings, &document.to_string(), SettingsProfile::Tui).unwrap();
            settings.tools().validate().unwrap();
        }
        for value in [
            serde_json::json!(0),
            serde_json::json!(upper + 1),
            serde_json::json!(-1),
            serde_json::json!(1.5),
            serde_json::json!(true),
            serde_json::json!(null),
            serde_json::json!("1"),
        ] {
            for location in ["defaults", "active", "inactive"] {
                let tools = serde_json::json!({key:value});
                let document = match location {
                    "defaults" => serde_json::json!({"revision":1,"defaults":{"tools":tools}}),
                    "active" => {
                        serde_json::json!({"revision":1,"profiles":{"tui":{"tools":tools}}})
                    }
                    _ => {
                        serde_json::json!({"revision":1,"profiles":{"server":{"tools":tools}}})
                    }
                };
                assert!(
                    apply_layer(
                        &mut SettingsProfile::Tui.defaults(),
                        &document.to_string(),
                        SettingsProfile::Tui
                    )
                    .is_err(),
                    "accepted {document}"
                );
            }
        }
    }
    for tools in [
        serde_json::json!({"unknown":1}),
        serde_json::json!(null),
        serde_json::json!(1),
    ] {
        let document = serde_json::json!({"revision":1,"profiles":{"server":{"tools":tools}}});
        assert!(
            apply_layer(
                &mut SettingsProfile::Tui.defaults(),
                &document.to_string(),
                SettingsProfile::Tui
            )
            .is_err()
        );
    }
    assert!(
        serde_json::from_value::<ToolsSettings>(
            serde_json::json!({"list_entry_limit":1,"search_file_bytes":1,"unknown":1})
        )
        .is_err()
    );
}

#[test]
fn server_layers_merge_all_fields_in_profile_and_overlay_order() {
    let mut settings = SettingsProfile::Server.defaults();
    assert_eq!(
        settings.server(),
        &ServerSettings {
            max_connections: 64,
            max_sessions: 128,
            session_idle_seconds: 1_800,
            session_cleanup_interval_seconds: 60,
            exploration_models: Vec::new(),
        }
    );
    apply_layer(&mut settings, r#"{"revision":1,"defaults":{"server":{"max_connections":32,"max_sessions":64,"session_idle_seconds":900,"session_cleanup_interval_seconds":30}},"profiles":{"server":{"server":{"max_connections":16,"session_idle_seconds":600}},"tui":{"server":{"max_sessions":2}}}}"#, SettingsProfile::Server).unwrap();
    assert_eq!(
        settings.server(),
        &ServerSettings {
            max_connections: 16,
            max_sessions: 64,
            session_idle_seconds: 600,
            session_cleanup_interval_seconds: 30,
            exploration_models: Vec::new(),
        }
    );
    apply_layer(&mut settings, r#"{"revision":1,"defaults":{"server":{"max_sessions":8}},"profiles":{"server":{"server":{"session_cleanup_interval_seconds":5}}}}"#, SettingsProfile::Server).unwrap();
    assert_eq!(
        settings.server(),
        &ServerSettings {
            max_connections: 16,
            max_sessions: 8,
            session_idle_seconds: 600,
            session_cleanup_interval_seconds: 5,
            exploration_models: Vec::new(),
        }
    );
}

#[test]
fn launch_defaults_merge_and_validate_references_without_exposing_secrets() {
    let mut settings = SettingsProfile::Tui.defaults();
    apply_layer(
        &mut settings,
        r#"{"revision":1,"defaults":{"launch":{"execution":"container","tools_root":"workspace","auth_token_env":"NXA_TOKEN","server_port":9000}},"profiles":{"tui":{"launch":{"strict_tools":true}}}}"#,
        SettingsProfile::Tui,
    )
    .unwrap();
    assert_eq!(settings.launch.execution, Some(ExecutionMode::Container));
    assert_eq!(settings.launch.strict_tools, Some(true));
    assert_eq!(settings.launch.tools_root.as_deref(), Some("workspace"));
    assert_eq!(settings.launch.server_port, Some(9000));
    assert_eq!(settings.launch.auth_token_env.as_deref(), Some("NXA_TOKEN"));
    let output: Value = serde_json::from_str(&settings_json(&settings)).unwrap();
    assert_eq!(output["launch"]["auth_token_env"], "NXA_TOKEN");
    assert!(output["launch"].get("token").is_none());
    apply_layer(
        &mut settings,
        r#"{"revision":1,"profiles":{"tui":{"launch":{"execution":null,"strict_tools":null,"server_port":null}}}}"#,
        SettingsProfile::Tui,
    )
    .unwrap();
    assert_eq!(settings.launch.execution, Some(ExecutionMode::Container));
    assert_eq!(settings.launch.strict_tools, Some(true));
    assert_eq!(settings.launch.server_port, Some(9000));

    for invalid in [
        r#"{"revision":1,"defaults":{"launch":{"execution":"remote"}}}"#,
        r#"{"revision":1,"defaults":{"launch":{"server_tools":"admin"}}}"#,
        r#"{"revision":1,"defaults":{"launch":{"server_port":65536}}}"#,
        r#"{"revision":1,"defaults":{"launch":{"tools_root":""}}}"#,
        r#"{"revision":1,"defaults":{"launch":{"auth_token_env":"BAD-NAME"}}}"#,
        r#"{"revision":1,"defaults":{"launch":[]}}"#,
        r#"{"revision":1,"defaults":{"launch":["container",true,"workspace",9000,"real","sessions","TOKEN"]}}"#,
        r#"{"revision":1,"profiles":{"server":{"launch":[]}}}"#,
        r#"{"revision":1,"profiles":{"server":{"launch":{"unexpected":true}}}}"#,
    ] {
        assert!(
            apply_layer(
                &mut SettingsProfile::Tui.defaults(),
                invalid,
                SettingsProfile::Tui
            )
            .is_err(),
            "accepted {invalid}"
        );
    }
}

#[test]
fn server_tools_defaults_to_none_and_rejects_legacy_fake() {
    let settings = SettingsProfile::Server.defaults();
    assert_eq!(
        settings.launch().server_tools,
        Some(ServerToolsMode::Disabled)
    );
    let printed: Value = serde_json::from_str(&settings_json(&settings)).unwrap();
    assert_eq!(printed["launch"]["server_tools"], "none");

    let mut settings = SettingsProfile::Server.defaults();
    apply_layer(
        &mut settings,
        r#"{"revision":1,"defaults":{"launch":{"server_tools":"none"}}}"#,
        SettingsProfile::Server,
    )
    .unwrap();
    apply_layer(
        &mut settings,
        r#"{"revision":1,"profiles":{"server":{"launch":{"server_tools":"real"}}}}"#,
        SettingsProfile::Server,
    )
    .unwrap();
    assert_eq!(settings.launch().server_tools, Some(ServerToolsMode::Real));

    for (profile, document) in [
        (
            SettingsProfile::Server,
            r#"{"revision":1,"defaults":{"launch":{"server_tools":"fake"}}}"#,
        ),
        (
            SettingsProfile::Tui,
            r#"{"revision":1,"profiles":{"server":{"launch":{"server_tools":"fake"}}}}"#,
        ),
    ] {
        let mut settings = profile.defaults();
        let error = apply_layer(&mut settings, document, profile).unwrap_err();
        assert_eq!(error.message(), "server_tools fake was removed; use none");
    }
}

#[test]
fn server_bounds_types_and_unknown_fields_are_checked_in_inactive_profiles() {
    for (key, upper) in [
        ("max_connections", 64),
        ("max_sessions", 128),
        ("session_idle_seconds", 86_400),
        ("session_cleanup_interval_seconds", 86_400),
    ] {
        for value in [
            "0".to_owned(),
            (upper + 1).to_string(),
            "-1".into(),
            "1.5".into(),
            "true".into(),
            "null".into(),
            "\"1\"".into(),
        ] {
            for location in ["defaults", "active", "inactive"] {
                let server =
                    serde_json::from_str::<Value>(&format!(r#"{{"{key}":{value}}}"#)).unwrap();
                let document = match location {
                    "defaults" => {
                        serde_json::json!({"revision":1,"defaults":{"server":server}})
                    }
                    "active" => {
                        serde_json::json!({"revision":1,"profiles":{"tui":{"server":server}}})
                    }
                    _ => {
                        serde_json::json!({"revision":1,"profiles":{"server":{"server":server}}})
                    }
                };
                assert!(
                    apply_layer(
                        &mut SettingsProfile::Tui.defaults(),
                        &document.to_string(),
                        SettingsProfile::Tui
                    )
                    .is_err(),
                    "accepted {document}"
                );
            }
        }
        for value in [1, upper] {
            let document =
                format!(r#"{{"revision":1,"defaults":{{"server":{{"{key}":{value}}}}}}}"#);
            apply_layer(
                &mut SettingsProfile::Tui.defaults(),
                &document,
                SettingsProfile::Tui,
            )
            .unwrap();
        }
    }
    for server in [
        serde_json::json!({"unknown":1}),
        serde_json::json!(1),
        serde_json::json!(null),
    ] {
        let document = serde_json::json!({"revision":1,"profiles":{"server":{"server":server}}});
        assert!(
            apply_layer(
                &mut SettingsProfile::Tui.defaults(),
                &document.to_string(),
                SettingsProfile::Tui
            )
            .is_err()
        );
    }
}

#[test]
fn provider_validation_matches_adapter_deadline_bounds() {
    let mut settings = ProviderSettings::default();
    settings.validate().unwrap();
    settings.connect_timeout_seconds = 86_400;
    settings.context_discovery_timeout_seconds = 86_400;
    settings.fallback_call_timeout_seconds = 86_400;
    settings.validate().unwrap();
    for key in [
        "connect_timeout_seconds",
        "context_discovery_timeout_seconds",
    ] {
        let text = format!(r#"{{"revision":1,"defaults":{{"provider":{{"{key}":86401}}}}}}"#);
        assert!(
            apply_layer(
                &mut SettingsProfile::Tui.defaults(),
                &text,
                SettingsProfile::Tui
            )
            .is_err()
        );
    }
    settings.fallback_call_timeout_seconds = 86_401;
    assert!(settings.validate().is_err());
    for delays in [vec![], vec![0], vec![3_601], vec![2, 1], vec![1; 9]] {
        let settings = ProviderSettings {
            retry_backoff_seconds: delays,
            ..ProviderSettings::default()
        };
        assert!(settings.validate().is_err());
    }
}

#[test]
fn tui_nested_partial_layers_preserve_prior_overrides() {
    let mut settings = SettingsProfile::Tui.defaults();
    apply_layer(
        &mut settings,
        r##"{"revision":1,"tui":{"theme":{"accent":"#123456"},"display":{"tool_preview_lines":20}}}"##,
        SettingsProfile::Tui,
    )
    .unwrap();
    apply_layer(&mut settings, r#"{"revision":1,"defaults":{"tui":{"theme":{"warning":"red"}}},"profiles":{"tui":{"tui":{"display":{"picker_visible_rows":12}}}}}"#, SettingsProfile::Tui).unwrap();
    let mut expected = TuiSettings::default();
    expected.theme.accent = "#123456".into();
    expected.theme.warning = "red".into();
    expected.display.tool_preview_lines = 20;
    expected.display.picker_visible_rows = 12;
    assert_eq!(settings.tui(), &expected);
}

#[test]
fn deep_partial_merge_preserves_nested_defaults_and_rejects_unknown_shapes() {
    let mut value = serde_json::json!({"theme": {"a": "old", "b": "keep"}, "count": 1});
    merge_partial(&mut value, &serde_json::json!({"theme": {"a": "new"}})).unwrap();
    assert_eq!(
        value,
        serde_json::json!({"theme": {"a": "new", "b": "keep"}, "count": 1})
    );
    assert!(merge_partial(&mut value, &serde_json::json!({"theme": {"unknown": 1}})).is_err());
    assert!(merge_partial(&mut value, &serde_json::json!({"theme": 1})).is_err());
}

#[test]
fn launch_mode_preserves_legacy_resolution_and_rejects_incompatible_explicit_modes() {
    use PermissionMode::{Development, Strict, Unrestricted};
    let mut settings = SettingsProfile::Server.defaults();
    settings.legacy_strict_tools_required = true;
    settings.launch.strict_tools = Some(false);
    assert_eq!(
        settings.resolve_permission_mode(None, false, true),
        Ok(Development)
    );
    assert_eq!(settings.permission_mode(), None);
    assert!(
        settings
            .resolve_permission_mode(Some(Unrestricted), false, true)
            .is_err()
    );
    assert!(
        settings
            .resolve_permission_mode(Some(Development), false, true)
            .is_err()
    );
    assert!(
        settings
            .resolve_permission_mode(Some(Strict), false, false)
            .is_err()
    );
    assert_eq!(
        settings.resolve_permission_mode(Some(Strict), true, true),
        Ok(Strict)
    );
    assert!(
        settings
            .resolve_permission_mode(Some(Development), false, true)
            .is_err()
    );
    let mut settings = SettingsProfile::Server.defaults();
    settings.override_tool_network(Some(false));
    assert!(
        settings
            .resolve_permission_mode(Some(Unrestricted), false, true)
            .is_err()
    );
    assert!(
        settings
            .resolve_permission_mode(Some(Development), true, true)
            .is_err()
    );
    assert_eq!(
        settings.resolve_permission_mode(None, true, true),
        Ok(Strict)
    );
    assert_eq!(settings.permission_mode(), None);
}

#[test]
fn permission_mode_api_and_closed_tools_validation() {
    for (mode, text) in [
        (PermissionMode::Strict, "strict"),
        (PermissionMode::Development, "development"),
        (PermissionMode::Unrestricted, "unrestricted"),
    ] {
        assert_eq!(mode.as_str(), text);
        assert_eq!(PermissionMode::parse(text), Some(mode));
    }
    for invalid in ["", "Strict", "DEVELOPMENT", " restricted", "unrestricted "] {
        assert_eq!(PermissionMode::parse(invalid), None);
    }
    let legacy: ToolsSettings =
        serde_json::from_str(r#"{"list_entry_limit":1,"search_file_bytes":2}"#).unwrap();
    assert_eq!(legacy.permission_mode, None);
    assert!(
        !serde_json::to_string(&legacy)
            .unwrap()
            .contains("permission_mode")
    );
    let explicit: ToolsSettings = serde_json::from_str(
        r#"{"list_entry_limit":1,"search_file_bytes":2,"permission_mode":"development"}"#,
    )
    .unwrap();
    assert_eq!(explicit.permission_mode, Some(PermissionMode::Development));
    assert_eq!(
        serde_json::from_str::<Value>(&serde_json::to_string(&explicit).unwrap()).unwrap()["permission_mode"],
        "development"
    );
    for value in ["null", "1", "true", "\"Development\"", "\"unknown\""] {
        let document =
            format!(r#"{{"list_entry_limit":1,"search_file_bytes":2,"permission_mode":{value}}}"#);
        assert!(
            serde_json::from_str::<ToolsSettings>(&document).is_err(),
            "accepted {document}"
        );
        let layer =
            format!(r#"{{"revision":1,"defaults":{{"tools":{{"permission_mode":{value}}}}}}}"#);
        assert!(
            apply_layer(
                &mut SettingsProfile::Tui.defaults(),
                &layer,
                SettingsProfile::Tui
            )
            .is_err(),
            "accepted {layer}"
        );
    }
    let mut settings = SettingsProfile::Tui.defaults();
    apply_layer(
        &mut settings,
        r#"{"revision":1,"defaults":{"tools":{"permission_mode":"unrestricted"}}}"#,
        SettingsProfile::Tui,
    )
    .unwrap();
    assert_eq!(
        settings.permission_mode(),
        Some(PermissionMode::Unrestricted)
    );
    let printed: Value = serde_json::from_str(&settings_json(&settings)).unwrap();
    assert_eq!(printed["tools"]["permission_mode"], "unrestricted");
}

#[test]
fn active_permission_modes_must_agree_and_inactive_profiles_do_not_select() {
    let mut settings = SettingsProfile::Tui.defaults();
    apply_layer(
        &mut settings,
        r#"{"revision":1,"defaults":{"tools":{"permission_mode":"strict"}},"profiles":{"tui":{"tools":{"permission_mode":"strict"}},"server":{"tools":{"permission_mode":"development"}}}}"#,
        SettingsProfile::Tui,
    )
    .unwrap();
    assert_eq!(settings.permission_mode(), Some(PermissionMode::Strict));
    apply_layer(
        &mut settings,
        r#"{"revision":1,"profiles":{"tui":{"tools":{"permission_mode":"strict"}}}}"#,
        SettingsProfile::Tui,
    )
    .unwrap();
    assert_eq!(settings.permission_mode(), Some(PermissionMode::Strict));
    assert!(
        apply_layer(
            &mut settings,
            r#"{"revision":1,"profiles":{"tui":{"tools":{"permission_mode":"development"}}}}"#,
            SettingsProfile::Tui,
        )
        .is_err()
    );
    let mut server = SettingsProfile::Server.defaults();
    assert!(
        apply_layer(
            &mut server,
            r#"{"revision":1,"defaults":{"tools":{"permission_mode":"strict"}},"profiles":{"server":{"tools":{"permission_mode":"development"}}}}"#,
            SettingsProfile::Server,
        )
        .is_err()
    );
    assert!(
        apply_layer(
            &mut SettingsProfile::Tui.defaults(),
            r#"{"revision":1,"profiles":{"server":{"tools":{"permission_mode":"bad"}}}}"#,
            SettingsProfile::Tui,
        )
        .is_err()
    );
}

#[test]
fn legacy_strict_in_any_active_layer_is_sticky_and_conflicts_only_with_modes() {
    let mut settings = SettingsProfile::Tui.defaults();
    apply_layer(
        &mut settings,
        r#"{"revision":1,"defaults":{"launch":{"strict_tools":true}}}"#,
        SettingsProfile::Tui,
    )
    .unwrap();
    assert!(settings.legacy_strict_tools_required());
    apply_layer(
        &mut settings,
        r#"{"revision":1,"profiles":{"tui":{"launch":{"strict_tools":false}}}}"#,
        SettingsProfile::Tui,
    )
    .unwrap();
    assert_eq!(settings.launch().strict_tools, Some(false));
    assert!(settings.legacy_strict_tools_required());
    assert_eq!(settings.permission_mode(), None);
    assert!(
        apply_layer(
            &mut settings,
            r#"{"revision":1,"profiles":{"tui":{"tools":{"permission_mode":"development"}}}}"#,
            SettingsProfile::Tui,
        )
        .is_err()
    );

    let mut strict = SettingsProfile::Tui.defaults();
    apply_layer(
        &mut strict,
        r#"{"revision":1,"defaults":{"launch":{"strict_tools":true},"tools":{"permission_mode":"strict"}}}"#,
        SettingsProfile::Tui,
    )
    .unwrap();
    assert!(strict.legacy_strict_tools_required());
    assert_eq!(strict.permission_mode(), Some(PermissionMode::Strict));
    assert!(
        apply_layer(
            &mut SettingsProfile::Tui.defaults(),
            r#"{"revision":1,"defaults":{"launch":{"strict_tools":true},"tools":{"permission_mode":"development"}}}"#,
            SettingsProfile::Tui,
        )
        .is_err()
    );

    let mut inactive = SettingsProfile::Tui.defaults();
    apply_layer(
        &mut inactive,
        r#"{"revision":1,"profiles":{"server":{"launch":{"strict_tools":true}}}}"#,
        SettingsProfile::Tui,
    )
    .unwrap();
    assert!(!inactive.legacy_strict_tools_required());
    let mut legacy_false = SettingsProfile::Tui.defaults();
    apply_layer(
        &mut legacy_false,
        r#"{"revision":1,"defaults":{"launch":{"strict_tools":false}}}"#,
        SettingsProfile::Tui,
    )
    .unwrap();
    assert!(!legacy_false.legacy_strict_tools_required());
    assert_eq!(legacy_false.permission_mode(), None);
}

#[test]
fn load_settings_checks_conflicts_across_base_and_overlays() {
    let dir = std::env::temp_dir().join(format!(
        "nxa-settings-permission-modes-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let base = dir.join("base.jsonc");
    let overlay = dir.join("overlay.jsonc");
    std::fs::write(
        &base,
        r#"{"revision":1,"defaults":{"launch":{"strict_tools":true}}}"#,
    )
    .unwrap();
    std::fs::write(
        &overlay,
        r#"{"revision":1,"profiles":{"tui":{"launch":{"strict_tools":false}}}}"#,
    )
    .unwrap();
    let loaded = load_settings(
        SettingsProfile::Tui,
        Some(&base),
        std::slice::from_ref(&overlay),
    )
    .unwrap();
    assert!(loaded.legacy_strict_tools_required());
    assert_eq!(loaded.launch().strict_tools, Some(false));

    std::fs::write(
        &base,
        r#"{"revision":1,"defaults":{"tools":{"permission_mode":"development"}}}"#,
    )
    .unwrap();
    std::fs::write(
        &overlay,
        r#"{"revision":1,"profiles":{"tui":{"tools":{"permission_mode":"strict"}}}}"#,
    )
    .unwrap();
    assert!(
        load_settings(
            SettingsProfile::Tui,
            Some(&base),
            std::slice::from_ref(&overlay)
        )
        .is_err()
    );
    std::fs::write(
        &overlay,
        r#"{"revision":1,"profiles":{"tui":{"tools":{"permission_mode":"development"}},"server":{"tools":{"permission_mode":"strict"}}}}"#,
    )
    .unwrap();
    let loaded = load_settings(
        SettingsProfile::Tui,
        Some(&base),
        std::slice::from_ref(&overlay),
    )
    .unwrap();
    assert_eq!(loaded.permission_mode(), Some(PermissionMode::Development));
    std::fs::remove_dir_all(dir).unwrap();
}
