---
id: 393
date: 2026-12-08
type: fix
title: "one batch: secrets are not kept in clear in history, the audit table or the export echo, the forecast says what it is and the reaction rule can fire, Friday's forecast is no longer floored, invented numbers and silent git failures are named instead, and one already fixed finding gets its proof"
status: planned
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
- [ ] G1 one red commit. The red tests fail for the stated reasons and the
      guard tests pass (job-plan.txt J1 lists both).
      ruling:
      evidence:
      ask: each fix has a test that failed first

- [ ] G2 security (F-0130): a header with a secret name, a known token prefix,
      and the export and let echo are redacted; ordinary words are not; the
      repair v2 redacts old rows once, the audit table stays immutable; a real
      nsh pty case shows no secret in the echo and none in shell_history.
      ruling:
      evidence:
      ask: a secret typed into nsh is not kept or shown in clear

- [ ] G3 forecast (F-0014, F-0015, F-0205): the doctor says short and long and
      says it is a projection; forecast.declining fires on a falling run
      history and not on a flat one; Friday's estimate can be below 90.
      ruling:
      evidence:
      ask: a forecast says what it is

- [ ] G4 not measured (F-0065, F-0007, F-0174, F-0004, F-0006): no invented
      pace, no zero days from nothing, no literal number, date or confidence in
      the draft, an unreadable focus file is named, and a missing git is
      reported as missing.
      ruling:
      evidence:
      ask: unknown is never turned into a number

- [ ] G5 warnings: on cargo 1.88.0 and on cargo 1.100.1, `cargo build
      --locked --workspace --all-targets`, `cargo build --locked --release
      --workspace` and `cargo doc --locked --workspace --no-deps` each print 0
      lines starting with `warning`; F-0009 gone, so git/mod.rs has no
      module-wide allow.
      ruling:
      evidence:
      ask: no warning in dev, release or docs

- [ ] G6 tests: `cargo test -q --locked --no-fail-fast` for core, novashell,
      nsh-test, zero-doctor, zero-sandbox, zero-git, zero-core, zero-insightd,
      friday-chat and db-browse passes on both cargos; the core and novashell
      test binaries also pass under a scratch HOME with no 0-core link; the
      INT-373 proof tests named in J11 pass by name.
      ruling:
      evidence:
      ask: tests prove the tree they were built from

- [ ] G7 ledger: Fixes trailers exist only for findings whose test passes; the
      ledger commit carries F-0128 only if its proof passed; `core intent
      validate` and `core bug check` report nothing new; with all eleven landed
      `core bug list` on the branch reads 198 findings, 58 open, 135 solved, 5
      closed.
      ruling:
      evidence:
      ask: no finding is green without a passing test

- [ ] G8 box proof, no commit: env -i, scratch HOME and ledger, no live
      state.db; the red tests then green; the guard tests pass before and
      after; the full nsh-test failure list equals main's apart from the new
      cases; no push except int-393.
      ruling:
      evidence:
      ask: nothing a user can see changed except the lines named

- [ ] G9 laptop: plain cargo (never cargo +toolchain): G5 and G6 with the
      warning counts printed; doors 4 of 4; the new nsh-test cases pass.
      ruling:
      evidence:
      ask: the laptop agrees

- [ ] G10 laptop, the ledger: `core bug report` shows the fixed findings under
      FIXED, and `core bug list` reads the numbers in G7.
      ruling:
      evidence:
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
