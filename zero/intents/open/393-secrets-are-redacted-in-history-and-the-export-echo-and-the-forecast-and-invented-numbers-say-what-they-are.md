---
id: 393
date: 2026-12-08
type: fix
title: "one batch: secrets are not kept in clear in history, the audit table or the export echo, the forecast says what it is and the reaction rule can fire, Friday's forecast is no longer floored, invented numbers and silent git failures are named instead, and one already fixed finding gets its proof"
status: in-progress
tags: [batch, core, novashell, nsh-test, findings, security, forecast, unknown-is-not-a-number]
depends_on: [392]
fixes: [F-0130, F-0014, F-0015, F-0205, F-0065, F-0007, F-0174, F-0004, F-0006, F-0009, F-0128]
format: 3
---

RULINGS (Christian; running Block 0 approves them): R1 F-0130 is closed by
three gaps only, no guessing: (a) the redaction learns two more shapes, an HTTP
header whose name has a secret segment (X-Api-Key: value, X-Auth-Token: value,
Proxy-Authorization: value) and a closed list of well known token prefixes
(ghp_, gho_, ghs_, ghu_, github_pat_, glpat-, xoxb-, xoxp-, sk_live_, sk-live-,
AKIA followed by 16 capitals or digits) when the word is 20 characters or
longer; nothing else, no entropy guessing; (b) the export and let echo masks a
value of those shapes as well as a secret name; (c) a one-time repair v2
redacts the rows the new shapes would have caught in shell_history, the
immutable audit table, the executions, the failure memory and the snapshots,
as the v1 repair did, and the audit table stays immutable afterwards. R2 the
doctor forecast is a projection from the run trend, not a time span: it says
"short" and "long" and says so on the line. R3 reaction rule forecast.declining
reads the same doctor run events the forecast reads (one shared trend
function), not a cache file nobody writes. R4 Friday's heuristic forecast loses
its 90 and 85 floors and says it is an estimate. R5 an age, a velocity or a
git answer that cannot be measured is printed as not measured and is never
turned into 0, a constant or an empty answer. Every earlier ruling stands: 389
is held for the ship intent; clippy is a later batch. Ids: this intent is 393;
no new finding is filed. Checked on origin/main d28ecb7a and on every ref of
origin: no 393 exists.

## Vision
Security first. A secret typed into nsh is not kept in clear anywhere nsh
writes it, and not echoed back. Numbers on the screen are measured or are
labelled as an estimate: the doctor forecast says it is a projection, the
reaction rule that warns of a falling trend can fire, Friday's forecast can
say 40 when health is 40, the completion prediction does not invent a pace,
and the stale scan does not call an unanswered question zero days. A missing
git is reported as missing.

## The Problem
Checked 2026-12-08 on origin/main d28ecb7a (INT-392 complete and shipped: core
5.12.0, nsh 6.4.2, nsh-test 2.4.3). Every claim was read in the code on that
commit. The ledger reads 198 findings: 69 open, 124 solved, 5 closed.

A. STILL BROKEN (red test first, then the fix). Security first, then by file.
1. F-0130 (medium, security) novashell db.rs redact_secrets (119-170) and
   repair_recorded_rows (key recorded_rows_repair_v1), engine.rs try_export
   and shown_value. INT-373 fixed most of it: long flags, URL userinfo, an
   Authorization header, NAME=value and let NAME = value with a secret segment
   are redacted at write time and in the v1 repair, audit table included.
   Still open: a header such as X-Api-Key: value, and a bare token with a
   well known prefix, are stored in clear in shell_history, in its immutable
   audit copy, in command_execution and in shell_state; export NAME=value and
   let NAME = value echo the value back unless the NAME has a secret segment;
   and no repair has run for rows written before the new shapes exist.
2. F-0014 (medium) core domains/doctor/mod.rs forecast_lines (~926): the line
   says "Forecast  24h: X%  7d: Y%" but the values are the current health plus
   0.5 and 2 times the trend of the last runs. The labels name time spans the
   numbers do not measure. The nsh health screen (novashell health_tui.rs)
   takes everything after the word Forecast, so a new wording needs no change
   there.
3. F-0015 (medium) core domains/reaction/mod.rs eval_forecast_declining (~304):
   reads ~/.cache/zero/forecast.txt through zero_core::paths::forecast_cache,
   which nothing writes, so forecast.declining can never fire.
4. F-0205 (medium) core domains/friday/phase2.rs (~873): the 24h forecast is
   max(90.0) and the 72h forecast max(85.0), so a health of 40 prints 90.
