//! Revision-1 interactive stdio wire codec.
//!
//! This crate is only the framing and JSON mapping between the command/event
//! boundary in `nxa-core` and the private pipe protocol. It owns no process,
//! runtime, terminal, or provider behavior.

#![forbid(unsafe_code)]

pub mod catalog;
#[cfg(feature = "client")]
pub mod client;
pub mod config;
pub mod envelope;
pub mod event;
pub mod frame;

pub use catalog::{
    ProjectCompletion, SkillList, SkillListEntry, SkillPreview, decode_project_completion,
    decode_skill_list, decode_skill_preview, encode_project_completion, encode_skill_list,
    encode_skill_preview,
};
#[cfg(feature = "client")]
pub use client::{
    ClientError, HANDSHAKE_TIMEOUT, MAX_PENDING_REQUESTS, ReadyInfo, Reply, SESSION_EVENT_CAPACITY,
    SpawnOptions, StdioClient,
};
pub use config::{
    ConfigMode, ConfigModel, ConfigProvider, ConfigSnapshot, decode_config_snapshot,
    encode_config_snapshot,
};
pub use envelope::{
    DecodeError, ExecutionReport, Frame, Limits, MAX_REQUEST_ID_BYTES, Op, ProtocolRange,
    WIRE_REVISION, WireError, WorkspaceInfo, decode, encode,
};
pub use event::{
    decode_agent_error, decode_command_response, decode_run_event, decode_snapshot,
    encode_agent_error, encode_command_response, encode_run_event, encode_snapshot, parse_reply,
    reply_name,
};
pub use frame::{FrameError, MAX_FRAME_BYTES, read_frame, write_frame};
