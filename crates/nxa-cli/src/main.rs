//! Experimental single-executable entry point. Each mode owns its own I/O.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::process::ExitCode;

const USAGE: &str = "\
Usage: nxa <tui|server|headless> [ARGS...]
  tui                 Start the terminal UI with its private stdio child
  server              Serve HTTP and the embedded Web client on loopback
  headless TASK       Run a scripted one-shot task
  headless --stdio    Serve the interactive protocol over stdin/stdout
  -h, --help          Print this help
  -V, --version       Print the version";

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("headless") => nxa_headless::cli::run(args),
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
                nxa_tui::cli::run_multicall(&argv);
            } else {
                nxa_server::cli::run(&argv);
            }
            ExitCode::SUCCESS
        }
        Some("-h" | "--help") if args.next().is_none() => {
            println!("{USAGE}");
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
