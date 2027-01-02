use super::*;

#[tokio::test]
async fn authority_loss_during_blocked_input_admission_publishes_start_before_refused() {
    struct AdmissionStore(Gate);
    impl SessionStore for AdmissionStore {
        fn list_sessions(&self, _: usize) -> Result<Vec<nxa_core::SessionMetadata>, AgentError> {
            Ok(Vec::new())
        }
        fn load_session(&self, _: &SessionId) -> Result<SessionCheckpoint, AgentError> {
            Err(runtime_error(
                ErrorCategory::StorageFailure,
                "session not found",
            ))
        }
        fn save_checkpoint(&mut self, _: &SessionCheckpoint) -> Result<(), AgentError> {
            Ok(())
        }
        fn initialize_session(&mut self, _: &SessionCheckpoint) -> Result<bool, AgentError> {
            self.0.wait();
            Ok(true)
        }
        fn append_source_items(
            &mut self,
            _: &SessionId,
            _: &RunId,
            _: &[ModelContextItem],
        ) -> Result<u64, AgentError> {
            Ok(1)
        }
        fn record_intent(&mut self, _: &ToolIntentRecord) -> Result<(), AgentError> {
            Ok(())
        }
        fn record_outcome(&mut self, _: &ToolOutcomeRecord) -> Result<(), AgentError> {
            Ok(())
        }
    }
    let (gate, mut gate_handle) = gate();
    let (runtime, mut streams) = Runtime::try_new_with_session_store(
        RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: false,
        },
        Arc::new(ScriptedProvider::new(Vec::new())),
        Vec::new(),
        ModelInstructions::default(),
        Box::new(AdmissionStore(gate)),
    )
    .unwrap();
    let live = Arc::new(AtomicBool::new(true));
    let check = Arc::clone(&live);
    let runtime = runtime.with_authority(move || check.load(Ordering::SeqCst));
    let submitter = runtime.clone();
    let submitting = tokio::spawn(async move {
        submitter
            .submit(
                SubmitCommand::new(
                    RequestId::new("req-admission-authority").unwrap(),
                    session_id(),
                    "input",
                    "profile",
                )
                .unwrap(),
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(1), gate_handle.entered.recv())
        .await
        .unwrap()
        .unwrap();
    live.store(false, Ordering::SeqCst);
    gate_handle.release.send(()).unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(1), submitting)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply.reply(), CommandReply::Accepted);
    let mut control = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(2), streams.control.recv())
            .await
            .expect("terminal event arrives")
            .expect("control channel remains open");
        let finished = matches!(event.payload(), EventPayload::RunFinished(_));
        if let EventPayload::RunFinished(finished) = event.payload() {
            assert_eq!(finished.outcome(), RunOutcome::Refused);
        }
        control.push(event);
        if finished {
            break;
        }
    }
    let started = control
        .iter()
        .position(|event| matches!(event.payload(), EventPayload::RunStarted { .. }));
    let terminal = control
        .iter()
        .position(|event| matches!(event.payload(), EventPayload::RunFinished(_)));
    assert!(
        started.is_some_and(|index| terminal.is_some_and(|end| index < end)),
        "accepted run must publish RunStarted before its refusal terminal"
    );
}
