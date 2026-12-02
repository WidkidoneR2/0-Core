---
id: 377
date: 2026-12-02
type: fix
title: "nsh re-reads the status of the command it just ran from a cache file that every shell and test shares, so another writer can turn a failure into 0 and a record test fails on some runs, so the engine must keep the status the executor reported"
status: in-progress
tags: [novashell, nsh, tests]
depends_on: []
format: 3
---

## Vision
The status of a command is what the executor reported. No
file, no other shell and no other test can change it. The
test suite for the record passes every run, because the
thing it proves no longer depends on which thread wrote
a file last.

## The Problem
Re-checked 2026-12-02 on origin/main
7908c34bf784901302c4ded80f6155b4bb7abd53 (core 5.7.0,
novashell 6.2.5). Built novashell with rustc 1.88.0 and ran
every test with env -i, a scratch HOME and a scratch
ZERO_STATE_DIR. Nothing under the laptop's home was
touched. All line numbers below are on 7908c34b.

1. After every command nsh writes its status to a file and
   then reads the same file back into the engine. The
   writers are zero/shell/novashell/src/engine.rs line 2602
   (execute_and_record) and main.rs line 2820 (the spine
   branch of run_segment); both write "success" or
   "failure" derived from engine.last_exit(). Then
   friday_daemon_event (main.rs line 4798, called at
   line 3241) reads the file again at line 4811, maps
   "success" to 0 and everything else, including an absent
   file, to 1, and calls engine.set_last_exit with that
   value. The engine status is therefore whatever the file
   says at that moment, not what the executor reported.
   The path is last_exit_status_file(), that is
   $XDG_CACHE_HOME/zero/last-exit-status or
   $HOME/.cache/zero/last-exit-status (zero-core
   paths.rs lines 346 to 358 and 430). It is one file per
   user, shared by every nsh and every test.

2. The test that exposes it is
   record::tests::a_blocked_command_is_closed_once_as_blocked
   (record.rs line 476, assert at line 491). It runs a
   blocked command, which ends with status 1, and asserts
   e.last_exit() is Some(1). Its six siblings in record.rs
   run on parallel threads of the same process and run
   commands that succeed. Each of them writes "success" to
   the file. When one does so between the blocked test's
   write and its read, the blocked test reads "success" and
   gets Some(0): left Some(0), right Some(1). Christian's
   laptop failed it once in doors on 2026-12-02 while the
   same test passed seconds earlier in the shell door.

3. Measured on the box. 400 runs of the record tests only
   failed 53 times (13 percent) on origin/main b737325f
   with two test loops running, and 22 times (5.5 percent)
   on 7908c34b with four. The whole novashell suite failed
   13 times in 1000 runs and 106 times in 3000 with six
   loops at once; in every one of those runs but one the
   failing test was this one (the other is item 5). The
   test alone passes 300 of 300, and with one test thread
   the record tests pass 400 of 400. With a loop that
   rewrites "success" into the file while the test runs,
   the test fails 123 of 300 on main. The failure is the
   shared file, not the test: a file that cannot be written
   (XDG_CACHE_HOME pointing at an unwritable path) makes
   all seven record tests pass.

4. In production the same window exists between two shells
   that fail at the same moment, and between a shell and
   anything else that writes the file. It is microseconds
   wide: 300 runs of nsh -c 'false; echo rc=$?' against a
   loop rewriting "success" as fast as it can all printed
   rc=1 on 7908c34b. This intent does not claim a user saw
   a wrong status. The proven harm is the flaky test and
   the cost it adds to every doors run, and the design
   fault is that the status of a command comes back
   through a file that other writers share.

5. Brief look at the other tests that failed once. In
   1000 whole-suite runs on 7908c34b and 3000 more,
   int373::int373_export_and_unset_take_every_word did not
   fail (it failed once in 400 runs on b737325f) and
   safety_guard::int372::int372_a_config_line_with_an_accent_near_byte_40_does_not_panic
   failed once in 3000. Both hold test_env::lock. With the
   writer loop above, int373_export_and_unset_take_every_word
   passed 300 of 300, so the status file is not their
   cause. They are not part of this intent; they are
   recorded here so nobody reads them as this bug.

