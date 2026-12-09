//! INT-201: the fsh execution engine -- the thing that runs a line, independent of who asked.
//!
//! ★ WHY THIS EXISTS. Until now nothing outside main.rs could execute a line at all. The spine
//! router had one caller, the background door one, the legacy dispatcher two, and every one of them
//! sat inside the REPL loop -- so `fsh -c` could not route through fsh and delegated the whole
//! string to `sh` instead. The pipeline was orchestrated in a loop rather than implemented in a
//! function, and the coupling ran through mutable locals rather than through arguments.
//!
//! ★ THE DIVISION OF LABOUR, and it is the reason this is not a fourth "Context":
//!   `ExecContext`   -- per-command PROVENANCE (raw, expanded, cwd, timestamp, execution id).
//!   `ShellContext`  -- the ephemeral READ-ONLY view variable resolution needs.
//!   `Engine`        -- the long-lived MUTABLE OWNER that produces the other two and runs commands.
//! An Engine owns; a ShellContext is a snapshot it lends out.

use crate::config::BeforeRunRule;
use crate::db::StateDb;
use crate::exec::ShellContext;
use colored::Colorize;
use std::collections::HashMap;
use std::rc::Rc;

/// What executing ONE SEGMENT tells the caller to do next.
///
/// ★ NAMED FOR THE CONTRACT, NOT THE BOUNDARY. Today the unit is a segment: the REPL's
/// `'segments` loop has already split the line. If this later owns the split too, renaming to
/// `ExecutionOutcome` would state the wider contract -- better than overstating scope now.
///
/// ⚠️ TWO VARIANTS BECAUSE THERE ARE EXACTLY TWO, measured: 25 `continue 'segments` and 4
/// `break 'repl`. The 12 `continue 'repl` sites all sit ABOVE the segments loop and stay with
/// the REPL. There is no `break 'segments` anywhere -- `&&`/`||` short-circuiting rides on the
/// per-line `prev_op`, so an "abandon this line" variant would invent a capability fsh lacks.
/// The flow decision, separated from the Engine so it can be tested without one.
///
/// SUCCESS IS READ FROM THE EXIT CODE AND NOWHERE ELSE. INT-171 gate 5 put the rule in one place
/// after bug 968c7be5, where a failure returned a variant a scattered inline check read as success.
/// Re-deriving success from a result variant at another call site IS that bug.
pub(crate) fn chain_skips_with(prev_op: Option<bool>, last_exit: Option<i32>) -> bool {
    match prev_op {
        // No operator: nothing to short-circuit on. A semicolon group ends with None, so a chain
        // resets at every boundary by construction rather than by a special case.
        None => false,
        Some(is_and) => is_and != (last_exit.unwrap_or(0) == 0),
    }
}

#[cfg(test)]
mod chain_flow_tests {
    use super::chain_skips_with;

    #[test]
    fn and_runs_after_success_and_skips_after_failure() {
        assert!(!chain_skips_with(Some(true), Some(0)));
        assert!(chain_skips_with(Some(true), Some(1)));
        assert!(chain_skips_with(Some(true), Some(127)));
    }

    #[test]
    fn or_skips_after_success_and_runs_after_failure() {
        assert!(chain_skips_with(Some(false), Some(0)));
        assert!(!chain_skips_with(Some(false), Some(1)));
    }

    #[test]
    fn no_operator_always_runs() {
        assert!(!chain_skips_with(None, Some(0)));
        assert!(!chain_skips_with(None, Some(1)));
    }

    #[test]
    fn a_missing_exit_code_counts_as_success() {
        // The first segment of a session has no previous result. Treating that as success is what
        // makes `true && echo hi` run at a fresh prompt.
        assert!(!chain_skips_with(Some(true), None));
        assert!(chain_skips_with(Some(false), None));
    }
}

/// What routing one line through the spine tells the caller to do.
///
/// Three outcomes because the router has three, and they were previously encoded by WHICH of five
/// control-flow statements the block happened to reach. A type says it once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteOutcome {
    /// The spine claimed the line and dealt with it. Carry on with the next segment.
    Handled,
    /// The shell should exit.
    ExitShell,
    /// Not the spine's. Fall through to legacy with the source untouched.
    Declined,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentOutcome {
    /// Carry on with the next segment of this command line.
    Next,
    /// The shell should exit.
    ExitShell,
}

/// Everything required to execute one line, and nothing required to draw a prompt.
///
/// ⚠️ EACH FIELD IS HERE FOR A MEASURED REASON (INT-201 gate 1). A census of the REPL loop found
/// eleven bindings; eight of them are session furniture the executor never reads.
pub struct Engine {
    /// Session variables. OWNED and MUTABLE: `FOO=1 cmd` inserts here, and the prefix form must
    /// restore the previous value afterwards -- a failed command has no business mutating durable
    /// state (INT-143 BUG B). `ShellContext` borrows this read-only for resolution.
    shell_vars: HashMap<String, String>,

    /// The last command's exit status. 77 reads and writes in the loop -- the dominant coupling,
    /// and the reason a shared owner was needed at all. `&&` and `||` decide the next segment from
    /// it, so a stale value silently changes control flow rather than merely misreporting.
    last_exit_code: Option<i32>,

    /// The database. A RESOURCE, not state: builtins read it, history and telemetry write
    /// through it, and the alias table lives in it.
    /// ⚠️ Rc, not a plain owner: the completion helper holds `&StateDb` for the WHOLE
    /// session (rustyline stores it), which pinned the engine as immutably borrowed and made
    /// every `&mut self` method uncallable inside the loop. Rc states what was already true --
    /// the database is a SHARED resource, not exclusively-owned execution state. Rc rather
    /// than Arc because no thread in this crate ever takes the db.
    db: Rc<StateDb>,

    /// The repo root. A String rather than a PathBuf because every consumer here takes `&str`.
    core_root: String,

    /// The before-run rules from config.fsh. All five `cfg` uses in the loop were `before_rules`,
    /// so the engine takes the rules and the loop stops needing the config at all.
    before_rules: Vec<BeforeRunRule>,

    /// How many grouping `( ... )` subshells are already running. One nested group is
    /// allowed. Deeper than that is left for a follow-up (INT-328).
    group_depth: u8,

    /// INT-366: how many brace groups `{ ...; }` are running their inside through run_input.
    /// Kept apart from group_depth so a `( )` inside braces follows INT-328's rule unchanged.
    brace_depth: u8,

    /// What the status alone cannot say about the last command, for its record: `stopped`
    /// (finding 12, Ctrl-Z, status 148, which a program may also exit with), `blocked` (finding 7,
    /// refused or declined, nothing ran, status 1) or `empty` (the legacy executor's empty result).
    /// Every set_last_exit clears it, so it never outlives the command it describes.
    last_outcome: Option<&'static str>,
    /// Findings 7 and 10: what an executor reported for the segment now recording -- the text it
    /// ran, and the state and status at the moment it finished -- for the record owner
    /// (record.rs), which writes them when it closes the row. Taken at the executor's end
    /// because code after it can still move the status: the legacy tail sets it again from the
    /// caret file (friday_daemon_event), which says only 0 or 1.
    reported: Option<Reported>,

    /// Finding 10: the text the user typed, when the REPL hands run_input something else -- the
    /// command `!!` or `!pattern` named, or an abbreviation such as `gc`. The record of a top-level
    /// segment keeps this as typed_text. None when the line ran as typed.
    typed_line: Option<String>,
}

/// Findings 7 and 10: what an executor reported for its segment's row. See `report_outcome`.
pub(crate) struct Reported {
    pub executed: Option<String>,
    pub state: &'static str,
    pub exit_code: Option<i32>,
}

impl Engine {
    pub fn new(db: StateDb, core_root: String, before_rules: Vec<BeforeRunRule>) -> Self {
        // INT-383: in a test build, the cache home is a scratch directory before any command can
        // write the caret file. Compiled out of every other build.
        #[cfg(test)]
        crate::test_env::scratch_cache_home();
        Self {
            shell_vars: HashMap::new(),
            last_exit_code: None,
            db: Rc::new(db),
            core_root,
            before_rules,
            group_depth: 0,
            brace_depth: 0,
            last_outcome: None,
            reported: None,
            typed_line: None,
        }
    }

    /// Finding 10: see `typed_line`. The REPL sets it before run_input and clears it after.
    pub fn set_typed_line(&mut self, typed: Option<String>) {
        self.typed_line = typed;
    }

    /// The typed text for a record opened at the top level, when it differs from what runs.
    /// Inside a group the pieces are the group's own text, so no override applies there.
    pub fn typed_line(&self) -> Option<&str> {
        if self.in_group() {
            None
        } else {
            self.typed_line.as_deref()
        }
    }

    /// Finding 7: true when this segment is a `( )` or `{ }` group that try_shell_construct will
    /// run through run_input again. The pieces inside get their own records, so the group itself
    /// does not open one; otherwise each such line would be recorded twice. The conditions are the
    /// ones try_grouping and try_brace_group accept.
    pub fn runs_as_group(&self, line: &str) -> bool {
        (strip_one_group(line).is_some_and(|inner| !inner.is_empty()) && self.group_depth < 2)
            || (crate::brace_group_body(line).is_some() && self.brace_depth < 8)
    }

    /// INT-364: true while a grouping `( ... )` is running its inside through run_input. The
    /// line-level guard saw only the `(`, so every piece inside is judged there. INT-366: the
    /// same for a brace group `{ ...; }`, where the guard saw only the `{`.
    pub fn in_group(&self) -> bool {
        self.group_depth > 0 || self.brace_depth > 0
    }

    /// A second handle to the database, for session-lived holders like the completion helper.
    pub fn db_handle(&self) -> Rc<StateDb> {
        Rc::clone(&self.db)
    }

    /// The database. A SHARED borrow is enough for every caller: not one db method
    /// main.rs calls takes `&mut self` (all nine are `&self`, even the four that write), and
    /// `conn` is public, so `engine.db().conn.execute(..)` needs no extra surface here.
    pub fn db(&self) -> &StateDb {
        &self.db
    }

    /// The repo root, as `&str` because every consumer in the loop takes one.
    pub fn core_root(&self) -> &str {
        &self.core_root
    }

    /// The before-run rules. Every `cfg` use inside the loop was this field, so the
    /// engine takes them by partial move and the loop stops holding a config at all.
    pub fn before_rules(&self) -> &[BeforeRunRule] {
        &self.before_rules
    }

    /// INT-342 `db-browse` -- launch the state.db TUI browser.
    ///
    /// ★ THE FIRST HANDLER MOVED OUT OF THE REPL LOOP. `None` means "not mine, keep looking",
    /// so the REPL stays a chain of guards; `Some(..)` is the outcome it must honour.
    pub fn try_db_browse(&mut self, line: &str) -> Option<SegmentOutcome> {
        if line != "db-browse" && !line.starts_with("db-browse ") {
            return None;
        }
        let table_arg = if line.len() > 10 {
            line[10..].trim().to_string()
        } else {
            String::new()
        };
        let mut cmd = std::process::Command::new("db-browse");
        if !table_arg.is_empty() {
            cmd.arg(&table_arg);
        }
        // INT-189: foreground execution the user invoked -- .status() BLOCKS, so this child's
        // result IS the command result. Discarding it left the prompt reporting the previous one.
        self.set_last_exit(match cmd.status() {
            Ok(status) => Some(crate::exit_status_code(&status)),
            Err(_) => Some(1),
        });
        Some(SegmentOutcome::Next)
    }

    /// Absorb a `CommandResult`: print it, record its exit status, and say what happens next.
    ///
    /// ★ THIS WAS DUPLICATED VERBATIM at the spine-exec door and the spine router, differing only
    /// in one diagnostic string -- hence `source_label`, so the two messages stay distinct rather
    /// than being quietly unified.
    ///
    /// ⚠️ ENGINE DEPENDS ON THE COMMANDS LAYER HERE, deliberately: the engine sits ABOVE commands
    /// and drives it. That is the opposite of the spine's `CommandRunner`, which refuses
    /// `CommandResult` on purpose because plan.rs sits BELOW and must not learn shell types.
    ///
    /// ⚠️ `Exit` returns rather than setting a code: the shell never sets `last_exit` on exit, and
    /// recording one would report the PREVIOUS command's status (the INT-189 stale-value bug).
    pub fn absorb_result(
        &mut self,
        result: crate::commands::CommandResult,
        source_label: &str,
    ) -> SegmentOutcome {
        self.absorb_result_with_jobs(result, source_label, None)
    }

    /// As absorb_result, but able to REGISTER a suspended job.
    ///
    /// THIS IS WHERE THE EVENT BECOMES A JOB. exec discovered the stop and could not act on it;
    /// this function has the table. The invariant: JobTable is the source of truth for jobs, and
    /// CommandResult was only the transport.
    ///
    /// None is HONEST, not a gap. `spine-exec` and any non-interactive caller have no job table
    /// -- the same split try_fg and try_kill already make.
    pub fn absorb_result_with_jobs(
        &mut self,
        result: crate::commands::CommandResult,
        source_label: &str,
        jobs: Option<&mut crate::jobs::JobTable>,
    ) -> SegmentOutcome {
        use crate::commands::CommandResult;
        match result {
            // INT-169: a command that PRINTED succeeded. Without this the previous failure's code
            // survives, and since the chain decision reads it, `false || echo one && echo two`
            // skipped the last part.
            CommandResult::Output(out) => {
                println!("{}", out);
                self.set_last_exit(Some(0));
            }
            CommandResult::Value(v) => {
                println!("{}", v.render());
                // INT-245: ASK THE VALUE. This was Some(0) unconditionally, so a stage that
                // refused reported success -- and since a refusal now produces no stdout, the
                // status is the only thing a script can test.
                self.set_last_exit(Some(v.exit_status()));
            }
            // INT-169: the REAL status, not an assumed 1. `ls /nonexistent` printed "exited 2"
            // while `$?` reported 1 -- the code was formatted into the message and thrown away.
            CommandResult::Error(e, code) => {
                // INT-208 GATE 3: THE SECOND RENDERER, WITH A REAL CONSUMER. NSH_DIAGNOSTIC_JSON
                // makes a failure machine-readable -- what an editor or a tool would ask for, and
                // impossible while the payload was a string formatted for a terminal.
                //
                // ⚠️ A renderer only a test calls would be decoration, which is the charge INT-222
                // makes against the doctor. This one has a caller.
                if std::env::var("NSH_DIAGNOSTIC_JSON").is_ok() {
                    eprintln!("{}", e.to_json());
                } else {
                    eprintln!("{} {}", colored::Colorize::bright_red("x"), e);
                    // The help the diagnostic carries, shown when it has any. INT-199's convention
                    // -- what to do next -- rendered from the model rather than written per site.
                    if let Some(h) = &e.help {
                        eprintln!("  {}", colored::Colorize::dimmed(h.as_str()));
                    }
                }
                self.set_last_exit(Some(code));
            }
            CommandResult::Empty { suspension } => {
                // Finding 12: a suspended command did not finish. bash reports 148 for it.
                let stopped = suspension.is_some();
                if let (Some(s), Some(j)) = (suspension, jobs) {
                    j.register_suspended(s.pgid, &s.label, crate::record::open_execution_id());
                }
                if stopped {
                    self.set_stopped();
                } else {
                    self.set_last_exit(Some(0));
                }
            }
            // Named rather than a catch-all: a `_` arm would silently swallow Exit, so
            // `spine-exec exit` would print instead of leaving the shell.
            // INT-201: the code travels too. Its neighbours above already record one for Error
            // and Empty; Exit was the arm that did not, because it had none to record.
            CommandResult::Exit(code) => {
                // Finding 13: no number means the status of the last command.
                let code = code.unwrap_or(self.last_exit().unwrap_or(0));
                self.set_last_exit(Some(code));
                return SegmentOutcome::ExitShell;
            }
            CommandResult::NotBuiltin => {
                // Unreachable in practice -- execute_plan_dispatch converts NotBuiltin into a
                // direct spawn or an alias diagnostic. Handled honestly rather than panicking.
                eprintln!("  {source_label}: no arm matched and no spawn attempted");
                self.set_last_exit(Some(1));
            }
        }
        SegmentOutcome::Next
    }

