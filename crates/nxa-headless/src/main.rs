#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    nxa_headless::cli::run(std::env::args_os().skip(1))
}
