use super::*;
use nxa_core::{CallId, NormalizedArgs, RunId, TurnId};
use nxa_validation::{MAX_ARGS_DEPTH, MAX_ARGS_NODES};

fn call(tool: &str, revision: u32, args: &str) -> ToolCall {
    ToolCall::new(
        RunId::new("run-1").expect("valid"),
        TurnId::new("turn-1").expect("valid"),
        CallId::new("call-1").expect("valid"),
        ToolId::new(tool, revision).expect("valid"),
        NormalizedArgs::new(args).expect("valid args build"),
    )
}

#[test]
fn scoped_reads_are_automatic_mutations_require_confirmation() {
    let policy = Policy::m0_test();
    let read = ToolId::new("host_read", M0_REVISION).expect("valid");
    let search = ToolId::new("host_search", M0_REVISION).expect("valid");
    let write = ToolId::new("host_write", M0_REVISION).expect("valid");
    let exec = ToolId::new("host_exec", M0_REVISION).expect("valid");
    assert!(!policy.requires_approval(ToolAccess::Read, &read));
    assert!(!policy.requires_approval(ToolAccess::Read, &search));
    assert!(policy.requires_approval(ToolAccess::Mutation, &write));
    assert!(policy.requires_approval(ToolAccess::Process, &exec));
    assert_eq!(policy.revision(), M0_REVISION);
}

#[test]
fn windows_beta_automates_only_scoped_project_creation() {
    let policy = Policy::windows_beta();
    let write = call(
        "host_write",
        M0_REVISION,
        r#"{"path":"src/new.txt","content":"fixture"}"#,
    );
    assert!(
        !policy
            .call_requires_approval(&write, &[], ToolAccess::Mutation)
            .unwrap()
    );
    assert_eq!(
        policy
            .authorize_with_directories(&write, &[], ToolAccess::Mutation)
            .unwrap()
            .as_str(),
        "path:src/new.txt",
    );
    assert!(
        Policy::m0_test()
            .authorize_with_directories(&write, &[], ToolAccess::Mutation)
            .is_err()
    );
    assert!(policy.requires_approval(ToolAccess::Unknown, write.tool()));
    for name in ["host_patch", "plugin_fixture"] {
        let tool = ToolId::new(name, M0_REVISION).unwrap();
        assert!(policy.requires_approval(ToolAccess::Mutation, &tool));
        assert!(policy.requires_approval(ToolAccess::Process, &tool));
    }
    for path in [
        "../outside.txt",
        "/outside.txt",
        "C:/outside.txt",
        ".",
        "a\\b.txt",
    ] {
        let args = serde_json::json!({"path": path, "content": ""}).to_string();
        let call = call("host_write", M0_REVISION, &args);
        assert!(
            policy
                .authorize_with_directories(&call, &[], ToolAccess::Mutation)
                .is_err()
        );
    }
    let extra = call(
        "host_write",
        M0_REVISION,
        r#"{"path":"new.txt","content":"","overwrite":true}"#,
    );
    assert!(
        policy
            .authorize_with_directories(&extra, &[], ToolAccess::Mutation)
            .is_err()
    );
}