    /// INT-169 `friday dismiss [trigger]` -- tell the daemon to drop a pattern.
    ///
    /// ⚠️ Best-effort over the unix socket: if the daemon is absent or silent the command still
    /// succeeds, because dismissing a suggestion nobody is making is not an error.
    pub fn try_friday_dismiss(&mut self, line: &str) -> Option<SegmentOutcome> {
        if line != "friday dismiss" && !line.starts_with("friday dismiss ") {
            return None;
        }
        let trigger = if line == "friday dismiss" {
            "null".to_string()
        } else {
            format!("\"{}\"", line[15..].trim().replace('"', "'"))
        };
        let sock_path = zero_core::paths::daemon_socket().display().to_string();
        let dismiss_json = format!(
            r#"{{"id":3,"payload":{{"FridayDismiss":{{"pattern_trigger":{}}}}}}}"#,
            trigger
        );
        if std::path::Path::new(&sock_path).exists() {
            use std::io::{BufRead, BufReader, Write};
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&sock_path) {
                stream
                    .set_write_timeout(Some(std::time::Duration::from_millis(200)))
                    .ok();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                    .ok();
                let _ = stream.write_all(dismiss_json.as_bytes());
                let _ = stream.write_all(b"\n");
                let mut reader = BufReader::new(&stream);
                let mut resp = String::new();
                if reader.read_line(&mut resp).is_ok() && resp.contains("FridaySpeak") {
                    if let Some(msg) = resp.split("\"message\":\"").nth(1) {
                        if let Some(msg) = msg.split('"').next() {
                            if !msg.is_empty() && msg != "null" {
                                println!("  \u{1f332} Friday: {}", msg);
                            }
                        }
                    }
                }
            }
        }
        // INT-169: record the status rather than leaving the PREVIOUS command's. A stale code here
        // is invisible today, but `&&` is about to read this value to decide whether the next runs.
        self.set_last_exit(Some(0));
        Some(SegmentOutcome::Next)
    }

    /// `friday <subcommand>` -- delegate to `core friday ...`.
    ///
    /// ⚠️ `None` MEANS "KEEP LOOKING", NOT "THE PREFIX DID NOT MATCH". `friday ` matching but
    /// naming no known subcommand deliberately falls through to the FQL guard below it, which is
    /// why this cannot be written as an early-return-on-prefix.
    pub fn try_friday_subcommand(&mut self, line: &str) -> Option<SegmentOutcome> {
        let rest = line.strip_prefix("friday ")?.trim();
        const SUBCMDS: [&str; 19] = [
            "status",
            "suggest",
            "observe",
            "extract-patterns",
            "update-personality",
            "seed-knowledge",
            "learning-loop",
            "vocabulary",
            "propose-intent",
            "phase2-init",
            "phase2-status",
            "plan",
            "temporal-models",
            "detect-temporal-patterns",
            "resolve-contradictions",
            "health-forecast",
            "interrupt-level",
            "cross-intent-patterns",
            "phase2-status-full",
        ];
        let is_sub = SUBCMDS.contains(&rest)
            || rest.starts_with("name-abstraction ")
            || rest.starts_with("ask ");
        if !is_sub {
            return None;
        }
        let mut cmd = std::process::Command::new("core");
        cmd.arg("friday");
        if let Some(q) = rest.strip_prefix("ask ") {
            cmd.arg("ask");
            cmd.arg(q.trim());
        } else {
            for a in rest.split_whitespace() {
                cmd.arg(a);
            }
        }
        // INT-189: foreground execution the user invoked; its status is the command's status.
        self.set_last_exit(match cmd.status() {
            Ok(status) => Some(crate::exit_status_code(&status)),
            Err(_) => Some(1),
        });
        Some(SegmentOutcome::Next)
    }

    /// INT-279 FQL -- `friday where/show/explain/trace/recall <query>`.
    pub fn try_friday_query(&mut self, line: &str) -> Option<SegmentOutcome> {
        const VERBS: [&str; 5] = [
            "friday where ",
            "friday show ",
            "friday explain ",
            "friday trace ",
            "friday recall ",
        ];
        if !VERBS.iter().any(|v| line.starts_with(v)) {
            return None;
        }
        let query = line[7..].trim().to_string(); // strip "friday "
                                                  // INT-189: .output() BLOCKS, so this child's result IS the command result. Discarding it
                                                  // left the prompt reporting the previous command.
        self.set_last_exit(
            match std::process::Command::new("friday-chat")
                .args(["chat", &query])
                .output()
            {
                Ok(out) => {
                    let result = String::from_utf8_lossy(&out.stdout).to_string();
                    if !result.trim().is_empty() {
                        println!("{}", result.trim());
                    }
                    Some(crate::exit_status_code(&out.status))
                }
                Err(_) => Some(1),
            },
        );
        Some(SegmentOutcome::Next)
    }

    /// `let NAME = VALUE` -- set a session variable, with the value expanded first.
    pub fn try_let(&mut self, line: &str) -> Option<SegmentOutcome> {
        let rest = line.trim().strip_prefix("let ")?;
        if let Some(eq) = rest.find(" = ") {
            let name = rest[..eq].trim().to_string();
            let val = rest[eq + 3..]
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_string();
            let expanded = crate::expand_vars(&val, self.vars(), self.last_exit());
            println!(
                "  {} {} = {}",
                colored::Colorize::bright_cyan("→"),
                colored::Colorize::bright_white(name.as_str()),
                colored::Colorize::dimmed(shown_value(&name, &expanded).as_str())
            );
            self.set_var(name, expanded);
            // Finding 11: the assignment worked. Without this `$?` kept the previous command's.
            self.set_last_exit(Some(0));
        } else {
            eprintln!(
                "  {} usage: let <name> = <value>",
                colored::Colorize::bright_red("✗")
            );
            self.set_last_exit(Some(2));
        }
        Some(SegmentOutcome::Next)
    }

    /// `export NAME=VALUE` -- set it in BOTH the process environment and the session.
    ///
    /// ⚠️ Both, deliberately: the environment is what child processes inherit, the session map is
    /// what `$NAME` expansion reads. Setting only one makes them disagree.
    pub fn try_export(&mut self, line: &str) -> Option<SegmentOutcome> {
        // Finding 14: a bare `export` (or `export -p`) lists the exported names, as bash does.
        // It fell through to "command not found". A secret-named value is shown as ***.
        if matches!(line.trim(), "export" | "export -p") {
            let mut vars: Vec<(String, String)> = std::env::vars().collect();
            vars.sort();
            for (name, value) in vars {
                println!("declare -x {}=\"{}\"", name, shown_value(&name, &value));
            }
            self.set_last_exit(Some(0));
            return Some(SegmentOutcome::Next);
        }
        let rest = line.trim().strip_prefix("export ")?;
        // Finding 14: every word is its own NAME=VALUE or NAME, as in bash. The line was split at
        // its first `=` only, so `export A=1 B=2` set A to "1 B=2" and never set B.
        let mut status = 0;
        for word in assignment_words(rest) {
            let (name, val) = match word.split_once('=') {
                Some((n, v)) => (unquoted(n), Some(v.to_string())),
                None => (unquoted(&word), None),
            };
            let expanded = val.map(|v| expand_word(&v, self.vars(), self.last_exit()));
            // INT-372: std::env::set_var panics on an empty name, an `=` in the name or a NUL, and
            // that panic killed the shell (`export =x`). Refuse, status 1, as bash does. A bad
            // word no longer hides behind a good one: `export A=1 =x` sets A and refuses `=x`.
            if !env_name_is_settable(&name) || expanded.as_deref().is_some_and(|v| v.contains('\0'))
            {
                eprintln!("  x export: '{}' is not a valid name", word);
                status = 1;
                continue;
            }
            // `export NAME` exports the value NAME already has. It used to set NAME to "".
            let value = match expanded {
                Some(v) => v,
                None => match self
                    .var(&name)
                    .cloned()
                    .or_else(|| std::env::var(&name).ok())
                {
                    Some(v) => v,
                    None => continue,
                },
            };
            std::env::set_var(&name, &value);
            println!(
                "  {} export {} = {}",
                colored::Colorize::bright_cyan("→"),
                colored::Colorize::bright_white(name.as_str()),
                colored::Colorize::dimmed(shown_value(&name, &value).as_str())
            );
            self.set_var(name, value);
        }
        // Finding 11: status of the export itself, not the command before it.
        self.set_last_exit(Some(status));
        Some(SegmentOutcome::Next)
    }

    /// `unset NAME` -- remove it from both the session and the environment.
    pub fn try_unset(&mut self, line: &str) -> Option<SegmentOutcome> {
        let rest = line.trim().strip_prefix("unset ")?;
        // Finding 14: every word is a name, as in bash. `unset A B` unset nothing: it looked for
        // one variable called "A B".
        let mut status = 0;
        for name in assignment_words(rest).iter().map(|w| unquoted(w)) {
            // INT-372: std::env::remove_var panics on the same names set_var does (`unset =`).
            if !env_name_is_settable(&name) {
                eprintln!("  x unset: '{}' is not a valid name", name);
                status = 1;
                continue;
            }
            let _ = self.remove_var(&name);
            std::env::remove_var(&name);
            println!(
                "  {} unset {}",
                colored::Colorize::bright_cyan("→"),
                colored::Colorize::bright_white(name.as_str())
            );
        }
        // Finding 11: unsetting worked (an unset name is the state asked for): status 0.
        self.set_last_exit(Some(status));
        Some(SegmentOutcome::Next)
    }

    /// INT-262: bare `persist` -- what is stored, one NAME=value per row, the way `export -p`
    /// shows the environment. A store that cannot be read is a failure, never an empty list.
    fn list_persisted(&mut self) -> SegmentOutcome {
        // Bound inside the closure before it returns: the rows borrow `stmt`.
        let read = self
            .db()
            .conn
            .prepare("SELECT key, value FROM shell_persist ORDER BY key")
            .and_then(|mut stmt| {
                let rows = stmt
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<Result<Vec<_>, _>>();
                rows
            });
        match read {
            Err(e) => {
                eprintln!("  x persist: the store could not be read -- {}", e);
                self.set_last_exit(Some(1));
            }
            Ok(rows) if rows.is_empty() => {
                println!("  nothing is persisted");
                self.set_last_exit(Some(0));
            }
            Ok(rows) => {
                for (k, v) in rows {
                    println!("  {}={}", k, v);
                }
                self.set_last_exit(Some(0));
            }
        }
        SegmentOutcome::Next
    }

    /// INT-262: `unpersist NAME` -- the inverse of persist. It removes the stored entry and leaves
    /// the session alone, the mirror of persist, which stores without changing the session.
    /// `unset` keeps its bash meaning: this session only.
    pub fn try_unpersist(&mut self, line: &str) -> Option<SegmentOutcome> {
        let name = line.trim().strip_prefix("unpersist ")?.trim().to_string();
        let removed = self.db().conn.execute(
            "DELETE FROM shell_persist WHERE key = ?1",
            rusqlite::params![&name],
        );
        match removed {
            Err(e) => {
                eprintln!("  x unpersist {}: not removed -- {}", name, e);
                self.set_last_exit(Some(1));
            }
            Ok(0) => {
                // Nothing to remove is the state asked for -- status 0, as unset does.
                println!("  {} is not persisted", name);
                self.set_last_exit(Some(0));
            }
            Ok(_) => {
                if self.var(&name).is_some() || std::env::var(&name).is_ok() {
                    println!("  {} unpersisted; still set until unset", name);
                } else {
                    println!("  {} unpersisted", name);
                }
                self.set_last_exit(Some(0));
            }
        }
        Some(SegmentOutcome::Next)
    }

    /// `persist NAME` -- write a variable to shell_persist so it survives the session.
    pub fn try_persist(&mut self, line: &str) -> Option<SegmentOutcome> {
        // INT-262: bare `persist` lists the store; it used to fall through to an external lookup.
        if line.trim() == "persist" {
            return Some(self.list_persisted());
        }
        let name = line.trim().strip_prefix("persist ")?.trim().to_string();
        // INT-262: every path below decides $?. Until a write succeeds, persist has failed --
        // the variable-not-set branch included. It used to leave the previous command's status.
        self.set_last_exit(Some(1));
        let env_val = std::env::var(&name).ok();
        // INT-262 fix 3: NAME's own value -- the shell variable, else the environment. A line
        // here used to store ANOTHER variable's value when NAME's environment value named one
        // (P=Q, Q=hidden stored "hidden" under P). Ruled remove, 2026-10-05.
        let found = self.var(&name).or(env_val.as_ref()).cloned();
        if let Some(val) = found {
            // INT-262: a refused write is a failure, never "persisted". The old `let _ =` threw
            // this Result away and printed success either way. Bound first, so the borrow of
            // the database ends before set_last_exit needs &mut self.
            let written = self.db().conn.execute(
                "INSERT OR REPLACE INTO shell_persist (key, value) VALUES (?1, ?2)",
                rusqlite::params![&name, &val],
            );
            if let Err(e) = written {
                eprintln!("  x persist {}: not stored -- {}", name, e);
                return Some(SegmentOutcome::Next);
            }
            self.set_last_exit(Some(0));
            println!(
                "  {} {} persisted across sessions",
                colored::Colorize::bright_cyan("→"),
                colored::Colorize::bright_white(name.as_str())
            );
        } else {
            println!(
                "  {} variable '{}' not set — use: export {}=value first",
                colored::Colorize::yellow("⚠️ "),
                name,
                name
            );
        }
        Some(SegmentOutcome::Next)
    }

    /// `friday chat [text]` -- interactive session, or one-shot when text follows.
    ///
    /// ⚠️ Two child shapes: bare `friday chat` inherits the terminal via .status(); with text it
    /// captures via .output(). Both BLOCK, so the child's status IS the command's status.
    pub fn try_friday_chat(&mut self, line: &str) -> Option<SegmentOutcome> {
        if !line.starts_with("friday chat") {
            return None;
        }
        let rest = line[11..].trim().to_string();
        // INT-189: foreground execution the user invoked -- .status()/.output() both BLOCK, so
        // this child's result IS the command result. Discarding it left the prompt
        // reporting the previous command.
        self.set_last_exit(if rest.is_empty() {
            match std::process::Command::new("friday-chat").status() {
                Ok(status) => Some(crate::exit_status_code(&status)),
                Err(_) => Some(1),
            }
        } else {
            match std::process::Command::new("friday-chat")
                .args(["chat", &rest])
                .output()
            {
                Ok(out) => {
                    print!("{}", String::from_utf8_lossy(&out.stdout));
                    Some(crate::exit_status_code(&out.status))
                }
                Err(_) => Some(1),
            }
        });
        Some(SegmentOutcome::Next)
    }

    /// Bare `friday` or `friday <question>` -- ask the daemon over its unix socket.
    ///
    /// ⚠️ Excludes lines containing a pipe: `friday ... | ...` is a PIPELINE, not a question,
    /// and must fall through to the pipeline path rather than being swallowed here.
    pub fn try_friday_ask(&mut self, line: &str) -> Option<SegmentOutcome> {
        if !(line.starts_with("friday")
            && (line == "friday" || line.starts_with("friday "))
            && !line.contains(" | "))
        {
            return None;
        }
        let question = if line == "friday" {
            "what should I work on next?".to_string()
        } else {
            line[7..].trim().to_string()
        };
        println!("  \u{1f332} Friday: {}", "thinking...".dimmed());
        let sock_path = zero_core::paths::daemon_socket().display().to_string();
        let q_escaped = question.replace('"', "'");
        let query_json = format!(
            r#"{{"id":2,"payload":{{"FridayQuery":{{"question":"{}","context":null}}}}}}"#,
            q_escaped
        );
        if std::path::Path::new(&sock_path).exists() {
            use std::io::{BufRead, BufReader, Write};
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&sock_path) {
                stream
                    .set_write_timeout(Some(std::time::Duration::from_millis(500)))
                    .ok();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .ok();
                let _ = stream.write_all(query_json.as_bytes());
                let _ = stream.write_all(b"\n");
                let mut reader = BufReader::new(&stream);
                let mut resp = String::new();
                if reader.read_line(&mut resp).is_ok() && !resp.is_empty() {
                    if resp.contains("FridayAnswer") {
                        if let Some(ans) = resp.split(r#""answer":""#).nth(1) {
                            let ans = ans.split('"').next().unwrap_or("").to_string();
                            println!();
                            println!("  \u{1f332} Friday: {}", ans.bright_white());
                            println!();
                        }
                    }
                }
            }
        } else {
            println!("  \u{26a0}  Friday daemon not running -- start with: zero-daemon &");
        }
        // INT-169: record the status rather than leaving the PREVIOUS command's.
        // the friday query completed. A stale code here is invisible today, but `&&`
        // is about to read this value to decide whether the next part runs.
        self.set_last_exit(Some(0));
        Some(SegmentOutcome::Next)
    }

    /// A line containing `<<` -- delegated whole to sh.
    ///
    /// ⚠️ fsh does not parse heredocs; sh does. Recorded rather than hidden: this is one of the
    /// remaining places the shell hands a construct to sh instead of owning it.
    pub fn try_heredoc(&mut self, line: &str) -> Option<SegmentOutcome> {
        // INT-196: ASK THE RECOGNISER. This tested the raw string, with no space requirement and no
        // quote state, and it is the FIRST heredoc owner on BOTH doors -- run_input serves the REPL
        // and the dash-c path alike, and this sits above the REPL branch that also handles them.
        //
        // ⚠️ THE COST WAS AN ORDINARY COMMAND BEING HANDED TO sh. A quoted pair inside an argument
        // matched, so this claimed the line and delegated the whole thing to sh instead of letting
        // fsh execute it. Proven with a probe at this site: it printed CLAIMED for an ordinary echo
        // whose only doubled bracket was inside double quotes.
        //
        // ★ AND IT CORRECTED THE RECORD. The REPL branch was fixed first and the spurious tip
        // vanished, which read as that fix working -- but this site claims the line before that
        // branch is ever reached, so the tip vanished for a different reason than the commit
        // claimed. The probe found it; the reasoning did not.
        if crate::expand::find_heredoc_intro(line).is_none() {
            return None;
        }

        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg(line)
            .status();
        self.set_last_exit(match status {
            Ok(s) => s.code(),
            Err(_) => Some(1),
        });
        Some(SegmentOutcome::Next)
    }
    /// INT-254 `?<query>` -- natural-language translation, with confirmation before running.
    ///
    /// ⚠️ TWO EXITS, BOTH `Next`: a diagnostic query runs its own steps and returns early,
    /// otherwise the query is translated and offered for confirmation. `None` only means the
    /// line did not start with `?`.
    ///
    /// ⚠️ READS STDIN for the y/n confirmation, so this is INTERACTIVE by nature -- a
    /// non-interactive caller must not reach it. Recorded here rather than discovered later.
    pub fn try_nl_query(&mut self, line: &str) -> Option<SegmentOutcome> {
        if !(line.starts_with('?') && line.len() > 1) {
            return None;
        }
        let query = line[1..].trim();
        // Phase 25 — auto-diagnose for complex queries
        if crate::nl::is_diagnostic(query) {
            println!();
            println!(
                "  {} Auto-diagnosing: {}",
                "🔍".normal(),
                query.bright_white()
            );
            println!();
            let steps = crate::nl::auto_diagnose(query);
            for step in &steps {
                println!("  {} {}", "→".bright_cyan(), step.dimmed());
                // Parse pipeline ops from step
                let pipe_parts: Vec<&str> = step.splitn(2, " | ").collect();
                let base = pipe_parts[0].trim();
                let pipeline_ops = if pipe_parts.len() > 1 {
                    crate::value::parse_pipeline(&format!("x | {}", pipe_parts[1..].join(" | ")))
                } else {
                    vec![]
                };
                // Resolve joins
                let pipeline_ops: Vec<crate::value::PipeOp> = pipeline_ops
                    .into_iter()
                    .map(|op| {
                        if let crate::value::PipeOp::Join { table, on } = op {
                            let right_result =
                                crate::commands::execute(&table, self.db(), self.core_root());
                            if let crate::commands::CommandResult::Value(
                                crate::value::Value::Table(rows),
                            ) = right_result
                            {
                                crate::value::PipeOp::JoinData { rows, on }
                            } else {
                                crate::value::PipeOp::JoinData { rows: vec![], on }
                            }
                        } else {
                            op
                        }
                    })
                    .collect();
                match crate::commands::execute(base, self.db(), self.core_root()) {
                    crate::commands::CommandResult::Value(v) if !pipeline_ops.is_empty() => {
                        println!(
                            "{}",
                            crate::value::apply_pipeline(v, &pipeline_ops).render()
                        );
                    }
                    crate::commands::CommandResult::Value(v) => println!("{}", v.render()),
                    crate::commands::CommandResult::Output(o) => println!("{}", o),
                    _ => {}
                }
                println!();
            }
            // Finding 7: this segment's record closes with the status set here, not a stale one.
            self.set_last_exit(Some(0));
            return Some(SegmentOutcome::Next);
        }
        let custom_patterns = crate::nl::load_toml_patterns(self.core_root());
        match crate::nl::translate_with_custom(query, &custom_patterns) {
            Some(t) => {
                print!("{}", crate::nl::render_translation(&t));
                use std::io::BufRead;
                let stdin = std::io::stdin();
                // Finding 7: end of input is not an answer. An empty LINE (Enter) is the
                // prompt's default yes; no line at all (stdin closed, as under -c) used to be
                // read as that same yes and ran the pipeline unasked. It is a cancel now.
                let answer = stdin.lock().lines().next().and_then(|l| l.ok());
                let yes = matches!(
                    answer
                        .as_deref()
                        .map(|a| a.trim().to_lowercase())
                        .as_deref(),
                    Some("y") | Some("")
                );
                if yes {
                    println!();
                    let code =
                        match crate::commands::execute(&t.pipeline, self.db(), self.core_root()) {
                            crate::commands::CommandResult::Value(v) => {
                                println!("{}", v.render());
                                v.exit_status()
                            }
                            crate::commands::CommandResult::Output(o) => {
                                println!("{}", o);
                                0
                            }
                            crate::commands::CommandResult::Error(e, code) => {
                                eprintln!("  ✗ {}", e);
                                code
                            }
                            // Finding 7: nothing ran, so the record must not say ok.
                            crate::commands::CommandResult::NotBuiltin => {
                                eprintln!("  x {}: not a pipeline nsh can run", t.pipeline);
                                127
                            }
                            _ => 0,
                        };
                    self.set_last_exit(Some(code));
                } else {
                    println!("  ○ cancelled");
                    self.set_blocked();
                }
            }
            None => {
                eprintln!("  ✗ no pattern matched — try: ?memory hogs, ?biggest files");
                self.set_last_exit(Some(1));
            }
        }
        Some(SegmentOutcome::Next)
    }
    /// Background job -- the legacy trailing `&` path.
    ///
    /// MOVED VERBATIM from main.rs (INT-201), then repaired one defect per commit: the spawn
    /// Result is no longer discarded (76305252), and argv is no longer re-derived from text
    /// (this commit -- it goes through commands::tokenize, the shell's one quote-aware
    /// tokenizer). ONE REMAINS: trim_end_matches(" &") strips REPETITIONS, so `cmd & &`
    /// loses both ampersands. Its own commit when it comes.
    ///
    /// WITHOUT A JOB TABLE this declines and the line falls through to normal execution --
    /// correct for a non-interactive caller, which has no jobs to control.
    pub fn try_background(
        &mut self,
        line: &str,
        jobs: Option<&mut crate::jobs::JobTable>,
    ) -> Option<SegmentOutcome> {
        let segment_trimmed = line.trim_end();
        if segment_trimmed.ends_with(" &") || segment_trimmed == "&" {
            let jobs = jobs?;
            let cmd_part = segment_trimmed.trim_end_matches(" &").trim();
            if !cmd_part.is_empty() {
                // INT-195: ONE TOKENIZER, not a second derivation. splitn/split_whitespace re-derived
                // argv from raw text with no idea what a quote was, so `bash -c "echo one two" &`
                // reached the child as -c, "echo, one, two" -- quote characters included. bash took
                // `"echo` as the script and `one` as $0 and died on an unterminated quote. This is
                // INT-171 gate 1's tokenizer: the one the dispatcher and ExecContext already use.
                let tokens = crate::commands::tokenize(cmd_part);
                let cmd = tokens.first().cloned().unwrap_or_default();
                let args: Vec<String> = tokens.into_iter().skip(1).collect();
                // tokenize CAN return empty where splitn could not -- `"" &` is all quotes and no
                // token. Decline quietly rather than asking spawn to launch the empty string.
                if cmd.is_empty() {
                    return Some(SegmentOutcome::Next);
                }
                match jobs.spawn(&cmd, &args) {
                    // Exit 0 means the CHILD STARTED, not that the job succeeded -- a background
                    // job is never waited on, so its own status is not knowable here. Same
                    // meaning as a successful register() on the spine path.
                    Ok(_) => self.set_last_exit(Some(0)),
                    Err(e) => {
                        eprintln!("{} {}", "x".bright_red(), e);
                        self.set_last_exit(Some(1));
                    }
                }
            }
            return Some(SegmentOutcome::Next);
        }
        None
    }

    /// Does the QUERY LANGUAGE own this line?
    ///
    /// ★ NAMED FOR THE QUESTION, NOT FOR TODAY'S ANSWER. The body happens to recognise value
    /// pipelines by their source word; what it is really deciding is which of fsh's two languages
    /// owns the input. The name should survive if the routing rule changes.
    ///
    /// ★★ WHY THIS IS A KEEP WHILE THE REDIRECT AND PIPELINE EXECUTORS ARE NOT (INT-201, 2026-08-05):
    /// those two exist because the shell parser could not yet absorb their constructs -- a
    /// HISTORICAL boundary. This one exists because it runs a DIFFERENT LANGUAGE the spine cannot
    /// parse at all: roughly four hundred history rows of `tt | where deployed == true`,
    /// `ps | where cpu > 0.5 | sort cpu desc`, `select * from ps where cpu > 1`. A real boundary.
    ///
    /// MOVED VERBATIM from main.rs. Two defects are PRESERVED so this is a move and nothing else:
    ///   1. `"deploys"` appears TWICE in the source list -- harmless to `contains`, a copy-paste
    ///      smell in the list that decides language routing.
    ///   2. ⚠️ `has_pipe` here is `line.contains(" | ")` and is NOT quote-aware, unlike the
    ///      `!in_quotes && ...` form used later in the loop. A value-source command with a quoted
    ///      pipe in an argument routes here wrongly. That is a BOUNDARY CORRECTNESS issue rather
    ///      than parser polish, because under the two-languages design this predicate IS the
    ///      language router. Its own fix, its own evidence.
    pub fn try_query_executor(&mut self, line: &str) -> Option<SegmentOutcome> {
        // INT-171 gate 2: quote-aware command word for value-pipeline detection.
        let first = crate::commands::command_word(line);
        let first = first.as_str();
        // INT-201: the source list moved to value.rs beside VALUE_VERBS and is ASKED FOR here,
        // never copied. The private array this replaces held "deploys" twice and, more importantly,
        // was a second owner of the answer to "is this the query language?" -- the spine's
        // is_value_pipeline now asks the same list, so the two cannot drift into disagreeing about
        // which language a line is written in.
        // INT-196 SITE 2: A KNOWN EXCEPTION, MEASURED RATHER THAN ARGUED.
        //
        // This is a raw substring test and the doc above predicts it misroutes a value source whose
        // argument contains a quoted pipe. PROBED ON GEN 488 AND IT DOES NOT: `ps "a | first 1"`
        // produced 387 lines, byte-identical in shape to bare `ps`, while the real pipeline
        // `ps | first 1` produced 5. So the predicate is reached and answers true, and the line still
        // does not end up in the query language.
        //
        // ⚠️ IT IS SAVED DOWNSTREAM, NOT HERE. The split hands the stage parser text beginning with a
        // quote, which is not a stage, so the query executor declines and the line falls through.
        // That is a SECOND mechanism holding a correct outcome, which is exactly the kind of thing
        // that stops holding silently -- so it is recorded here rather than left to be rediscovered.
        //
        // ⏭ Making this quote-aware would be correct and is NOT done here, because there is no input
        // that demonstrates a wrong outcome today. A fix that cannot be shown to fail without it is
        // not a fix.
        let has_pipe = line.contains(" | ");
        if crate::value::is_value_source(first) && has_pipe {
            let explain = line.contains("--explain");
            let clean_line = line.replace(" --explain", "").replace("--explain", "");
            let clean_line = clean_line.as_str();
            let parts: Vec<&str> = clean_line.splitn(2, " | ").collect();
            let source_cmd = parts[0].trim();
            let stage_text = parts.get(1).copied().unwrap_or("").to_string();
            let pipe_rest = if parts.len() > 1 {
                format!("_source | {}", parts[1])
            } else {
                "_source".to_string()
            };
            let source_result = crate::commands::execute(source_cmd, self.db(), self.core_root());
            // INT-169: default to success, then let the Error arm below override with the
            // REAL code. Without this the whole branch left `$?` reporting the previous
            // command -- invisible today, load-bearing once `&&` reads it.
            //
            // ⚠️ INT-245: THE VALUE ARM OVERRIDES IT TOO, NOW. A Value carrying a refusal never
            // reaches the Error arm, so this optimistic default stood for a stage that could not
            // do its job. The arm below re-sets it from the pipeline RESULT.
            self.set_last_exit(Some(0));
            match source_result {
                crate::commands::CommandResult::Value(v) => {
                    let source_count = match &v {
                        crate::value::Value::Table(rows) => rows.len(),
                        _ => 1,
                    };
                    let ops = crate::value::parse_pipeline(&pipe_rest);
                    if explain {
                        use colored::Colorize;
                        let stage_labels: Vec<String> = stage_text
                            .split(" | ")
                            .map(|s| s.trim().to_string())
                            .collect();
                        let (result, stats) =
                            crate::value::apply_pipeline_with_stats(v, &ops, &stage_labels);
                        self.set_last_exit(Some(result.exit_status()));
                        println!("{}", result.render());
                        println!();
                        println!("  {} pipeline explain", "─".repeat(10).dimmed());
                        println!("  {:<28} {} rows", "source".bright_cyan(), source_count);
                        for stat in &stats {
                            let slow = if stat.duration_ms > 100 {
                                "  ⚠ slow"
                            } else {
                                ""
                            };
                            let zero = if stat.row_count == 0 {
                                " ← zero rows!"
                            } else {
                                ""
                            };
                            println!(
                                "  {:<28} {} rows  {}ms{}{}",
                                stat.label.bright_cyan(),
                                stat.row_count,
                                stat.duration_ms,
                                slow,
                                zero
                            );
                        }
                    } else {
                        let result = crate::value::apply_pipeline(v, &ops);
                        // INT-245: THE LIVE PATH for a value pipeline. The Some(0) set before
                        // this match was never revised here, so a refusing stage reported
                        // success. Measured: four other Value arms hardcoded 0 as well and none
                        // of them handles this input -- the status has to be read where the
                        // pipeline actually runs.
                        self.set_last_exit(Some(result.exit_status()));
                        println!("{}", result.render());
                    }
                }
                crate::commands::CommandResult::Output(out) => println!("{}", out),
                crate::commands::CommandResult::Error(e, code) => {
                    eprintln!("  x {}", e);
                    self.set_last_exit(Some(code));
                }
                _ => {}
            }
            return Some(SegmentOutcome::Next);
        }
        None
    }

    /// `jobs` -- list background jobs.
    ///
    /// ⚠️ WITHOUT A JOB TABLE this declines entirely and the line falls through to normal
    /// execution -- correct for a non-interactive caller, which has no jobs to control.
    pub fn try_jobs(
        &mut self,
        line: &str,
        jobs: Option<&mut crate::jobs::JobTable>,
    ) -> Option<SegmentOutcome> {
        if crate::commands::command_word(line) != "jobs" {
            return None;
        }
        let jobs = jobs?;
        jobs.list();
        // Finding 12: `jobs` succeeds. Without this it inherited the status of the line
        // before, and after a Ctrl+Z its row was recorded as stopped.
        self.set_last_exit(Some(0));
        Some(SegmentOutcome::Next)
    }

    /// `fg [n]` -- resume a background job.
    ///
    /// ⚠️ FALLS THROUGH when the line is not job control: `fg commit`, `fg push` are aliases.
    /// INT-095: that rule lives in `is_repl_state_command`, which the spine router's exclusion
    /// consults too -- asked, never duplicated.
    ///
    /// ⚠️ WITHOUT A JOB TABLE this declines entirely and the line falls through to normal
    /// execution -- correct for a non-interactive caller, which has no jobs to control.
    pub fn try_fg(
        &mut self,
        line: &str,
        jobs: Option<&mut crate::jobs::JobTable>,
    ) -> Option<SegmentOutcome> {
        if crate::commands::command_word(line) != "fg" {
            return None;
        }
        let jobs = jobs?;
        let second = line.split_whitespace().nth(1).unwrap_or("");
        // Only intercept as job control if second token is a number
        // fg commit, fg push, etc. → fall through to execute_with_context
        // ASKED, NOT REPEATED: the router's exclusion consults the same predicate, so the
        // rule that `fg commit` is NOT job control lives in exactly one place.
        if crate::is_repl_state_command(line) {
            // ⚠️ INT-228: THIS USED unwrap_or(1), so `fg banana` silently became `fg 1` and
            // foregrounded an arbitrary job. The newtype makes that unwritable -- JobId::parse
            // returns None for anything that is not a positive number, and there is no plausible
            // job to fall back to. `kill` already refused bad input; now both do.
            let Some(id) = crate::jobs::JobId::parse(second) else {
                println!("  usage: fg <job_id>");
                self.set_last_exit(Some(2));
                return Some(SegmentOutcome::Next);
            };
            // Finding 12: the status of `fg` is how the job ended, as in bash. Stopped again
            // is 148 and the stopped state; a signal is 128+n; an end nsh could not observe
            // is not claimed as success.
            match jobs.fg(id) {
                None => self.set_last_exit(Some(1)),
                Some((crate::tty::ForegroundEnd::Stopped, _)) => self.set_stopped(),
                Some((end, suspended_row)) => {
                    let code = match end {
                        crate::tty::ForegroundEnd::Exited(c) => c,
                        crate::tty::ForegroundEnd::Signaled(n) => 128 + n,
                        _ => 1,
                    };
                    self.set_last_exit(Some(code));
                    // The row of the command that was suspended said stopped; it has ended now.
                    crate::record::close_stopped(self.db(), suspended_row, code);
                }
            }
            return Some(SegmentOutcome::Next);
        }
        // Otherwise fall through — fg commit etc. handled by alias
        None
    }

    /// `kill` -- the job-spec form `kill %N`, and the real kill for everything else.
    ///
    /// ⚠️ INT-095: ONLY `kill %N` is a job spec. A PID is not a job id -- parsing any number as
    /// one made `kill <PID>` a silent no-op, which is how `vm down` left two VMs running.
    ///
    /// ⚠️ WITHOUT A JOB TABLE this declines entirely and the line falls through to normal
    /// execution -- correct for a non-interactive caller, which has no jobs to control.
    /// `bg <id>` -- resume a stopped job WITHOUT giving it the terminal.
    ///
    /// ⭐ THE DIFFERENCE FROM fg IS TWO THINGS MISSING, not anything added: no tcsetpgrp, and
    /// no wait. The job continues in its own group while the SHELL keeps the terminal and
    /// returns to the prompt.
    ///
    /// After this the job is an ordinary background job, and check_completed already polls it
    /// every prompt -- so its eventual exit is announced by machinery built in step 3.
    pub fn try_bg(
        &mut self,
        line: &str,
        jobs: Option<&mut crate::jobs::JobTable>,
    ) -> Option<SegmentOutcome> {
        if crate::commands::command_word(line) != "bg" {
            return None;
        }
        let jobs = jobs?;
        let second = line.split_whitespace().nth(1).unwrap_or("");
        if !crate::is_repl_state_command(line) {
            return None;
        }
        // Same refusal as fg: JobId::parse refuses anything that is not a positive number,
        // and there is no plausible job to fall back on.
        let Some(id) = crate::jobs::JobId::parse(second) else {
            println!("  usage: bg <job_id>");
            self.set_last_exit(Some(2));
            return Some(SegmentOutcome::Next);
        };
        // Finding 12: a refused resume is a failure, not the previous status.
        let resumed = jobs.bg(id);
        self.set_last_exit(Some(if resumed { 0 } else { 1 }));
        Some(SegmentOutcome::Next)
    }

    pub fn try_kill(
        &mut self,
        line: &str,
        jobs: Option<&mut crate::jobs::JobTable>,
    ) -> Option<SegmentOutcome> {
        if crate::commands::command_word(line) != "kill" {
            return None;
        }
        let jobs = jobs?;
        // INT-095: only `kill %N` is a job-spec. Everything else (PIDs, signals
        // like -9/-TERM, multiple PIDs) goes to the REAL kill -- a PID is NOT a
        // job id. The old code parsed any number as a job id, so `kill <PID>`
        // silently did nothing (corruption risk: vm down -> no-op -> two VMs).
        let arg = line.split_whitespace().nth(1).unwrap_or("");
        // Same predicate as the router's exclusion. INT-095: only `kill %N` is a job-spec,
        // and a PID parsed as a job id made `vm down` a silent no-op.
        if crate::is_repl_state_command(line) {
            // job-spec: kill %N -> the in-shell job table
            // INT-228: the % stripping and the positive-number rule now live in JobId::parse,
            // so both entry points share one definition of what a job id IS.
            // Finding 12: set the status, so the row does not inherit the line before.
            if let Some(id) = crate::jobs::JobId::parse(arg) {
                match jobs.kill_job(id) {
                    Some(suspended_row) => {
                        self.set_last_exit(Some(0));
                        // A suspended job ends here, by SIGTERM: 128 + 15, as bash reports it.
                        crate::record::close_stopped(self.db(), suspended_row, 128 + libc::SIGTERM);
                    }
                    None => self.set_last_exit(Some(1)),
                }
            } else {
                println!("  usage: kill %<job_id>");
                self.set_last_exit(Some(2));
            }
            return Some(SegmentOutcome::Next);
        }
        // PID / signal form: pass ALL args through to the real kill.
        let kill_args: Vec<&str> = line.split_whitespace().skip(1).collect();
        if kill_args.is_empty() {
            println!("  usage: kill <pid> | kill -SIG <pid> | kill %<job_id>");
            self.set_last_exit(Some(2));
            return Some(SegmentOutcome::Next);
        }
        // Finding 11: the status is the real kill's, not the line before.
        let code = match std::process::Command::new("kill").args(&kill_args).status() {
            Ok(s) if s.success() => 0,
            Ok(s) => {
                eprintln!("  kill: failed for {}", kill_args.join(" "));
                s.code().unwrap_or(1)
            }
            Err(e) => {
                eprintln!("  kill: {}", e);
                127
            }
        };
        self.set_last_exit(Some(code));
        Some(SegmentOutcome::Next)
    }
    /// The last command's exit status.
    /// Should this segment be SKIPPED, given the operator that preceded it?
    ///
    /// `&&` runs on success, `||` on failure, and no operator always runs. The operator belongs to
    /// the part BEFORE it, so the caller passes the PREVIOUS part operator and this compares it
    /// against the previous result.
    ///
    /// The caller keeps the `continue`. INT-201 extracts LOGIC from the segment loop, never control
    /// flow: a bare `break` or `continue` means whatever the nearest enclosing loop says, so moving
    /// one across a function boundary changes its meaning silently. Returning a bool cannot.
    pub fn chain_skips(&self, prev_op: Option<bool>) -> bool {
        chain_skips_with(prev_op, self.last_exit())
    }

    /// Route one line through the spine: claim it, report it, or decline it.
    ///
    /// THE ROUTING DECISION IS DISPATCH, which is what gate 4 says the REPL must stop performing.
    /// The caller keeps its `continue` and its `break` -- this returns which of the three the loop
    /// should do, so no labelled control flow crosses the boundary.
    ///
    /// `jobs` is passed rather than held: backgrounding produces a live child that must be
    /// REGISTERED rather than waited on, and the job table is session state that belongs to the
    /// REPL. Gate 2 ruled that and the ruling stands.
    pub fn route_through_spine(
        &mut self,
        line: &str,
        jobs: &mut crate::jobs::JobTable,
    ) -> RouteOutcome {
        crate::mark("route_through_spine entered");
        let spine_on = !crate::is_repl_state_command(line)
            && std::env::var("NSH_SPINE").map(|v| v != "0").unwrap_or(true);
        // INT-207: NSH_SPINE_TRACE MIGRATED. It was the first hand-rolled instrument and the
        // one the intent names; it now asks the single filter instead of reading its own variable.
        // NSH_OBSERVE=router replaces NSH_SPINE_TRACE=1, and the six emissions below became
        // structured events that carry door, correlation_id and a timestamp without asking.
        let spine_trace =
            crate::observe::enabled(crate::observe::Target::Router, crate::observe::Level::Debug);
        // ⚠️ TWO REASONS THE SPINE IS OFF, and saying the wrong one is worse than silence: the
        // env var is an escape hatch the user chose, while the exclusion is structural. This
        // printed "disabled by NSH_SPINE=0" for every `jobs` and `kill %n` with the variable
        // unset, which would send a future reader hunting an environment problem that is not
        // there.
        if spine_trace && !spine_on {
            if crate::is_repl_state_command(line) {
                crate::observe::emit(crate::observe::Event {
                    level: crate::observe::Level::Debug,
                    target: crate::observe::Target::Router,
                    message: "excluded: REPL-state command, legacy owns it",
                    fields: &[],
                });
            } else {
                crate::observe::emit(crate::observe::Event {
                    level: crate::observe::Level::Debug,
                    target: crate::observe::Target::Router,
                    message: "disabled by NSH_SPINE=0, legacy routing",
                    fields: &[],
                });
            }
        }
        if spine_on {
            let shell = self.shell_context();
            // INT-200: BACKGROUND IS TRIED FIRST, because it is the one construct whose result is
            // not a CommandResult -- it is a live child that must be REGISTERED rather than waited
            // on. exec.rs builds the configured Command; the job table lives here, so the handoff
            // happens here and neither side learns the other's job.
            //
            // A redirected background line IS claimed, and its redirect IS honoured:
            // background_command wires plan.io through configure_file_io, the same function the
            // foreground path uses. Its doc owns those rules; this site only hands the built
            // Command to the job table.
            if let Some(attempt) = crate::exec::try_spine_background_command(
                line,
                &shell,
                self.db(),
                self.core_root(),
                self.before_rules(),
            ) {
                match attempt {
                    Ok(attempt) => {
                        if spine_trace {
                            crate::observe::emit(crate::observe::Event {
                                level: crate::observe::Level::Debug,
                                target: crate::observe::Target::Router,
                                message: "claimed (background)",
                                fields: &[("line", line.to_string())],
                            });
                        }
                        let started = match attempt {
                            crate::exec::BackgroundAttempt::Single(c, l) => jobs.register(c, &l),
                            crate::exec::BackgroundAttempt::Chain(ch, l) => {
                                // ⭐ INT-188 step 2: THE PGID IS DERIVED, NOT PASSED.
                                //
                                // spawn_pipeline guarantees stage 0 is the group leader, so its
                                // pid IS the pgid. Widening BackgroundAttempt to carry the group
                                // would duplicate something already present in the value -- a
                                // second copy that can disagree with the first.
                                //
                                // ⚠️ An empty chain is an INVARIANT FAILURE, not "no group".
                                // spawn_pipeline refuses an empty stage list and reaps on error,
                                // so reaching here with none means the contract broke. Say so
                                // rather than registering a job nothing can signal.
                                match ch.first().map(|c| c.id()) {
                                    Some(pgid) => {
                                        jobs.register_chain_with_group(ch, &l, Some(pgid))
                                    }
                                    None => {
                                        Err(std::io::Error::other("pipeline produced no children"))
                                    }
                                }
                            }
                        };
                        match started {
                            Ok(_) => self.set_last_exit(Some(0)),
                            Err(e) => {
                                eprintln!("{} {}", colored::Colorize::bright_red("x"), e);
                                self.set_last_exit(Some(1));
                            }
                        }
                        return RouteOutcome::Handled;
                    }
                    Err(e) => {
                        eprintln!("{} spine: {e:?}", colored::Colorize::bright_red("x"));
                        self.set_last_exit(Some(1));
                        return RouteOutcome::Handled;
                    }
                }
            }
            match crate::exec::try_execute_spine_source(
                line,
                &shell,
                self.db(),
                self.core_root(),
                self.before_rules(),
            ) {
                crate::exec::SpineOutcome::Executed(result) => {
                    if spine_trace {
                        crate::observe::emit(crate::observe::Event {
                            level: crate::observe::Level::Debug,
                            target: crate::observe::Target::Router,
                            message: "claimed",
                            fields: &[("line", line.to_string())],
                        });
                        crate::mark("spine claimed, execution done");
                    }
                    if self.absorb_result_with_jobs(result, "spine", Some(jobs))
                        == crate::engine::SegmentOutcome::ExitShell
                    {
                        return RouteOutcome::ExitShell;
                    }
                    return RouteOutcome::Handled;
                }
                // The spine owned the line and has already reported. Nothing to print and nothing
                // to run -- only the status to record. `Handled` is named for that ownership rather
                // than for the diagnostic, so the next claimed-but-not-executed case fits it too.
                crate::exec::SpineOutcome::Handled { exit_code } => {
                    if spine_trace {
                        crate::observe::emit(crate::observe::Event {
                            level: crate::observe::Level::Debug,
                            target: crate::observe::Target::Router,
                            message: "handled",
                            fields: &[("line", line.to_string())],
                        });
                    }
                    self.set_last_exit(Some(exit_code));
                    return RouteOutcome::Handled;
                }
                crate::exec::SpineOutcome::Declined => {
                    if spine_trace {
                        crate::observe::emit(crate::observe::Event {
                            level: crate::observe::Level::Debug,
                            target: crate::observe::Target::Router,
                            message: "declined",
                            fields: &[("line", line.to_string())],
                        });
                    }
                }
            }
        }
        RouteOutcome::Declined
    }

    /// Handle `VAR=value` and `VAR=value cmd`, or decline.
    ///
    /// `None` means this is not an assignment and the caller should carry on, which is the shape the
    /// seventeen handlers beside it already use. Some(Next) means handled; Some(ExitShell) means the
    /// command was `exit`.
    ///
    /// ⚠️ THE BARE `continue` AND `break` INSIDE BELONG TO AN INNER LOOP -- the hand-rolled parse over
    /// a `FOO=1 BAR=2 cmd` prefix -- and were deliberately left alone. Converting them would have
    /// changed how a multi-assignment prefix parses, silently. Only the labelled exits became
    /// returns.
    pub fn try_inline_assignment(&mut self, line: &str, raw_line: &str) -> Option<SegmentOutcome> {
        // Phase 10 — handle let and export before anything else
        let trimmed = line.trim();

        // Standalone VAR=value (no command) — treat as export
        let is_standalone_assign = trimmed.contains('=') && {
            let eq_pos = trimmed.find('=').unwrap_or(0);
            let before_eq = &trimmed[..eq_pos];
            let after_eq = trimmed[eq_pos + 1..].trim();
            let no_space_before = !before_eq.contains(' ');
            // INT-143: `starts_with('"') && ends_with('"')` is TRUE for
            //     QEMU_OPTS="-machine q35,smm=on" echo "$QEMU_OPTS"
            // -- the LINE merely begins and ends with a quote. That misread an inline
            // VAR=x cmd as a STANDALONE assignment, stored `-machine q35,smm=on" echo "`
            // as the value, and never ran echo. Proven 2026-07-16 on the debug binary.
            // Require the opening quote's MATCHING PARTNER to be the last character:
            // `"a b"` is standalone; `"a b" cmd` is not.
            let value_is_quoted = {
                let mut cs = after_eq.chars();
                match cs.next() {
                    Some(q @ ('"' | '\'')) => {
                        after_eq[1..].find(q).map(|i| i + 1)
                            == Some(after_eq.len().saturating_sub(1))
                    }
                    _ => false,
                }
            };
            let no_space_after = !after_eq.contains(' ');
            // INT-100: a value that is a complete command substitution
            // $( ... ) counts as a single standalone value even though it
            // contains spaces/pipes -- route it to the non-truncating
            // standalone path (below) instead of the whitespace-splitting
            // inline path. Balanced-paren check keeps `A=$(x) B=$(y)` out.
            let value_is_cmdsub = {
                let a = after_eq;
                if a.starts_with("$(") && a.ends_with(')') {
                    let mut depth = 0i32;
                    let mut ok = true;
                    for (idx, c) in a.char_indices() {
                        if c == '(' {
                            depth += 1;
                        } else if c == ')' {
                            depth -= 1;
                            // closes early (before end) => not a single sub
                            if depth == 0 && idx != a.len() - 1 {
                                ok = false;
                                break;
                            }
                        }
                    }
                    ok && depth == 0
                } else {
                    false
                }
            };
            no_space_before && (no_space_after || value_is_quoted || value_is_cmdsub)
        };
        if is_standalone_assign {
            let parts: Vec<&str> = trimmed.splitn(2, '=').collect();
            if parts.len() == 2 {
                let name = parts[0];
                let valid = !name.is_empty()
                    && name
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_alphabetic() || c == '_')
                        .unwrap_or(false)
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if valid {
                    let val = parts[1].trim_matches('\"').trim_matches('\'').to_string();
                    // INT-100: expand $VAR first, then run $(...) subshells
                    // so `NAME=$(cmd)` stores the command OUTPUT, not the literal.
                    let expanded = crate::expand_vars(&val, self.vars(), self.last_exit());
                    let expanded = crate::expand::expand_subshells(&expanded);
                    // INT-201: and tilde, which this path never did -- `x=~/test` stored a literal
                    // `~/test` while `cat ~/test` resolved, because the expander was inline in the
                    // base_cmd path and nothing else could reach it. Same function now.
                    let expanded = crate::expand_tilde(&expanded);
                    std::env::set_var(name, &expanded);
                    crate::ui_line(format!(
                        "  {} {} = {}",
                        "→".bright_cyan(),
                        name.bright_white(),
                        shown_value(name, &expanded).dimmed()
                    ));
                    self.set_var(name.to_string(), expanded);
                    // Finding 11: a bare `FOO=1` succeeded. `$?` kept the previous command's
                    // status, so `false; FOO=1 && next` skipped next.
                    self.set_last_exit(Some(0));
                    return Some(SegmentOutcome::Next);
                }
            }
        }
        // Inline env var assignment: KEY=val cmd  or  KEY=val KEY2=val cmd
        {
            let mut temp_vars: Vec<(String, String)> = vec![];
            let mut rest = trimmed;
            loop {
                // Match WORD=value at start (no spaces around =, WORD is [A-Z_][A-Z0-9_]*)
                // INT-143 BUG A: this was `rest.split_whitespace().next()`, which does
                // not know what a quote is. `FOO="a b" cmd` -> first token `FOO="a`,
                // so the value was truncated to `a` and the remainder `b"` was then run
                // AS A COMMAND ("command not found: b\"").
                // THE INCIDENT (2026-07-15): QEMU_OPTS="-machine q35,smm=on" vm up left
                // QEMU_OPTS="-machine" behind. An hour later the vm script's
                // ${QEMU_OPTS:-} prepended that fragment, producing `-machine -machine
                // q35,smm=on`. FOUR VM boots failed. The blame went to the firmware, the
                // launcher, and the Secure Boot config in turn. None were at fault.
                // Scan for the first token QUOTE-AWARE, the same way tokenize_args
                // (commands/mod.rs) and tokenize (exec.rs) already do -- a space inside
                // quotes does not end the token.
                let maybe_var = {
                    let mut end = 0usize;
                    let mut in_quote = false;
                    let mut quote_char = ' ';
                    for (i, ch) in rest.char_indices() {
                        match ch {
                            '"' | '\'' if !in_quote => {
                                in_quote = true;
                                quote_char = ch;
                            }
                            c if in_quote && c == quote_char => in_quote = false,
                            ' ' if !in_quote => break,
                            _ => {}
                        }
                        end = i + ch.len_utf8();
                    }
                    &rest[..end]
                };
                if let Some(eq) = maybe_var.find('=') {
                    let name = &maybe_var[..eq];
                    let valid = !name.is_empty()
                        && name
                            .chars()
                            .next()
                            .map(|c| c.is_ascii_alphabetic() || c == '_')
                            .unwrap_or(false)
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                    if valid {
                        let val = maybe_var[eq + 1..]
                            .trim_matches('\"')
                            .trim_matches('\'')
                            .to_string();
                        // INT-100: also run $(...) subshells for inline KEY=$(x) cmd
                        let expanded = crate::expand_vars(&val, self.vars(), self.last_exit());
                        let expanded = crate::expand::expand_subshells(&expanded);
                        temp_vars.push((name.to_string(), expanded));
                        rest = rest[maybe_var.len()..].trim_start();
                        continue;
                    }
                }
                break;
            }
            if !temp_vars.is_empty() {
                // INT-143 BUG B, and it is the worse of the two: fsh set these vars and
                // NEVER UNSET THEM. `FOO=1 echo hi` left FOO=1 in the session forever.
                // Proven 2026-07-16: `FOO143=1 echo scoping_test; echo [$FOO143]` -> [1].
                // POSIX says VAR=x cmd scopes VAR TO THAT COMMAND. That is why `unset
                // QEMU_OPTS` fixed the 2026-07-15 incident instantly -- the value should
                // never have outlived the command that carried it.
                // Bug A truncated the value; bug B made it PERMANENT. The disaster needed
                // both. Capture the prior values here, before anything is overwritten.
                let saved: Vec<(String, Option<String>, Option<String>)> = temp_vars
                    .iter()
                    .map(|(k, _)| (k.clone(), std::env::var(k).ok(), self.var(k).cloned()))
                    .collect();
                // Set vars in environment
                for (k, v) in &temp_vars {
                    std::env::set_var(k, v);
                    self.set_var(k.clone(), v.clone());
                }
                if rest.is_empty() {
                    // Standalone VAR=value — just set and confirm
                    for (k, v) in &temp_vars {
                        println!(
                            "  {} {} = {}",
                            "→".bright_cyan(),
                            k.bright_white(),
                            shown_value(k, v).dimmed()
                        );
                    }
                    // INT-169: record the status rather than leaving the PREVIOUS command's.
                    // the assignment succeeded. A stale code here is invisible today, but `&&`
                    // is about to read this value to decide whether the next part runs.
                    self.set_last_exit(Some(0));
                    return Some(SegmentOutcome::Next);
                }
                // Vars are set BEFORE expansion so `FOO=1 echo $FOO` still prints 1.
                let rest_expanded = crate::expand_vars(rest, self.vars(), self.last_exit());
                // INT-191: `raw_line` is the whole segment INCLUDING the FOO=1
                // prefix, because the field is documented as exactly what the user
                // typed and the assignment is part of that.
                let result = crate::exec::execute_with_context(
                    &raw_line,
                    &rest_expanded,
                    self.db(),
                    self.core_root(),
                    self.before_rules(),
                );
                // INT-143 BUG B: the command is done -- put the environment back exactly
                // as it was. A var that did not exist before is REMOVED, not left empty;
                // a var that had a value gets that value back. This runs whether the
                // command succeeded or failed, because a FAILED command has even less
                // business mutating durable state. The intent's words: "Silent state
                // mutation on a FAILED command is indefensible."
                // NOTE the standalone path above returns before reaching here -- a bare
                // `FOO=1` with no command SHOULD persist. That is a different statement
                // and it keeps its old behaviour.
                for (k, prev_env, prev_shell) in &saved {
                    match prev_env {
                        Some(prev) => std::env::set_var(k, prev),
                        None => std::env::remove_var(k),
                    }
                    match prev_shell {
                        Some(prev) => {
                            self.set_var(k.clone(), prev.clone());
                        }
                        None => {
                            let _ = self.remove_var(k);
                        }
                    }
                }
                // Findings 6 to 14 and 23: the row is the record owner's (record.rs). This
                // path sets the status the row used to be given here (Error 1, anything else
                // 0) and reports it with what ran.
                if result.blocked {
                    self.set_blocked();
                }
                let empty = crate::exec::execution_state(&result.result) == crate::db::EXEC_EMPTY;
                match result.result {
                    // INT-201: carry the status out with the decision to leave.
                    crate::commands::CommandResult::Exit(code) => {
                        self.set_last_exit(Some(code.unwrap_or(self.last_exit().unwrap_or(0))));
                        return Some(SegmentOutcome::ExitShell);
                    }
                    crate::commands::CommandResult::Error(e, _) => {
                        eprintln!("  {} {}", colored::Colorize::bright_red("✗"), e);
                        if !result.blocked {
                            self.set_last_exit(Some(1));
                        }
                    }
                    crate::commands::CommandResult::Output(out) => {
                        println!("{}", out);
                        self.set_last_exit(Some(0));
                    }
                    _ => {
                        if !result.blocked {
                            self.set_last_exit(Some(0));
                        }
                        if empty {
                            self.note_empty_result();
                        }
                    }
                }
                self.report_outcome(Some(rest_expanded));
                return Some(SegmentOutcome::Next);
            }
        }

        None
    }

    /// Run the expansion pipeline over a line: variables, subshells, then globs.
    ///
    /// `None` means the line must NOT run. INT-097: an unquoted glob that matched nothing is
    /// reported here and the command is skipped, rather than being passed through as a literal
    /// asterisk for the OS to reject with something cryptic -- which also kept a bogus suggestion
    /// off the error path.
    ///
    /// The caller keeps the `continue`. Order is fixed and load-bearing: variables resolve before
    /// subshells so `NAME=$(cmd)` sees the command, and globs come last so an expanded variable can
    /// contain a pattern.
    pub fn expand_line(&mut self, line: &str) -> Option<String> {
        let line = crate::expand_vars(line, self.vars(), self.last_exit());
        let line = crate::expand::expand_subshells(&line);
        let unmatched = crate::expand::find_unmatched_globs(&line);
        if !unmatched.is_empty() {
            for pat in &unmatched {
                println!("  no matches for pattern: {}", pat);
            }
            self.set_last_exit(Some(1));
            return None;
        }
        Some(crate::expand::expand_globs(&line))
    }

    /// Run a `| watch` pipeline until interrupted, or decline.
    ///
    /// `None` means the pipeline does not end in `watch` and the caller should carry on. Some(Next)
    /// means the stream ran and stopped normally.
    ///
    /// The bare breaks inside belong to the polling loops, not to the caller's loop, and were left
    /// alone. Only the labelled exit became a return.
    pub fn try_streaming(
        &mut self,
        base_cmd: &str,
        pipeline_ops: &[crate::value::PipeOp],
    ) -> Option<SegmentOutcome> {
        // Phase 9 — Streaming: detect | watch at end of pipeline
        let is_streaming = pipeline_ops
            .last()
            .map(|op| matches!(op, crate::value::PipeOp::Watch { .. }))
            .unwrap_or(false);

        if is_streaming {
            // Strip watch from pipeline ops
            let stream_ops: Vec<crate::value::PipeOp> = pipeline_ops
                .iter()
                .take(pipeline_ops.len() - 1)
                .cloned()
                .collect();
            let interval = pipeline_ops
                .last()
                .and_then(|op| {
                    if let crate::value::PipeOp::Watch { interval } = op {
                        Some(*interval)
                    } else {
                        None
                    }
                })
                .unwrap_or(2);

            let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            // Use a background thread to watch for Enter key to stop
            let r = running.clone();
            std::thread::spawn(move || {
                let mut input = String::new();
                let _ = std::io::stdin().read_line(&mut input);
                r.store(false, std::sync::atomic::Ordering::SeqCst);
            });

            println!(
                "  {} {} {}",
                "streaming".bright_cyan(),
                base_cmd.dimmed(),
                format!("({}s interval — Ctrl+C to stop)", interval).dimmed()
            );

            while running.load(std::sync::atomic::Ordering::SeqCst) {
                print!("[2J[H"); // clear screen
                let now = chrono::Local::now().format("%H:%M:%S").to_string();
                println!(
                    "  {} {} {}",
                    "live".bright_cyan(),
                    base_cmd.dimmed(),
                    now.dimmed()
                );
                println!("{}", "━".repeat(52).dimmed());
                match crate::commands::execute(&base_cmd, self.db(), self.core_root()) {
                    crate::commands::CommandResult::Value(v) => {
                        let result = if !stream_ops.is_empty() {
                            crate::value::apply_pipeline(v, &stream_ops)
                        } else {
                            v
                        };
                        println!("{}", result.render());
                    }
                    crate::commands::CommandResult::Output(out) => println!("{}", out),
                    _ => {}
                }
                for _ in 0..(interval * 10) {
                    if !running.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
            println!(
                "
{} stream stopped",
                "○".dimmed()
            );
            // INT-169: record the status rather than leaving the PREVIOUS command's.
            // the stream ended normally. A stale code here is invisible today, but `&&`
            // is about to read this value to decide whether the next part runs.
            self.set_last_exit(Some(0));
            return Some(SegmentOutcome::Next);
        }

        // Phase 8 — Job control commands
        // INT-195: canonical, quote-aware derivation.
        None
    }

    /// `spine-exec <command>` -- run one line through the spine end to end, with session state.
    ///
    /// Hyphenated on purpose: `spine exec` with a space is caught by the builtin dispatch, which has
    /// no session state, so the two spellings are two capabilities rather than a typo. This one has
    /// variables and hooks; that one does not.
    pub fn try_spine_exec(&mut self, trimmed: &str) -> Option<SegmentOutcome> {
        if let Some(rest) = trimmed.strip_prefix("spine-exec ") {
            let source = rest.trim();
            if source.is_empty() {
                println!("  usage: spine-exec <command>");
                return Some(SegmentOutcome::Next);
            }
            let shell = self.shell_context();
            let result = crate::exec::execute_spine_source(
                source,
                &shell,
                self.db(),
                self.core_root(),
                self.before_rules(),
            );
            if self.absorb_result(result, "spine-exec") == SegmentOutcome::ExitShell {
                return Some(SegmentOutcome::ExitShell);
            }
            return Some(SegmentOutcome::Next);
        }
        None
    }

    /// A shell control structure goes to `sh` with its variables UNEXPANDED, or decline.
    ///
    /// INT-285 bug 2: `for`, `while`, `until`, `if` and `case` are constructs fsh does not parse, and
    /// expanding their variables first would hand sh a body that had already been rewritten. The
    /// command word is derived quote-aware, and bound before the match because a String does not
    /// match &str literal patterns.
    ///
    /// ⚠️ ORDER IS LOAD-BEARING. This and the heredoc handler both inspect the RAW line and delegate
    /// before anything touches it; alias expansion sits deliberately BELOW them, so moving either
    /// would change what they catch.
    pub fn try_shell_construct(&mut self, line: &str) -> Option<SegmentOutcome> {
        if let Some(outcome) = self.try_grouping(line) {
            return Some(outcome);
        }
        if let Some(outcome) = self.try_brace_group(line) {
            return Some(outcome);
        }
        let shell_construct_word = crate::commands::command_word(line);
        // INT-363: a `( )` group with a redirect, a pipe or `&`, or after `time` or a pipe, is
        // a construct nsh does not parse, so sh gets it whole. nsh-only words are named before sh runs.
        let sh_only_group = crate::line_has_sh_only_group(line);
        let shell_construct = sh_only_group
            || matches!(
                shell_construct_word.as_str(),
                "for" | "while" | "until" | "if" | "case"
            );
        if shell_construct {
            // INT-364: sh gets this text whole, so nsh's segmenter and the guard behind it
            // never see the commands inside. Judge every one of them here, before sh runs.
            // Alias words are expanded first, by command position, so the guard and sh
            // see the command that will run.
            let expanded = crate::commands::expand_simple_commands(line, self.db());
            let line = expanded.as_str();
            if let Some(warning) = crate::guard_every_command(line) {
                if !crate::safety_guard::challenge_gate(&warning) {
                    self.set_last_exit(Some(1));
                    return Some(SegmentOutcome::Next);
                }
            }
            if sh_only_group {
                if let Some(note) = self.sh_handoff_notice(line) {
                    eprintln!("{}", note);
                }
            }
            let status = std::process::Command::new("sh")
                .arg("-c")
                .arg(line)
                .status();
            self.set_last_exit(match status {
                Ok(s) => s.code(),
                Err(_) => Some(1),
            });
            return Some(SegmentOutcome::Next);
        }
        None
    }

    /// INT-363: the words in `line` that sit where a command goes and that nsh runs itself (an
    /// alias or a builtin) but sh does not know, as one `nsh: note:` line; None when there are
    /// none. sh is asked with `command -v`, so a name that is also a real program (cat, env, cd)
    /// is not listed.
    fn sh_handoff_notice(&self, line: &str) -> Option<String> {
        let mut seen: Vec<String> = Vec::new();
        let mut words: Vec<String> = Vec::new();
        for word in crate::command_words_in(line) {
            let alias = self.db().get_alias(&word.to_lowercase());
            if !(crate::commands::builtin_names::is_builtin(&word) || alias.is_some())
                || seen.contains(&word)
            {
                continue;
            }
            seen.push(word.clone());
            let known_to_sh = std::process::Command::new("sh")
                .arg("-c")
                .arg("command -v \"$1\" >/dev/null 2>&1")
                .arg("sh")
                .arg(&word)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !known_to_sh {
                words.push(match alias {
                    Some(body) => format!("{} (alias for {})", word, body),
                    None => word,
                });
            }
        }
        if words.is_empty() {
            return None;
        }
        Some(format!(
            "nsh: note: this line runs in sh, which does not know the nsh {}: {}",
            if words.len() == 1 { "word" } else { "words" },
            words.join(", ")
        ))
    }

    /// A grouping `( ... )` runs in this engine against a saved cwd and environment.
    /// Both are restored afterwards, including when the group fails. `exit` inside
    /// the group does not leave the parent shell. One nested group is run; a deeper
    /// one is not (INT-328).
    fn try_grouping(&mut self, line: &str) -> Option<SegmentOutcome> {
        let inner = strip_one_group(line)?;
        if self.group_depth >= 2 {
            return None;
        }
        if inner.is_empty() {
            self.set_last_exit(Some(0));
            return Some(SegmentOutcome::Next);
        }
        let saved_cwd = std::env::current_dir().ok();
        let saved_vars = self.shell_vars.clone();
        let saved_env: Vec<(String, String)> = std::env::vars().collect();
        self.group_depth += 1;
        let mut jobs = crate::jobs::JobTable::new();
        let mut shown = std::collections::HashSet::new();
        let mut last_intent = None;
        let _outcome = crate::run_input(self, inner, &mut jobs, &mut shown, &mut last_intent, 0);
        self.group_depth = self.group_depth.saturating_sub(1);
        self.shell_vars = saved_vars;
        restore_process_env(&saved_env);
        if let Some(dir) = saved_cwd {
            let _ = crate::cwd::chdir(&dir);
        }
        // ExitShell from the group stays here. The parent keeps going.
        Some(SegmentOutcome::Next)
    }

    /// INT-366: a brace group `{ ...; }` runs its inside in this engine, as bash runs it in the
    /// current shell: nothing is saved or restored, so a cd, a variable or an export inside it
    /// stays, its status is the status of the last command inside, and `exit` inside it leaves
    /// the shell. in_group() is true while it runs, so every piece inside is judged. Eight
    /// nested brace groups are run; a deeper one is refused and nothing in it runs.
    fn try_brace_group(&mut self, line: &str) -> Option<SegmentOutcome> {
        let inner = crate::brace_group_body(line)?;
        if self.brace_depth >= 8 {
            eprintln!("nsh: brace groups nested more than 8 deep are not run");
            self.set_last_exit(Some(2));
            return Some(SegmentOutcome::Next);
        }
        self.brace_depth += 1;
        let mut jobs = crate::jobs::JobTable::new();
        let mut shown = std::collections::HashSet::new();
        let mut last_intent = None;
        let outcome = crate::run_input(self, inner, &mut jobs, &mut shown, &mut last_intent, 0);
        self.brace_depth = self.brace_depth.saturating_sub(1);
        Some(outcome)
    }

    /// Expand aliases in a line, unless the cat bypass applies.
    ///
    /// BUG-298-4: `cat` is aliased to `bat`, which renders a box for humans and does not accept
    /// several of cat's flags. A redirect or one of those flags means the user wants cat, so the
    /// line is returned unexpanded.
    ///
    /// ⚠️ THE BYPASS MECHANISM IS NOT-EXPANDING, so this decision has to travel WITH the expansion
    /// rather than sit above or below it -- separating them leaves nothing to bypass and
    /// reintroduces the bug.
    ///
    /// ⚠️ AND THIS BELONGS BELOW the shell-construct and heredoc handlers, which both inspect the RAW
    /// line and delegate before anything touches it. INT-169 blocker 6 moved alias expansion ABOVE
    /// the variable and glob expansions for a different reason: an alias BODY was previously never
    /// expanded at all, so `alias t='echo [$HOME]'` printed the text literally.
    pub fn expand_aliases(&self, line: &str) -> String {
        // BUG-298-4 is decided per simple command inside expand_simple_commands.
        // A cat with a redirect, a flag, or that reads from a pipe keeps the name
        // cat. A plain cat that leads its pipeline still expands. Any other alias
        // still expands in every position.
        crate::commands::expand_simple_commands(line, self.db())
    }

    /// Say that legacy routing does not implement a construct, and set a failing status.
    ///
    /// The two call sites were identical five-line blocks differing only in a noun, and a message
    /// duplicated in two places drifts. What it says is a contract rather than a nicety: NSH_SPINE
    /// is a MIGRATION AID for comparing routing, not a fallback shell, so legacy names what it no
    /// longer implements instead of splitting text and hoping -- which is how a backgrounded
    /// pipeline once handed `cat` an ampersand as an argument.
    ///
    /// The caller keeps its `if` and its `continue`. Carrying control flow across a function
    /// boundary is the thing INT-201 does not do.
    pub fn refuse_unimplemented(&mut self, construct: &str) {
        eprintln!(
            "{} legacy routing does not implement {} -- unset NSH_SPINE to use the shell's own",
            colored::Colorize::bright_red("x"),
            construct
        );
        self.set_last_exit(Some(1));
    }

    pub fn last_exit(&self) -> Option<i32> {
        self.last_exit_code
    }

    /// Record the exit status of the command that just ran.
    ///
    /// ⚠️ 52 of the loop's 69 references to this field are WRITES -- it is the most-assigned
    /// binding in `repl_main`, and `&&` / `||` decide the next segment from it, so a missed
    /// write changes control flow rather than merely misreporting a status.
    pub fn set_last_exit(&mut self, code: Option<i32>) {
        self.last_exit_code = code;
        self.last_outcome = None;
    }

    /// Finding 7: refused, or the person answered no (or input ended), and nothing ran:
    /// status 1, recorded blocked.
    pub fn set_blocked(&mut self) {
        self.set_last_exit(Some(1));
        self.last_outcome = Some(crate::db::EXEC_BLOCKED);
    }

    /// Finding 12: the command now running was suspended (Ctrl-Z): status 148, as bash sets.
    pub fn set_stopped(&mut self) {
        self.last_exit_code = Some(STOPPED_STATUS);
        self.last_outcome = Some(crate::db::EXEC_STOPPED);
    }

    /// The legacy executor's empty result is recorded `empty`, as it always was. Call after
    /// the status is set; a stop or a block already noted wins.
    pub fn note_empty_result(&mut self) {
        if self.last_outcome.is_none() {
            self.last_outcome = Some(crate::db::EXEC_EMPTY);
        }
    }

    /// Findings 7 and 10: an executor finished the segment now recording. `executed` is what
    /// it ran (None if nothing ran); the state and status are read now. record.rs writes them.
    pub fn report_outcome(&mut self, executed: Option<String>) {
        let state = self.last_state();
        let exit_code = if state == crate::db::EXEC_BLOCKED {
            None
        } else {
            self.last_exit()
        };
        self.reported = Some(Reported {
            executed,
            state,
            exit_code,
        });
    }

    /// For record.rs: the report for the row it is closing, taken so it cannot leak into the
    /// next row. Also called when it opens one.
    pub(crate) fn take_reported(&mut self) -> Option<Reported> {
        self.reported.take()
    }

    /// The lifecycle state for the command that just ended, from what the shell recorded for it.
    pub fn last_state(&self) -> &'static str {
        if let Some(state) = self.last_outcome {
            state
        } else if self.last_exit_code.unwrap_or(0) == 0 {
            crate::db::EXEC_OK
        } else {
            crate::db::EXEC_ERROR
        }
    }

    /// Read one session variable. `None` means UNSET, matching `expand_vars`.
    pub fn var(&self, name: &str) -> Option<&String> {
        self.shell_vars.get(name)
    }

    /// All session variables, for `expand_vars`, which takes the map itself.
    pub fn vars(&self) -> &HashMap<String, String> {
        &self.shell_vars
    }

    /// Set one session variable.
    pub fn set_var(&mut self, name: String, value: String) {
        self.shell_vars.insert(name, value);
    }

    /// Unset one session variable, returning its previous value if it had one.
    pub fn remove_var(&mut self, name: &str) -> Option<String> {
        self.shell_vars.remove(name)
    }

    /// Lend the read-only view that variable resolution and the spine router need.
    ///
    /// ⚠️ BUILT PER CALL, DELIBERATELY. `ShellContext` is a snapshot: it borrows the variables and
    /// COPIES the exit code, so holding one across an execution would hand the spine a value the
    /// command it is about to run is going to change.
    pub fn shell_context(&self) -> ShellContext<'_> {
        ShellContext {
            shell_vars: &self.shell_vars,
            last_exit_code: self.last_exit_code,
        }
    }
}

