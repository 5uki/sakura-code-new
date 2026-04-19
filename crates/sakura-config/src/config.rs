//! Configuration document — Phase 0 scaffold.
//!
//! `Config::builtin()` returns the process defaults; `merge()` layers a
//! higher-priority config on top. Full layered-loading (user / project /
//! env / CLI) is filled in by Phase 1+.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub profile: Option<String>,
}

impl Config {
    /// The process-default configuration.
    #[must_use]
    pub fn builtin() -> Self {
        Self::default()
    }

    /// Layer `other` on top of `self`. `other` wins on every set field.
    pub fn merge(&mut self, other: Config) {
        if other.profile.is_some() {
            self.profile = other.profile;
        }
    }
}
