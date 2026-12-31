//! Experimental scoped extension HTTP/SSE adapter.
//!
//! Transport-neutral control, receipts, observation projection and protocol
//! helpers live in the `nxa-extensions` crate. This child module only binds
//! them to Server/Session ownership, runtime admission and the shared
//! single-reader SSE slot or the independently buffered projection.

use std::io::Write;
use std::net::TcpStream;
use std::sync::Arc;

use nxa_core::{CommandReply, GetSnapshotCommand, RequestId, RunId};
use nxa_extensions::observation::{PollOutcome, Projection, ProjectionHub, ProjectionOutcome};
use nxa_runtime::transport::OrderedEventConsumer;
use serde_json::Value;

use super::*;
mod receipts;
mod sessions;

// Keep stream resource bounds independent of history ownership retention.
const MAX_STREAM_RECORDS: usize = 32;

pub(super) type Owner = Box<dyn Fn(&str, Option<&str>) -> bool + Send + Sync>;

pub(super) fn owner(lease: nxa_extensions::control::SessionLease) -> Owner {
    Box::new(move |session, token| lease.owns(session, token))
}

pub(super) fn check_owner(owner: &Option<Owner>, session: &SessionId) -> Result<(), SessionError> {
    if owner
        .as_ref()
        .is_some_and(|live| !live(session.as_str(), None))
    {
        return Err(SessionError::new(403, "session authority withdrawn"));
    }
    Ok(())
}

/// Install the optional HTTP entry point and its authority together. The
/// standalone launcher never installs this adapter.
pub(super) trait Adapter: Send + Sync {
    fn route(
        &self,
        server: &Arc<Server>,
        request: &Request,
        stream: &mut TcpStream,
    ) -> Option<Response>;
    fn live(&self, scope: &ExtensionQueueScope) -> bool;
    fn correlate_queued_run(
        &self,
        scope: &nxa_extensions::control::OperationScope,
        operation_id: &str,
        run: &str,
    ) -> Result<(), nxa_extensions::control::ControlError>;
    fn prepare(
        &self,
        scope: &ExtensionQueueScope,
        runtime: Runtime,
        model: Option<&str>,
    ) -> Result<(Runtime, Option<Arc<IndependentProjection>>), Response>;
}

impl Adapter for Arc<nxa_extensions::control::ExtensionControl> {
    fn route(
        &self,
        server: &Arc<Server>,
        request: &Request,
        stream: &mut TcpStream,
    ) -> Option<Response> {
        if request.method == "GET"
            && nxa_extensions::protocol::events_target(request.route_path()).is_some()
        {
            server.extension_events_route(request, self, stream)
        } else {
            Some(server.extension_route(request, self))
        }
    }

    fn live(&self, scope: &ExtensionQueueScope) -> bool {
        self.authorize_session(
            &scope.token,
            &scope.installation,
            nxa_extensions::control::Operation::RunSubmit,
            &scope.session,
        )
        .is_ok()
    }

    fn correlate_queued_run(
        &self,
        scope: &nxa_extensions::control::OperationScope,
        operation_id: &str,
        run: &str,
    ) -> Result<(), nxa_extensions::control::ControlError> {
        nxa_extensions::control::ExtensionControl::correlate_queued_run(
            self.as_ref(),
            scope,
            operation_id,
            run,
        )
    }

    fn prepare(
        &self,
        scope: &ExtensionQueueScope,
        mut runtime: Runtime,
        model: Option<&str>,
    ) -> Result<(Runtime, Option<Arc<IndependentProjection>>), Response> {
        use nxa_extensions::control::Operation;
        let authorize = |operation| {
            self.authorize_session(&scope.token, &scope.installation, operation, &scope.session)
        };
        let grant = authorize(Operation::RunSubmit).map_err(extension_error)?;
        runtime = runtime.with_authority(move || grant.recheck().is_ok());
        if let Some(profile) = &scope.profile {
            if model != Some(profile.model()) {
                return Err(error_response(409, "profile model binding changed"));
            }
            runtime = runtime.constrained(nxa_runtime::runtime::RunConstraints {
                read_only: true,
                delegate: false,
                tools: profile.tools().clone(),
            });
        }
        // Attach before submission so even inline completion is observed.
        let projection = authorize(Operation::RunObserve).ok().map(|observer| {
            let lifecycle = authorize(Operation::RunLifecycle)
                .is_ok_and(|view| view.generation() == observer.generation());
            Arc::new(IndependentProjection::new(observer.generation(), lifecycle))
        });
        if let Some(sink) = projection.clone() {
            runtime = runtime.with_event_observer(move |event| sink.publish(event));
        }
        Ok((runtime, projection))
    }
}

/// A single bounded projection retained from admission, independent of
/// operator consumption. Never hold this lock across socket I/O or auth.
pub(super) struct IndependentProjection {
    epoch: u64,
    lifecycle: bool,
    state: Mutex<Option<(ProjectionHub, u64)>>,
    changed: std::sync::Condvar,
}

impl IndependentProjection {
    pub(super) fn new(epoch: u64, lifecycle: bool) -> Self {
        Self {
            epoch,
            lifecycle,
            state: Mutex::new(None),
            changed: std::sync::Condvar::new(),
        }
    }

    pub(super) fn publish(&self, event: &nxa_core::RunEvent) {
        let mut state = self.state.lock().expect("projection lockable");
        let (hub, _) = state.get_or_insert_with(|| {
            let project = if self.lifecycle {
                Projection::lifecycle
            } else {
                Projection::new
            };
            let mut hub = ProjectionHub::with_limits(
                project(self.epoch, event.session().as_str(), event.run().as_str()),
                1,
                nxa_extensions::observation::MAX_SUBSCRIBER_EVENTS,
                nxa_extensions::observation::MAX_SUBSCRIBER_BYTES,
            );
            let id = hub.subscribe().expect("fresh projection has capacity");
            (hub, id)
        });
        // Source loss closes the hub and becomes an explicit gap at poll.
        if !matches!(
            hub.publish(self.epoch, event),
            Ok(ProjectionOutcome::Filtered)
        ) {
            self.changed.notify_one();
        }
    }

    fn next(&self) -> PollOutcome {
        let mut state = self.state.lock().expect("projection lockable");
        let poll = |state: &mut Option<(ProjectionHub, u64)>| {
            state
                .as_mut()
                .map_or(PollOutcome::Empty, |(hub, id)| hub.poll(*id))
        };
        let outcome = poll(&mut state);
        if outcome != PollOutcome::Empty {
            return outcome;
        }
        let (mut state, _) = self
            .changed
            .wait_timeout(state, Duration::from_secs(1))
            .expect("projection lockable");
        poll(&mut state)
    }
}

