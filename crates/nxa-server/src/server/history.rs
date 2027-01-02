use super::*;

impl Server {
    /// Lists bounded saved sessions. Titles come from the first user source
    /// record; no history or tool payload is loaded into the listing.
    #[cfg(test)]
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(super) fn saved_sessions(&self) -> Response {
        self.saved_sessions_page(None)
    }
    pub(super) fn saved_sessions_page(&self, cursor: Option<&str>) -> Response {
        let Some(store) = self.session_store.clone() else {
            return json_response(
                200,
                body_json(serde_json::json!({ "enabled": false, "sessions": [] })),
            );
        };
        let live: std::collections::HashSet<String> = self
            .sessions
            .lock()
            .expect("sessions lockable")
            .keys()
            .cloned()
            .collect();
        if store.indexed() {
            use nxa_core::store::SessionCursor;
            let cursor = if let Some(token) = cursor {
                let Some(cursor) = SessionCursor::decode(token) else {
                    return error_response(400, "invalid session cursor");
                };
                Some(cursor)
            } else {
                None
            };
            let Ok(page) = store.list_page(cursor.as_ref(), 100) else {
                return error_response(409, "session listing changed or unavailable; refresh");
            };
            let next = page.next.map(|c| c.encode());
            let items = page.sessions.into_iter().zip(page.projects).map(|(m, project)| {
                serde_json::json!({
                    "session": m.session.as_str(), "logical_revision": m.logical_revision,
                    "project": project, "active": live.contains(m.session.as_str()),
                    "title": page.titles.get(&m.session).map(String::as_str).unwrap_or("Saved session")
                })
            }).collect::<Vec<_>>();
            let document = serde_json::json!({
                "enabled": true,
                "project_bindings": true,
                "sessions": items,
                "next_cursor": next,
            });
            #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
            let document = self.attach_windows_last_session(document);
            return json_response(200, body_json(document));
        }
        let sessions = match store.list_sessions(nxa_core::store::MAX_SESSIONS) {
            Ok(sessions) => sessions,
            Err(_) => {
                return error_response(503, "session store is unavailable");
            }
        };
        let (project_bindings, bindings) = self
            .session_projects
            .lock()
            .expect("session projects lockable")
            .as_ref()
            .map_or((false, HashMap::new()), |state| {
                (true, state.entries.clone())
            });
        let mut items = Vec::with_capacity(sessions.len());
        for metadata in sessions {
            let title = store
                .load_source_records(&metadata.session, 0, 10)
                .ok()
                .and_then(|records| records.iter().find_map(|record| record.prompt_title()))
                .unwrap_or_else(|| "Saved session".to_owned());
            let messages = store.last_source_sequence(&metadata.session).unwrap_or(0);
            let mut item = serde_json::json!({
                "session": metadata.session.as_str(),
                "title": title,
                "logical_revision": metadata.logical_revision,
                "messages": messages,
                "active": live.contains(metadata.session.as_str()),
            });
            if let Some(project) = bindings.get(metadata.session.as_str()) {
                item["project"] = serde_json::json!(project);
            } else if self.startup_project_history {
                item["project"] = serde_json::json!(DEFAULT_PROJECT_ID);
                if let Some(entry) = self
                    .sessions
                    .lock()
                    .expect("sessions lockable")
                    .get(metadata.session.as_str())
                {
                    item["provider"] = serde_json::json!(entry.provider);
                    item["model"] = serde_json::json!(entry.model);
                    item["delegation_requested"] = serde_json::json!(entry.delegation);
                }
            }
            items.push(item);
        }
        items.sort_by(|left, right| {
            right["messages"]
                .as_u64()
                .cmp(&left["messages"].as_u64())
                .then_with(|| left["session"].as_str().cmp(&right["session"].as_str()))
        });
        let document = serde_json::json!({
            "enabled": true,
            "project_bindings": project_bindings || self.startup_project_history,
            "sessions": items,
        });
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        let document = self.attach_windows_last_session(document);
        json_response(200, body_json(document))
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    pub(super) fn attach_windows_last_session(&self, mut document: Value) -> Value {
        let Some(selection) = &self.windows_selection else {
            return document;
        };
        let last = selection.lock().expect("desktop selection lockable").load();
        let items = document["sessions"].as_array();
        let id = last.ok().flatten().filter(|id| {
            items.is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["session"].as_str() == Some(id.as_str()))
            })
        });
        document["last_session"] = serde_json::json!(id.as_ref().map(SessionId::as_str));
        document
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    pub(super) fn select_desktop_session(&self, body: &Value) -> Response {
        let fail = error_response;
        let (Some(selection), Some(store), Some(_)) = (
            &self.windows_selection,
            &self.session_store,
            &self.auth_token,
        ) else {
            return fail(404, "desktop session selection is not available");
        };
        let Some(body) = body.as_object().filter(|body| body.len() == 1) else {
            return fail(400, "invalid desktop session selection");
        };
        let id = match body.get("session") {
            Some(Value::Null) => None,
            Some(Value::String(id)) => match SessionId::new(id) {
                Ok(id) => Some(id),
                Err(_) => return fail(400, "invalid desktop session selection"),
            },
            _ => return fail(400, "invalid desktop session selection"),
        };
        if let Some(id) = &id {
            let sessions = self.sessions.lock().expect("sessions lockable");
            if !sessions.contains_key(id.as_str()) && store.load_session(id).is_err() {
                return fail(404, "saved session was not found in this workspace");
            }
            // Selection never restores a runtime or authorizes a tool. The
            // listing also ignores a selection whose session was deleted.
        }
        match selection
            .lock()
            .expect("desktop selection lockable")
            .save(id.as_ref())
        {
            Ok(()) => json_response(204, Vec::new()),
            Err(_) => fail(503, "desktop session selection could not be saved"),
        }
    }
    pub(super) fn import_session_projects(&self, body: &Value) -> Response {
        let fail = error_response;
        if self.auth_token.is_none() || self.catalog_root().is_none() {
            return fail(409, "project import requires authenticated local projects");
        }
        let Some(store) = &self.session_store else {
            return fail(409, "session persistence is not enabled");
        };
        let Some(requested) = body.get("projects").and_then(Value::as_object) else {
            return fail(400, "expected session-to-project mappings");
        };
        if requested.is_empty() || requested.len() > nxa_core::store::MAX_SESSIONS {
            return fail(400, "invalid number of project mappings");
        }
        let sessions = self.sessions.lock().expect("sessions lockable");
        let mut bindings = self
            .session_projects
            .lock()
            .expect("session projects lockable");
        let Some(bindings) = bindings.as_mut() else {
            return fail(409, "session project persistence is not enabled");
        };
        let Ok(saved) = store.list_sessions(nxa_core::store::MAX_SESSIONS) else {
            return fail(503, "session store is unavailable");
        };
        let saved: std::collections::HashSet<_> =
            saved.iter().map(|item| item.session.as_str()).collect();
        let mut catalog = self.projects.lock().expect("projects lockable");
        if self.reload_projects_locked(&mut catalog).is_err() {
            return fail(503, "project catalog is unavailable");
        }
        let mut entries = bindings.entries.clone();
        for (session, value) in requested {
            let Some(project) = value.as_str() else {
                return fail(400, "invalid project mapping");
            };
            if !saved.contains(session.as_str())
                || (project != DEFAULT_PROJECT_ID
                    && !catalog.find(project).is_some_and(|entry| entry.available()))
            {
                return fail(400, "unknown saved session or project");
            }
            let bound = Some(project.to_owned());
            if entries
                .get(session)
                .is_some_and(|existing| existing != &bound)
                || sessions.get(session).is_some_and(|entry| {
                    entry.project != bound && !self.session_is_reclaimable(entry)
                })
            {
                return fail(
                    409,
                    "a project binding already exists or the session is busy",
                );
            }
            entries.insert(session.clone(), bound);
        }
        if bindings.save(&entries).is_err() {
            return fail(503, "session projects could not be saved");
        }
        bindings.entries = entries;
        json_response(
            200,
            body_json(serde_json::json!({ "imported": requested.len() })),
        )
    }
    /// Reads one bounded page of durable source history for display. It never
    /// dispatches tools or restores a runtime.
    pub(super) fn saved_history(&self, session: &str, after: u64, limit: usize) -> Response {
        self.saved_history_page(session, after, limit, None, false)
    }
    pub(super) fn saved_history_page(
        &self,
        session: &str,
        after: u64,
        limit: usize,
        before: Option<u64>,
        important: bool,
    ) -> Response {
        let Some(store) = self.session_store.clone() else {
            return error_response(409, "session persistence is not enabled");
        };
        let session = match SessionId::new(session) {
            Ok(session) => session,
            Err(_) => {
                return error_response(400, "session identity is invalid");
            }
        };
        let store = self
            .sessions
            .lock()
            .expect("sessions lockable")
            .get(session.as_str())
            .and_then(|entry| {
                entry
                    .runtime
                    .lock()
                    .expect("runtime lockable")
                    .session_store_handle()
            })
            .unwrap_or(store);
        let (revision, generation) = if store.indexed() {
            match store.saved_identity(&session) {
                Ok(Some((_, revision, generation))) => (revision, Some(generation)),
                Ok(None) => {
                    return error_response(404, "saved session was not found");
                }
                Err(_) => {
                    return error_response(503, "session index unavailable");
                }
            }
        } else {
            match store.load_session(&session) {
                Ok(checkpoint) => (checkpoint.logical_revision(), None),
                Err(_) => {
                    return error_response(404, "saved session was not found");
                }
            }
        };
        let last = match store.last_source_sequence(&session) {
            Ok(last) => last,
            Err(error) if error.retry() == nxa_core::RetryGuidance::RetryAfterBackoff => {
                return error_response(409, "saved session is in use by another writer");
            }
            Err(_) => {
                return error_response(503, "session history is unavailable");
            }
        };
        // Each read pins its own lease. A delete and recreation between
        // reads must never produce a page assembled from two generations.
        let changed = || {
            generation.is_some_and(|expected| {
            !matches!(store.saved_identity(&session),Ok(Some((_,_,actual))) if actual==expected)
        })
        };
        if let Some(before) = before {
            let mut cursor = before.min(last.saturating_add(1));
            let mut items = Vec::new();
            let mut scanned = 0;
            while cursor > 1 && items.len() < limit && scanned < 1000 {
                let start = cursor.saturating_sub(101).max(1);
                let count = (cursor - start) as usize;
                let Ok(mut records) = store.load_source_records(&session, start - 1, count) else {
                    return error_response(503, "session history is unavailable");
                };
                while records.last().is_some_and(|r| r.sequence() < cursor - 1) {
                    let after = records.last().unwrap().sequence();
                    let Ok(tail) =
                        store.load_source_records(&session, after, (cursor - 1 - after) as usize)
                    else {
                        return error_response(503, "session history is unavailable");
                    };
                    records = tail;
                }
                if records.last().is_none_or(|r| r.sequence() != cursor - 1) {
                    return error_response(409, "history changed; refresh");
                }
                scanned += records.len();
                let end = cursor;
                cursor = start;
                for record in records
                    .iter()
                    .rev()
                    .filter(|record| record.sequence() < end)
                {
                    cursor = record.sequence();
                    if !important || important_history_item(record.item()) {
                        let mut item = json::history_item_json(record);
                        if important
                            && item["kind"] == "tool-result"
                            && !matches!(item["tool"].as_str(), Some("host_patch" | "host_write"))
                        {
                            item.as_object_mut()
                                .expect("history item is an object")
                                .remove("content");
                        }
                        items.push(item);
                        if items.len() == limit {
                            break;
                        }
                    }
                }
            }
            items.reverse();
            if changed() {
                return error_response(409, "history changed; refresh");
            }
            return json_response(
                200,
                body_json(serde_json::json!({
                    "session": session.as_str(),
                    "items": items,
                    "last_sequence": last,
                    "generation":generation,
                    "next_before": cursor,
                    "complete": cursor <= 1,
                })),
            );
        }
        let records = match store.load_source_records(&session, after, limit) {
            Ok(records) => records,
            Err(_) => {
                return error_response(503, "session history is unavailable");
            }
        };
        if changed() {
            return error_response(409, "history changed; refresh");
        }
        let next_after = records.last().map_or(after, |record| record.sequence());
        let items: Vec<Value> = records.iter().map(json::history_item_json).collect();
        json_response(
            200,
            body_json(serde_json::json!({
                "session": session.as_str(),
                "logical_revision": revision,
                "generation":generation,
                "items": items,
                "next_after": next_after,
                "complete": next_after >= last,
            })),
        )
    }
    /// Deletes history and closes its open runtime if no work is in progress.
    pub(super) fn delete_saved_session(&self, session: &str) -> Response {
        let Some(store) = self.session_store.clone() else {
            return error_response(409, "session persistence is not enabled");
        };
        let session = match SessionId::new(session) {
            Ok(session) => session,
            Err(_) => {
                return error_response(400, "session identity is invalid");
            }
        };
        let busy = || error_response(409, "session is busy; try again after the run finishes");
        let id = session.as_str();
        let candidate = self
            .sessions
            .lock()
            .expect("sessions lockable")
            .get(id)
            .cloned();
        let last_run = candidate
            .as_ref()
            .and_then(|entry| entry.last_run.lock().expect("last run lockable").clone());
        if candidate
            .as_ref()
            .is_some_and(|entry| !self.session_is_reclaimable(entry))
        {
            return busy();
        }
        {
            let mut sessions = self.sessions.lock().expect("sessions lockable");
            if let Some(current) = sessions.get(id) {
                let unchanged = candidate.as_ref().is_some_and(|entry| {
                    Arc::ptr_eq(current, entry)
                        && Arc::strong_count(current) == 2
                        && !*current.streaming.lock().expect("stream flag lockable")
                        && *current.last_run.lock().expect("last run lockable") == last_run
                });
                if !unchanged {
                    return busy();
                }
            }
            // Prevent new lookups or restores from publishing until deletion
            // commits. A failed store operation leaves the runtime open.
            let exists = if store.indexed() {
                store.saved_identity(&session).map(|row| row.is_some())
            } else {
                store
                    .list_sessions(nxa_core::store::MAX_SESSIONS)
                    .map(|saved| saved.iter().any(|entry| entry.session == session))
            };
            let Ok(exists) = exists else {
                return error_response(503, "session store is unavailable");
            };
            if !exists {
                return error_response(404, "saved session was not found");
            }
            let owner = candidate
                .as_ref()
                .and_then(|s| {
                    s.runtime
                        .lock()
                        .expect("runtime lockable")
                        .session_store_handle()
                })
                .unwrap_or(store);
            if let Err(error) = owner.delete_session(&session) {
                if error.retry() == nxa_core::RetryGuidance::RetryAfterBackoff {
                    return busy();
                }
                return error_response(503, "session deletion could not be confirmed");
            }
            sessions.remove(id);
            if let Some(bindings) = self
                .session_projects
                .lock()
                .expect("session projects lockable")
                .as_mut()
                && bindings.entries.remove(id).is_some()
                && bindings.save(&bindings.entries).is_err()
            {
                eprintln!("nxa-server: could not clean up deleted session project");
            }
        }
        if let Some(run) = last_run {
            self.record_model_use(run.as_str());
        }
        json_response(200, body_json(serde_json::json!({ "reply": "deleted" })))
    }
}
