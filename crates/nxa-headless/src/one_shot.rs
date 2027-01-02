//! Production runtime for the explicit `nxa run` command.

use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;
use std::sync::Arc;

use nxa_bootstrap::{LaunchRequest, ServerToolsMode, load_configuration, session::select_provider};
use nxa_config::SettingsProfile;
use nxa_core::{
    CommandReply, EventPayload, M0_REVISION, MAX_CONVERSATION_BYTES, RequestId, RunFinished,
    RunOutcome, SessionId, SubmitCommand,
};
use nxa_runtime::{EventStreams, Policy, Runtime, RuntimeConfig};

use crate::{
    EXIT_STDOUT_CLOSED, HeadlessError, RECONCILE_TIMEOUT, SHUTDOWN_TIMEOUT, block_on_with_shutdown,
    finalized_snapshot_truncated, outcome_name, request_cancel, resolve_credential,
    watchdog_budget,
};

const USAGE: &str = "Usage: nxa run [--] \"PROMPT\"";

/// Submits one prompt using the default configured model, without tools or history.
pub fn run(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let mut args = args.into_iter().peekable();
    let first = args.next();
    if matches!(
        first.as_deref().and_then(|arg| arg.to_str()),
        Some("-h" | "--help")
    ) && args.peek().is_none()
    {
        return write_stdout(|out| writeln!(out, "{USAGE}"));
    }
    let escaped = first.as_deref().is_some_and(|arg| arg == "--");
    let prompt = if escaped { args.next() } else { first };
    let prompt = prompt.and_then(|arg| arg.into_string().ok());
    let Some(prompt) = prompt.filter(|s| escaped || !s.starts_with('-')) else {
        return report(HeadlessError::Usage("expected one UTF-8 prompt".to_owned()));
    };
    if args.next().is_some() {
        return report(HeadlessError::Usage(
            "expected one quoted prompt".to_owned(),
        ));
    }
    let submit = SubmitCommand::new(
        RequestId::new("req-cli-run").expect("static request id"),
        SessionId::new("sess-cli-run").expect("static session id"),
        prompt,
        "plan",
    );
    let submit = match submit {
        Ok(submit) if !submit.input.trim().is_empty() => submit.with_read_only(true),
        _ => {
            return report(HeadlessError::Usage(
                "prompt is empty or too large".to_owned(),
            ));
        }
    };
    match block_on_with_shutdown(run_live(submit), SHUTDOWN_TIMEOUT) {
        Ok(Ok(mut text)) => {
            // Do not pass model-supplied terminal control sequences to a TTY.
            // Redirected stdout retains the original text for scripts.
            if io::stdout().is_terminal() {
                text.retain(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'));
            }
            if !text.ends_with('\n') {
                text.push('\n');
            }
            write_stdout(|out| out.write_all(text.as_bytes()))
        }
        Ok(Err(error)) => report(error),
        Err(_) => report(operation("could not start the runtime")),
    }
}

fn write_stdout(write: impl FnOnce(&mut io::StdoutLock<'_>) -> io::Result<()>) -> ExitCode {
    let mut out = io::stdout().lock();
    match write(&mut out).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
            ExitCode::from(EXIT_STDOUT_CLOSED as u8)
        }
        Err(_) => report(operation("could not write to stdout")),
    }
}

fn report(error: HeadlessError) -> ExitCode {
    let mut stderr = io::stderr().lock();
    let _ = writeln!(stderr, "nxa run: {error}");
    if error.is_usage() {
        let _ = writeln!(stderr, "{USAGE}");
    }
    ExitCode::from(error.exit_code() as u8)
}

fn operation(message: &str) -> HeadlessError {
    HeadlessError::Operation(message.to_owned())
}

async fn run_live(submit: SubmitCommand) -> Result<String, HeadlessError> {
    eprintln!("nxa: execution backend=none (no tools)");
    let loaded = load_configuration(&LaunchRequest {
        config: None,
        base_config: None,
        config_overlays: Vec::new(),
        network_access: None,
        windows_beta: false,
        port: None,
        tools: Some(ServerToolsMode::Disabled),
        strict_tools: false,
        permission_mode: None,
        tools_root: None,
        execution: None,
        gateway_image: None,
        workload_image: None,
        auth_token_env: None,
        benchmark_pilot: false,
        session_store: None,
        settings_profile: Some(SettingsProfile::Tui),
    })
    .map_err(|_| operation("could not load provider configuration or TUI settings"))?;
    let config = loaded.config();
    let model = config
        .boot_model_id()
        .and_then(|id| config.model(id))
        .ok_or_else(|| operation("no model configured; configure a provider and model first"))?;
    let mut limits = loaded.settings().limits();
    limits.max_model_turns_per_run = 1;
    let selected = select_provider(
        config,
        &model.provider,
        Some(&model.id),
        loaded.settings().provider(),
        &limits,
        |config, credential| resolve_credential(config, loaded.config_path(), credential),
    )
    .map_err(|error| operation(error.message()))?;
    // The command does not need a discovery request to run a single prompt.
    let (provider, _) = selected.into_parts();
    let (runtime, mut streams) = Runtime::try_new(
        RuntimeConfig {
            limits,
            policy: Policy::new(Vec::new(), M0_REVISION),
            has_approval_handler: false,
        },
        Arc::new(provider),
        Vec::new(),
    )
    .map_err(|_| operation("could not assemble the runtime"))?;
    let response = runtime.submit(submit).await;
    let run = response
        .run()
        .filter(|_| response.reply() == CommandReply::Accepted)
        .ok_or_else(|| operation("the runtime did not accept the prompt"))?;
    let result = tokio::time::timeout(
        watchdog_budget(limits.run_duration),
        collect_reply(&mut streams),
    )
    .await
    .unwrap_or_else(|_| Err(operation("run timed out")));
    if result.is_err() {
        request_cancel(&runtime, run, RECONCILE_TIMEOUT).await;
    }
    let (terminal, text) = result?;
    if terminal.outcome() != RunOutcome::Completed {
        let message = terminal
            .error()
            .map_or(outcome_name(terminal.outcome()), |error| error.message());
        return Err(operation(message));
    }
    if finalized_snapshot_truncated(&runtime, run, terminal.outcome()).await? {
        return Err(operation("reply was truncated"));
    }
    if text.is_empty() {
        return Err(operation("model returned no text"));
    }
    Ok(text)
}

async fn collect_reply(streams: &mut EventStreams) -> Result<(RunFinished, String), HeadlessError> {
    // Text lives on one FIFO; the separate control lane can deliver the
    // terminal event first. Drain queued text before exposing a successful reply.
    let mut text = String::new();
    let terminal = loop {
        tokio::select! {
            Some(event) = streams.data.recv() => append_text(&mut text, event.payload())?,
            event = streams.control.recv() => match event {
                Some(event) => {
                    if let EventPayload::RunFinished(finished) = event.payload() {
                        break finished.clone();
                    }
                }
                None => return Err(operation("run ended without a result")),
            }
        }
    };
    while let Ok(event) = streams.data.try_recv() {
        append_text(&mut text, event.payload())?;
    }
    Ok((terminal, text))
}

fn append_text(text: &mut String, payload: &EventPayload) -> Result<(), HeadlessError> {
    if let EventPayload::AssistantTextDelta(delta) = payload {
        if text.len().saturating_add(delta.text.len()) > MAX_CONVERSATION_BYTES {
            return Err(operation("reply exceeds the output budget"));
        }
        text.push_str(delta.text.as_str());
    }
    Ok(())
}
