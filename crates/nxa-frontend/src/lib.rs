//! Backend-neutral interface for the terminal front end.
//!
//! The TUI client programs against these launch/selection types and event
//! streams. Concrete in-process and stdio backends implement the same
//! operations without leaking runtime, provider, tool, or store types into
//! the client crate.

#![forbid(unsafe_code)]

pub mod config;
pub mod selection;
pub mod skills;
pub mod transport;

pub use config::{
    ExecutionMode, SessionConfig, SharedUserConfig, UserConfigDocument, shared_user_config,
    user_config_snapshot,
};
pub use selection::{
    LiveHandle, LiveSelection, RunSelection, take_selection_for_run, wiring_notice,
};
pub use skills::skill_list_text;
pub use transport::{
    CONTROL_CAPACITY, DATA_CAPACITY, EventStreams, ORDERED_EVENT_BUFFER_CAPACITY,
    OrderedEventConsumer, event_is_live, is_control_payload,
};
