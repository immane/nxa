//! Bind the scheduler's opaque skill key to the local tool catalog.
#[cfg(unix)]
pub use inbox::CHILD_RESULT_RETENTION;
pub use inbox::{
    Decision, MAX_PROMPT_RECEIPT_BYTES, MAX_PROMPT_RECEIPTS, MAX_WAITING_PROMPT_BYTES,
    MAX_WAITING_PROMPTS,
};
use nxa_schedule::inbox;
#[cfg(unix)]
pub use nxa_tools::skills::SkillId;
#[cfg(not(unix))]
pub type SkillId = std::convert::Infallible;

pub type InboxInput = inbox::InboxInput<SkillId>;
pub type PendingPrompt<S> = inbox::PendingPrompt<S, SkillId>;
pub type PromptInbox<S> = inbox::PromptInbox<S, SkillId>;
pub type PromptReceipt = inbox::PromptReceipt<SkillId>;
pub type PromptReceiptState = inbox::PromptReceiptState<SkillId>;
