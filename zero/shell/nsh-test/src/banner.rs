//! Plain-text banner for nsh-test. No I/O and no environment reads.
//! main gathers the facts and applies colour.

/// What this run is, already resolved by main.
pub struct Facts {
    pub version: String,
    pub cases: usize,
    pub categories: usize,
    pub workers: usize,
    pub strict: bool,
    pub shell_version: String,
    pub shell_build: String,
    pub shell_path: String,
    pub source: String,
    pub home: String,
    pub account_home: bool,
    pub ledger: String,
    pub cache: String,
    pub partial: bool,
}

/// The counts and the skip reasons, already grouped by main.
pub struct SkipGroup {
    pub reason: String,
    pub names: Vec<String>,
}

pub struct Footer {
    pub passed: usize,
    pub failed: usize,
    pub cases: usize,
    pub seconds: u64,
    pub strict: bool,
    pub skips: Vec<SkipGroup>,
}

pub fn render_header(facts: &Facts) -> String {
    let mut workers = format!(
        "{} cases in {} categories, {} workers",
        facts.cases, facts.categories, facts.workers
    );
    if facts.strict {
        workers.push_str(", STRICT");
    }
    let home = if facts.account_home {
        format!("{} (account home)", facts.home)
    } else {
        format!("{} (scratch: NOT the account home)", facts.home)
    };
    let results = if facts.partial {
        "not stored (partial run)".to_string()
    } else {
        format!("stored in {}", facts.ledger)
    };
    format!(
        "\
----------------------------------------------
nsh-test {version} -- the NovaShell behaviour suite
{workers}
shell    nsh {shell_version} build {shell_build}  {shell_path}
source   {source}
home     {home}
ledger   {ledger}
cache    {cache}
results  {results}
",
        version = facts.version,
        shell_version = facts.shell_version,
        shell_build = facts.shell_build,
        shell_path = facts.shell_path,
        source = facts.source,
        ledger = facts.ledger,
        cache = facts.cache,
    )
}

pub fn render_footer(footer: &Footer) -> String {
    let total = footer.passed + footer.failed;
    let skipped: usize = footer.skips.iter().map(|g| g.names.len()).sum();
    let mut out = format!("Results: {} / {} passed\n", footer.passed, total);
    out.push_str(&format!("{skipped} skipped\n"));
    for group in &footer.skips {
        let shown: Vec<&str> = group.names.iter().take(3).map(String::as_str).collect();
        out.push_str(&format!(
            "  {} ({}): {}\n",
            group.reason,
            group.names.len(),
            shown.join(", ")
        ));
    }
    out.push_str(&format!("{} cases in {} s\n", footer.cases, footer.seconds));
    let blocked = footer.strict && skipped > 0;
    if blocked {
        out.push_str(&format!(
            "  {skipped} skipped, counted as failures (STRICT)\n"
        ));
    }
    if footer.failed == 0 && footer.passed > 0 && !blocked {
        out.push_str("All tests passed\n");
    }
    out
}

pub fn help_text() -> String {
    "\
nsh-test -- the NovaShell behaviour suite

  nsh-test                  run every case
  nsh-test --failed         show only what failed
  nsh-test --category=<c>   run only that category
  nsh-test --coverage       list every category
  nsh-test --perf           show timing by category
  nsh-test --strict         a skip is a failure
  nsh-test --version, -V    print the version and exit
  nsh-test --help, -h, help print this text and exit

  NSH_BIN                   the shell under test
  DEADWOOD_BIN              the zero-deadwood binary under test
  NSH_TEST_JOBS             workers; 1 is serial. Unset uses up to eight.
  NSH_TEST_STRICT           same switch as --strict when set to 1

Exit 0: every selected case passed, and under strict none were skipped.
Exit 1: a case failed, or strict turned a skip into a failure.
Exit 2: a bad argument, an unknown category, or nothing selected.
"
    .to_string()
}

/// The stored last-run sentence. One percent sign, and all ten categories.
pub fn fact_line(passed: usize, total: usize, commit: &str) -> String {
    let rate = if total == 0 {
        0
    } else {
        (passed * 100) / total
    };
    format!(
        "nsh-test last run: {passed}/{total} passed ({rate}%). Commit: {commit}. All categories: repl, tilde, pipes, vocabulary, heredoc, signals, regression, performance, hostile, leak."
    )
}

/// The stored alert. One percent sign, same as the last-run sentence.
pub fn alert_line(passed: usize, total: usize) -> String {
    let rate = if total == 0 {
        0
    } else {
        (passed * 100) / total
    };
    format!(
        "ALERT: nsh-test regression detected. Only {passed}/{total} tests passing ({rate}%). Immediate attention required."
    )
}

#[cfg(test)]
mod int385_banner_tests {
    use super::*;

    fn source_line() -> String {
        format!(
            "{}{}",
            "zero/", "shell/nsh-test/Cargo.toml 2.2.10 -- matches"
        )
    }

    fn facts(partial: bool, strict: bool, account: bool) -> Facts {
        Facts {
            version: "2.2.10".into(),
            cases: 12,
            categories: 3,
            workers: 4,
            strict,
            shell_version: "6.2.7".into(),
            shell_build: "abc".into(),
            shell_path: "/tmp/nsh".into(),
            source: source_line(),
            home: "/tmp/h".into(),
            account_home: account,
            ledger: "/tmp/state/state.db".into(),
            cache: "/tmp/cache".into(),
            partial,
        }
    }

