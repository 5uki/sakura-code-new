//! Invariant enum shape validation.
//!
//! Delegates to `cargo test --test phase_enum_shape --test phase_state_owner`
//! which runs the live Rust assertions. The tests themselves live under
//! `tests/invariants/`.

use std::process::Command as Cmd;

use anyhow::{Result, ensure};

pub fn run() -> Result<()> {
    for test in ["phase_enum_shape", "phase_state_owner"] {
        eprintln!("==> cargo test --test {test}");
        let status = Cmd::new("cargo")
            .args(["test", "--test", test, "--", "--nocapture"])
            .status()?;
        ensure!(status.success(), "invariant test `{test}` failed: {status}");
    }
    eprintln!("check-invariants: OK");
    Ok(())
}
