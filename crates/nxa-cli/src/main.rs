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
  headless TASK       Run a scripted one-shot task
  headless --stdio    Serve the interactive protocol over stdin/stdout
  -h, --help          Print this help
  -V, --version       Print the version";

fn usage() {
    println!("{USAGE}");
    #[cfg(unix)]
    println!("  config              Run the paired configuration wizard when installed");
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
