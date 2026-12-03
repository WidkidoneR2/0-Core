//! Findings 6 to 14 and 23: the ONE owner of what nsh records for a line.
//!
//! Every write of a command_execution row and of an entered line's shell_history row in
//! production code goes through this module. Nothing else calls the StateDb primitives
//! (begin/complete/close_if_open/reclose_command_execution, save_history_entry,
//! update_history_completion); the test `only_the_owner_writes_the_record` reads the sources
//! and fails if anything does.
//!
//! The rules it keeps:
//! - A segment (or a line the REPL handles itself) opens one row, with what the user typed,
//!   before anything runs, and the same call closes it once, after the work returns -- so no
//!   `continue` or `return` inside the work can leave it open. An executor (spine, legacy, the
//!   assignment prefix, a REPL screen) reports what it ran, with the engine's state and status
//!   at that moment, through `Engine::report_outcome`; a path with no executor (a builtin, an
//!   assignment, a refusal) is read from the engine (`last_state`, `last_exit`) as the segment
//!   left it. A line that leaves the shell is closed as `exit`.
//! - reload and exec close the open row as `exit` before exec(), because nothing runs after a
//!   successful exec; if exec fails the same row is reclosed as an error. Both go through here.
//! - A suspended command stays `stopped` until fg or kill ends its job; that later close goes
//!   through here too.
//! - An entered line is saved once, as typed (redacted inside save_history_entry), and its exit
//!   and duration are filled in once, later.
//!
//! The open rows live in a per-thread stack: a group `( )` runs its pieces through run_input
//! inside an outer segment, and exec needs the row that is open now.

use std::cell::RefCell;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::db::{
    ExecutionCompletion, ExecutionStart, StateDb, EXEC_ERROR, EXEC_EXIT, EXEC_OK, EXEC_STOPPED,
};
use crate::engine::{Engine, SegmentOutcome};

struct OpenRow {
    execution_id: u64,
    started: Instant,
    /// Set when reload or exec closed this row before replacing the process. The segment close
    /// then leaves it alone: the exec path already said what happened.
    closed_for_exec: bool,
}

thread_local! {
    static OPEN: RefCell<Vec<OpenRow>> = const { RefCell::new(Vec::new()) };
    static COUNTS: RefCell<Counts> = const { RefCell::new(Counts { opened: 0, closed: 0 }) };
}

/// How many rows this thread opened and closed. Tests compare the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counts {
    pub opened: u64,
    pub closed: u64,
}

