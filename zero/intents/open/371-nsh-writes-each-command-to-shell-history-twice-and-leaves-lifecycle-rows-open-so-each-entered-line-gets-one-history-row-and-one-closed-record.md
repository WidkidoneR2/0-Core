---
id: 371
date: 2026-11-29
type: fix
title: "nsh writes each command to shell_history twice and leaves lifecycle rows open, so each entered line gets one history row and one closed record"
status: in-progress
tags: [novashell, history, foundation]
depends_on: []
format: 3
---

## Vision
One line entered at the nsh prompt gives one row in
shell_history, and that row is the line as entered.
Each command_execution row keeps the typed text and
the text that ran, records the focused intent, and is
always closed. Up-arrow, `!!` and `!pattern` only
offer lines the user entered. This replaces INT-191
(filed 2026-07-22) as foundation item 7. INT-191 is
cancelled as superseded: its four ticked gates are not
true on main 44e25583, and its open gates assume a
migration of old rows. The fault today is how new rows
are written.

## The Problem
Measured 2026-11-29 on a box checkout of origin/main
44e25583 (novashell 6.2.2, core 5.6.1, zero-core
1.5.0), real pty, scratch HOME and ZERO_STATE_DB under
/tmp. Laptop state was not touched. `cargo +1.88.0
test -p novashell`: 336 passed.

1. Ordinary commands are written to shell_history
   twice. main.rs:3884 writes the entered line;
   postexec (exec.rs:470) writes ctx.expanded, and
   postexec runs on both execute_spine (exec.rs:778)
   and execute_with_context (exec.rs:1809). 12 entered
   lines gave 24 history rows, one of them a TIMING:
   row, and 23 rows in shell_history_audit. `echo a;
   echo b` gave 3 history rows. `exit` and a bare
   `FOO=1` were written once, because postexec skips
   EXEC_EXIT.
2. A multi-line line (a heredoc) is written twice with
   the same text (main.rs:3884 and main.rs:3960) and
   gets no command_execution row.
3. Up-arrow, `!!` and `!pattern` read every
   shell_history row. load_history (db.rs:566) has no
   filter. `!!` (db.rs:741) is ORDER BY timestamp DESC
   LIMIT 1 with no id tie-break. On main, a unit test
   of that query returned SUGGEST:cargo test ahead of
   git status, and two rows in the same second returned
   the older row.
4. Since fdc49b9f (2026-08-22), command_execution
   opens after alias expansion (main.rs:2555, then
   2604) with typed_text set to the expanded line and
   intent_id: None (main.rs:2609). `gs` was recorded
   as git status. July's "gs recorded as gs" is false.
5. `exit` and a bare `FOO=1` leave command_execution
   in state started, which db.rs defines as the shell
   died mid-command.
6. `nsh doctor` inserts __nsh_doctor_test__
   (commands/mod.rs:14962) and deletes it. The audit
   trigger still excludes only __fsh_doctor_test__
   (db.rs:532), and shell_history_audit refuses
   deletes, so each run leaves one audit row. A unit
   test of that insert then delete left history 0,
   audit 1.
7. INT-370's events writer does not write
   shell_history or command_execution.

## The Solution
In novashell only. postexec stops writing
shell_history. The REPL write at main.rs:3884 is the
one history row, the line as entered. The executed
form lives in command_execution.executed_text. The
multi-line path saves once and opens and closes its
own command_execution row. History readers
(load_history, `!!`, `!pattern`) skip TIMING:,
SUGGEST: and the doctor probe names, and break a
same-second tie by newest id. run_input records
typed_text from the line before alias expansion
(raw_line) and the focused intent. A wrapper closes
any row no executor closed: `exit` closes as exit,
otherwise ok or error from the recorded status. A
refused segment closes as blocked.
close_command_execution_if_open updates only a row
still in state started. The doctor probe runs inside
a savepoint and rolls back, so neither table keeps a
row.

## Limits
- In scope: novashell db.rs, exec.rs, main.rs,
  commands/mod.rs (the doctor history probe); unit
  tests in db.rs.
- Out of scope: Core and Friday code; the events
  writer (INT-370); the shell_history and
  shell_history_audit table shapes; existing rows;
  moving TIMING: rows to their own table; a session
  column on shell_history; secrets in shell_history
  and the audit table; consumers that count history
  (Friday frequency, fg commit counters);
  docs/history-inventory.md; a pty case in nsh-test.
- How deep: one history row per entered line, closed
  lifecycle rows, readers that skip bookkeeping. No
  migration. No deletes of existing rows.
- Stop and ask: if any change needs Core, Friday, a
  schema change, a change to the audit table's rules,
  or touching existing rows.
