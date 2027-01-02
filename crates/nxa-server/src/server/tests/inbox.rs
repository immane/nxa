use super::*;

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
#[test]
fn task_view_polling_does_not_refresh_idle_session_activity() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .expect("unit executor builds");
    let root = std::env::temp_dir().join(format!(
        "nxa-task-view-idle-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut config = UserConfig::default_config();
    config
        .add_provider(
            ProviderProfile::new(
                "mock",
                "Mock",
                AdapterKind::Direct,
                Some("http://127.0.0.1:1/v1".to_owned()),
                CredentialRef::env_var("HOME").expect("credential ref"),
                "m",
            )
            .expect("provider"),
        )
        .expect("provider admits");
    config
        .add_model(ModelEntry::new("m", "mock", "m").expect("model"))
        .expect("model admits");
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_config(config, None);
    server
        .set_tools_mode(ToolsMode::Development { root: root.clone() })
        .expect("development tools");
    server.set_auth_token(&"a".repeat(64)).expect("bearer");
    let token = server
        .create_session_with(Some("mock"), Some("m"))
        .unwrap_or_else(|error| panic!("{}", error.message));
    let session = server
        .sessions
        .lock()
        .expect("sessions lockable")
        .get(&token)
        .cloned()
        .expect("session registered");
    let old = Instant::now() - Duration::from_secs(server.server_settings.session_idle_seconds + 1);
    *session.last_activity.lock().expect("activity lockable") = old;
    drop(session);

    let response = server.list_tasks(&token);
    assert_eq!(response.status, 200);
    let body: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(body["tasks"], serde_json::json!([]));
    let entry = server
        .sessions
        .lock()
        .expect("sessions lockable")
        .get(&token)
        .cloned()
        .expect("polled session remains registered");
    assert_eq!(*entry.last_activity.lock().expect("activity lockable"), old);
    drop(entry);
    server.cleanup_idle_sessions();
    assert!(
        !server
            .sessions
            .lock()
            .expect("sessions lockable")
            .contains_key(&token),
        "polling task views must not keep an idle session alive"
    );
    assert_eq!(server.list_tasks(&token).status, 404);
    drop(server);
    let _ = std::fs::remove_dir_all(root);
}
#[test]
fn inbox_keeps_fifo_and_retries_do_not_start_duplicate_runs() {
    let (server, _executor) = server_with_gated_config();
    let server = Arc::new(server);
    let session = server.session(&server.create_session().unwrap()).unwrap();
    let submit = |id: &str, text: &str| {
        server
            .submit_run(
                &session,
                &serde_json::json!({
                    "input": text, "delivery": "queue", "submission_id": id
                }),
            )
            .unwrap()
    };

    let first = submit("prompt-a", "first");
    assert_eq!(first.status, 201);
    assert_eq!(submit("prompt-a", "first").body, first.body);
    assert_eq!(submit("prompt-a", "changed").status, 409);
    assert_eq!(submit("prompt-b", "second").status, 202);
    assert_eq!(submit("prompt-b", "second").status, 202);
    assert_eq!(submit("prompt-c", "third").status, 202);
    assert_eq!(server.start_inbox_head(&session, "prompt-c").status, 409);
    assert_eq!(server.start_inbox_head(&session, "prompt-b").status, 409);
    {
        let mut inbox = session.inbox.lock().unwrap();
        let reply: Value = serde_json::from_slice(&inbox_list(&inbox, None, 0).body).unwrap();
        assert_eq!(
            reply["items"],
            serde_json::json!([
                { "id": "prompt-b", "input": "second" },
                { "id": "prompt-c", "input": "third" },
            ])
        );
        let decision = inbox.remove("prompt-b");
        assert_eq!(inbox_decision_response(None, decision).status, 200);
    }
    assert_eq!(submit("prompt-b", "second").status, 409);
    assert_eq!(
        server
            .submit_run(&session, &serde_json::json!({"input":"skip FIFO"}))
            .unwrap()
            .status,
        409
    );

    let active: Value = serde_json::from_slice(&first.body).unwrap();
    assert_eq!(
        server
            .cancel(&session, active["run"].as_str().unwrap())
            .unwrap()
            .status,
        200
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let next = loop {
        let reply = server.start_inbox_head(&session, "prompt-c");
        if reply.status == 201 {
            break reply;
        }
        assert_eq!(reply.status, 409);
        assert!(Instant::now() < deadline, "cancelled run never settled");
        std::thread::yield_now();
    };
    assert_eq!(
        server.start_inbox_head(&session, "prompt-c").body,
        next.body
    );
    assert!(session.inbox.lock().unwrap().waiting.is_empty());
}
#[test]
fn inbox_limits_waiting_text_and_entry_count() {
    let mut inbox = SessionInbox::default();
    let session = SessionId::new("session-inbox-bounds").unwrap();
    let command = |input: String| {
        SubmitCommand::new(
            RequestId::new("request").unwrap(),
            session.clone(),
            input,
            WEB_PROFILE,
        )
        .unwrap()
    };
    for id in 0..MAX_WAITING_PROMPTS {
        let request = RequestId::new(format!("req-{id}")).unwrap();
        let decision = inbox.push(
            request.clone(),
            InboxInput::User(command("a".into()), None, false),
            None,
        );
        assert_eq!(
            inbox_decision_response(Some(&request), decision).status,
            202
        );
    }
    let overflow = RequestId::new("overflow").unwrap();
    let decision = inbox.push(
        overflow.clone(),
        InboxInput::User(command("a".into()), None, false),
        None,
    );
    let response = inbox_decision_response(Some(&overflow), decision);
    assert_eq!(response.status, 409);
    let body = String::from_utf8(response.body).unwrap();
    assert!(body.contains("16 queued prompts"), "{body}");
    assert!(body.contains("128 KiB"), "{body}");
    inbox.waiting.clear();
    for id in ["one", "two"] {
        let request = RequestId::new(id).unwrap();
        let decision = inbox.push(
            request.clone(),
            InboxInput::User(
                command("a".repeat(MAX_WAITING_PROMPT_BYTES / 2)),
                None,
                false,
            ),
            None,
        );
        assert_eq!(
            inbox_decision_response(Some(&request), decision).status,
            202
        );
    }
    let overflow = RequestId::new("overflow").unwrap();
    let decision = inbox.push(
        overflow.clone(),
        InboxInput::User(command("a".into()), None, false),
        None,
    );
    assert_eq!(
        inbox_decision_response(Some(&overflow), decision).status,
        409
    );
}
#[test]
fn expired_child_results_leave_the_queue_without_becoming_user_input() {
    use nxa_core::provider::{ChildCompletion, ChildStatus};

    let mut inbox = SessionInbox::default();
    let now = Instant::now();
    let child = ChildCompletion::new(
        RunId::new("parent-run").unwrap(),
        RequestId::new("job-one").unwrap(),
        ChildStatus::Completed,
        "untrusted answer".into(),
        false,
    )
    .unwrap();
    inbox
        .waiting
        .push_back(PendingPrompt::<ExtensionQueueScope> {
            id: RequestId::new("child-item").unwrap(),
            input: InboxInput::Child(child),
            steer_run: None,
            steering: None,
            expires: Some(now + Duration::from_secs(60)),
            extension_scope: None,
        });
    inbox.expire_children(now);
    assert_eq!(inbox.expired_children, 0);
    let listed: Value = serde_json::from_slice(&inbox_list(&inbox, None, 0).body).unwrap();
    assert_eq!(listed["items"][0]["kind"], "child-completion");
    assert_eq!(listed["items"][0]["job_id"], "job-one");
    assert!(listed["items"][0].get("input").is_none());
    inbox.expire_children(now + Duration::from_secs(61));
    assert_eq!(inbox.expired_children, 1);
    assert!(inbox.waiting.is_empty());
    assert!(inbox.paused.is_none());
}
