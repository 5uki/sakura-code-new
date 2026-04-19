//! Crate dependency acyclicity + architecture-invariant checks.
//!
//! This walks `cargo metadata` and fails on:
//!
//! 1. Any cycle in the `sakura-*` crate graph.
//! 2. `sakura-agent` depending directly or transitively (via `sakura-*` only)
//!    on any of `sakura-pipeline`, `sakura-task`, `sakura-worktree`, or
//!    `sakura-registry` — the hard invariant from `docs/12 §3`.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, bail};
use cargo_metadata::MetadataCommand;

/// Crates `sakura-agent` must never depend on (directly or transitively via
/// other `sakura-*` crates).
const AGENT_FORBIDDEN: &[&str] = &[
    "sakura-pipeline",
    "sakura-task",
    "sakura-worktree",
    "sakura-registry",
];

pub fn run() -> Result<()> {
    let md = MetadataCommand::new().exec()?;
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for pkg in &md.packages {
        if !pkg.name.starts_with("sakura-") {
            continue;
        }
        let deps: BTreeSet<String> = pkg
            .dependencies
            .iter()
            .map(|d| d.name.clone())
            .filter(|n| n.starts_with("sakura-"))
            .collect();
        edges.insert(pkg.name.clone(), deps);
    }

    check_no_cycles(&edges)?;
    check_agent_forbidden(&edges)?;

    eprintln!("check-dag: OK ({} sakura-* crates)", edges.len());
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Color {
    White,
    Gray,
    Black,
}

fn check_no_cycles(edges: &BTreeMap<String, BTreeSet<String>>) -> Result<()> {
    let mut color: BTreeMap<String, Color> =
        edges.keys().map(|k| (k.clone(), Color::White)).collect();
    let mut stack: Vec<String> = Vec::new();

    for k in edges.keys() {
        if color.get(k).copied().unwrap_or(Color::White) == Color::White {
            dfs(k, edges, &mut color, &mut stack)?;
        }
    }
    Ok(())
}

fn dfs(
    node: &str,
    edges: &BTreeMap<String, BTreeSet<String>>,
    color: &mut BTreeMap<String, Color>,
    stack: &mut Vec<String>,
) -> Result<()> {
    color.insert(node.to_string(), Color::Gray);
    stack.push(node.to_string());
    if let Some(out) = edges.get(node) {
        for next in out {
            match color.get(next).copied().unwrap_or(Color::White) {
                Color::White => dfs(next, edges, color, stack)?,
                Color::Gray => {
                    let start = stack.iter().position(|x| x == next).unwrap_or(0);
                    let cycle: Vec<String> = stack[start..]
                        .iter()
                        .cloned()
                        .chain([next.to_string()])
                        .collect();
                    bail!("dependency cycle: {}", cycle.join(" -> "));
                }
                Color::Black => {}
            }
        }
    }
    stack.pop();
    color.insert(node.to_string(), Color::Black);
    Ok(())
}

fn check_agent_forbidden(edges: &BTreeMap<String, BTreeSet<String>>) -> Result<()> {
    let Some(agent_deps) = edges.get("sakura-agent") else {
        return Ok(());
    };

    let mut visited: BTreeSet<String> = BTreeSet::new();
    let mut frontier: Vec<String> = agent_deps.iter().cloned().collect();
    while let Some(dep) = frontier.pop() {
        if !visited.insert(dep.clone()) {
            continue;
        }
        if let Some(next) = edges.get(&dep) {
            for n in next {
                if !visited.contains(n) {
                    frontier.push(n.clone());
                }
            }
        }
    }

    let mut violations: Vec<&str> = AGENT_FORBIDDEN
        .iter()
        .copied()
        .filter(|name| visited.contains(*name))
        .collect();
    violations.sort_unstable();
    if !violations.is_empty() {
        bail!(
            "sakura-agent must not depend on: {} (direct or transitive). See docs/12 §3.",
            violations.join(", ")
        );
    }
    Ok(())
}
