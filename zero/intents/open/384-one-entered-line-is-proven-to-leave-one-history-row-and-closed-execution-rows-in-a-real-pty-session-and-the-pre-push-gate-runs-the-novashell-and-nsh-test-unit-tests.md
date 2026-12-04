---
id: 384
date: 2026-12-03
type: fix
title: "one entered line is proven to leave one history row and closed execution rows in a real pty session, and the pre-push gate runs the novashell and nsh-test unit tests"
status: in-progress
tags: [nsh-test, zero-gate, tests, history, gate]
depends_on: []
format: 3
---

## Vision
When a person types a line into nsh, the shell records it once
and records how it ended, and a test that types real lines into
a real terminal proves that on every push. The unit tests of
the shell and of the suite that tests it are part of the same
gate, so a red test in either cannot leave the machine.

## The Problem
Re-checked 2026-12-03 on origin/main
bc82ea57d03c0092ce4e5273d4158dc5cc554d9f (core 5.9.1,
zero-core 1.6.0, novashell 6.2.7, nsh-test 2.3.0, zero-gate
0.2.0). This is finding 22 of the truth pass, deferred from
INT-383 until the novashell tests were hermetic. Every
measurement below ran on a box with cargo 1.88.0, under env -i
with a scratch HOME, a scratch ZERO_STATE_DIR and a scratch
ZERO_STATE_DB; no live state.db was opened.

1. No pty case reads the history or the lifecycle table. In
   zero/shell/nsh-test/src the names shell_history and
   command_execution appear once, in a comment in main.rs
   about an index, and never in repl.rs. The unit tests that
   do assert the record (main.rs of novashell, record.rs)
   build an engine in memory; none drives the real binary on
   a terminal. INT-371 and INT-373 fixed the lifecycle and
   their tests run nowhere a push can see (item 3).

2. The contract is not the one the finding states. The
   finding says one entered line, one history row, one closed
   execution row. record.rs says an entered line is saved
   once as typed, and each SEGMENT of it opens and closes one
   command_execution row. Measured through a pty (the harness
   path: ZERO_STATE_DB set, lines typed one at a time, then
   exit): "echo one", "false", "echo x | cat" and
   "export Q=1" leave one history row and one execution row
   each; "echo a; echo b" and "true && echo c" leave one
   history row and two execution rows each; "echo x || echo y"
   leaves one history row and one execution row because the
   second command never runs; "zz" (an alias) keeps the typed
   text and records the expansion in executed_text; "cat
   <<EOF" with a body is one history row and one execution
   row; "(echo g1; echo g2)" is one history row and two
   execution rows; a for loop is one and one. A blank line
   leaves no row. exit leaves one history row with no exit
   code and one execution row in state exit. Across 25 lines
   no execution row was left in state started. The test
   must assert this contract, not the sentence in the
   finding.

3. No gate runs the unit tests of the shell or of nsh-test.
   zero-gate pre-push (zero/tools/zero-gate/src/main.rs,
   main) runs two gates: the shell tests (the script
   .githooks/lib/nsh-test-gate.sh, which builds novashell and
   nsh-test and runs the nsh-test binary) and gate_core_tests
   (cargo test -p core). cargo test -p novashell is not run
   (407 unit tests plus four one-test binaries, 13 seconds on
   a warm box) and cargo test -p nsh-test is not run (44
   unit tests on main, among them the case-name list and the source
   scans of INT-374, INT-383 and INT-385). The command
   zero/scripts/doors (INT-311) does run cargo test -p
   novashell -p nsh-test as its "shell" door, but doors is a
   command a person types; no hook calls it. The stale
   finding that nsh-test does not compile alone (finding 21)
   is closed: INT-383 gave it the registry feature and
   cargo test -p nsh-test builds alone.

4. The failure report of the existing unit-test gate can name
   the wrong test. gate_core_tests reads the lines that start
   "test " and end " ... FAILED". Parallel tests share
   stdout, so one result can arrive glued to the next: the
   box run of novashell with one planted red test printed
   "...oktest prompt::line1_tests::... " and the gate named
   "prompt::line1_tests::prompt_line1_matches_the_recorded_output
   ... test record::int384_red_probe::int384_probe_is_red" as one
   failing test. cargo prints each failure again after the
   heading "failures:", one name to a line; that list cannot
   be glued. The gate must read that list.