/// Command timing intelligence (INT-194): the TIMING history row, the slower-than-usual
/// warning and the long-command notification. ONE OWNER, called by execute_and_record and
/// by the spine path in main.rs. It lived only in execute_and_record, which spine-claimed
/// lines skip, so for most commands it never ran (INT-247 NO ZOMBIE, the dead-path finding).
pub fn record_timing(engine: &Engine, base_cmd: &str, elapsed_ms: i64) {
    let cmd_key_owned = crate::commands::command_word(&base_cmd);
    let cmd_key = cmd_key_owned.as_str();
    if elapsed_ms > 500 {
        // Finding 23: no TIMING: row in shell_history any more. That table is the lines the user
        // entered, and every reader had to filter these out (the audit trigger, up-arrow, `!!`,
        // the frequency counts). The duration is already on the command's own command_execution
        // row, closed just before this runs, so the usual time is read from there: the last 20
        // runs of the same command that took over 500 ms (the runs a TIMING: row used to mark),
        // not counting this one.
        let avg_ms: Option<f64> = engine
            .db()
            .conn
            .query_row(
                "SELECT AVG(duration_ms) FROM (
                    SELECT duration_ms FROM command_execution
                     WHERE duration_ms > 500
                       AND (executed_text = ?1 OR substr(executed_text, 1, length(?1) + 1) = ?1 || ' ')
                       AND NOT (session_id = ?2 AND execution_id = ?3)
                     ORDER BY started_at DESC, execution_id DESC LIMIT 20)",
                rusqlite::params![
                    cmd_key,
                    crate::exec::session_id(),
                    i64::try_from(crate::exec::current_execution_id()).unwrap_or(i64::MAX)
                ],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        if let Some(avg) = avg_ms {
            if avg > 100.0 && elapsed_ms as f64 > avg * 2.0 {
                println!(
                    "  {} {} took {}ms — {:.0}x slower than usual ({:.0}ms avg)",
                    "⚠️ ".normal(),
                    cmd_key.bright_yellow(),
                    elapsed_ms,
                    elapsed_ms as f64 / avg,
                    avg
                );
            }
        }
        // Long command notification -- >30s fires notify-send
        if elapsed_ms > 30_000 {
            let secs = elapsed_ms / 1000;
            let msg = format!("{} finished in {}s", cmd_key, secs);
            // INT-299: reap child in thread to prevent zombie process
            if let Ok(mut child) = std::process::Command::new("notify-send")
                .arg("Long command finished")
                .arg(&msg)
                .spawn()
            {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
        }
    }
}

/// INT-201: execute one already-prepared segment and record its lifecycle.
///
/// ⚠️ EXTRACTION ONLY -- the advisory calls deliberately stay in the loop, in their existing
/// positions, so output order is unchanged. Moving them is a separate, named commit.
///
/// ★ Five inputs and one returned value, both MEASURED by the compiler rather than designed:
/// lifting this region reported exactly these names, inputs failing inside the function and the
/// output failing below it.
#[allow(clippy::too_many_arguments)]
pub fn execute_and_record(
    engine: &mut Engine,
    raw_line: &str,
    base_cmd: &str,
    original_line: &str,
    pipeline_ops: &[crate::value::PipeOp],
    has_external_op: bool,
    is_yazi_cmd: bool,
    yazi_cwd_file: &std::path::Path,
) -> SegmentOutcome {
    // ⚠️⚠️ TEMPORARY MEASUREMENT -- INT-196/201, 2026-08-07. DELETE WHEN THE QUESTION IS ANSWERED.
    //
    // THE QUESTION: is this function still reachable with a genuine shell command? Everything the
    // spine declines is the query language, malformed input, or the digit guard -- and the query
    // language is caught by try_query_executor ABOVE the derivations that feed this call. If nothing
    // real arrives here, this executor is dead the way the pipeline and redirect executors were, and
    // deleting it takes roughly two hundred and fifty lines of raw-text derivation with it. That is
    // what unblocks INT-201's gate 4 and dissolves INT-196's census sites.
    //
    // ⚠️ NOT ANSWERABLE BY READING. Nine simple pipelines once said the pipeline executor was dead
    // and one four-stage pipeline disproved it the next day. So this records real use.
    //
    // ★ THE SHAPE MATTERS MORE THAN THE COUNT. Reached forty times by `ps | where` and reached forty
    // times by ordinary commands point in opposite directions.
    //
    // Written to a file rather than shell_history on purpose: the TIMING: rows already there pollute
    // the spine migrate corpus, and that corpus is the measure this work is being judged by.
    // INT-207: THE legacy-exec.log INSTRUMENT LIVES HERE NOW, as one event with its fields.
    // It answers "is legacy execution still reached, and by what?" -- the measurement that decides
    // whether roughly two hundred and fifty lines of raw-text derivation can be deleted.
    //
    // ⚠️ ITS OLD EMPTINESS WAS INVALID EVIDENCE. It wrote to zero/runtime/ with
    // OpenOptions::create(true), which never creates a parent, and that directory was lost in the
    // Phase 1 tree move -- so it never wrote a row and its silence meant nothing. Set
    // NSH_OBSERVE_FILE to collect properly.
    //
    // ★ EVERY FIELD BELOW WAS ADDED AFTER A ROW PROVED UNREADABLE WITHOUT IT, and each is kept:
    //   spine -- a `plain` row is otherwise ambiguous between "a real command still needs legacy"
    //            and "a test pinned NSH_SPINE=0", and a measurement that cannot tell those apart
    //            is worse than none.
    //   shape -- forty rows from `ps | where` and forty from ordinary commands point in opposite
    //            directions; the count alone decides nothing.
    //   typed -- base_cmd is POST-expansion, so a row showing `echo assets` could be a glob, an
    //            alias result, or a line genuinely typed that way. Three stories, one row.
    // `build` and `door` are attached by the emission path; they used to be written by hand here.
    {
        let word = crate::commands::command_word(base_cmd);
        let shape = if !pipeline_ops.is_empty() {
            "value-pipeline"
        } else if has_external_op {
            "external-pipeline"
        } else {
            "plain"
        };
        let spine = if std::env::var("NSH_SPINE").map(|v| v != "0").unwrap_or(true) {
            "spine-on"
        } else {
            "spine-off"
        };
        crate::observe::emit(crate::observe::Event {
            level: crate::observe::Level::Debug,
            target: crate::observe::Target::Executor,
            message: "legacy execution reached",
            fields: &[
                ("spine", spine.to_string()),
                ("shape", shape.to_string()),
                ("word", word),
                ("expanded", base_cmd.to_string()),
                ("typed", original_line.to_string()),
            ],
        });
    }
    let _cmd_timer_start = std::time::Instant::now();
    let execution = crate::exec::execute_with_context(
        &raw_line,
        &base_cmd,
        engine.db(),
        engine.core_root(),
        engine.before_rules(),
    );
    // INT-191: the state is derived from a BORROW, because the match below MOVES
    // `execution.result` and the outcome would be unavailable afterwards.
    let exec_state = crate::exec::execution_state(&execution.result);
    let cmd_output: Option<String> = match execution.result {
        crate::commands::CommandResult::Exit(code) => {
            // INT-191: `break` escapes before the completion below, so this arm closes its own
            // lifecycle.
            //
            // ⚠️ THIS COMMENT USED TO SAY exit_code WAS None DELIBERATELY, because reading
            // last_exit_code here would have recorded the PREVIOUS command's result -- the
            // stale-value bug INT-189 removed. That was correct while `exit` carried no status of
            // its own: `exit 3` and `exit` were the same value, so there was nothing honest to
            // record.
            //
            // INT-201 gave the variant its code, so the record can now say what was actually asked
            // for. It is not read from anywhere; it travels on the result.
            // Finding 13: except `exit` with no number, which IS the last status, read here.
            let code = code.unwrap_or(engine.last_exit().unwrap_or(0));
            engine.set_last_exit(Some(code));
            // Findings 6 to 14 and 23: record.rs closes the row as exit when this returns.
            return SegmentOutcome::ExitShell;
        }
        crate::commands::CommandResult::Value(v)
            if !pipeline_ops.is_empty() && !has_external_op =>
        {
            // INT-189 wrote, of the Some(0) that stood here: "apply_pipeline returns Value,
            // not Result, so an in-process value pipeline cannot report failure. 0 is not a
            // chosen policy here, it is the only coherent answer the type permits. ⚠️ If that
            // signature ever becomes fallible, this arm must change with it -- a silent 0 over a
            // real error would be the INT-189 bug returning."
            //
            // ⭐ THAT CONDITION HAS NOW FIRED. INT-245 gave Value a variant that MEANS failure,
            // so the signature did not change but its expressiveness did. The status is read
            // from the RESULT, not the input: the refusal is produced INSIDE apply_pipeline, so
            // the value that went in has nothing to say about it.
            let result = crate::value::apply_pipeline(v, &pipeline_ops);
            engine.set_last_exit(Some(result.exit_status()));
            Some(result.render())
        }
        crate::commands::CommandResult::Value(_) if has_external_op => {
            // Pipeline contains external commands — pass full line to sh
            let sh_output = std::process::Command::new("sh")
                .arg("-c")
                .arg(original_line)
                .output();
            match sh_output {
                Ok(o) => {
                    let stdout = String::from_utf8_lossy(&o.stdout).to_string();
                    let stderr = String::from_utf8_lossy(&o.stderr).to_string();
                    if !stderr.is_empty() {
                        eprint!("{}", stderr);
                    }
                    // INT-189: sh ALREADY computed this. The status was sitting
                    // in `Output` beside stdout and stderr the whole time and was
                    // simply never read, so `last_exit_code` carried over stale from
                    // the previous command. Nothing is being decided here: the
                    // semantics are whatever /bin/sh reported. `.code()` is None
                    // only if sh ITSELF was signalled -- a signalled child already
                    // arrives as 128+N through sh's own status.
                    engine.set_last_exit(Some(crate::exit_status_code(&o.status)));
                    Some(stdout)
                }
                Err(_) => {
                    // sh could not be launched at all. Leaving the code untouched
                    // would recreate the stale-state bug by another route.
                    engine.set_last_exit(Some(1));
                    None
                }
            }
        }
        crate::commands::CommandResult::Value(v) => {
            // INT-189: rendering a value is success; this arm previously left
            // `last_exit_code` carrying the previous command's result.
            // INT-245 CORRECTS THE LINE ABOVE: rendering a value is success UNLESS the value
            // is itself a refusal, which Value could not express when that comment was written.
            engine.set_last_exit(Some(v.exit_status()));
            Some(v.render())
        }
        crate::commands::CommandResult::Output(out) if !pipeline_ops.is_empty() => {
            // External command with pipe — reconstruct full pipeline and run via sh
            let sh_output = std::process::Command::new("sh")
                .arg("-c")
                .arg(original_line)
                .output();
            match sh_output {
                Ok(o) => {
                    let stdout = String::from_utf8_lossy(&o.stdout).to_string();
                    let stderr = String::from_utf8_lossy(&o.stderr).to_string();
                    if !stderr.is_empty() {
                        eprint!("{}", stderr);
                    }
                    // INT-189: inherit sh's status -- see the note on the Value
                    // arm above. Same omission, same repair.
                    engine.set_last_exit(Some(crate::exit_status_code(&o.status)));
                    Some(stdout)
                }
                Err(_) => {
                    engine.set_last_exit(Some(1));
                    Some(out)
                }
            }
        }
        crate::commands::CommandResult::Output(out) => {
            engine.set_last_exit(Some(0));
            Some(out)
        }
        crate::commands::CommandResult::Empty { suspension } => {
            // Finding 12: as absorb_result_with_jobs. This path has no job table to register in.
            if suspension.is_some() {
                engine.set_stopped();
            } else {
                engine.set_last_exit(Some(0));
            }
            None
        }
        crate::commands::CommandResult::Error(e, code) => {
            eprintln!("{} {}", colored::Colorize::bright_red("✗"), e);
            // INT-169: the REAL status, not an assumed 1. `ls /nonexistent` exits 2 and
            // printed "exited 2" while `$?` reported 1 -- the code was formatted into
            // the message and thrown away. It travels on the variant now.
            engine.set_last_exit(Some(code));
            None
        }
        // INT-143: UNREACHABLE BY CONSTRUCTION, not by luck. This match is fed by
        // crate::exec::execute_with_context, which dispatches through crate::commands::execute
        // (exec.rs:554), and execute() always passes allow_external: true -- so the
        // NotBuiltin arm in execute_impl cannot fire on this path. Only
        // try_builtin() can produce this variant.
        // Handled as Empty rather than todo!() or unreachable!(): BOTH PANIC, and a
        // panic here closes the shell. The codebase already knows this -- see
        // truncate_safe in commands/mod.rs, written so a multibyte anchor "never
        // panics the shell via an out-of-bounds byte slice (a panic here closes
        // fsh)". If a future refactor ever routes try_builtin through here, the
        // honest failure is a silent no-op, not a dead terminal.
        crate::commands::CommandResult::NotBuiltin => {
            engine.set_last_exit(Some(0));
            None
        }
    };
    // INT-191: the code exists only here. Findings 6 to 14 and 23: the row is closed by the
    // record owner (record.rs) from the engine once the segment returns; this notes what ran.
    if execution.blocked {
        engine.set_blocked();
    } else if exec_state == crate::db::EXEC_EMPTY {
        engine.note_empty_result();
    }
    engine.report_outcome(Some(base_cmd.to_string()));
    // Command timing intelligence (INT-194): one owner, record_timing, shared with the
    // spine path in main.rs.
    record_timing(
        engine,
        &base_cmd,
        _cmd_timer_start.elapsed().as_millis() as i64,
    );
    // Store last output for `last` command (INT-194)
    if let Some(ref out) = cmd_output {
        if !out.is_empty() {
            let _ = engine.db().conn.execute(
                "INSERT OR REPLACE INTO shell_state (key, value) VALUES ('last_output', ?1)",
                // Finding 9: output can echo a secret-shaped line back; store it redacted.
                rusqlite::params![crate::db::redact_secrets(out)],
            );
        }
    }
    // INT-201 — Track last command exit status for the exit-status cache
    {
        // FIXED: this block used to RE-DERIVE success by scanning the output
        // text for the cross-mark prefix / "error" / "not found", and then
        // OVERWROTE last_exit_code with that guess. The guess was a SECOND
        // SOURCE OF TRUTH and was wrong in BOTH directions: a successful
        // command whose legitimate output mentions the word "error" (e.g. a
        // report COUNTING parse errors) was recorded as a failure, and a
        // genuinely failed builtin whose message lacks those words was recorded
        // as a success. That corrupted term_commands.exit_code, which Friday's
        // three-failures-in-a-row detector reads -- the shell was learning from
        // fabricated observations.
        //
        // The verdict is ALREADY correct: the CommandResult match above sets
        // last_exit_code (Output/Empty/NotBuiltin -> 0, Error -> 1). This block
        // now only CONSUMES it. The exit-status cache write is kept; only the
        // re-derivation is gone.
        //
        // KNOWN GAP, recorded not hidden: four arms of that match never set
        // last_exit_code at all (both Value arms, and the two arms that spawn
        // `sh` for pipelines and discard its status), so on those paths the
        // value carries over from the previous command. The string scan was
        // crudely papering over that; removing it makes the staleness VISIBLE
        // rather than guessed. Fixing it touches pipeline execution semantics
        // (is pipeline status the last command? the first failure?) and belongs
        // in its own intent with its own verification -- deliberately NOT
        // bundled with a telemetry-corruption fix.
        //
        // CLOSED 2026-09-18. The note above was CORRECT WHEN WRITTEN and is now HISTORY --
        // kept, not deleted, because a prediction that came true is worth more than a tidy file.
        //
        //   the four arms      INT-189 and INT-245 set them. Census: set_last_exit has 41 call
        //                      sites; last_exit_code: None appears ONCE, at construction.
        //   pipeline semantics NOT decided, MEASURED. nsh already agrees with bash:
        //                      false | true -> 0 in both, true | false -> 1.
        //
        // AND THE NOTE COST SOMETHING BY SURVIVING. INT-251 was filed FROM it, treating a closed
        // gap as current, and opened on a decision already made by measurement. The real defect
        // was twenty lines away and of a different kind: this write is the caret's ONLY writer,
        // and the spine path never reaches it -- fixed in main.rs, beside the lifecycle close
        // that learned this exact lesson first.
        //
        // A comment recording a fixed bug without saying it is fixed is a trap for the next
        // reader. This one is now dated.
        let exit_ok = engine.last_exit().map(|c| c == 0).unwrap_or(true);
        let status_val = if exit_ok { "success" } else { "failure" };
        // INT-247 Layer 3a: THE WRITER of the caret channel, through one owner.
        let status_file = zero_core::paths::last_exit_status_file();
        if let Some(dir) = status_file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&status_file, status_val);
    }
    // INT-201: the redirect branch that stood here was DEAD and is deleted with executor (a).
    // detect_redirect ran in the REPL loop and the inline redirect executor consumed every Some,
    // ending in an unconditional continue -- so this function was only ever called with None, and
    // the write hoisted in at 38f26186 never ran once. A parameter that cannot vary is not a
    // capability; it is wiring that outlived its source.
    if let Some(output) = cmd_output {
        println!("{}", output);
    }
    // Phase 20b — apply cwd after yazi exits
    if is_yazi_cmd {
        if let Ok(cwd) = std::fs::read_to_string(&yazi_cwd_file) {
            let cwd = cwd.trim();
            if !cwd.is_empty() {
                let _ = crate::cwd::chdir(cwd);
            }
        }
        crate::yazi_cwd_clear(&yazi_cwd_file);
    }
    SegmentOutcome::Next
}

