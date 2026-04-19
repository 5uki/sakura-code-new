//! clap `Parser` definitions — see `docs/11-cli-config.md §13` for the
//! authoritative schema.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Parser, Debug)]
#[command(name = "sakura", version, about = "Rust-native AI coding agent")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[arg(short, long, value_name = "PROMPT")]
    pub print: Option<String>,

    #[arg(long, value_enum, value_name = "FORMAT")]
    pub output_format: Option<OutputFormat>,

    #[arg(long)]
    pub sdk: bool,

    #[arg(long, value_name = "NAME")]
    pub profile: Option<String>,

    #[arg(long, value_name = "PATH")]
    pub project: Option<PathBuf>,

    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,

    #[arg(long, value_name = "MODEL_ID")]
    pub model: Option<String>,

    #[arg(long, value_name = "ROLE=MODEL", num_args = 1..)]
    pub role: Vec<String>,

    #[arg(short, long)]
    pub verbose: bool,

    #[arg(long)]
    pub trace: bool,

    #[arg(long)]
    pub no_color: bool,

    #[arg(long, value_enum, value_name = "MODE")]
    pub sandbox: Option<SandboxMode>,

    #[arg(long = "dangerously-skip-permissions")]
    pub bypass_permissions: bool,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "kebab-case")]
pub enum OutputFormat {
    Text,
    Json,
    StreamJson,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "snake_case")]
pub enum SandboxMode {
    None,
    Landlock,
    Seccomp,
    SandboxExec,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "snake_case")]
pub enum DevType {
    Backend,
    Frontend,
    Fullstack,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "lower")]
pub enum Priority {
    P0,
    P1,
    P2,
    P3,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
#[value(rename_all = "snake_case")]
pub enum PrBackend {
    GhCli,
    Octocrab,
    McpGitHub,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    Plan(PlanArgs),
    Start(StartArgs),
    Status(StatusArgs),
    Cleanup(CleanupArgs),
    CreatePr(CreatePrArgs),
    Resume(ResumeArgs),
    RetryPhase(RetryPhaseArgs),
    SkipPhase(SkipPhaseArgs),

    #[command(subcommand)]
    Task(TaskSubcommand),
    #[command(subcommand)]
    Session(SessionSubcommand),
    #[command(subcommand)]
    Plugin(PluginSubcommand),
    #[command(subcommand)]
    Skill(SkillSubcommand),
    #[command(subcommand)]
    Mcp(McpSubcommand),
    #[command(subcommand)]
    Config(ConfigSubcommand),

    Bench(BenchArgs),
    Doctor(DoctorArgs),
    ClaudeCompat(ClaudeCompatArgs),
    MigrateTrellis(MigrateTrellisArgs),
    Reindex(ReindexArgs),
}

#[derive(Args, Debug)]
pub struct PlanArgs {
    #[arg(short, long)]
    pub name: String,

    #[arg(long)]
    pub title: Option<String>,

    #[arg(short = 't', long, value_enum)]
    pub r#type: DevType,

    #[arg(short, long)]
    pub requirement: String,

    #[arg(short = 'P', long, default_value = "p2", value_enum)]
    pub priority: Priority,

    #[arg(short = 'k', long)]
    pub package: Option<String>,

    #[arg(short, long)]
    pub parent: Option<String>,

    #[arg(long)]
    pub base_branch: Option<String>,

    #[arg(long)]
    pub dry_run: bool,

    #[arg(long)]
    pub skip_research: bool,
}

#[derive(Args, Debug)]
pub struct StartArgs {
    pub task_ref: String,

    #[arg(long)]
    pub dispatch_compat: bool,

    #[arg(long, default_value = "auto")]
    pub platform: String,

    #[arg(short, long)]
    pub yes: bool,

    #[arg(long)]
    pub detach: bool,

    #[arg(long)]
    pub attach: bool,

    #[arg(long)]
    pub dry_run: bool,

    #[arg(long)]
    pub max_ralph: Option<u32>,

    #[arg(long)]
    pub no_post_create: bool,
}

#[derive(Args, Debug)]
pub struct StatusArgs {
    #[arg(long)]
    pub json: bool,
    #[arg(long)]
    pub task: Option<String>,
    #[arg(long)]
    pub watch: bool,
    #[arg(long)]
    pub interval: Option<humantime::Duration>,
    #[arg(long)]
    pub attach: Option<String>,
    #[arg(long)]
    pub include_dead: bool,
    #[arg(long)]
    pub dead_since: Option<humantime::Duration>,
}

#[derive(Args, Debug)]
pub struct CleanupArgs {
    pub target: Option<String>,
    #[arg(long)]
    pub task: Option<String>,
    #[arg(long)]
    pub merged: bool,
    #[arg(long)]
    pub all: bool,
    #[arg(long)]
    pub list: bool,
    #[arg(long)]
    pub keep_branch: bool,
    #[arg(long)]
    pub keep_worktree: Option<bool>,
    #[arg(short, long)]
    pub yes: bool,
    #[arg(long)]
    pub force: bool,
}

#[derive(Args, Debug)]
pub struct CreatePrArgs {
    #[arg(long)]
    pub task: Option<String>,
    #[arg(long)]
    pub dry_run: bool,
    #[arg(long)]
    pub draft: Option<bool>,
    #[arg(long)]
    pub base: Option<String>,
    #[arg(long)]
    pub title: Option<String>,
    #[arg(long)]
    pub body: Option<String>,
    #[arg(long, value_name = "USERNAME")]
    pub reviewer: Vec<String>,
    #[arg(long)]
    pub label: Vec<String>,
    #[arg(long, value_enum)]
    pub backend: Option<PrBackend>,
}

#[derive(Args, Debug)]
pub struct ResumeArgs {
    pub task_ref: Option<String>,
}

#[derive(Args, Debug)]
pub struct RetryPhaseArgs {
    pub task_ref: String,
}

#[derive(Args, Debug)]
pub struct SkipPhaseArgs {
    pub task_ref: String,
}

#[derive(Subcommand, Debug)]
pub enum TaskSubcommand {
    Create {
        #[arg(long)]
        title: String,
        #[arg(long)]
        slug: Option<String>,
    },
    List,
    Show {
        slug: String,
    },
    SetCurrent {
        slug: String,
    },
    Archive {
        slug: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum SessionSubcommand {
    List,
    Show { id: String },
    Resume { id: String },
    Search { query: String },
}

#[derive(Subcommand, Debug)]
pub enum PluginSubcommand {
    Install { name: String },
    List,
    Remove { name: String },
}

#[derive(Subcommand, Debug)]
pub enum SkillSubcommand {
    List,
    Show { name: String },
}

#[derive(Subcommand, Debug)]
pub enum McpSubcommand {
    List,
    Add { name: String },
    Remove { name: String },
    Test { name: String },
}

#[derive(Subcommand, Debug)]
pub enum ConfigSubcommand {
    Show,
    Set { key: String, value: String },
    Get { key: String },
}

#[derive(Args, Debug)]
pub struct BenchArgs {
    #[arg(long)]
    pub suite: Option<String>,
}

#[derive(Args, Debug)]
pub struct DoctorArgs {
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct ClaudeCompatArgs {
    #[arg(long)]
    pub path: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct MigrateTrellisArgs {
    #[arg(long)]
    pub path: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct ReindexArgs {
    #[arg(long)]
    pub force: bool,
}
