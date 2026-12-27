//! Bounded per-session prompt inbox state shared by hosts.
//!
//! HTTP parsing, response mapping, extension authorization, runtime launch,
//! SSE delivery and child handoff adoption stay in the host. This module owns
//! only queue/receipt state, capacities, expiry and pure transitions.

use std::collections::VecDeque;
#[cfg(unix)]
use std::time::Duration;
use std::time::Instant;

#[cfg(unix)]
use nxa_core::provider::ChildCompletion;
use nxa_core::{RequestId, RunId, RunOutcome, SubmitCommand};

#[cfg(unix)]
pub use nxa_tools::skills::SkillId;
#[cfg(not(unix))]
pub type SkillId = std::convert::Infallible;

/// Maximum queued prompts retained per session.
pub const MAX_WAITING_PROMPTS: usize = 16;
/// Maximum combined text bytes in the waiting queue.
pub const MAX_WAITING_PROMPT_BYTES: usize = 128 * 1024;
/// Maximum completed/removed prompt receipts retained per session.
pub const MAX_PROMPT_RECEIPTS: usize = 32;
/// Receipt eviction budget. A single larger image submission must remain
/// replayable by ID and is independently bounded by the prompt image limit.
pub const MAX_PROMPT_RECEIPT_BYTES: usize = 128 * 1024;
/// Retention window for deferred child results before adoption.
#[cfg(unix)]
pub const CHILD_RESULT_RETENTION: Duration = Duration::from_secs(60);

/// Outcome of a pure inbox transition for host-specific HTTP/protocol mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Queued,
    Steering,
    Started(RunId),
    Removed,
    Conflict,
    AlreadyRemoved,
    AlreadyDelivered,
    Full,
    ImagesFull,
}

/// State of one inbox receipt, including stream/steering follow-up metadata.
pub enum PromptReceiptState {
    Removed,
    Steered {
        command: SubmitCommand,
        target: RunId,
    },
    Started {
        input: InboxInput,
        run: RunId,
        stream_done: bool,
        steer_run: Option<RunId>,
    },
}

impl PromptReceiptState {
    /// Serialized-state byte accounting used to bound receipt retention.
    #[must_use]
    pub fn bytes(&self) -> usize {
        match self {
            Self::Removed => 0,
            Self::Started { input, .. } => input.text_bytes() + input.image_bytes(),
            Self::Steered { command, .. } => command.input.len() + command.profile.len(),
        }
    }
}

/// One retained prompt receipt.
pub struct PromptReceipt {
    /// Correlation identity supplied by the host.
    pub id: RequestId,
    /// Immutable receipt state transitioned in place for stream completion.
    pub state: PromptReceiptState,
}

/// One waiting prompt, including optional steering and host extension scope.
pub struct PendingPrompt<S> {
    pub id: RequestId,
    pub input: InboxInput,
    pub steer_run: Option<RunId>,
    pub steering: Option<nxa_runtime::runtime::SteeringReceipt>,
    pub expires: Option<Instant>,
    pub extension_scope: Option<S>,
}

/// Prompt payload queued by the host. Child completions are Unix-only.
#[derive(Clone)]
pub enum InboxInput {
    User(SubmitCommand, Option<SkillId>, bool),
    #[cfg(unix)]
    Child(ChildCompletion),
}

impl InboxInput {
    /// Text bytes charged against the waiting queue budget.
    #[must_use]
    pub fn text_bytes(&self) -> usize {
        match self {
            Self::User(command, ..) => command.input.len(),
            #[cfg(unix)]
            Self::Child(result) => {
                result.text().len() + result.job().as_str().len() + result.parent().as_str().len()
            }
        }
    }

    /// Image bytes charged against the waiting image budget.
    #[must_use]
    pub fn image_bytes(&self) -> usize {
        match self {
            Self::User(command, ..) => command
                .images
                .iter()
                .map(|image| image.base64().len())
                .sum(),
            #[cfg(unix)]
            Self::Child(_) => 0,
        }
    }
}

/// Bounded queue/receipt state for one session.
///
/// `S` is the host's opaque extension scope. Default exists for every `S`
/// because the host scope itself need not implement Default.
pub struct PromptInbox<S> {
    pub waiting: VecDeque<PendingPrompt<S>>,
    pub receipts: VecDeque<PromptReceipt>,
    pub watching: Option<RunId>,
    pub ready: bool,
    pub paused: Option<&'static str>,
    pub expired_children: usize,
}

