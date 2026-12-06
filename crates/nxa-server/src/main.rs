#![forbid(unsafe_code)]

fn main() {
    nxa_server::cli::run(&std::env::args().collect::<Vec<_>>());
}
