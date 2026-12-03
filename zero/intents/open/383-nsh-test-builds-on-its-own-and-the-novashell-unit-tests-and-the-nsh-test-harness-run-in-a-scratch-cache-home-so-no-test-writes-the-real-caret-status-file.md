---
id: 383
date: 2026-12-03
type: fix
title: "nsh-test builds on its own, and the novashell unit tests and the nsh-test harness run in a scratch cache home so no test writes the real caret status file"
status: in-progress
tags: [nsh-test, novashell, tests, hermetic]
depends_on: []
format: 3
---

## Vision
No test writes state that a live shell reads. The prompt
colours its caret from one file in the user's cache
directory, and today every test that runs a command writes
that same file. After this intent each test process owns a
scratch cache directory from its first line, so running the
suite cannot change the caret of a shell the user has open,
and two tests cannot disagree about one file. nsh-test also
builds when it is asked for by itself.

## The Problem
Re-checked 2026-12-03 on origin/main
cc1e87833e5fb3f32f92fa0e8818c70dd78a9c99 (core 5.9.1,
zero-core 1.6.0, novashell 6.2.7, nsh-test 2.2.9). This is
the repair that follows INT-382: findings 63, 21 and the
test-hygiene half of 22. Every measurement ran on a box with
env -i, a scratch HOME under /tmp and a scratch
ZERO_STATE_DIR; the real cache and state.db were never
touched. Line numbers are on cc1e8783. Old intent text and
the wording of the findings were not trusted; each claim
below was re-run.

1. The file. zero/tools/zero-core/src/paths.rs 430:
   last_exit_status_file() is zero_cache_dir() joined with
   last-exit-status, and zero_cache_dir() (356) is
   xdg_cache_home() (346) joined with zero. xdg_cache_home
   is the XDG_CACHE_HOME variable when it is set and not
   empty, and HOME/.cache otherwise. ZERO_STATE_DIR and
   ZERO_STATE_DB do not move it. Two writers: engine.rs 2602
   (execute_and_record) and main.rs 2820 (the spine path),
   each writing the word success or failure after every
   command. One reader: prompt.rs 390 (render_line), which
   colours the caret from it. INT-377 already stopped the
   engine reading it back (finding 50-rec); the writers are
   unchanged, and that is finding 63.

2. The novashell unit tests write it. engine.rs 165
   Engine::new does nothing about the cache home. The seven
   engine() helpers (engine.rs 2850 and 2954, main.rs 5523,
   5675, 5942 and 6176, record.rs 275) build an engine on an
   in-memory database and leave XDG_CACHE_HOME and HOME to
   whoever ran cargo test. zero/shell/novashell/src/
   test_env.rs only serializes writes to environment
   variables; it moves nothing. Measured: each of the 405
   unit tests was run on its own with an empty scratch HOME
   and XDG_CACHE_HOME unset. 13 of them leave
   HOME/.cache/zero/last-exit-status behind: in main.rs
   int365_pipeline_guard_tests (1), int366_brace_group_tests
   (2), int373 (3) and int373_contract (3), and in record.rs
   tests (4: a_blocked_command_is_closed_once_as_blocked,
   a_line_that_leaves_closes_as_exit_and_a_failed_exec_as_
   error, every_opened_row_is_closed_once_and_none_is_left_
   started, the_row_keeps_the_status_the_executor_reported).
   Run by a person, each of these overwrites the file the
   open shells on that machine read for their caret. Run in
   parallel, they overwrite it for each other. The one test
   that is already honest, record.rs 547
   int377_a_status_file_cannot_change_the_engine_status,
   runs a child process with its own HOME and cache.

3. The nsh-test harness writes it. Every shell the suite
   starts writes the file, because the shell does. The
   spawn sites set ZERO_STATE_DB or ZERO_STATE_DIR and
   nothing for the cache: fsh_command (main.rs 348),
   run_fsh_status (564), the missing-operand case (3819),
   the f0096 case (4950), the pty runner (repl.rs 933), the
   session command (repl.rs 593), and the two identity asks
   in main (7802 and 8102). The two cases named in finding
   63 are instances. The TERM case dashc_signalled_child_is_
   not_a_success (3807) runs nsh -c with sh -c kill -TERM;
   measured: exit 143, and the file reads failure. The
   Ctrl-C case
   repl_277_g5_ctrl_c_ends_the_foreground_child_
   not_the_shell (4697) passes ZERO_STATE_DIR only and
   ends by running echo, so its last write is whatever
   that echo reported. Measured on the box: a full
   nsh-test run with a scratch HOME and no XDG_CACHE_HOME
   leaves HOME/.cache/zero/last-exit-status. Up to eight
   workers share it, so the cases race on it. The suite
   has 325 cases; the ones that start a shell are not
   isolated from the cache. (One case, repl_251, already
   redirects XDG_CACHE_HOME for itself, which shows the
   need was known and was solved one case at a time.)

