//! Quick commit and push — native git2, no shell-out for git ops

use crate::git::GitRepo;
use anyhow::Result;
use colored::*;

pub fn run(message: &str) -> Result<()> {
    let repo = GitRepo::open()?;

    let status = repo.status()?;
    if status.is_empty() {
        println!("{}", "  ✅ Nothing to commit".green());
        return Ok(());
    }

    println!("{}", "zero-git quick".cyan().bold());
    println!("{}", "━".repeat(52).dimmed());

    // Show what's being committed
    for f in &status.files {
        println!("  {} {}", f.state.symbol().yellow(), f.path.yellow());
    }
    println!();

    // Stage all
    repo.stage_all()?;
    println!("{}", "  ✅ Staged".green());

    // Commit
    let hash = repo.commit(message)?;
    println!(
        "  {} {} {}",
        "✅".green(),
        hash.yellow().bold(),
        message.white()
    );

    // Push
    println!("  {} Pushing...", "→".cyan());
    let push = std::process::Command::new("git").arg("push").status()?;

    if push.success() {
        println!("{}", "  🚀 Pushed".green().bold());
    } else {
        println!("{}", "  ❌ Push failed — run 'git push' manually".red());
    }

    println!("{}", "━".repeat(52).dimmed());

    crate::commands::require_command_ok(push.success(), "push failed -- run 'git push' manually")?;
    Ok(())
}
