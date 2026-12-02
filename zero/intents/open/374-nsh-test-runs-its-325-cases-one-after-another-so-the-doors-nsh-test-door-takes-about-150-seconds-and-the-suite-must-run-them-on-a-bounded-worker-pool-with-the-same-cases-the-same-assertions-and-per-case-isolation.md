---
id: 374
date: 2026-12-02
type: fix
title: "nsh-test runs its 325 cases one after another so the doors nsh-test door takes about 150 seconds, and the suite must run them on a bounded worker pool with the same cases, the same assertions, and per-case isolation"
status: planned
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
- [ ] G1 red first: tests in nsh-test src/main.rs, and
      nothing else changes. A committed list of the
      325 case names (a source scan, so it does not
      run the suite) matches main. The test that no
      /tmp path is used by more than one named case
      fails on main, because ls_pipe_grep_tmp and
      cat_reads_file both write /tmp/nsh_t1.txt.
      ask: the shared-path test fails on main,
      the name list matches, and nothing else
      changes
      ruling:
      evidence:
- [ ] G2 the fix: the contract above, plus unit tests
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
      ruling:
      evidence:
- [ ] G3 box proof: a scratch nsh whose safety_guard
      check returns None is run through the pool
      (NSH_TEST_JOBS=8).
      dashc_reaches_the_safety_guard fails, and every
      other case that passed on the good binary and
      does not depend on the guard still passes. The
      nsh source is restored. No commit. This is not
      part of doors.
      ask: a broken nsh still fails the
      affected cases on the pool
      ruling:
      evidence:
- [ ] G4 laptop: nsh-test unit tests, doors and d as
      on main. The nsh-test door wall is reported. The
      pass/fail set matches that machine's main run.
      No live state.db repair. rustc on the laptop is
      1.99.1; the box numbers are not a laptop
      guarantee.
      ask: the laptop agrees
      ruling:
      evidence:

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