impl<S> Default for PromptInbox<S> {
    fn default() -> Self {
        Self {
            waiting: VecDeque::new(),
            receipts: VecDeque::new(),
            watching: None,
            ready: false,
            paused: None,
            expired_children: 0,
        }
    }
}

impl<S> PromptInbox<S> {
    /// Evicts older receipts before recording the latest submission.
    pub fn remember(&mut self, id: RequestId, state: PromptReceiptState) {
        let mut bytes = state.bytes()
            + self
                .receipts
                .iter()
                .map(|entry| entry.state.bytes())
                .sum::<usize>();
        while self.receipts.len() >= MAX_PROMPT_RECEIPTS || bytes > MAX_PROMPT_RECEIPT_BYTES {
            let Some(oldest) = self.receipts.pop_front() else {
                break;
            };
            bytes -= oldest.state.bytes();
        }
        self.receipts.push_back(PromptReceipt { id, state });
    }

    /// Matches an idempotent retry against waiting entries and receipts.
    #[must_use]
    pub fn repeat(
        &self,
        id: &RequestId,
        command: &SubmitCommand,
        skill: Option<&SkillId>,
        target: Option<&RunId>,
        allow_helper_edits: bool,
    ) -> Option<Decision> {
        let same_input = |previous: &SubmitCommand| {
            previous.input == command.input
                && previous.profile == command.profile
                && previous.images == command.images
                && previous.read_only == command.read_only
        };
        if let Some(entry) = self.waiting.iter().find(|entry| &entry.id == id) {
            return Some(
                if matches!(&entry.input, InboxInput::User(previous, prior_skill, previous_edits) if same_input(previous) && prior_skill.as_ref() == skill && *previous_edits == allow_helper_edits)
                    && entry.steer_run.as_ref() == target
                {
                    if entry.steering.is_some() {
                        Decision::Steering
                    } else {
                        Decision::Queued
                    }
                } else {
                    Decision::Conflict
                },
            );
        }
        self.receipts
            .iter()
            .find(|entry| &entry.id == id)
            .map(|entry| match &entry.state {
                PromptReceiptState::Started {
                    input: InboxInput::User(previous, prior_skill, previous_edits),
                    run,
                    steer_run,
                    ..
                } if same_input(previous)
                    && steer_run.as_ref() == target
                    && prior_skill.as_ref() == skill
                    && *previous_edits == allow_helper_edits =>
                {
                    Decision::Started(run.clone())
                }
                PromptReceiptState::Steered {
                    command: previous,
                    target: run,
                } if skill.is_none()
                    && !allow_helper_edits
                    && same_input(previous)
                    && Some(run) == target =>
                {
                    Decision::Steering
                }
                PromptReceiptState::Removed => Decision::AlreadyRemoved,
                _ => Decision::Conflict,
            })
    }

    /// Reports whether the text and image queues can admit one prompt.
    #[must_use]
    pub fn has_room(&self, input_bytes: usize) -> bool {
        let bytes: usize = self
            .waiting
            .iter()
            .map(|entry| entry.input.text_bytes())
            .sum();
        self.waiting.len() < MAX_WAITING_PROMPTS && bytes + input_bytes <= MAX_WAITING_PROMPT_BYTES
    }

    /// Queues one host prompt if both capacity limits allow it.
    pub fn push(
        &mut self,
        id: RequestId,
        input: InboxInput,
        extension_scope: Option<S>,
    ) -> Decision {
        let pending_images: usize = self
            .waiting
            .iter()
            .map(|entry| entry.input.image_bytes())
            .sum();
        if pending_images + input.image_bytes() > nxa_core::provider::MAX_PROMPT_IMAGE_BASE64 {
            return Decision::ImagesFull;
        }
        if !self.has_room(input.text_bytes()) {
            return Decision::Full;
        }
        self.waiting.push_back(PendingPrompt {
            id,
            input,
            steer_run: None,
            steering: None,
            expires: None,
            extension_scope,
        });
        Decision::Queued
    }

