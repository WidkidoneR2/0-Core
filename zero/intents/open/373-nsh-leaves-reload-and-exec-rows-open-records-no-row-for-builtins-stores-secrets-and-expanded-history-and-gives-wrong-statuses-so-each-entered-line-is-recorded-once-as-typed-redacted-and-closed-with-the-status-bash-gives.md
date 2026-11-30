---
id: 373
date: 2026-11-29
type: fix
title: "nsh leaves reload and exec rows open, records no row for builtins, stores secrets and expanded history, and gives wrong statuses, so each entered line is recorded once as typed, redacted, and closed with the status bash gives"
status: planned
tags: [novashell, history, status, foundation]
depends_on: []
format: 3
---

## Vision
One recording contract for nsh. One entered line at
the prompt gives one shell_history row: the line as
typed, with any secret redacted. Every segment that
runs gets one command_execution row that always
closes, with the typed text, the text that ran, and a
state and status that match what bash would report.
Builtins, history references and `?` follow the same
rule as any other command. This closes truth-pass
findings 6 to 14 and 23 together, because each one is
a place where a line skips that contract.

## The Problem
Measured 2026-11-29 on a box clone of origin/main
c206bb57 (novashell 6.2.4), debug build with
cargo +1.88.0, real pty, scratch HOME and
ZERO_STATE_DB under /tmp. Laptop state was not
touched. `cargo +1.88.0 test -p novashell`: 354
passed. Lines below are at c206bb57.

1. Finding 6. `reload` (commands/mod.rs:12906, exec
   at 12919) and `exec PROG` (commands/mod.rs:12923,
   exec at 12944) replace the process. The row
   run_input opened (main.rs:2695) is never closed:
   pty `reload` and `exec true` both left
   state started, which db.rs defines as the shell
   died mid-command.
2. Finding 7. The row opens only on the route path
   (main.rs:2695), after the intercepts. export, let,
   unset, for, flow, persist, unpersist and `?` ran
   with no command_execution row. cheat, findings, it
   and gt (main.rs:3905-3939) run before the history
   save (main.rs:3984) and leave no row in either
   table. A guard refusal of a whole line left no
   command_execution row.
3. Finding 8. `?` (main.rs:4175) writes a second
   shell_history row, the translated command, with
   cwd NULL (main.rs:4196). `? last commit` gave 2
   history rows.
4. Finding 9. save_history_entry (db.rs:640) stores
   the line clear; redact_secrets (db.rs:122) is used
   only for command_execution. The audit trigger
   copies it clear. postexec stores the clear line in
   last_failed_command and failure_log_<ts>
   (exec.rs:536, exec.rs:552). export echoes the
   value. Fake values hunter2xyz, abc123 and
   sk-live-FAKE123 were readable in shell_history,
   shell_history_audit and shell_state.
5. Finding 10. `!!` and `!pattern` (main.rs:3848,
   main.rs:3858) replace the line before the save, so
   history stores the expansion, not what was typed.
   `!!` after a secret export stored the export again.
6. Finding 11. try_let (engine.rs:438), try_export
   (engine.rs:468), try_unset (engine.rs:498) and a
   bare `FOO=1` (engine.rs:1352) keep the previous
   status. After `false`: `FOO=1; echo s=$?` gave
   s=1, and `false; export A=1 && echo x` skipped
   the echo.
7. Finding 12. A Ctrl+Z suspension is absorbed as
   status 0 (engine.rs:280-285). `sleep 20` then ^Z
   was recorded ok, exit 0. bash gives 148.
8. Finding 13. The exit builtin
   (commands/mod.rs:1408) uses 0 when the argument is
   missing or not a number. `false` then `exit` left
   with 0 (bash: 1). `exit abc` left with 0 (bash: 2
   and a message). `exit 1 2` left with 1 (bash:
   too many arguments, does not exit).
9. Finding 14. try_export (engine.rs:468) takes all
   text after the first `=` as one value.
   `export A=1 B=2` set A to "1 B=2" and left B
   unset. Also measured: `export A="x y" B=2`
   mangled; `export A` set A to ""; `export A=1 =x`
   set A to "1 =x"; `unset A B` unset nothing. The
   INT-372 refusals of `export =x` and `unset =` hold.
