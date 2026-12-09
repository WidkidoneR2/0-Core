#![allow(dead_code)]
use crate::app::context::AppContext;
use crate::capabilities::Capability;
use crate::errors::CoreResult;
use colored::*;
use std::process::Command;

fn git(args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .output()
        .map_err(|e| format!("git could not run: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if err.is_empty() {
            format!("git exited {}", output.status)
        } else {
            err
        })
    }
}

fn git_err(args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .output()
        .map_err(|e| format!("git could not run: {e}"))?;
    let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if output.status.success() {
        Ok(err)
    } else if err.is_empty() {
        Err(format!("git exited {}", output.status))
    } else {
        Err(err)
    }
}

fn in_git_repo() -> Result<bool, String> {
    match Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .output()
    {
        Err(e) => Err(format!("git could not run: {e}")),
        Ok(output) => Ok(output.status.success()),
    }
}

/// A git that did not start stops the screen. A git that ran and failed is an empty answer,
/// which is what a missing upstream and an empty diff already were.
fn git_text(args: &[&str]) -> Result<String, String> {
    match git(args) {
        Err(e) if e.starts_with("git could not run") => Err(e),
        Err(_) => Ok(String::new()),
        Ok(text) => Ok(text),
    }
}

fn git_count(args: &[&str]) -> Result<usize, String> {
    Ok(git_text(args)?
        .lines()
        .filter(|line| !line.is_empty())
        .count())
}

fn report_git(err: String) -> CoreResult<()> {
    println!("  {} {err}", "✗".bright_red());
    Ok(())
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
    match in_git_repo() {
        Err(e) => return report_git(e),
        Ok(false) => {
            println!("  {} Not in a git repository", "✗".bright_red());
            return Ok(());
        }
        Ok(true) => {}
    }

    let branch = match git_text(&["branch", "--show-current"]) {
        Ok(text) => text,
        Err(e) => return report_git(e),
    };
    let modified = match git_count(&["diff", "--name-only"]) {
        Ok(n) => n,
        Err(e) => return report_git(e),
    };
    let untracked = match git_count(&["ls-files", "--others", "--exclude-standard"]) {
        Ok(n) => n,
        Err(e) => return report_git(e),
    };
    let staged = match git_count(&["diff", "--cached", "--name-only"]) {
        Ok(n) => n,
        Err(e) => return report_git(e),
    };
    let ahead_behind =
        match git_text(&["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]) {
            Ok(text) => text,
            Err(e) => return report_git(e),
        };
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
    match in_git_repo() {
        Err(e) => return report_git(e),
        Ok(false) => {
            println!("  {} Not in a git repository", "✗".bright_red());
            return Ok(());
        }
        Ok(true) => {}
    }

    let modified = match git_count(&["diff", "--name-only"]) {
        Ok(n) => n,
        Err(e) => return report_git(e),
    };
    let untracked = match git_count(&["ls-files", "--others", "--exclude-standard"]) {
        Ok(n) => n,
        Err(e) => return report_git(e),
    };
    let staged = match git_count(&["diff", "--cached", "--name-only"]) {
        Ok(n) => n,
        Err(e) => return report_git(e),
    };
    let ahead_behind =
        match git_text(&["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]) {
            Ok(text) => text,
            Err(e) => return report_git(e),
        };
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
    let output = match git(&[
        "log",
        &format!("--max-count={}", n),
        "--oneline",
        "--color=always",
    ]) {
        Ok(text) => text,
        Err(e) => return report_git(e),
    };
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
    let modified = match git_count(&["diff", "--name-only"]) {
        Ok(n) => n,
        Err(e) => return report_git(e),
    };
    let staged = match git_count(&["diff", "--cached", "--name-only"]) {
        Ok(n) => n,
        Err(e) => return report_git(e),
    };
    let ahead_behind =
        match git_text(&["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]) {
            Ok(text) => text,
            Err(e) => return report_git(e),
        };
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
            assert!(!text.contains("Clean"), "{text}");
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
