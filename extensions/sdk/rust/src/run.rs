use crate::Error;
use serde_json::Value;

/// Projected progress only; no prompts, model text, tool payloads or grants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observation {
    Started,
    ContextReduced,
    Usage(Option<u64>),
    Finished(Outcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Failed,
    Refused,
    Cancelled,
    LimitReached,
}

impl Outcome {
    fn parse(value: &Value) -> Result<Self, Error> {
        match value.as_str() {
            Some("completed") => Ok(Self::Completed),
            Some("failed") => Ok(Self::Failed),
            Some("refused") => Ok(Self::Refused),
            Some("cancelled") => Ok(Self::Cancelled),
            Some("limit-reached") => Ok(Self::LimitReached),
            _ => Err(Error::Protocol),
        }
    }
}

#[derive(Debug)]
pub struct RunResult {
    pub run: String,
    pub outcome: Outcome,
    /// Empty unless a validated response and its final snapshot agree.
    pub text: String,
    pub tokens: Option<u64>,
    pub seq: u64,
}

pub(crate) fn identifier(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(crate) fn id(value: &Value) -> Result<&str, Error> {
    value
        .as_str()
        .filter(|s| identifier(s))
        .ok_or(Error::Protocol)
}

pub(crate) fn accepted<'a>(frame: &'a Value, request: &str) -> Result<&'a Value, Error> {
    if frame["kind"] != "reply" || frame["id"] != request {
        return Err(Error::Protocol);
    }
    if frame["reply"] != "accepted" {
        return Err(Error::Rejected);
    }
    Ok(&frame["result"])
}

/// Events may race the submit acknowledgement. Adopt only a matching pair.
#[derive(Default)]
pub(crate) struct Pending {
    run: Option<String>,
    adopted: bool,
    next: u64,
    turn: Option<String>,
    validated: Option<bool>,
    text: String,
    units: usize,
    tokens: Option<u64>,
    outcome: Option<Outcome>,
    observations: Vec<Observation>,
}

impl Pending {
    pub(crate) fn publish(&mut self, observe: &mut impl FnMut(&str, Observation)) {
        if self.adopted
            && let Some(run) = &self.run
        {
            for event in self.observations.drain(..) {
                observe(run, event);
            }
        }
    }

    pub(crate) fn push(
        &mut self,
        frame: &Value,
        session: &str,
        model: &str,
        request: &str,
    ) -> Result<Option<RunResult>, Error> {
        let run = match frame["kind"].as_str() {
            Some("reply") if !self.adopted => {
                let result = accepted(frame, request)?;
                if result["model"] != model {
                    return Err(Error::Protocol);
                }
                self.adopted = true;
                id(&result["run"])?
            }
            Some("event")
                if self.outcome.is_none()
                    && frame["session"] == session
                    && frame["seq"] == self.next =>
            {
                self.event(&frame["payload"], request)?;
                self.next += 1;
                id(&frame["run"])?
            }
            _ => return Err(Error::Protocol),
        };
        if self.run.get_or_insert_with(|| run.to_owned()) != run {
            return Err(Error::Protocol);
        }
        let Some(outcome) = self.outcome.filter(|_| self.adopted) else {
            return Ok(None);
        };
        Ok(Some(RunResult {
            run: run.to_owned(),
            outcome,
            tokens: self.tokens,
            seq: self.next - 1,
            text: if outcome == Outcome::Completed {
                std::mem::take(&mut self.text)
            } else {
                String::new()
            },
        }))
    }

    fn event(&mut self, p: &Value, request: &str) -> Result<(), Error> {
        let kind = p["type"].as_str().ok_or(Error::Protocol)?;
        if self.next >= 4096 {
            return Err(Error::Limit);
        }
        if (self.next == 0) != (kind == "run-started") {
            return Err(Error::Protocol);
        }
        match kind {
            "run-started" if p["request"] == request => {
                self.observations.push(Observation::Started)
            }
            "context-reduced" => self.observations.push(Observation::ContextReduced),
            "model-request-started" if self.turn.is_none() && p["purpose"] == "task" => {
                self.turn = Some(id(&p["turn"])?.to_owned());
            }
            "assistant-text" | "model-request-finished" => {
                if self.turn.as_deref() != Some(id(&p["turn"])?) {
                    return Err(Error::Protocol);
                }
                if kind == "assistant-text" {
                    let text = p["text"].as_str().ok_or(Error::Protocol)?;
                    self.units += text.encode_utf16().count();
                    if self.units > 8192 {
                        return Err(Error::Limit);
                    }
                    self.text.push_str(text);
                } else if self.validated.is_none() {
                    self.validated =
                        Some(p["response_validated"].as_bool().ok_or(Error::Protocol)?);
                } else {
                    return Err(Error::Protocol);
                }
            }
            "usage" => match p["finality"].as_str() {
                Some("Provisional") => {}
                Some("Final") => {
                    self.tokens = p["input"]
                        .as_u64()
                        .zip(p["output"].as_u64())
                        .and_then(|(a, b)| a.checked_add(b))
                        .filter(|sum| *sum < 1 << 53);
                    self.observations.push(Observation::Usage(self.tokens));
                }
                _ => return Err(Error::Protocol),
            },
            "run-finished" => {
                let outcome = Outcome::parse(&p["outcome"])?;
                if p["persistence"] != "Ephemeral"
                    || p.get("persistence_error") != Some(&Value::Null)
                    || (outcome == Outcome::Completed
                        && (self.validated != Some(true) || p.get("error") != Some(&Value::Null)))
                {
                    return Err(Error::Protocol);
                }
                self.outcome = Some(outcome);
                self.observations.push(Observation::Finished(outcome));
            }
            "run-started" | "model-request-started" => return Err(Error::Protocol),
            _ => return Err(Error::Unsupported),
        }
        if self.observations.len() > 128 {
            return Err(Error::Limit);
        }
        Ok(())
    }
}