10. Finding 23. record_timing (engine.rs:2039)
    inserts TIMING:<cmd>:<ms> into shell_history
    (engine.rs:2044) on both doors (main.rs:2809,
    engine.rs:2350). Two `sleep 1` lines gave 5
    history rows, 2 of them TIMING with cwd NULL.
11. Found in the same paths. The REPL `?` ran its
    translation through commands::execute
    (main.rs:4199), past the line guard, and
    recorded anything but an error as 0. On -c,
    `?` (engine.rs:753) read end of input as yes:
    `nsh -c '? last commit' </dev/null` ran
    `git log`, and `? memory hogs` ran its
    pipeline. A bare `export` was "command not
    found". `let MY_TOKEN = x` was stored clear
    (redact_secrets has no spaced shape). jobs, fg,
    bg and kill %N set no status (engine.rs:1032
    on), and nothing closed the row of a job that
    ended under fg or kill. last_error,
    error_log_<ts>, last_output, last_stderr and
    the nsh_sessions env map (ZERO_*, NSH_*) were
    stored clear.
12. Rows already written. A box copy of each pty
    state.db the c206bb57 binary wrote held the
    fake secrets in shell_history,
    shell_history_audit and shell_state, the
    TIMING rows, the `?` copy row, and reload and
    exec rows in state started. Fixing new writes
    leaves all of these in place.

## The Solution
In novashell only. One new module, record.rs, is the
only production code that opens, closes or recloses a
command_execution row and the only caller of
save_history_entry for an entered line. A test,
only_the_owner_writes_the_record, reads the sources
and fails if anything else does. db.rs keeps the
primitives. The doctor's rolled-back probe row is the
one named exception. run_input wraps every segment in
record::segment, which opens the row before anything
runs, with the typed text, and closes it once when
the segment returns, however it returns. A group is
recorded by its pieces. Lines the REPL or -c handles
without run_input go through record::line. reload and
exec close the open row as exit through the owner
before exec, and reclose it as error 1 if exec fails.
Executors do not close rows. They report what ran,
and the state and exit at that moment, through
Engine::report_outcome, so a later status change
cannot rewrite the row. exec.rs no longer closes a
block; a block is reported and the owner writes it
once. A hangup has no second closer. The REPL saves
the typed line once through record::enter_line, then
resolves `!!` and `!pattern` from this session
before the database, and refuses a redacted database
hit. `?` writes no second history row. An accepted
REPL `?` translation runs through the same guard and
run_input as a typed line; on -c, end of input
cancels `?` and a cancel is recorded blocked.
save_history_entry, command_snapshots,
last_failed_command and failure_log redact at write
time, so the audit row is redacted with no trigger
change. `let` with a secret name, last_error,
error_log, last_output, last_stderr and the session
env map are redacted at write. export, let, unset,
kill and the job builtins set a status. A suspension
is status 148 and state stopped. `fg` and `kill %N`
close that stopped row through the owner. `exit`
follows bash: no argument keeps the last status, a
bad number is 2 with a message, two arguments refuse
and stay. export and unset parse shell words and take
every name; a bare `export` lists names with secret
values as ***. record_timing reads
command_execution.duration_ms through a new partial
index and writes nothing to shell_history. Blocked
rows and exit rows have exit code NULL. One
transaction at state.db open, marked by shell_state
key recorded_rows_repair_v1, repairs rows already
written (see Limits).

## Limits
- In scope: novashell record.rs (new), main.rs,
  engine.rs, db.rs, exec.rs, jobs.rs, error.rs,
  commands/mod.rs; unit tests in record.rs and
  main.rs. One index
  (idx_command_execution_slow, partial, duration_ms
  > 500). One new state value, stopped, in a TEXT
  column with no CHECK. A one-time repair of
  existing rows, approved by Christian on
  2026-11-29 for findings 6 to 14 and 23 only.
- Out of scope: Core and Friday code; the banner and
  findings 15 to 22 and 24 on; nsh-test speed;
  term_commands (another owner's table; it holds
  copies of old history lines, clear secrets
  included); the values `persist NAME` keeps in
  shell_persist (kept by request, to restore them);
  journal and session_patterns for exec; old rows
  that cannot be told apart (expanded `!!` lines,
  a ^Z recorded ok 0, statuses recorded wrong);
  a before-run or Rule 4 refusal on the spine path
  still recorded error 1, as on main (the owner
  writes that row once); a panic inside a segment
  still leaves its row started; the -c door still
  writes no history row; a hangup of a running
  command still recorded ok 0; the legacy caret
  still resets $? to 0 or 1 after the row is
  already closed from the snapshot.