/// The inside of a grouping `( ... )` whose closing paren ends the segment.
/// `$(...)` is not a grouping. Quotes hide parens.
fn strip_one_group(line: &str) -> Option<&str> {
    let t = line.trim();
    let b = t.as_bytes();
    if b.first() != Some(&b'(') {
        return None;
    }
    let mut depth = 0i32;
    let mut in_quote = false;
    let mut quote = b' ';
    let mut end = None;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if !in_quote && (c == b'"' || c == b'\'') {
            in_quote = true;
            quote = c;
            i += 1;
            continue;
        }
        if in_quote && c == quote {
            in_quote = false;
            i += 1;
            continue;
        }
        if in_quote {
            i += 1;
            continue;
        }
        if c == b'(' {
            depth += 1;
        } else if c == b')' {
            depth -= 1;
            if depth == 0 {
                end = Some(i);
                break;
            }
        }
        i += 1;
    }
    let end = end?;
    if end != b.len() - 1 {
        return None;
    }
    Some(t[1..end].trim())
}

/// Put the process environment back to `saved`, including names the group added.
fn restore_process_env(saved: &[(String, String)]) {
    let keep: HashMap<&str, &str> = saved
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let now: Vec<String> = std::env::vars().map(|(k, _)| k).collect();
    for key in now {
        match keep.get(key.as_str()) {
            Some(value) => {
                if std::env::var(&key).ok().as_deref() != Some(*value) {
                    std::env::set_var(&key, value);
                }
            }
            None => std::env::remove_var(&key),
        }
    }
    for (key, value) in saved {
        if std::env::var(key).ok().as_deref() != Some(value.as_str()) {
            std::env::set_var(key, value);
        }
    }
}

