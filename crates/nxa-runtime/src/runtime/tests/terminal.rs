use super::*;

#[test]
fn provider_panic_is_supervised_with_a_failed_terminal() {
    let provider = Arc::new(PanicProvider);
    let tools = vec![ToolRegistration::read(Arc::new(FakeTool::succeeding(
        "host_read",
        nxa_core::M0_REVISION,
    )))];
    let (runtime, streams) = Runtime::new(quick_config(), provider, tools);
    let mut data = streams.data;
    let mut control = streams.control;
    let rt = test_rt();
    rt.block_on(async {
        let submit = runtime.submit(submit_cmd("provider-panic")).await;
        assert_eq!(submit.reply(), CommandReply::Accepted);
        let (_, finished) = collect_until_finished(&mut data, &mut control).await;
        assert_eq!(finished.outcome(), RunOutcome::Failed);
        assert!(finished.error().is_some(), "typed failure is retained");
    });
}