#[test]
fn windows_workspace_exec_keeps_exact_scope_and_rejects_external_authority() {
    let policy = Policy::windows_beta();
    let strict = Policy::m0_test();
    let argv = serde_json::json!([
        r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "Write-Output 'fixture'"
    ]);
    let args = serde_json::json!({"argv": argv});
    let exec = call("host_exec", M0_REVISION, &args.to_string());
    assert!(
        !policy
            .call_requires_approval(&exec, &[], ToolAccess::Process)
            .unwrap()
    );
    assert!(policy.requires_approval(ToolAccess::Mutation, exec.tool()));
    assert!(
        strict
            .call_requires_approval(&exec, &[], ToolAccess::Process)
            .unwrap()
    );
    assert_eq!(
        policy
            .authorize_with_directories(&exec, &[], ToolAccess::Process)
            .unwrap(),
        strict.approval_scope(&exec).unwrap()
    );
    assert!(
        policy
            .authorize_with_directories(&exec, &[], ToolAccess::Mutation)
            .is_err()
    );
    assert!(policy.approval_directory(&exec).unwrap().is_none());
    for args in [
        serde_json::json!({"argv": argv, "write_dir":"C:/elsewhere"}),
        serde_json::json!({"argv": argv, "network": true}),
        serde_json::json!({"argv": ["powershell.exe"]}),
        serde_json::json!({"command": "Write-Output 'fixture'"}),
    ] {
        let exec = call("host_exec", M0_REVISION, &args.to_string());
        assert!(
            policy
                .authorize_with_directories(&exec, &[], ToolAccess::Process)
                .is_err()
        );
    }
}

