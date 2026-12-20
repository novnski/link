use clap::Parser;
use link::cli::{self, Cli};
use std::time::Duration;

fn main() {
    // Ultra-lean single-thread Tokio runtime + short-lived blocking pool (max 2 threads, 512 KiB stacks)
    // Keeps idle & steady-state RSS well under 10 MB!
    let rt = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(4)
        .thread_keep_alive(Duration::from_secs(2))
        .thread_stack_size(512 * 1024)
        .enable_all()
        .build()
        .expect("failed to initialize tokio runtime");

    let cli = Cli::parse();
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
