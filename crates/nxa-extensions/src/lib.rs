//! Experimental extension control, observation and protocol helpers.
//!
//! This crate owns the transport-neutral extension domain: host-issued scoped
//! grants and receipts (including the optional durable ledger), bounded event
//! projection/reconnect decisions, and closed protocol parsing/error mapping.
//! Transport adapters still live with their owners (`nxa-server` for the
//! opt-in HTTP/SSE adapter; `nxa-headless` keeps its separate v1 stdio wire
//! profile and never installs this control plane).
#![forbid(unsafe_code)]

pub mod contribution;
pub mod control;
pub mod decision;
pub mod dynamic_tools;
pub mod execution_domain;
pub use nxa_core::hooks;
pub mod observation;
pub mod profiles;
pub mod protocol;
pub mod trusted_models;
