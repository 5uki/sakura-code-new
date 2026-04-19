//! `xtask` — developer-experience commands for Sakura Code.
//!
//! Invoked via the alias `cargo xtask <cmd>` (see `.cargo/config.toml`).

use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};

mod check_dag;
mod check_invariants;
mod size;

#[derive(Parser, Debug)]
#[command(name = "xtask", about = "Sakura Code developer commands")]
struct Cli {
    #[command(subcommand)]
    cmd: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Run `cargo build` for the given profile.
    Build {
        #[arg(long, value_enum, default_value = "default")]
        profile: Profile,
    },
    /// Run `cargo fmt --check`, `cargo clippy`, `cargo test`.
    Check,
    /// Walk the workspace crate graph and fail on cycles or architecture
    /// violations (e.g. `sakura-agent` depending on `sakura-pipeline`).
    CheckDag,
    /// Run the invariants test suite (validates the four invariant enums).
    CheckInvariants,
    /// Report the release-binary size for the given profile.
    Size {
        #[arg(long, value_enum, default_value = "default")]
        profile: Profile,
    },
}

#[derive(ValueEnum, Debug, Clone, Copy)]
#[value(rename_all = "lower")]
pub(crate) enum Profile {
    Core,
    Default,
    Full,
}

impl Profile {
    pub(crate) fn cargo_args(self) -> Vec<&'static str> {
        match self {
            Profile::Core => vec!["--no-default-features"],
            Profile::Default => vec![],
            Profile::Full => vec!["--all-features"],
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("xtask error: {err:#}");
            ExitCode::from(1)
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.cmd {
        Command::Build { profile } => run_build(profile),
        Command::Check => run_check(),
        Command::CheckDag => check_dag::run(),
        Command::CheckInvariants => check_invariants::run(),
        Command::Size { profile } => size::run(profile),
    }
}

fn run_build(profile: Profile) -> Result<()> {
    use std::process::Command as Cmd;
    let mut c = Cmd::new("cargo");
    c.arg("build").arg("--release");
    for a in profile.cargo_args() {
        c.arg(a);
    }
    let status = c.status()?;
    anyhow::ensure!(status.success(), "cargo build failed: {status}");
    Ok(())
}

fn run_check() -> Result<()> {
    use std::process::Command as Cmd;

    for (desc, args) in [
        ("cargo fmt --check", vec!["fmt", "--all", "--", "--check"]),
        (
            "cargo clippy",
            vec![
                "clippy",
                "--all-targets",
                "--all-features",
                "--",
                "-D",
                "warnings",
            ],
        ),
        ("cargo test", vec!["test", "--all-features"]),
    ] {
        eprintln!("==> {desc}");
        let status = Cmd::new("cargo").args(&args).status()?;
        anyhow::ensure!(status.success(), "{desc} failed: {status}");
    }
    Ok(())
}