5. A new case must also update two locked places. nsh-test
   keeps src/case-names.txt (the committed list of case names,
   include_str in the INT-374 test) and the literal 325 in the
   test int374_case_names_match_the_committed_list. A case
   added without both fails that unit test.

6. Observed, not in this intent. In a real pty "# a comment"
   is saved as an entered line and records state error with
   exit 1. The test avoids comment lines; the behaviour is
   logged for Christian (see Limits).

## The Solution
1. One pty case (J1) in nsh-test, category Repl, named
   repl_one_line_one_history_row_all_executions_closed. It
   types six lines against a case database made by
   repl::case_db_path (the harness already gives every case
   its own scratch ZERO_STATE_DB and sets XDG_CACHE_HOME
   once): "echo one", "false", "echo a; echo b", "true && echo
   c", "echo x | cat" and "export INT384_SCRATCH=1". After the
   session it opens the database read-only and checks: the
   shell_history commands are exactly the typed lines, in
   order, plus the session's own exit; no command_execution
   row is in state started; the command_execution count is
   the typed segments (1, 1, 2, 2, 1, 1) plus one for exit.
   The judging is a pure function in a new file
   src/record_rows.rs with its own unit tests (a doubled
   history row, a row left started and a missing segment row
   each fail). Registration: the name goes first in
   src/case-names.txt and the locked count goes 325 to 326.
2. Red proof, no commit. Because the case guards behaviour
   that is correct today it cannot fail on main. J1 and J10
   show it can fail: on a scratch copy, make enter_line in
   record.rs save the line twice, and the case fails naming
   the doubled rows; then make one segment close a no-op
   and it names a row left started. Neither change is
   committed.
3. The gate (J2). zero-gate gains one runner, gate_cargo_tests
   (package), used for core as before and for novashell and
   nsh-test; the stage names are "core tests", "novashell
   tests" and "nsh-test tests". A failure is named from the
   "failures:" list. A pure function failed_tests carries the
   unit tests, including the glued-line sample of item 4.
   cargo missing is still UNKNOWN and still red. The help
   text and the four documents that describe pre-push
   (.githooks/pre-push comment, .githooks/README.md and
   README.md twice) say core, novashell and nsh-test.
4. Cost, stated so it is chosen: the stages add about 15
   seconds on a warm cache and a compile of the novashell
   and nsh-test test profiles on a cold one, to every push.
   The gate has no path filter by design (INT-202); none is
   added.

## Limits
- In scope: zero/shell/nsh-test/src/main.rs, a new
  zero/shell/nsh-test/src/record_rows.rs, zero/shell/nsh-test/
  src/case-names.txt, zero/tools/zero-gate/src/main.rs,
  .githooks/pre-push (comment only), .githooks/README.md and
  README.md (the lines that name the pre-push stages).

- Out of scope: any production code in novashell, core or
  zero-core (a case that finds a real defect reports it and
  does not fix it here); the "# a comment" row; finding 7
  style gaps beyond what the six lines show; the "?" natural
  language path and its second history row; signal and
  suspended-command lifecycle (findings 6 and 12); making
  the unit-test stages skippable or path-filtered; running
  the unit tests of zero-gate itself or of crates other than
  core, novashell and nsh-test; nsh-test-gate.sh; zero/
  scripts/doors; the stale unit-test count in README.md;
  new cases beyond the one; devshell; and versions other
  than the close bump under Versions.

- How deep: one case, one pure judge, one runner generalised
  and two stages added, five documentation lines. Not a
  rewrite of the harness or of the gate.

- Stop and ask: if the case fails on main for any reason (the
  contract in item 2 then needs Christian), if novashell or
  nsh-test unit tests fail under env -i with a scratch HOME,
  if a change outside the in-scope list is needed, or if the
  case cannot be made to fail under the two mutations in The
  Solution 2.

- Done means: G1, G2, G10 and G11 below pass, the laptop
  included. A ticked gate with empty evidence does not
  complete.

