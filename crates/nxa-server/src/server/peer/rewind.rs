//! Non-destructive branching under a scoped connection's normal receipt ledger.
use super::{ConnectionGrant, Operation, Peer, Server, fields, label};
use nxa_core::{ModelContextItem, provider::ImageInput};
use nxa_extensions::control::{OperationReceipt, normalized_request};
use serde_json::{Value, json};
use std::sync::Arc;

const MAX_REPLY: usize = 32 * 1024;

fn reply(branch: &str, sequence: u64, text: &str, images: &[ImageInput]) -> Value {
    let images: Vec<_> = images
        .iter()
        .map(|image| json!({"mime":image.mime(),"base64":image.base64()}))
        .collect();
    json!({"branch":branch,"draft":{"source_sequence":sequence,"text":text,"images":images}})
}

pub(super) fn dispatch(
    server: &Arc<Server>,
    peer: &Peer,
    owner: &ConnectionGrant,
    body: &Value,
) -> Result<(u16, Value), u16> {
    if peer.connection() != owner.connection() || !peer.live() {
        return Err(403);
    }
    branch(server, owner, peer.installation(), body, || peer.live())
}

fn branch(
    server: &Server,
    owner: &ConnectionGrant,
    installation: &str,
    body: &Value,
    live: impl Fn() -> bool,
) -> Result<(u16, Value), u16> {
    fields(
        body,
        &["session", "operation_id", "target", "revision", "head"],
    )
    .map_err(|_| 400u16)?;
    let session = label(&body["session"]).map_err(|_| 400u16)?;
    let id = label(&body["operation_id"]).map_err(|_| 400u16)?;
    let target = body["target"].as_u64().filter(|n| *n > 0).ok_or(400u16)?;
    let revision = body["revision"].as_u64().ok_or(400u16)?;
    let head = body["head"].as_u64().ok_or(400u16)?;
    let scope = owner
        .authorize_session(Operation::HistoryRewind, session)
        .map_err(|_| 403u16)?;
    let history = owner
        .authorize_session(Operation::SessionHistory, session)
        .map_err(|_| 403u16)?;
    let entry = server.session(session).ok_or(403u16)?;
    let current = || {
        live()
            && owner.check_session(&scope).is_ok()
            && owner.check_session(&history).is_ok()
            && entry.project.as_deref() == Some("default")
            && Server::extension_owned(&entry, owner.transport_token())
            && server
                .session(session)
                .is_some_and(|s| Arc::ptr_eq(&entry, &s))
    };
    if !current() {
        return Err(403);
    }
    let normalized = normalized_request(
        Operation::HistoryRewind,
        &[session],
        &[
            ("target", &target.to_string()),
            ("revision", &revision.to_string()),
            ("head", &head.to_string()),
        ],
    )
    .map_err(|_| 400u16)?;
    let (status, bytes) = match owner
        .begin_operation(&scope, id, &normalized, None)
        .map_err(|e| nxa_extensions::protocol::error_reply(e).0)?
    {
        OperationReceipt::Replay { status, body } => (status, body),
        OperationReceipt::Reserved(ticket) => {
            let perform = || -> Result<Value, u16> {
                let store = entry
                    .runtime
                    .lock()
                    .expect("runtime lockable")
                    .session_store_handle()
                    .filter(|s| s.indexed())
                    .ok_or(409u16)?;
                // Bound the draft before creating a new saved identity. The
                // serialized fork checks revision and head again at commit.
                let records = store
                    .load_source_records(&entry.session, target - 1, 1)
                    .map_err(|_| 503u16)?;
                let item = records
                    .first()
                    .filter(|r| r.sequence() == target)
                    .ok_or(409u16)?;
                if item.session() != &entry.session
                    || !Server::extension_run_owned(
                        &entry,
                        item.run(),
                        owner.transport_token(),
                        installation,
                        session,
                    )
                {
                    return Err(403);
                }
                let (text, images) = match item.item() {
                    ModelContextItem::UserText(text) => (text.as_str(), &[][..]),
                    ModelContextItem::UserImage { text, images } => {
                        (text.as_ref().map_or("", |s| s.as_str()), images.as_slice())
                    }
                    _ => return Err(409),
                };
                let preview = reply(&"x".repeat(64), target, text, images);
                if serde_json::to_vec(&preview).map_err(|_| 503u16)?.len() > MAX_REPLY {
                    return Err(413);
                }
                if !current() {
                    return Err(403);
                }
                let (branch, draft) = server
                    .fork_before(session, target, revision, head)
                    .map_err(|e| e.status())?;
                Ok(reply(
                    &branch,
                    draft.source_sequence,
                    &draft.text,
                    &draft.images,
                ))
            };
            let (status, value) = match perform() {
                Ok(value) => (200, value),
                Err(status) => (status, json!({"error":"branch not confirmed"})),
            };
            let bytes = serde_json::to_vec(&value).map_err(|_| 503u16)?;
            if bytes.len() > MAX_REPLY {
                return Err(503);
            }
            ticket
                .finish(Some((status, bytes.clone())))
                .map_err(|_| 503u16)?;
            (status, bytes)
        }
    };
    if !current() || owner.check_delivery(&scope, id).is_err() {
        return Err(403);
    }
    Ok((status, serde_json::from_slice(&bytes).map_err(|_| 503u16)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxa_core::{RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionId, SessionStore};
    use nxa_extensions::control::{ExtensionControl, GrantSpec};
    use nxa_session::{DirectorySessionStore, UnixStoreMode};

    #[test]
    fn rewind_preserves_source_replays_once_and_refuses_stale_or_foreign_intent() {
        let root = std::env::temp_dir().join(
            crate::server::new_session_identity()
                .unwrap_or_else(|e| panic!("{}", e.message()))
                .0,
        );
        std::fs::create_dir(&root).unwrap();
        let store = DirectorySessionStore::open_unix(&root.join("sessions"), UnixStoreMode::Normal)
            .unwrap();
        let mut writer = store.for_project("default").unwrap();
        let handle = nxa_runtime::SessionStoreHandle::new(Box::new(store));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()
            .unwrap();
        let mut server = Server::scripted_for_tests(runtime.handle().clone());
        server
            .set_tools_mode(crate::server::ToolsMode::RealFiles { root: root.clone() })
            .unwrap();
        server.set_session_store(handle.clone());
        let control = Arc::new(ExtensionControl::new());
        let owner = control
            .issue_connection(GrantSpec {
                principal: "history".into(),
                installation: "a".repeat(64),
                generation: 1,
                project: "default".into(),
                models: vec!["m".into()],
                operations: [
                    Operation::SessionCreate,
                    Operation::SessionInspect,
                    Operation::SessionHistory,
                    Operation::HistoryRewind,
                    Operation::ReceiptRead,
                ]
                .into(),
                max_sessions: 4,
                max_runs: 4,
                expires_ms: 600_000,
            })
            .unwrap();
        for name in ["one", "two"] {
            let session = SessionId::new(name).unwrap();
            let lease = owner.lease_session(Operation::SessionCreate, name).unwrap();
            server
                .build_session(
                    session.clone(),
                    None,
                    None,
                    Some("default"),
                    false,
                    false,
                    Some(crate::server::extension::owner(lease)),
                    false,
                )
                .unwrap_or_else(|e| panic!("{}", e.message()));
            writer
                .initialize_session(
                    &SessionCheckpoint::new(
                        session.clone(),
                        STORE_FORMAT_REVISION,
                        7,
                        vec![],
                        "extension",
                    )
                    .unwrap(),
                )
                .unwrap();
            writer
                .append_source_items(
                    &session,
                    &RunId::new("run").unwrap(),
                    &[
                        ModelContextItem::user_text("keep").unwrap(),
                        ModelContextItem::assistant_text("answer", "kept").unwrap(),
                        ModelContextItem::user_text(name).unwrap(),
                        ModelContextItem::assistant_text("last", "discarded").unwrap(),
                    ],
                )
                .unwrap();
            writer.close_session(&session);
            if name == "one" {
                server
                    .session(name)
                    .unwrap()
                    .extension_runs
                    .lock()
                    .unwrap()
                    .push_back((
                        RunId::new("run").unwrap(),
                        crate::server::ExtensionQueueScope {
                            token: owner.transport_token().into(),
                            installation: "a".repeat(64),
                            session: name.into(),
                            profile: None,
                            operation_scope: nxa_extensions::control::OperationScope {
                                principal: "history".into(),
                                installation: "a".repeat(64),
                                generation: 1,
                            },
                            operation_id: None,
                        },
                    ));
            }
        }
        drop(writer);
        let mut body =
            json!({"session":"one","operation_id":"fork","target":3,"revision":7,"head":4});
        let attempt = |body: &Value, live| branch(&server, &owner, &"a".repeat(64), body, || live);
        let first = attempt(&body, true).unwrap();
        assert_eq!(first.0, 200);
        assert_eq!(first.1["draft"]["text"], "one");
        let id = SessionId::new(first.1["branch"].as_str().unwrap()).unwrap();
        assert_eq!(handle.load_source_records(&id, 0, 64).unwrap().len(), 2);
        assert_eq!(
            handle
                .load_source_records(&SessionId::new("one").unwrap(), 0, 64)
                .unwrap()
                .len(),
            4
        );
        assert_eq!(attempt(&body, true).unwrap(), first);
        assert_eq!(attempt(&body, false), Err(403));
        body["session"] = json!("two");
        assert_eq!(attempt(&body, true), Err(409));
        body["operation_id"] = json!("foreign");
        assert_eq!(attempt(&body, true).unwrap().0, 403);
        body["session"] = json!("one");
        body["head"] = json!(3);
        body["operation_id"] = json!("stale");
        assert_eq!(attempt(&body, true).unwrap().0, 409);
        assert_eq!(handle.list_sessions(10).unwrap().len(), 3);
        owner.revoke();
        assert_eq!(attempt(&body, true), Err(403));
        drop(server);
        drop(handle);
        std::fs::remove_dir_all(root).unwrap();
    }
}