- What the repair does to the laptop's state.db,
  once, in one transaction (a failure changes
  nothing and is retried at the next open):
  shell_history.command, shell_history_audit.command,
  command_execution typed_text and executed_text,
  command_snapshots.command, shell_state values of
  last_failed_command, last_error, last_output,
  last_stderr, failure_log_* and error_log_*, and
  nsh_sessions commands and secret-named env values
  are rewritten with redact_secrets (only rows that
  change). The audit update trigger is dropped and
  recreated byte for byte inside that transaction;
  no audit row is deleted. TIMING: rows are deleted
  from shell_history. A row with no cwd directly
  after a `?` row is deleted from shell_history
  (its audit copy stays). command_execution rows in
  state started typed `reload` or `exec ...` become
  exit. Counts are written to shell_state key
  recorded_rows_repair_v1. A secret already copied
  elsewhere (backups, term_commands, git, the
  terminal scrollback) is not reached.
- How deep: when a row opens and closes, what text
  every store holds, the status of the named
  builtins, and the rows above. No table shape
  change, no audit trigger rule change.
- Stop and ask: if a change needs Core, Friday, a
  table shape change, a new audit trigger rule, or a
  repair of rows not listed above.
- Done means: G1 through G4 below pass, the laptop
  included. A ticked gate with empty evidence does
  not complete.

## Success Criteria
- [ ] G1 red first: nine int373_ tests in main.rs
      fail on main and nothing else changes. They
      cover a closed row per segment, assignment
      status 0, export and unset of every word, exit
      with no number, status 148 for a stop, no
      TIMING row, redacted history and audit, no
      secret in failure memory, and lookups that skip
      `!` rows.
      ask: the nine tests fail on main and nothing
      else changes
      ruling:
      evidence:
- [ ] G2 the fix: the contract above, plus nine
      int373_contract and seven int373_repair tests
      (they do not compile on main: the helpers are
      new), and the record.rs owner tests, including
      only_the_owner_writes_the_record. The repair
      tests run it on a database written the old way:
      every copy redacted, the audit guard back byte
      for byte and still refusing, TIMING and `?`
      copies gone, reload and exec rows exit, a
      second run does nothing. Production outside
      record.rs and db.rs does not open, close or
      save the record. novashell 386 passed (354 on
      main plus 25 plus 7); clippy and
      rustfmt equal to main; new comments name the
      finding number; new lines ASCII except existing
      strings moved unchanged.
      ask: each finding closed in code and unit
      tests, and nothing else moved
      ruling:
      evidence:
- [ ] G3 box proof: the same -c and pty scripts on
      main and the branch, scratch HOME under /tmp.
      Main shows The Problem. The branch: one history
      row per line, as typed and redacted; no row
      left started after reload or exec; a row for
      every builtin that ran; `?` one history row;
      `sleep 20` ^Z stopped 148, closed by fg or
      kill; `false` then `exit` leaves 1, `exit abc`
      2; `export A=1 B=2` sets both; no TIMING row;
      -c `?` with no input cancels. A copy of each
      state.db main wrote, opened once by the
      branch, shows the repair above and nothing
      else.
      ask: the same scripts, main against branch,
      show the bug then the fix
      ruling:
      evidence:
- [ ] G4 laptop: novashell tests, doors and d as on
      main. Before the branch nsh first opens the
      live state.db, a copy is kept outside the repo.
      The branch build opens a /tmp copy first; its
      recorded_rows_repair_v1 counts are read and
      ruled on. Then the live shell opens the real
      one once, and the same key is read. A few lines
      with fake secret values are checked in a
      scratch shell.
      ask: the laptop agrees
      ruling:
      evidence:

## Job order
Jobs run on branch int-373 only. Agents never push to
main. Job I files this intent and adds the G1 tests
(no production change). Then G2 (the fix, one
commit). G3 is a proof with no commit. G4 is the
laptop.

## Versions
- novashell minor (6.2.4 to 6.3.0). New: a one-time
  repair of existing rows, an index, a state value,
  and the bare `export` listing. No new table or
  command. (Patch is the alternative if the repair
  is read as part of the fix; Christian decides.)
- Everything else: none.
