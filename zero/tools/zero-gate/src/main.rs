//! zero-gate -- the quality gates, owned by the repository rather than by the platform.
//!
//! ## Why this exists
//! The gates belong to the repository, not to a hook file another build generates. A generated
//! hook file can point at paths a new machine does not have, and pre-commit SKIPS a hook it
//! cannot find -- so every gate would vanish silently. The gates are plain bash in the repo;
//! this binary is the wiring, in a form the repository owns.
//!
//! ## The rule this inherits
//! ⚠️ A GATE THAT CANNOT RUN MUST NOT PASS. That is the exact failure this replaces: hooks that
//! quietly disappeared. It is also the defect fixed across the health checks on 2026-08-23 --
//! an empty services table, `0/0 tools deployed (0%)`, `0 intents, all valid` on a machine with no
//! ledger. A missing tool is UNKNOWN, and unknown is not success.
//!
//! ## And it stays quiet
//! `risk-gate.sh` records why: "a gate that fires on every commit is a gate people route around
//! with --no-verify, which is how INT-113 and INT-119 both died." So this prints NOTHING on a
//! clean run and everything on a dirty one. Silence is the success signal.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// What a gate concluded. ⚠️ FOUR STATES, NOT TWO -- see the module note. `Unknown` exists so a
/// missing tool can be reported as missing instead of being counted as agreement.
#[derive(PartialEq)]
enum Verdict {
    Pass,
    Fail(String),
    Unknown(String),
    Skipped,
}

struct Gate {
    name: &'static str,
    verdict: Verdict,
}

fn c(code: &str, s: &str) -> String {
    // No colour crate, and no colour when piped -- a hook's output is often captured.
    if std::env::var("NO_COLOR").is_ok() || !std::io::IsTerminal::is_terminal(&std::io::stderr()) {
        s.to_string()
    } else {
        format!("\x1b[{code}m{s}\x1b[0m")
    }
}

/// Is this executable on PATH? Reads PATH directly rather than shelling out to `command -v`,
/// because shelling out would assume a shell exists -- an assumption inside a portability tool.
fn has(tool: &str) -> bool {
    let Ok(path) = std::env::var("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|d| d.join(tool).is_file())
}

/// The repository root, from git itself. ⭐ NOT from a hardcoded path and NOT from $HOME: this
/// binary must work in any checkout, by any user, at any location. Asking git is the only answer
/// that is true everywhere.
/// SAY WHICH BINARY THIS IS -- but only when the answer is surprising.
///
/// The wrapper tries target/debug FIRST, then target/release, then PATH, and it does so
/// deliberately: debug is what you just built, so the gate judges the tree you are pushing rather
/// than whatever was installed last. Nothing reported which of the three won, so a defeated
/// preference looked exactly like a satisfied one.
///
/// MEASURED 2026-09-02: target/debug/zero-gate did not exist, so every push that day was gated by
/// the release build -- current only because `ship` happens to rebuild it. A stale release with no
/// debug beside it would have gated pushes with old logic and said nothing.
///
/// SILENT ON SUCCESS IS THE RULE, so this speaks only when the first preference lost:
///   - running something other than target/debug   -> one line, because the wrapper wanted debug
///   - a debug build exists and DIFFERS from this  -> louder, because a newer gate was skipped
///
/// ⚠️ NO zero-core. This crate has zero dependencies on purpose -- a gate that needs Project 0
/// to check formatting is the house holding its own door. zero_core::differs exists and is not
/// imported; length-then-bytes on two files is std, and staying std is the point.
fn provenance(root: &Path) {
    let Ok(running) = std::env::current_exe() else {
        return;
    };
    let debug = root.join("target/debug/zero-gate");
    let running_is_debug = running
        .canonicalize()
        .ok()
        .zip(debug.canonicalize().ok())
        .map(|(a, b)| a == b)
        .unwrap_or(false);
    if running_is_debug {
        return;
    }
    eprintln!("{} gate binary: {}", c("33", "?"), running.display());
    if !debug.exists() {
        eprintln!(
            "  {}",
            c(
                "2",
                "no target/debug/zero-gate -- build it so the gate judges the tree you push"
            )
        );
        return;
    }
    // ⚠️ MTIME, NOT CONTENT, and the first attempt got this wrong. Comparing bytes fires on
    // EVERY release run, because a debug and a release build of the same source always differ --
    // it answered "are these the same binary" when the question is "was a NEWER gate skipped".
    // A message that cannot stay silent is the noise this whole check exists to avoid.
    let newer = std::fs::metadata(&debug)
        .and_then(|d| Ok((d.modified()?, std::fs::metadata(&running)?.modified()?)))
        .map(|(d, r)| d > r)
        .unwrap_or(false);
    if newer {
        eprintln!(
            "  {}",
            c(
                "33",
                "a NEWER target/debug/zero-gate exists -- this run used the older one above"
            )
        );
    }
}

fn repo_root() -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?;
    Some(PathBuf::from(s.trim()))
}

