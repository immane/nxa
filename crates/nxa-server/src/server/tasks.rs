use super::*;

impl Server {
    /// Resolves a live session without refreshing its idle activity stamp.
    /// Task views are observational: polling them must not keep an idle
    /// session alive or bypass its revocation checks.
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    pub(super) fn task_session(&self, token: &str) -> Result<Arc<Session>, Response> {
        let session = self
            .sessions
            .lock()
            .expect("sessions lockable")
            .get(token)
            .cloned()
            .ok_or_else(|| error_response(404, "unknown session"))?;
        if session.extension_owner.is_some() || session.commands.is_none() {
            return Err(error_response(
                403,
                "task views are unavailable for this session",
            ));
        }
        if !session
            .commands
            .as_ref()
            .is_some_and(nxa_tools::SessionTasks::authorized)
        {
            return Err(error_response(
                409,
                "command session is no longer available",
            ));
        }
        Ok(session)
    }
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    pub(super) fn list_tasks(&self, token: &str) -> Response {
        let entry = match self.task_session(token) {
            Ok(entry) => entry,
            Err(response) => return response,
        };
        let commands = entry
            .commands
            .as_ref()
            .expect("eligible task session owns commands");
        match commands.inspect("list", None, None, 0) {
            Ok(tasks) => json_response(200, body_json(serde_json::json!({ "tasks": tasks }))),
            Err(message) => task_error_response(message),
        }
    }
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    pub(super) fn task_output(&self, token: &str, task: &str, request: &Request) -> Response {
        let entry = match self.task_session(token) {
            Ok(entry) => entry,
            Err(response) => return response,
        };
        let stream = request.query("stream").unwrap_or("stdout");
        let offset = match request.query("offset") {
            None => 0,
            Some(value) => match value.parse::<u64>() {
                Ok(offset) => offset,
                Err(_) => {
                    return error_response(400, "invalid output offset");
                }
            },
        };
        let commands = entry
            .commands
            .as_ref()
            .expect("eligible task session owns commands");
        match commands.inspect("output", Some(task), Some(stream), offset) {
            Ok(page) => json_response(200, body_json(page)),
            Err(message) => task_error_response(message),
        }
    }
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    pub(super) fn stop_task(&self, token: &str, task: &str, body: &Value) -> Response {
        let entry = match self.task_session(token) {
            Ok(entry) => entry,
            Err(response) => return response,
        };
        if !body.as_object().is_some_and(|fields| fields.is_empty()) {
            return error_response(400, "task stop body must be an empty object");
        }
        let commands = entry
            .commands
            .as_ref()
            .expect("eligible task session owns commands");
        match commands.inspect("stop", Some(task), None, 0) {
            Ok(snapshot) => json_response(200, body_json(snapshot)),
            Err(message) => task_error_response(message),
        }
    }
}
