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
    /// target/release/nsh is newer than the tested binary and the bytes differ.
    pub built_differs: bool,
    pub built_path: String,
    pub built_when: String,
    pub built_bytes: String,
    pub tested_when: String,
    pub tested_bytes: String,
    pub category_names: Vec<String>,
    pub build_compare: String,
}

/// Colour switch. Off means every method returns the text unchanged.
#[derive(Clone, Copy)]
pub struct Paint(pub bool);

impl Paint {
    fn wrap(self, code: &str, text: &str) -> String {
        if self.0 {
            format!("\u{1b}[{code}m{text}\u{1b}[0m")
        } else {
            text.to_string()
        }
    }
    pub fn green(self, text: &str) -> String {
        self.wrap("32", text)
    }
    pub fn red(self, text: &str) -> String {
        self.wrap("31", text)
    }
    pub fn yellow(self, text: &str) -> String {
        self.wrap("33", text)
    }
    pub fn bold(self, text: &str) -> String {
        self.wrap("1", text)
    }
}

/// Colour is on for a terminal, off for a pipe, off under NO_COLOR or TERM=dumb,
/// and forced on by CLICOLOR_FORCE (not empty, not 0). The caller reads the environment.
pub fn colour_wanted(is_tty: bool, no_color: bool, term_dumb: bool, force: bool) -> bool {
    if force {
        return true;
    }
    is_tty && !no_color && !term_dumb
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

pub fn render_info(facts: &Facts) -> String {
    let _ = facts.categories;
    let mut workers = format!(
        "{} cases in {} categories, {} workers",
        facts.cases,
        facts.category_names.len(),
        facts.workers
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
shell    nsh {shell_version}{build}  {shell_path}
source   {source}
home     {home}
ledger   {ledger}
cache    {cache}
results  {results}
categories  {category_names}
built    {built_path}  {built_when}  {built_bytes}
tested   {shell_path}  {tested_when}  {tested_bytes}
compare   {build_compare}
",
        version = facts.version,
        shell_version = facts.shell_version,
        build = if facts.shell_build == facts.shell_path {
            String::new()
        } else {
            format!(" build {}", facts.shell_build)
        },
        shell_path = facts.shell_path,
        source = facts.source,
        ledger = facts.ledger,
        cache = facts.cache,
        built_path = facts.built_path,
        built_when = facts.built_when,
        built_bytes = facts.built_bytes,
        tested_when = facts.tested_when,
        tested_bytes = facts.tested_bytes,
        category_names = facts.category_names.join(", "),
        build_compare = facts.build_compare,
    )
}

/// Box and mark characters, written as escapes so the source stays ASCII.
const TOP: &str = "\u{256d}\u{2500}";
const SIDE: &str = "\u{2502}";
const BOTTOM: &str = "\u{2570}";
const DASH: &str = "\u{2500}";
const RULE: &str = "\u{2501}";
const TUBE: &str = "\u{1f9ea}";
const OK: &str = "\u{2705}";
const WARN: &str = "\u{26a0}\u{fe0f}";
const BAD: &str = "\u{274c}";
const HEART: &str = "\u{1f49a}";

/// The header of a run, boxed like the doctor screen: the title line, one line
/// for each thing that is wrong, and the bottom edge.
pub fn render_header(facts: &Facts, paint: Paint) -> String {
    let mut title = format!(
        "{TOP} {TUBE} nsh-test {} {DASH}{DASH} NovaShell {} {DASH}{DASH} {} cases",
        facts.version, facts.shell_version, facts.cases
    );
    if facts.strict {
        title.push_str(&format!(" {DASH}{DASH} STRICT"));
    }
    let mut out = format!("{}\n", paint.bold(&title));
    let mut problems: Vec<(bool, String)> = Vec::new();
    if facts.source.contains("MISMATCH") {
        problems.push((true, facts.source.clone()));
    }
    // Shown only when target/release/nsh is newer and the bytes differ.
    // No warning when the installed binary is newer, or when a file or a
    // time cannot be read.
    if facts.built_differs {
        problems.push((
            false,
            "you built a newer nsh than the one installed -- run: ship nsh".to_string(),
        ));
    }
    if !facts.account_home {
        problems.push((
            false,
            format!(
                "HOME is a scratch home, not the account home: {}",
                facts.home
            ),
        ));
    }
    if facts.partial {
        problems.push((false, "partial run: results are not stored".to_string()));
    }
    for (serious, text) in problems {
        let line = format!("{SIDE}  {WARN}  {text}");
        let line = if serious {
            paint.red(&line)
        } else {
            paint.yellow(&line)
        };
        out.push_str(&format!("{line}\n"));
    }
    out.push_str(&format!("{BOTTOM}{}\n", DASH.repeat(49)));
    out
}

/// One case line status token.
pub fn status_token(passed: bool, skipped: bool, paint: Paint) -> String {
    if skipped {
        paint.yellow("[skip]")
    } else if passed {
        paint.green("[pass]")
    } else {
        paint.red("[fail]")
    }
}

pub fn render_footer(footer: &Footer, paint: Paint) -> String {
    let skipped: usize = footer.skips.iter().map(|g| g.names.len()).sum();
    let blocked = footer.strict && skipped > 0;
    let passed = paint.green(&format!("{OK} Passed: {}", footer.passed));
    let skips = format!("{WARN}  Skipped: {skipped}");
    let skips = if skipped > 0 {
        paint.yellow(&skips)
    } else {
        skips
    };
    let failed = format!("{BAD} Failed: {}", footer.failed);
    let failed = if footer.failed > 0 {
        paint.red(&failed)
    } else {
        failed
    };
    let mut out = format!("{}\n", RULE.repeat(41));
    out.push_str(&format!(
        "{passed}   {skips}   {failed}   {} cases in {} s\n",
        footer.cases, footer.seconds
    ));
    for group in &footer.skips {
        let shown: Vec<&str> = group.names.iter().take(3).map(String::as_str).collect();
        out.push_str(&format!(
            "{}\n",
            paint.yellow(&format!(
                "  {} ({}): {}",
                group.reason,
                group.names.len(),
                shown.join(", ")
            ))
        ));
    }
    if blocked {
        out.push_str(&format!(
            "{}\n",
            paint.red(&format!(
                "  {skipped} skipped, counted as failures (STRICT)"
            ))
        ));
    }
    if footer.failed > 0 {
        out.push_str(&format!(
            "{}\n",
            paint.red(&format!("{BAD} {} tests failed", footer.failed))
        ));
    } else if footer.passed > 0 && !blocked {
        out.push_str(&format!(
            "{}\n",
            paint.green(&format!("{HEART} All tests passed"))
        ));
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
  nsh-test --info           show where the run reads and writes, then exit
  nsh-test --version, -V    print the version and exit
  nsh-test --help, -h, help print this text and exit

  NSH_BIN                   the shell under test
  DEADWOOD_BIN              the zero-deadwood binary under test
  NSH_TEST_JOBS             workers; 1 is serial. Unset uses up to eight.
  NSH_TEST_STRICT           same switch as --strict when set to 1
  NO_COLOR                  no colour; CLICOLOR_FORCE=1 forces colour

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
            built_differs: false,
            built_path: "target/release/nsh".into(),
            built_when: "unknown".into(),
            built_bytes: "unknown".into(),
            tested_when: "unknown".into(),
            tested_bytes: "unknown".into(),
            category_names: vec!["repl".into(), "tilde".into(), "pipes".into()],
            build_compare: "same bytes".into(),
        }
    }

    #[test]
    fn int385_banner_header_names_the_run() {
        let text = render_info(&facts(false, false, true));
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
        let text = render_info(&facts(true, true, false));
        assert!(text.contains("12 cases in 3 categories, 4 workers, STRICT"));
        assert!(text.contains("home     /tmp/h (scratch: NOT the account home)"));
        assert!(text.contains("results  not stored (partial run)"));
    }

    #[test]
    fn int385_banner_header_says_unknown_when_the_shell_does_not() {
        let mut f = facts(false, false, true);
        f.shell_version = "unknown".into();
        f.shell_build = "unknown".into();
        let text = render_info(&f);
        assert!(text.contains("shell    nsh unknown build unknown  /tmp/nsh"));
        f.shell_version = "6.2.7".into();
        f.shell_build = "/tmp/nsh".into();
        let text = render_info(&f);
        assert!(text.contains("shell    nsh 6.2.7  /tmp/nsh\n"));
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
        let text = render_footer(&footer, Paint(false));
        assert!(text.contains("Passed: 2   "));
        assert!(text.contains("Failed: 1   "));
        assert!(text.contains("Skipped: 5   "));
        assert!(text.contains("  could not read: machine.board (4): a, b, c\n"));
        assert!(text.contains("  other (1): e\n"));
        assert!(text.contains("   5 cases in 3 s\n"));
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
        assert!(render_footer(&clean, Paint(false)).contains("All tests passed\n"));
        let none = Footer {
            passed: 0,
            failed: 0,
            cases: 0,
            seconds: 0,
            strict: false,
            skips: vec![],
        };
        assert!(!render_footer(&none, Paint(false)).contains("All tests passed"));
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
        assert!(!render_footer(&strict_skip, Paint(false)).contains("All tests passed"));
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
        let text = render_footer(&strict_skip, Paint(false));
        assert!(text.contains("  1 skipped, counted as failures (STRICT)\n"));
        assert!(!text.contains("All tests passed"));
        let mut open = strict_skip;
        open.strict = false;
        let plain = render_footer(&open, Paint(false));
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
        let clean = render_footer(&strict_clean, Paint(false));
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
            "--info",
            "NO_COLOR",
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

#[cfg(test)]
mod int387_header_tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            version: "9.8.7".into(),
            cases: 12,
            categories: 3,
            workers: 4,
            strict: false,
            shell_version: "6.2.7".into(),
            shell_build: "abc".into(),
            shell_path: "/tmp/nsh".into(),
            source: "Cargo.toml 9.8.7 -- matches".into(),
            home: "/tmp/h".into(),
            account_home: true,
            ledger: "/tmp/state/state.db".into(),
            cache: "/tmp/cache".into(),
            partial: false,
            built_differs: false,
            built_path: "target/release/nsh".into(),
            built_when: "unknown".into(),
            built_bytes: "unknown".into(),
            tested_when: "unknown".into(),
            tested_bytes: "unknown".into(),
            category_names: vec!["repl".into(), "tilde".into(), "pipes".into()],
            build_compare: "same bytes".into(),
        }
    }

    #[test]
    fn a_clean_run_has_the_title_and_the_bottom_edge_only() {
        let text = render_header(&facts(), Paint(false));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0],
            "\u{256d}\u{2500} \u{1f9ea} nsh-test 9.8.7 \u{2500}\u{2500} NovaShell 6.2.7 \u{2500}\u{2500} 12 cases"
        );
        assert!(lines[1].starts_with("\u{2570}\u{2500}"));
    }

    #[test]
    fn strict_is_named_on_the_one_line() {
        let mut f = facts();
        f.strict = true;
        let text = render_header(&f, Paint(false));
        assert!(text
            .lines()
            .next()
            .unwrap()
            .ends_with("12 cases \u{2500}\u{2500} STRICT"));
    }

    #[test]
    fn each_problem_gets_one_line_and_nothing_else_does() {
        let mut f = facts();
        f.source =
            "Cargo.toml 9.8.7 -- MISMATCH: 9.8.8 in the tree; UNBUILT CHANGES ARE NOT COVERED"
                .into();
        f.built_differs = true;
        f.account_home = false;
        f.partial = true;
        let text = render_header(&f, Paint(false));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 6);
        assert!(lines[1].starts_with("\u{2502}  \u{26a0}\u{fe0f}  Cargo.toml 9.8.7 -- MISMATCH"));
        assert!(lines[2].contains("you built a newer nsh than the one installed -- run: ship nsh"));
        assert!(lines[3].contains("scratch home") && lines[3].contains("/tmp/h"));
        assert!(lines[4].contains("partial run") && lines[4].contains("not stored"));
        for gone in ["ledger", "cache", "workers", "state.db", "/tmp/nsh"] {
            assert!(!text.contains(gone), "the header must not print {gone}");
        }
    }

    #[test]
    fn pass_is_green_fail_is_red_skip_is_yellow() {
        let on = Paint(true);
        assert_eq!(status_token(true, false, on), "\u{1b}[32m[pass]\u{1b}[0m");
        assert_eq!(status_token(false, false, on), "\u{1b}[31m[fail]\u{1b}[0m");
        assert_eq!(status_token(false, true, on), "\u{1b}[33m[skip]\u{1b}[0m");
        let off = Paint(false);
        assert_eq!(status_token(true, false, off), "[pass]");
        assert_eq!(status_token(false, false, off), "[fail]");
        assert_eq!(status_token(false, true, off), "[skip]");
    }

    #[test]
    fn the_footer_is_green_when_clean_and_red_when_anything_failed() {
        let clean = Footer {
            passed: 4,
            failed: 0,
            cases: 4,
            seconds: 1,
            strict: false,
            skips: vec![],
        };
        let text = render_footer(&clean, Paint(true));
        assert!(text.contains("\u{1b}[32m\u{2705} Passed: 4\u{1b}[0m"));
        assert!(text.contains("\u{1b}[32m\u{1f49a} All tests passed\u{1b}[0m\n"));
        assert!(!text.contains("\u{1b}[31m"));
        let bad = Footer {
            passed: 3,
            failed: 1,
            cases: 4,
            seconds: 1,
            strict: false,
            skips: vec![],
        };
        let text = render_footer(&bad, Paint(true));
        assert!(text.contains("\u{1b}[31m\u{274c} Failed: 1\u{1b}[0m"));
        assert!(text.contains("\u{1b}[31m\u{274c} 1 tests failed\u{1b}[0m\n"));
        assert!(!text.contains("All tests passed"));
    }

    #[test]
    fn no_colour_text_has_no_escape_byte() {
        let bad = Footer {
            passed: 3,
            failed: 1,
            cases: 5,
            seconds: 1,
            strict: true,
            skips: vec![SkipGroup {
                reason: "r".into(),
                names: vec!["x".into()],
            }],
        };
        assert!(!render_footer(&bad, Paint(false)).contains('\u{1b}'));
        assert!(!render_header(&facts(), Paint(false)).contains('\u{1b}'));
    }

    #[test]
    fn colour_rule_terminal_pipe_no_color_dumb_and_force() {
        assert!(colour_wanted(true, false, false, false));
        assert!(!colour_wanted(false, false, false, false));
        assert!(!colour_wanted(true, true, false, false));
        assert!(!colour_wanted(true, false, true, false));
        assert!(colour_wanted(false, true, true, true));
    }
}

#[cfg(test)]
mod int388_banner_tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            version: "2.4.0".into(),
            cases: 326,
            categories: 10,
            workers: 4,
            strict: false,
            shell_version: "6.2.7".into(),
            shell_build: "abc".into(),
            shell_path: "/tmp/nsh".into(),
            source: "Cargo.toml 2.4.0 -- matches".into(),
            home: "/tmp/h".into(),
            account_home: true,
            ledger: "/tmp/state/state.db".into(),
            cache: "/tmp/cache".into(),
            partial: false,
            built_differs: true,
            built_path: "target/release/nsh".into(),
            built_when: "unknown".into(),
            built_bytes: "unknown".into(),
            tested_when: "unknown".into(),
            tested_bytes: "unknown".into(),
            category_names: vec!["repl".into(), "tilde".into(), "pipes".into()],
            build_compare: "built binary is newer and differs".into(),
        }
    }

    #[test]
    fn int388_header_warning_says_a_newer_nsh_was_built() {
        let text = render_header(&facts(), Paint(false));
        assert!(
            text.contains("you built a newer nsh than the one installed -- run: ship nsh"),
            "the header did not say a newer nsh was built: {text}"
        );
    }
}