4. nsh-test does not build on its own (finding 21).
   zero/shell/nsh-test/Cargo.toml line 9 depends on zero-core
   with no features. main.rs 3616 and 3618 call
   zero_core::registry, which lib.rs 22 compiles only with
   the registry feature (zero-core Cargo.toml 20). novashell
   asks for that feature (its Cargo.toml 22), so cargo build
   -p novashell -p nsh-test works, because cargo unifies the
   features, and cargo build -p nsh-test alone fails with
   E0433 twice. Measured on cc1e8783 with rustc 1.88.0.
   Anything that builds or tests nsh-test by itself, which
   the red tests of this intent must, is blocked by it.

5. Not done here, on purpose. Finding 22 has two halves:
   a pty case that asserts one line gives one history row
   and one closed record, and a gate stage that runs the
   novashell unit tests (zero-gate runs cargo test -p core
   only, zero-gate main.rs 193). Both add new coverage; this
   intent removes a defect. Adding the novashell unit tests
   to a gate before they are hermetic would make the gate
   write the real file on every push, so they follow this
   intent as their own, and nothing here blocks them.

## The Solution
1. Finding 21. nsh-test Cargo.toml asks zero-core for the
   registry feature, so cargo build -p nsh-test and cargo
   test -p nsh-test work alone. Cargo.lock is unchanged
   (cargo build --locked passes).
2. Finding 63, unit tests. test_env.rs gains
   scratch_cache_home(): once per process, it sets
   XDG_CACHE_HOME to nsh-unit-cache-PID under the temp
   directory. Engine::new calls it behind cfg(test), so
   every engine a test builds, from any of the seven
   helpers or a future one, is already in the scratch cache.
   That line is compiled out of every non-test build:
   production code does not change. The int377 child case
   builds an engine before it names the file, so the file it
   names is the file that is written.
3. Finding 63, nsh-test. main in nsh-test sets
   XDG_CACHE_HOME once, for the whole process, to the cache
   directory inside the run directory (case_db_dir), after
   the --version and --help answers and before the first
   shell is started. Every child inherits it, including a
   spawn site added later. A case that passes its own cache
   home still wins, because per-case environment is applied
   after. The directory goes with the run directory at the
   end of main.
4. Nothing relaxes. No production function, path, mode or
   check changes, and the prompt and the two writers still
   use last_exit_status_file(). The tests only stop sharing
   it. Whether the caret should be a file at all is the
   question paths.rs 421 already records and this intent
   does not answer.

Tests are named int383_, 5 in all, all added in J1 (tests
only, no production change). Of the 5, 2 pass on main and
guard what must not change (a failed command still writes
failure to the caret file, and each nsh-test spawn helper
still gives each shell its own state database), and 3 fail
for the reason in The Problem: one unit test and two source
scans of nsh-test main. They use an in-memory database or a
source scan; none touches a real home, a real cache or a
live state.db. cargo test of nsh-test by itself does not
build on main, so J1 runs cargo test -p novashell -p nsh-test
-- int383. Every gate on the laptop uses plain cargo (the
laptop has no rustup; never cargo +toolchain). A box without
pkg-config may need OPENSSL_DIR=/usr,
OPENSSL_LIB_DIR=/usr/lib/x86_64-linux-gnu and
OPENSSL_INCLUDE_DIR=/usr/include; the laptop already builds
the repo and does not need that hint.

## Limits
- In scope: zero/shell/nsh-test/Cargo.toml,
  zero/shell/nsh-test/src/main.rs,
  zero/shell/novashell/src/test_env.rs,
  zero/shell/novashell/src/engine.rs (one cfg(test) call in
  Engine::new),
  zero/shell/novashell/src/record.rs (two new tests and the
  int377 child), and Cargo.lock only if cargo changes it
  (it must not).

- Out of scope: finding 22 in both halves (the pty case for
  one line, one history row and one closed record, and a
  gate stage for the novashell unit tests); changing where
  the caret file lives, who writes it, or turning it into a
  variable; any production code in novashell or zero-core;
  where nsh-test stores its own results; banner findings 15,
  16 and 17; any later finding in the approved repair order;
  zero-doctor; zero-gate; and versions other than the close
  bump under Versions.

- How deep: the writers of the real caret file in tests, and
  the proof that they cannot come back. Not a rewrite of
  test_env.rs, the harness or the engine helpers.

- Stop and ask: if a fix needs a production change, a new
  crate feature other than registry on nsh-test, a change
  to zero-core, or if a red test cannot be made to fail for
  the reason in The Problem.

- Done means: G1 through G11 below pass, the laptop
  included. A ticked gate with empty evidence does not
  complete.

## Success Criteria
- [x] G1 red first: tests only, no production change, 5
      tests named int383_ in novashell and nsh-test. cargo
      test -p novashell -p nsh-test with the int383 filter:
      2 passed, 3 failed, each failure for the reason in
      The Problem. cargo test -p nsh-test alone does not
      build on main (E0433).
      ruling: confirmed on int-383 db9b94c3, guard test race fixed in 489494ba
      evidence: J1 db9b94c3 adds the 5 int383 tests and changes no production code. Replayed on the box at J1: 2 passed and 3 failed, the 3 that need J2 to J4 to pass. J5 489494ba later fixed a race in one guard test that the J10 box repeat found, by running it in a child process.
      ask: the red tests fail on main for the reason in The
      Problem, and no production function was changed

