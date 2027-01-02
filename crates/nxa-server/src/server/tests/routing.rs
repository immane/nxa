use super::*;

#[test]
fn diagnostic_endpoints_do_not_include_request_values() {
    assert_eq!(
        diagnostic_endpoint("POST", "/sessions/private-session/restore?key=private"),
        "session.restore",
    );
    assert_eq!(
        diagnostic_endpoint("GET", "/sessions/private-session/runs/private-run/events"),
        "run.events",
    );
    assert_eq!(diagnostic_endpoint("GET", "/private-path"), "other");
}
#[test]
fn host_provider_namespace_is_disjoint_from_configuration_edits() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .unwrap();
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    server.set_config(UserConfig::default_config(), None);
    let provider: Arc<dyn ProviderPort + Send + Sync> =
        Arc::new(FakeProvider::new(vec![nxa_fakes::stop_turn("unused")]));
    server
        .set_host_provider("shared-host", "m", provider.clone())
        .unwrap();
    let profile = ProviderProfile::new(
        "shared-host",
        "Shared",
        AdapterKind::Direct,
        None,
        CredentialRef::env_var("NXA_SERVER_HOST_COLLISION_ABSENT_B71D").unwrap(),
        "m",
    )
    .unwrap();
    {
        let mut config = server.config.lock().unwrap();
        let response = server.save_provider(&mut config, profile.clone(), None, false);
        assert_eq!(response.status, 409);
    }
    let mut colliding = UserConfig::default_config();
    colliding.add_provider(profile).unwrap();
    server.set_config(colliding, None);
    assert!(
        server
            .set_host_provider("shared-host", "m", provider)
            .is_err()
    );
    let error = match server.select_provider("shared-host", Some("m")) {
        Ok(_) => panic!("colliding configured provider must be rejected"),
        Err(error) => error,
    };
    assert_eq!(error.status(), 409);
    assert_eq!(
        error.message(),
        "host provider id conflicts with configuration"
    );
    let error = server
        .build_session(
            SessionId::new("host-config-collision").unwrap(),
            Some("shared-host"),
            Some("m"),
            None,
            false,
            false,
            None,
            false,
        )
        .unwrap_err();
    assert_eq!(error.status(), 409);
    assert_eq!(
        error.message(),
        "host provider id conflicts with configuration"
    );
}
#[test]
fn route_table_matches_every_documented_path() {
    assert_eq!(route_path("GET", "/health"), Route::Health);
    assert_eq!(route_path("GET", "/sessions"), Route::ListSessions);
    assert_eq!(route_path("POST", "/sessions"), Route::CreateSession);
    assert_eq!(
        route_path("POST", "/sessions/sess-web-1/restore"),
        Route::RestoreSaved {
            session: "sess-web-1"
        }
    );
    assert_eq!(
        route_path("GET", "/sessions/sess-web-1/history?after=1&limit=20"),
        Route::SavedHistory {
            session: "sess-web-1"
        }
    );
    assert_eq!(
        route_path("DELETE", "/sessions/sess-web-1"),
        Route::DeleteSaved {
            session: "sess-web-1"
        }
    );
    assert_eq!(
        route_path("POST", "/sessions/sess-web-1/runs"),
        Route::SubmitRun {
            session: "sess-web-1"
        }
    );
    assert_eq!(
        route_path("GET", "/sessions/s/inbox"),
        Route::ListInbox { session: "s" }
    );
    assert_eq!(
        route_path("DELETE", "/sessions/s/inbox/p"),
        Route::RemoveInbox {
            session: "s",
            id: "p"
        }
    );
    assert_eq!(
        route_path("POST", "/sessions/s/inbox/p/start"),
        Route::StartInbox {
            session: "s",
            id: "p"
        }
    );
    assert_eq!(
        route_path("GET", "/sessions/sess-web-1/snapshot?run=r1"),
        Route::Snapshot {
            session: "sess-web-1"
        }
    );
    assert_eq!(
        route_path("POST", "/sessions/s/runs/r/cancel"),
        Route::Cancel {
            session: "s",
            run: "r"
        }
    );
    assert_eq!(
        route_path("POST", "/sessions/s/runs/r/approve"),
        Route::Decide {
            session: "s",
            run: "r",
            decision: Decision::Approve,
        }
    );
    assert_eq!(
        route_path("POST", "/sessions/s/runs/r/deny"),
        Route::Decide {
            session: "s",
            run: "r",
            decision: Decision::Deny,
        }
    );
    assert_eq!(
        route_path("GET", "/sessions/s/runs/r/events"),
        Route::Events {
            session: "s",
            run: "r"
        }
    );
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    {
        assert_eq!(
            route_path("GET", "/sessions/s/tasks"),
            Route::TaskList { session: "s" }
        );
        assert_eq!(
            route_path("GET", "/sessions/s/tasks/t/output?stream=stdout&offset=0"),
            Route::TaskOutput {
                session: "s",
                task: "t"
            }
        );
        assert_eq!(
            route_path("POST", "/sessions/s/tasks/t/stop"),
            Route::StopTask {
                session: "s",
                task: "t"
            }
        );
    }
}
#[test]
fn unknown_methods_paths_and_shapes_miss() {
    for (method, path) in [
        ("DELETE", "/health"),
        ("POST", "/sessions/s/restore/extra"),
        ("GET", "/sessions/s/history/extra"),
        ("DELETE", "/sessions/"),
        ("POST", "/health"),
        ("GET", "/sessions/s/runs"),
        ("POST", "/sessions/s/snapshot"),
        ("GET", "/sessions/s/runs/r/cancel"),
        ("POST", "/sessions/s/runs/r/events"),
        ("GET", "/"),
        ("GET", "/sessions/s/runs/r/approve"),
        ("POST", "/sessions/s/runs/r/events/extra"),
    ] {
        assert_eq!(route_path(method, path), Route::NotFound, "{method} {path}");
    }
}
#[test]
fn config_routes_match_the_documented_methods_and_paths() {
    assert_eq!(route_path("GET", "/config"), Route::Config);
    assert_eq!(
        route_path("POST", "/config/favourites"),
        Route::AddFavourite
    );
    assert_eq!(
        route_path("DELETE", "/config/favourites/sonnet"),
        Route::RemoveFavourite { model: "sonnet" }
    );
    assert_eq!(
        route_path("POST", "/config/providers"),
        Route::UpsertProvider
    );
    assert_eq!(
        route_path("DELETE", "/config/providers/acme"),
        Route::RemoveProvider { provider: "acme" }
    );
    assert_eq!(route_path("DELETE", "/config/providers/"), Route::NotFound);
    assert_eq!(route_path("POST", "/config/models"), Route::UpsertModel);
    assert_eq!(route_path("GET", "/projects"), Route::Projects);
    assert_eq!(route_path("GET", "/skills"), Route::Skills);
    assert_eq!(route_path("POST", "/skills/preview"), Route::PreviewSkill);
    assert_eq!(route_path("GET", "/plugins"), Route::Plugins);
    assert_eq!(route_path("POST", "/plugins"), Route::EditPlugins);
    assert_eq!(route_path("POST", "/projects"), Route::AddProject);
    assert_eq!(
        route_path("POST", "/projects/project-1/rename"),
        Route::RenameProject {
            project: "project-1"
        }
    );
    assert_eq!(
        route_path("DELETE", "/projects/project-1"),
        Route::RemoveProject {
            project: "project-1"
        }
    );
}
#[test]
fn web_skills_only_preview_enabled_local_user_ids() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let mut server = Server::scripted_for_tests(runtime.handle().clone());
    assert_eq!(server.local_skills(None).status, 403);
    server.set_auth_token(&"a".repeat(64)).unwrap();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("nxa-web-skills-{}-{nonce}", std::process::id()));
    let skill = root.join("skills/review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: review\ndescription: Review a change\n---\nPrivate body",
    )
    .unwrap();
    server.config_path = Some(root.join("config.json"));
    let list = server.local_skills(None);
    let preview = |id: &str| server.local_skills(Some(&serde_json::json!({"id": id})));
    let good = preview("user:review");
    let denied = preview("project:review");
    let malformed = preview("user:../review");
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(list.status, 200);
    let list: Value = serde_json::from_slice(&list.body).unwrap();
    assert_eq!(list["items"][0]["id"], "user:review");
    assert!(list["items"][0].get("text").is_none());
    assert_eq!(good.status, 200);
    let good: Value = serde_json::from_slice(&good.body).unwrap();
    assert_eq!(good["text"], "Private body");
    assert_eq!(denied.status, 404);
    assert_eq!(malformed.status, 400);
}
/// Each configuration route refuses the other methods, so a read cannot
/// be issued as a write or a removal as an addition.
#[test]
fn config_routes_reject_the_wrong_method() {
    for (method, path) in [
        ("POST", "/config"),
        ("DELETE", "/config"),
        ("GET", "/config/favourites"),
        ("GET", "/config/favourites/sonnet"),
        ("POST", "/config/favourites/sonnet"),
        ("POST", "/config/favourites/sonnet/extra"),
        ("DELETE", "/config/favourites"),
        ("DELETE", "/config/favourites/"),
        ("GET", "/config/providers"),
        ("GET", "/config/providers/acme"),
        ("POST", "/config/providers/acme"),
        ("DELETE", "/config/models"),
        ("POST", "/projects/default"),
        ("DELETE", "/projects"),
        ("DELETE", "/projects/"),
    ] {
        assert_eq!(route_path(method, path), Route::NotFound, "{method} {path}");
    }
}
#[test]
fn http_snapshot_surfaces_real_runtime_data_saturation() {
    use std::io::Read;
    use std::net::TcpListener;

    for (fragments, expected_truncated) in [(16, false), (1_300, true)] {
        let (mut server, executor) = server_with_gated_config();
        server.set_config(UserConfig::default_config(), None);
        let token = server.create_session().expect("fake session created");
        let session = server.session(&token).expect("session exists");
        let mut events = Vec::with_capacity(fragments + 1);
        for index in 0..fragments {
            events.push(ProviderEvent::TextDelta {
                item_key: format!("item-{}", index % 2),
                text: "x".repeat(64),
            });
        }
        events.push(ProviderEvent::TurnFinished(nxa_core::TurnFinished::new(
            FinishReason::Stop,
            nxa_core::Usage::new(None, None, nxa_core::UsageFinality::Final),
            None,
        )));
        let (runtime, streams) = executor.block_on(async {
            Runtime::new(
                RuntimeConfig {
                    limits: Limits::m0_test(),
                    policy: Policy::m0_test(),
                    has_approval_handler: true,
                },
                Arc::new(FakeProvider::new(vec![events])),
                Vec::new(),
            )
        });
        *session.runtime.lock().unwrap() = runtime;
        *session.data.lock().unwrap() = streams.data;
        *session.control.lock().unwrap() = streams.control;
        let command = SubmitCommand::new(
            session.request_id(),
            session.session.clone(),
            "bounded synthetic output",
            "m0-test",
        )
        .unwrap();
        let response = executor.block_on(session.runtime.lock().unwrap().submit(command));
        assert_eq!(response.reply(), CommandReply::Accepted);
        let run = response.run().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let response = server.snapshot(&session, run.as_str()).unwrap();
            assert_eq!(response.status, 200);
            let snapshot: Value = serde_json::from_slice(&response.body).unwrap();
            if snapshot["lifecycle"] != "active" {
                break;
            }
            assert!(Instant::now() < deadline, "paused-consumer run finalizes");
            std::thread::sleep(Duration::from_millis(1));
        }
        if expected_truncated {
            assert_eq!(
                session.data.lock().unwrap().len(),
                nxa_runtime::DATA_CAPACITY
            );
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = Arc::new(server);
        let worker = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            server.handle_connection(stream);
        });
        let mut client = TcpStream::connect(address).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        client
            .set_write_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(
            client,
            "GET /sessions/{token}/snapshot?run={} HTTP/1.1\r\nhost: {address}\r\n\r\n",
            run.as_str()
        )
        .unwrap();
        let mut wire = String::new();
        client.read_to_string(&mut wire).unwrap();
        worker.join().unwrap();
        let (headers, body) = wire.split_once("\r\n\r\n").expect("HTTP response");
        assert!(headers.starts_with("HTTP/1.1 200"), "{headers}");
        let snapshot: Value = serde_json::from_str(body).unwrap();
        assert_eq!(snapshot["content_truncated"], expected_truncated);
        assert_eq!(snapshot["outcome"], "completed");
    }
}
/// Real tool outcomes exhaust the runtime control outbox while no client is
/// attached. An SSE client attaching afterwards receives the contiguous
/// retained events and a `limit-reached` terminal naming the control
/// budget; the snapshot GET then reports `content_truncated: true`.
#[test]
fn http_sse_and_snapshot_surface_real_control_outbox_exhaustion() {
    let (mut server, executor) = server_with_gated_config();
    server.set_config(UserConfig::default_config(), None);
    let token = server.create_session().expect("fake session created");
    let session = server.session(&token).expect("session exists");
    let mut turn: Vec<ProviderEvent> = (0..8)
        .map(|index| {
            ProviderEvent::ToolCallReady(
                nxa_core::CallCandidate::new(
                    format!("item-{index}"),
                    format!("prov-ref-{index}"),
                    "host_read",
                    r#"{"path":"src"}"#,
                )
                .unwrap(),
            )
        })
        .collect();
    turn.push(ProviderEvent::TurnFinished(nxa_core::TurnFinished::new(
        FinishReason::ToolCalls,
        nxa_core::Usage::new(None, None, nxa_core::UsageFinality::Final),
        None,
    )));
    let mut limits = Limits::m0_test();
    limits.event_control_capacity = 4;
    let (runtime, streams) = executor.block_on(async {
        Runtime::new(
            RuntimeConfig {
                limits,
                policy: Policy::m0_test(),
                has_approval_handler: true,
            },
            Arc::new(FakeProvider::new(vec![turn])),
            vec![ToolRegistration::read(Arc::new(FakeTool::oversized(
                "host_read",
                4 * Limits::M0_TEST_TOOL_OUTPUT_BYTES,
            )))],
        )
    });
    *session.runtime.lock().unwrap() = runtime;
    *session.data.lock().unwrap() = streams.data;
    *session.control.lock().unwrap() = streams.control;
    let command = SubmitCommand::new(
        session.request_id(),
        session.session.clone(),
        "bounded synthetic tool output",
        "m0-test",
    )
    .unwrap();
    let response = executor.block_on(session.runtime.lock().unwrap().submit(command));
    assert_eq!(response.reply(), CommandReply::Accepted);
    let run = response.run().unwrap().clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let response = server.snapshot(&session, run.as_str()).unwrap();
        assert_eq!(response.status, 200);
        let snapshot: Value = serde_json::from_slice(&response.body).unwrap();
        if snapshot["lifecycle"] != "active" {
            break;
        }
        assert!(Instant::now() < deadline, "paused-consumer run finalizes");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(session.control.lock().unwrap().len(), 4);

    let server = Arc::new(server);
    let wire = loopback_exchange(
        &server,
        &format!("GET /sessions/{token}/runs/{}/events", run.as_str()),
    );
    let (headers, body) = wire.split_once("\r\n\r\n").expect("SSE response");
    assert!(headers.starts_with("HTTP/1.1 200"), "{headers}");
    let sequences = written_sequences(body.as_bytes());
    assert!(!sequences.is_empty());
    assert_eq!(
        sequences,
        (0..sequences.len() as u64).collect::<Vec<_>>(),
        "retained outbox events are delivered without gaps"
    );
    let frames: Vec<Value> = body
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|data| serde_json::from_str(data).unwrap())
        .collect();
    let terminal = frames.last().expect("terminal frame");
    assert_eq!(terminal["kind"], "run-finished");
    assert_eq!(terminal["detail"]["outcome"], "limit-reached");
    assert_eq!(
        terminal["detail"]["error"]["message"],
        "control event budget exhausted"
    );
    assert_eq!(
        frames
            .iter()
            .filter(|frame| frame["terminal"] == true)
            .count(),
        1
    );

    let wire = loopback_exchange(
        &server,
        &format!("GET /sessions/{token}/snapshot?run={}", run.as_str()),
    );
    let (headers, body) = wire.split_once("\r\n\r\n").expect("HTTP response");
    assert!(headers.starts_with("HTTP/1.1 200"), "{headers}");
    let snapshot: Value = serde_json::from_str(body).unwrap();
    assert_eq!(snapshot["outcome"], "limit-reached");
    assert_eq!(snapshot["content_truncated"], true);
    println!(
        "http_control_outbox_exhaustion: sse_frames={} outcome=limit-reached content_truncated=true",
        frames.len()
    );
}
#[test]
fn reply_status_mapping_is_total() {
    assert_eq!(crate::json::reply_status(CommandReply::Accepted), 200);
    assert_eq!(crate::json::reply_status(CommandReply::Busy), 409);
    assert_eq!(crate::json::reply_status(CommandReply::Rejected), 400);
    assert_eq!(
        crate::json::reply_status(CommandReply::StaleOrUnknownTarget),
        404
    );
    assert_eq!(
        crate::json::reply_status(CommandReply::AlreadyFinalized),
        409
    );
}
/// The wrapper's whole reason for existing: one shared fake serves many
/// runs, so a run that keeps its identity keeps the shared script queue.
/// Call one is the tool turn, call two is the stop turn, and call three is
/// the fake's explicit exhausted failure — never a silent replay of the
/// tool turn, which would re-propose calls after the run already ended.
#[test]
fn same_run_reuses_the_script_queue_until_it_exhausts() {
    let provider = PerRunProvider::new();

    let first = provider.stream(&request("run-same", "turn-1"), &live_context());
    assert_eq!(ready_refs(&first), vec!["prov-ref-1", "prov-ref-2"]);
    assert!(matches!(
        terminal(&first),
        ProviderEvent::TurnFinished(finished) if finished.reason() == FinishReason::ToolCalls
    ));

    let second = provider.stream(&request("run-same", "turn-2"), &live_context());
    assert!(
        ready_refs(&second).is_empty(),
        "the stop turn proposes no call, so the second turn cannot be the tool turn again"
    );
    assert!(matches!(
        terminal(&second),
        ProviderEvent::TurnFinished(finished) if finished.reason() == FinishReason::Stop
    ));

    let third = provider.stream(&request("run-same", "turn-3"), &live_context());
    assert_eq!(
        third.len(),
        1,
        "an exhausted script yields only its terminal failure"
    );
    // The wrapper is ungated and uncancelled, so a lone `Protocol`
    // failure is the fake's exhausted script, not a cancellation or a
    // gate that was never released.
    assert!(matches!(
        terminal(&third),
        ProviderEvent::Failed(error) if error.category() == ErrorCategory::Protocol
    ));

    // All three calls reached one live fake: a per-run reset would have
    // left the replacement with a single recorded call.
    let state = state(&provider);
    assert_eq!(state.run.as_ref().map(RunId::as_str), Some("run-same"));
    assert_eq!(state.provider.call_count(), 3);
    let seen = state.provider.requests();
    let runs: Vec<&str> = seen.iter().map(|seen| seen.run().as_str()).collect();
    assert_eq!(runs, vec!["run-same", "run-same", "run-same"]);
}
/// A run change swaps in a whole fresh demo script, which is what keeps
/// the second task in one session from failing instantly on the shared
/// fake's exhausted script.
#[test]
fn different_run_resets_to_a_fresh_whole_script() {
    let provider = PerRunProvider::new();

    let first = provider.stream(&request("run-a", "turn-1"), &live_context());
    assert_eq!(ready_refs(&first), vec!["prov-ref-1", "prov-ref-2"]);
    let stop_a = provider.stream(&request("run-a", "turn-2"), &live_context());
    assert!(matches!(
        terminal(&stop_a),
        ProviderEvent::TurnFinished(finished) if finished.reason() == FinishReason::Stop
    ));
    let exhausted = provider.stream(&request("run-a", "turn-3"), &live_context());
    assert!(matches!(terminal(&exhausted), ProviderEvent::Failed(_)));

    let reset = provider.stream(&request("run-b", "turn-1"), &live_context());
    assert_eq!(
        ready_refs(&reset),
        vec!["prov-ref-1", "prov-ref-2"],
        "a new run serves the tool turn again instead of an exhausted failure"
    );
    assert!(matches!(
        terminal(&reset),
        ProviderEvent::TurnFinished(finished) if finished.reason() == FinishReason::ToolCalls
    ));

    // The replacement is a whole script, not just its first entry: the
    // second turn of the new run still completes with the stop turn.
    let stop = provider.stream(&request("run-b", "turn-2"), &live_context());
    assert!(matches!(
        terminal(&stop),
        ProviderEvent::TurnFinished(finished) if finished.reason() == FinishReason::Stop
    ));

    // Only the last run is remembered, so returning to an earlier run
    // resets again instead of resuming its exhausted script.
    let returned = provider.stream(&request("run-a", "turn-4"), &live_context());
    assert_eq!(ready_refs(&returned), vec!["prov-ref-1", "prov-ref-2"]);

    let state = state(&provider);
    assert_eq!(state.run.as_ref().map(RunId::as_str), Some("run-a"));
    // Three fakes served this sequence: two were replaced wholesale, so the
    // live one has seen only its own single call. A wrapper that kept a
    // per-run fake map would still report a reused counter here.
    assert_eq!(state.provider.call_count(), 1);
    let seen = state.provider.requests();
    let runs: Vec<&str> = seen.iter().map(|seen| seen.run().as_str()).collect();
    assert_eq!(runs, vec!["run-a"]);
}
/// The wrapper advertises exactly the demo fixture's capabilities, and the
/// cached description survives the per-run script swap: a runtime that
/// negotiated capabilities before the first turn must not see them change.
#[test]
fn capabilities_match_the_demo_fixture_across_run_changes() {
    let provider = PerRunProvider::new();
    let expected = FakeProvider::demo_two_turn().capabilities();
    assert_eq!(provider.capabilities(), expected);

    let first = provider.stream(&request("run-a", "turn-1"), &live_context());
    assert!(matches!(
        terminal(&first),
        ProviderEvent::TurnFinished(finished) if finished.reason() == FinishReason::ToolCalls
    ));
    let reset = provider.stream(&request("run-b", "turn-1"), &live_context());
    assert_eq!(ready_refs(&reset), vec!["prov-ref-1", "prov-ref-2"]);
    assert_eq!(provider.capabilities(), expected);
}
/// The wrapper forwards the demo fixture's identity and scope, so a
/// continuation-carrying script would observe the same labels through
/// the wrapper as through the fake itself.
#[test]
fn identity_and_scope_match_the_demo_fixture() {
    let provider = PerRunProvider::new();
    let probe = FakeProvider::demo_two_turn();
    assert_eq!(provider.adapter_identity(), probe.adapter_identity());
    assert_eq!(
        provider.continuation_scope(WEB_PROFILE),
        probe.continuation_scope(WEB_PROFILE)
    );
    assert_eq!(
        provider.continuation_scope("other-profile"),
        probe.continuation_scope("other-profile")
    );
}
