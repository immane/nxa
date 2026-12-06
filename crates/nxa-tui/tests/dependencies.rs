//! Dependency gate for the Stage 3 client/implementation split.
//!
//! The production TUI component must not depend on runtime, provider, tool,
//! store, bootstrap or fake implementations when the optional in-process
//! backend is disabled.

const FORBIDDEN: &[&str] = &[
    "nxa-runtime",
    "nxa-openai",
    "nxa-tools",
    "nxa-session",
    "nxa-container",
    "nxa-fakes",
    "nxa-bootstrap",
    "nxa-tui-local",
];

#[test]
fn no_implementation_crates_without_default_features() {
    let manifest = env!("CARGO_MANIFEST_DIR");
    let output = std::process::Command::new(env!("CARGO"))
        .args([
            "tree",
            "-p",
            "nxa-tui",
            "--no-default-features",
            "-e",
            "normal",
            "--prefix",
            "none",
            "--locked",
            "--offline",
        ])
        .current_dir(manifest)
        .output()
        .expect("cargo tree runs");
    assert!(
        output.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let graph = String::from_utf8_lossy(&output.stdout);
    let mut found: Vec<&str> = graph
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| FORBIDDEN.contains(name))
        .collect();
    found.sort_unstable();
    found.dedup();
    assert!(
        found.is_empty(),
        "nxa-tui --no-default-features depends on implementation crates: {found:?}\n{graph}"
    );
    assert!(
        graph.contains("nxa-frontend"),
        "the backend-neutral frontend crate must remain in the client graph:\n{graph}"
    );
}
