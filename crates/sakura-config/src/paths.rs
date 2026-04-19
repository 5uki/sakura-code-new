//! Path expansion for configuration values.
//!
//! Authoritative rules per `docs/11-cli-config.md §9.6`:
//! - `~` / `~/...` → `$HOME`
//! - `$VAR` / `$VAR/...` → env var (error if unset; no silent empty replace)
//! - `${VAR}` / `${VAR}/...` → same
//! - otherwise → left as-is

use std::env;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PathError {
    #[error("no HOME directory")]
    NoHome,

    #[error("env var {name:?} not set")]
    EnvMissing { name: String },

    #[error("invalid env var syntax: {0}")]
    InvalidSyntax(String),
}

/// Expand `~` and `$VAR` / `${VAR}` prefixes in `raw` against the current
/// process environment. Non-matching input is returned as-is.
pub fn expand_path(raw: &str) -> Result<PathBuf, PathError> {
    if raw == "~" {
        return dirs::home_dir().ok_or(PathError::NoHome);
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        let home = dirs::home_dir().ok_or(PathError::NoHome)?;
        return Ok(home.join(rest));
    }
    if raw.starts_with('$') {
        let (var_name, rest) = parse_env_ref(raw)?;
        let val = env::var(&var_name).map_err(|_| PathError::EnvMissing { name: var_name })?;
        let mut p = PathBuf::from(val);
        if !rest.is_empty() {
            p.push(rest.trim_start_matches('/'));
        }
        return Ok(p);
    }
    Ok(PathBuf::from(raw))
}

fn parse_env_ref(raw: &str) -> Result<(String, String), PathError> {
    let after_dollar = &raw[1..];
    if let Some(rest) = after_dollar.strip_prefix('{') {
        let end = rest
            .find('}')
            .ok_or_else(|| PathError::InvalidSyntax(raw.into()))?;
        let var_name = rest[..end].to_string();
        if var_name.is_empty() {
            return Err(PathError::InvalidSyntax(raw.into()));
        }
        let tail = &rest[end + 1..];
        Ok((var_name, tail.to_string()))
    } else {
        let end = after_dollar.find('/').unwrap_or(after_dollar.len());
        let var_name = after_dollar[..end].to_string();
        if var_name.is_empty() {
            return Err(PathError::InvalidSyntax(raw.into()));
        }
        let tail = &after_dollar[end..];
        Ok((var_name, tail.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_path_passthrough() {
        let p = expand_path("/abs/path").unwrap();
        assert_eq!(p, PathBuf::from("/abs/path"));

        let p = expand_path("relative/path").unwrap();
        assert_eq!(p, PathBuf::from("relative/path"));
    }

    #[test]
    fn tilde_expansion() {
        let home = dirs::home_dir().expect("test host must have $HOME");

        assert_eq!(expand_path("~").unwrap(), home);
        assert_eq!(expand_path("~/foo/bar").unwrap(), home.join("foo/bar"));
    }

    #[test]
    fn env_var_dollar_form() {
        // SAFETY: the test thread owns this env var for the duration of the test;
        // no other test in this module reads the same name.
        unsafe {
            env::set_var("SAKURA_TEST_VAR", "/tmp/sakura");
        }
        let p = expand_path("$SAKURA_TEST_VAR/inner").unwrap();
        assert_eq!(p, PathBuf::from("/tmp/sakura/inner"));

        let p = expand_path("$SAKURA_TEST_VAR").unwrap();
        assert_eq!(p, PathBuf::from("/tmp/sakura"));
        unsafe {
            env::remove_var("SAKURA_TEST_VAR");
        }
    }

    #[test]
    fn env_var_brace_form() {
        unsafe {
            env::set_var("SAKURA_TEST_VAR_BRACE", "/opt/x");
        }
        let p = expand_path("${SAKURA_TEST_VAR_BRACE}/inner").unwrap();
        assert_eq!(p, PathBuf::from("/opt/x/inner"));
        unsafe {
            env::remove_var("SAKURA_TEST_VAR_BRACE");
        }
    }

    #[test]
    fn env_var_missing_is_error() {
        let result = expand_path("$SAKURA_DEFINITELY_NOT_SET_VAR/x");
        assert!(matches!(result, Err(PathError::EnvMissing { .. })));
    }

    #[test]
    fn brace_without_closing_is_error() {
        let result = expand_path("${UNCLOSED");
        assert!(matches!(result, Err(PathError::InvalidSyntax(_))));
    }

    #[test]
    fn empty_env_name_is_error() {
        let result = expand_path("${}");
        assert!(matches!(result, Err(PathError::InvalidSyntax(_))));
    }
}
