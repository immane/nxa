//! Local prompt queue. The active slot drains only after snapshot reconciliation.
use super::{
    BackendSession, Focus, Frontend, RequestId, RunId, SkillId, SnapshotCompleteness, settle_submit,
};
use nxa_core::{Command, SubmitCommand};
use nxa_schedule::inbox::{
    Decision, InboxInput, MAX_WAITING_PROMPT_BYTES, MAX_WAITING_PROMPTS, PromptInbox,
};

#[derive(Default)]
pub(super) struct Prompts {
    inbox: PromptInbox<(), SkillId>,
    steering: Vec<(RequestId, String)>,
}

impl Prompts {
    pub(super) fn consumed(&mut self, request: &RequestId) {
        self.steering.retain(|(id, _)| id != request);
    }
}

impl Frontend {
    pub(super) fn paste(&mut self, text: &str) {
        if let Some(dialog) = self.connect.as_mut() {
            dialog.paste(text);
        } else if self.focus == Focus::Composer
            && !self.state.overlay_open()
            && !self.state.colon_pending()
        {
            self.cancel_file_completions();
            self.state.composer_paste(text);
        }
    }

    pub(super) async fn steer_prompt(&mut self, backend: &BackendSession, run: &RunId) {
        if self.draft_skill.is_some() {
            self.state.notice("Queue a new task to use a Skill.");
            return;
        }
        let bytes: usize = self
            .prompts
            .steering
            .iter()
            .map(|(_, text)| text.len())
            .sum();
        if self.prompts.steering.len() >= MAX_WAITING_PROMPTS
            || bytes + self.state.composer().len() > MAX_WAITING_PROMPT_BYTES
        {
            self.state.notice("Steering full; draft preserved.");
            return;
        }
        let id = self.next_request();
        match backend.steer(run, id.clone(), self.state.composer()).await {
            Ok(()) => {
                self.prompts.steering.push((id, self.state.composer_take()));
                self.state
                    .notice("Steer pending · waiting for the next model boundary");
            }
            Err(message) => self.state.notice(message),
        }
    }

    pub(super) fn enqueue_prompt(&mut self, run: &RunId) {
        let id = self.next_request();
        let Ok(command) = SubmitCommand::new(
            id.clone(),
            self.session.clone(),
            self.state.composer(),
            super::DEMO_PROFILE,
        ) else {
            self.state.notice("Invalid input; draft preserved.");
            return;
        };
        let command = command.with_read_only(self.state.mode().read_only);
        let inbox = &mut self.prompts.inbox;
        let input = InboxInput::User(command, self.draft_skill.clone(), false);
        if !matches!(inbox.push(id, input, None), Decision::Queued) {
            self.state.notice("Queue full; draft preserved.");
            return;
        }
        self.state.composer_take();
        self.draft_skill = None;
        inbox.watch(run);
        self.state.queued_prompts = inbox.waiting.len();
    }

    pub(super) fn queue_command(&mut self, action: &str) {
        let inbox = &mut self.prompts.inbox;
        match action {
            "clear" => {
                *inbox = PromptInbox::default();
                self.state.queued_prompts = 0;
                self.state.notice("Waiting prompts cleared.");
            }
            "resume" if inbox.paused.is_some() && self.merger.is_finalized() => {
                inbox.paused = None;
                inbox.ready = true;
            }
            "" => {
                let mut body = String::from(":queue resume · :queue clear\n");
                if let Some(reason) = inbox.paused {
                    body.push_str(reason);
                }
                if inbox.waiting.is_empty() {
                    body.push_str("No waiting prompts.");
                }
                for (i, entry) in inbox.waiting.iter().enumerate() {
                    match &entry.input {
                        InboxInput::User(command, skill, _) => {
                            let mode = if command.read_only { "Plan" } else { "Task" };
                            let tag = if skill.is_some() { " · Skill" } else { "" };
                            body.push_str(&format!(
                                "\n\n{}. {mode}{tag}\n{}",
                                i + 1,
                                command.input
                            ));
                        }
                        #[cfg(unix)]
                        InboxInput::Child(_) => unreachable!("only local user prompts"),
                    }
                }
                self.state.open_local_document("Queue", &body);
            }
            _ => self
                .state
                .notice("Use :queue, :queue clear or :queue resume (when paused)."),
        }
    }

    pub(super) fn finish_prompts(&mut self) {
        let Some(run) = self.checked_run.as_ref() else {
            return;
        };
        let outcome = self
            .terminal_outcome
            .as_ref()
            .filter(|(id, _)| {
                id == run && self.snapshot_completeness == SnapshotCompleteness::Clean
            })
            .map(|(_, outcome)| *outcome);
        self.prompts.inbox.terminal(run, outcome);
        if self.prompts.inbox.paused.is_some() {
            self.state.notice("Queue paused · :queue to review");
        }
        // A staged steer is not a new task. Never resubmit it on a later run.
        if !self.prompts.steering.is_empty() {
            for (_, text) in self.prompts.steering.drain(..) {
                self.state.remember_draft(&text);
            }
            self.state
                .notice("Steer not confirmed · recall with ↑ to review before resending.");
        }
    }

    pub(super) async fn drain_prompt(&mut self, backend: &BackendSession) -> bool {
        if !self.prompts.inbox.ready
            || self.storage_busy
            || self.connect.is_some()
            || self.state.overlay_open()
            || !self.merger.is_finalized()
        {
            return false;
        }
        let Some(head) = self.prompts.inbox.waiting.front() else {
            return false;
        };
        let (command, skill) = match &head.input {
            InboxInput::User(command, skill, _) => (command.clone(), skill.clone()),
            #[cfg(unix)]
            InboxInput::Child(_) => unreachable!("only local user prompts"),
        };
        self.prompts.inbox.ready = false;
        if self
            .dispatch_prompt(backend, Command::Submit(command), skill)
            .await
        {
            self.prompts.inbox.started_head();
            self.state.queued_prompts = self.prompts.inbox.waiting.len();
            if let Some(run) = self.merger.active_run() {
                self.prompts.inbox.watch(run);
            }
        } else {
            self.prompts.inbox.paused =
                Some("Start not confirmed. Check the session before resuming.");
            self.state.notice("Queue paused · :queue to review");
        }
        true
    }

    pub(super) async fn dispatch_prompt(
        &mut self,
        backend: &BackendSession,
        command: Command,
        skill: Option<SkillId>,
    ) -> bool {
        let Command::Submit(command) = command else {
            return false;
        };
        let text = command.input.clone();
        let body = if let Some(id) = &skill
            && !self.backend_is_stdio
        {
            #[cfg(feature = "in-process")]
            {
                let path = self
                    .user_config
                    .lock()
                    .expect("user configuration lockable")
                    .path
                    .clone();
                let Ok(content) = nxa_tui_local::load_skill_body(path.as_deref(), id) else {
                    self.state.notice("Selected Skill could not be read. Draft preserved; use :skills clear to remove it.");
                    return false;
                };
                content
            }
            #[cfg(not(feature = "in-process"))]
            {
                let _ = id;
                self.state.notice("Selected Skill requires a paired nxa-headless with skills-catalog. Draft preserved; use :skills clear to remove it.");
                return false;
            }
        } else {
            String::new()
        };
        self.clear_finalized_pending_selection(backend).await;
        let owns_selection = self.prepare_run_selection();
        let reply = match skill {
            Some(id) => backend.submit_with_skill(command, &id, &body).await,
            None => backend.handle(Command::Submit(command)).await,
        };
        settle_submit(self, &text, &reply, owns_selection)
    }
}
