use clap::Parser;
use link::cli::{self, Cli};

fn main() {
    // Ultra-lean Tokio runtime: 2 worker threads + compact 512 KiB thread stacks to stay well under 10 MB RSS!
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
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
