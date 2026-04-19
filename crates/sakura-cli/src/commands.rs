//! Top-level command dispatcher.
//!
//! Phase 0: every branch returns `CliError::NotImplemented`. Real handlers
//! are filled in starting Phase 1 (see `docs/13-implementation-plan.md §3`).

use crate::cli::{Cli, Command};
use crate::error::CliError;

pub async fn dispatch(cli: Cli) -> Result<(), CliError> {
    match cli.command {
        None => handle_repl_or_print(&cli),
        Some(Command::Plan(_)) => Err(CliError::NotImplemented("plan")),
        Some(Command::Start(_)) => Err(CliError::NotImplemented("start")),
        Some(Command::Status(_)) => Err(CliError::NotImplemented("status")),
        Some(Command::Cleanup(_)) => Err(CliError::NotImplemented("cleanup")),
        Some(Command::CreatePr(_)) => Err(CliError::NotImplemented("create-pr")),
        Some(Command::Resume(_)) => Err(CliError::NotImplemented("resume")),
        Some(Command::RetryPhase(_)) => Err(CliError::NotImplemented("retry-phase")),
        Some(Command::SkipPhase(_)) => Err(CliError::NotImplemented("skip-phase")),
        Some(Command::Task(_)) => Err(CliError::NotImplemented("task")),
        Some(Command::Session(_)) => Err(CliError::NotImplemented("session")),
        Some(Command::Plugin(_)) => Err(CliError::NotImplemented("plugin")),
        Some(Command::Skill(_)) => Err(CliError::NotImplemented("skill")),
        Some(Command::Mcp(_)) => Err(CliError::NotImplemented("mcp")),
        Some(Command::Config(_)) => Err(CliError::NotImplemented("config")),
        Some(Command::Bench(_)) => Err(CliError::NotImplemented("bench")),
        Some(Command::Doctor(_)) => Err(CliError::NotImplemented("doctor")),
        Some(Command::ClaudeCompat(_)) => Err(CliError::NotImplemented("claude-compat")),
        Some(Command::MigrateTrellis(_)) => Err(CliError::NotImplemented("migrate-trellis")),
        Some(Command::Reindex(_)) => Err(CliError::NotImplemented("reindex")),
    }
}

fn handle_repl_or_print(cli: &Cli) -> Result<(), CliError> {
    if cli.sdk {
        Err(CliError::NotImplemented("sdk"))
    } else if cli.print.is_some() {
        Err(CliError::NotImplemented("print"))
    } else {
        Err(CliError::NotImplemented("repl"))
    }
}
