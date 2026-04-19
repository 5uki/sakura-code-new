//! TOML configuration loading + path expansion.
//!
//! Phase 0 delivers `paths::expand_path` (the authoritative implementation
//! cited by `docs/11-cli-config.md §9.6`) plus a minimal `Config::builtin`
//! and `Config::merge` scaffold. Full layered loading arrives in Phase 1+.

pub mod config;
pub mod paths;

pub use config::Config;
pub use paths::{PathError, expand_path};