Not in this finding: the tests still write the status file
under the real cache directory when they run on a
developer's machine (run_input writes it). That clobbers
the caret of a live shell at the next prompt. The fix
below does not change it; the Limits name it.

## The Solution
In zero/shell/novashell/src/main.rs only, plus tests in
record.rs.

friday_daemon_event no longer reads the status file. It
takes the status from engine.last_exit() with the mapping
both writers already use: a status of 0, or no status,
is 0; any other status is 1. The file stays what it was
meant to be, the prompt's caret channel: written after each
command from the engine status and read by prompt.rs
render_line. The value the engine holds after a command is
unchanged for every command, since the writers derive the
file from that same value one step earlier. No new
function, no new field, no change to engine.rs, prompt.rs
or zero-core.

Tests. Two tests in record.rs, both named int377_. One runs
in a child process of the test binary, started with
env_clear and its own HOME, XDG_CACHE_HOME and
XDG_STATE_HOME, so nothing else writes the file and the
real cache directory is never touched. In the child it
writes "success" into the status file, sets the engine
status to 1, calls friday_daemon_event and asserts the
engine status is still Some(1); it repeats with "failure"
and status 0 (stays Some(0)) and with "success" and status
2 (Some(1), the 0-or-1 channel). The parent asserts the
child exited 0 and printed "1 passed", so a child that ran
nothing fails. The other test is a scan: the body of
friday_daemon_event in main.rs names neither the status
file accessor nor read_to_string and does read
engine.last_exit(). Both fail on 7908c34b every time and
pass with the fix. The child-process pattern is already
used by prompt.rs, intent_tui.rs and core_integration.rs.

## Limits
- In scope: zero/shell/novashell/src/main.rs
  (friday_daemon_event, the status lines only) and the
  tests in zero/shell/novashell/src/record.rs.

- Out of scope: the writers at engine.rs line 2602 and
  main.rs line 2820, prompt.rs and its caret, zero-core
  paths, making tests use a scratch cache directory (a
  follow-up: the tests still overwrite the real caret file
  on a developer machine), the two rare failures in item 5,
  the 0-or-1 flattening of the status (finding 31 is a
  different question), nsh-test, core, and versions other
  than the close bump under Versions.

- How deep: where the engine status comes from after a
  command, and the proof that it cannot change. Not how
  the prompt shows it.

- Stop and ask: if a fix needs a change to engine.rs,
  prompt.rs or zero-core, a change to what $? holds after
  any command, a change to nsh-test, or Cargo.toml beyond
  the close bump.

- Done means: G1 through G4 below pass, the laptop
  included. A ticked gate with empty evidence does not
  complete.

## Success Criteria
- [x] G1 red first: tests only, no production change.
      In zero/shell/novashell/src/record.rs, the two
      tests of The Solution, named
      int377_a_status_file_cannot_change_the_engine_status
      and int377_friday_daemon_event_does_not_read_the_status_file.
      Both fail on main every time, for the reason in item
      1 of The Problem; the child-process test must run its
      child (it asserts "1 passed"). Nothing else changes.
      cargo test -p novashell on the box: 389 passed and
      2 failed before; the failure message names the status
      the engine kept.
      ask: the red tests fail on main for the reason in
      The Problem, and nothing else changes
      ruling: confirmed on int-377 7dc043cc
      evidence: Cursor job on origin/int-377 7dc043cc (parent 4e77bd50): one file, record.rs, 91 insertions and 0 deletions, blob baa3c511, main.rs unchanged; cargo test -p novashell int377 gave 0 passed and 2 failed with the expected messages (record.rs:618 observed last_exit_status_file in its body; child at record.rs:565 engine status Some(1) with success in the status file, left Some(0) right Some(1), parent at :599); the whole suite gave 389 passed and 2 failed, only those two; clippy shows only the zero-core 19 and zero-git 39 warnings of main, none in record.rs; rustfmt has no diff in record.rs; the G3 box run repeated it: the two tests failed 100 of 100 runs on 7dc043cc
