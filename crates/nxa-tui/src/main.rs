#![forbid(unsafe_code)]

fn main() {
    nxa_tui::cli::run_standalone(&std::env::args().collect::<Vec<_>>());
}
