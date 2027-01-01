//! Experimental single-executable entry point. Each mode owns its own I/O.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::io::IsTerminal;
use std::process::ExitCode;

const USAGE: &str = "\
Usage: nxa [tui|server|headless|run] [ARGS...]
  tui                 Start the terminal UI (default in an interactive terminal)
  server              Serve HTTP and the embedded Web client on loopback
  run PROMPT          Submit one prompt to the configured model (no tools)
  headless --stdio    Serve the interactive protocol over stdin/stdout
  -h, --help          Print this help
  -V, --version       Print the version";

fn usage() {
    println!("{USAGE}");
    #[cfg(any(
        target_os = "macos",
        target_os = "linux",
        all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
    ))]
    println!("  sessions            List, inspect or prune history (sessions --help)");
    #[cfg(unix)]
    println!("  headless --peer-stdio  Check a private peer transport (experimental, no tools)");
    #[cfg(unix)]
    println!(
        "  headless --peer-history PRINCIPAL INSTALLATION EPOCH STORE PROJECT SESSION GENERATION  Inspect one saved revision over private pipes"
    );
    #[cfg(unix)]
    println!("  config              Run the paired configuration wizard when installed");
}

#[cfg(any(
    target_os = "macos",
    target_os = "linux",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
fn confirmed(prompt: &str) -> bool {
    eprintln!("{prompt} Type yes:");
    let mut input = String::new();
    std::io::stdin().is_terminal()
        && std::io::stdin().read_line(&mut input).is_ok()
        && input.trim() == "yes"
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn sessions_selector_usage() -> &'static str {
    "[--store DIR] (default: the platform private history directory)"
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn sessions_selector_usage() -> &'static str {
    "--project DIR"
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn sessions_version_is_valid(value: &str) -> bool {
    value
        .split_once(':')
        .is_some_and(|(a, b)| a.parse::<u64>().is_ok() && b.parse::<u64>().is_ok())
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
fn sessions_version_is_valid(value: &str) -> bool {
    let mut parts = value.splitn(3, ':');
    let (Some(generation), Some(offset), Some(scope)) = (parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    parts.next().is_none()
        && generation.parse::<u64>().is_ok()
        && offset.parse::<u64>().is_ok()
        && scope.strip_prefix("w6-").is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

#[cfg(any(
    target_os = "macos",
    target_os = "linux",
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
fn sessions(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let mut store = None;
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let mut project = None;
    let mut dry = false;
    let mut yes = false;
    let print_usage = || {
        eprintln!(
            "Usage: nxa sessions COMMAND {}
  list [--cursor TOKEN] [--limit N] [--json]
  records ID [--after N] [--limit N] [--json]
  delete-records ID --seq N,... [--dry-run | --yes --if-version VERSION]",
            sessions_selector_usage()
        );
    };
    let help = || {
        print_usage();
        ExitCode::SUCCESS
    };
    let usage = || {
        print_usage();
        ExitCode::from(2)
    };
    let command = args.next();
    let command = command.as_deref().and_then(|s| s.to_str());
    let mut id = None;
    let mut cursor = None;
    let mut limit = None;
    let mut after = None;
    let mut json = false;
    let mut seq = None;
    let mut version = None;
    let delete = command == Some("delete-records");
    match command {
        Some("list") => {}
        Some("records" | "delete-records") => {
            let Some(raw) = args.next().and_then(|s| s.into_string().ok()) else {
                return usage();
            };
            if matches!(raw.as_str(), "-h" | "--help") {
                return help();
            }
            let Ok(session) = nxa_core::SessionId::new(raw) else {
                return usage();
            };
            id = Some(session);
        }
        Some("--help" | "-h") => return help(),
        _ => return usage(),
    }
    while let Some(arg) = args.next() {
        match arg.to_str() {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            Some("--store") if store.is_none() => match args.next() {
                Some(dir) if !dir.is_empty() => store = Some(std::path::PathBuf::from(dir)),
                _ => return usage(),
            },
            #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
            Some("--project") if project.is_none() => match args.next() {
                Some(dir) if !dir.is_empty() => project = Some(std::path::PathBuf::from(dir)),
                _ => return usage(),
            },
            Some("--dry-run") if delete && !yes && !dry => dry = true,
            Some("--yes") if delete && !dry && !yes => yes = true,
            Some("--json") if matches!(command, Some("list" | "records")) && !json => json = true,
            Some("--limit") if matches!(command, Some("list" | "records")) && limit.is_none() => {
                limit = args
                    .next()
                    .and_then(|s| s.to_str()?.parse::<usize>().ok())
                    .filter(|n| (1..=1024).contains(n));
                if limit.is_none() {
                    return usage();
                }
            }
            Some("--after") if command == Some("records") && after.is_none() => {
                after = args.next().and_then(|s| s.to_str()?.parse::<u64>().ok());
                if after.is_none() {
                    return usage();
                }
            }
            Some("--cursor") if command == Some("list") && cursor.is_none() => {
                cursor = args
                    .next()
                    .and_then(|s| nxa_core::store::SessionCursor::decode(s.to_str()?));
                if cursor.is_none() {
                    return usage();
                }
            }
            Some("--seq") if delete && seq.is_none() => {
                seq = args.next().and_then(|s| {
                    s.to_str()?
                        .split(',')
                        .map(|v| v.parse::<u64>().ok().filter(|n| *n != 0))
                        .collect::<Option<Vec<_>>>()
                });
                if seq.is_none() {
                    return usage();
                }
            }
            Some("--if-version") if delete && version.is_none() => {
                version = args
                    .next()
                    .and_then(|s| s.into_string().ok())
                    .filter(|value| sessions_version_is_valid(value));
                if version.is_none() {
                    return usage();
                }
            }
            Some("--help" | "-h") => return help(),
            _ => return usage(),
        }
    }
    if delete && (seq.is_none() || yes != version.is_some()) {
        return usage();
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let Some(root) = store.or_else(nxa_session::default_data_dir) else {
        return usage();
    };
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let Some(project) = project else {
        return usage();
    };
    let run = || {
        let limit = limit.unwrap_or(50);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let mode = if delete && !dry {
                nxa_session::UnixStoreMode::Maintenance
            } else {
                nxa_session::UnixStoreMode::Inspect
            };
            let store = nxa_session::DirectorySessionStore::open_unix(&root, mode)?;
            let Some(id) = id.as_ref() else {
                return store.session_metadata_page(cursor.as_ref(), limit);
            };
            let Some(seq) = seq.as_deref() else {
                return store.records(id, after.unwrap_or(0), limit);
            };
            if yes || dry {
                return store.delete_records(id, seq, version.as_deref());
            }
            let preview = store.delete_records(id, seq, None)?;
            eprintln!("{preview}");
            if !confirmed("Delete these source records?") {
                return Ok(preview);
            }
            store.delete_records(id, seq, preview["version"].as_str())
        }
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        {
            let open_error = |error: nxa_bootstrap::BootstrapError| match error {
                nxa_bootstrap::BootstrapError::SessionStoreUnavailable { detail } => {
                    nxa_core::AgentError::new(
                        nxa_core::ErrorCategory::StorageFailure,
                        detail,
                        nxa_core::RetryGuidance::DoNotRetry,
                    )
                    .expect("store diagnostic")
                }
                _ => nxa_core::AgentError::new(
                    nxa_core::ErrorCategory::StorageFailure,
                    "session store is unavailable",
                    nxa_core::RetryGuidance::DoNotRetry,
                )
                .expect("store diagnostic"),
            };
            if delete && !dry {
                let mut store = nxa_bootstrap::open_windows_managed_history(
                    &project,
                    nxa_bootstrap::WindowsHistoryMode::Maintenance,
                )
                .map_err(open_error)?;
                let id = id.as_ref().expect("delete requires a session ID");
                let seq = seq.as_deref().expect("delete requires sequences");
                if yes {
                    return store.delete_records(id, seq, version.as_deref());
                }
                let preview = store.delete_records(id, seq, None)?;
                eprintln!("{preview}");
                if !confirmed("Delete these source records?") {
                    return Ok(preview);
                }
                return store.delete_records(id, seq, preview["version"].as_str());
            }
            let inspection =
                nxa_bootstrap::open_windows_managed_inspection(&project).map_err(open_error)?;
            let Some(id) = id.as_ref() else {
                return inspection.session_metadata_page(cursor.as_ref(), limit);
            };
            let Some(seq) = seq.as_deref() else {
                return inspection.records(id, after.unwrap_or(0), limit);
            };
            inspection.preview_delete(id, seq, version.as_deref())
        }
    };
    match run() {
        Ok(value) => {
            if delete && !dry && value["applied"] != true {
                return ExitCode::FAILURE;
            }
            if json || delete {
                println!("{value}")
            } else {
                println!("{value:#}")
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("nxa sessions: {}", e.message());
            ExitCode::FAILURE
        }
    }
}

#[cfg(unix)]
fn config(args: impl Iterator<Item = OsString>) -> ExitCode {
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    // Resolve symlinks so a shell entry outside the bundle still uses the
    // wizard next to this executable, not a different installation on PATH.
    let error = match std::env::current_exe().and_then(|exe| exe.canonicalize()) {
        Ok(executable) => Command::new(executable.with_file_name("nxa-config-multicall"))
            .args(args)
            .exec(),
        Err(error) => error,
    };
    eprintln!("nxa config: could not start the bundled configuration wizard: {error}");
    ExitCode::from(127)
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if command.is_none() {
        #[cfg(feature = "tui")]
        if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
            nxa_tui::cli::run_with_catalog(&["nxa tui".into()], nxa_headless::preset_models);
            return ExitCode::SUCCESS;
        }
        usage();
        return ExitCode::SUCCESS;
    }
    match command.as_deref().and_then(|arg| arg.to_str()) {
        #[cfg(any(
            target_os = "macos",
            target_os = "linux",
            all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
        ))]
        Some("sessions") => sessions(args),
        Some("headless") => nxa_headless::cli::run(args),
        Some("run") => nxa_headless::one_shot::run(args),
        #[cfg(unix)]
        Some("config") => config(args),
        Some(command @ ("tui" | "server")) => {
            let mut argv = vec![format!("nxa {command}")];
            for arg in args {
                match OsString::into_string(arg) {
                    Ok(text) => argv.push(text),
                    Err(_) => {
                        eprintln!("nxa {command}: arguments must be UTF-8");
                        return ExitCode::from(2);
                    }
                }
            }
            if command == "tui" {
                #[cfg(feature = "tui")]
                {
                    nxa_tui::cli::run_with_catalog(&argv, nxa_headless::preset_models);
                    ExitCode::SUCCESS
                }
                #[cfg(not(feature = "tui"))]
                {
                    let _ = argv;
                    eprintln!("nxa tui: unavailable in this build");
                    ExitCode::from(2)
                }
            } else {
                nxa_server::cli::run(&argv);
                ExitCode::SUCCESS
            }
        }
        Some("-h" | "--help") if args.next().is_none() => {
            usage();
            ExitCode::SUCCESS
        }
        Some("-V" | "--version") if args.next().is_none() => {
            println!("nxa {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
