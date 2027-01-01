//! Closed v2 operations translated into scoped v1 requests. The peer never
//! supplies a URL, an HTTP method, identity headers or a transport token.
use super::{
    ConnectionGrant, ExtensionControl, Operation, Peer, REWIND, Server, fields, label, operation,
    rewind,
};
use crate::http::{MAX_BODY_BYTES, Request};
use nxa_core::RunId;
use nxa_extensions::observation::PollOutcome;
use serde_json::{Value, json};
use std::sync::Arc;

const BAD: &str = "invalid request";
const DENIED: &str = "unavailable";

fn unavailable(status: u16) -> (u16, Value) {
    (status, json!({"error":DENIED}))
}

fn invalid_request() -> (u16, Value) {
    (400, json!({"error":BAD}))
}

pub(super) fn dispatch(
    server: &Arc<Server>,
    ledger: &Arc<ExtensionControl>,
    peer: &Peer,
    owner: &ConnectionGrant,
    frame: &Value,
) -> (u16, Value) {
    let Some(name) = frame["op"].as_str().filter(|cap| peer.has(cap)) else {
        return unavailable(403);
    };
    let body = &frame["body"];
    if name == REWIND {
        return rewind::dispatch(server, peer, owner, body).unwrap_or_else(unavailable);
    }
    let Some(op) = operation(name) else {
        return invalid_request();
    };
    if op == Operation::RunObserve {
        return match observe(server, peer, owner, body) {
            Ok(value) => (200, value),
            Err(_) => unavailable(403),
        };
    }
    let Ok(request) = request(op, body, owner, peer) else {
        return invalid_request();
    };
    if !peer.live() {
        return unavailable(403);
    }
    let response = server.extension_route(&request, ledger);
    let data = if response.body.is_empty() {
        json!({})
    } else if let Ok(value) = serde_json::from_slice(&response.body) {
        value
    } else {
        return unavailable(503);
    };
    (response.status, data)
}

fn request(
    op: Operation,
    body: &Value,
    owner: &ConnectionGrant,
    peer: &Peer,
) -> Result<Request, &'static str> {
    use Operation::*;
    let post = matches!(
        op,
        SessionCreate | SessionRestore | SessionClose | RunSubmit | RunSteer | QueueAdd | RunCancel
    );
    let mut headers = std::collections::HashMap::new();
    let mut payload = Vec::new();
    let mut keys = Vec::new();
    let mut path = String::from("/extensions/v1/sessions");
    if !matches!(op, SessionCreate | SessionList) {
        keys.push("session");
        path.push('/');
        path.push_str(label(&body["session"])?);
    }
    if post {
        keys.push("operation_id");
        headers.insert(
            "x-nxa-operation".into(),
            label(&body["operation_id"])?.to_owned(),
        );
        let mut args = json!({});
        if matches!(
            op,
            SessionCreate | SessionRestore | RunSubmit | RunSteer | QueueAdd
        ) {
            keys.push("args");
            args = body["args"].clone();
            if !args.is_object() || args.get("delivery").is_some() {
                return Err(BAD);
            }
        }
        match op {
            SessionRestore => path.push_str("/restore"),
            SessionClose => path.push_str("/close"),
            RunSubmit | RunSteer | QueueAdd => {
                path.push_str("/runs");
                if op != RunSubmit {
                    args["delivery"] = if op == QueueAdd {
                        json!("queue")
                    } else {
                        json!("steer")
                    };
                }
            }
            RunCancel => {
                keys.push("run");
                path.push_str(&format!("/runs/{}/cancel", label(&body["run"])?));
            }
            SessionCreate => {}
            _ => return Err(BAD),
        }
        payload = serde_json::to_vec(&args).map_err(|_| BAD)?;
        if payload.len() > MAX_BODY_BYTES {
            return Err(BAD);
        }
    } else {
        match op {
            SessionList | SessionInspect => {}
            SessionHistory => {
                keys.push("after");
                path.push_str(&format!("/history/{}", body["after"].as_u64().ok_or(BAD)?));
            }
            RunSnapshot => {
                keys.push("run");
                path.push_str(&format!("/snapshot?run={}", label(&body["run"])?));
            }
            ReceiptRead => {
                keys.extend(["operation_id", "generation"]);
                path.push_str(&format!(
                    "/receipts/{}/{}",
                    body["generation"].as_u64().ok_or(BAD)?,
                    label(&body["operation_id"])?
                ));
            }
            _ => return Err(BAD),
        }
    }
    fields(body, &keys)?;
    headers.insert("x-nxa-grant".into(), owner.transport_token().into());
    headers.insert("x-nxa-installation".into(), peer.installation().into());
    Ok(Request {
        method: if post { "POST" } else { "GET" }.into(),
        path,
        headers,
        body: payload,
    })
}

fn observe(
    server: &Server,
    peer: &Peer,
    owner: &ConnectionGrant,
    body: &Value,
) -> Result<Value, &'static str> {
    fields(body, &["session", "run"])?;
    let session = label(&body["session"])?;
    let run = RunId::new(label(&body["run"])?).map_err(|_| BAD)?;
    let scope = owner
        .authorize_session(Operation::RunObserve, session)
        .map_err(|_| DENIED)?;
    let entry = server.session(session).ok_or(DENIED)?;
    let current = || {
        peer.live()
            && owner.check_session(&scope).is_ok()
            && server
                .session(session)
                .is_some_and(|live| Arc::ptr_eq(&entry, &live))
            && Server::extension_owned(&entry, owner.transport_token())
            && Server::extension_run_owned(
                &entry,
                &run,
                owner.transport_token(),
                peer.installation(),
                session,
            )
    };
    if !current() {
        return Err(DENIED);
    }
    let projection = entry
        .projections
        .lock()
        .expect("projections")
        .iter()
        .find(|(id, _)| id == &run)
        .map(|(_, p)| p.clone())
        .ok_or(DENIED)?;
    let next = projection.next();
    if !current() {
        return Err(DENIED);
    }
    Ok(match next {
        PollOutcome::Next(event) => json!({"state":"event","event":event.to_json()}),
        PollOutcome::Empty => json!({"state":"idle"}),
        PollOutcome::Gap(_) | PollOutcome::Unknown => json!({"state":"gap"}),
    })
}