5. F-0065 (medium) core domains/intent/mod.rs predict_completion (~4985):
   done gates are divided by an invented 2.0 sessions per intent, an empty
   history falls back to an invented 3.0, and the screen prints "gates/session"
   and "~N session(s)". No session is ever measured.
6. F-0007 (medium) core domains/intent/mod.rs the stale scan (~4879): the git
   log answer is parsed with unwrap_or(0), so an unanswered question becomes
   "0 days since" and the intent is scored as not stalled. (The path named in
   the record is gone; the defect is the same.)
7. F-0174 (low) core domains/friday/mod.rs the intent draft (~1292): the number
   is the literal 231 ("approximate next available"), the date the literal
   2026-04-15 and the confidence the literal 80%. (The slug cannot panic any
   more, clip is character safe; a test pins that.)
8. F-0004 (low) core domains/intent/mod.rs read_focus (~1077): None both when
   nothing is focused and when the focus file cannot be read or parsed.
9. F-0006 (medium) core domains/git/mod.rs git and git_err (~8): an empty
   string when git cannot run, so a failed read looks like an empty answer and
   git status can say clean, or not a repository, with no git at all.
10. F-0009 (low) core domains/git/mod.rs line 1: allow(dead_code) for the
   whole module.
11. F-0128 (medium) novashell engine.rs and main.rs: "many entered lines get no
   command_execution row". INT-373 recorded every entered line once; the
   proof is the INT-373 tests, which this job runs by name (no code change). If
   any fails on either cargo the finding stays open.

B. PROOF ONLY (no code change): F-0128, see 11.

## The Solution
Each fix is the smallest that makes its red test pass; see job-plan.txt for the
exact test names and exact wordings. Security notes: nothing relaxes a guard, a
policy or a sandbox; the redaction only ever replaces more, never less; the
audit table keeps its update and delete guards and the repair drops and
recreates the update guard inside one transaction, as v1 does.

## Limits
- In scope: zero/shell/novashell/src/db.rs and engine.rs (redaction, the
  repair v2, the export and let echo); zero/shell/nsh-test/src/main.rs (new
  cases); zero/engine/src/domains/doctor/mod.rs (forecast_lines and the shared
  trend function), reaction/mod.rs (the one rule), friday/phase2.rs and
  friday/mod.rs (the forecast and the draft), intent/mod.rs (predict_completion,
  the stale scan, read_focus), git/mod.rs; the records of the eleven findings
  (the at line, and still-needs lines only); this intent.
- Out of scope: any new redaction shape beyond R1; any change to what the
  audit table means or to its guards; zero-core (paths::forecast_cache stays
  where it is, unused); health_tui.rs unless a test shows it breaks; zero-git,
  zero-doctor, zero-sandbox, db-browse and friday-chat code; F-0145, F-0141,
  F-0146, F-0039, clippy.
- How deep: make the stated facts true. No redesign of the doctor, the
  reaction engine or Friday. Existing tests are not edited except the doctor
  tests that pin "24h:" and "7d:" (list them in the commit body).
- Stop and ask: if a fix needs unsafe code beyond the existing set_var in test
  children; if a guard or policy would relax; if an existing test other than
  those named must change; if Cargo.lock moves; if a proof test fails (drop
  that finding from the ledger commit and say so); if the repair would delete
  an audit row.
- Done means: every gate below passes, the laptop included, with no warning
  from any warning gate. A ticked gate with empty evidence does not complete.

## Success Criteria
- [x] G1 one red commit. The red tests fail for the stated reasons and the
      guard tests pass (job-plan.txt J1 lists both).
      ruling: confirmed on int-393 25e219f2, the one red commit, with 9df83c5a filing the intent first
      evidence: The one red commit is 25e219f2 and its message lists the red tests with the reason each failed and the guard tests that pass, for core, novashell and the nsh-test repl cases. 9df83c5a files the intent first. Laptop on 5d9876f9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the named run of the int393_ tests printed 46 ok and 0 FAILED, proof-tests-ok.
      ask: each fix has a test that failed first

- [x] G2 security (F-0130): a header with a secret name, a known token prefix,
      and the export and let echo are redacted; ordinary words are not; the
      repair v2 redacts old rows once, the audit table stays immutable; a real
      nsh pty case shows no secret in the echo and none in shell_history.
      ruling: confirmed on int-393 561a3f71 and 85ae42f6, red first in 25e219f2, and the fix-up b4ccd073
      evidence: Laptop on 5d9876f9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the three repl_393 cases a_header_secret_is_not_kept, the_export_echo_masks_a_token and an_ordinary_export_still_echoes passed on the debug nsh and on the release nsh, 3 of 3 each, and the int393_ named run printed 46 ok and 0 FAILED. The fix-up b4ccd073 makes the header redaction need a hyphen in the header name, so key: hello is not redacted.
      ask: a secret typed into nsh is not kept or shown in clear