#[cfg(test)]
pub(crate) fn counts() -> Counts {
    COUNTS.with(|c| *c.borrow())
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn warn(what: &str, e: rusqlite::Error) {
    eprintln!("warning: failed to {what} command_execution record: {e}");
}

/// Open a row for `typed`. Publishes a new execution id, so ExecContext and a suspended job
/// name the same row.
fn open(engine: &mut Engine, typed: &str) {
    let _ = engine.take_reported();
    let execution_id = crate::exec::next_execution_id();
    let cwd = std::env::current_dir().unwrap_or_default();
    let focus_intent = engine.db().get_focus_intent();
    if let Err(e) = engine.db().begin_command_execution(&ExecutionStart {
        session_id: crate::exec::session_id(),
        execution_id,
        typed_text: typed,
        cwd: &cwd.to_string_lossy(),
        intent_id: focus_intent.as_deref(),
        started_at: now_secs(),
    }) {
        warn("open", e);
    }
    OPEN.with(|o| {
        o.borrow_mut().push(OpenRow {
            execution_id,
            started: Instant::now(),
            closed_for_exec: false,
        })
    });
    COUNTS.with(|c| c.borrow_mut().opened += 1);
}

/// Close the newest open row, once, from the engine. `leaving` is a line that ends the shell.
fn close(engine: &mut Engine, leaving: bool) {
    let Some(row) = OPEN.with(|o| o.borrow_mut().pop()) else {
        return;
    };
    COUNTS.with(|c| c.borrow_mut().closed += 1);
    let reported = engine.take_reported();
    if row.closed_for_exec {
        return;
    }
    // What the executor reported when it finished, or, for a path that runs no executor (a
    // builtin, an assignment, a refusal), the engine as the segment left it.
    let (executed, state, exit_code) = match reported {
        _ if leaving => (None, EXEC_EXIT, None),
        Some(r) => (r.executed, r.state, r.exit_code),
        None => {
            let state = engine.last_state();
            let exit = if state == crate::db::EXEC_BLOCKED {
                None
            } else {
                engine.last_exit()
            };
            (None, state, exit)
        }
    };
    if let Err(e) = engine
        .db()
        .close_command_execution_if_open(&ExecutionCompletion {
            session_id: crate::exec::session_id(),
            execution_id: row.execution_id,
            executed_text: executed.as_deref(),
            state,
            exit_code,
            duration_ms: Some(row.started.elapsed().as_millis() as u64),
            finished_at: now_secs(),
        })
    {
        warn("close", e);
    }
}

/// One segment of run_input. `raw` is the segment as split; a `( )` or `{ }` group opens no row
/// of its own, because its pieces come back through run_input and are recorded there. The typed
/// text is the engine's typed line (finding 10: `!!`, an abbreviation) or `raw`.
pub(crate) fn segment(
    engine: &mut Engine,
    raw: &str,
    run: impl FnOnce(&mut Engine) -> SegmentOutcome,
) -> SegmentOutcome {
    if engine.runs_as_group(raw) {
        return run(engine);
    }
    let typed = engine.typed_line().unwrap_or(raw).to_string();
    open(engine, &typed);
    let outcome = run(engine);
    close(engine, matches!(outcome, SegmentOutcome::ExitShell));
    outcome
}

/// A line the REPL (or the -c door) handles without run_input: the TUIs, `?` that runs nothing,
/// parallel blocks, a multi-line block, a refused line, a history reference that names nothing.
/// `run` sets the status (and `report_outcome`, `set_blocked`) as any executor does.
pub(crate) fn line(engine: &mut Engine, typed: &str, run: impl FnOnce(&mut Engine)) {
    open(engine, typed);
    run(engine);
    close(engine, false);
}

/// The execution id of the row open now, if any. A suspended job keeps it (finding 12).
pub(crate) fn open_execution_id() -> Option<u64> {
    OPEN.with(|o| o.borrow().last().map(|r| r.execution_id))
}

/// Finding 6: what close_as_exit_before_exec closed, for reclose_if_exec_failed.
pub(crate) struct ExecClose {
    execution_id: u64,
    started: Instant,
}

/// Finding 6: reload and exec replace the process, so the open row is closed now, as `exit`.
pub(crate) fn close_as_exit_before_exec(db: &StateDb) -> Option<ExecClose> {
    let (execution_id, started) = OPEN.with(|o| {
        let mut o = o.borrow_mut();
        let row = o.last_mut()?;
        row.closed_for_exec = true;
        Some((row.execution_id, row.started))
    })?;
    if let Err(e) = db.close_command_execution_if_open(&ExecutionCompletion {
        session_id: crate::exec::session_id(),
        execution_id,
        executed_text: None,
        state: EXEC_EXIT,
        exit_code: None,
        duration_ms: None,
        finished_at: now_secs(),
    }) {
        warn("close", e);
    }
    Some(ExecClose {
        execution_id,
        started,
    })
}

/// Finding 6: exec returned, so the shell is still here: the row closed as `exit` says what
/// happened instead. Only a row still `exit` changes.
pub(crate) fn reclose_if_exec_failed(db: &StateDb, closed: Option<ExecClose>, code: i32) {
    let Some(closed) = closed else {
        return;
    };
    if let Err(e) = db.reclose_command_execution(
        &ExecutionCompletion {
            session_id: crate::exec::session_id(),
            execution_id: closed.execution_id,
            executed_text: None,
            state: EXEC_ERROR,
            exit_code: Some(code),
            duration_ms: Some(closed.started.elapsed().as_millis() as u64),
            finished_at: now_secs(),
        },
        EXEC_EXIT,
    ) {
        warn("close", e);
    }
}

/// Finding 12: the job of a suspended command ended under fg or kill. Its row, still
/// `stopped`, closes with that end. The duration stays what it was when it stopped.
pub(crate) fn close_stopped(db: &StateDb, execution_id: Option<u64>, code: i32) {
    let Some(execution_id) = execution_id else {
        return;
    };
    let state = if code == 0 { EXEC_OK } else { EXEC_ERROR };
    if let Err(e) = db.reclose_command_execution(
        &ExecutionCompletion {
            session_id: crate::exec::session_id(),
            execution_id,
            executed_text: None,
            state,
            exit_code: Some(code),
            duration_ms: None,
            finished_at: now_secs(),
        },
        EXEC_STOPPED,
    ) {
        warn("close", e);
    }
}

/// Finding 10: the shell_history row of one entered line, saved as typed. Its exit and duration
/// are filled in once, by `complete`, when the next prompt comes.
pub(crate) struct EnteredLine {
    id: i64,
    started: Instant,
}

/// Save the line the user entered. save_history_entry redacts it (finding 9).
pub(crate) fn enter_line(db: &StateDb, typed: &str) -> rusqlite::Result<EnteredLine> {
    db.save_history_entry(typed).map(|id| EnteredLine {
        id,
        started: Instant::now(),
    })
}

impl EnteredLine {
    /// Returns the duration it wrote, for the prompt.
    pub(crate) fn complete(self, db: &StateDb, exit_code: Option<i32>) -> u64 {
        let elapsed = self.started.elapsed().as_millis() as u64;
        db.update_history_completion(self.id, exit_code, Some(elapsed));
        elapsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Engine {
        Engine::new(
            StateDb::open_in_memory().expect("db"),
            "/tmp".to_string(),
            Vec::new(),
        )
    }

    fn rows(e: &Engine) -> Vec<String> {
        let mut st = e
            .db()
            .conn
            .prepare(
                "SELECT typed_text || '|' || ifnull(executed_text, 'NULL') || '|' || \
                 execution_state || '|' || ifnull(exit_code, 'NULL') FROM command_execution \
                 ORDER BY started_at, execution_id",
            )
            .unwrap();
        st.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    }

    fn run(e: &mut Engine, line: &str) {
        let _ = crate::run_input(
            e,
            line,
            &mut crate::jobs::JobTable::new(),
            &mut std::collections::HashSet::new(),
            &mut None,
            0,
        );
    }

    /// The names of the StateDb calls that write the record. Only db.rs (their definitions and
    /// its own tests) and this module may use them in production code.
    const RECORD_WRITES: &[&str] = &[
        "begin_command_execution(",
        "complete_command_execution(",
        "close_command_execution_if_open(",
        "reclose_command_execution(",
        "save_history_entry(",
        "update_history_completion(",
        "INSERT INTO command_execution",
        "UPDATE command_execution",
        "INSERT INTO shell_history (",
        "UPDATE shell_history ",
    ];

    /// The source with its `#[cfg(test)] mod name { ... }` blocks removed, so test code that
    /// builds fixtures does not count.
    fn production_lines(src: &str) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        let lines: Vec<&str> = src.lines().collect();
        let mut i = 0;
        while i < lines.len() {
            let l = lines[i];
            let next = lines.get(i + 1).map(|n| n.trim_start()).unwrap_or("");
            if l.trim() == "#[cfg(test)]" && next.starts_with("mod ") && next.ends_with('{') {
                let indent = lines[i + 1].len() - next.len();
                let close = format!("{}}}", " ".repeat(indent));
                i += 2;
                while i < lines.len() && lines[i] != close {
                    i += 1;
                }
                i += 1;
                continue;
            }
            out.push((i + 1, l.to_string()));
            i += 1;
        }
        out
    }

    fn sources(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                sources(&p, found);
            } else if p.extension().is_some_and(|x| x == "rs") {
                found.push(p);
            }
        }
    }

    /// The record has one owner. A second production path that opens or closes a
    /// command_execution row, or writes an entered line to shell_history, fails this test.
    /// Allowed: db.rs (the primitives and the one-time repair) and this module. The doctor's
    /// writability probe inserts a fixed name inside a savepoint it rolls back; it is not a
    /// recorded line, and is the one named exception.
    #[test]
    fn only_the_owner_writes_the_record() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&src, &mut files);
        let mut offenders = Vec::new();
        for f in files {
            let name = f.strip_prefix(&src).unwrap().to_string_lossy().to_string();
            if name == "db.rs" || name == "record.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            for (n, l) in production_lines(&text) {
                let code = l.trim_start();
                if code.starts_with("//") {
                    continue;
                }
                for w in RECORD_WRITES {
                    if code.contains(w) && !code.contains("__nsh_doctor_test__") {
                        offenders.push(format!("{name}:{n}: {}", code));
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "record written outside record.rs:\n{}",
            offenders.join("\n")
        );
    }

    #[test]
    fn every_opened_row_is_closed_once_and_none_is_left_started() {
        let mut e = engine();
        let before = counts();
        for line in [
            "true",
            "false; FOO=1; echo x",
            "export A373=1 B373=2 && unset A373 B373",
            "let L = 5",
            "for i in 1 2; do true; done",
            "(true; false)",
            "false || true",
            "exit 1 2",
            "exec /nonexistent/int373-owner-x",
        ] {
            run(&mut e, line);
        }
        let after = counts();
        assert_eq!(after.opened - before.opened, after.closed - before.closed);
        assert!(
            OPEN.with(|o| o.borrow().is_empty()),
            "a row is still held open"
        );
        let started: i64 = e
            .db()
            .conn
            .query_row(
                "SELECT COUNT(*) FROM command_execution WHERE execution_state = 'started'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(started, 0);
        let total: i64 = e
            .db()
            .conn
            .query_row("SELECT COUNT(*) FROM command_execution", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            total as u64,
            after.opened - before.opened,
            "one row per open"
        );
    }

    #[test]
    fn a_line_that_leaves_closes_as_exit_and_a_failed_exec_as_error() {
        let mut e = engine();
        run(&mut e, "exit 3");
        run(&mut e, "exec /nonexistent/int373-owner-y");
        let r = rows(&e);
        assert_eq!(r[0], "exit 3|NULL|exit|NULL");
        assert!(
            r[1].starts_with("exec /nonexistent/int373-owner-y|NULL|error|1"),
            "{:?}",
            r
        );
    }

    #[test]
    fn the_executor_notes_what_ran_and_the_owner_writes_it() {
        let mut e = engine();
        line(&mut e, "? last commit", |e| {
            e.set_last_exit(Some(0));
            e.report_outcome(Some("git log --oneline -1".to_string()));
        });
        line(&mut e, "? deploy", |e| e.set_blocked());
        assert_eq!(
            rows(&e),
            vec![
                "? last commit|git log --oneline -1|ok|0",
                "? deploy|NULL|blocked|NULL"
            ]
        );
    }

    /// Finding 7: a before-run rule that blocks is written once, as blocked. The first draft
    /// closed it blocked in exec.rs and then the executor closed it again as error.
    #[test]
    fn a_blocked_command_is_closed_once_as_blocked() {
        use crate::config::{BeforeRunRule, RuleAction, RuleCondition};
        let mut e = Engine::new(
            StateDb::open_in_memory().expect("db"),
            "/tmp".to_string(),
            vec![BeforeRunRule {
                condition: RuleCondition::CommandContains("int373blockme".to_string()),
                action: RuleAction::Block,
                message: "blocked for the test".to_string(),
            }],
        );
        // The legacy executor (here: arithmetic, which the spine leaves to it) is the door that
        // reports a block on its outcome. A block inside the spine comes back as a plain error
        // and is recorded so, as on c206bb57.
        run(&mut e, "echo int373blockme $((1+2))");
        assert_eq!(e.last_exit(), Some(1));
        assert_eq!(
            rows(&e),
            vec!["echo int373blockme $((1+2))|echo int373blockme |blocked|NULL"]
        );
    }

    /// The legacy tail sets the status again from the caret file (0 or 1). The row keeps what
    /// the executor reported when it finished, as the executor's own close used to.
    #[test]
    fn the_row_keeps_the_status_the_executor_reported() {
        let mut e = engine();
        // An fd redirect is a line the spine leaves to the legacy executor.
        run(&mut e, "sh -c 'exit 3' 3>/dev/null");
        let r = rows(&e);
        assert_eq!(r.len(), 1);
        assert!(r[0].ends_with("|error|3"), "{r:?}");
    }

    #[test]
    fn a_stopped_row_closes_only_through_the_owner_once_the_job_ends() {
        let db = StateDb::open_in_memory().expect("db");
        db.conn
            .execute(
                "INSERT INTO command_execution (session_id, execution_id, typed_text, \
                 execution_state, exit_code, duration_ms, started_at) \
                 VALUES (?1, 77, 'sleep 20', 'stopped', 148, 700, 1)",
                [crate::exec::session_id()],
            )
            .unwrap();
        close_stopped(&db, Some(77), 143);
        close_stopped(&db, Some(77), 0);
        let got: String = db
            .conn
            .query_row(
                "SELECT execution_state || ':' || exit_code || ':' || duration_ms \
                 FROM command_execution WHERE execution_id = 77",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            got, "error:143:700",
            "closed once; the second close found no stopped row"
        );
    }

    /// INT-377. The engine status after a command is what the executor reported. friday_daemon_event
    /// used to overwrite it from the shared caret file, so a "success" written there by anything
    /// else (another test, a second shell) turned a failed command into status 0. This test runs
    /// in a child process with its own HOME and cache directory, where nothing else writes the file,
    /// so it cannot be raced and it never touches the real cache directory.
    #[test]
    fn int377_a_status_file_cannot_change_the_engine_status() {
        const CHILD: &str = "NSH_INT377_CHILD";
        if std::env::var_os(CHILD).is_some() {
            // INT-383: building an engine moves the cache home to a scratch directory, so build
            // one first and resolve the file after it, or the file written is not the one named.
            let _first = engine();
            let file = zero_core::paths::last_exit_status_file();
            std::fs::create_dir_all(file.parent().expect("cache dir")).expect("cache dir");
            // (engine status, text in the file, status after the event). The caret channel is 0 or 1.
            for (engine_status, text, want) in [
                (Some(1), "success", Some(1)),
                (Some(0), "failure", Some(0)),
                (Some(2), "success", Some(1)),
            ] {
                std::fs::write(&file, text).expect("write the status file");
                let mut e = engine();
                e.set_last_exit(engine_status);
                crate::friday_daemon_event(
                    &mut e,
                    "true",
                    None,
                    &mut std::collections::HashSet::new(),
                    &mut None,
                );
                assert_eq!(
                    e.last_exit(),
                    want,
                    "engine status {engine_status:?} with {text:?} in the status file"
                );
            }
            return;
        }
        let base = std::env::temp_dir().join(format!(
            "nsh-int377-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "record::tests::int377_a_status_file_cannot_change_the_engine_status",
                "--exact",
                "--test-threads=1",
                "--nocapture",
            ])
            .env_clear()
            .env(CHILD, "1")
            .env("HOME", base.join("home"))
            .env("XDG_CACHE_HOME", base.join("cache"))
            .env("XDG_STATE_HOME", base.join("state"))
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&base);
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "child {}: {text}", out.status);
        assert!(
            text.contains("1 passed"),
            "the child test did not run: {text}"
        );
    }

    /// INT-377. The same rule as a scan: friday_daemon_event names no status file. The file is the
    /// prompt's caret channel, written from engine.last_exit() and read by the prompt; reading it
    /// back into the engine is what let another writer change the status.
    #[test]
    fn int377_friday_daemon_event_does_not_read_the_status_file() {
        let src = include_str!("main.rs");
        let header = concat!("fn friday_", "daemon_event(");
        let start = src.find(header).expect("friday_daemon_event is in main.rs");
        let rest = &src[start..];
        let end = rest.find("\n}\n").map(|i| i + 2).unwrap_or(rest.len());
        let body = &rest[..end];
        for needle in [concat!("last_exit_", "status_file"), "read_to_string"] {
            assert!(
                !body.contains(needle),
                "expected friday_daemon_event to take the status from the engine; observed {needle:?} in its body"
            );
        }
        assert!(
            body.contains("engine.last_exit()"),
            "expected friday_daemon_event to read engine.last_exit()"
        );
    }

    /// INT-383. Nothing in a test may write the real status file. An engine built in a test
    /// moves the cache home to a scratch directory under the temp dir, named for this process,
    /// so the caret file the executor writes can never be the one a live shell reads.
    #[test]
    fn int383_a_test_engine_gets_a_scratch_cache_home() {
        let _e = engine();
        let file = zero_core::paths::last_exit_status_file();
        let home = file
            .parent()
            .and_then(|p| p.parent())
            .expect("the status file sits two levels below the cache home");
        let want = std::env::temp_dir().join(format!("nsh-unit-cache-{}", std::process::id()));
        assert_eq!(
            home,
            want.as_path(),
            "expected the status file under {want:?}; observed it under {home:?}"
        );
    }

    /// INT-383, a guard. Moving the cache home must not stop the caret file from being written:
    /// a failed command still leaves the word failure where the prompt reads it. Every engine in
    /// this binary shares one scratch cache home, so another test's command can rewrite the file
    /// between this command and the read. This test therefore runs in a child process with its own
    /// cache directory, where nothing else writes the file, like the INT-377 test above.
    #[test]
    fn int383_a_failed_command_still_writes_failure_to_the_caret_file() {
        const CHILD: &str = "NSH_INT383_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let mut e = engine();
            run(&mut e, "false");
            let file = zero_core::paths::last_exit_status_file();
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            assert_eq!(
                text.trim(),
                "failure",
                "expected failure in {file:?} after a failed command; observed {text:?}"
            );
            return;
        }
        let base = std::env::temp_dir().join(format!(
            "nsh-int383-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "record::tests::int383_a_failed_command_still_writes_failure_to_the_caret_file",
                "--exact",
                "--test-threads=1",
                "--nocapture",
            ])
            .env_clear()
            .env(CHILD, "1")
            .env("HOME", base.join("home"))
            .env("XDG_STATE_HOME", base.join("state"))
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&base);
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "child {}: {text}", out.status);
        assert!(
            text.contains("1 passed"),
            "the child test did not run: {text}"
        );
    }
}
