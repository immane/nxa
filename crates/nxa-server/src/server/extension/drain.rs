use super::*;

impl Server {
    /// Transfer an interrupted scoped stream to a background drainer that
    /// consumes the runtime's remaining events without exposing them. It
    /// keeps the exclusive subscriber slot until the terminal is consumed
    /// or backpressure requires another reader to free retained space.
    pub(in crate::server) fn handoff_scoped_drain(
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
    pub(in crate::server) fn resume_scoped_drain(self: &Arc<Self>, entry: &Arc<Session>) -> bool {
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
    pub(in crate::server) fn drain_scoped_run(&self, entry: &Arc<Session>, run: &RunId) {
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
    pub(in crate::server) fn mark_scoped_stream_done(entry: &Session, run: &RunId) {
        entry.inbox.lock().expect("inbox lockable").stream_done(run);
    }
}