- [x] G2 the fix: friday_daemon_event takes the status from
      engine.last_exit(), same mapping, one hunk in
      main.rs. Both G1 tests go green. cargo test -p
      novashell passes 391. The record tests pass 400 of
      400 runs and the whole suite 400 of 400 on the box,
      against 22 of 400 failures for the record tests on
      the same box before. clippy warnings for novashell
      not above main (none for the crate itself), rustfmt
      hunks in main.rs and record.rs none, as on main.
      ask: the engine status after a command cannot be
      changed by the status file
      ruling: confirmed on int-377 c9cbacfa
      evidence: Cursor job on origin/int-377 c9cbacfa (parent 7dc043cc): one file, main.rs, 6 insertions and 11 deletions, blob 676c2532, record.rs unchanged; the two int377 tests passed; cargo test -p novashell gave 391 passed and 0 failed; record:: gave 20 of 20 clean runs of 9 passed in the Cursor run and 400 of 400 clean runs in the G3 box run with four loops rewriting the status file (33 failures in 400 on main with the same loops); on the box before the jobs, the same two diffs on 7908c34b gave 400 of 400 clean whole-suite runs against 13 failures in 1000 on main, all the one record test; clippy shows only the zero-core 19 and zero-git 39 warnings, none in main.rs; rustfmt has no diff in main.rs or record.rs
- [x] G3 box proof: with env -i, a scratch HOME and a
      scratch ZERO_STATE_DIR, never a live one. The two
      G1 tests fail on main and pass on the branch, 100
      runs each. nsh -c 'false; echo rc=$?', 'true; echo
      rc=$?' and 'sh -c "exit 3"; echo rc=$?' print the
      same on main and the branch, with and without a loop
      rewriting "success" into the file. nsh-test on the
      box gives the same result list on main and the
      branch. No commit.
      ask: nothing a user can see changed
      ruling: confirmed on the box on c9cbacfa, no commit
      evidence: box proof, no commit: fresh clone of origin/int-377 c9cbacfa with main.rs blob 676c2532 and record.rs blob baa3c511 as expected, env -i and scratch HOME, state and cache dirs; the two int377 tests passed 100 of 100 runs on the branch and failed 100 of 100 on the G1 tree 7dc043cc; nsh -c with false, true and sh -c exit 3, 100 runs each with and without a loop rewriting the status file, gave rc 1, 0 and 3 on both main and the branch, no difference; nsh-test gave 299 of 325 on both with the same 26 box-setup failures row for row; core intent validate on the branch: All 77 intents valid; cargo test -p novashell gave 391 passed 0 failed on the branch and 389 passed 0 failed on main
- [x] G4 laptop: cargo test -p novashell -p nsh-test (the
      shell door), doors run three times, d. The flaky
      record test passes every time; d shows the same
      report; the prompt caret still turns red after a
      failed command and back after a success. No live
      state.db repair.
      ask: the laptop agrees
      ruling: confirmed on the laptop on c9cbacfa
      evidence: laptop on c9cbacfa: cargo test -p novashell -p nsh-test gave 391 passed 0 failed and 21 passed 0 failed; doors run three times gave 4 passed 0 failed each time (core, shell, nsh-test, validate); d gave HEALTHY 100 percent 27 of 27 with All 77 intents valid, same report as before; nsh -c printed rc=1 for false, rc=0 for true and rc=3 for sh -c exit 3; in the branch shell the prompt showed the red status marker 1 after false and cleared after true; the flaky record test did not fail in any laptop run; no live state.db repair

## Job order
Jobs run on branch int-377 only. Agents never push to
main. Job I files this intent and nothing else. Then G1
(tests, no production change), then G2, one commit each.
G3 is a proof with no commit. G4 is the laptop.

## Versions
- nsh patch (6.2.5 to 6.2.6), to be confirmed by
  Christian at close. A status that can no longer be
  changed from outside is a fix with no new command and no
  changed output. The package is novashell; cicomplete
  takes it as nsh. The registry row in
  zero/registry/tools.toml and Cargo.lock move with
  Cargo.toml (INT-287, INT-292).

- Everything else: none. core stays 5.7.0, zero-doctor
  1.1.1 and nsh-test 2.2.9.
