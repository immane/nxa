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
    #[cfg(target_os = "macos")]
    println!("  sessions migrate --from legacy-v5 [--store DIR] [--dry-run | --yes]");
    #[cfg(unix)]
    println!("  config              Run the paired configuration wizard when installed");
}

#[cfg(target_os = "macos")]
fn sessions(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let mut store = None;
    let mut source = false;
    let mut dry = false;
    let mut yes = false;
    let usage = || {
        eprintln!("Usage: nxa sessions migrate --from legacy-v5 [--store DIR] [--dry-run | --yes]");
        ExitCode::from(2)
    };
    match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("migrate") => {}
        Some("--help" | "-h") => {
            usage();
            return ExitCode::SUCCESS;
        }
        _ => return usage(),
    }
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--store") if store.is_none() => match args.next() {
                Some(dir) if !dir.is_empty() => store = Some(std::path::PathBuf::from(dir)),
                _ => return usage(),
            },
            Some("--from")
                if !source && args.next().as_deref() == Some(std::ffi::OsStr::new("legacy-v5")) =>
            {
                source = true
            }
            Some("--dry-run") if !yes && !dry => dry = true,
            Some("--yes") if !dry && !yes => yes = true,
            Some("--help" | "-h") => {
                usage();
                return ExitCode::SUCCESS;
            }
            _ => return usage(),
        }
    }
    if !source {
        return usage();
    }
    let custom = store.is_some();
    let Some(root) = store.or_else(nxa_session::default_data_dir) else {
        return usage();
    };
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
            "Close both clients. Migrate {} and back up old TUI history? Type yes:",
            root.display()
        );
        let mut input = String::new();
        if !std::io::stdin().is_terminal()
            || std::io::stdin().read_line(&mut input).is_err()
            || input.trim() != "yes"
        {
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
        #[cfg(target_os = "macos")]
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
