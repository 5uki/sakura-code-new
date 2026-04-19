//! `sakura` binary entry point.

use clap::Parser;

use sakura_cli::cli::Cli;
use sakura_cli::commands;

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    match commands::dispatch(cli).await {
        Ok(()) => {}
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
    }
}
