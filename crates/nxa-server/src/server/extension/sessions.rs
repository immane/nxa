//! Live scoped session views. Never enumerate the operator's saved catalog.
use super::*;
use nxa_extensions::control::{
    ControlError, ExtensionControl, Operation, OperationCorrelation, normalized_request,
};

impl Server {
    pub(super) fn extension_sessions(
        &self,
        control: &Arc<ExtensionControl>,
        request: &Request,
        grant: &str,
        installation: &str,
        target: Option<&str>,
    ) -> Response {
        let operation = if target.is_some() {
            Operation::SessionInspect
        } else {
            Operation::SessionList
        };
        if request.path.contains('?') || !request.body.is_empty() {
            return extension_error(ControlError::Invalid);
        }
        let view = match control.authorize(grant, installation, operation) {
            Ok(view) => view,
            Err(error) => return extension_error(error),
        };
        let sessions = self.sessions.lock().expect("sessions lockable");
        let mut ids = Vec::new();
        for (id, entry) in sessions.iter() {
            if target.is_some_and(|wanted| wanted != id.as_str())
                || !Self::extension_owned(entry, grant)
                || entry.project.as_deref() != Some(&view.project)
                || control
                    .authorize_session(grant, installation, operation, id)
                    .is_err()
            {
                continue;
            }
            if target.is_some() {
                if control.authorize(grant, installation, operation).is_err() {
                    return extension_error(ControlError::Forbidden);
                }
                return json_response(
                    200,
                    body_json(serde_json::json!({
                        "session":id, "project":view.project, "epoch":view.generation,
                        "read_only":view.read_only, "execution":entry.execution
                    })),
                );
            }
            ids.push(id.as_str());
        }
        if target.is_some() || control.authorize(grant, installation, operation).is_err() {
            return extension_error(ControlError::Forbidden);
        }
        ids.sort_unstable();
        json_response(200, body_json(serde_json::json!({"sessions":ids})))
    }

    pub(super) fn extension_history(
        &self,
        control: &Arc<ExtensionControl>,
        request: &Request,
        grant: &str,
        installation: &str,
        session: &str,
        after: &str,
    ) -> Response {
        let Ok(cursor) = after.parse::<u64>() else {
            return extension_error(ControlError::Invalid);
        };
        if request.path.contains('?') || cursor.to_string() != after || !request.body.is_empty() {
            return extension_error(ControlError::Invalid);
        }
        let scoped = match control.authorize_session(
            grant,
            installation,
            Operation::SessionHistory,
            session,
        ) {
            Ok(scoped) => scoped,
            Err(error) => return extension_error(error),
        };
        let Some(entry) = self
            .session(session)
            .filter(|entry| Self::extension_owned(entry, grant))
        else {
            return extension_error(ControlError::Forbidden);
        };
        let store = entry
            .runtime
            .lock()
            .expect("runtime lockable")
            .session_store_handle();
        let Some(store) = store else {
            return extension_error(ControlError::Conflict);
        };
        let Ok(records) = store.load_source_records(&entry.session, cursor, 64) else {
            return extension_error(ControlError::Storage);
        };
        let mut items = Vec::new();
        for record in records {
            if record.session() != &entry.session
                || !Self::extension_run_owned(&entry, record.run(), grant, installation, session)
            {
                return extension_error(ControlError::Forbidden);
            }
            items.push(serde_json::json!({
                "sequence":record.sequence(), "run":record.run().as_str(),
                "exchange_start":record.item().starts_exchange()
            }));
        }
        let page = serde_json::json!({"items":items});
        #[cfg(unix)]
        let page = if self.peer_target.is_some()
            && control
                .authorize_session(grant, installation, Operation::HistoryRewind, session)
                .is_ok()
        {
            // These are optimistic preconditions, checked together by fork_before.
            let Ok(Some((_, revision, _))) = store.saved_identity(&entry.session) else {
                return extension_error(ControlError::Storage);
            };
            let Ok(head) = store.last_source_sequence(&entry.session) else {
                return extension_error(ControlError::Storage);
            };
            let mut page = page;
            page["revision"] = revision.into();
            page["head"] = head.into();
            page
        } else {
            page
        };
        if !self
            .session(session)
            .is_some_and(|live| Arc::ptr_eq(&live, &entry) && Self::extension_owned(&live, grant))
        {
            return extension_error(ControlError::Forbidden);
        }
        if scoped.recheck().is_err() {
            return extension_error(ControlError::Forbidden);
        }
        json_response(200, body_json(page))
    }

    pub(super) fn extension_close(
        &self,
        control: &Arc<ExtensionControl>,
        request: &Request,
        grant: &str,
        installation: &str,
        session: &str,
    ) -> Response {
        let operation = Operation::SessionClose;
        if !extension_json_body(request).is_some_and(|body| body.is_empty()) {
            return extension_error(ControlError::Invalid);
        }
        // Check ownership before consulting retained responses. A closed
        // session is no longer a live target, even for an exact replay.
        let scoped = match control.authorize_session(grant, installation, operation, session) {
            Ok(scoped) => scoped,
            Err(error) => return extension_error(error),
        };
        let Some(entry) = self
            .session(session)
            .filter(|entry| Self::extension_owned(entry, grant))
        else {
            return extension_error(ControlError::Forbidden);
        };
        let normalized = match normalized_request(operation, &[session], &[]) {
            Ok(bytes) => bytes,
            Err(error) => return extension_error(error),
        };
        let correlation = OperationCorrelation {
            session: Some(session.to_owned()),
            run: None,
        };
        self.extension_with_receipt(
            control,
            grant,
            installation,
            operation,
            request,
            &normalized,
            correlation,
            || {
                if !self.session_is_reclaimable(&entry)
                    || !entry
                        .inbox
                        .lock()
                        .expect("inbox lockable")
                        .waiting
                        .is_empty()
                {
                    return extension_error(ControlError::Conflict);
                }
                let mut sessions = self.sessions.lock().expect("sessions lockable");
                if !sessions
                    .get(session)
                    .is_some_and(|live| Arc::ptr_eq(live, &entry) && Arc::strong_count(live) == 2)
                {
                    return extension_error(ControlError::Conflict);
                }
                if let Err(error) = scoped.recheck() {
                    return extension_error(error);
                }
                sessions.remove(session);
                drop(sessions);
                if let Some(run) = entry.last_run.lock().expect("last run lockable").as_ref() {
                    self.record_model_use(run.as_str());
                }
                json_response(200, body_json(serde_json::json!({"closed":true})))
            },
        )
    }
}
