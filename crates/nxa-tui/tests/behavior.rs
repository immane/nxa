//! Behavioral integration tests share one executable to avoid repeated linking.

mod cov_decisions;
mod cov_render;
mod cov_render_layout;
mod cov_sanitize;
mod cov_sanitize_edges;
mod cov_state_retention;
mod cov_state_sequences;
mod cov_state_viewport;
mod cov_terminal;
#[cfg(feature = "in-process")]
mod credential_env;
#[cfg(feature = "in-process")]
mod credential_startup;
mod demo_startup;
mod dependencies;
mod discovery_footer;
mod file_tool_presentation;
#[cfg(feature = "in-process")]
mod history_startup;
#[cfg(feature = "in-process")]
mod input_pressure;
#[cfg(feature = "in-process")]
mod pty_render;
#[cfg(feature = "in-process")]
mod startup_failure;