/// INT-372: a name the process environment accepts: not empty, no `=`, no NUL. std::env
/// panics on any other, so export and unset check first.
/// Finding 12: the status of a command suspended with Ctrl-Z, 128 + SIGTSTP, as bash reports it.
const STOPPED_STATUS: i32 = 148;

/// Finding 14: the words of an `export` or `unset` line, split at whitespace that is outside
/// quotes, `$( )`, `${ }` and backquotes. The words keep their quotes; `expand_word` reads them.
pub(crate) fn assignment_words(rest: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    let mut chars = rest.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                cur.push(c);
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    if let Some(n) = chars.next() {
                        cur.push(n);
                    }
                }
            }
            None => match c {
                '\'' | '"' | '`' => {
                    quote = Some(c);
                    cur.push(c);
                }
                '\\' => {
                    cur.push(c);
                    if let Some(n) = chars.next() {
                        cur.push(n);
                    }
                }
                '$' if matches!(chars.peek(), Some('(') | Some('{')) => {
                    cur.push(c);
                    cur.push(chars.next().unwrap_or('('));
                    depth += 1;
                }
                ')' | '}' if depth > 0 => {
                    cur.push(c);
                    depth -= 1;
                }
                c if c.is_whitespace() && depth == 0 => {
                    if !cur.is_empty() {
                        words.push(std::mem::take(&mut cur));
                    }
                }
                c => cur.push(c),
            },
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// Finding 14: one word as the shell reads it. Single quotes keep their text as it is; double
/// quotes and bare text have `$NAME` expanded; the quotes and a bare backslash are removed.
/// Before this the whole value lost its outer quotes first and was then expanded, so a
/// single-quoted `$X` was expanded too.
pub(crate) fn expand_word(
    word: &str,
    vars: &HashMap<String, String>,
    last_exit: Option<i32>,
) -> String {
    let mut out = String::new();
    let mut run = String::new();
    let mut chars = word.chars();
    let flush = |run: &mut String, out: &mut String| {
        if !run.is_empty() {
            out.push_str(&crate::expand_vars(run, vars, last_exit));
            run.clear();
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                flush(&mut run, &mut out);
                for q in chars.by_ref() {
                    if q == '\'' {
                        break;
                    }
                    out.push(q);
                }
            }
            '"' => {
                flush(&mut run, &mut out);
                let mut inner = String::new();
                while let Some(q) = chars.next() {
                    match q {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some(n @ ('"' | '\\' | '$' | '`')) => {
                                flush(&mut inner, &mut out);
                                out.push(n);
                            }
                            Some(n) => {
                                inner.push('\\');
                                inner.push(n);
                            }
                            None => inner.push('\\'),
                        },
                        q => inner.push(q),
                    }
                }
                flush(&mut inner, &mut out);
            }
            '\\' => {
                flush(&mut run, &mut out);
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            }
            c => run.push(c),
        }
    }
    flush(&mut run, &mut out);
    out
}

