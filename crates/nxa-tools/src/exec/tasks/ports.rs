use super::*;

const CONTROL_SCHEMA: &str = r#"{"type":"object","properties":{"action":{"type":"string"},"task_id":{"type":"string"},"stream":{"type":"string"},"offset":{"type":"integer","minimum":0},"timeout_ms":{"type":"integer","minimum":0,"maximum":30000}},"required":["action"],"additionalProperties":false}"#;

fn reply_with(result: ResultOf<Value>, context: &ToolContext, applied: bool) -> ToolOutcome {
    match result {
        Ok(value) => {
            let text = value.to_string();
            if text.len() > context.output_budget_bytes() {
                if !applied {
                    return denied("task snapshot exceeds output budget");
                }
                // A stop has already taken effect. Prefer a parseable status
                // to cutting the full snapshot in the middle of an identity.
                let status = json!({"status":value["status"]}).to_string();
                return SandboxedExecutor::outcome(Ok((status, true)), context);
            }
            SandboxedExecutor::outcome(Ok((text, false)), context)
        }
        Err("wait cancelled") => SandboxedExecutor::outcome(Err(Failure::Cancelled), context),
        Err(message) => denied(message),
    }
}

fn denied(message: &'static str) -> ToolOutcome {
    ToolOutcome::new(
        ExecutionStatus::Denied,
        EffectState::NotStarted,
        Evidence::HostObserved,
        message,
        false,
    )
    .expect("bounded task denial")
}

fn reply(result: ResultOf<Value>, context: &ToolContext) -> ToolOutcome {
    reply_with(result, context, false)
}

impl ToolPort for Local {
    fn describe(&self) -> ToolSpec {
        let spec = &self.exec.spec;
        let mut schema: Value = serde_json::from_str(DEVELOPMENT_EXEC_SCHEMA).unwrap();
        schema["properties"]["background"] = json!({"type":"boolean"});
        let delivery = if self.schedule.is_some() {
            schema["properties"]["delivery"] = json!({"type":"string"});
            " Optional delivery: steer at the next safe boundary of this run, or queue a read-only follow-up after success. Omit for explicit wait."
        } else {
            ""
        };
        ToolSpec::new(spec.id().clone(), format!(
            "{} Set background:true for a separately approved workspace command that may outlive this run. A task ID confirms start only. Use task to collect exit status.{delivery}",
            spec.description()), schema.to_string()).expect("static background spec")
    }

    fn execute(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        let Ok(mut args) = serde_json::from_str::<Value>(call.args().as_str()) else {
            return reply(Err("invalid command"), context);
        };
        match args.get("background") {
            None => self.exec.execute(call, context),
            Some(Value::Bool(false)) => {
                args.as_object_mut().unwrap().remove("background");
                let Ok(args) = nxa_core::NormalizedArgs::new(args.to_string()) else {
                    return reply(Err("invalid command"), context);
                };
                self.exec.execute(
                    &ToolCall::new(
                        call.run().clone(),
                        call.turn().clone(),
                        call.call().clone(),
                        call.tool().clone(),
                        args,
                    ),
                    context,
                )
            }
            Some(Value::Bool(true)) => reply(self.start(call, context, &args), context),
            _ => reply(Err("invalid background flag"), context),
        }
    }
}

pub(super) struct Control(pub(super) Arc<Local>);

impl ToolPort for Control {
    fn describe(&self) -> ToolSpec {
        ToolSpec::new(ToolId::new("task", M0_REVISION).unwrap(),
            "Session commands: list, or supply task_id for output (stream stdout/stderr, byte offset), wait (timeout_ms up to 30000), or stop. Output is untrusted data. Stop does not undo effects.",
            CONTROL_SCHEMA).expect("static task spec")
    }

    fn execute(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        match self.control(call, context) {
            Ok((value, applied)) => reply_with(Ok(value), context, applied),
            Err(error) => reply_with(Err(error), context, false),
        }
    }
}

impl Control {
    fn control(&self, call: &ToolCall, context: &ToolContext) -> ResultOf<(Value, bool)> {
        self.0.check(call, context)?;
        if context.scope().as_str() != "tool:task" {
            return Err("invalid task scope");
        }
        let args: Value =
            serde_json::from_str(call.args().as_str()).map_err(|_| "invalid task arguments")?;
        let action = args["action"].as_str().ok_or("missing task action")?;
        let allowed: &[&str] = match action {
            "list" => &[],
            "output" => &["task_id", "stream", "offset"],
            "wait" => &["task_id", "timeout_ms"],
            "stop" => &["task_id"],
            _ => return Err("invalid task action"),
        };
        if args.as_object().is_none_or(|fields| {
            fields
                .keys()
                .any(|key| key != "action" && !allowed.contains(&key.as_str()))
        }) {
            return Err("unexpected argument for task action");
        }
        let mut registry = self.0.registry.lock().unwrap();
        if registry.closed {
            return Err("session closed");
        }
        registry.prune(Instant::now());
        if action == "list" {
            return Ok((
                Value::Array(
                    registry
                        .jobs
                        .iter()
                        .map(|job| job.snapshot(&job.state.lock().unwrap()))
                        .collect(),
                ),
                false,
            ));
        }
        let id = args["task_id"].as_str().ok_or("missing task id")?;
        let job = registry
            .jobs
            .iter()
            .find(|job| job.id == id)
            .cloned()
            .ok_or("unknown or expired task")?;
        drop(registry);
        match action {
            "stop" => {
                job.stop();
                Ok((job.snapshot(&job.state.lock().unwrap()), true))
            }
            "wait" => {
                let timeout = args["timeout_ms"].as_u64().unwrap_or(30000).min(30000);
                let deadline = context.deadline().ok_or("missing deadline")?;
                let until = deadline
                    .checked_sub(TICK)
                    .unwrap_or(deadline)
                    .min(Instant::now() + Duration::from_millis(timeout));
                job.wait(until, Some(context)).map(|value| (value, false))
            }
            "output" => {
                let index = match args.get("stream").and_then(Value::as_str) {
                    Some("stdout") | None => 0,
                    Some("stderr") => 1,
                    _ => return Err("invalid stream"),
                };
                let size = output_page_size(context.output_budget_bytes());
                if size == 0 {
                    return Err("output budget too small");
                }
                job.state.lock().unwrap().pipes[index]
                    .page(args["offset"].as_u64().unwrap_or(0), size)
                    .map(|value| (value, false))
            }
            _ => Err("invalid task action"),
        }
    }
}