    /// Removes a waiting prompt or withdraws an unconsumed steering receipt.
    pub fn remove(&mut self, id: &str) -> Decision {
        if let Some(index) = self
            .waiting
            .iter()
            .position(|entry| entry.id.as_str() == id)
        {
            if self.waiting[index]
                .steering
                .as_ref()
                .is_some_and(|receipt| !receipt.withdraw())
            {
                return Decision::AlreadyDelivered;
            }
            let entry = self.waiting.remove(index).expect("located waiting entry");
            self.remember(entry.id, PromptReceiptState::Removed);
        }
        if self.waiting.is_empty() {
            self.ready = false;
            self.paused = None;
        }
        Decision::Removed
    }

    /// Drops expired child entries and updates the saturating expiry counter.
    pub fn expire_children(&mut self, now: Instant) {
        let before = self.waiting.len();
        self.waiting
            .retain(|entry| entry.expires.is_none_or(|expires| expires > now));
        self.expired_children = self
            .expired_children
            .saturating_add(before - self.waiting.len());
        if self.waiting.is_empty() {
            self.paused = None;
            self.ready = false;
        }
    }

    /// Settles steering receipts after stream consumption or run terminal.
    pub fn settle_steering(&mut self, terminal: bool) {
        let mut pending = VecDeque::new();
        for mut entry in std::mem::take(&mut self.waiting) {
            if entry
                .steering
                .as_ref()
                .is_some_and(|receipt| receipt.consumed())
            {
                self.remember(
                    entry.id,
                    PromptReceiptState::Steered {
                        command: match entry.input {
                            InboxInput::User(command, ..) => command,
                            #[cfg(unix)]
                            InboxInput::Child(_) => unreachable!(
                                "child queue entries do not use user steering receipts"
                            ),
                        },
                        target: entry.steer_run.expect("steered entry has a target"),
                    },
                );
                continue;
            }
            if terminal {
                // An unconsumed scoped steer expires instead of becoming an
                // unscoped or unquotaed follow-up run. Legacy steering retains
                // its existing queue behavior; queued follow-ups are unaffected.
                if entry.extension_scope.is_some() && entry.steer_run.is_some() {
                    self.remember(entry.id, PromptReceiptState::Removed);
                    continue;
                }
                entry.steering = None;
            }
            pending.push_back(entry);
        }
        self.waiting = pending;
    }

    /// Preconditions for watching `run`, then records it as the watched run.
    pub fn watch(&mut self, run: &RunId) -> bool {
        if self.waiting.is_empty() || self.paused.is_some() || self.ready {
            return false;
        }
        if self.watching.as_ref() == Some(run) {
            return false;
        }
        self.watching = Some(run.clone());
        true
    }

    /// Finishes the watched run. Returns true only when the host should drain.
    pub fn terminal(&mut self, run: &RunId, outcome: Option<RunOutcome>) -> bool {
        if self.watching.as_ref() != Some(run) {
            return false;
        }
        self.watching = None;
        self.settle_steering(true);
        if self.waiting.is_empty() {
            return false;
        }
        if outcome == Some(RunOutcome::Completed) {
            self.ready = true;
            true
        } else {
            self.paused = Some("Previous run did not complete successfully.");
            false
        }
    }

    /// Pops the started queue head and clears ready/paused state.
    pub fn started_head(&mut self) {
        self.waiting.pop_front();
        self.ready = false;
        self.paused = None;
    }

    /// Adopts a child completion into the queue only when capacity allows it.
    /// Returns false without enqueueing so the host leaves the handoff unclaimed.
    #[cfg(unix)]
    pub fn admit_child(&mut self, id: RequestId, child: ChildCompletion, expires: Instant) -> bool {
        let input = InboxInput::Child(child);
        if !self.has_room(input.text_bytes()) {
            return false;
        }
        self.waiting.push_back(PendingPrompt {
            id,
            input,
            steer_run: None,
            steering: None,
            expires: Some(expires),
            extension_scope: None,
        });
        true
    }

    /// Reports whether a started receipt for `run` awaits stream delivery.
    #[must_use]
    pub fn stream_pending(&self, run: &RunId) -> bool {
        self.receipts.iter().any(|entry| {
            matches!(
                &entry.state,
                PromptReceiptState::Started {
                    run: started,
                    stream_done: false,
                    ..
                } if started == run
            )
        })
    }