/// The text of a word with its quotes removed and nothing expanded, for names.
fn unquoted(word: &str) -> String {
    expand_word(&word.replace('$', "\\$"), &HashMap::new(), None)
}

/// Finding 9: what an assignment echo shows for a value. A name that marks a secret (the shapes
/// db::redact_secrets knows: TOKEN, PASSWORD, SECRET, KEY, ...) shows `***`; the value is set,
/// only not printed.
fn shown_value(name: &str, value: &str) -> String {
    let bare = crate::db::redact_secrets(value);
    if bare.as_ref() != value {
        return bare.into_owned();
    }
    let assigned = format!("{name}={value}");
    if crate::db::is_secret_name(name) || crate::db::redact_secrets(&assigned).as_ref() != assigned
    {
        "***".to_string()
    } else {
        value.to_string()
    }
}

fn env_name_is_settable(name: &str) -> bool {
    !name.is_empty() && !name.contains(['=', '\0'])
}

#[cfg(test)]
mod int363_handoff_tests {
    use super::Engine;
    use crate::db::StateDb;

    fn engine() -> Engine {
        let db = StateDb::open_in_memory().expect("in-memory db");
        db.add_alias("zzqalias", "git status");
        Engine::new(db, "/tmp".to_string(), Vec::new())
    }

