//! One bounded, transient task view per live terminal slot.
use super::{AppState, BackendSession};
use crossterm::event::KeyCode;
use serde_json::Value;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

const TITLE: &str = "Background commands";

#[derive(Default)]
pub(super) struct View {
    jobs: Vec<Value>,
    selected: usize,
    stream: Option<&'static str>,
    next: Option<u64>,
    confirm: bool,
    refresh: Option<Instant>,
    pending: Option<oneshot::Receiver<Result<Value, &'static str>>>,
    discard_refresh: bool,
    request: Option<Request>,
}

#[derive(Clone, Copy)]
enum Request {
    List,
    Output(u64),
    Stop,
}

fn visible(state: &AppState) -> bool {
    state
        .local_document()
        .is_some_and(|(title, _)| title == TITLE)
}

impl View {
    pub(super) fn open(&mut self, state: &mut AppState) {
        self.stream = None;
        self.next = None;
        self.confirm = false;
        self.refresh = None;
        state.open_local_document(TITLE, "Checking commands…");
    }

    fn id(&self) -> Option<&str> {
        self.jobs.get(self.selected)?["task_id"].as_str()
    }

    fn list(&self, state: &mut AppState) {
        use std::fmt::Write;
        let mut body = String::from("← → select   o stdout   e stderr   r refresh   s stop\n\n");
        if self.jobs.is_empty() {
            body.push_str("No background commands.");
        }
        for (i, job) in self.jobs.iter().enumerate() {
            let mark = if i == self.selected { "›" } else { " " };
            let text = |key: &str| job[key].as_str().unwrap_or("?");
            let _ = write!(body, "{mark} {}  {}", text("task_id"), text("status"));
            if let Some(code) = job["exit_code"].as_i64() {
                let _ = write!(body, " (exit {code})");
            } else if let Some(signal) = job["signal"].as_i64() {
                let _ = write!(body, " (signal {signal})");
            }
            let _ = writeln!(body, "  {} / {}", text("run"), text("call"));
        }
        if self.confirm {
            body.insert_str(
                0,
                &format!("Stop {}? y confirm · n back\n", self.id().unwrap_or("?")),
            );
        }
        state.open_local_document(TITLE, &body);
    }

