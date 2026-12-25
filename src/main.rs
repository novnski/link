use clap::Parser;
use link::cli::{self, Cli};
use std::time::Duration;

#[cfg(target_os = "macos")]
fn compact_allocations() {
    use std::{env, os::unix::process::CommandExt, process::Command};
    if env::var_os("MallocSpaceEfficient").is_some()
        || env::var_os("LINK_MALLOC_BOOTSTRAPPED").is_some()
    {
        return;
    }
    if let Ok(executable) = env::current_exe() {
        let err = Command::new(executable)
            .args(env::args_os().skip(1))
            .env("MallocSpaceEfficient", "1")
            .env("LINK_MALLOC_BOOTSTRAPPED", "1")
            .exec();
        eprintln!("warning: could not enable compact allocator: {err}");
    }
}

fn main() {
    let cli = Cli::parse();
    #[cfg(target_os = "macos")]
    if matches!(cli.command, Some(cli::Commands::Serve(_))) {
        compact_allocations();
    }

    // Ultra-lean single-thread Tokio runtime + short-lived blocking pool (up to four threads, 2 MiB virtual stacks)
    // Reserve headroom for Rust frames and nested, stack-limited QuickJS calls.
    let rt = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(4)
        .thread_keep_alive(Duration::from_secs(2))
        .thread_stack_size(2 * 1024 * 1024)
        .enable_all()
        .build()
        .expect("failed to initialize tokio runtime");

    let exit_code = rt.block_on(async move {
        match cli::run(cli).await {
            Ok(()) => 0,
            Err(err) => {
                eprintln!("error: {err}");
                1
            }
        }
    });

    if exit_code != 0 {
        std::process::exit(exit_code);
    }
}