/// Staged files, newline-separated, as the risk gate expects them.
fn staged_files() -> Vec<String> {
    Command::new("git")
        .args(["diff", "--cached", "--name-only", "--diff-filter=ACMR"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| {
            s.lines()
                .map(str::to_string)
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Run one of the repo's own bash gates.
///
/// ⚠️ `set -euo pipefail` IS NOT DECORATION HERE. `writeShellApplication` ran these scripts under
/// exactly those flags, and `risk-gate.sh` carries a comment about a trap that only appears under
/// `set -u` -- a declared-but-empty array reads as UNSET and aborts before any logic runs. Running
/// it any other way would silently change the conditions its author debugged under.
fn run_repo_script(root: &Path, rel: &str, args: &[String]) -> Verdict {
    let script = root.join(rel);
    if !script.exists() {
        return Verdict::Unknown(format!("{rel} not found in this checkout"));
    }
    if !has("bash") {
        return Verdict::Unknown("bash not on PATH".into());
    }
    let mut cmd = Command::new("bash");
    cmd.arg("-euo")
        .arg("pipefail")
        .arg(&script)
        .args(args)
        .current_dir(root);
    match cmd.output() {
        Err(e) => Verdict::Unknown(format!("could not run {rel}: {e}")),
        Ok(o) if o.status.success() => Verdict::Pass,
        Ok(o) => {
            let mut msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if msg.is_empty() {
                msg = String::from_utf8_lossy(&o.stdout).trim().to_string();
            }
            if msg.is_empty() {
                msg = format!("exited {}", o.status.code().unwrap_or(-1));
            }
            Verdict::Fail(msg)
        }
    }
}

/// Names of the tests cargo reported as failed.
///
/// INT-384: cargo prints each failure twice, and the second list is the one to read. The
/// "test x ... FAILED" lines come from parallel tests that share stdout, so one can arrive glued
/// to the start of the next ("test a ... oktest b ... FAILED") and name two tests as one. The
/// summary after the last "failures:" heading is one name per line and cannot be glued. The old
/// line scan stays as the fallback for output that has no summary.
fn failed_tests(stdout: &str) -> Vec<&str> {
    let mut summary: Vec<&str> = Vec::new();
    if let Some(at) = stdout.rfind("\nfailures:\n") {
        for line in stdout[at + "\nfailures:\n".len()..].lines() {
            if line.trim().is_empty() {
                break;
            }
            let name = line.trim();
            if line.starts_with("    ") && !name.contains(' ') {
                summary.push(name);
            }
        }
    }
    if !summary.is_empty() {
        return summary;
    }
    stdout
        .lines()
        .filter(|l| l.starts_with("test ") && l.ends_with(" ... FAILED"))
        .map(|l| {
            l.trim_start_matches("test ")
                .trim_end_matches(" ... FAILED")
        })
        .collect()
}

/// INT-279 G8: a crate's own unit tests, run on every push beside the shell suite. Until this gate
/// nothing ran a crate's unit tests on commit or push, so a red doctor test could leave the
/// machine. Failing tests are named from cargo's own "test ... FAILED" lines.
/// INT-384: the one runner for every package the gate tests (core, then novashell).
fn gate_cargo_tests(root: &Path, package: &str) -> Verdict {
    if !has("cargo") {
        return Verdict::Unknown(format!("cargo not on PATH -- {package} tests NOT run"));
    }
    let out = match Command::new("cargo")
        .args(["test", "-p", package])
        .current_dir(root)
        .output()
    {
        Ok(o) => o,
        Err(e) => return Verdict::Unknown(format!("could not run cargo test -p {package}: {e}")),
    };
    if out.status.success() {
        return Verdict::Pass;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let failed = failed_tests(&stdout);
    if failed.is_empty() {
        Verdict::Fail(format!(
            "cargo test -p {package} exited {} and named no failing test (a build error?) -- run it to see",
            out.status.code().unwrap_or(-1)
        ))
    } else {
        Verdict::Fail(format!(
            "{} failing: {} -- reproduce: cargo test -p {package}",
            failed.len(),
            failed.join(", ")
        ))
    }
}

/// ripsecrets prints each finding as `file:line:content`. Keep `file:line` and drop the
/// content: a secrets gate must not print the secret into scrollback. A line whose location
/// cannot be read is withheld whole, never echoed.
fn redact_findings(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            let mut parts = l.splitn(3, ':');
            match (parts.next(), parts.next()) {
                (Some(f), Some(n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
                    format!("{f}:{n}")
                }
                _ => "(a finding whose location could not be read -- content withheld)".to_string(),
            }
        })
        .collect()
}

fn gate_ripsecrets(root: &Path, staged: &[String]) -> Verdict {
    if !has("ripsecrets") {
        return Verdict::Unknown(
            "ripsecrets not installed -- secrets are NOT being checked".into(),
        );
    }
    if staged.is_empty() {
        return Verdict::Skipped;
    }
    match Command::new("ripsecrets")
        .arg("--strict-ignore")
        .args(staged)
        .current_dir(root)
        .output()
    {
        Err(e) => Verdict::Unknown(format!("could not run ripsecrets: {e}")),
        Ok(o) if o.status.success() => Verdict::Pass,
        Ok(o) => {
            let found = redact_findings(&String::from_utf8_lossy(&o.stdout));
            if found.is_empty() {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                Verdict::Unknown(format!("ripsecrets could not scan: {err}"))
            } else {
                Verdict::Fail(format!("{} (content withheld)", found.join("  ")))
            }
        }
    }
}

/// The second secrets scanner, beside ripsecrets. gitleaks reads the repository's own
/// .gitleaks.toml when there is one (it extends gitleaks' defaults), scans only what is staged,
/// and REDACTS what it finds -- a secrets gate must not print the secret into scrollback.
///
/// ⚠️ EXIT 1 MEANS TWO THINGS TO GITLEAKS: leaks found, or gitleaks itself failed (a bad config,
/// a flag this version lacks). Only "leaks found" in its own output is a FAIL; anything else is
/// UNKNOWN, because a scanner that errored has not established that the commit is clean.
fn gate_gitleaks(root: &Path, staged: &[String]) -> Verdict {
    if !has("gitleaks") {
        return Verdict::Unknown(
            "gitleaks not installed -- secrets are NOT being checked by gitleaks".into(),
        );
    }
    if staged.is_empty() {
        return Verdict::Skipped;
    }
    let mut cmd = Command::new("gitleaks");
    cmd.args([
        "git",
        "--staged",
        "--redact",
        "--verbose",
        "--no-banner",
        "--exit-code",
        "1",
    ]);
    let config = root.join(".gitleaks.toml");
    if config.is_file() {
        cmd.arg("--config").arg(&config);
    }
    cmd.arg(root).current_dir(root);
    match cmd.output() {
        Err(e) => Verdict::Unknown(format!("could not run gitleaks: {e}")),
        Ok(o) if o.status.success() => Verdict::Pass,
        Ok(o) => {
            let out = format!(
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            if !out.contains("leaks found") {
                let last = out
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("");
                return Verdict::Unknown(format!("gitleaks could not scan: {}", last.trim()));
            }
            let findings: Vec<String> = out
                .lines()
                .map(str::trim)
                .filter(|l| {
                    l.starts_with("RuleID:") || l.starts_with("File:") || l.starts_with("Line:")
                })
                .map(str::to_string)
                .collect();
            if findings.is_empty() {
                Verdict::Fail("leaks found (redacted)".into())
            } else {
                Verdict::Fail(findings.join("  "))
            }
        }
    }
}

/// INT-382. git diff --quiet: 0 means the worktree matches the index for this path.
fn has_unstaged_changes(root: &Path, rel: &str) -> Result<bool, String> {
    let status = Command::new("git")
        .args(["diff", "--quiet", "--", rel])
        .current_dir(root)
        .status()
        .map_err(|e| format!("could not run git diff: {e}"))?;
    match status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(format!("git diff --quiet failed on {rel}")),
    }
}

/// Format, then RE-STAGE what was formatted.
///
/// ⭐ THE RE-STAGE IS THE WHOLE FEATURE (INT-184). A formatter that rewrites a staged file and then
/// fails the commit makes the author run the same command twice for no reason. Formatting is not a
/// judgement -- there is nothing for a human to decide -- so it fixes and stages, and only a
/// formatter that CANNOT RUN is reported.
///
/// INT-382: a staged file with unstaged changes is refused, not re-staged.
fn gate_rustfmt(root: &Path, staged: &[String]) -> Verdict {
    let rs: Vec<&String> = staged.iter().filter(|f| f.ends_with(".rs")).collect();
    if rs.is_empty() {
        return Verdict::Skipped;
    }
    if !has("cargo") {
        return Verdict::Unknown("cargo not on PATH -- formatting NOT checked".into());
    }
    for f in &rs {
        match has_unstaged_changes(root, f) {
            Ok(true) => {
                return Verdict::Fail(format!(
                    "{f} has unstaged changes; will not re-stage the whole file. Stage or stash the rest, then rerun."
                ));
            }
            Ok(false) => {}
            Err(m) => return Verdict::Unknown(m),
        }
        let out = Command::new("cargo")
            .args(["fmt", "--", (*f).as_str()])
            .current_dir(root)
            .output();
        match out {
            Err(e) => return Verdict::Unknown(format!("could not run cargo fmt: {e}")),
            Ok(o) if !o.status.success() => {
                let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                return Verdict::Fail(format!("cargo fmt failed on {f}: {msg}"));
            }
            Ok(_) => {}
        }
    }
    let re = Command::new("git")
        .arg("add")
        .args(rs.iter().map(|s| s.as_str()))
        .current_dir(root)
        .status();
    match re {
        Ok(s) if s.success() => Verdict::Pass,
        _ => Verdict::Fail("formatted, but could not re-stage".into()),
    }
}

/// INT-247 NO ZOMBIE: no live code spawns a tool that tools.toml marks retired. A retired tool's
/// binary is gone from PATH, so such a call can only fail at run time, and usually silently.
/// Reads the registry by hand -- this crate deliberately has no toml or zero-core dependency --
/// and every tracked .rs file, and fails on any `Command::new` whose literal names a retired tool.
fn gate_retired_spawns(root: &Path) -> Verdict {
    let Ok(text) = std::fs::read_to_string(root.join("zero/registry/tools.toml")) else {
        return Verdict::Unknown(
            "zero/registry/tools.toml not readable -- retired spawns NOT checked".into(),
        );
    };
    let retired: Vec<String> = text
        .split("[[tool]]")
        .filter(|b| {
            b.lines()
                .any(|l| l.split('#').next().unwrap_or("").replace(' ', "") == "retired=true")
        })
        .filter_map(|b| {
            b.lines().find_map(|l| {
                let rest = l
                    .trim()
                    .strip_prefix("name")?
                    .trim_start()
                    .strip_prefix('=')?;
                Some(rest.trim().trim_matches('"').to_string())
            })
        })
        .collect();
    if retired.is_empty() {
        return Verdict::Unknown(
            "tools.toml lists no retired tools -- nothing to check against".into(),
        );
    }
    let listed = match Command::new("git")
        .args(["ls-files", "-z", "--", "*.rs"])
        .current_dir(root)
        .output()
    {
        Ok(o) if o.status.success() => o.stdout,
        _ => return Verdict::Unknown("git ls-files failed -- retired spawns NOT checked".into()),
    };
    let mut hits = Vec::new();
    for rel in listed.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let rel = String::from_utf8_lossy(rel).to_string();
        let Ok(src) = std::fs::read_to_string(root.join(&rel)) else {
            continue;
        };
        let mut from = 0;
        while let Some(i) = src[from..].find("Command::new(") {
            let at = from + i;
            let after = src[at + "Command::new(".len()..].trim_start();
            if let Some(q) = after.strip_prefix('"') {
                if let Some(end) = q.find('"') {
                    let name = &q[..end];
                    if retired.iter().any(|r| r == name) {
                        let line = src[..at].matches('\n').count() + 1;
                        hits.push(format!("{rel}:{line} spawns retired {name}"));
                    }
                }
            }
            from = at + 1;
        }
    }
    if hits.is_empty() {
        Verdict::Pass
    } else {
        Verdict::Fail(hits.join("; "))
    }
}

/// The could-not-run footer. Unknown only: a Fail ran and refused.
fn could_not_run_footer(verdicts: &[Verdict]) -> bool {
    verdicts
        .iter()
        .any(|verdict| matches!(verdict, Verdict::Unknown(_)))
}

fn main() -> ExitCode {
    // INT-256: FIRST statement, before any output. `tool | head -3` must not print a panic.
    // INLINE, NOT the zero_core helper: this crate DELIBERATELY has no zero-core
    // dependency -- see the comment in its Cargo.toml: "a gate that needs an intent ledger to
    // run `cargo fmt` is carrying a house to hold a door open." The body is one line; the
    // reasoning lives in zero_core::restore_sigpipe's doc comment.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let stage = args.first().map(String::as_str).unwrap_or("pre-commit");

    // WHAT A TOOL CAN ANSWER WITHOUT ITS ENVIRONMENT, IT ANSWERS FIRST.
    //
    // `--version` does not need a git repository, but it fell through to the repo check
    // below and was refused with "not a git repository". Measured 2026-09-15 in the
    // INT-247 census: this crate exited 0 on the author's machine and 1 in a clean room,
    // and the divergence was entirely this ordering.
    //
    // ⭐ THE PRINCIPLE, AND `--help` ALREADY FOLLOWED IT: identity questions must be
    // answerable on a BROKEN system, because a broken system is exactly when you ask
    // "wnich version is this?". A tool that needs its world intact to say its own name
    // cannot be diagnosed.
    if stage == "--version" || stage == "-V" {
        println!("zero-gate {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    if stage == "--help" || stage == "-h" {
        eprintln!("zero-gate -- repository-owned quality gates");
        eprintln!();
        eprintln!("  zero-gate pre-commit    secrets, formatting, retired spawns   (default)");
        eprintln!(
            "  zero-gate pre-push      the shell test suite, then core, novashell and nsh-test unit tests"
        );
        eprintln!("  zero-gate all           everything");
        eprintln!();
        eprintln!("Silent on success. A gate that cannot run reports UNKNOWN and fails the run,");
        eprintln!("because a gate that cannot run must never look like a gate that passed.");
        return ExitCode::SUCCESS;
    }

    let Some(root) = repo_root() else {
        eprintln!("{} not a git repository -- nothing to gate", c("31", "✗"));
        return ExitCode::FAILURE;
    };
    provenance(&root);
    let staged = staged_files();
    let mut gates: Vec<Gate> = Vec::new();

    if stage != "pre-push" {
        gates.push(Gate {
            name: "secrets",
            verdict: gate_ripsecrets(&root, &staged),
        });
        gates.push(Gate {
            name: "gitleaks",
            verdict: gate_gitleaks(&root, &staged),
        });
        gates.push(Gate {
            name: "formatting",
            verdict: gate_rustfmt(&root, &staged),
        });
        gates.push(Gate {
            name: "retired spawns",
            verdict: gate_retired_spawns(&root),
        });
    }
    if stage == "pre-push" || stage == "all" {
        gates.push(Gate {
            name: "shell tests",
            verdict: run_repo_script(&root, ".githooks/lib/nsh-test-gate.sh", &[]),
        });
        gates.push(Gate {
            name: "core tests",
            verdict: gate_cargo_tests(&root, "core"),
        });
        gates.push(Gate {
            name: "novashell tests",
            verdict: gate_cargo_tests(&root, "novashell"),
        });
        gates.push(Gate {
            name: "nsh-test tests",
            verdict: gate_cargo_tests(&root, "nsh-test"),
        });
    }

    let mut bad = false;
    for g in &gates {
        match &g.verdict {
            Verdict::Pass | Verdict::Skipped => {}
            Verdict::Fail(why) => {
                bad = true;
                eprintln!("{} {:<12} {}", c("31", "✗"), g.name, why);
            }
            Verdict::Unknown(why) => {
                bad = true;
                eprintln!("{} {:<12} {}", c("33", "?"), g.name, why);
            }
        }
    }
    let verdicts: Vec<Verdict> = gates.into_iter().map(|g| g.verdict).collect();

    if could_not_run_footer(&verdicts) {
        eprintln!();
        eprintln!(
            "  {}",
            c(
                "2",
                "a gate that could not run is not a gate that passed -- fix or install, then retry"
            )
        );
    }
    if bad {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int384_failed_tests_are_named_from_cargo_lines() {
        let out = "running 2 tests\ntest a::ok ... ok\ntest b::bad ... FAILED\ntest c::worse ... FAILED\n";
        assert_eq!(super::failed_tests(out), vec!["b::bad", "c::worse"]);
        assert!(super::failed_tests("test a ... ok\n").is_empty());
    }

    #[test]
    fn int384_a_glued_result_line_still_names_the_failing_test() {
        let out = "test a::ok ... oktest b::ok ... \ntest c::bad ... FAILED\n\nfailures:\n\n---- c::bad stdout ----\nboom\n\nfailures:\n    c::bad\n\ntest result: FAILED. 2 passed; 1 failed\n";
        assert_eq!(super::failed_tests(out), vec!["c::bad"]);
    }

    #[test]
    fn f0016_fail_only_has_no_footer() {
        let verdicts = [Verdict::Fail("red test".into())];
        assert!(
            !super::could_not_run_footer(&verdicts),
            "Fail alone must not print the could-not-run footer"
        );
    }

    #[test]
    fn f0016_unknown_only_has_footer() {
        let verdicts = [Verdict::Unknown("could not run".into())];
        assert!(super::could_not_run_footer(&verdicts));
    }

    #[test]
    fn f0016_fail_and_unknown_has_footer() {
        let verdicts = [
            Verdict::Fail("red test".into()),
            Verdict::Unknown("could not run".into()),
        ];
        assert!(super::could_not_run_footer(&verdicts));
    }

    #[test]
    fn f0016_pass_and_skip_have_no_footer() {
        let verdicts = [Verdict::Pass, Verdict::Skipped];
        assert!(!super::could_not_run_footer(&verdicts));
    }

    #[test]
    fn a_finding_keeps_its_place_and_loses_its_content() {
        let out = redact_findings("leak.txt:1:token = ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n");
        assert_eq!(out, vec!["leak.txt:1".to_string()]);
        assert!(!out.concat().contains("ghp_"));
    }

    #[test]
    fn content_with_colons_is_still_withheld() {
        let out = redact_findings("a/b.toml:12:url = https://user:pass@host:5432/db\n");
        assert_eq!(out, vec!["a/b.toml:12".to_string()]);
    }

    #[test]
    fn an_unreadable_line_is_withheld_not_echoed() {
        let out = redact_findings("secret-without-a-location\n");
        assert_eq!(out.len(), 1);
        assert!(!out[0].contains("secret-without-a-location"));
    }

    #[test]
    fn nothing_found_is_nothing_reported() {
        assert!(redact_findings("\n  \n").is_empty());
    }

    fn scratch_repo(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!(
            "int382-gate-{}-{}-{}",
            std::process::id(),
            name,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::write(
            p.join("Cargo.toml"),
            "[package]\nname = \"g\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[lib]\npath = \"src/lib.rs\"\n",
        )
        .unwrap();
        let git = |args: &[&str]| {
            let s = std::process::Command::new("git")
                .args(args)
                .current_dir(&p)
                .status()
                .unwrap();
            assert!(s.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "t@t.t"]);
        git(&["config", "user.name", "t"]);
        p
    }

    fn rustfmt_available() -> bool {
        std::process::Command::new("cargo")
            .args(["fmt", "--", "--version"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    #[test]
    fn int382_fmt_with_unstaged_hunks_is_refused() {
        if !rustfmt_available() {
            return;
        }
        let root = scratch_repo("unstaged");
        // One staged line and a later unstaged line on the same file.
        std::fs::write(root.join("src/lib.rs"), "pub fn a(){let x=1;}\n").unwrap();
        let _ = std::process::Command::new("git")
            .args(["add", "src/lib.rs"])
            .current_dir(&root)
            .status()
            .unwrap();
        std::fs::write(
            root.join("src/lib.rs"),
            "pub fn a(){let x=1;}\npub fn unstaged(){let y=2;}\n",
        )
        .unwrap();
        let staged = vec!["src/lib.rs".to_string()];
        let v = gate_rustfmt(&root, &staged);
        let cached = String::from_utf8(
            std::process::Command::new("git")
                .args(["show", ":src/lib.rs"])
                .current_dir(&root)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&root);
        match v {
            Verdict::Fail(m) => {
                assert!(
                    m.to_lowercase().contains("unstaged"),
                    "message must mention unstaged changes: {m}"
                );
                assert!(
                    !cached.contains("unstaged"),
                    "the unstaged function must not have been staged"
                );
            }
            Verdict::Pass => panic!("expected Fail, got Pass"),
            Verdict::Unknown(m) => panic!("expected Fail, got Unknown: {m}"),
            Verdict::Skipped => panic!("expected Fail, got Skipped"),
        }
    }

    /// Guard: a staged file with no unstaged changes may still be formatted and re-staged.
    #[test]
    fn int382_fmt_clean_staged_file_still_passes() {
        if !rustfmt_available() {
            return;
        }
        let root = scratch_repo("clean");
        std::fs::write(root.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
        let _ = std::process::Command::new("git")
            .args(["add", "src/lib.rs"])
            .current_dir(&root)
            .status()
            .unwrap();
        let staged = vec!["src/lib.rs".to_string()];
        let v = gate_rustfmt(&root, &staged);
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            matches!(v, Verdict::Pass),
            "a clean staged file must still pass"
        );
    }
}
