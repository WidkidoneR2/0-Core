---
id: 394
date: 2026-12-11
type: fix
title: "one batch: the welcome banner stops claiming complete and growing, two tests and nsh -c stop leaking into the real repo and into stdout, the terminal record stops inventing exit codes, the observe failure count reads the right table, and small leftovers are closed"
status: planned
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
- [ ] G1 one red commit. The red tests fail for the stated reasons and the
      guard tests pass (job-plan.txt J1 lists both).
      ruling:
      evidence:
      ask: each fix has a test that failed first

- [ ] G2 tests stop leaking (F-0206, F-0209): the map read and its test helper
      scrub GIT_ variables, a GIT_DIR pointing elsewhere changes nothing; the
      zero-doctor test reads the tree it is built from.
      ruling:
      evidence:
      ask: a test cannot touch the repo of the person who runs it

- [ ] G3 banner (F-0207, F-0208): no in-progress intent prints the plain
      statement, no hype phrase is printed, the numbers still are.
      ruling:
      evidence:
      ask: the banner says only what was measured

- [ ] G4 nsh (F-0105, F-0095, F-0064): nsh -c keeps the chain lines off stdout;
      a single-quoted backslash line runs; the completions know gates.
      ruling:
      evidence:
      ask: stdout is the program, and quotes mean what bash means

- [ ] G5 records (F-0141, F-0139): no row without a command, unknown exit is
      NULL; the observe failure count reads command_execution.
      ruling:
      evidence:
      ask: unknown is never turned into a number

- [ ] G6 F-0003: line 1 of intent/mod.rs has no allow; the dead items are gone
      or carry one item-level allow with a reason (trace.rs only).
      ruling:
      evidence:
      ask: nothing in the intent module hides unused code

- [ ] G7 warnings: on cargo 1.88.0 and on cargo 1.100.1, `cargo build
      --locked --workspace --all-targets`, `cargo build --locked --release
      --workspace` and `cargo doc --locked --workspace --no-deps` each print 0
      lines starting with `warning`.
      ruling:
      evidence:
      ask: no warning in dev, release or docs

- [ ] G8 tests: `cargo test -q --locked --no-fail-fast` for core, novashell,
      nsh-test, zero-doctor, zero-sandbox, zero-git, zero-core, zero-insightd,
      friday-chat and db-browse passes on both cargos; the core and novashell
      test binaries also pass under a scratch HOME with no 0-core link, and the
      core and zero-doctor tests also pass with GIT_DIR set to another repo.
      ruling:
      evidence:
      ask: tests prove the tree they were built from

- [ ] G9 ledger and box proof, no commit: Fixes trailers only for findings
      whose test passes; core intent validate and core bug check report nothing
      new; with all ten landed core bug list on the branch reads 202 findings,
      52 open, 145 solved, 5 closed; env -i, scratch HOME and ledger, no live
      state.db; no push except int-394.
      ruling:
      evidence:
      ask: no finding is green without a passing test

- [ ] G10 laptop: plain cargo (never cargo +toolchain): G7 and G8 with the
      warning counts printed; doors 4 of 4; the new nsh-test case passes; and
      `core bug report` shows the ten under FIXED.
      ruling:
      evidence:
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
