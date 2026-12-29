//! `gripsack-conda`: see the library, which is all of it.

/// Static musl builds use jemalloc for allocation-heavy repodata JSON parsing
/// and Rattler SAT solving (#811).
#[cfg(target_env = "musl")]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

fn main() -> std::process::ExitCode {
    gripsack_conda_helper::serve()
}
