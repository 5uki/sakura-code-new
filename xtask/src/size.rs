//! Binary-size reporter.
//!
//! Phase 0: runs a release build for the given profile, then reports the
//! size of `target/release/sakura`. Budget enforcement arrives in Phase 1+
//! (see `docs/12 §14`).

use std::path::PathBuf;
use std::process::Command as Cmd;

use anyhow::{Context, Result, ensure};

use crate::Profile;

pub fn run(profile: Profile) -> Result<()> {
    eprintln!("==> cargo build --release {:?}", profile.cargo_args());
    let mut c = Cmd::new("cargo");
    c.arg("build").arg("--release").arg("--bin").arg("sakura");
    for a in profile.cargo_args() {
        c.arg(a);
    }
    let status = c.status()?;
    ensure!(status.success(), "cargo build failed: {status}");

    let bin = locate_binary()?;
    let md = std::fs::metadata(&bin).with_context(|| format!("stat {}", bin.display()))?;
    #[allow(clippy::cast_precision_loss)]
    let mib = md.len() as f64 / (1024.0 * 1024.0);
    let budget = budget_mib(profile);
    let verdict = if mib <= budget { "OK" } else { "OVER BUDGET" };
    println!(
        "{} profile binary: {:.1} MiB (budget: {:.1} MiB) [{}]",
        profile_name(profile),
        mib,
        budget,
        verdict
    );
    ensure!(mib <= budget, "size budget exceeded");
    Ok(())
}

fn locate_binary() -> Result<PathBuf> {
    let md = cargo_metadata::MetadataCommand::new().exec()?;
    let target = md.target_directory.as_std_path().to_path_buf();
    let name = if cfg!(windows) {
        "sakura.exe"
    } else {
        "sakura"
    };
    Ok(target.join("release").join(name))
}

fn profile_name(p: Profile) -> &'static str {
    match p {
        Profile::Core => "core",
        Profile::Default => "default",
        Profile::Full => "full",
    }
}

fn budget_mib(p: Profile) -> f64 {
    match p {
        Profile::Core => 15.0,
        Profile::Default => 30.0,
        Profile::Full => 50.0,
    }
}