    pub(super) fn key(&mut self, state: &mut AppState, key: KeyCode) -> bool {
        if !visible(state) {
            return false;
        }
        // An automatic list refresh must not swallow a selection or change
        // the target between the stop prompt and confirmation.
        if self.request.is_some() {
            if !matches!(self.request, Some(Request::List)) || self.jobs.is_empty() {
                return false;
            }
            if !matches!(
                key,
                KeyCode::Left | KeyCode::Right | KeyCode::Char('o' | 'e' | 's')
            ) {
                return false;
            }
            self.discard_refresh = self.pending.is_some();
            self.request = None;
        }
        if self.confirm {
            self.confirm = false;
            match key {
                KeyCode::Char('y') => self.request = Some(Request::Stop),
                KeyCode::Char('n') => self.list(state),
                _ => {
                    self.confirm = true;
                    return false;
                }
            }
            return true;
        }
        match key {
            KeyCode::Char('r') => self.open(state),
            _ if self.id().is_none() => return false,
            KeyCode::Left | KeyCode::Right => {
                self.stream = None;
                self.selected = if key == KeyCode::Left {
                    self.selected.saturating_sub(1)
                } else {
                    (self.selected + 1).min(self.jobs.len() - 1)
                };
                self.list(state);
            }
            KeyCode::Char('o' | 'e') => {
                self.next = None;
                self.stream = Some(if key == KeyCode::Char('o') {
                    "stdout"
                } else {
                    "stderr"
                });
                self.request = Some(Request::Output(0));
            }
            KeyCode::Char('n') if self.stream.is_some() && self.next.is_some() => {
                self.request = self.next.map(Request::Output);
            }
            KeyCode::Char('s') if self.jobs[self.selected]["status"] == "running" => {
                self.stream = None;
                self.confirm = true;
                self.list(state);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn poll(&mut self, state: &mut AppState, backend: &BackendSession) -> bool {
        let open = visible(state);
        if let Some(receiver) = &mut self.pending {
            let reply = match receiver.try_recv() {
                Ok(reply) => reply,
                Err(oneshot::error::TryRecvError::Empty) => return false,
                Err(_) => Err("Task channel closed"),
            };
            self.pending = None;
            if std::mem::take(&mut self.discard_refresh) {
                self.refresh = Some(Instant::now() + Duration::from_secs(3));
                return false;
            }
            let request = self.request.take().expect("one request per slot");
            return self.apply(state, request, reply);
        }
        if self.request.is_none() {
            if self
                .refresh
                .is_some_and(|deadline| deadline > Instant::now())
                || (open && (self.confirm || self.stream.is_some()))
            {
                return false;
            }
            self.request = Some(Request::List);
        }
        let Some(client) = backend.task_client() else {
            self.request = None;
            self.refresh = Some(Instant::now() + Duration::from_secs(30));
            if open {
                state.open_local_document(TITLE, "Tasks unavailable in this session.");
            }
            return open;
        };
        let (action, id, stream, offset) = match self.request.unwrap() {
            Request::List => ("list", None, None, 0),
            Request::Stop => ("stop", self.id().map(str::to_owned), None, 0),
            Request::Output(offset) => {
                ("output", self.id().map(str::to_owned), self.stream, offset)
            }
        };
        let (tx, rx) = oneshot::channel();
        self.pending = Some(rx);
        tokio::spawn(async move {
            let _ = tx.send(client.inspect(action, id.as_deref(), stream, offset).await);
        });
        false
    }

    fn apply(
        &mut self,
        state: &mut AppState,
        request: Request,
        reply: Result<Value, &'static str>,
    ) -> bool {
        let open = visible(state);
        if matches!(request, Request::Output(_)) && (!open || self.stream.is_none()) {
            self.refresh = None;
            return false;
        }
        let periodic = self.refresh.is_some();
        self.refresh = Some(Instant::now() + Duration::from_secs(3));
        let value = match reply {
            Ok(value) => value,
            Err(message) => {
                self.jobs.clear();
                self.stream = None;
                let dirty = state.running_tasks.take().is_some();
                if open {
                    state.open_local_document(
                        TITLE,
                        &format!("{message}\nPress r to check status."),
                    );
                }
                return dirty || open;
            }
        };
        match request {
            Request::List => {
                let Value::Array(jobs) = value else {
                    return false;
                };
                let count = jobs.iter().filter(|job| job["status"] == "running").count();
                let dirty = state.running_tasks.replace(count) != Some(count);
                if open && periodic && !dirty && self.jobs == jobs {
                    return dirty;
                }
                self.selected = jobs
                    .iter()
                    .position(|job| job["task_id"].as_str() == self.id())
                    .unwrap_or(0);
                self.jobs = jobs;
                if open {
                    let scroll = state.help_scroll();
                    self.list(state);
                    state.scroll_help(scroll as isize);
                }
                return dirty || open;
            }
            Request::Stop => {
                self.refresh = None;
                if open {
                    state.open_local_document(TITLE, "Stop requested. Checking status…");
                }
            }
            Request::Output(offset) => {
                let Some(stream) = self.stream.filter(|_| open) else {
                    return false;
                };
                let end = value["end"].as_u64().unwrap_or(0);
                self.next = value["next"]
                    .as_u64()
                    .filter(|&next| next > offset && next < end);
                let more = if self.next.is_some() {
                    "n next · "
                } else {
                    ""
                };
                state.open_local_document(TITLE, &format!(
                    "{} · {stream} · bytes {}–{} / {end} · {} discarded\n{more}o stdout · e stderr · r list\n\n{}",
                    self.id().unwrap_or("?"), value["offset"], value["next"], value["discarded"],
                    value["text"].as_str().unwrap_or_default()));
            }
        }
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn task_log_is_transient_sanitized_and_stop_requires_confirmation() {
        let mut view = View::default();
        let mut state = AppState::new();
        view.open(&mut state);
        view.apply(
            &mut state,
            Request::List,
            Ok(json!([
                {"task_id":"t1","status":"running","run":"r","call":"c"},
                {"task_id":"t2","status":"exited","exit_code":7,"run":"r","call":"d"}
            ])),
        );
        assert_eq!(state.running_tasks, Some(1));
        assert!(state.local_document().unwrap().1.contains("exit 7"));
        let (_tx, rx) = oneshot::channel();
        view.pending = Some(rx);
        view.request = Some(Request::List);
        view.key(&mut state, KeyCode::Char('s'));
        assert!(view.discard_refresh);
        assert!(state.local_document().unwrap().1.contains("Stop t1?"));
        assert!(view.request.is_none());
        view.key(&mut state, KeyCode::Char('y'));
        assert!(matches!(view.request.take(), Some(Request::Stop)));
        view.pending = None;
        view.discard_refresh = false;
        view.key(&mut state, KeyCode::Char('e'));
        let req = view.request.take().unwrap();
        let page = json!({"offset":3,"next":8,"discarded":3,"end":24,"text":"\u{1b}[31mhello"});
        view.apply(&mut state, req, Ok(page.clone()));
        let (_, text) = state.local_document().unwrap();
        assert!(
            text.contains("stderr") && text.contains("3 discarded") && !text.contains('\u{1b}')
        );
        view.key(&mut state, KeyCode::Char('n'));
        assert!(matches!(view.request.take(), Some(Request::Output(8))));
        state.dismiss_overlay();
        view.apply(&mut state, Request::Output(8), Ok(page));
        assert!(!state.overlay_open());
        assert!(
            state
                .transcript()
                .iter()
                .all(|line| !line.contains("hello"))
        );
    }
}