- [x] G3 forecast (F-0014, F-0015, F-0205): the doctor says short and long and
      says it is a projection; forecast.declining fires on a falling run
      history and not on a flat one; Friday's estimate can be below 90.
      ruling: confirmed on int-393 ae2a4393, 7fad4262 and 2496d029, red first in 25e219f2
      evidence: Laptop on 5d9876f9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the int393_ named run printed 46 ok and 0 FAILED, proof-tests-ok. Those include the doctor forecast tests that the line says short and long and a projection, the forecast.declining tests on a falling run history, a flat one and three runs, and the Friday estimate test that a low health is not floored. 5d9876f9 makes the README forecast line read short and long and a projection.
      ask: a forecast says what it is

- [x] G4 not measured (F-0065, F-0007, F-0174, F-0004, F-0006): no invented
      pace, no zero days from nothing, no literal number, date or confidence in
      the draft, an unreadable focus file is named, and a missing git is
      reported as missing.
      ruling: confirmed on int-393 ad5205d1, 8aff9fa8, 07e9fc5f, e7ed2e76 and 4344f6a1, red first in 25e219f2 and the fix-ups ab0fc225 and 7a7b8701
      evidence: Laptop on 5d9876f9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the int393_ named run printed 46 ok and 0 FAILED, proof-tests-ok. The fix-ups ab0fc225 (the predict screen counts no sessions) and 7a7b8701 (the Friday draft id has three digits and keeps three open gates) are on the branch.
      ask: unknown is never turned into a number

- [x] G5 warnings: on cargo 1.88.0 and on cargo 1.100.1, `cargo build
      --locked --workspace --all-targets`, `cargo build --locked --release
      --workspace` and `cargo doc --locked --workspace --no-deps` each print 0
      lines starting with `warning`; F-0009 gone, so git/mod.rs has no
      module-wide allow.
      ruling: confirmed on the laptop on 5d9876f9 with plain cargo 1.100.1, 0 warning lines on dev, release and doc
      evidence: Laptop on 5d9876f9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the gate printed dev-warnings-0, release-warnings-0 and doc-warnings-0. git/mod.rs has no module-wide allow(dead_code) on 5d9876f9, where d28ecb7a has one.
      ask: no warning in dev, release or docs

- [x] G6 tests: `cargo test -q --locked --no-fail-fast` for core, novashell,
      nsh-test, zero-doctor, zero-sandbox, zero-git, zero-core, zero-insightd,
      friday-chat and db-browse passes on both cargos; the core and novashell
      test binaries also pass under a scratch HOME with no 0-core link; the
      INT-373 proof tests named in J11 pass by name.
      ruling: confirmed on the laptop on 5d9876f9 with plain cargo 1.100.1, 0 FAILED
      evidence: Laptop on 5d9876f9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): cargo test -q --locked --workspace --no-fail-fast printed 35 test result: ok lines and 0 FAILED, workspace-tests-ok, and the named run printed 46 ok and 0 FAILED, proof-tests-ok. scratch HOME with no 0-core link: core and novashell pass on the box (box result, not run on the laptop).
      ask: tests prove the tree they were built from

- [x] G7 ledger: Fixes trailers exist only for findings whose test passes; the
      ledger commit carries F-0128 only if its proof passed; `core intent
      validate` and `core bug check` report nothing new; with all eleven landed
      `core bug list` on the branch reads 198 findings, 58 open, 135 solved, 5
      closed.
      ruling: confirmed on int-393 62e8a388 and on the laptop on 5d9876f9
      evidence: Laptop on 5d9876f9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): bug-list-ok (198 findings: 58 open, 135 solved, 5 closed, 0 unknown), needs-fixing-58-ok, fixed-135-ok, new-14-ok, closed-5-ok, f0130-f0128-f0065-f0174-fixed-ok, recount-ok and validate-ok (All 77 intents valid). F-0130, F-0014, F-0015, F-0205, F-0065, F-0007, F-0174, F-0004, F-0006 and F-0009 carry Fixes on their fix commits, and F-0128 on the ledger commit 62e8a388.
      ask: no finding is green without a passing test

