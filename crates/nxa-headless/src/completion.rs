use super::*;

#[cfg(any(test, feature = "testing"))]
pub(super) async fn finish_run(
    runtime: &Runtime,
    streams: &mut EventStreams,
    run: &RunId,
    watchdog: Duration,
) -> Result<HeadlessReport, HeadlessError> {
    let mut consumer = RunConsumer::new();
    consumer.ordering.adopt(run);
    let terminal = match tokio::time::timeout(
        watchdog,
        consume_until_terminal(streams, &mut consumer),
    )
    .await
    {
        Ok(Some(finished)) => finished,
        Ok(None) => {
            // The control channel closed without a terminal record. Request
            // cancellation so the runtime can stop dispatch and record
            // honest outcomes before its driver is dropped.
            request_cancel(runtime, run, RECONCILE_TIMEOUT).await;
            return Err(HeadlessError::Operation(
                "control channel closed before terminal outcome".to_owned(),
            ));
        }
        Err(_) => {
            // Watchdog expiry: request cancellation before dropping the
            // driver, then reconcile within a small finite window. The error
            // path must not skip the requested cancellation.
            request_cancel(runtime, run, RECONCILE_TIMEOUT).await;
            let _ = reconcile(streams, &mut consumer, RECONCILE_TIMEOUT).await;
            return Err(HeadlessError::Operation(
                "run did not reach a terminal outcome within the watchdog budget".to_owned(),
            ));
        }
    };
    while let Ok(event) = streams.data.try_recv() {
        consumer.observe(event);
    }
    consumer.flush_ordered();
    consumer.ensure_report_complete()?;
    let upstream_truncated = finalized_snapshot_truncated(runtime, run, terminal.outcome()).await?;

    let RunConsumer {
        retention,
        tool_started,
        approval_required,
        tool_finished,
        denied_calls,
        ordering: _,
        transport_over_limit: _,
    } = consumer;
    let mut retained: Vec<RetainedLine> = retention
        .mandatory
        .into_iter()
        .chain(retention.presentation)
        .collect();
    retained.sort_by_key(|record| record.seq);
    let mut lines: Vec<String> = Vec::with_capacity(retained.len() + 1);
    for record in retained {
        lines.push(record.line);
    }
    let outcome = terminal.outcome();
    lines.push(format!(
        "rev={OUTPUT_REV} type=result outcome={} denied={denied_calls} tool-started={tool_started} tool-finished={tool_finished} run={}",
        outcome_name(outcome),
        run.as_str(),
    ));
    let exit_code = exit_code_for(outcome, denied_calls);
    Ok(HeadlessReport {
        run: run.as_str().to_owned(),
        lines,
        outcome,
        denied_calls,
        tool_started,
        approval_required,
        tool_finished,
        truncated: retention.truncated || upstream_truncated,
        exit_code,
    })
}
pub(super) async fn finalized_snapshot_truncated(
    runtime: &Runtime,
    run: &RunId,
    outcome: RunOutcome,
) -> Result<bool, HeadlessError> {
    let request = RequestId::new("req-headless-snapshot")
        .map_err(|_| HeadlessError::Operation("snapshot request id invalid".to_owned()))?;
    let (response, snapshot) = tokio::time::timeout(
        RECONCILE_TIMEOUT,
        runtime.get_snapshot(GetSnapshotCommand {
            request,
            run: run.clone(),
        }),
    )
    .await
    .map_err(|_| HeadlessError::Operation("finalized snapshot query timed out".to_owned()))?;
    let snapshot = snapshot.filter(|snapshot| {
        response.reply() == CommandReply::Accepted
            && response.run() == Some(run)
            && snapshot.run() == run
            && snapshot.lifecycle() == RunLifecycle::Finalized(outcome)
    });
    snapshot
        .map(|snapshot| snapshot.is_content_truncated())
        .ok_or_else(|| {
            HeadlessError::Operation(
                "finalized snapshot unavailable or inconsistent; report completeness unknown"
                    .to_owned(),
            )
        })
}
/// Drains both channels until the terminal record arrives or the control
/// channel closes. Every observed event is counted and retained subject to
/// the retention policy.
#[cfg(any(test, feature = "testing"))]
pub(super) async fn consume_until_terminal(
    streams: &mut EventStreams,
    consumer: &mut RunConsumer,
) -> Option<RunFinished> {
    loop {
        tokio::select! {
            event = streams.data.recv() => {
                if let Some(event) = event {
                    consumer.observe(event);
                }
            }
            event = streams.control.recv() => {
                match event {
                    None => return None,
                    Some(event) => {
                        let finished = match event.payload() {
                            EventPayload::RunFinished(finished) => Some(finished.clone()),
                            _ => None,
                        };
                        consumer.observe(event);
                        if let Some(finished) = finished {
                            return Some(finished);
                        }
                    }
                }
            }
        }
    }
}
/// Bounded post-cancel reconciliation: drain both channels until the
/// terminal record arrives or `budget` expires. Returns true when a terminal
/// record was observed.
#[cfg(any(test, feature = "testing"))]
pub(super) async fn reconcile(
    streams: &mut EventStreams,
    consumer: &mut RunConsumer,
    budget: Duration,
) -> bool {
    tokio::time::timeout(budget, async {
        loop {
            tokio::select! {
                event = streams.data.recv() => {
                    if let Some(event) = event {
                        consumer.observe(event);
                    }
                }
                event = streams.control.recv() => {
                    match event {
                        None => return,
                        Some(event) => {
                            let terminal = matches!(event.payload(), EventPayload::RunFinished(_));
                            consumer.observe(event);
                            if terminal {
                                return;
                            }
                        }
                    }
                }
            }
        }
    })
    .await
    .is_ok()
}
/// Runs one future on a fresh current-thread runtime, then stops waiting for
/// blocking workers after `shutdown`. The future's result is captured before
/// teardown and returned unchanged. `shutdown_timeout` does not kill or
/// cancel arbitrary blocking code; it only stops waiting, and any worker
/// that outlives the wait is quarantined by the runtime owner instead of
/// holding process exit hostage.
pub(super) fn block_on_with_shutdown<F: Future>(
    future: F,
    shutdown: Duration,
) -> Result<F::Output, HeadlessError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| HeadlessError::Operation(format!("test runtime failed: {error}")))?;
    let result = runtime.block_on(future);
    runtime.shutdown_timeout(shutdown);
    Ok(result)
}
