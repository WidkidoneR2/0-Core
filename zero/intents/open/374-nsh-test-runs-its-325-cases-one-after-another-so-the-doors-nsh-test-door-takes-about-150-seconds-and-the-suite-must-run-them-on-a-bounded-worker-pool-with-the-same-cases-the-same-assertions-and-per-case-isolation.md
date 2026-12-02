---
id: 374
date: 2026-12-02
type: fix
title: "nsh-test runs its 325 cases one after another so the doors nsh-test door takes about 150 seconds, and the suite must run them on a bounded worker pool with the same cases, the same assertions, and per-case isolation"
status: in-progress
tags: [nsh-test, novashell]
depends_on: []
format: 3
---

## Vision
nsh-test runs every case it already has, with every
assertion it already has, and the doors nsh-test door
is no longer a 150 second tax. A bounded worker pool
does the work. Isolation stays per case. The serial
path remains when someone asks for it.

## The Problem
Measured 2026-12-02 on a box clone of origin/main
16be9ec9367b805e23116d31c89edb885bd9155b (novashell
6.2.5, nsh-test 2.2.8), debug build with rustc 1.88.0,
scratch HOME, laptop state not touched. The live
state.db was not opened. On the laptop, the doors
nsh-test door was about 150 seconds (152.0 s Block T,
146.8 s G4b, 149.2 s G4c, 149.7 s in INT-373). On the
box the same serial harness was 164.361 s, 298 of 325
passed, 27 failed, all 27 setup (missing tools or the
scratch cwd), not a shell defect.

The time is not nsh -c startup (about 10 ms median, so
325 cheap -c cases would be about 3 seconds) and not
the doors cargo build (incremental, a few seconds when
the binary is current). It is serial execution of
about 150 pty sessions at about 0.8 s each: the repl
category alone was 127.66 s (78 percent). Leak cases
added 15.19 s, hermes_eval_tests_pass 6.2 s, and three
background-job cases with a literal sleep 2 about 8.3
s together. all_tests() ran each case as it built the
result list, so the suite was always one worker. Two
cases both wrote /tmp/nsh_t1.txt. The two INT-257
devshell cases name a session by the clock down to the
second under one HOME, so they collide if they start
together.

A prototype on that clone was accepted by Eric on
2026-12-02: working-tree blob 9018d150, same 325
names, same 27 failures, NSH_TEST_JOBS=1 at 159.402 s,
NSH_TEST_JOBS=8 at 19.758 s and 21.003 s. A broken nsh
still failed dashc_reaches_the_safety_guard and ten
related guard cases (287 of 325). That prototype is
the starting point for the fix, not a filed change.

## The Solution
In nsh-test only, in src/main.rs. Cases are registered
first, then run on a pool of workers. When
NSH_TEST_JOBS is unset, the pool size is the machine's
parallelism, at most eight. NSH_TEST_JOBS=1 is the old
serial order. Result order in the log stays the
registration order. Each case still gets its own
ZERO_STATE_DB (the pid directory plus an atomic
counter). The fixture tree is built once. The one /tmp
path used by two cases is split so cat_reads_file uses
a name of its own; the assertion is unchanged. The two
INT-257 devshell cases share a wait group and never
run at the same time. No case is dropped. No assertion
is weakened. nsh is not changed.

Unit tests in that same file, run by the existing
shell door (cargo test -p novashell -p nsh-test), lock
the 325 case names against a committed list and fail
if a /tmp path is used by more than one named case. A
small pool test records a Failed outcome when a
synthetic case returns Err. None of those tests spawn
the 325-case binary or a second nsh. The nsh-test door
still runs the 325-case binary once, now on the pool.
It must not run that binary a second time, and it must
not rebuild a broken nsh. The full guard-revert
mutation (a scratch nsh whose check returns None, then
the suite) is a G3 proof only. On the box that proof
took 43.545 s because failing REPL cases wait for a
prompt that never arrives; it cannot ride in doors
without adding that time.

doors and pre-push need no script change to get the
speedup: the nsh-test binary parallels by default.

## Limits
- In scope: nsh-test src/main.rs (the harness only:
  case registration, the worker pool, NSH_TEST_JOBS,
  per-case state.db paths, the fixture OnceLock, the
  unique /tmp name, the devshell wait group) and the
  unit tests in that file.

- Out of scope: finding 21 (nsh-test does not build
  alone); finding 22 (new pty cases); any nsh behavior
  change; the banner; Cargo.toml, tools.toml and
  Cargo.lock versions except the close bump named
  under Versions.

- How deep: how the harness schedules cases and
  isolates their files. Not nsh, not doors itself, not
  a second run of the 325-case binary.

- Stop and ask: if a case would be dropped, an
  assertion weakened, nsh would change, finding 21 or
  finding 22 would be taken on, or doors would gain a
  second 325-case run or a broken-nsh rebuild.

- Done means: G1 through G4 below pass, the laptop
  included. A ticked gate with empty evidence does not
  complete.

## Success Criteria
- [x] G1 red first: tests in nsh-test src/main.rs, and
      nothing else changes. A committed list of the
      325 case names (a source scan, so it does not
      run the suite) matches main. The test that no
      /tmp path is used by more than one named case
      fails on main, because ls_pipe_grep_tmp and
      cat_reads_file both write /tmp/nsh_t1.txt.
      ask: the shared-path test fails on main,
      the name list matches, and nothing else
      changes
      ruling: confirmed on int-374 3edbc396
      evidence: 3edbc396 adds 325 lines in case-names.txt and 317 lines to nsh-test main.rs and removes none, no production change; blobs main.rs 2fcb46ac and case-names.txt c7531ec6; the two new tests read the source and do not run the suite; on the box with 1.88.0 the name list test passes with 325 names and int374_tmp_paths_are_not_shared_across_cases fails with the message /tmp/nsh_t1.txt is used by more than one case: ls_pipe_grep_tmp, cat_reads_file; a scratch edit that dropped the tilde_basic registration made the name list test fail with registered 324 cases, committed list has 325; novashell 389 passed, nsh-test 7 passed 1 failed