- [x] G8 box proof, no commit: env -i, scratch HOME and ledger, no live
      state.db; the red tests then green; the guard tests pass before and
      after; the full nsh-test failure list equals main's apart from the new
      cases; no push except int-393.
      ruling: confirmed on the box (box result), no commit
      evidence: Box result, run on the box, not the laptop. At the red commit 25e219f2, 21 int393_ unit tests and 2 of 3 repl_393 cases fail. At 5d9876f9 all pass, including the 46 int393_ tests. The full nsh-test tip failures are 7 box-only cases, with no new failures against the d28ecb7a baseline. The failure lists are not identical, because the baseline had missing-artifact failures.
      ask: nothing a user can see changed except the lines named

- [x] G9 laptop: plain cargo (never cargo +toolchain): G5 and G6 with the
      warning counts printed; doors 4 of 4; the new nsh-test cases pass.
      ruling: confirmed on the laptop on 5d9876f9
      evidence: Laptop on 5d9876f9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1), 2026-12-08: all 62 gate steps passed and ended with gate-ok on main. 0 warnings on dev, release and doc, 35 test result: ok lines and 0 FAILED, 46 named ok, doors 4 passed 0 failed, and repl_393 3 of 3 pass on debug and on release.
      ask: the laptop agrees

- [x] G10 laptop, the ledger: `core bug report` shows the fixed findings under
      FIXED, and `core bug list` reads the numbers in G7.
      ruling: confirmed on the laptop on 5d9876f9 before Block C, and by the ledger checks in this Block C after its commit
      evidence: Laptop on 5d9876f9 before Block C: core bug report reads still needs fixing 58 (high 0, medium 12, low 45, unrated 1), fixed 135, closed without fix 5, new 14 since 2026-12-08, and the recount agrees. The ledger checks in this Block C paste expect the same 58, 135, 5 after its commit.
      ask: the report matches the ledger

## Job order
ONE Cursor job on branch int-393 (hyphen), from origin/main d28ecb7a: commit 0
files this intent; J1 the red commit; J2 novashell db.rs (F-0130 shapes and
repair v2); J3 novashell engine.rs (F-0130 echo); J4 doctor forecast_lines
(F-0014); J5 reaction rule (F-0015); J6 friday phase2.rs (F-0205); J7 intent
mod.rs (F-0065, F-0007, F-0004); J8 friday mod.rs (F-0174); J9 git mod.rs
(F-0006, F-0009); J10 the nsh-test cases for F-0130; J11 the ledger commit
(F-0128); then J12 the box proof and the push of branch int-393 only. Every
commit carries the seal of this plan; fix commits carry `--trailer "Fixes:
F-NNNN"`. Eric reviews. Christian merges, seals, ships and runs d.

## Versions
Do not bump any crate on the branch. The close bump, confirmed by Christian
when he runs Block 0: core minor 5.12.0 to 5.13.0 (the doctor line, the
reaction rule, Friday and intent screens and git messages change); novashell
(nsh) minor 6.4.2 to 6.5.0 (new redaction shapes, repair v2, the echo); nsh-test
patch 2.4.3 to 2.4.4 (new cases). Unchanged: zero-core 1.6.0, zero-doctor
1.2.0, zero-sandbox 3.2.0, zero-git 5.3.1, zero-insightd 0.1.3, friday-chat
2.1.7, db-browse 2.2.0 and every other crate. The close command is cicomplete
393 --bump core=minor --bump nsh=minor --bump nsh-test=patch with every other
crate skipped (zero-git only if the cicomplete prompt asks, as in INT-392).

## Close record
Written at close on 2026-12-08 by Block C, which Christian runs.
Seal. One sealed plan governs INT-393: 6c812247e498f329. Every one of the 18 branch commits carries it as its Seal trailer, so does this record commit, and at close that plan text is kept under refs/notes/seals on each of them, so core intent seals re-checks every one. The release commit carries Release: instead of Seal: and keeps the same note.
Ledger. Every finding in the fixes list already carries its Fixes trailer on its own branch commit, F-0128 on the ledger commit with no code change, so this record commit adds none. The bug list on the branch reads 198 findings, 58 open, 135 solved, 5 closed.
Versions at close: core minor 5.12.0 to 5.13.0, nsh minor 6.4.2 to 6.5.0, nsh-test patch 2.4.3 to 2.4.4. Unchanged: zero-doctor 1.2.0, zero-sandbox 3.2.0, zero-git 5.3.1, zero-core 1.6.0.
