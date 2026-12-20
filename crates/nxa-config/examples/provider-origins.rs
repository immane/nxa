//! Prints the built-in HTTPS origins used by provider presets.
//!
//! The WebVM build consumes this output to generate the browser bridge
//! manifest allowlist from the same definitions nxa ships.

fn main() {
    for origin in nxa_config::presets::provider_bridge_origins() {
        println!("{origin}");
    }
}