## Success Criteria
- [x] G1 the pty case and its judge (J1). The case passes on
      main; the judge unit tests pass; the two mutations in
      The Solution 2 each make the case fail naming the
      doubled history rows and the row left started; the
      case name is in case-names.txt and the locked count
      is 326; no production file changed.
      ruling: confirmed on int-384 93b69eb4
      evidence: Box proof on the Cursor cloud VM 2026-12-03: the new pty case repl_one_line_one_history_row_all_executions_closed passes on int-384 and fails on a scratch copy under two mutations. A doubled history save fails with one entered line must be one shell_history row listing the doubled rows. A close skipped for false fails with command_execution rows left open naming false.
      ask: the case proves the record on a real terminal and
      is not satisfied by a mock

- [x] G2 the gate (J2). zero-gate pre-push runs core,
      novashell and nsh-test unit tests; a planted red test
      in novashell fails the gate and is named exactly
      (not glued to another line); the zero-gate unit tests
      pass; the five documentation lines say what the gate
      runs; nothing was relaxed.
      ruling: confirmed on int-384 a4ef656b
      evidence: Box proof on the Cursor cloud VM 2026-12-03: with a planted red novashell test in a scratch copy, zero-gate pre-push printed novashell tests 1 failing naming record::int384_red_probe::int384_probe_is_red with its reproduce command, and core tests printed nothing. Unit tests at the tip are nsh-test 48, novashell 407, zero-gate 12.
      ask: a red unit test in the shell cannot be pushed

- [x] G10 box proof, no commit: env -i, scratch HOME, scratch
      ZERO_STATE_DIR; the case alone, the nsh-test and
      novashell unit tests, the zero-gate unit tests, the
      case under both mutations, a planted red test through
      zero-gate pre-push, clippy and rustfmt not above main.
      No live state.db. No push.
      ruling: confirmed on the box on a4ef656b, no commit
      evidence: Box proof on the Cursor cloud VM, no commit. All checks above hold at a4ef656b. Failures there are VM only and also fail on main: devshell opt-in test needs bwrap overlay, three home cases need a checkout path named 0-core, ctrl-c case, external fd and gitleaks and deadwood strict missing, redirect case. Clippy stops in zero-core on both trees with the same 20 errors; rustfmt is clean on both.
      ask: nothing a user can see changed

- [x] G11 laptop: plain cargo build of zero-gate, nsh-test and
      novashell, the case, the three unit-test suites, the
      zero-gate pre-push stages on the branch showing a pass,
      and the first push after merge going through the new
      gate. Never cargo +toolchain.
      ruling: confirmed on the laptop on a4ef656b
      evidence: Laptop 2026-12-03 on a4ef656b: Block 1 tests-ok with nsh-test 48, novashell 407, zero-gate 12 and core 522 passed; Block 2 repl category 151 of 151 passed with the new case passing and no last-exit-status file under the scratch HOME; Block 3 zero-gate pre-push ended PRE-PUSH-GATE-PASSED in 27 s with the three unit-test stages.
      ask: the laptop agrees

## Job order
Job I files this intent on branch int-384 (hyphen), one
commit, no other file. J1 is G1 (nsh-test only) and J2 is G2
(zero-gate and documents); they touch different files and may
run side by side; if both finish together the later push
rebases onto int-384 and never force-pushes. J10 is G10 on a
box, no commit, after both. G11 is the laptop. Agents push
branch int-384 only. Eric reviews. Christian merges, seals,
ships and runs d.

## Versions
Do not bump any crate on the branch. The close bump, to be
confirmed by Christian at close (running Block 0 approves this
plan), is:
- nsh-test patch 2.3.0 to 2.3.1 (one case and one module, no
  new flag or output; a shipped tool)
- zero-gate minor 0.2.0 to 0.3.0 (two new gate stages; a
  deployed tool)
Unchanged: core 5.9.1, zero-core 1.6.0, novashell 6.2.7 (no
novashell source changes, so cicomplete is given no nsh
decision: it refuses nsh=skip for a crate the intent did not
touch), zero-sandbox 3.1.0, zero-daemon 5.0.2, zero-ade 1.0.3,
db-browse 2.2.0, zero-git 5.3.0, zero-insightd 0.1.2,
friday-chat 2.1.6, zero-doctor 1.1.1. The close command is
cicomplete 384 --bump nsh-test=patch --bump zero-gate=minor,
with the matching registry, README and Cargo.lock rows
(INT-287, INT-292).
