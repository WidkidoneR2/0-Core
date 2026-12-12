---
id: 394
date: 2026-12-11
type: fix
title: "one batch: the welcome banner stops claiming complete and growing, two tests and nsh -c stop leaking into the real repo and into stdout, the terminal record stops inventing exit codes, the observe failure count reads the right table, and small leftovers are closed"
status: in-progress
tags: [batch, core, novashell, nsh-test, zero-doctor, findings, banner, unknown-is-not-a-number, flaky-test]
depends_on: [393]
fixes: [F-0206, F-0207, F-0208, F-0209, F-0003, F-0105, F-0141, F-0095, F-0139, F-0064]
format: 3
---

RULINGS (Christian; running Block 0 approves them): R1 the banner says only
what was measured: no in-progress intent is "No intent is in progress", never
"complete"; a streak or a week of commits is the number and nothing else. R2 a
test that runs git scrubs every inherited GIT_ variable first, and so does the
map read it tests. R3 nsh -c keeps everything that is not the program output
off stdout. R4 a terminal record row is written only when a command ran, and an
unknown exit code is stored as unknown (NULL), never 0. R5 F-0003 removes the
module-wide allow in intent/mod.rs; a dead plain helper is deleted; the four
items that are guards or trailer readers in intent/trace.rs are NOT deleted and
NOT wired: they keep one item-level allow with a comment and the commit body
says so, for Christian to decide later. Every earlier ruling stands (clippy is
a later batch; 389 is held for the ship intent). Ids: this intent is 394; four
new findings are filed, F-0206 to F-0209. Checked on origin/main d5aee4ee and
on every ref of origin: no 394 exists.

## Vision
Security first, then truth on the screen. A test that runs git must never be
able to touch the repo of the person running it. The banner must not tell the
user that everything is complete while 34 intents are planned, or that Project
0 is growing fast because a counter passed a number. A non-interactive nsh
keeps its stdout for the program. A record of what ran is written only when
something ran and never turns unknown into 0.

## The Problem
Checked 2026-12-11 on origin/main d5aee4ee (INT-393 complete and shipped: core
5.13.0, nsh 6.5.0, nsh-test 2.4.4). Every claim below was read in the code or
measured on that commit. The ledger reads 198 findings: 58 open, 135 solved, 5
closed.

A. STILL BROKEN (red test first, then the fix). By file.
1. F-0206 (medium, new) core domains/friday/map.rs: the int316 test helper git
   (532) and the production read_commits (238) both inherit the caller GIT_
   variables. The g3 test failed once inside the laptop pre-push hook, where
   git sets GIT_DIR, and passed everywhere else.
2. F-0209 (low, new) zero-doctor src/run.rs test the_quick_scan_is_the_critical
   _tier_and_nothing_else (148) and examples/run.rs (4) read
   /home/christian/0-core/...: on the laptop the test reads the live checkout,
   not the tree under test; on any other machine it fails.
3. F-0003 (low) core domains/intent/mod.rs line 1 allows dead_code for the whole
   intent module. Measured on d5aee4ee with the line removed: 9 dead items
   (mod.rs gate_progress_line, gate_progress_lines, next_id; bug.rs field
   problems; trace.rs parse_fixes, MessageGate, interpret_trailers,
   commit_message_gate; view.rs record_from).
4. F-0105 (low) novashell main.rs run_input (2338, 2347): with nsh -c and 3 or
   more commands the [i/N] lines are printed with println, so stdout carries
   them (measured on the shipped nsh: stdout is "  [1/3] echo a", "a", ...).
   The N commands line already goes through ui_line and is correct.
5. F-0141 (low) novashell main.rs (3796): at every prompt a term_commands row is
   copied from the last shell_history row, also when no command ran (an empty
   Enter copies the last command again), and engine.last_exit().unwrap_or(0)
   stores unknown as 0.
6. F-0095 (low) novashell expand.rs (222, 301, 326): the quote scan skips the
   character after a backslash even inside single quotes, so echo 'x\' waits at
   the continuation prompt, where bash and sh print x\.
7. F-0207 (medium, new) novashell session.rs (289): ShellMode::Milestone prints
   "All intents complete. What grows next?" whenever no intent is in progress
   and a commit exists. 34 intents are planned.
