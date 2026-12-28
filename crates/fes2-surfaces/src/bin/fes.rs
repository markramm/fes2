//! The `fes` binary. It calls `fes2_surfaces::run_cli` and exits with the code that returns.

fn main() {
    std::process::exit(fes2_surfaces::run_cli());
}