    #[test]
    fn int363_a_group_with_a_redirect_or_pipe_is_run_by_sh() {
        let mut e = engine();
        let dir = std::env::temp_dir().join(format!("nsh-int363-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let out = dir.join("g.txt");
        let line = format!("(echo hi; echo yo) > {}", out.display());
        assert!(e.try_shell_construct(&line).is_some());
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "hi\nyo\n");
        assert_eq!(e.last_exit(), Some(0));
        let line = format!("(exit 3) > {}", out.display());
        assert!(e.try_shell_construct(&line).is_some());
        assert_eq!(e.last_exit(), Some(3));
        assert!(e
            .try_shell_construct("(echo a; echo b) | grep -q b")
            .is_some());
        assert_eq!(e.last_exit(), Some(0));
        assert!(e
            .try_shell_construct("echo x | (cat; echo y) | grep -q y")
            .is_some());
        assert_eq!(e.last_exit(), Some(0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn int363_a_plain_command_is_not_taken_by_the_handoff() {
        let mut e = engine();
        assert!(e.try_shell_construct("echo plain").is_none());
        assert!(e.try_shell_construct("echo \"(x) > f\"").is_none());
    }

    #[test]
    fn int363_notice_names_an_nsh_alias_that_sh_does_not_have() {
        let e = engine();
        let got = e.sh_handoff_notice("(zzqalias) | cat").expect("a notice");
        assert!(got.starts_with("nsh: note: "), "{got}");
        assert!(got.contains("zzqalias (alias for git status)"), "{got}");
    }

    #[test]
    fn int363_notice_names_an_nsh_builtin_that_sh_does_not_have() {
        let e = engine();
        let got = e
            .sh_handoff_notice("(intents) > out.txt")
            .expect("a notice");
        assert!(got.contains("the nsh word: intents"), "{got}");
        let got = e
            .sh_handoff_notice("(zzqalias; intents; echo a) | cat")
            .expect("a notice");
        assert!(got.contains("the nsh words: "), "{got}");
        assert!(got.contains("zzqalias") && got.contains("intents"), "{got}");
        assert!(!got.contains("echo"), "{got}");
    }

    #[test]
    fn int363_no_notice_for_words_sh_knows_or_for_quoted_text() {
        let e = engine();
        // echo, cat, cd and pwd are nsh words too, but sh has them
        assert_eq!(
            e.sh_handoff_notice("(echo a; cat f; cd /tmp; pwd) > g.txt"),
            None
        );
        assert_eq!(e.sh_handoff_notice("(echo 'intents zzqalias') | cat"), None);
        assert_eq!(e.sh_handoff_notice("echo x | (cat; echo y)"), None);
    }
}

#[cfg(test)]
mod int364_guard_tests {
    use super::Engine;
    use crate::db::StateDb;

    /// A scratch dir holding `sudo`, a symlink to touch. safety_guard refuses `.../sudo rm`
    /// as FORBIDDEN on every door without asking and before it reads any list, so these tests
    /// need no stdin and no state.db: every command in each line is that sudo. If the guard
    /// misses, touch only creates files in the dir, and each loop ends after one pass.
    fn scratch(tag: &str) -> (std::path::PathBuf, String, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("nsh-int364-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let touch = std::process::Command::new("sh")
            .arg("-c")
            .arg("command -v touch")
            .output()
            .expect("sh");
        let touch = String::from_utf8_lossy(&touch.stdout).trim().to_string();
        std::os::unix::fs::symlink(&touch, dir.join("sudo")).expect("symlink");
        let marker = dir.join("marker");
        let cmd = format!(
            "{}/sudo {}/rm {}",
            dir.display(),
            dir.display(),
            marker.display()
        );
        (dir, cmd, marker)
    }

    fn engine() -> Engine {
        let db = StateDb::open_in_memory().expect("in-memory db");
        Engine::new(db, "/tmp".to_string(), Vec::new())
    }

    fn assert_refused(lines: &[String], marker: &std::path::Path) {
        for line in lines {
            let mut e = engine();
            let _ = std::fs::remove_file(marker);
            assert!(e.try_shell_construct(line).is_some(), "not taken: {line}");
            assert!(!marker.exists(), "the guard let sh run it: {line}");
            assert_eq!(e.last_exit(), Some(1), "{line}");
        }
    }

    #[test]
    fn int364_a_loop_if_or_case_handed_to_sh_is_judged_inside() {
        let (dir, cmd, marker) = scratch("loop");
        assert_refused(
            &[
                format!("for x in 1; do {cmd}; done"),
                format!("while ! {cmd}; do {cmd}; done"),
                format!("until {cmd}; do {cmd}; done"),
                format!("if {cmd}; then {cmd}; fi"),
                format!("case a in a) {cmd};; esac"),
            ],
            &marker,
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn int364_a_group_handed_to_sh_is_judged_inside() {
        let (dir, cmd, marker) = scratch("group");
        let out = dir.join("g.txt");
        assert_refused(
            &[
                format!("({cmd}) > {}", out.display()),
                format!("({cmd}) | {cmd}"),
                format!("(for x in 1; do {cmd}; done) > {}", out.display()),
            ],
            &marker,
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod int392_cat_bypass_tests {
    use super::Engine;
    use crate::db::StateDb;

    fn engine() -> Engine {
        let db = StateDb::open_in_memory().expect("in-memory db");
        db.add_alias("cat", "bat");
        db.add_alias("zzalias", "echo ALIASED");
        Engine::new(db, "/tmp".to_string(), Vec::new())
    }

    #[test]
    fn int392_cat_after_a_pipe_is_not_expanded() {
        let e = engine();
        assert_eq!(e.expand_aliases("echo x | cat"), "echo x | cat");
        assert_eq!(
            e.expand_aliases("(echo a | cat; echo b)"),
            "(echo a | cat; echo b)"
        );
        assert_eq!(
            e.expand_aliases("echo pipe-in | (cat; echo pipe-after)"),
            "echo pipe-in | (cat; echo pipe-after)"
        );
        assert_eq!(
            e.expand_aliases("echo pipe-in | ((cat; echo pipe-after))"),
            "echo pipe-in | ((cat; echo pipe-after))"
        );
        assert_eq!(e.expand_aliases("cat file"), "bat file");
        assert_eq!(e.expand_aliases("cat -n file"), "cat -n file");
        assert_eq!(
            e.expand_aliases("echo y | zzalias"),
            "echo y | echo ALIASED"
        );
        assert_eq!(e.expand_aliases("true || cat file"), "true || bat file");
        assert_eq!(e.expand_aliases("cat file > out"), "cat file > out");
    }
}

#[cfg(test)]
mod int393_shown_tests {
    use super::shown_value;

    #[test]
    fn int393_f0130_the_echo_masks_a_secret_shaped_value() {
        let token = "ghp_0123456789abcdefghijklmnop";
        assert_eq!(shown_value("FOO", token), "***");
        assert_eq!(
            shown_value("FOO", "X-Api-Key: abc123def456"),
            "X-Api-Key: ***"
        );
    }

    #[test]
    fn int393_f0130_the_echo_still_masks_a_secret_name() {
        assert_eq!(shown_value("MY_TOKEN", "x"), "***");
    }

    #[test]
    fn int393_f0130_the_echo_leaves_a_plain_value() {
        assert_eq!(shown_value("PATH", "/usr/bin"), "/usr/bin");
    }

    #[test]
    fn int393_f0130_the_echo_leaves_key_colon_value() {
        assert_eq!(shown_value("ZZ", "key:abc"), "key:abc");
    }
}
