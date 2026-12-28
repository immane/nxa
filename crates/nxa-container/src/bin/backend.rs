#![forbid(unsafe_code)]

fn main() -> std::io::Result<()> {
    if !std::env::args_os().skip(1).eq(["--stdio"]) {
        eprintln!("Usage: nxa-container-backend --stdio");
        std::process::exit(2);
    }
    nxa_container::serve()
}
