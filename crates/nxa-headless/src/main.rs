#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    #[cfg(not(feature = "testing"))]
    use nxa_headless::cli::run;
    #[cfg(feature = "testing")]
    use nxa_headless::cli::run_fixture as run;
    run(std::env::args_os().skip(1))
}
