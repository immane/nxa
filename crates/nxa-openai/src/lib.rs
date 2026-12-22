//! `nxa-openai`: first-party HTTP provider protocol adapters.
//!
//! This crate owns the first REAL [`nxa_core::ProviderPort`]
//! implementation: it turns a [`nxa_core::ModelRequest`] into a configured
//! Chat Completions, OpenAI Responses, or Anthropic Messages exchange and maps
//! the reply back to normalized provider events. Protocol selection is
//! explicit in the provider profile and remains separate from direct/relay
//! routing.
//!
//! # Transport honesty
//!
//! - Blocking `std` I/O with timeouts derived from the live run deadline.
//!   Plain `http` endpoints go over direct TCP. HTTPS uses native TLS on
//!   macOS and Windows x64 MSVC, and `openssl s_client` elsewhere.
//!   Certificate and hostname verification are required; a
//!   verification failure is a `Protocol` error, never a silent downgrade.
//! - Requests send `stream: true` and parse each protocol's SSE terminal
//!   contract (Chat Completions `[DONE]`, Responses completion events, and
//!   Messages `message_stop`), including chunked framing. Plain JSON replies
//!   are also accepted. Text deltas are provisional; tool candidates are
//!   withheld until the authoritative terminal payload validates.
//! - Cancellation is observed before connecting, after connecting, and
//!   between read quanta; a cancelled call ends `Cancelled`, never
//!   half-ingested.
//! - Before provisional delivery, remote access failures retry at 1, 2, 5,
//!   10, 30, then 60-second intervals (remaining at 60 seconds), until success,
//!   cancellation, or the run deadline. Legacy contexts without a deadline
//!   receive a ten-minute call bound. Numeric `Retry-After` is a minimum delay;
//!   HTTP-date values are ignored. HTTP 300–599 responses retry except 400/413/422/431
//!   request validation failures; redirects are not followed. Locally invalid
//!   requests, unavailable/unsafe credentials, TLS verification failures, and
//!   resource/internal constraints remain terminal. Connection, write, read,
//!   and premature EOF failures retry only before any provisional event was
//!   delivered; subsequent recovery belongs to the runtime, not request replay.
//!   System DNS resolution and an in-flight TCP connect are blocking: runtime
//!   cancellation/deadline watchdogs retain ownership until that worker returns.
//! - Response bodies are capped; oversize replies fail `ResourceLimit`
//!   instead of allocating unboundedly. Malformed replies fail `Protocol`,
//!   transport failures fail `Protocol`, timeouts fail `Timeout`, and a
//!   missing credential fails `Authentication` before any socket opens.
//! - Unknown usage counters stay unknown, never zero. Invalid or incomplete
//!   tool proposals fail protocol validation rather than fabricating
//!   dispatchable work. Thinking traces that cannot be faithfully replayed
//!   by the selected protocol are rejected explicitly.
//!
//! # Item identities
//!
//! Replies carry one text block at most, published as
//! `item-0`, with calls numbered from `item-1`, so text and call keys can
//! never collide. Provider call ids round-trip verbatim as refs.
//!
//! # Dependency justification
//!
//! `nxa-core` supplies the port and event types. `nxa-config`
//! supplies provider profiles and credential references (values resolve at
//! use time). `serde_json` owns request encoding and response decoding.

#![forbid(unsafe_code)]
// `ProviderEvent` is the public, bounded adapter event union; protocol helpers
// use it as the error payload because partial events must be returned without
// a second error type. Boxing it would change the adapter contract rather than
// reduce the event actually crossing the runtime boundary.
#![allow(clippy::result_large_err)]

pub mod provider;

pub use provider::{OpenAiProvider, enable_timestamped_diagnostics};

/// Discover models only at a built-in origin. No inference request is made.
pub fn preset_models(
    preset: nxa_config::presets::ProviderPreset,
    token: &str,
) -> Result<Vec<String>, nxa_core::AgentError> {
    if preset.id == nxa_config::presets::FREE.id {
        return OpenAiProvider::free_catalog();
    }
    OpenAiProvider::new_for_protocol(
        preset.endpoint,
        nxa_config::CredentialRef::env_var("NXA_UNUSED").expect("static credential reference"),
        "catalog",
        preset.protocol,
    )
    .expect("static provider preset is valid")
    .list_models(token)
}
