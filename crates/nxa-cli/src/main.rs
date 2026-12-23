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
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    println!("  sessions            List, inspect, prune or migrate history (sessions --help)");
    #[cfg(unix)]
    println!("  config              Run the paired configuration wizard when installed");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn confirmed(prompt: &str) -> bool {
    eprintln!("{prompt} Type yes:");
    let mut input = String::new();
    std::io::stdin().is_terminal()
        && std::io::stdin().read_line(&mut input).is_ok()
        && input.trim() == "yes"
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn sessions(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let mut store = None;
    #[cfg(target_os = "linux")]
    let mut server_store = None;
    let mut source = false;
    let mut dry = false;
    let mut yes = false;
    let usage = || {
        eprintln!(
            "Usage: nxa sessions COMMAND [--store DIR]
  list [--cursor TOKEN] [--limit N] [--json]
  records ID [--after N] [--limit N] [--json]
  delete-records ID --seq N,... [--dry-run | --yes --if-version GENERATION:OFFSET]
  migrate --from legacy-v5 [--dry-run | --yes]"
        );
        #[cfg(target_os = "linux")]
        eprintln!(
            "  Linux migration: add --server-store DIR to include a separate legacy Server store"
        );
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
        Some("migrate" | "list") => {}
        Some("records" | "delete-records") => {
            let Some(raw) = args.next().and_then(|s| s.into_string().ok()) else {
                return usage();
            };
            if matches!(raw.as_str(), "-h" | "--help") {
                usage();
                return ExitCode::SUCCESS;
            }
            let Ok(session) = nxa_core::SessionId::new(raw) else {
                return usage();
            };
            id = Some(session);
        }
        Some("--help" | "-h") => {
            usage();
            return ExitCode::SUCCESS;
        }
        _ => return usage(),
    }
    while let Some(arg) = args.next() {
        match arg.to_str() {
            #[cfg(target_os = "linux")]
            Some("--server-store") if command == Some("migrate") && server_store.is_none() => {
                match args.next() {
                    Some(dir) if !dir.is_empty() => {
                        server_store = Some(std::path::PathBuf::from(dir))
                    }
                    _ => return usage(),
                }
            }
            Some("--store") if store.is_none() => match args.next() {
                Some(dir) if !dir.is_empty() => store = Some(std::path::PathBuf::from(dir)),
                _ => return usage(),
            },
            Some("--from")
                if command == Some("migrate")
                    && !source
                    && args.next().as_deref() == Some(std::ffi::OsStr::new("legacy-v5")) =>
            {
                source = true
            }
            Some("--dry-run") if (delete || command == Some("migrate")) && !yes && !dry => {
                dry = true
            }
            Some("--yes") if (delete || command == Some("migrate")) && !dry && !yes => yes = true,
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
                version = args.next().and_then(|s| s.into_string().ok()).filter(|v| {
                    v.split_once(':')
                        .is_some_and(|(a, b)| a.parse::<u64>().is_ok() && b.parse::<u64>().is_ok())
                });
                if version.is_none() {
                    return usage();
                }
            }
            Some("--help" | "-h") => {
                usage();
                return ExitCode::SUCCESS;
            }
            _ => return usage(),
        }
    }
    if command == Some("migrate") && !source
        || delete && (seq.is_none() || yes != version.is_some())
    {
        return usage();
    }
    let custom = store.is_some();
    let Some(root) = store.or_else(nxa_session::default_data_dir) else {
        return usage();
    };
    if !source {
        let run = || {
            let store = nxa_session::DirectorySessionStore::inspect_unified(&root)?;
            let limit = limit.unwrap_or(50);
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
        };
        return match run() {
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
        };
    }
    let mut mapping = nxa_session::ProjectMapping {
        catalog: None,
        default_root: None,
    };
    if custom {
        mapping.catalog = Some(root.with_file_name("projects.json"));
    } else {
        let Ok(config) =
            nxa_config::load_tui_session_config(nxa_config::resolve_tui_config_path().as_deref())
        else {
            eprintln!("invalid TUI project configuration");
            return ExitCode::FAILURE;
        };
        mapping.catalog =
            nxa_config::default_path().map(|p| nxa_config::projects::path_near_config(&p));
        mapping.default_root = config.shared_default_project.map(Into::into);
    }
    let run = |dry| {
        #[cfg(target_os = "linux")]
        if let Some(server) = server_store.as_deref() {
            return nxa_session::migrate_with_server(&root, server, &mapping, dry)
                .map_err(|e| eprintln!("nxa sessions: {}", e.message()));
        }
        nxa_session::migrate_legacy(&root, &mapping, dry)
            .map_err(|e| eprintln!("nxa sessions: {}", e.message()))
    };
    if !yes {
        if run(true).is_err() {
            return ExitCode::FAILURE;
        }
        if dry {
            return ExitCode::SUCCESS;
        }
        eprintln!(
            "Close both clients. Migrate {} and back up old history?",
            root.display()
        );
        if !confirmed("Confirm migration.") {
            return ExitCode::FAILURE;
        }
    }
    if run(false).is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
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
        if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
            nxa_tui::cli::run_with_catalog(&["nxa tui".into()], nxa_headless::preset_models);
        } else {
            usage();
        }
        return ExitCode::SUCCESS;
    }
    match command.as_deref().and_then(|arg| arg.to_str()) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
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
                nxa_tui::cli::run_with_catalog(&argv, nxa_headless::preset_models);
            } else {
                nxa_server::cli::run(&argv);
            }
            ExitCode::SUCCESS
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