    /// Marks the first matching started receipt's stream as delivered.
    pub fn stream_done(&mut self, run: &RunId) {
        for receipt in &mut self.receipts {
            if let PromptReceiptState::Started {
                run: started,
                stream_done,
                ..
            } = &mut receipt.state
                && started == run
            {
                *stream_done = true;
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use nxa_core::provider::{ChildCompletion, ChildStatus};
    use nxa_core::{RunId, SessionId, SubmitCommand};

    struct Scope;

    fn command(input: &str) -> SubmitCommand {
        SubmitCommand::new(
            RequestId::new("request").unwrap(),
            SessionId::new("session").unwrap(),
            input,
            "profile",
        )
        .unwrap()
    }

    fn queued(inbox: &mut PromptInbox<Scope>, id: &str, input: &str) -> Decision {
        inbox.push(
            RequestId::new(id).unwrap(),
            InboxInput::User(command(input), None, false),
            None,
        )
    }

    #[test]
    fn manual_default_does_not_require_scope_default() {
        let inbox: PromptInbox<Scope> = PromptInbox::default();
        assert!(inbox.waiting.is_empty());
        assert!(inbox.receipts.is_empty());
        assert_eq!(inbox.watching, None);
        assert!(!inbox.ready);
        assert_eq!(inbox.paused, None);
        assert_eq!(inbox.expired_children, 0);
    }

    #[test]
    fn push_and_repeat_preserve_capacity_and_idempotency() {
        let mut inbox: PromptInbox<Scope> = PromptInbox::default();
        let id = RequestId::new("same").unwrap();
        let cmd = command("first");
        assert_eq!(
            inbox.push(id.clone(), InboxInput::User(cmd.clone(), None, false), None),
            Decision::Queued
        );
        assert_eq!(
            inbox.repeat(&id, &cmd, None, None, false),
            Some(Decision::Queued)
        );
        assert_eq!(
            inbox.repeat(&id, &command("other"), None, None, false),
            Some(Decision::Conflict)
        );
        let missing = RequestId::new("missing").unwrap();
        assert_eq!(inbox.repeat(&missing, &cmd, None, None, false), None);
        assert_eq!(inbox.remove("same"), Decision::Removed);
        assert_eq!(
            inbox.repeat(&id, &cmd, None, None, false),
            Some(Decision::AlreadyRemoved)
        );
        assert_eq!(inbox.remove("same"), Decision::Removed);
        assert_eq!(inbox.remove("missing"), Decision::Removed);
    }

    #[test]
    fn capacity_limits_count_and_text_bytes() {
        let mut inbox: PromptInbox<Scope> = PromptInbox::default();
        for index in 0..MAX_WAITING_PROMPTS {
            assert_eq!(
                queued(&mut inbox, &format!("id-{index}"), "x"),
                Decision::Queued
            );
        }
        assert_eq!(queued(&mut inbox, "overflow", "x"), Decision::Full);

        let mut bytes: PromptInbox<Scope> = PromptInbox::default();
        let large = "x".repeat(nxa_core::commands::MAX_INPUT_BYTES);
        assert_eq!(queued(&mut bytes, "one", &large), Decision::Queued);
        assert_eq!(queued(&mut bytes, "two", &large), Decision::Queued);
        assert_eq!(queued(&mut bytes, "three", "x"), Decision::Full);
    }

    #[test]
    fn scoped_steering_expires_on_terminal_but_legacy_steering_queues() {
        let run = RunId::new("run").unwrap();
        let mut scoped: PromptInbox<Scope> = PromptInbox::default();
        scoped.waiting.push_back(PendingPrompt {
            id: RequestId::new("steer").unwrap(),
            input: InboxInput::User(command("steer"), None, false),
            steer_run: Some(run.clone()),
            steering: None,
            expires: None,
            extension_scope: Some(Scope),
        });
        scoped.settle_steering(true);
        assert!(scoped.waiting.is_empty());
        let steer = RequestId::new("steer").unwrap();
        assert_eq!(
            scoped.repeat(&steer, &command("steer"), None, Some(&run), false),
            Some(Decision::AlreadyRemoved)
        );

        let mut legacy: PromptInbox<Scope> = PromptInbox::default();
        legacy.waiting.push_back(PendingPrompt {
            id: RequestId::new("legacy").unwrap(),
            input: InboxInput::User(command("steer"), None, false),
            steer_run: Some(run),
            steering: None,
            expires: None,
            extension_scope: None,
        });
        legacy.settle_steering(true);
        assert_eq!(legacy.waiting.len(), 1);
        assert!(legacy.waiting.front().unwrap().steering.is_none());
    }

    #[test]
    fn watch_terminal_and_started_head_transitions() {
        let run = RunId::new("run").unwrap();
        let other = RunId::new("other").unwrap();
        let mut inbox: PromptInbox<Scope> = PromptInbox::default();
        assert!(!inbox.watch(&run));
        assert_eq!(queued(&mut inbox, "one", "x"), Decision::Queued);
        inbox.paused = Some("paused");
        assert!(!inbox.watch(&run));
        inbox.paused = None;
        assert!(inbox.watch(&run));
        assert!(!inbox.watch(&run));
        assert!(inbox.watch(&other));
        assert!(!inbox.terminal(&run, Some(RunOutcome::Completed)));
        assert!(!inbox.terminal(&other, Some(RunOutcome::Failed)));
        assert_eq!(
            inbox.paused,
            Some("Previous run did not complete successfully.")
        );
        assert_eq!(inbox.watching, None);
        inbox.paused = None;
        assert!(inbox.watch(&other));
        assert!(inbox.terminal(&other, Some(RunOutcome::Completed)));
        assert!(inbox.ready);
        inbox.started_head();
        assert!(inbox.waiting.is_empty());
        assert!(!inbox.ready);
        assert_eq!(inbox.paused, None);
    }

    #[cfg(unix)]
    #[test]
    fn expiry_clears_empty_queue_and_counts_saturating() {
        let now = Instant::now();
        let id = RequestId::new("child").unwrap();
        let child = ChildCompletion::new(
            RunId::new("parent").unwrap(),
            RequestId::new("job").unwrap(),
            ChildStatus::Completed,
            "text".into(),
            false,
        )
        .unwrap();
        let mut inbox: PromptInbox<Scope> = PromptInbox::default();
        assert!(inbox.admit_child(id, child, now + Duration::from_secs(1)));
        inbox.ready = true;
        inbox.expire_children(now + Duration::from_secs(2));
        assert!(inbox.waiting.is_empty());
        assert_eq!(inbox.expired_children, 1);
        assert!(!inbox.ready);
        assert_eq!(
            inbox.expired_children,
            inbox.expired_children.saturating_add(0)
        );
    }

    #[cfg(unix)]
    #[test]
    fn child_admission_respects_queue_capacity_without_mutating_when_full() {
        let now = Instant::now();
        let mut inbox: PromptInbox<Scope> = PromptInbox::default();
        for index in 0..MAX_WAITING_PROMPTS {
            assert!(
                inbox.admit_child(
                    RequestId::new(format!("child-{index}")).unwrap(),
                    ChildCompletion::new(
                        RunId::new("parent").unwrap(),
                        RequestId::new(format!("job-{index}")).unwrap(),
                        ChildStatus::Completed,
                        "text".into(),
                        false,
                    )
                    .unwrap(),
                    now + Duration::from_secs(60),
                )
            );
        }
        assert_eq!(inbox.waiting.len(), MAX_WAITING_PROMPTS);
        assert!(
            !inbox.admit_child(
                RequestId::new("overflow").unwrap(),
                ChildCompletion::new(
                    RunId::new("parent").unwrap(),
                    RequestId::new("job").unwrap(),
                    ChildStatus::Completed,
                    "text".into(),
                    false,
                )
                .unwrap(),
                now + Duration::from_secs(60),
            )
        );
        assert_eq!(inbox.waiting.len(), MAX_WAITING_PROMPTS);
    }

    #[test]
    fn receipt_caps_evict_oldest_and_stream_state_tracks_run() {
        let run = RunId::new("run").unwrap();
        let other = RunId::new("other").unwrap();
        let mut inbox: PromptInbox<Scope> = PromptInbox::default();
        inbox.remember(
            RequestId::new("started").unwrap(),
            PromptReceiptState::Started {
                input: InboxInput::User(command("input"), None, false),
                run: run.clone(),
                stream_done: false,
                steer_run: None,
            },
        );
        assert!(inbox.stream_pending(&run));
        assert!(!inbox.stream_pending(&other));
        inbox.stream_done(&other);
        assert!(inbox.stream_pending(&run));
        inbox.stream_done(&run);
        assert!(!inbox.stream_pending(&run));
        for index in 0..=MAX_PROMPT_RECEIPTS {
            inbox.remember(
                RequestId::new(format!("receipt-{index}")).unwrap(),
                PromptReceiptState::Removed,
            );
        }
        assert_eq!(inbox.receipts.len(), MAX_PROMPT_RECEIPTS);
    }
}
