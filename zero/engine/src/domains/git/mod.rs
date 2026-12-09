#![allow(dead_code)]
use crate::app::context::AppContext;
use crate::capabilities::Capability;
use crate::errors::CoreResult;
use colored::*;
use std::process::Command;

fn git(args: &[&str]) -> String {
    Command::new("git")
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn git_err(args: &[&str]) -> String {
    Command::new("git")
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
        .unwrap_or_default()
}

fn in_git_repo() -> bool {
    Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn status(ctx: &AppContext) -> CoreResult<()> {
    ctx.capabilities.require(
        "git",
        &[
            Capability::FilesystemReadHome,
            Capability::FilesystemWriteHome,
            Capability::SpawnProcess,
        ],
    )?;
    if !in_git_repo() {
        println!("  {} Not in a git repository", "✗".bright_red());
        return Ok(());
    }

    let branch = git(&["branch", "--show-current"]);
    let modified = git(&["diff", "--name-only"])
        .lines()
        .filter(|l| !l.is_empty())
        .count();
    let untracked = git(&["ls-files", "--others", "--exclude-standard"])
        .lines()
        .filter(|l| !l.is_empty())
        .count();
    let staged = git(&["diff", "--cached", "--name-only"])
        .lines()
        .filter(|l| !l.is_empty())
        .count();
    let ahead_behind = git(&["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]);
    let (ahead, behind) = parse_ahead_behind(&ahead_behind);

    // Risk score
    let risk = calc_risk(modified, untracked, staged, ahead, behind);
    let risk_label = risk_label(risk);

    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    println!("{}", "◉ Git Status — Project 0".bold());
    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    println!("Branch: {}", branch.bright_cyan());
    println!("Upstream: {}", "origin/main".dimmed());
    println!("Working Tree:");
    println!("  {} Modified files: {}", "•".dimmed(), modified);
    println!("  {} Staged files: {}", "•".dimmed(), staged);
    println!("  {} Untracked files: {}", "•".dimmed(), untracked);
    println!("Commits:");
    println!("  {} Ahead: {}", "•".dimmed(), ahead);
    println!("  {} Behind: {}", "•".dimmed(), behind);
    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    println!("Risk Score: {} {} / 100", risk_label, risk);
    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );

    // Event Ledger
    let writer = crate::domains::events::EventWriter::new(&ctx.runtime.db);
    writer.write(
        "git",
        "status",
        "core git status",
        "ok",
        Some(&status_payload(&branch, modified, staged, risk)),
    );

    Ok(())
}

/// INT-380. The event of `core git status`. A branch name can hold a quote or a backslash, so it
/// is made with `json_text`; the three numbers are numbers.
pub(crate) fn status_payload(
    branch: &str,
    modified: impl std::fmt::Display,
    staged: impl std::fmt::Display,
    risk: impl std::fmt::Display,
) -> String {
    format!(
        r#"{{"branch":{},"modified":{},"staged":{},"risk":{}}}"#,
        crate::runtime::json_text(branch),
        modified,
        staged,
        risk
    )
}

pub fn risk(_ctx: &AppContext) -> CoreResult<()> {
    if !in_git_repo() {
        println!("  {} Not in a git repository", "✗".bright_red());
        return Ok(());
    }

    let modified = git(&["diff", "--name-only"])
        .lines()
        .filter(|l| !l.is_empty())
        .count();
    let untracked = git(&["ls-files", "--others", "--exclude-standard"])
        .lines()
        .filter(|l| !l.is_empty())
        .count();
    let staged = git(&["diff", "--cached", "--name-only"])
        .lines()
        .filter(|l| !l.is_empty())
        .count();
    let ahead_behind = git(&["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]);
    let (ahead, behind) = parse_ahead_behind(&ahead_behind);
    let risk = calc_risk(modified, untracked, staged, ahead, behind);

    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    println!("{}", "🎯 Git Risk Assessment".bold());
    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    println!("  Risk Score: {} {} / 100", risk_label(risk), risk);
    println!();
    println!("  Factors:");
    if modified > 0 {
        println!(
            "    {} {} modified files (+{})",
            "▶".bright_yellow(),
            modified,
            modified * 5
        );
    }
    if staged > 0 {
        println!(
            "    {} {} staged files  (+{})",
            "▶".bright_cyan(),
            staged,
            staged * 3
        );
    }
    if untracked > 0 {
        println!(
            "    {} {} untracked     (+{})",
            "▶".dimmed(),
            untracked,
            untracked * 2
        );
    }
    if behind > 0 {
        println!(
            "    {} {} commits behind (+{})",
            "▶".bright_red(),
            behind,
            behind * 10
        );
    }
    if ahead > 0 {
        println!(
            "    {} {} commits ahead  (+{})",
            "▶".bright_green(),
            ahead,
            ahead * 2
        );
    }
    if risk == 0 {
        println!("    {} Clean working tree", "✅".green());
    }
    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    Ok(())
}

pub fn log_cmd(_ctx: &AppContext, n: u32) -> CoreResult<()> {
    let output = git(&[
        "log",
        &format!("--max-count={}", n),
        "--oneline",
        "--color=always",
    ]);
    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    println!("{}", "📜 Commit History".bold());
    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    println!("{}", output);
    Ok(())
}

pub fn verify(_ctx: &AppContext) -> CoreResult<()> {
    let modified = git(&["diff", "--name-only"])
        .lines()
        .filter(|l| !l.is_empty())
        .count();
    let staged = git(&["diff", "--cached", "--name-only"])
        .lines()
        .filter(|l| !l.is_empty())
        .count();
    let ahead_behind = git(&["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]);
    let (_, behind) = parse_ahead_behind(&ahead_behind);

    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    println!("{}", "✅ Git Verify".bold());
    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );

    let clean = modified == 0 && staged == 0 && behind == 0;
    if modified == 0 {
        println!("  {} No uncommitted changes", "✅".green());
    } else {
        println!("  {} {} modified files", "⚠️".normal(), modified);
    }
    if behind == 0 {
        println!("  {} Up to date with upstream", "✅".green());
    } else {
        println!("  {} {} commits behind upstream", "✗".bright_red(), behind);
    }

    println!(
        "{}",
        "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━".dimmed()
    );
    if clean {
        println!("  {} Ready to push", "✅".green());
    } else {
        println!("  {} Resolve issues before pushing", "⚠️".normal());
    }
    Ok(())
}

// Delegate complex operations to v1
pub fn delegate(subcmd: &str, args: &[String]) -> CoreResult<()> {
    let status = Command::new("zero-git").arg(subcmd).args(args).status()?;
    if !status.success() {
        println!("  {} zero-git {} failed", "✗".bright_red(), subcmd);
    }
    Ok(())
}

fn parse_ahead_behind(s: &str) -> (usize, usize) {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() >= 2 {
        (parts[0].parse().unwrap_or(0), parts[1].parse().unwrap_or(0))
    } else {
        (0, 0)
    }
}

fn calc_risk(
    modified: usize,
    untracked: usize,
    staged: usize,
    ahead: usize,
    behind: usize,
) -> usize {
    let score = modified * 5 + staged * 3 + untracked * 2 + ahead * 2 + behind * 10;
    score.min(100)
}

fn risk_label(risk: usize) -> &'static str {
    if risk == 0 {
        "🟢"
    } else if risk < 30 {
        "🟡"
    } else if risk < 60 {
        "🟠"
    } else {
        "🔴"
    }
}

/// INT-380: the git status event is JSON for any branch name.
#[cfg(test)]
mod int380_payload_tests {
    use super::status_payload;

    #[test]
    fn int380_a_branch_with_a_quote_or_a_backslash_is_json() {
        let v: serde_json::Value = serde_json::from_str(&status_payload("fix/\"q\"\\z", 2, 1, 15))
            .expect("the payload is JSON");
        assert_eq!(v["branch"], "fix/\"q\"\\z");
        assert_eq!(v["modified"], 2);
        assert_eq!(v["risk"], 15);
    }

    #[test]
    fn int380_a_plain_branch_is_written_as_before() {
        assert_eq!(
            status_payload("main", 0, 3, 5),
            r#"{"branch":"main","modified":0,"staged":3,"risk":5}"#
        );
    }
}

#[cfg(test)]
mod int393_tests {
    use super::{log_cmd, risk, status};
    use crate::domains::int378_support::scratch_ctx;
    use crate::domains::int379_support as support;

    fn empty_path() {
        let dir = std::env::temp_dir().join(format!("int393-nopath-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("PATH", &dir);
    }

    fn repo() {
        std::env::set_var("PATH", "/usr/bin:/bin");
        let dir = std::env::temp_dir().join(format!("int393-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "t@example.com"][..],
            &["config", "user.name", "t"][..],
            &["commit", "--allow-empty", "-q", "-m", "one"][..],
        ] {
            let st = std::process::Command::new("git")
                .args(args)
                .status()
                .expect("git starts");
            assert!(st.success(), "git {args:?}");
        }
    }

    #[test]
    fn int393_f0006_a_missing_git_is_named_not_clean() {
        if !support::in_child() {
            let text = support::run_child(
                module_path!(),
                "int393_f0006_a_missing_git_is_named_not_clean",
            );
            assert!(text.contains("git could not run"), "{text}");
            assert!(!text.contains("Not in a git repository"), "{text}");
            assert!(!text.to_lowercase().contains("clean"), "{text}");
            return;
        }
        empty_path();
        let ctx = scratch_ctx(rusqlite::Connection::open_in_memory().unwrap());
        status(&ctx).unwrap();
    }

    #[test]
    fn int393_f0006_a_missing_git_is_named_for_risk_and_log() {
        if !support::in_child() {
            let text = support::run_child(
                module_path!(),
                "int393_f0006_a_missing_git_is_named_for_risk_and_log",
            );
            assert!(text.contains("git could not run"), "{text}");
            return;
        }
        empty_path();
        let ctx = scratch_ctx(rusqlite::Connection::open_in_memory().unwrap());
        risk(&ctx).unwrap();
        log_cmd(&ctx, 5).unwrap();
    }

    #[test]
    fn int393_f0006_a_real_repo_still_reports() {
        if !support::in_child() {
            let text = support::run_child(module_path!(), "int393_f0006_a_real_repo_still_reports");
            assert!(text.contains("Branch:"), "{text}");
            assert!(!text.contains("git could not run"), "{text}");
            return;
        }
        repo();
        let ctx = scratch_ctx(rusqlite::Connection::open_in_memory().unwrap());
        status(&ctx).unwrap();
    }

    #[test]
    fn int393_f0009_the_module_has_no_dead_code_allow() {
        let src = include_str!("mod.rs");
        assert!(
            !src.lines()
                .any(|line| line.starts_with("#![allow(dead_code)]")),
            "git/mod.rs still allows dead_code"
        );
    }
}