#[cfg(feature = "container")]
#[test]
fn container_policy_accepts_only_container_tool_contract_revisions() {
    let policy = Policy::container();
    assert!(policy.validate().is_ok());
    assert!(policy.accepts_tool_revision("host_read", M0_REVISION));
    assert!(policy.accepts_tool_revision("host_exec", M0_REVISION + 2));
    assert!(!policy.accepts_tool_revision("host_exec", M0_REVISION));
    assert!(!policy.accepts_tool_revision("host_exec", M0_REVISION + 1));
    assert!(!policy.accepts_tool_revision("host_write", M0_REVISION + 1));

    let exec = call("host_exec", M0_REVISION + 2, r#"{"argv":["true"]}"#);
    assert_eq!(
        policy
            .authorize_with_directories(&exec, &[], ToolAccess::Process)
            .expect("container exec is scoped"),
        bounded_scope("/workspace").expect("static scope")
    );
    assert!(
        policy
            .authorize_with_directories(&exec, &[], ToolAccess::Mutation)
            .is_err()
    );
}

#[test]
fn access_classification_overrides_name_conventions() {
    let policy = Policy::m0_test();
    let read_named = ToolId::new("host_read", M0_REVISION).expect("valid");
    // The same allowlisted read name is refused automatic treatment under
    // any non-read registration category.
    assert!(!policy.requires_approval(ToolAccess::Read, &read_named));
    assert!(policy.requires_approval(ToolAccess::Mutation, &read_named));
    assert!(policy.requires_approval(ToolAccess::Process, &read_named));
    assert!(policy.requires_approval(ToolAccess::Unknown, &read_named));

    // A non-standard name requires approval under every category, because
    // classification alone never grants automatic execution.
    let custom = ToolId::new("custom_tool", M0_REVISION).expect("valid");
    for access in [
        ToolAccess::Read,
        ToolAccess::Mutation,
        ToolAccess::Process,
        ToolAccess::Unknown,
    ] {
        assert!(policy.requires_approval(access, &custom), "{access:?}");
    }
}

#[cfg(feature = "session-tasks-internal")]
#[test]
fn background_commands_inherit_foreground_consent() {
    let mut policy = Policy::development(&std::env::temp_dir()).unwrap();
    policy.enable_session_commands();
    let foreground = call("host_exec", M0_REVISION, r#"{"argv":["true"]}"#);
    let bg = call(
        "host_exec",
        M0_REVISION,
        r#"{"argv":["true"],"background":true}"#,
    );
    assert_eq!(
        policy
            .call_requires_approval(&bg, &[], ToolAccess::Process)
            .unwrap(),
        policy
            .call_requires_approval(&foreground, &[], ToolAccess::Process)
            .unwrap()
    );
    assert_eq!(
        policy
            .authorize_with_directories(&bg, &[], ToolAccess::Process)
            .unwrap()
            .as_str(),
        "exec:background"
    );
    assert!(policy.approval_preview(&bg).unwrap().contains("background"));
    let external = call(
        "host_exec",
        M0_REVISION,
        r#"{"argv":["true"],"write_dir":".","background":true}"#,
    );
    assert!(policy.approval_scope(&external).is_err());
    assert!(
        policy
            .authorize_with_directories(&external, &[], ToolAccess::Process)
            .is_err()
    );
    for mode in ["steer", "queue"] {
        let request = call(
            "host_exec",
            M0_REVISION,
            &format!(r#"{{"argv":["true"],"background":true,"delivery":"{mode}"}}"#),
        );
        assert_eq!(
            policy
                .call_requires_approval(&request, &[], ToolAccess::Process)
                .unwrap(),
            policy
                .call_requires_approval(&foreground, &[], ToolAccess::Process)
                .unwrap(),
            "{mode} must match foreground policy"
        );
        assert_eq!(
            policy
                .authorize_with_directories(&request, &[], ToolAccess::Process)
                .unwrap()
                .as_str(),
            format!("exec:background:{mode}")
        );
        assert_eq!(
            policy.approval_scope(&request).unwrap().as_str(),
            format!("exec:background:{mode}")
        );
    }
    for args in [
        r#"{"argv":["true"],"delivery":"queue"}"#,
        r#"{"argv":["true"],"background":true,"delivery":"invalid"}"#,
    ] {
        let request = call("host_exec", M0_REVISION, args);
        assert!(
            policy
                .call_requires_approval(&request, &[], ToolAccess::Process)
                .is_err()
        );
    }
}

#[cfg(feature = "session-tasks-internal")]
#[test]
fn task_tool_is_automatic_only_for_bound_session_controls() {
    let unbound = Policy::development(&std::env::temp_dir()).unwrap();
    let mut policy = unbound.clone();
    policy.enable_session_commands();
    for args in [
        r#"{"action":"list"}"#,
        r#"{"action":"output","task_id":"t1"}"#,
        r#"{"action":"wait","task_id":"t1"}"#,
        r#"{"action":"stop","task_id":"t1"}"#,
    ] {
        let control = call("task", M0_REVISION, args);
        assert_eq!(
            policy
                .authorize_with_directories(&control, &[], ToolAccess::Process)
                .unwrap()
                .as_str(),
            "tool:task"
        );
        for other in [&unbound, &Policy::m0_test()] {
            assert!(
                other
                    .authorize_with_directories(&control, &[], ToolAccess::Process)
                    .is_err()
            );
        }
        assert!(
            policy
                .authorize_with_directories(&control, &[], ToolAccess::Unknown)
                .is_err()
        );
    }
}

#[test]
fn development_classification_keeps_project_mutations_automatic() {
    let policy = Policy::development(&std::env::temp_dir()).expect("development policy builds");
    let write = call("host_write", M0_REVISION, r#"{"path":"nxa-access-write"}"#);
    // A recognized concrete project/temp path stays automatic for a
    // mutation in development; read-only denial is enforced separately.
    assert!(
        !policy
            .call_requires_approval(&write, &[], ToolAccess::Mutation)
            .expect("a project path resolves")
    );

    // An unrecognized tool without a concrete target is conservative.
    let custom = call("custom_tool", M0_REVISION, r#"{"path":"nxa-access-write"}"#);
    assert!(
        policy
            .call_requires_approval(&custom, &[], ToolAccess::Unknown)
            .expect("no target resolves")
    );
    assert!(
        policy
            .call_requires_approval(&custom, &[], ToolAccess::Read)
            .expect("no target resolves")
    );

    // A process registration without a declared write directory stays
    // automatic in development (sandboxed exec).
    let exec = call("host_exec", M0_REVISION, r#"{"argv":["true"]}"#);
    assert!(
        !policy
            .call_requires_approval(&exec, &[], ToolAccess::Process)
            .expect("no write directory resolves")
    );
    let custom_process = call("custom_process", M0_REVISION, r#"{"argv":["true"]}"#);
    assert!(
        policy
            .call_requires_approval(&custom_process, &[], ToolAccess::Process)
            .expect("custom process has no recognized resource")
    );
}

#[test]
fn policy_validation_rejects_wrong_revision_and_forbidden_auto_tools() {
    assert!(Policy::m0_test().validate().is_ok());
    assert!(
        Policy::try_new(
            vec!["host_read".to_owned(), "host_search".to_owned()],
            M0_REVISION
        )
        .is_ok()
    );
    assert!(
        Policy::try_new(Vec::new(), M0_REVISION).is_ok(),
        "an empty automatic set is conservative, not invalid"
    );
    assert!(Policy::try_new(vec!["host_write".to_owned()], M0_REVISION).is_err());
    assert!(Policy::try_new(vec!["host_exec".to_owned()], M0_REVISION).is_err());
    assert!(
        Policy::try_new(
            vec!["host_read".to_owned(), "host_exec".to_owned()],
            M0_REVISION
        )
        .is_err()
    );
    assert!(Policy::try_new(vec!["host_read".to_owned()], M0_REVISION + 1).is_err());
}

#[test]
fn authorize_accepts_canonical_project_reads_and_searches() {
    let policy = Policy::m0_test();
    let read = call("host_read", M0_REVISION, r#"{"path":"src/lib.rs"}"#);
    assert_eq!(
        policy
            .authorize(&read)
            .expect("scoped read authorizes")
            .as_str(),
        "read:src/lib.rs"
    );
    let search = call(
        "host_search",
        M0_REVISION,
        r#"{"path":"crates/nxa-core/src","query":"ToolCall"}"#,
    );
    assert_eq!(
        policy
            .authorize(&search)
            .expect("scoped search authorizes")
            .as_str(),
        "search:crates/nxa-core/src"
    );
}

#[test]
fn archive_retrieval_requires_an_exact_bounded_reference() {
    let policy = Policy::m0_test();
    for args in [
        r#"{"output_ref":"call-1"}"#,
        r#"{"output_ref":"call-1","offset":0,"limit":8192}"#,
        r#"{"output_ref":"call-1","query":"failure"}"#,
    ] {
        assert_eq!(
            policy
                .authorize(&call("host_archive", M0_REVISION, args))
                .unwrap()
                .as_str(),
            "archive:call-1"
        );
    }
    for args in [
        r#"{"output_ref":""}"#,
        r#"{"output_ref":"../call-1"}"#,
        r#"{"output_ref":"call-1","path":"src/lib.rs"}"#,
        r#"{"output_ref":"call-1","query":"x","offset":4}"#,
        r#"{"output_ref":"call-1","limit":3}"#,
        r#"{"output_ref":"call-1","limit":16385}"#,
    ] {
        let error = policy
            .authorize(&call("host_archive", M0_REVISION, args))
            .expect_err("invalid archive arguments must be denied");
        assert_eq!(error.category(), ErrorCategory::PermissionDenied);
        assert_eq!(error.message(), "automatic archive arguments are invalid");
    }
}

#[test]
fn development_archive_is_automatically_authorized_with_exact_scope() {
    let policy = Policy::development(std::path::Path::new(".")).unwrap();
    let archive = call("host_archive", M0_REVISION, r#"{"output_ref":"call-1"}"#);
    assert!(
        !policy
            .call_requires_approval(&archive, &[], ToolAccess::Read)
            .unwrap()
    );
    let scope = policy
        .authorize_with_directories(&archive, &[], ToolAccess::Read)
        .unwrap();
    assert_eq!(scope.as_str(), "archive:call-1");
    assert_eq!(policy.approval_scope(&archive).unwrap(), scope);
    assert!(
        policy
            .call_requires_approval(&archive, &[], ToolAccess::Mutation)
            .unwrap()
    );
    let invalid = call("host_archive", M0_REVISION, r#"{"output_ref":"../x"}"#);
    assert!(
        policy
            .call_requires_approval(&invalid, &[], ToolAccess::Read)
            .is_err()
    );
}

#[test]
fn strict_read_pages_accept_only_bounded_integer_arguments() {
    let policy = Policy::m0_test();
    for args in [
        r#"{"path":"src/lib.rs","offset":0}"#,
        r#"{"path":"src/lib.rs","limit":4}"#,
        r#"{"path":"src/lib.rs","offset":9223372036854775807,"limit":16384}"#,
    ] {
        assert_eq!(
            policy
                .authorize(&call("host_read", M0_REVISION, args))
                .unwrap()
                .as_str(),
            "read:src/lib.rs"
        );
    }
    for args in [
        r#"{"path":"src/lib.rs","offset":-1}"#,
        r#"{"path":"src/lib.rs","offset":0.5}"#,
        r#"{"path":"src/lib.rs","offset":9223372036854775808}"#,
        r#"{"path":"src/lib.rs","limit":3}"#,
        r#"{"path":"src/lib.rs","limit":16385}"#,
        r#"{"path":"src/lib.rs","limit":4.5}"#,
        r#"{"path":"src/lib.rs","limit":null}"#,
        r#"{"path":"src/lib.rs","offset":true}"#,
        r#"{"path":"src/lib.rs","offset":0,"recursive":true}"#,
        r#"{"path":"../outside","offset":0,"limit":4}"#,
        r#"{"path":"src/lib.rs","offset":0,"offset":1}"#,
        r#"{"offset":0,"limit":4}"#,
    ] {
        assert!(
            policy
                .authorize(&call("host_read", M0_REVISION, args))
                .is_err(),
            "{args}"
        );
    }
}

#[test]
fn authorize_rejects_non_project_paths_and_ambiguous_arguments() {
    let policy = Policy::m0_test();
    for args in [
        r#"{"path":""}"#,
        r#"{"path":"/etc/passwd"}"#,
        r#"{"path":".."}"#,
        r#"{"path":"src/../etc"}"#,
        r#"{"path":"..\\windows"}"#,
        r#"{"path":"C:\\Users"}"#,
        r#"{"path":"\\\\server\\share"}"#,
        r#"{"path":"src\\lib.rs"}"#,
        r#"{"path":"C:/Users"}"#,
        r#"{"path":"~/secrets"}"#,
        r#"{"path":"src//lib.rs"}"#,
        r#"{"path":"./src"}"#,
        r#"{"path":"src/"}"#,
        r#"{"path":"src/lib.rs:stream"}"#,
        r#"{"path":"src/\u0001lib.rs"}"#,
        r#"{"path":5}"#,
        r#"{"path":"src","recursive":true}"#,
        r#"{"path":"/etc/passwd","path":"src"}"#,
        r#"{"path":"src","path":"/etc/passwd"}"#,
        r#"{}"#,
        r#"{oops}"#,
    ] {
        let denied = call("host_read", M0_REVISION, args);
        assert!(
            policy.authorize(&denied).is_err(),
            "must refuse automatic execution for {args}"
        );
    }
}

#[test]
fn duplicate_path_keys_are_rejected_never_last_wins() {
    let policy = Policy::m0_test();
    let out_of_scope_first = call(
        "host_read",
        M0_REVISION,
        r#"{"path":"/etc/passwd","path":"src"}"#,
    );
    let safe_first = call(
        "host_read",
        M0_REVISION,
        r#"{"path":"src","path":"/etc/passwd"}"#,
    );
    for duplicate in [out_of_scope_first, safe_first] {
        let error = policy
            .authorize(&duplicate)
            .expect_err("duplicate path keys are ambiguous");
        assert_eq!(error.category(), ErrorCategory::InvalidInput);
        assert!(
            error.message().contains("duplicate"),
            "the strict parser must reject the duplicate, not apply last-key-wins"
        );
    }

    let scope_duplicate = call(
        "host_write",
        M0_REVISION,
        r#"{"path":"/etc/passwd","path":"src"}"#,
    );
    assert!(policy.approval_scope(&scope_duplicate).is_err());
    let preview_duplicate = call("host_write", M0_REVISION, r#"{"path":"src","path":"src"}"#);
    assert!(policy.approval_preview(&preview_duplicate).is_err());
}

#[test]
fn ambiguous_or_oversized_json_is_rejected_before_policy_decisions() {
    let policy = Policy::m0_test();

    let mut nested = String::new();
    for _ in 0..=MAX_ARGS_DEPTH {
        nested.push('[');
    }
    for _ in 0..=MAX_ARGS_DEPTH {
        nested.push(']');
    }
    let deep = call("host_read", M0_REVISION, &format!(r#"{{"a":{nested}}}"#));
    assert!(policy.authorize(&deep).is_err());

    let items = vec!["0"; MAX_ARGS_NODES].join(",");
    let wide = call("host_read", M0_REVISION, &format!(r#"{{"a":[{items}]}}"#));
    assert!(policy.authorize(&wide).is_err());
}

#[test]
fn authorize_requires_exact_revision_and_an_explicit_auto_set() {
    let policy = Policy::m0_test();
    let wrong_revision = call("host_read", M0_REVISION + 1, r#"{"path":"src"}"#);
    assert!(policy.authorize(&wrong_revision).is_err());

    let closed = Policy::try_new(Vec::new(), M0_REVISION).expect("conservative policy builds");
    let read = call("host_read", M0_REVISION, r#"{"path":"src"}"#);
    assert!(closed.authorize(&read).is_err());
}

#[test]
fn invalid_custom_auto_sets_cannot_bypass_authorization() {
    let write = call("host_write", M0_REVISION, r#"{"path":"dst"}"#);
    let exec = call("host_exec", M0_REVISION, r#"{"argv":"run"}"#);
    let read = call("host_read", M0_REVISION, r#"{"path":"src"}"#);

    let custom_write = Policy::new(vec!["host_write".to_owned()], M0_REVISION);
    // A mutation registration always requires approval, even when a custom
    // (invalid) allowlist names its tool; authorize is still the boundary.
    assert!(custom_write.requires_approval(ToolAccess::Mutation, write.tool()));
    assert!(custom_write.authorize(&write).is_err());

    let custom_exec = Policy::new(vec!["host_exec".to_owned()], M0_REVISION);
    assert!(custom_exec.authorize(&exec).is_err());

    let wrong_revision = Policy::new(vec!["host_read".to_owned()], M0_REVISION + 1);
    assert!(wrong_revision.authorize(&read).is_err());

    assert!(Policy::m0_test().authorize(&write).is_err());
    assert!(Policy::m0_test().authorize(&exec).is_err());
}

#[test]
fn approval_scope_resolves_paths_commands_and_tool_fallback() {
    let policy = Policy::m0_test();

    let write = call(
        "host_write",
        M0_REVISION,
        r#"{"path":"dst/file.txt","content":"hi"}"#,
    );
    assert_eq!(
        policy
            .approval_scope(&write)
            .expect("path scope resolves")
            .as_str(),
        "path:dst/file.txt"
    );

    let exec = call("host_exec", M0_REVISION, r#"{"argv":"run --flag"}"#);
    let scope = policy
        .approval_scope(&exec)
        .expect("command scope resolves");
    assert!(scope.as_str().starts_with("command:"));
    assert!(scope.as_str().contains("run --flag"));

    let array_exec = call("host_exec", M0_REVISION, r#"{"argv":["git","status"]}"#);
    assert_eq!(
        policy
            .approval_scope(&array_exec)
            .expect("argv scope resolves")
            .as_str(),
        "command:git status"
    );

    let other = call("host_write", M0_REVISION, r#"{"content":"hi"}"#);
    assert_eq!(
        policy
            .approval_scope(&other)
            .expect("fallback scope resolves")
            .as_str(),
        "tool:host_write"
    );

    let traversal = call("host_write", M0_REVISION, r#"{"path":"../outside"}"#);
    assert!(
        policy.approval_scope(&traversal).is_err(),
        "a traversal path cannot be scoped exactly"
    );

    let malformed = call("host_exec", M0_REVISION, r#"{"argv":[]}"#);
    assert!(policy.approval_scope(&malformed).is_err());
}

#[test]
fn approval_scope_rejects_secret_command_text() {
    let policy = Policy::m0_test();
    let secret = call("host_exec", M0_REVISION, r#"{"argv":"echo sk-live-0000"}"#);
    assert!(
        policy.approval_scope(&secret).is_err(),
        "secret-bearing command text is refused, never displayed"
    );
}

#[test]
fn action_bounds_are_exact_and_refusals_are_static() {
    let policy = Policy::m0_test();

    let prefix = "command:";
    let exact = "q".repeat(MAX_SCOPE_BYTES - prefix.len());
    let accepted = call(
        "host_exec",
        M0_REVISION,
        &format!(r#"{{"argv":"{exact}"}}"#),
    );
    let scope = policy
        .approval_scope(&accepted)
        .expect("an exactly bound scope is accepted");
    assert_eq!(scope.as_str().len(), MAX_SCOPE_BYTES);
    assert!(scope.as_str().starts_with(prefix));

    let over = "q".repeat(MAX_SCOPE_BYTES - prefix.len() + 1);
    let refused = call("host_exec", M0_REVISION, &format!(r#"{{"argv":"{over}"}}"#));
    let error = policy
        .approval_scope(&refused)
        .expect_err("an over-bound scope is refused");
    assert_eq!(error.message(), "tool resource scope exceeds its bound");
    assert!(!error.message().contains('q'), "refusals never echo input");

    // Preview boundary: "host_exec " (10) plus `{"argv":"<n>"}` (n + 11)
    // equals 1024 at n = 1003.
    let fixed = "host_exec ".len() + r#"{"argv":""}"#.len();
    let exact_n = MAX_SUMMARY_BYTES - fixed;
    let exact_args = format!(r#"{{"argv":"{}"}}"#, "q".repeat(exact_n));
    let accepted = call("host_exec", M0_REVISION, &exact_args);
    let preview = policy
        .approval_preview(&accepted)
        .expect("an exactly bound preview is accepted");
    assert_eq!(preview.len(), MAX_SUMMARY_BYTES);

    let over_args = format!(r#"{{"argv":"{}"}}"#, "q".repeat(exact_n + 1));
    let refused = call("host_exec", M0_REVISION, &over_args);
    let error = policy
        .approval_preview(&refused)
        .expect_err("an over-bound preview is refused");
    assert_eq!(error.message(), "approval preview exceeds its bound");
    assert!(!error.message().contains('q'), "refusals never echo input");
}

#[test]
fn helper_start_has_a_bounded_task_summary_without_weakening_approval_preview() {
    let policy = Policy::m0_test();
    let task = format!("Inspect the parser: {}", "界".repeat(400));
    for (role, expected) in [
        ("Explore", "explore"),
        ("PROPOSE", "propose"),
        ("Edit", "edit"),
    ] {
        let args = serde_json::json!({"role":role,"task":&task});
        let helper = call("delegate_start", M0_REVISION, &args.to_string());
        assert!(policy.approval_preview(&helper).is_err());
        let preview = policy.tool_started_preview(&helper).unwrap();
        let summary: Value =
            serde_json::from_str(preview.strip_prefix("delegate_start ").unwrap()).unwrap();
        assert_eq!(summary["role"], expected);
        assert_eq!(summary["task_preview"], true);
        let text = summary["task"].as_str().unwrap();
        assert!(text.starts_with("Inspect the parser: "));
        assert!(text.ends_with('…'));
        assert!(preview.len() < MAX_SUMMARY_BYTES);
    }
}

#[test]
fn oversized_actions_are_refused_not_truncated_into_ambiguous_labels() {
    let policy = Policy::m0_test();

    // Two commands share their whole visible prefix and differ only past
    // the scope bound. Both must be refused; a truncated label would
    // have made them indistinguishable and approvable.
    let shared = "q".repeat(MAX_SCOPE_BYTES);
    let first = call(
        "host_exec",
        M0_REVISION,
        &format!(r#"{{"argv":"{shared}A"}}"#),
    );
    let second = call(
        "host_exec",
        M0_REVISION,
        &format!(r#"{{"argv":"{shared}B"}}"#),
    );
    let first_error = policy
        .approval_scope(&first)
        .expect_err("oversized command is refused");
    let second_error = policy
        .approval_scope(&second)
        .expect_err("oversized command is refused");
    assert_eq!(first_error.message(), second_error.message());
    assert!(!first_error.message().contains('q'));

    // Same for argument previews that differ only past the preview bound.
    let shared = "q".repeat(MAX_SUMMARY_BYTES);
    let first = call(
        "host_write",
        M0_REVISION,
        &format!(r#"{{"content":"{shared}A"}}"#),
    );
    let second = call(
        "host_write",
        M0_REVISION,
        &format!(r#"{{"content":"{shared}B"}}"#),
    );
    let first_error = policy
        .approval_preview(&first)
        .expect_err("oversized preview is refused");
    let second_error = policy
        .approval_preview(&second)
        .expect_err("oversized preview is refused");
    assert_eq!(first_error.message(), second_error.message());
    assert!(!first_error.message().contains('q'));
}

#[test]
fn approval_preview_is_escaped_and_redacted() {
    let policy = Policy::m0_test();

    let write = call(
        "host_write",
        M0_REVISION,
        r#"{"path":"dst","password":"hunter2","token":"abc","mode":"w"}"#,
    );
    let preview = policy.approval_preview(&write).expect("preview builds");
    assert!(preview.starts_with("host_write "));
    assert!(preview.contains(REDACTED_VALUE));
    assert!(preview.contains(REDACTED_KEY));
    assert!(!preview.contains("hunter2"));
    assert!(!preview.contains("abc"));
    assert!(preview.contains("dst"));
    assert!(preview.contains("mode"));
    assert!(preview.len() <= MAX_SUMMARY_BYTES);
    assert!(!preview.chars().any(char::is_control));

    let nested = call(
        "host_write",
        M0_REVISION,
        r#"{"headers":{"authorization":"Bearer abc123"},"path":"dst"}"#,
    );
    let preview = policy
        .approval_preview(&nested)
        .expect("nested redaction builds");
    assert!(preview.contains(REDACTED_VALUE));
    assert!(!preview.contains("abc123"));

    let control = call("host_read", M0_REVISION, r#"{"path":"src/\u0001lib.rs"}"#);
    let preview = policy.approval_preview(&control).expect("preview builds");
    assert!(preview.contains("\\u0001"));
    assert!(!preview.chars().any(char::is_control));

    let leak = call("host_read", M0_REVISION, r#"{"note":"sk-live-0000"}"#);
    assert!(
        policy.approval_preview(&leak).is_err(),
        "secret-looking values are refused, not displayed"
    );
}

#[test]
fn approval_helpers_fail_closed_on_invalid_policy_and_arguments() {
    let policy = Policy::m0_test();
    let malformed = call("host_write", M0_REVISION, r#"{oops}"#);
    assert!(policy.approval_scope(&malformed).is_err());
    assert!(policy.approval_preview(&malformed).is_err());

    let invalid = Policy::new(vec!["host_write".to_owned()], M0_REVISION);
    let write = call("host_write", M0_REVISION, r#"{"path":"dst"}"#);
    assert!(invalid.approval_scope(&write).is_err());
    assert!(invalid.approval_preview(&write).is_err());
}