8. F-0208 (low, new) novashell session.rs (268, 464, and the "strong build
   session" line): "Strong streak. Project 0 is growing fast." and "N commits
   this week - Project 0 is growing fast." are chosen by a counter alone.
9. F-0139 (low) novashell commands/mod.rs observe_causality (11351): the failure
   count reads shell_history for commands named failure_log_..., which nothing
   writes, so it is always 0 and the "failure loop" hint cannot fire.
10. F-0064 (low) novashell completion.rs (144): the core intent completions do
   not know the gates subcommand.

B. NOT PICKED, ON PURPOSE (checked stale or needing a ruling): F-0021, F-0062,
F-0053, F-0092, F-0093 (already changed in code; ledger text is old, the job
plan notes them), F-0066, F-0044, F-0144 (need a ruling), F-0178 (does not reproduce).

## The Solution
Each fix is the smallest that makes its red test pass; see job-plan.txt for the
exact test names and exact wordings. Security notes: nothing relaxes a guard, a
policy or a sandbox; removing an inherited GIT_ variable only makes git read
the path it was given; no guard in trace.rs is deleted or wired.

## Limits
- In scope: zero/engine/src/domains/friday/map.rs, intent/mod.rs plus the nine
  dead items named above; zero/tools/zero-doctor (the test path only);
  zero/shell/novashell/src/main.rs, expand.rs, session.rs, commands/mod.rs,
  completion.rs; new tests; nsh-test cases; the records of the ten findings (the
  at line, and still-needs lines only); F-0118 gets a still-needs line; this
  intent.
- Out of scope: wiring any trace.rs guard; clippy sites; term_commands schema
  changes (if exit_code is NOT NULL, stop and report); zero-core, zero-git,
  zero-sandbox, db-browse, friday-chat; the other open findings.
- How deep: make the stated facts true. No redesign. Existing tests are not
  edited except those that pin the banner wording or the stdout chain lines
  (list each in the commit body).
- Stop and ask: if a guard or policy would relax; if an existing test other
  than those named must change; if Cargo.lock moves; if a dead item turns out to
  be used by a caller outside the crate; if term_commands.exit_code cannot hold
  NULL.
- Done means: every gate below passes, the laptop included, with no warning
  from any warning gate. A ticked gate with empty evidence does not complete.

## Success Criteria
- [x] G1 one red commit. The red tests fail for the stated reasons and the
      guard tests pass (job-plan.txt J1 lists both).
      ruling: confirmed on int-394 db0ae2cb, the J1 red commit, and dc520385, the fix-up red commit, with e708adac filing the intent first. Two red commits, not one, recorded at close, not yet ruled by Christian
      evidence: The J1 red commit db0ae2cb fails the red tests for the stated reasons while the guard tests pass, and e708adac files the intent first. At the fix-up red commit dc520385, 3 tests fail as its message states, the core and novashell GIT_DIR helper tests and the F-0095 doubled backslash case, and 6 pass. With the scrub made a no-op on the box, the render_map GIT_DIR test fails. Laptop on 63077ec4, plain cargo 1.100.1 (Arch rust 1:1.100.1-1), the named run printed proof-tests-29-ok and proof-tests-0-failed.
      ask: each fix has a test that failed first

- [x] G2 tests stop leaking (F-0206, F-0209): the map read and its test helper
      scrub GIT_ variables, a GIT_DIR pointing elsewhere changes nothing; the
      zero-doctor test reads the tree it is built from.
      ruling: confirmed on int-394 83c3e6e2 and 8745b14e, red first in db0ae2cb, and the fix-ups 44e22e08, 701ea178, bd67d372, 813b6d48, 0bcac455, 3607c85e, 65e9cd6e and 63077ec4, red first in dc520385
      evidence: Laptop on 63077ec4, plain cargo 1.100.1 (Arch rust 1:1.100.1-1), with GIT_DIR set to a scratch decoy repo, cargo test for core, novashell, nsh-test and zero-doctor printed gitdir-tests-ok, and the decoy HEAD, refs and config before and after matched, gitdir-decoy-unchanged. The named run printed f0206-proof-4-ok and f0210-proof-2-ok. Box result, real pre-push hook from a linked worktree of a scratch clone, its config, refs and HEAD stayed unchanged, where 207e448a and main d5aee4ee changed them. zero-doctor reads the tree it is built from.
      ask: a test cannot touch the repo of the person who runs it

- [x] G3 banner (F-0207, F-0208): no in-progress intent prints the plain
      statement, no hype phrase is printed, the numbers still are.
      ruling: confirmed on int-394 820222b9 and 512e8534, red first in db0ae2cb
      evidence: Laptop on 63077ec4, plain cargo 1.100.1 (Arch rust 1:1.100.1-1), the named run of the int394_ tests printed proof-tests-29-ok and proof-tests-0-failed. Those include the int394_f0207 tests that no in-progress intent is not called complete and the milestone says what was measured, and the int394_f0208 tests that a streak, momentum and thresholds print no praise.
      ask: the banner says only what was measured

- [x] G4 nsh (F-0105, F-0095, F-0064): nsh -c keeps the chain lines off stdout;
      a single-quoted backslash line runs; the completions know gates.
      ruling: confirmed on int-394 a7d500ec, b49cde1c, 17430b0a, 9bf49fac and c736cb07, red first in db0ae2cb, and the fix-up 0bd04a8e, red first in dc520385
      evidence: Laptop on 63077ec4, plain cargo 1.100.1 (Arch rust 1:1.100.1-1), the named run printed proof-tests-29-ok, f0095-proof-6-ok and f0095-doubled-backslash-ok. repl_394_a_single_quoted_backslash_runs passed on the debug nsh, repl-394-1-pass-debug, and on the release nsh, repl-394-1-pass-release.
      ask: stdout is the program, and quotes mean what bash means

- [x] G5 records (F-0141, F-0139): no row without a command, unknown exit is
      NULL; the observe failure count reads command_execution.
      ruling: confirmed on int-394 4544cf1c and d0cdc88e, red first in db0ae2cb
      evidence: Laptop on 63077ec4, plain cargo 1.100.1 (Arch rust 1:1.100.1-1), the named run printed proof-tests-29-ok and proof-tests-0-failed. Those include the int394_f0141 terminal row tests, no row when no command ran and an unknown exit is null, and the int394_f0139 tests that failures are counted from command execution.
      ask: unknown is never turned into a number

- [x] G6 F-0003: line 1 of intent/mod.rs has no allow; the dead items are gone
      or carry one item-level allow with a reason (trace.rs only).
      ruling: confirmed on int-394 5b6bb2e6, red first in db0ae2cb
      evidence: Laptop on 63077ec4, plain cargo 1.100.1 (Arch rust 1:1.100.1-1), the named run printed proof-tests-29-ok and proof-tests-0-failed, which includes int394_f0003. intent/mod.rs has no module-wide dead_code allow on 63077ec4, where d5aee4ee has one, and the four trace.rs guards carry item-level allows.
      ask: nothing in the intent module hides unused code

- [x] G7 warnings: on cargo 1.88.0 and on cargo 1.100.1, `cargo build
      --locked --workspace --all-targets`, `cargo build --locked --release
      --workspace` and `cargo doc --locked --workspace --no-deps` each print 0
      lines starting with `warning`.
      ruling: confirmed on the laptop on 63077ec4 with plain cargo 1.100.1, 0 warning lines on dev, release and doc, and on the box with cargo 1.88.0 and 1.100.1
      evidence: Laptop on 63077ec4, plain cargo 1.100.1 (Arch rust 1:1.100.1-1), the gate printed dev-warnings-0, release-warnings-0 and doc-warnings-0. Box result, cargo 1.88.0 and 1.100.1, the same three builds printed 0 warning lines, all locked.
      ask: no warning in dev, release or docs

- [x] G8 tests: `cargo test -q --locked --no-fail-fast` for core, novashell,
      nsh-test, zero-doctor, zero-sandbox, zero-git, zero-core, zero-insightd,
      friday-chat and db-browse passes on both cargos; the core and novashell
      test binaries also pass under a scratch HOME with no 0-core link, and the
      core and zero-doctor tests also pass with GIT_DIR set to another repo.
      ruling: confirmed on the laptop on 63077ec4 with plain cargo 1.100.1, 0 FAILED, and on the box with cargo 1.88.0 and 1.100.1, with the fix-up 0afece6b restoring the bug check tests
      evidence: Laptop on 63077ec4, plain cargo 1.100.1 (Arch rust 1:1.100.1-1), cargo test -q --locked --workspace --no-fail-fast printed 40 test result: ok lines and 0 FAILED, workspace-tests-ok, and the named run printed 29 ok and 0 FAILED. The GIT_DIR run of core, novashell, nsh-test and zero-doctor printed gitdir-tests-ok. Box result, cargo 1.88.0 and 1.100.1, the ten crates printed 1440 passed and 0 FAILED, and nsh-test with the cat alias to bat had 11 box-only failures, none new against main d5aee4ee.
      ask: tests prove the tree they were built from

- [x] G9 ledger and box proof, no commit: Fixes trailers only for findings
      whose test passes; core intent validate and core bug check report nothing
      new; with all ten landed core bug list on the branch reads 202 findings,
      52 open, 145 solved, 5 closed; env -i, scratch HOME and ledger, no live
      state.db; no push except int-394.
      ruling: confirmed on int-394 8f0c137c and by the box proof, no commit
      evidence: Box proof, no commit. core bug list on the branch reads 203 findings, 52 open, 146 solved, 5 closed, 0 unknown, and core intent validate reads All 77 intents valid. Laptop on 63077ec4, bug-list-ok, needs-fixing-52-ok, fixed-146-ok, new-19-ok, closed-5-ok, eleven-fixed-ok, recount-ok and validate-ok. F-0210 was filed by 44e22e08 and fixed by bd67d372, and each of the eleven findings carries Fixes on its fix commit.
      ask: no finding is green without a passing test

- [x] G10 laptop: plain cargo (never cargo +toolchain): G7 and G8 with the
      warning counts printed; doors 4 of 4; the new nsh-test case passes; and
      `core bug report` shows the ten under FIXED.
      ruling: confirmed on the laptop on 63077ec4 before Block C, and by the ledger checks in this Block C after its commit
      evidence: Laptop on 63077ec4, plain cargo 1.100.1 (Arch rust 1:1.100.1-1), 2026-12-12, all 91 gate steps passed and ended with gate-ok on main, in 146.2s. 0 warnings on dev, release and doc, 40 test result: ok lines and 0 FAILED, 29 named ok, gitdir-tests-ok and gitdir-decoy-unchanged, doors 4 passed 0 failed, and repl_394 passed on debug and on release. core bug report read still needs fixing 52 (high 0, medium 12, low 39, unrated 1), fixed 146, closed without fix 5, new 19 since 2026-12-08.
      ask: the laptop agrees

## Job order
ONE Cursor job on branch int-394 (hyphen), from origin/main d5aee4ee: commit 0
files this intent and the four new finding records; J1 the red commit; J2 map.rs
(F-0206); J3 zero-doctor test path (F-0209); J4 intent module (F-0003); J5
novashell main.rs (F-0105, F-0141); J6 expand.rs (F-0095); J7 session.rs
(F-0207, F-0208); J8 commands/mod.rs (F-0139); J9 completion.rs (F-0064); J10
the nsh-test case; J11 the ledger commit (F-0118 still-needs line); then J12 the
box proof and the push of branch int-394 only. Every commit carries the seal of
this plan; fix commits carry --trailer "Fixes: F-NNNN". Eric reviews. Christian
merges, seals, ships and runs d.

## Versions
Do not bump any crate on the branch. The close bump, confirmed by Christian
when he runs Block 0: core patch 5.13.0 to 5.13.1 (the map read, the dead items);
novashell (nsh) minor 6.5.0 to 6.6.0 (banner wording, nsh -c stdout, quote fix,
record rows, completions); nsh-test patch 2.4.4 to 2.4.5 (new case). zero-doctor
changes a test only: skipped at the close unless Christian asks for 1.2.1.
Unchanged: zero-core, zero-sandbox, zero-git, zero-insightd, friday-chat,
db-browse. The close command is cicomplete 394 --bump core=patch --bump nsh=minor
--bump nsh-test=patch with every other crate skipped.

## Close record
Written at close by Block C, which Christian runs.
Seal. One sealed plan governs INT-394: 0cca668e74ee2d72. Every one of the 27 branch commits carries it as its Seal trailer, so does this record commit, and at close that plan text is kept under refs/notes/seals on each of them, so core intent seals re-checks every one. The release commit carries Release: instead of Seal: and keeps the same note.
Ledger. Every finding in the fixes list carries its Fixes trailer on its own branch commit, so this record commit adds none. F-0210 was filed during the batch by 44e22e08 and fixed in it. The bug list on the branch reads 203 findings, 52 open, 146 solved, 5 closed.
Scope beyond the sealed plan, recorded at close, not yet ruled by Christian: the fix-up scrubs inherited GIT_ variables from every core git call that names its repo, from the zero-core ledger archive read, and from the whole nsh-test process at start.
Versions at close: core patch 5.13.0 to 5.13.1, nsh minor 6.5.0 to 6.6.0, nsh-test patch 2.4.4 to 2.4.5, zero-core patch 1.6.0 to 1.6.1 (its ledger archive read now drops inherited GIT_ variables, ruled by Christian). Skipped: zero-doctor 1.2.0 (test code only). Unchanged: zero-sandbox 3.2.0, zero-git 5.3.1.