- Done means: G1 through G4 below pass, the laptop
  included. A ticked gate with empty evidence does
  not complete.

## Success Criteria
- [x] G1 red first: three int371_ tests in db.rs fail
      on main. Readers return SUGGEST:cargo test;
      a same-second tie returns the older row; the
      doctor's insert then delete leaves one audit
      row. close_command_execution_if_open is not
      in G1 (it does not compile on main).
      ask: the three tests fail on main and nothing
      else changes
      ruling: confirmed on int-371 76150460
      evidence: 76150460 appends three int371_ tests to db.rs and no production change; on main 0 passed 3 failed 336 filtered; readers returned SUGGEST:cargo test expected git status; same-second tie returned first not second; doctor insert then delete left history 0 audit 1; close_if_open is not in G1; novashell otherwise 336 as main
- [x] G2 the fix: postexec does not write history;
      multi-line saves once; readers filter and
      tie-break; typed_text is the unexpanded line
      and intent_id is the focused intent; every
      opened row is closed; doctor probe rolls back.
      int371_ tests pass; novashell 340 passed
      (336 on main plus 4); clippy and rustfmt equal
      to main; new lines ASCII. Comments name
      INT-371, not INT-191.
      ask: one entered line is one history row, and
      every lifecycle row closes
      ruling: confirmed on int-371 13a505c2
      evidence: 13a505c2 postexec does not write history; multi-line saves once; readers filter TIMING SUGGEST and doctor names and tie-break by newest id; typed_text is the line before alias expand; intent_id is the focused intent; wrapper closes leftover started; close_if_open updates only a started row; doctor probe runs in a savepoint and rolls back; git diff 76150460 to 13a505c2 equals proto-g2.diff sha16 3405d425eb7611af, 4 files 283 added 53 removed; int371_ 4 passed; novashell 340; clippy and rustfmt equal to main; new lines ASCII; new comments name INT-371
- [x] G3 box proof: the same pty scripts on main and
      the branch, scratch HOME under /tmp. Branch:
      one shell_history row per entered line (a
      TIMING: row may still be written; readers skip
      it); no command_execution row left started;
      gs kept as typed, git status as executed;
      up-arrow does not offer TIMING: or SUGGEST:;
      no __nsh_doctor_test__ row in history or
      audit. Main still shows the problem in
      section The Problem.
      ask: the same scripts, main against branch,
      show the bug then the fix
      ruling: confirmed on box pty, main 44e25583 against branch 13a505c2
      evidence: same scripts, scratch HOME under tmp; branch one history row per entered line, TIMING still written and readers skip it; 0 command_execution left started in every run; gs kept as typed, git status as executed; up-arrow after lines4 offers exit, ll, sleep 1, then end, no TIMING or SUGGEST; doctor probe 0 in history and 0 in audit; main still doubles history, leaves FOO=1 and exit started, types gs as git status, writes a heredoc twice with no CE row, leaves a doctor audit row, and up-arrow offers TIMING; lines5 did not prompt because a tmp path is a safe rm target on both builds, so the sealed script did not show a refusal
- [x] G4 laptop: novashell tests, doors and d as on
      main; a few real commands checked in the
      laptop state.db (one history row per entered
      line; no new row left started). Existing
      laptop rows are not rewritten.
      ask: the laptop agrees and old rows are
      untouched
      ruling: confirmed on laptop
      evidence: int371_ 4 passed; core 405; novashell 340; zero-core 63 alone; zero-doctor 97; zero-git 2; zero-sandbox 3 on rustc 1.99.1; zero-daemon 1; friday-chat 0; d before HEALTHY 100 pct 27 of 27; tree clean; doors 4 of 4, nsh-test 153.8s, validate pass; merge 44e25583 to 13a505c2, 4 seals intact, cistart 371 planned to in-progress, d 96 pct 26 of 27 only the intent file uncommitted, Integrity 100 pct; debug nsh 6.2.2 on a copy of the laptop state.db: before history 254695 audit 157672 ce 47683 started 957; five entered lines wrote five history rows intent 371 and five closed CE rows, none started; old rows of all three tables unchanged; live db unchanged by the check; shipped nsh still 6.2.2 until close

## Job order
Jobs run on branch int-371 only. Agents never push to
main. Job I files this intent, cancels INT-191 as
superseded by INT-371, and adds the G1 tests (no
production change). Then G2 (the fix, one commit).
G3 is a proof with no commit. G4 is the laptop.

## Versions
- novashell patch (6.2.2 to 6.2.3). History holds
  the entered line only; the executed form was
  already on command_execution. This is a fix of
  how rows are written, not a new table.
- Everything else: none.
