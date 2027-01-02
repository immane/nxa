//! Coverage for the demo-or-live wiring: startup argument parsing,
//! per-run provider resolution with an injected credential lookup, and
//! real-reads root validation. No test touches the process environment
//! or the network: credentials arrive through explicit closures and the
//! live adapter is only ever constructed (endpoint parsing), never run.

mod events;
mod input;
mod startup;
mod streaming;

use super::*;

fn test_directory(purpose: &str) -> std::path::PathBuf {
    let nonce = SESSION_NONCE.fetch_add(1, Ordering::Relaxed);
    let directory =
        std::env::temp_dir().join(format!("nxa-tui-{purpose}-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("temporary directory created");
    directory
}

/// Builds the full argv vector a process would receive.
fn argv(args: &[&str]) -> Vec<String> {
    std::iter::once("nxa-tui")
        .chain(args.iter().copied())
        .map(str::to_string)
        .collect()
}

/// Unwraps the `Run` variant, asserting the branch was taken.
fn tools_root(args: &[&str]) -> Option<std::path::PathBuf> {
    match parse_startup_args(&argv(args)) {
        StartupAction::Run(parsed) => parsed.tools_root,
        StartupAction::Help | StartupAction::Usage => {
            panic!("expected a run action for {args:?}")
        }
    }
}

/// Asserts the parser rejects the flags with usage.
fn usage(args: &[&str]) {
    assert!(
        matches!(parse_startup_args(&argv(args)), StartupAction::Usage),
        "expected usage for {args:?}"
    );
}

/// A configured selection like the `configured` helper's, with the
/// credential lookup injected so no environment is touched.
fn selection_with(active_model: Option<&str>) -> LiveSelection {
    let mut config = UserConfig::default_config();
    let profile = nxa_config::ProviderProfile::new(
        "demo-provider",
        "Demo provider",
        nxa_config::AdapterKind::Direct,
        Some("https://example.invalid".to_owned()),
        nxa_config::CredentialRef::env_var("NXA_TUI_TEST_KEY")
            .expect("credential reference is valid"),
        "demo-model",
    )
    .expect("test provider profile is valid");
    config.add_provider(profile).expect("provider admits");
    let entry = nxa_config::ModelEntry::new("m0", "demo-provider", "demo-model")
        .expect("test model entry is valid");
    config.add_model(entry).expect("model admits");
    LiveSelection {
        config,
        config_path: None,
        provider_settings: Default::default(),
        active_model: active_model.map(str::to_owned),
        demo: true,
        pending_run: None,
        pending_run_id: None,
    }
}

fn report_config(
    settings: nxa_config::EffectiveSettings,
    execution: ExecutionMode,
    root: Option<&str>,
    strict_tools: bool,
) -> SessionConfig {
    let mut config = SessionConfig::local(
        shared_user_config(UserConfig::default_config(), None),
        settings,
        None,
    );
    config.tools_root = root.map(std::path::PathBuf::from);
    config.execution = execution;
    config.strict_tools = strict_tools;
    config
}