- [x] G2 nsh-test builds on its own (finding 21). cargo
      build --locked -p nsh-test passes, cargo test
      --locked -p nsh-test -- int383 builds and runs alone
      (1 passed, 2 failed until G4), and Cargo.lock is
      unchanged.
      ruling: confirmed on int-383 a79cf925
      evidence: J2 a79cf925 adds the registry feature to the nsh-test dependency on zero-core. On the laptop cargo build --locked -p nsh-test alone finishes with no error, and Cargo.lock is unchanged.
      ask: nsh-test builds by itself and no lock file moved

- [x] G3 the novashell unit tests leave the real cache
      alone. cargo test -p novashell -- int383: 2 passed, 0
      failed. The crate suite is 407 passed, 0 failed.
      Each unit test run on its own with an empty scratch
      HOME leaves no last-exit-status under HOME.
      ruling: confirmed on int-383 72ea43bd
      evidence: J3 72ea43bd gives the novashell unit tests one scratch cache home. On the laptop the novashell crate ran 407 passed and 0 failed, and a seeded marker file in the cache home kept its text with no other file written.
      ask: the 13 writers now write below the scratch cache,
      and the int377 child case still passes

- [x] G4 the nsh-test harness leaves the real cache alone.
      cargo test -p nsh-test: 24 passed, 0 failed (3 of
      them int383_). A full nsh-test run under env -i with a
      scratch HOME leaves no last-exit-status under HOME,
      and a marker file seeded in an ambient XDG_CACHE_HOME
      keeps its text.
      ruling: confirmed on int-383 9a06de62
      evidence: J4 9a06de62 gives the nsh-test harness a scratch cache home. On the laptop the nsh-test crate ran 24 passed and 0 failed, and after a whole nsh-test run the seeded marker kept its text with no other file written and no last-exit-status under the scratch HOME.
      ask: no shell the suite starts can reach the ambient
      cache, and the suite results do not change

- [x] G10 box proof, no commit: with env -i, a scratch HOME
      and a scratch ZERO_STATE_DIR, repeat the int383 tests,
      the novashell and nsh-test suites, a seeded marker
      file that must keep its text through a full novashell
      unit run and a full nsh-test run, nsh-test results
      compared with main, clippy and rustfmt not above
      main. No live state.db. No push.
      ruling: confirmed on the box on 489494ba, no commit
      evidence: box proof on 489494ba with no commit: the 5 int383 tests passed in 20 of 20 repeats, the full novashell run passed 407 and 0 failed in 40 of 40 runs, nsh-test crate 24 and 0, and both marker proofs held while the same runs on main overwrite the marker.
      ask: nothing a user can see changed except the lines
      named under The Solution

- [x] G11 laptop: plain cargo build of nsh-test alone, test
      of the int383 filter and of the novashell and nsh-test
      suites, a marker probe in a scratch cache, ship of
      nsh-test after the close bump, and d. Never cargo
      +toolchain.
      ruling: confirmed on the laptop on 489494ba
      evidence: laptop on 489494ba with cargo 1.99.1: tests-ok for Block 1, UNIT-MARKER-KEPT-OK and NSH-TEST-MARKER-KEPT-OK for Block 2, and d 27 of 27 healthy. The full nsh-test run passed 316 of 325 and main failed the same 9 cases in the same scratch setup, so none come from this change.
      ask: the laptop agrees

## Job order
Job I files this intent on branch int-383 (hyphen), one
commit, no other file. J1 is G1: the 5 red tests, one
commit, no production change. J2 is G2 (the nsh-test
feature). J3 is G3 (novashell unit tests). J4 is G4 (the
nsh-test harness). J2, J3 and J4 touch different files and
may run side by side after J1; if two finish together, the
later push rebases onto int-383 and never force-pushes.
J10 is G10 on a box, no commit. G11 is the laptop. Agents
push branch int-383 only. Eric reviews. Christian merges,
seals, ships and runs d.

## Versions
Do not bump any crate on the branch. The close bump, to be
confirmed by Christian at close (running Block 0 approves
this plan), is:
- nsh-test patch 2.2.9 to 2.2.10 (the harness changes how it
  starts every shell, and it is a shipped tool)
Unchanged: core 5.9.1, zero-core 1.6.0, novashell 6.2.7
(the only change is cfg(test) code, so the shipped binary
is the same bytes), zero-sandbox 3.1.0, zero-daemon 5.0.2,
zero-ade 1.0.3, db-browse 2.2.0, zero-git 5.3.0,
zero-insightd 0.1.2, friday-chat 2.1.6, zero-gate 0.2.0,
zero-doctor 1.1.1. The close command is cicomplete 383
--bump nsh-test=patch --bump nsh=skip (the ledger tool
name of novashell is nsh, and cicomplete asks for a
decision on it because its source changed), with the
matching registry, README and Cargo.lock rows (INT-287,
INT-292).
