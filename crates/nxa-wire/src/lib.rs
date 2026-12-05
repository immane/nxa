//! Revision-1 interactive stdio wire codec.
//!
//! This crate is only the framing and JSON mapping between the command/event
//! boundary in `nxa-core` and the private pipe protocol. It owns no process,
//! runtime, terminal, or provider behavior.

#![forbid(unsafe_code)]

pub mod envelope;
pub mod event;
pub mod frame;

pub use envelope::{
    DecodeError, Frame, Limits, MAX_REQUEST_ID_BYTES, Op, ProtocolRange, WIRE_REVISION, WireError,
    decode, encode,
};
pub use event::{
    decode_agent_error, decode_command_response, decode_run_event, decode_snapshot,
    encode_agent_error, encode_command_response, encode_run_event, encode_snapshot, parse_reply,
    reply_name,
};
pub use frame::{FrameError, MAX_FRAME_BYTES, read_frame, write_frame};