- [x] G2 the fix: the contract above, plus unit tests
      that need the new helpers: NSH_TEST_JOBS=1 is
      serial, an unset value is at most eight, a
      synthetic Failed case stays Failed on the pool,
      and the two INT-257 devshell cases share a wait
      group. The 325 names and the pass/fail set on a
      given machine match main on that machine. clippy
      and rustfmt equal to main; new lines ASCII
      except existing strings moved unchanged.
      ask: the pool is in, the case set and
      assertions are unchanged, and nothing
      else moved
      ruling: confirmed on int-374 06e19078, with the follow-up 46485830
      evidence: 06e19078 changes only nsh-test main.rs, 530 added 116 removed, blob 78effc8b: NSH_TEST_JOBS sets the workers, default at most eight, the two INT-257 devshell cases share a wait group applied by name, the fixture home is built once, cat_reads_file uses /tmp/nsh_t1_cat.txt, and a panic in a case becomes a Failed result because the first prototype let a panic kill a worker and Eric fixed that before the commit; 13 new unit tests; case-names.txt unchanged, so the 325 names and their order equal main; 46485830 changes only main.rs, 111 added 111 removed and 4 and 4 with whitespace ignored, blob 599a9d74: it clears three clippy warnings G2 added (a manual clamp, a helper only tests use, an uninlined format) and the rustfmt hunks, so clippy shows 202 nsh-test warnings as on main and rustfmt check shows 0 hunks; cargo test -p novashell -p nsh-test gives novashell 389 passed and nsh-test 21 passed 0 failed on the box, on Cursor and on the laptop; box full run with TERM xterm-256color: 298 of 325 passed, the same 27 setup failures as serial, serial about 160s, eight workers about 20 to 23s; one of six eight-worker runs on the final code saw repl_277_g5_ctrl_c_ends_the_foreground_child_not_the_shell time out at 20s and it passed in the other five, so it goes on the findings list as a timing sensitivity and is not a gate change
- [x] G3 box proof: a scratch nsh whose safety_guard
      check returns None is run through the pool
      (NSH_TEST_JOBS=8).
      dashc_reaches_the_safety_guard fails, and every
      other case that passed on the good binary and
      does not depend on the guard still passes. The
      nsh source is restored. No commit. This is not
      part of doors.
      ask: a broken nsh still fails the
      affected cases on the pool
      ruling: confirmed on the box on 06e19078, no commit
      evidence: with safety_guard check forced to return None in a scratch copy, the pool at eight workers passed 287 of 325 against 298 of 325 for the good nsh; exactly 11 cases flipped from pass to fail and nothing else: dashc_guard_sees_every_command_in_a_brace_group, dashc_guard_sees_every_stage_of_a_pipeline, dashc_guard_sees_inside_groups_and_loops, dashc_never_reaches_sudo, dashc_reaches_the_safety_guard, repl_195_bare_command_word_still_reaches_the_safety_guard, repl_195_quoted_command_word_reaches_the_safety_guard, repl_196_a_declined_construct_is_still_guarded, repl_197_alias_expansion_reaches_the_safety_guard, repl_197_an_alias_expanding_to_a_gated_command_is_gated, repl_segment_after_and_reaches_the_guard; so the pool leaks no state between cases and the suite keeps its sensitivity; the mutation was in a scratch copy and the tree stayed clean; notes in /workspace/0-core-notes/int374/g3 on the box
- [x] G4 laptop: nsh-test unit tests, doors and d as
      on main. The nsh-test door wall is reported. The
      pass/fail set matches that machine's main run.
      No live state.db repair. rustc on the laptop is
      1.99.1; the box numbers are not a laptop
      guarantee.
      ask: the laptop agrees
      ruling: confirmed on the laptop on 46485830
      evidence: on the laptop at 46485830 with HEAD checked against origin: cargo test -p novashell -p nsh-test gave novashell 389 passed and nsh-test 21 passed 0 failed; doors passed 4 of 4 with the nsh-test door at 28.0s, 30.8s on the earlier run at 06e19078, against about 150s before this intent; d showed HEALTHY 100 percent 27 of 27 with the ledger valid and the tree clean; the doors nsh-test door passing is the laptop pass/fail comparison; no live state.db repair

## Job order
Jobs run on branch int-374 only. Agents never push to
main. Job I files this intent and nothing else. Then
G1 (tests, no production change). Then G2 (the fix,
one commit). G3 is a proof with no commit. G4 is the
laptop.

## Versions
- nsh-test patch (2.2.8 to 2.2.9). The change is a fix
  to the existing harness: the same 325 cases, the
  same assertions, NSH_TEST_JOBS=1 the old serial
  path. The env var is a control for that fix. The
  registry row in zero/registry/tools.toml and
  Cargo.lock move with Cargo.toml (INT-287, INT-292).
  (Minor 2.3.0 is the alternative if NSH_TEST_JOBS is
  read as a new feature; Christian decides.)

- Everything else: none. novashell stays 6.2.5; this
  intent does not change it.