    #[test]
    fn int385_banner_header_names_the_run() {
        let text = render_header(&facts(false, false, true));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "----------------------------------------------");
        assert_eq!(lines[1], "nsh-test 2.2.10 -- the NovaShell behaviour suite");
        assert_eq!(lines[2], "12 cases in 3 categories, 4 workers");
        assert_eq!(lines[3], "shell    nsh 6.2.7 build abc  /tmp/nsh");
        assert_eq!(lines[4], format!("source   {}", source_line()));
        assert_eq!(lines[5], "home     /tmp/h (account home)");
        assert_eq!(lines[6], "ledger   /tmp/state/state.db");
        assert_eq!(lines[7], "cache    /tmp/cache");
        assert_eq!(lines[8], "results  stored in /tmp/state/state.db");
    }

    #[test]
    fn int385_banner_header_marks_strict_scratch_and_partial() {
        let text = render_header(&facts(true, true, false));
        assert!(text.contains("12 cases in 3 categories, 4 workers, STRICT"));
        assert!(text.contains("home     /tmp/h (scratch: NOT the account home)"));
        assert!(text.contains("results  not stored (partial run)"));
    }

    #[test]
    fn int385_banner_header_says_unknown_when_the_shell_does_not() {
        let mut f = facts(false, false, true);
        f.shell_version = "unknown".into();
        f.shell_build = "unknown".into();
        let text = render_header(&f);
        assert!(text.contains("shell    nsh unknown build unknown  /tmp/nsh"));
    }

    #[test]
    fn int385_banner_footer_groups_skip_reasons() {
        let footer = Footer {
            passed: 2,
            failed: 1,
            cases: 5,
            seconds: 3,
            strict: false,
            skips: vec![
                SkipGroup {
                    reason: "could not read: machine.board".into(),
                    names: vec!["a".into(), "b".into(), "c".into(), "d".into()],
                },
                SkipGroup {
                    reason: "other".into(),
                    names: vec!["e".into()],
                },
            ],
        };
        let text = render_footer(&footer);
        assert!(text.starts_with("Results: 2 / 3 passed\n"));
        assert!(text.contains("5 skipped\n"));
        assert!(text.contains("  could not read: machine.board (4): a, b, c\n"));
        assert!(text.contains("  other (1): e\n"));
        assert!(text.contains("5 cases in 3 s\n"));
        assert!(!text.contains("All tests passed"));
    }

    #[test]
    fn int385_banner_footer_announces_a_pass_only_when_one_passed() {
        let clean = Footer {
            passed: 4,
            failed: 0,
            cases: 4,
            seconds: 1,
            strict: false,
            skips: vec![],
        };
        assert!(render_footer(&clean).contains("All tests passed\n"));
        let none = Footer {
            passed: 0,
            failed: 0,
            cases: 0,
            seconds: 0,
            strict: false,
            skips: vec![],
        };
        assert!(!render_footer(&none).contains("All tests passed"));
        let strict_skip = Footer {
            passed: 1,
            failed: 0,
            cases: 2,
            seconds: 1,
            strict: true,
            skips: vec![SkipGroup {
                reason: "later".into(),
                names: vec!["z".into()],
            }],
        };
        assert!(!render_footer(&strict_skip).contains("All tests passed"));
    }

    #[test]
    fn int385_banner_footer_names_a_strict_skip() {
        let strict_skip = Footer {
            passed: 1,
            failed: 0,
            cases: 2,
            seconds: 1,
            strict: true,
            skips: vec![SkipGroup {
                reason: "later".into(),
                names: vec!["z".into()],
            }],
        };
        let text = render_footer(&strict_skip);
        assert!(text.contains("  1 skipped, counted as failures (STRICT)\n"));
        assert!(!text.contains("All tests passed"));
        let mut open = strict_skip;
        open.strict = false;
        let plain = render_footer(&open);
        assert!(!plain.contains("counted as failures"));
        assert!(plain.contains("All tests passed\n"));
        let strict_clean = Footer {
            passed: 1,
            failed: 0,
            cases: 1,
            seconds: 1,
            strict: true,
            skips: vec![],
        };
        let clean = render_footer(&strict_clean);
        assert!(clean.contains("All tests passed\n"));
        assert!(!clean.contains("counted as failures"));
    }

    #[test]
    fn int385_banner_help_names_every_switch() {
        let text = help_text();
        assert!(text.starts_with("nsh-test -- the NovaShell behaviour suite\n"));
        for needle in [
            "--failed",
            "--category",
            "--coverage",
            "--perf",
            "--strict",
            "--version",
            "-V",
            "--help",
            "-h",
            "help",
            "NSH_BIN",
            "DEADWOOD_BIN",
            "NSH_TEST_JOBS",
            "NSH_TEST_STRICT",
            "Exit 0",
            "Exit 1",
            "Exit 2",
        ] {
            assert!(text.contains(needle), "help missing {needle}");
        }
    }

    #[test]
    fn int385_banner_fact_line_has_one_percent_and_every_category() {
        let text = fact_line(3, 4, "abc");
        assert!(text.contains("(75%)."));
        assert!(!text.contains("%%"));
        for name in [
            "repl",
            "tilde",
            "pipes",
            "vocabulary",
            "heredoc",
            "signals",
            "regression",
            "performance",
            "hostile",
            "leak",
        ] {
            assert!(text.contains(name), "fact line missing {name}");
        }
    }

    #[test]
    fn int385_banner_alert_line_has_one_percent() {
        let text = alert_line(1, 4);
        assert!(text.contains("(25%)."));
        assert!(!text.contains("%%"));
        assert!(text.starts_with("ALERT:"));
    }
}