impl RunResult {
    pub(crate) fn confirm(&self, frame: &Value, session: &str) -> Result<(), Error> {
        let s = accepted(frame, "snapshot")?;
        if s["session"] != session
            || s["run"] != self.run
            || s["lifecycle"] != "finalized"
            || Outcome::parse(&s["outcome"])? != self.outcome
            || s["last_sequence"] != self.seq
            || s["content_truncated"] != false
            || !s["pending_approvals"].as_array().is_some_and(Vec::is_empty)
            || !s["known_outcomes"].as_array().is_some_and(Vec::is_empty)
        {
            return Err(Error::Protocol);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(seq: u64, payload: Value) -> Value {
        json!({"kind":"event","run":"r","session":"s","seq":seq,"payload":payload})
    }

    #[test]
    fn final_batch_can_deliver_text_after_request_validation() {
        let mut state = Pending::default();
        let reply =
            json!({"kind":"reply","id":"q","reply":"accepted","result":{"model":"m","run":"r"}});
        state.push(&reply, "s", "m", "q").unwrap();
        let mut result = None;
        for (seq, payload) in [
            json!({"type":"run-started","request":"q"}),
            json!({"type":"model-request-started","turn":"t","purpose":"task"}),
            json!({"type":"assistant-text","turn":"t","text":"early "}),
            json!({"type":"model-request-finished","turn":"t","response_validated":true}),
            json!({"type":"assistant-text","turn":"t","text":"late"}),
            json!({"type":"run-finished","outcome":"completed","persistence":"Ephemeral","persistence_error":null,"error":null}),
        ].into_iter().enumerate() {
            result = state.push(&event(seq as u64, payload), "s", "m", "q").unwrap();
        }
        assert_eq!(result.unwrap().text, "early late");
    }

    #[test]
    fn terminal_before_acceptance_still_needs_a_matching_snapshot() {
        let mut state = Pending::default();
        let mut observations = Vec::new();
        for frame in [
            event(0, json!({"type":"run-started","request":"q"})),
            event(
                1,
                json!({"type":"model-request-started","turn":"t","purpose":"task"}),
            ),
            event(
                2,
                json!({"type":"assistant-text","turn":"t","text":"discard"}),
            ),
            event(
                3,
                json!({"type":"run-finished","outcome":"cancelled","persistence":"Ephemeral","persistence_error":null}),
            ),
        ] {
            assert!(state.push(&frame, "s", "m", "q").unwrap().is_none());
            state.publish(&mut |_, event| observations.push(event));
            assert!(observations.is_empty());
        }
        let reply =
            json!({"kind":"reply","id":"q","reply":"accepted","result":{"model":"m","run":"r"}});
        let result = state.push(&reply, "s", "m", "q").unwrap().unwrap();
        state.publish(&mut |run, event| {
            assert_eq!(run, "r");
            observations.push(event);
        });
        assert_eq!(
            observations,
            [
                Observation::Started,
                Observation::Finished(Outcome::Cancelled)
            ]
        );
        assert!(result.text.is_empty());
        let mut snapshot = json!({"kind":"reply","id":"snapshot","reply":"accepted",
            "result":{"session":"s","run":"r","outcome":"cancelled","last_sequence":3,
            "lifecycle":"finalized","content_truncated":false,"known_outcomes":[],"pending_approvals":[]}});
        result.confirm(&snapshot, "s").unwrap();
        snapshot["result"]["content_truncated"] = json!(true);
        assert!(result.confirm(&snapshot, "s").is_err());
    }

    #[test]
    fn rejects_unrelated_or_unsafe_events() {
        for frame in [
            event(2, json!({"type":"context-reduced"})),
            event(1, json!({"type":"approval-required"})),
            event(
                1,
                json!({"type":"run-finished","outcome":"completed","persistence":"Ephemeral","persistence_error":null,"error":null}),
            ),
            json!({"kind":"reply","id":"q","reply":"accepted","result":{"model":"m","run":"foreign"}}),
        ] {
            let mut state = Pending::default();
            state
                .push(
                    &event(0, json!({"type":"run-started","request":"q"})),
                    "s",
                    "m",
                    "q",
                )
                .unwrap();
            assert!(state.push(&frame, "s", "m", "q").is_err());
        }
    }
}