impl Server {
    /// Experimental scoped SSE event projection. Uses the same single
    /// subscriber slot as legacy SSE so two readers can never consume each
    /// other's runtime channel. Events are allowlisted through `Projection`
    /// and delivered only while the grant and live session ownership hold.
    pub(super) fn extension_events_route(
        self: &Arc<Self>,
        request: &Request,
        control: &Arc<nxa_extensions::control::ExtensionControl>,
        stream: &mut TcpStream,
    ) -> Option<Response> {
        if request.header("authorization").is_some() {
            return Some(extension_error(
                nxa_extensions::control::ControlError::Forbidden,
            ));
        }
        if request.path.contains('?') {
            return Some(error_response(400, "invalid extension request"));
        }
        let (Some(grant), Some(installation)) = (
            request.header("x-nxa-grant"),
            request.header("x-nxa-installation"),
        ) else {
            return Some(extension_error(
                nxa_extensions::control::ControlError::Unauthorized,
            ));
        };
        let Some((session, run)) = nxa_extensions::protocol::events_target(request.route_path())
        else {
            return Some(error_response(404, "unknown route"));
        };
        let scoped = match control.authorize_session(
            grant,
            installation,
            nxa_extensions::control::Operation::RunObserve,
            session,
        ) {
            Ok(scoped) => scoped,
            Err(error) => return Some(extension_error(error)),
        };
        let run = match RunId::new(run) {
            Ok(run) => run,
            Err(_) => return Some(error_response(400, "run id is invalid")),
        };
        let Some(entry) = self.session(session) else {
            return Some(extension_error(
                nxa_extensions::control::ControlError::Forbidden,
            ));
        };
        if !Self::extension_owned(&entry, grant)
            || !Self::extension_run_owned(&entry, &run, grant, installation, session)
        {
            return Some(extension_error(
                nxa_extensions::control::ControlError::Forbidden,
            ));
        }
        let admission = entry.inbox.lock().expect("inbox lockable");
        let admitted = admission.stream_pending(&run);
        let request_id = entry.request_id();
        let runtime = entry.runtime.lock().expect("runtime lockable");
        let (reply, _) = self
            .handle
            .block_on(runtime.get_snapshot(GetSnapshotCommand {
                request: request_id,
                run: run.clone(),
            }));
        if reply.reply() != CommandReply::Accepted
            && !admitted
            && !Self::has_retained_event(&entry, &run)
        {
            return Some(error_response(404, "unknown run"));
        }
        drop(runtime);
        if let Some(mode) = request.header("x-nxa-observation") {
            if mode != "independent-v1" {
                return Some(error_response(400, "unsupported observation mode"));
            }
            let authorized = || {
                scoped.recheck().is_ok()
                    && Self::extension_owned(&entry, grant)
                    && Self::extension_run_owned(&entry, &run, grant, installation, session)
                    && self
                        .session(session)
                        .is_some_and(|live| Arc::ptr_eq(&live, &entry))
            };
            drop(admission);
            if !authorized() {
                return Some(extension_error(
                    nxa_extensions::control::ControlError::Forbidden,
                ));
            }
            let projection = {
                let mut retained = entry.projections.lock().expect("projections lockable");
                let Some(index) = retained.iter().position(|(id, projection)| {
                    id == &run && projection.epoch == scoped.generation()
                }) else {
                    return Some(error_response(
                        409,
                        "projection unavailable; recover with snapshot",
                    ));
                };
                retained.remove(index).expect("matched projection").1
            };
            let lifecycle = if projection.lifecycle {
                match control.authorize_session(
                    grant,
                    installation,
                    nxa_extensions::control::Operation::RunLifecycle,
                    session,
                ) {
                    Ok(view) if view.generation() == projection.epoch => Some(view),
                    _ => {
                        return Some(extension_error(
                            nxa_extensions::control::ControlError::Forbidden,
                        ));
                    }
                }
            } else {
                None
            };
            let can_deliver =
                || authorized() && lifecycle.as_ref().is_none_or(|view| view.recheck().is_ok());
            if !can_deliver() || http::write_sse_headers(stream).is_err() {
                return None;
            }
            loop {
                let next = projection.next();
                if !can_deliver() {
                    break;
                }
                let (line, done) = match next {
                    PollOutcome::Next(event) => {
                        (format!("data: {}\n\n", event.to_json()), event.terminal)
                    }
                    PollOutcome::Empty => (": idle\n\n".to_owned(), false),
                    PollOutcome::Gap(_) | PollOutcome::Unknown => (
                        ": projection gap; reconnect with snapshot\n\n".to_owned(),
                        true,
                    ),
                };
                if stream.write_all(line.as_bytes()).is_err() || done {
                    break;
                }
            }
            return None;
        }
        {
            let mut streaming = entry.streaming.lock().expect("stream flag lockable");
            if *streaming {
                return Some(error_response(409, "event stream already attached"));
            }
            let pending = entry.pending.lock().expect("pending lockable");
            if pending.runnable_drain().is_some()
                || pending.deferred_drains.len() >= MAX_STREAM_RECORDS
                || (!pending.can_receive_more() && !pending.has_run(&run))
            {
                return Some(error_response(409, "event drain pending"));
            }
            *streaming = true;
        }
        let mut _subscriber = SubscriberGuard::new(&entry.streaming);
        drop(admission);
        if let Err(error) = scoped.recheck() {
            return Some(extension_error(error));
        }
        if !Self::extension_owned(&entry, grant)
            || !Self::extension_run_owned(&entry, &run, grant, installation, session)
        {
            return Some(extension_error(
                nxa_extensions::control::ControlError::Forbidden,
            ));
        }
        let legacy_retained = entry
            .delivery
            .lock()
            .expect("delivery lockable")
            .iter()
            .any(|state| state.ordering.active_run() == Some(&run));
        if legacy_retained {
            return Some(error_response(
                409,
                "legacy event stream state is retained for this run",
            ));
        }
        if entry
            .scoped_observed
            .lock()
            .expect("scoped observed lockable")
            .contains(&run)
        {
            return Some(error_response(
                409,
                "events for this run were already consumed",
            ));
        }
        if http::write_sse_headers(stream).is_err() {
            return None;
        }
        {
            let mut observed = entry
                .scoped_observed
                .lock()
                .expect("scoped observed lockable");
            let pending = entry.pending.lock().expect("pending lockable");
            while observed.len() >= MAX_STREAM_RECORDS {
                let index = observed
                    .iter()
                    .position(|id| !pending.deferred_drains.contains(id))
                    .expect("admission reserved a scoped observation slot");
                observed.remove(index);
            }
            observed.push_back(run.clone());
        }
        let epoch = scoped.generation();
        let mut ordered = OrderedEventConsumer::new(8);
        ordered.adopt(&run);
        let mut projection = Projection::new(epoch, session, run.as_str());
        let mut terminal_consumed = false;
        let mut delivered_terminal = false;
        {
            let mut data = entry.data.lock().expect("data channel lockable");
            let mut control = entry.control.lock().expect("control channel lockable");
            'stream: loop {
                if scoped.recheck().is_err()
                    || !Self::extension_owned(&entry, grant)
                    || !Self::extension_run_owned(&entry, &run, grant, installation, session)
                    || !self
                        .session(session)
                        .is_some_and(|current| Arc::ptr_eq(&current, &entry))
                {
                    let _ = write!(stream, ": access ended\n\n");
                    let _ = stream.flush();
                    break 'stream;
                }
                let pending_event = {
                    let mut pending = entry.pending.lock().expect("pending lockable");
                    pending.pop_run(&run)
                };
                let event = match pending_event {
                    Some(event) => event,
                    None => {
                        if !entry
                            .pending
                            .lock()
                            .expect("pending lockable")
                            .can_receive_more()
                        {
                            let _ = write!(
                                stream,
                                ": bounded event backlog; reconnect with snapshot\n\n"
                            );
                            let _ = stream.flush();
                            break 'stream;
                        }
                        let next = self.handle.block_on(async {
                            tokio::time::timeout(SSE_IDLE, async {
                                tokio::select! {
                                    event = data.recv() => event,
                                    event = control.recv() => event,
                                }
                            })
                            .await
                        });
                        match next {
                            Ok(Some(event)) => event,
                            Ok(None) => {
                                let _ = write!(stream, ": stream ended\n\n");
                                let _ = stream.flush();
                                break 'stream;
                            }
                            Err(_) => {
                                if scoped.recheck().is_err() {
                                    break 'stream;
                                }
                                if write!(stream, ": ping\n\n").is_err() || stream.flush().is_err()
                                {
                                    break 'stream;
                                }
                                continue;
                            }
                        }
                    }
                };
                if event.run() != &run {
                    let mut pending = entry.pending.lock().expect("pending lockable");
                    if !pending.push(event) {
                        let _ = write!(
                            stream,
                            ": bounded event backlog; reconnect with snapshot\n\n"
                        );
                        let _ = stream.flush();
                        break 'stream;
                    }
                    continue;
                }
                if event.is_terminal() {
                    terminal_consumed = true;
                    #[cfg(test)]
                    if let Some(gate) = &self.extension_after_terminal_consumed {
                        gate();
                    }
                }
                let ready = match ordered.push(event) {
                    Ok(ready) => ready,
                    Err(_) => {
                        let _ = write!(
                            stream,
                            ": bounded event reorder; reconnect with snapshot\n\n"
                        );
                        let _ = stream.flush();
                        break 'stream;
                    }
                };
                for event in ready {
                    match projection.project(epoch, &event) {
                        Ok(ProjectionOutcome::Filtered) | Ok(ProjectionOutcome::Duplicate) => {}
                        Ok(ProjectionOutcome::Emitted(projected)) => {
                            if scoped.recheck().is_err()
                                || !Self::extension_owned(&entry, grant)
                                || !Self::extension_run_owned(
                                    &entry,
                                    &run,
                                    grant,
                                    installation,
                                    session,
                                )
                            {
                                let _ = write!(stream, ": access ended\n\n");
                                let _ = stream.flush();
                                break 'stream;
                            }
                            if projected.terminal {
                                self.record_model_use(run.as_str());
                            }
                            let Ok(encoded) = serde_json::to_string(&projected.to_json()) else {
                                let _ = write!(stream, ": projection encoding failed\n\n");
                                let _ = stream.flush();
                                break 'stream;
                            };
                            if write!(stream, "data: {encoded}\n\n").is_err()
                                || stream.flush().is_err()
                            {
                                break 'stream;
                            }
                            if projected.terminal {
                                delivered_terminal = true;
                                break 'stream;
                            }
                        }
                        Err(_) => {
                            let _ = write!(stream, ": projection gap; reconnect with snapshot\n\n");
                            let _ = stream.flush();
                            break 'stream;
                        }
                    }
                }
            }
        }
        // Once the runtime terminal leaves the channel it cannot be replayed,
        // even if stream failover, revocation or write failure interrupts its
        // delivery. Mark the receipt done in both cases.
        if terminal_consumed || delivered_terminal {
            Self::mark_scoped_stream_done(&entry, &run);
        }
        if !terminal_consumed {
            if self.handoff_scoped_drain(&entry, run.clone(), &mut _subscriber) {
                return None;
            }
            // Thread creation failed: finish draining on this connection
            // before releasing the exclusive subscriber slot.
            self.drain_scoped_run(&entry, &run);
        }
        // Releasing the stream slot may allow a queued follow-up to start;
        // mirror the legacy event route's drain after any stream ends.
        drop(_subscriber);
        self.drain_ready_inbox(&entry);
        None
    }

    /// Transfer an interrupted scoped stream to a background drainer that
    /// consumes the runtime's remaining events without exposing them. It
    /// keeps the exclusive subscriber slot until the terminal is consumed
    /// or backpressure requires another reader to free retained space.
    fn handoff_scoped_drain(
        self: &Arc<Self>,
        entry: &Arc<Session>,
        run: RunId,
        subscriber: &mut SubscriberGuard<'_>,
    ) -> bool {
        let server = Arc::clone(self);
        let session = Arc::clone(entry);
        let spawned = std::thread::Builder::new()
            .name("nxa-scoped-drain".to_owned())
            .spawn(move || {
                let guard = ScopedDrainGuard {
                    server: Arc::clone(&server),
                    entry: Arc::clone(&session),
                };
                server.drain_scoped_run(&session, &run);
                drop(guard);
            });
        if spawned.is_ok() {
            subscriber.hand_off();
            true
        } else {
            false
        }
    }

    /// Claim the single reader slot before taking a deferred run. A full
    /// backlog must leave the slot free for the reader that can relieve it.
    /// Returns true while a reader or deferred drain takes priority over the inbox.
    pub(super) fn resume_scoped_drain(self: &Arc<Self>, entry: &Arc<Session>) -> bool {
        loop {
            let run = {
                let mut streaming = entry.streaming.lock().expect("stream flag lockable");
                if *streaming {
                    return true;
                }
                let mut pending = entry.pending.lock().expect("pending lockable");
                let Some(index) = pending.runnable_drain() else {
                    return !pending.deferred_drains.is_empty();
                };
                *streaming = true;
                pending
                    .deferred_drains
                    .remove(index)
                    .expect("runnable drain")
            };
            let mut subscriber = SubscriberGuard::new(&entry.streaming);
            if self.handoff_scoped_drain(entry, run.clone(), &mut subscriber) {
                return true;
            }
            self.drain_scoped_run(entry, &run);
        }
    }

    /// Discard remaining events for a disconnected scoped run until its
    /// terminal leaves the runtime transport. Preserves unrelated events in
    /// the session's bounded pending store; a full store stops the drain
    /// before another channel event could be consumed and dropped.
    fn drain_scoped_run(&self, entry: &Arc<Session>, run: &RunId) {
        let mut data = entry.data.lock().expect("data channel lockable");
        let mut control = entry.control.lock().expect("control channel lockable");
        loop {
            let mut pending = entry.pending.lock().expect("pending lockable");
            if let Some(event) = pending.pop_run(run) {
                if event.is_terminal() {
                    drop(pending);
                    Self::mark_scoped_stream_done(entry, run);
                    break;
                }
                continue;
            }
            if !pending.can_receive_more() {
                pending.deferred_drains.push_back(run.clone());
                break;
            }
            drop(pending);
            let next = self.handle.block_on(async {
                tokio::select! {
                    event = data.recv() => event,
                    event = control.recv() => event,
                }
            });
            let Some(event) = next else {
                break;
            };
            if event.run() != run {
                let mut pending = entry.pending.lock().expect("pending lockable");
                if !pending.push(event) {
                    pending.deferred_drains.push_back(run.clone());
                    break;
                }
                continue;
            }
            if event.is_terminal() {
                Self::mark_scoped_stream_done(entry, run);
                break;
            }
        }
    }

    fn mark_scoped_stream_done(entry: &Session, run: &RunId) {
        entry.inbox.lock().expect("inbox lockable").stream_done(run);
    }

    /// Experimental scoped extension routes. Only reachable when a trusted
    /// host installed an `ExtensionControl`; the binary never does so.
    pub(super) fn extension_route(
        self: &Arc<Self>,
        request: &Request,
        control: &Arc<nxa_extensions::control::ExtensionControl>,
    ) -> Response {
        if request.header("authorization").is_some() {
            return extension_error(nxa_extensions::control::ControlError::Forbidden);
        }
        if request.method == "POST" && request.path.contains('?') {
            return error_response(400, "invalid extension request");
        }
        let (Some(grant), Some(installation)) = (
            request.header("x-nxa-grant"),
            request.header("x-nxa-installation"),
        ) else {
            return extension_error(nxa_extensions::control::ControlError::Unauthorized);
        };
        let segments: Vec<&str> = request.route_path().split('/').collect();
        match (request.method.as_str(), segments.as_slice()) {
            ("GET", ["", "extensions", "v1", "sessions"]) => {
                self.extension_sessions(control, request, grant, installation, None)
            }
            ("GET", ["", "extensions", "v1", "sessions", session]) => {
                self.extension_sessions(control, request, grant, installation, Some(session))
            }
            (
                "GET",
                [
                    "",
                    "extensions",
                    "v1",
                    "sessions",
                    session,
                    "history",
                    after,
                ],
            ) => self.extension_history(control, request, grant, installation, session, after),
            ("POST", ["", "extensions", "v1", "sessions", session, "close"]) => {
                self.extension_close(control, request, grant, installation, session)
            }
            (
                "GET",
                [
                    "",
                    "extensions",
                    "v1",
                    "sessions",
                    session,
                    "receipts",
                    generation,
                    operation,
                ],
            ) if !session.is_empty() && !generation.is_empty() && !operation.is_empty() => {
                if request.path.contains('?') {
                    return error_response(400, "invalid extension request");
                }
                self.extension_receipt(control, grant, installation, session, generation, operation)
            }
            ("GET", ["", "extensions", "v1", "capabilities"]) => {
                if request.path.contains('?') {
                    return error_response(400, "invalid extension request");
                }
                match control.discover(grant, installation) {
                    Ok(view) => {
                        let mut capabilities = serde_json::json!({
                            "protocol": { "min": 1, "max": 1 },
                            "features": view.operations,
                            "models": view.models,
                            "read_only": view.read_only,
                            "limits": {
                                "max_sessions": view.max_sessions,
                                "max_runs": view.max_runs,
                                "accepted_runs": view.accepted_runs,
                            },
                            "epoch": view.generation,
                        });
                        if let Some(mode) = request.header("x-nxa-observation") {
                            if mode != "independent-v1" {
                                return error_response(400, "unsupported observation mode");
                            }
                            capabilities["independent_observation"] =
                                Value::Bool(view.operations.contains(&"run.observe"));
                        }
                        json_response(200, body_json(capabilities))
                    }
                    Err(error) => extension_error(error),
                }
            }
            ("POST", ["", "extensions", "v1", "sessions"]) => {
                let view = match control.authorize(
                    grant,
                    installation,
                    nxa_extensions::control::Operation::SessionCreate,
                ) {
                    Ok(view) => view,
                    Err(error) => return extension_error(error),
                };
                let body = match extension_json_body(request) {
                    Some(body)
                        if body
                            .keys()
                            .all(|key| matches!(key.as_str(), "provider" | "model")) =>
                    {
                        body
                    }
                    _ => return error_response(400, "invalid extension request"),
                };
                let provider = body.get("provider").and_then(Value::as_str);
                let model = body.get("model").and_then(Value::as_str);
                let (Some(provider), Some(model)) = (provider, model) else {
                    return error_response(400, "invalid extension request");
                };
                if !view.models.iter().any(|allowed| allowed == model) {
                    return extension_error(nxa_extensions::control::ControlError::Forbidden);
                }
                let normalized = match nxa_extensions::control::normalized_request(
                    nxa_extensions::control::Operation::SessionCreate,
                    &[],
                    &[("provider", provider), ("model", model)],
                ) {
                    Ok(normalized) => normalized,
                    Err(error) => return extension_error(error),
                };
                let project = view.project.clone();
                // Reserve the new session identity before the durable pending
                // record so a crash can correlate the target session ID.
                let (token, session) = match new_session_identity() {
                    Ok(identity) => identity,
                    Err(_) => {
                        return error_response(503, "session unavailable");
                    }
                };
                let correlation = nxa_extensions::control::OperationCorrelation {
                    session: Some(token.clone()),
                    run: None,
                };
                self.extension_with_receipt(
                    control,
                    grant,
                    installation,
                    nxa_extensions::control::Operation::SessionCreate,
                    request,
                    &normalized,
                    correlation,
                    || {
                        let lease = match control.lease_session(
                            grant,
                            installation,
                            nxa_extensions::control::Operation::SessionCreate,
                            &token,
                        ) {
                            Ok(lease) => lease,
                            Err(error) => return extension_error(error),
                        };
                        match self.build_session(
                            session,
                            Some(provider),
                            Some(model),
                            Some(&project),
                            false,
                            false,
                            Some(owner(lease)),
                            false,
                        ) {
                            Ok(_) => json_response(
                                201,
                                body_json(serde_json::json!({
                                    "session": token,
                                    "execution": self.execution_report(),
                                })),
                            ),
                            Err(_) => error_response(400, "session could not be created"),
                        }
                    },
                )
            }
            ("POST", ["", "extensions", "v1", "sessions", session, "runs"])
                if !session.is_empty() =>
            {
                let body = match extension_json_body(request) {
                    Some(body) => body,
                    None => {
                        return error_response(400, "invalid extension request");
                    }
                };
                let mode = match body.get("delivery") {
                    None => 0u8,
                    Some(Value::String(delivery)) if delivery == "queue" => 1,
                    Some(Value::String(delivery)) if delivery == "steer" => 2,
                    Some(_) => {
                        return error_response(400, "invalid extension request");
                    }
                };
                let allowed: &[&str] = match mode {
                    0 => &["input", "profile"],
                    1 => &["delivery", "input", "profile", "submission_id"],
                    _ => &["delivery", "input", "profile", "run", "submission_id"],
                };
                if !body.keys().all(|key| allowed.contains(&key.as_str())) {
                    return error_response(400, "invalid extension request");
                }
                let Some(input) = body.get("input").and_then(Value::as_str) else {
                    return error_response(400, "invalid extension request");
                };
                let profile = match body.get("profile") {
                    None => "extension",
                    Some(Value::String(profile)) => profile.as_str(),
                    _ => return error_response(400, "invalid extension request"),
                };
                let submission_id = match mode {
                    0 => None,
                    _ => {
                        let Some(id) = body
                            .get("submission_id")
                            .and_then(Value::as_str)
                            .and_then(|id| RequestId::new(id).ok())
                        else {
                            return error_response(400, "invalid extension request");
                        };
                        Some(id)
                    }
                };
                let steer_run = match mode {
                    2 => {
                        let Some(run) = body
                            .get("run")
                            .and_then(Value::as_str)
                            .and_then(|run| RunId::new(run).ok())
                        else {
                            return error_response(400, "invalid extension request");
                        };
                        Some(run)
                    }
                    _ => None,
                };
                let operation = match mode {
                    0 => nxa_extensions::control::Operation::RunSubmit,
                    1 => nxa_extensions::control::Operation::QueueAdd,
                    _ => nxa_extensions::control::Operation::RunSteer,
                };
                let scoped =
                    match control.authorize_session(grant, installation, operation, session) {
                        Ok(scoped) => scoped,
                        Err(error) => return extension_error(error),
                    };
                // Submit and queue admission both consume run quota under the
                // existing submit right; a grant with only `queue.add` fails
                // closed and steering never spends a second run slot.
                let submit_scoped = if mode == 0 || mode == 1 {
                    match control.authorize_session(
                        grant,
                        installation,
                        nxa_extensions::control::Operation::RunSubmit,
                        session,
                    ) {
                        Ok(scoped) => Some(scoped),
                        Err(error) => return extension_error(error),
                    }
                } else {
                    None
                };
                let normalized = match mode {
                    0 => nxa_extensions::control::normalized_request(
                        nxa_extensions::control::Operation::RunSubmit,
                        &[session],
                        &[("input", input), ("profile", profile)],
                    ),
                    1 => nxa_extensions::control::normalized_request(
                        nxa_extensions::control::Operation::QueueAdd,
                        &[session],
                        &[
                            ("input", input),
                            ("profile", profile),
                            (
                                "submission_id",
                                submission_id.as_ref().map_or("", RequestId::as_str),
                            ),
                        ],
                    ),
                    _ => nxa_extensions::control::normalized_request(
                        nxa_extensions::control::Operation::RunSteer,
                        &[session, steer_run.as_ref().map_or("", RunId::as_str)],
                        &[
                            ("input", input),
                            ("profile", profile),
                            (
                                "submission_id",
                                submission_id.as_ref().map_or("", RequestId::as_str),
                            ),
                        ],
                    ),
                };
                let normalized = match normalized {
                    Ok(normalized) => normalized,
                    Err(error) => return extension_error(error),
                };
                let correlation = nxa_extensions::control::OperationCorrelation {
                    session: Some((*session).to_owned()),
                    run: steer_run.as_ref().map(|run| run.as_str().to_owned()),
                };
                // Replay and new dispatch both require the live target session
                // instance, not merely a grant entry naming a reclaimed ID.
                let Some(entry) = self.session(session) else {
                    return extension_error(nxa_extensions::control::ControlError::Forbidden);
                };
                if !Self::extension_owned(&entry, grant) {
                    return extension_error(nxa_extensions::control::ControlError::Forbidden);
                }
                let view = match control.authorize(grant, installation, operation) {
                    Ok(view) => view,
                    Err(error) => return extension_error(error),
                };
                let resolved = if let Some(resolve) = &self.profile_resolver {
                    let Some(model) = entry.model.as_deref() else {
                        return extension_error(nxa_extensions::control::ControlError::Forbidden);
                    };
                    let Some(resolved) = resolve(&view, profile, model).filter(|value| {
                        value.identity().as_str() == profile
                            && value.model() == model
                            && view.models.iter().any(|allowed| allowed == model)
                    }) else {
                        return extension_error(nxa_extensions::control::ControlError::Forbidden);
                    };
                    Some(resolved)
                } else {
                    None
                };
                let operation_id = (mode == 1)
                    .then(|| request.header("x-nxa-operation").map(str::to_owned))
                    .flatten();
                if mode == 1
                    && let Some(id) = submission_id.as_ref()
                    && let Some(operation_id) = operation_id.as_deref()
                    && entry
                        .inbox
                        .lock()
                        .expect("inbox lockable")
                        .waiting
                        .iter()
                        .any(|waiting| {
                            &waiting.id == id
                                && waiting
                                    .extension_scope
                                    .as_ref()
                                    .and_then(|scope| scope.operation_id.as_deref())
                                    .is_some_and(|existing| existing != operation_id)
                        })
                {
                    return error_response(
                        409,
                        "submission identity conflicts with queued operation",
                    );
                }
                let queue_scope = Some(ExtensionQueueScope {
                    token: grant.to_owned(),
                    installation: installation.to_owned(),
                    session: (*session).to_owned(),
                    profile: resolved,
                    operation_scope: nxa_extensions::control::OperationScope {
                        principal: view.principal.clone(),
                        installation: installation.to_owned(),
                        generation: view.generation,
                    },
                    operation_id,
                });
                if let Some(run) = &steer_run
                    && !Self::extension_run_owned(&entry, run, grant, installation, session)
                {
                    return extension_error(nxa_extensions::control::ControlError::Forbidden);
                }
                self.extension_with_receipt(
                    control,
                    grant,
                    installation,
                    operation,
                    request,
                    &normalized,
                    correlation,
                    || {
                        if let Err(error) = scoped.recheck() {
                            return extension_error(error);
                        }
                        if let Some(submit_scoped) = &submit_scoped
                            && let Err(error) = submit_scoped.recheck()
                        {
                            return extension_error(error);
                        }
                        let Some(current) = self.session(session) else {
                            return extension_error(
                                nxa_extensions::control::ControlError::Forbidden,
                            );
                        };
                        if !Arc::ptr_eq(&entry, &current) || !Self::extension_owned(&current, grant)
                        {
                            return extension_error(
                                nxa_extensions::control::ControlError::Forbidden,
                            );
                        }
                        if let Some(run) = &steer_run
                            && !Self::extension_run_owned(
                                &current,
                                run,
                                grant,
                                installation,
                                session,
                            )
                        {
                            return extension_error(
                                nxa_extensions::control::ControlError::Forbidden,
                            );
                        }
                        let safe = match mode {
                            0 => serde_json::json!({
                                "input": input,
                                "profile": profile,
                                "mode": "read_only",
                            }),
                            1 => serde_json::json!({
                                "input": input,
                                "profile": profile,
                                "mode": "read_only",
                                "delivery": "queue",
                                "submission_id": submission_id
                                    .as_ref()
                                    .map_or("", RequestId::as_str),
                            }),
                            _ => serde_json::json!({
                                "input": input,
                                "profile": profile,
                                "delivery": "steer",
                                "submission_id": submission_id
                                    .as_ref()
                                    .map_or("", RequestId::as_str),
                                "run": steer_run.as_ref().map_or("", RunId::as_str),
                            }),
                        };
                        let mut reservation = None;
                        let mut accepted_new = false;
                        let response = self
                            .submit_run_scoped(
                                &entry,
                                &safe,
                                queue_scope,
                                || {
                                    if let Some(submit_scoped) = &submit_scoped {
                                        let mut admitted = control
                                            .reserve_run(submit_scoped)
                                            .map_err(extension_error)?;
                                        // Charge quota before dispatch. No run
                                        // or inbox slot exists at this point.
                                        admitted.admit().map_err(extension_error)?;
                                        reservation = Some(admitted);
                                    }
                                    #[cfg(test)]
                                    if let Some(gate) = &self.extension_before_dispatch {
                                        gate();
                                    }
                                    // Called with the inbox locked, including
                                    // queue and steer paths that skip launch.
                                    scoped.recheck().map_err(extension_error)
                                },
                                &mut accepted_new,
                            )
                            .unwrap_or_else(|| error_response(400, "run was refused"));
                        if let Some(reservation) = reservation
                            && !accepted_new
                        {
                            // Retained Replay responses and refused requests
                            // did not mint a run or queue slot; refund them.
                            reservation.rollback();
                        }
                        response
                    },
                )
            }
            ("POST", ["", "extensions", "v1", "sessions", session, "restore"])
                if !session.is_empty() =>
            {
                let view = match control.authorize(
                    grant,
                    installation,
                    nxa_extensions::control::Operation::SessionRestore,
                ) {
                    Ok(view) => view,
                    Err(error) => return extension_error(error),
                };
                let body = match extension_json_body(request) {
                    Some(body)
                        if body
                            .keys()
                            .all(|key| matches!(key.as_str(), "provider" | "model")) =>
                    {
                        body
                    }
                    _ => return error_response(400, "invalid extension request"),
                };
                let provider = body.get("provider").and_then(Value::as_str);
                let model = body.get("model").and_then(Value::as_str);
                let (Some(provider), Some(model)) = (provider, model) else {
                    return error_response(400, "invalid extension request");
                };
                if !view.models.iter().any(|allowed| allowed == model) {
                    return extension_error(nxa_extensions::control::ControlError::Forbidden);
                }
                let session_id = match SessionId::new(*session) {
                    Ok(id) => id,
                    Err(_) => {
                        return extension_error(nxa_extensions::control::ControlError::Forbidden);
                    }
                };
                // Gate before reading saved identity metadata so a denial is
                // indistinguishable from any other refused restore.
                if self.lifecycle.as_ref().is_some_and(|lifecycle| {
                    lifecycle.check(&self.handle, &session_id, true).is_err()
                }) {
                    return extension_error(nxa_extensions::control::ControlError::Forbidden);
                }
                // Explicit restore is closed to a saved session already bound
                // to the grant's project; missing bindings fail closed.
                let bound = if let Some(store) = self.session_store.as_ref().filter(|s| s.indexed())
                {
                    match store.saved_identity(&session_id) {
                        Ok(row) => row.map(|(project, _, _)| project),
                        Err(_) => return error_response(503, "session index is unavailable"),
                    }
                } else {
                    self.session_projects
                        .lock()
                        .expect("session projects lockable")
                        .as_ref()
                        .and_then(|bindings| bindings.entries.get(*session).cloned())
                        .flatten()
                };
                if bound.as_deref() != Some(view.project.as_str()) {
                    return extension_error(nxa_extensions::control::ControlError::Forbidden);
                }
                let normalized = match nxa_extensions::control::normalized_request(
                    nxa_extensions::control::Operation::SessionRestore,
                    &[session],
                    &[("provider", provider), ("model", model)],
                ) {
                    Ok(normalized) => normalized,
                    Err(error) => return extension_error(error),
                };
                let correlation = nxa_extensions::control::OperationCorrelation {
                    session: Some((*session).to_owned()),
                    run: None,
                };
                self.extension_with_receipt(
                    control,
                    grant,
                    installation,
                    nxa_extensions::control::Operation::SessionRestore,
                    request,
                    &normalized,
                    correlation,
                    || {
                        if let Err(error) = control.authorize(
                            grant,
                            installation,
                            nxa_extensions::control::Operation::SessionRestore,
                        ) {
                            return extension_error(error);
                        }
                        let lease = match control.lease_session(
                            grant,
                            installation,
                            nxa_extensions::control::Operation::SessionRestore,
                            session,
                        ) {
                            Ok(lease) => lease,
                            Err(error) => return extension_error(error),
                        };
                        match self.restore_session_owned(
                            session,
                            Some(provider),
                            Some(model),
                            Some(&view.project),
                            false,
                            Some(owner(lease)),
                            true,
                        ) {
                            Ok(_) => json_response(
                                200,
                                body_json(serde_json::json!({
                                    "session": session,
                                    "restored": true,
                                    "execution": self.execution_report(),
                                })),
                            ),
                            Err(error) => error_response(error.status(), error.message()),
                        }
                    },
                )
            }
            (
                "POST",
                [
                    "",
                    "extensions",
                    "v1",
                    "sessions",
                    session,
                    "runs",
                    run,
                    "cancel",
                ],
            ) if !session.is_empty() && !run.is_empty() => {
                let scoped = match control.authorize_session(
                    grant,
                    installation,
                    nxa_extensions::control::Operation::RunCancel,
                    session,
                ) {
                    Ok(scoped) => scoped,
                    Err(error) => return extension_error(error),
                };
                let normalized = match nxa_extensions::control::normalized_request(
                    nxa_extensions::control::Operation::RunCancel,
                    &[session, run],
                    &[],
                ) {
                    Ok(normalized) => normalized,
                    Err(error) => return extension_error(error),
                };
                let valid_body =
                    matches!(extension_json_body(request), Some(body) if body.is_empty());
                if !valid_body {
                    return error_response(400, "invalid extension request");
                }
                let correlation = nxa_extensions::control::OperationCorrelation {
                    session: Some((*session).to_owned()),
                    run: Some((*run).to_owned()),
                };
                let run = match RunId::new(*run) {
                    Ok(run) => run,
                    Err(_) => {
                        return error_response(400, "run id is invalid");
                    }
                };
                let Some(entry) = self.session(session) else {
                    return extension_error(nxa_extensions::control::ControlError::Forbidden);
                };
                if !Self::extension_owned(&entry, grant) {
                    return extension_error(nxa_extensions::control::ControlError::Forbidden);
                }
                if !Self::extension_run_owned(&entry, &run, grant, installation, session) {
                    return extension_error(nxa_extensions::control::ControlError::Forbidden);
                }
                self.extension_with_receipt(
                    control,
                    grant,
                    installation,
                    nxa_extensions::control::Operation::RunCancel,
                    request,
                    &normalized,
                    correlation,
                    || {
                        if let Err(error) = scoped.recheck() {
                            return extension_error(error);
                        }
                        let Some(current) = self.session(session) else {
                            return extension_error(
                                nxa_extensions::control::ControlError::Forbidden,
                            );
                        };
                        if !Arc::ptr_eq(&entry, &current)
                            || !Self::extension_owned(&current, grant)
                            || !Self::extension_run_owned(
                                &current,
                                &run,
                                grant,
                                installation,
                                session,
                            )
                        {
                            return extension_error(
                                nxa_extensions::control::ControlError::Forbidden,
                            );
                        }
                        self.cancel(&current, run.as_str())
                            .unwrap_or_else(|| error_response(400, "run was refused"))
                    },
                )
            }
            ("GET", ["", "extensions", "v1", "sessions", session, "snapshot"])
                if !session.is_empty() =>
            {
                match control.authorize_session(
                    grant,
                    installation,
                    nxa_extensions::control::Operation::RunSnapshot,
                    session,
                ) {
                    Ok(scoped) => {
                        if let Err(error) = scoped.recheck() {
                            return extension_error(error);
                        }
                        let run = request
                            .path
                            .split_once('?')
                            .and_then(|(_, query)| {
                                let mut parts = query.split('&');
                                let pair = parts.next()?;
                                (parts.next().is_none())
                                    .then(|| pair.strip_prefix("run="))
                                    .flatten()
                            })
                            .unwrap_or("");
                        if run.is_empty() {
                            return error_response(400, "invalid extension request");
                        }
                        let run = match RunId::new(run) {
                            Ok(run) => run,
                            Err(_) => {
                                return error_response(400, "run id is invalid");
                            }
                        };
                        let Some(entry) = self.session(scoped.session()) else {
                            return extension_error(
                                nxa_extensions::control::ControlError::Forbidden,
                            );
                        };
                        if !Self::extension_owned(&entry, grant) {
                            return extension_error(
                                nxa_extensions::control::ControlError::Forbidden,
                            );
                        }
                        if !Self::extension_run_owned(
                            &entry,
                            &run,
                            grant,
                            installation,
                            scoped.session(),
                        ) {
                            return extension_error(
                                nxa_extensions::control::ControlError::Forbidden,
                            );
                        }
                        let response = self
                            .snapshot(&entry, run.as_str())
                            .unwrap_or_else(|| error_response(404, "unknown run"));
                        // Do not deliver data if the scope was revoked or
                        // expired or the run/session ownership changed while
                        // the snapshot was being collected.
                        let Some(current) = self.session(scoped.session()) else {
                            return extension_error(
                                nxa_extensions::control::ControlError::Forbidden,
                            );
                        };
                        if !Arc::ptr_eq(&entry, &current)
                            || !Self::extension_owned(&current, grant)
                            || !Self::extension_run_owned(
                                &current,
                                &run,
                                grant,
                                installation,
                                scoped.session(),
                            )
                        {
                            return extension_error(
                                nxa_extensions::control::ControlError::Forbidden,
                            );
                        }
                        if let Err(error) = scoped.recheck() {
                            return extension_error(error);
                        }
                        response
                    }
                    Err(error) => extension_error(error),
                }
            }
            _ => error_response(404, "unknown route"),
        }
    }

    /// Whether the live session instance is still the one created by this
    /// exact extension grant. Session IDs alone convey no ownership across
    /// restore, replacement, or reclamation.
    pub(super) fn extension_owned(entry: &Session, token: &str) -> bool {
        entry
            .extension_owner
            .as_ref()
            .is_some_and(|owns| owns(entry.session.as_str(), Some(token)))
    }

    /// Whether this exact run was minted for the extension grant and session.
    pub(super) fn extension_run_owned(
        entry: &Session,
        run: &RunId,
        token: &str,
        installation: &str,
        session: &str,
    ) -> bool {
        entry
            .extension_runs
            .lock()
            .expect("extension runs lockable")
            .iter()
            .any(|(owned_run, scope)| {
                owned_run == run
                    && scope.token == token
                    && scope.installation == installation
                    && scope.session == session
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn extension_with_receipt(
        &self,
        control: &Arc<nxa_extensions::control::ExtensionControl>,
        token: &str,
        installation: &str,
        operation: nxa_extensions::control::Operation,
        request: &Request,
        normalized: &[u8],
        correlation: nxa_extensions::control::OperationCorrelation,
        dispatch: impl FnOnce() -> Response,
    ) -> Response {
        let Some(operation_id) = request.header("x-nxa-operation") else {
            return error_response(400, "operation identity is required");
        };
        let response = match control.begin_operation_correlated(
            token,
            installation,
            operation,
            operation_id,
            normalized,
            correlation,
        ) {
            Ok(nxa_extensions::control::OperationReceipt::Replay { status, body }) => {
                Response::new(status, "application/json", body)
            }
            Ok(nxa_extensions::control::OperationReceipt::Reserved(mut ticket)) => {
                let response = dispatch();
                if matches!(
                    operation,
                    nxa_extensions::control::Operation::RunSubmit
                        | nxa_extensions::control::Operation::QueueAdd
                ) && matches!(response.status, 201 | 202)
                    && let Ok(body) = serde_json::from_slice::<Value>(&response.body)
                    && let Some(run) = body.get("run").and_then(Value::as_str)
                    && let Err(error) =
                        ticket.correlate(nxa_extensions::control::OperationCorrelation {
                            session: None,
                            run: Some(run.to_owned()),
                        })
                {
                    return extension_error(error);
                }
                #[cfg(test)]
                if operation == nxa_extensions::control::Operation::RunSubmit
                    && response.status == 201
                    && let Some(gate) = &self.extension_before_submit_finish
                {
                    gate();
                }
                match ticket.finish(Some((response.status, response.body.clone()))) {
                    Ok(()) => response,
                    Err(_) => error_response(503, "extension operation outcome is uncertain"),
                }
            }
            Err(error) => extension_error(error),
        };
        if (200..300).contains(&response.status)
            && let Err(error) = control.check_delivery(token, installation, operation, operation_id)
        {
            return extension_error(error);
        }
        response
    }
}

struct ScopedDrainGuard {
    server: Arc<Server>,
    entry: Arc<Session>,
}

impl Drop for ScopedDrainGuard {
    fn drop(&mut self) {
        *self.entry.streaming.lock().expect("stream flag lockable") = false;
        self.server.drain_ready_inbox(&self.entry);
    }
}

/// Builds a runtime reply body with its HTTP status.
/// Strictly parses one closed extension JSON object, rejecting duplicate keys,
/// trailing content and non-object roots.
fn extension_json_body(request: &Request) -> Option<serde_json::Map<String, Value>> {
    nxa_extensions::protocol::parse_json_object(&request.body, crate::http::MAX_BODY_BYTES)
}

fn extension_error(error: nxa_extensions::control::ControlError) -> Response {
    let (status, message) = nxa_extensions::protocol::error_reply(error);
    error_response(status, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxa_bootstrap::inbox::{InboxInput, PromptReceipt, PromptReceiptState};
    use nxa_core::{EventPayload, PersistenceState, RunEvent, RunFinished, RunOutcome};

    fn drain_event(session: &SessionId, run: &RunId, seq: u64, terminal: bool) -> RunEvent {
        let payload = if terminal {
            EventPayload::RunFinished(
                RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None)
                    .expect("terminal fixture"),
            )
        } else {
            EventPayload::RunStarted {
                request: RequestId::new("drain-request").expect("request fixture"),
            }
        };
        RunEvent::new(session.clone(), run.clone(), seq, payload)
    }

    #[test]
    fn drain_scoped_run_resumes_when_legacy_sse_relieves_backpressure() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()
            .expect("unit executor builds");
        let server = Arc::new(Server::scripted_for_tests(runtime.handle().clone()));
        let session_id = SessionId::new("drain-session").expect("session id");
        let token = match server.build_session(
            session_id.clone(),
            None,
            None,
            None,
            false,
            false,
            Some(Box::new(|_, token| {
                token.is_none_or(|token| token == "grant")
            })),
            false,
        ) {
            Ok(token) => token,
            Err(error) => panic!("session builds: {} {}", error.status(), error.message()),
        };
        let entry = server.session(&token).expect("session registered");
        let (_data_tx, data_rx) = mpsc::channel(8);
        let (control_tx, control_rx) = mpsc::channel(2);
        *entry.data.lock().expect("data lockable") = data_rx;
        *entry.control.lock().expect("control lockable") = control_rx;

        let target = RunId::new("drain-target").expect("target run");
        let foreign_stashed = RunId::new("drain-foreign-stashed").expect("foreign run");
        let foreign_waiting = RunId::new("drain-foreign-waiting").expect("foreign run");
        let command = SubmitCommand::new(
            RequestId::new("submit-drain").expect("request"),
            session_id.clone(),
            "queued",
            "extension",
        )
        .expect("command fixture");
        entry
            .inbox
            .lock()
            .expect("inbox lockable")
            .receipts
            .push_back(PromptReceipt {
                id: RequestId::new("submission-drain").expect("submission"),
                state: PromptReceiptState::Started {
                    input: InboxInput::User(command, None, false),
                    run: target.clone(),
                    stream_done: false,
                    steer_run: None,
                },
            });

        let stashed = drain_event(&session_id, &foreign_stashed, 1, true);
        let waiting = drain_event(&session_id, &foreign_waiting, 0, false);
        let terminal = drain_event(&session_id, &target, 1, true);
        {
            let mut pending = entry.pending.lock().unwrap();
            assert!(pending.push(drain_event(&session_id, &foreign_stashed, 0, false)));
            pending.overflow = Some((stashed.clone(), pending_event_bytes(&stashed)));
        }
        control_tx.try_send(waiting.clone()).expect("waiting event");
        control_tx.try_send(terminal).expect("terminal event");
        entry
            .scoped_observed
            .lock()
            .unwrap()
            .push_back(target.clone());
        *entry.streaming.lock().unwrap() = true;
        let guard = ScopedDrainGuard {
            server: Arc::clone(&server),
            entry: Arc::clone(&entry),
        };
        server.drain_scoped_run(&entry, &target);
        drop(guard);
        {
            let pending = entry.pending.lock().expect("pending lockable");
            assert_eq!(
                pending
                    .overflow
                    .as_ref()
                    .map(|(event, _)| event)
                    .expect("existing overflow remains"),
                &stashed
            );
            assert!(!pending.can_receive_more());
        }
        assert!(!*entry.streaming.lock().unwrap());
        assert_eq!(
            entry.pending.lock().unwrap().deferred_drains.front(),
            Some(&target)
        );
        let done = entry
            .inbox
            .lock()
            .expect("inbox lockable")
            .receipts
            .front()
            .is_some_and(|receipt| {
                matches!(
                    receipt.state,
                    PromptReceiptState::Started {
                        stream_done: true,
                        ..
                    }
                )
            });
        assert!(!done, "interrupted drain must not mark a terminal consumed");

        let wire = super::super::loopback_exchange(
            &server,
            &format!(
                "GET /sessions/{token}/runs/{}/events",
                foreign_stashed.as_str()
            ),
        );
        assert!(wire.contains("run-finished"), "{wire}");
        assert!(!wire.contains(target.as_str()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while *entry.streaming.lock().unwrap() {
            assert!(
                Instant::now() < deadline,
                "drainer did not release the slot"
            );
            std::thread::yield_now();
        }
        let done = entry
            .inbox
            .lock()
            .expect("inbox lockable")
            .receipts
            .front()
            .is_some_and(|receipt| {
                matches!(
                    receipt.state,
                    PromptReceiptState::Started {
                        stream_done: true,
                        ..
                    }
                )
            });
        assert!(
            done,
            "background terminal consumption completes the receipt"
        );
        let pending = entry.pending.lock().expect("pending lockable");
        assert!(pending.deferred_drains.is_empty());
        assert_eq!(pending.events, vec![waiting]);
        drop(pending);
        assert!(entry.control.lock().unwrap().try_recv().is_err());
    }

    #[test]
    fn consumed_terminal_marks_receipt_done_even_when_revocation_prevents_delivery() {
        use std::collections::BTreeSet;
        use std::io::Read;
        use std::net::TcpListener;

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()
            .expect("unit executor builds");
        let control = Arc::new(nxa_extensions::control::ExtensionControl::new());
        control.set_now(0).unwrap();
        let installation = "a".repeat(64);
        let token = control
            .issue(nxa_extensions::control::GrantSpec {
                principal: "planner".into(),
                installation: installation.clone(),
                generation: 1,
                project: "project-1".into(),
                models: vec!["m".into()],
                operations: BTreeSet::from([
                    nxa_extensions::control::Operation::SessionCreate,
                    nxa_extensions::control::Operation::RunObserve,
                ]),
                max_sessions: 1,
                max_runs: 1,
                expires_ms: 10_000,
            })
            .unwrap();
        let mut server = Server::scripted_for_tests(runtime.handle().clone());
        server.set_extension_control(Arc::clone(&control));
        let session_id = SessionId::new("receipt-session").expect("session id");
        let lease = control
            .lease_session(
                &token,
                &installation,
                nxa_extensions::control::Operation::SessionCreate,
                session_id.as_str(),
            )
            .unwrap();
        let session = match server.build_session(
            session_id.clone(),
            None,
            None,
            None,
            false,
            false,
            Some(owner(lease)),
            false,
        ) {
            Ok(session) => session,
            Err(error) => panic!("session builds: {} {}", error.status(), error.message()),
        };
        let entry = server.session(&session).expect("session registered");
        let run = RunId::new("receipt-run").expect("run id");
        entry.extension_runs.lock().unwrap().push_back((
            run.clone(),
            ExtensionQueueScope {
                token: token.clone(),
                installation: installation.clone(),
                session: session.clone(),
                profile: None,
                operation_scope: nxa_extensions::control::OperationScope {
                    principal: "planner".into(),
                    installation: installation.clone(),
                    generation: 1,
                },
                operation_id: None,
            },
        ));
        let command = SubmitCommand::new(
            RequestId::new("submit-receipt").unwrap(),
            session_id.clone(),
            "queued",
            "extension",
        )
        .unwrap();
        entry
            .inbox
            .lock()
            .unwrap()
            .receipts
            .push_back(PromptReceipt {
                id: RequestId::new("submission-receipt").unwrap(),
                state: PromptReceiptState::Started {
                    input: InboxInput::User(command, None, false),
                    run: run.clone(),
                    stream_done: false,
                    steer_run: None,
                },
            });
        let (data_tx, data_rx) = mpsc::channel(4);
        let (_control_tx, control_rx) = mpsc::channel(4);
        *entry.data.lock().unwrap() = data_rx;
        *entry.control.lock().unwrap() = control_rx;
        data_tx
            .try_send(drain_event(&session_id, &run, 0, false))
            .unwrap();
        data_tx
            .try_send(drain_event(&session_id, &run, 1, true))
            .unwrap();
        let hook_control = Arc::clone(&control);
        let hook_token = token.clone();
        server.extension_after_terminal_consumed = Some(Arc::new(move || {
            assert!(hook_control.revoke(&hook_token));
        }));
        let server = Arc::new(server);

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        let mut headers = HashMap::new();
        headers.insert("x-nxa-grant".into(), token);
        headers.insert("x-nxa-installation".into(), installation);
        let request = Request {
            method: "GET".into(),
            path: format!(
                "/extensions/v1/sessions/{session}/runs/{}/events",
                run.as_str()
            ),
            headers,
            body: Vec::new(),
        };
        assert!(
            server
                .extension_events_route(&request, &control, &mut stream)
                .is_none()
        );
        drop(stream);
        let mut wire = String::new();
        client.read_to_string(&mut wire).unwrap();
        assert!(wire.contains("run.started"), "{wire}");
        assert!(!wire.contains("run.finished"), "{wire}");
        let done = entry
            .inbox
            .lock()
            .unwrap()
            .receipts
            .front()
            .is_some_and(|receipt| {
                matches!(
                    receipt.state,
                    PromptReceiptState::Started {
                        stream_done: true,
                        ..
                    }
                )
            });
        assert!(
            done,
            "a consumed terminal completes the receipt even without delivery"
        );
        assert!(!*entry.streaming.lock().unwrap());
    }
}
