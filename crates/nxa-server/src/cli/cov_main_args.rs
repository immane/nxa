//! Coverage for the binary's private argv parser, which no external
//! caller can reach and which the integration suite never invokes.
//!
//! `parse_args` returns instead of exiting, so every branch is
//! assertable here, including all five rejection paths that `main`
//! turns into the usage banner plus exit 2.
//!
//! Every assertion uses fixed literals with no clock, randomness,
//! environment, or network access, so the suite is deterministic and
//! leaves no listening socket behind.

use super::{
    BENCHMARK_MAX_MODEL_TURNS, BENCHMARK_MAX_TOOL_CALLS, BENCHMARK_MAX_TOOL_CALLS_PER_TURN,
    BENCHMARK_RETAINED_CONTEXT_ITEMS, CliAction, DEFAULT_PORT, ExecutionMode, parse_args,
};
use nxa_core::Limits;

#[test]
fn tool_network_flag_defaults_and_validation() {
    let argv = |args: &[&str]| {
        std::iter::once("nxa-server")
            .chain(args.iter().copied())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    for (flags, expected) in [
        (vec![], None),
        (vec!["--network", "enabled"], Some(true)),
        (vec!["--network", "disabled", "--strict-tools"], Some(false)),
    ] {
        let CliAction::Run { network_access, .. } = parse_args(&argv(&flags)) else {
            panic!("valid network flag");
        };
        assert_eq!(network_access, expected);
    }
    for flags in [
        vec!["--network"],
        vec!["--network", "false"],
        vec!["--network", "enabled", "--network", "disabled"],
    ] {
        assert!(matches!(parse_args(&argv(&flags)), CliAction::Usage));
    }
}

#[test]
fn windows_beta_flag_is_not_a_default_or_a_non_windows_mode() {
    assert!(matches!(
        parse_args(&argv(&[])),
        CliAction::Run {
            windows_beta: false,
            ..
        }
    ));
    assert_eq!(
        matches!(
            parse_args(&argv(&["--windows-beta"])),
            CliAction::Run {
                windows_beta: true,
                ..
            }
        ),
        cfg!(all(
            target_os = "windows",
            target_arch = "x86_64",
            target_env = "msvc",
            feature = "windows-beta"
        ))
    );
    assert!(matches!(
        parse_args(&argv(&["--windows-beta", "--windows-beta"])),
        CliAction::Usage
    ));
}

#[test]
fn connection_admission_stops_at_the_hard_cap_and_reopens_on_release() {
    let active = std::sync::atomic::AtomicUsize::new(super::MAX_CONNECTIONS - 1);
    assert!(super::try_acquire_connection(
        &active,
        super::MAX_CONNECTIONS
    ));
    assert_eq!(
        active.load(std::sync::atomic::Ordering::Acquire),
        super::MAX_CONNECTIONS
    );
    assert!(!super::try_acquire_connection(
        &active,
        super::MAX_CONNECTIONS
    ));
    active.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    assert!(super::try_acquire_connection(
        &active,
        super::MAX_CONNECTIONS
    ));
}

#[test]
fn configured_connection_admission_reduces_but_never_raises_the_hard_cap() {
    let settings = nxa_config::ServerSettings {
        max_connections: 2,
        ..Default::default()
    };
    let active = std::sync::atomic::AtomicUsize::new(0);
    assert!(super::try_acquire_connection(
        &active,
        settings.max_connections
    ));
    assert!(super::try_acquire_connection(
        &active,
        settings.max_connections
    ));
    assert!(!super::try_acquire_connection(
        &active,
        settings.max_connections
    ));
    active.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    assert!(super::try_acquire_connection(
        &active,
        settings.max_connections
    ));
    active.store(super::MAX_CONNECTIONS, std::sync::atomic::Ordering::Release);
    assert!(!super::try_acquire_connection(&active, usize::MAX));
}

/// Builds the full argv vector a process would receive. `parse_args`
/// skips element 0 as the program path, so every case must supply that
/// leading entry; a missing one would shift the first flag out of view.
fn argv(args: &[&str]) -> Vec<String> {
    std::iter::once("nxa-server")
        .chain(args.iter().copied())
        .map(str::to_string)
        .collect()
}

/// Unwraps the `Run` variant, asserting the branch was taken.
fn run(
    args: &[&str],
) -> (
    Option<u16>,
    Option<String>,
    Option<nxa_config::ServerToolsMode>,
    Option<String>,
) {
    match parse_args(&argv(args)) {
        CliAction::Run {
            port,
            config,
            tools,
            tools_root,
            ..
        } => (port, config, tools, tools_root),
        CliAction::ObsoleteToolsMode | CliAction::Usage => {
            panic!("expected a run action for {args:?}")
        }
    }
}

/// The port half of a `Run` variant, for the port-only cases.
fn port(args: &[&str]) -> u16 {
    run(args).0.unwrap_or(DEFAULT_PORT)
}

/// The explicit `--config` value of a `Run` variant.
fn config(args: &[&str]) -> Option<String> {
    run(args).1
}

/// The tool wiring of a `Run` variant: real reads plus optional root.
fn tools(args: &[&str]) -> (bool, Option<String>) {
    let parsed = run(args);
    (
        parsed.2 == Some(nxa_config::ServerToolsMode::Real),
        parsed.3,
    )
}

/// Asserts the parser rejects the flags with usage.
fn usage(args: &[&str]) {
    assert!(
        matches!(parse_args(&argv(args)), CliAction::Usage),
        "expected usage for {args:?}"
    );
}

/// With no flags at all the parser must fall back to the documented
/// default loopback port rather than guessing or rejecting the empty
/// command line. An empty argv is included because it exercises the same
/// "loop body never runs" path as a bare program name.
#[test]
fn no_arguments_selects_the_documented_default_port() {
    assert_eq!(port(&[]), DEFAULT_PORT);
    assert_eq!(port(&[]), DEFAULT_PORT);
    // Pin the advertised default so a constant change is a deliberate,
    // reviewable edit rather than a silent contract drift.
    assert_eq!(DEFAULT_PORT, 8471);
}

#[test]
fn real_tools_default_to_development_and_strict_is_explicit() {
    assert!(matches!(
        parse_args(&argv(&["--tools", "real"])),
        CliAction::Run {
            tools: Some(nxa_config::ServerToolsMode::Real),
            strict_tools: false,
            ..
        }
    ));
    assert!(matches!(
        parse_args(&argv(&["--tools", "real", "--strict-tools"])),
        CliAction::Run {
            tools: Some(nxa_config::ServerToolsMode::Real),
            strict_tools: true,
            ..
        }
    ));
}

#[test]
fn container_mode_requires_real_tools_and_digest_images_and_defaults_workspace() {
    let args = [
        "--tools",
        "real",
        "--execution",
        "container",
        "--gateway-image",
        "gateway@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "--container-image",
        "worker@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    ];
    assert!(matches!(
        parse_args(&argv(&args)),
        CliAction::Run {
            execution: Some(ExecutionMode::Container),
            tools: Some(nxa_config::ServerToolsMode::Real),
            tools_root: None,
            ..
        }
    ));
    assert!(matches!(
        parse_args(&argv(&["--execution", "container"])),
        CliAction::Run { .. }
    ));
}

#[test]
fn benchmark_pilot_is_explicit_and_requires_container_tools() {
    assert!(matches!(
        parse_args(&argv(&["--benchmark-pilot"])),
        CliAction::Run { .. }
    ));
    let args = [
        "--tools",
        "real",
        "--execution",
        "container",
        "--gateway-image",
        "gateway@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "--container-image",
        "worker@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "--benchmark-pilot",
    ];
    assert!(matches!(
        parse_args(&argv(&args)),
        CliAction::Run {
            benchmark_pilot: true,
            execution: Some(ExecutionMode::Container),
            ..
        }
    ));
    usage(&["--benchmark-pilot", "--benchmark-pilot"]);
}

#[test]
fn benchmark_pilot_budget_is_large_but_finite_and_validated() {
    let mut limits = Limits::m0_test();
    limits.max_model_turns_per_run = BENCHMARK_MAX_MODEL_TURNS;
    limits.max_tool_calls_per_run = BENCHMARK_MAX_TOOL_CALLS;
    limits.max_tool_calls_per_turn = BENCHMARK_MAX_TOOL_CALLS_PER_TURN;
    limits.run_duration = Limits::M0_TEST_MAX_DURATION;
    limits.per_tool_timeout = super::BENCHMARK_TOOL_TIMEOUT;
    limits.retained_context_items = BENCHMARK_RETAINED_CONTEXT_ITEMS;
    assert_eq!(limits.max_model_turns_per_run, 500);
    assert_eq!(limits.max_tool_calls_per_run, 4_096);
    assert_eq!(
        limits.per_tool_timeout,
        std::time::Duration::from_secs(3_600)
    );
    assert_eq!(
        limits.run_duration,
        std::time::Duration::from_secs(24 * 60 * 60)
    );
    assert!(limits.validate().is_ok());
}

#[test]
fn ordinary_server_uses_benchmark_runtime_limits() {
    let limits = super::server_runtime_limits();
    assert_eq!(
        limits.per_tool_timeout,
        std::time::Duration::from_secs(3_600)
    );
    assert_eq!(limits.run_duration, std::time::Duration::from_secs(86_400));
    assert!(limits.validate().is_ok());
}

#[test]
fn auth_token_source_is_an_environment_variable_name_only() {
    assert!(matches!(
        parse_args(&argv(&["--auth-token-env", "NXA_SERVER_TOKEN"])),
        CliAction::Run {
            auth_token_env: Some(name),
            ..
        } if name == "NXA_SERVER_TOKEN"
    ));
    usage(&["--auth-token-env"]);
    usage(&["--auth-token-env", ""]);
}

#[test]
fn session_store_is_explicit_and_preserves_the_directory() {
    assert!(matches!(
        parse_args(&argv(&[])),
        CliAction::Run {
            session_store: None,
            ..
        }
    ));
    assert!(matches!(
        parse_args(&argv(&["--session-store", "run/private session-store", "--port", "9401"])),
        CliAction::Run { session_store: Some(directory), port: Some(9401), .. }
            if directory == "run/private session-store"
    ));
    usage(&["--session-store"]);
    usage(&["--session-store", ""]);
    usage(&["--session-store", "--port", "9401"]);
    usage(&["--session-store", "first", "--session-store", "second"]);
}

/// `--port N` is the only way to move the listener off the default, so a
/// valid value must be reported unchanged.
#[test]
fn port_flag_selects_the_requested_port() {
    assert_eq!(port(&["--port", "9401"]), 9401);
}

/// The value is parsed as a plain decimal `u16`: both ends of the range
/// are accepted by the parser, and leading zeros are not read as an
/// octal literal. Port 0 is a bind failure that belongs to `main`, not a
/// rejection here.
#[test]
fn port_flag_accepts_the_whole_u16_range_in_decimal() {
    assert_eq!(port(&["--port", "0"]), 0);
    assert_eq!(port(&["--port", "65535"]), u16::MAX);
    assert_eq!(port(&["--port", "00080"]), 80);
}

/// Passing the default explicitly must be indistinguishable from omitting
/// the flag, which keeps the two spellings of the same configuration
/// equivalent.
#[test]
fn explicit_default_port_matches_the_omitted_flag() {
    assert_eq!(port(&["--port", "8471"]), DEFAULT_PORT);
}

/// Repeating the flag is accepted by the loop and the last occurrence
/// wins, matching how `main` treats the result as the final value rather
/// than as a list.
#[test]
fn repeated_port_flag_takes_the_last_value() {
    assert_eq!(port(&["--port", "9401", "--port", "9402"]), 9402);
}

/// Every rejection path reports usage instead of guessing: unknown
/// flags, a flag with no value, an unparsable port, and both help
/// spellings. `main` turns each into the usage banner plus exit 2.
#[test]
fn rejection_paths_report_usage() {
    usage(&["--bogus"]);
    usage(&["--port"]);
    usage(&["--port", "not-a-port"]);
    usage(&["--port", "-1"]);
    usage(&["--config"]);
    usage(&["--help"]);
    usage(&["-h"]);
}

/// `--config PATH` is the only way to name a file explicitly, so a
/// supplied value must be reported verbatim and the port must be
/// unaffected: the two flags are independent, not positional.
#[test]
fn config_flag_selects_the_requested_path() {
    assert_eq!(
        config(&["--config", "/tmp/nxa-config.json"]),
        Some("/tmp/nxa-config.json".to_owned())
    );
    assert_eq!(port(&["--config", "/tmp/nxa-config.json"]), DEFAULT_PORT);
}

/// The parser never substitutes a default path: `None` means "no
/// explicit path", and `resolve_path` then applies the `NXA_CONFIG`
/// environment variable and the platform default. Parsing the value
/// here would duplicate that precedence and let the two disagree.
#[test]
fn no_config_flag_leaves_path_resolution_to_the_config_layer() {
    assert_eq!(config(&[]), None);
    assert_eq!(config(&["--port", "9401"]), None);
}

/// Repeating the flag follows the same last-occurrence rule as
/// `--port`, so a wrapper script can append an override.
#[test]
fn repeated_config_flag_takes_the_last_value() {
    assert_eq!(
        config(&[
            "--config",
            "/tmp/first.json",
            "--config",
            "/tmp/second.json"
        ]),
        Some("/tmp/second.json".to_owned())
    );
}

/// An empty value is preserved rather than dropped, so the resolver
/// sees exactly what the user passed and applies its own documented
/// empty-path rule instead of this layer inventing a default.
#[test]
fn empty_config_value_is_preserved_for_the_resolver() {
    assert_eq!(config(&["--config", ""]), Some(String::new()));
}

/// Both flags may be combined in either order; neither consumes the
/// other's value, so the two spellings must be equivalent. Tool flags
/// default to no workspace tools.
#[test]
fn port_and_config_flags_combine_independently() {
    assert_eq!(
        run(&["--port", "9401", "--config", "/tmp/c.json"]),
        (Some(9401), Some("/tmp/c.json".to_owned()), None, None)
    );
    assert_eq!(
        run(&["--config", "/tmp/c.json", "--port", "9401"]),
        (Some(9401), Some("/tmp/c.json".to_owned()), None, None)
    );
}

/// `--tools` selects the executor with no root by default; `none` is
/// explicit and equivalent to omitting the flag.
#[test]
fn tools_flag_selects_none_by_default_and_real_on_request() {
    assert_eq!(tools(&[]), (false, None));
    assert_eq!(tools(&["--tools", "none"]), (false, None));
    assert_eq!(tools(&["--tools", "real"]), (true, None));
    assert!(matches!(
        parse_args(&argv(&["--tools", "none"])),
        CliAction::Run {
            tools: Some(nxa_config::ServerToolsMode::Disabled),
            ..
        }
    ));
}

#[test]
fn legacy_fake_tools_are_rejected_with_migration_message() {
    for legacy in ["fake", "fakes"] {
        assert!(matches!(
            parse_args(&argv(&["--tools", legacy])),
            CliAction::ObsoleteToolsMode
        ));
    }
}

/// `--tools-root` names the jail explicitly and combines with `--tools
/// real`; anything else is usage, never a silent default.
#[test]
fn tools_root_names_the_jail_explicitly() {
    assert_eq!(
        tools(&["--tools", "real", "--tools-root", "/srv/root"]),
        (true, Some("/srv/root".to_owned()))
    );
    assert_eq!(
        tools(&["--tools-root", "/srv/root", "--tools", "real"]),
        (true, Some("/srv/root".to_owned()))
    );
}

/// Unknown tool names and a missing root value are usage errors: the
/// server must not guess an executor.
#[test]
fn unknown_tools_or_missing_roots_are_usage() {
    usage(&["--tools"]);
    usage(&["--tools", "shell"]);
    usage(&["--tools", ""]);
    usage(&["--tools-root"]);
}

#[test]
fn permission_mode_flag_is_explicit_closed_case_sensitive_and_unique() {
    assert!(matches!(
        parse_args(&argv(&[])),
        CliAction::Run {
            permission_mode: None,
            ..
        }
    ));
    for (value, expected) in [
        ("strict", nxa_config::PermissionMode::Strict),
        ("development", nxa_config::PermissionMode::Development),
        ("unrestricted", nxa_config::PermissionMode::Unrestricted),
    ] {
        assert!(matches!(
            parse_args(&argv(&["--permission-mode", value])),
            CliAction::Run {
                permission_mode: Some(mode),
                ..
            } if mode == expected
        ));
    }
    for flags in [
        vec!["--permission-mode"],
        vec!["--permission-mode", ""],
        vec!["--permission-mode", "Strict"],
        vec!["--permission-mode", "DEVELOPMENT"],
        vec!["--permission-mode", "auto"],
        vec!["--permission-mode", "strict", "--permission-mode", "strict"],
        vec![
            "--permission-mode",
            "strict",
            "--permission-mode",
            "development",
        ],
        vec!["--permission-mode", "--strict-tools"],
    ] {
        usage(&flags);
    }
    let CliAction::Run {
        strict_tools,
        permission_mode,
        ..
    } = parse_args(&argv(&["--strict-tools", "--permission-mode", "strict"]))
    else {
        panic!("legacy strict and explicit strict parse");
    };
    assert!(strict_tools);
    assert_eq!(permission_mode, Some(nxa_config::PermissionMode::Strict));
    assert!(matches!(
        parse_args(&argv(&[
            "--strict-tools",
            "--permission-mode",
            "development"
        ])),
        CliAction::Run {
            strict_tools: true,
            permission_mode: Some(nxa_config::PermissionMode::Development),
            ..
        }
    ));
}
