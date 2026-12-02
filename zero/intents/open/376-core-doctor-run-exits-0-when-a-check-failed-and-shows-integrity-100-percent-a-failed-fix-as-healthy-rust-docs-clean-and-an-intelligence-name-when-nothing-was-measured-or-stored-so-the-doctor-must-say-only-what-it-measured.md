---
id: 376
date: 2026-12-02
type: fix
title: "core doctor run exits 0 when a check failed, and shows Integrity 100 percent, a failed fix as healthy, Rust Docs clean and an intelligence name when nothing was measured or stored, so the doctor must say only what it measured"
status: in-progress
tags: [core, doctor, integrity]
depends_on: []
format: 3
---

## Vision
The doctor says only what it measured. A failed check makes
core doctor run exit non-zero. A number it could not
measure is shown as not measured, never as 100. A check
that could not run is never reported clean, and a name it
never stored is never printed.

## The Problem
Re-checked 2026-12-02 on origin/main
b737325f968f22a845c00a48c9a5b48908ff3874 (core 5.6.2,
zero-doctor 1.1.0). Built core with rustc 1.88.0 and ran
it on a scratch HOME with copies of a scratch state.db.
The live state.db was not opened and nothing under the
laptop's home was touched. Findings 32, 33, 34 and the
doctor's intelligence line were reproduced one by one.
All line numbers below are on b737325f.

1. core doctor run exits 0 whatever it finds.
   zero/engine/src/app/dispatcher.rs lines 66 to 73
   (DoctorCommand::Run) call doctor::run and return
   Ok(()). Measured: a scratch run printing Failed: 4,
   Health 43 percent exits 0, and so does the same run
   with --preflight. The flag is declared at cli/
   parser.rs line 585 and passed to doctor::run, which
   names it _preflight and ignores it (doctor/mod.rs
   line 286). Nothing in the tree passes it. core doctor
   check <id> already exits 0, 1, 2, 3 or 64 by result
   (doctor/mod.rs near line 1894), so the exit contract
   exists for one check and not for the run. The callers
   of core doctor run, the nsh d builtin and the health
   TUI, read its text and ignore its exit status, and no
   hook or script calls it.

2. The Integrity figure is 100 when nothing was measured.
   integrity/mod.rs quick_scan (lines 1621 to 1637)
   returns (100, 0, 0, 0) when ensure_tables fails
   (line 1626). Measured: on a state.db where the
   pending_fixes table is a view, core integrity status
   fails with "Cannot add a column to a view" while core
   doctor run prints "Integrity: 100%" and stores 100.
   The 100 is used as a measurement in five places: the
   cockpit line (doctor/cockpit.rs lines 166 to 177),
   the health_patterns row (doctor/mod.rs lines 378 to
   418), the below-80 notification (doctor/mod.rs line
   443), the strategy score (strategy/mod.rs line 1519)
   and the trend fallback (integrity/mod.rs line 2037).

3. A failed auto-fix drops out of the score.
   integrity/mod.rs lines 766 to 770 count remaining
   issues with .filter(|i| i.severity != Severity::AutoFix
   || auto_fixed == 0), so once any fix worked, every
   other AutoFix issue is dropped, including one whose fix
   failed. A prototype with two auto-fix checks, one
   fixing and one failing, gives auto_fixed 1, issue
   weight 0 of 8 and 100 percent (red on main). It is
   latent today: the suite (lines 1075 to 1093) has one
   check that emits an auto-fix, db_wal_mode (line 1440).
   The safe_only parameter of run_pipeline (lines 724
   to 726) is an empty if and changes nothing; every one
   of the 14 callers passes true or false for it.

4. Rust Docs reads clean when cargo doc failed.
   zero/tools/zero-doctor/src/probes/internals.rs
   rust_docs (lines 120 to 150) keeps the whole command
   Output but reads only stderr, finds no "generated N
   warnings" line and returns pass, "cargo doc clean, 0
   warnings". output.status is never read. Measured: with
   a core root that has no zero/engine, cargo doc exits
   101 ("manifest path ... does not exist") and core
   doctor check rust_docs prints PASS, exit 0. The check
   set (zero/registry/doctor/checks.toml) declares
   severities pass and warn only, so even a probe that
   returned fail would be turned into unknown by the
   engine (zero-doctor run.rs, enforce).

5. The doctor prints an intelligence line nothing stored.
   doctor/mod.rs lines 536 to 548, inside the Alignment
   block (lines 521 to 554), reads domain_state keys
   intelligence_version and intelligence_name, defaults
   them to the invented text v18 and Synthesis Engine,
   and prints "Intelligence: v18 -- Synthesis Engine".
   Only friday/sections.rs reads those keys, and no
   production code writes them. The line prints only when
   alignment_checks has a row from the last 7 days.
   Measured: with such a row and no keys, d prints the
   invented line; with no such row nothing prints, which
   is why the laptop shows none. INT-375 removed the same
   invented number from core version.

6. The old claim that d applies registry and docs fixes
   is no longer true: registry drift is a proposal
   (INT-267) and the only fix a scan applies is the WAL
   pragma. No code claims otherwise today; this intent
   keeps the wording honest where the doctor describes
   its scan.

Baselines on b737325f: cargo test -p core passes 429;
cargo clippy -p core shows 715 warnings for the core bin;
cargo test -p zero-doctor passes 96 with one failure that
reads /home/christian and so fails off the laptop (on
main as well); rustfmt shows 11 hunks in integrity/mod.rs
(and 6 in intent/mod.rs, which this intent does not touch)
and none in the other files this intent touches.

Related, not in this intent: finding 35 (core snapshot
panics on a fresh state.db), 38 (SQL built from user text),
39 (stress commands delete real doctor rows) and 40 (UTF-8
byte slicing), the Friday readers still in Core domains
named in INT-375, and the zero-doctor Friday probe.

## The Solution
In zero/engine and zero/tools/zero-doctor, plus one line
of zero/registry/doctor/checks.toml. No Cargo feature, no
new crate, no schema change.

Exit code. A new pure function doctor::exit_code(checks)
returns 1 when at least one judging check has status
Fail and 0 otherwise. Info-tier checks never count, the
rule verdict() already applies. Warn, Unknown and Blocked
exit 0; an Unknown is not a failure (INT-148). The
dispatcher decides the exit after optional_friday has run:
when exit_code is non-zero it returns CoreError::Reported
naming the count, so the report already printed is not
printed twice, the exit is 1, and Friday cannot change it.
The dead --preflight flag leaves the parser, the command
enum, the dispatcher and doctor::run.

Integrity. quick_scan returns Option: None when the tables
cannot be made. The cockpit prints "Integrity: not
measured" for None, no below-80 notification is sent, the
strategy factor scores 0 and says not measured, and the
trend prints "Current: not measured". health_patterns
keeps its NOT NULL column and stores -1, a value no
measurement can produce, for an unmeasured run; nothing
reads that column. The drop at line 769 goes, so a fix that
failed or was skipped stays in the score. safe_only goes,
as it does nothing; the 14 call sites, and the one the G1
test adds, lose their last argument.

Rust Docs. A pure function docs_measurement(succeeded,
stderr) decides the result: not succeeded is Fail with the
first error line of cargo, succeeded with no summary line
is Pass, a summary line is Warn. A timeout or a missing
cargo stays Unknown. checks.toml declares fail for
rust_docs so the engine lets it through.

Intelligence. The two queries and the Intelligence print
leave doctor/mod.rs. The Alignment line stays, since it
reads alignment_checks. Friday's own intelligence lines
stay in domains/friday.

Honesty of wording. The doctor's comment on its scan says
what the scan applies and records, and no text claims that
d applies registry or docs fixes.

Tests: source scans in domains/mod.rs beside the INT-368
and INT-375 tests, two integrity behavior tests on an
in-memory database, a scan in zero-doctor, then unit tests
for exit_code and docs_measurement. None opens a live
state.db or spawns core.

## Limits
- In scope: zero/engine/src/domains/doctor/mod.rs and
  cockpit.rs, zero/engine/src/app/dispatcher.rs (the
  Doctor Run arm), zero/engine/src/cli/parser.rs,
  commands.rs and mod.rs (the preflight flag),
  zero/engine/src/domains/integrity/mod.rs (run_pipeline,
  quick_scan, cmd_trend), zero/engine/src/domains/
  strategy/mod.rs (the Integrity factor),
  zero/tools/zero-doctor/src/probes/internals.rs,
  the rust_docs entry of zero/registry/doctor/checks.toml,
  and tests in domains/mod.rs and the files above.

- Out of scope: core snapshot (finding 35), the SQL and
  UTF-8 findings (38 to 40), the Friday readers in other
  Core domains, the zero-doctor Friday probe, the banner,
  novashell and nsh-test, a new exit code for Unknown or
  Warn, changing any other check's declared severities,
  a schema change to health_patterns, the integrity checks
  themselves, and versions other than the close bump under
  Versions.

- How deep: what the doctor run exits with, what the
  Integrity and Rust Docs figures claim, and the removed
  line. Not how the other checks measure.

- Stop and ask: if a fix needs a change to novashell or
  nsh-test (for example if they turn out to read the exit
  status of core doctor run), a health_patterns schema
  change, another Core domain, Cargo.toml beyond the close
  bump, or any check's declared severities other than
  rust_docs.

- Done means: G1 through G7 below pass, the laptop
  included. A ticked gate with empty evidence does not
  complete.

## Success Criteria
- [x] G1 red first: tests only, no production change.
      In zero/engine: source scans in domains/mod.rs that
      fail on main: the Doctor Run arm does not exit from
      the checks after optional_friday; a preflight flag
      is still declared; doctor/mod.rs still names
      intelligence_version, "v18", "Synthesis Engine" or
      an "Intelligence:" print. A ratchet that is green
      now: outside domains/friday, no production line
      prints "Intelligence:" or names the stored keys.
      Two behavior tests in integrity/mod.rs that fail on
      main: a failed fix stays in the score when another
      fix worked, and quick_scan is not 100 when the
      tables cannot be made. In zero-doctor: rust_docs
      reads the cargo exit status, and checks.toml
      declares fail for rust_docs.
      ask: the red tests fail on main for the reasons in
      The Problem, the ratchet passes, and nothing else
      changes
      ruling: confirmed on int-376 9946e774
      evidence: 9946e774 changes three files and only adds tests, 305 added 0 removed, no production change: zero/engine/src/domains/mod.rs 193 added blob c47c19e5, zero/engine/src/domains/integrity/mod.rs 72 added, zero/tools/zero-doctor/src/probes/internals.rs 40 added; the tree after each of the five gate commits equals the patches tested on the box; on the box at main b737325f plus this commit cargo test -p core gave 430 passed and 5 failed against 429 passed and 0 failed on main, the five being int376_doctor_run_decides_its_exit_after_optional_friday, int376_the_doctor_has_no_dead_preflight_flag, int376_doctor_prints_no_stored_intelligence_line, int376_quick_scan_is_not_100_when_the_tables_cannot_be_made and int376_a_failed_autofix_stays_in_the_score_when_another_fix_worked, each failing for its reason in The Problem, and the ratchet int376_intelligence_lines_stay_inside_friday passes; cargo test -p zero-doctor gave 96 passed and 3 failed: the two new tests int376_rust_docs_reads_the_cargo_exit_status and int376_rust_docs_declares_fail_in_the_check_set, and the one test that reads a path under the laptop home and fails on main as well; clippy for core 715 warnings, for zero-doctor 63, with all targets 842 and one error at ledger_json.rs:932, all as on main; rustfmt hunks as on main (11 in integrity/mod.rs)
- [x] G2 exit code: the Solution for the exit. A pure
      doctor::exit_code and failed_count; the dispatcher
      returns Reported after optional_friday; preflight
      removed everywhere. Unit tests: a Fail in the
      critical, system and user tiers exits 1; Warn,
      Unknown, Blocked and Pass exit 0; an Info-tier Fail
      and an empty list exit 0. The three G1 scans for the
      exit and the flag go green. clippy warnings for core
      not above the 715 on main, rustfmt hunks in the
      touched files not above main's, checked on the box
      before the commit is sent.
      ask: a failed check makes core doctor run exit 1 and
      Friday cannot change it
      ruling: confirmed on int-376 0bd52d29
      evidence: 0bd52d29 changes five files under zero/engine/src, 94 added 11 removed: domains/doctor/mod.rs 79 added 1 removed, app/dispatcher.rs 12 added 2 removed, cli/commands.rs, cli/mod.rs and cli/parser.rs 3 added 8 removed; doctor::failed_count and doctor::exit_code are pure functions of the checks, a Fail in a judging tier counts, and Warn, Unknown, Blocked and Pass do not; the Doctor Run arm decides the exit after optional_friday and returns CoreError::Reported with the failed count, so the report is not printed twice and Friday cannot change the exit; the preflight flag is removed from the command, the parser and the doctor; four new unit tests: a_failed_judging_check_exits_1_in_every_tier, warn_unknown_blocked_and_pass_exit_0, an_info_tier_failure_never_counts_and_nothing_exits_0 and the_count_is_every_failed_judging_check; on the box cargo test -p core gave 436 passed and 3 failed (the exit scan, the preflight scan and the four new tests pass; the two integrity tests and the intelligence scan stay red until G3 and G5); clippy for core 715 warnings as on main, rustfmt hunks as on main
- [x] G3 integrity: the Solution for Integrity.
      quick_scan returns Option; the cockpit, strategy and
      trend handle None; the notification fires only for a
      measured figure below 80; health_patterns stores -1
      for not measured; the drop of failed fixes and
      safe_only are removed. The two G1 integrity tests
      change only by losing the last argument of
      run_pipeline and go green. clippy and rustfmt as in
      G2.
      ask: an unmeasured Integrity is never shown or
      scored as 100, and a failed fix stays in the score
      ruling: confirmed on int-376 b36accc1
      evidence: b36accc1 changes four files under zero/engine/src, 72 added 76 removed: domains/integrity/mod.rs, domains/doctor/cockpit.rs, domains/doctor/mod.rs and domains/strategy/mod.rs; quick_scan returns None when the integrity tables cannot be made, and the doctor, the cockpit, integrity trend and strategy show not measured instead of 100; health_patterns stores -1 for not measured; the notification fires only for a measured figure below 80; the drop of failed fixes once any fix worked and the safe_only parameter are removed, and run_pipeline loses its last argument; the two G1 integrity tests go green with only that change; on the box cargo test -p core gave 438 passed and 1 failed (the intelligence scan, green at G5); clippy for core 715 warnings as on main, rustfmt hunks as on main; the proof on a scratch database is under G6
- [x] G4 Rust Docs: the Solution for Rust Docs. Pure
      docs_measurement; rust_docs uses it; checks.toml
      declares fail for rust_docs. Unit tests: not
      succeeded is Fail with cargo's first error line or
      "no error line", succeeded with no summary is Pass,
      a summary line is Warn with its count. The two G1
      zero-doctor tests go green. clippy warnings for
      zero-doctor not above the 63 on main, rustfmt clean.
      ask: a failed cargo doc is a failure, never clean
      ruling: confirmed on int-376 3de819fa
      evidence: 3de819fa changes two files, 51 added 14 removed: zero/tools/zero-doctor/src/probes/internals.rs 50 added 13 removed blob 7f9762da, zero/registry/doctor/checks.toml 1 added 1 removed blob f22e5565; docs_measurement is a pure function of whether cargo doc succeeded and its stderr: not succeeded is Fail with the first error line or no error line, succeeded with no summary line is Pass, a summary line is Warn with its count; rust_docs uses it and checks.toml declares pass, warn and fail for rust_docs; two new unit tests: a_failed_cargo_doc_is_a_failure_not_clean and a_successful_cargo_doc_is_clean_or_warns_by_its_summary_line; on the box cargo test -p zero-doctor gave 100 passed and 1 failed, the one being the test that reads a path under the laptop home and fails on main as well; clippy for zero-doctor 63 warnings as on main, rustfmt clean
- [x] G5 intelligence: the two queries and the print leave
      doctor/mod.rs; the comment on the integrity scan says
      what it applies and records. The G1 intelligence scan
      goes green and the ratchet stays green. cargo test
      -p core passes 439: the 429 of main, the 6 tests of G1
      and the 4 of G2.
      ask: the doctor prints no stored or invented
      intelligence line
      ruling: confirmed on int-376 77f7d72c
      evidence: 77f7d72c changes one file, zero/engine/src/domains/doctor/mod.rs, 4 added 18 removed blob 0d6057e9: the two queries and the Intelligence print are gone and the comment on the integrity scan says what it applies and records; the three G1 scans and the ratchet are green; on the box cargo test -p core gave 439 passed and 0 failed (the 429 of main, the 6 tests of G1 and the 4 of G2); cargo test -p zero-doctor gave 100 passed and 1 failed (the laptop home path test, as on main); clippy for core 715 warnings, with all targets 842 and the one error at ledger_json.rs:932 as on main, zero-doctor 63; rustfmt hunks as on main, 11 in integrity/mod.rs and none in the other changed files; origin/int-376 77f7d72c is the work tree tested on the box plus this intent file and nothing else
- [x] G6 box proof: on a scratch HOME and copies of a
      scratch state.db, never a live one. core doctor run
      with failed checks exits 1 and prints the same text
      as main; with the pending_fixes view it prints
      "Integrity: not measured" where main printed 100,
      and core integrity trend and core strategy
      friday-readiness say not measured; core doctor check
      rust_docs on a root with no zero/engine is FAIL, exit
      1, where main printed PASS; with an alignment row and
      no stored keys the Intelligence line is gone and
      nothing else in the report differs. No commit.
      ask: the doctor says only what it measured
      ruling: confirmed on the box on 77f7d72c, no commit
      evidence: box worktree of origin/int-376 77f7d72c against a binary built from origin/main b737325f, every run with env -i, a scratch HOME and copies of a scratch state.db, never a live one, nothing under the laptop home; 1 core doctor run with 4 checks Failed (6 Passed, 6 Warnings, 11 Unknown): main exit 0, this branch exit 1 with the same 64 line report on stdout, one Passed line, stderr empty; the count 4 check(s) failed is stored only in the CommandFailed event, which main records as CommandSucceeded, because a Reported error is silent at the top level (INT-272) and the intent says the report is not printed twice; 2 with the pending_fixes table replaced by a view: main printed Integrity 100 percent and stored 100, this branch printed Integrity: not measured and stored -1 in health_patterns, and only that line differs; a read-only state dir and a state.db that is a directory stop both binaries earlier at start-up with exit 1, so the view is the case that reaches the scan; 3 core doctor check rust_docs on a core root with no zero/engine: main PASS cargo doc clean, 0 warnings, exit 0, this branch FAIL cargo doc failed with the error line, exit 1; with cargo missing from PATH it stays Unknown, exit 2; on the real root a warm cache gives PASS in 0.1s and a cold cargo doc past the 3s bound gives Unknown, as designed; 4 an alignment_checks row dated now and no stored keys: main printed Intelligence v18 Synthesis Engine, this branch prints no Intelligence line and only that line differs, also with intelligence_version v53 and intelligence_name Ground State stored; 5 core doctor run --preflight: main accepted it with exit 0, this branch printed error unexpected argument --preflight found and Usage: core doctor run, exit 2, nothing on stdout; 6 cargo test -p core 439 passed 0 failed (main 429), cargo test -p zero-doctor 100 passed 1 failed (main 96 and 1, the laptop home path test), clippy and rustfmt as on main; notes: /workspace/0-core-notes/doctor-batch/intent/logs/g6-box-proof.md on the box
- [x] G7 laptop: cargo test -p core and -p zero-doctor
      (the zero-doctor test that reads /home/christian
      passes there), the shell door (cargo test -p novashell
      -p nsh-test), doors and d as on main, then core
      doctor run executed once on the laptop with its exit
      status printed, and d pasted. d keeps showing the
      same report and nsh does not treat a failed check as
      a broken shell. No live state.db repair.
      ask: the laptop agrees
      ruling: confirmed on the laptop on 77f7d72c
      evidence: Christian ran it on the laptop on branch int-376 at 77f7d72c with the tree clean and all commits pushed: cargo test -p core gave 439 passed and 0 failed; cargo test -p zero-doctor gave 101 passed and 0 failed, so the test that reads a path under the laptop home passes there; cargo test -p novashell -p nsh-test gave novashell 389 passed and nsh-test 21 passed 0 failed; the first doors run failed one novashell test, record::tests::a_blocked_command_is_closed_once_as_blocked (left Some(0) right Some(1)), which passed seconds earlier in the shell door: it is a race among the seven record tests, which run in parallel threads and share one status file, finding 50, and it fails on origin/main b737325f too (on the box 53 of 400 record-only runs on main and 60 of 400 on this branch, 0 of 400 on one thread); INT-376 changes no novashell file and the race is not part of this intent; the second doors run passed 4 of 4 (core 0.4s, shell 0.5s, nsh-test 24.4s, validate 0.0s); d showed HEALTHY 100 percent 27 of 27, Integrity 100 percent, no Intelligence line, Rust Docs cargo doc clean 0 warnings, the ledger valid for 77 intents and the tree clean; core doctor run from the branch printed the same full report with no Intelligence line and doctor exit=0, since no check failed on the laptop, so exit 1 is shown on the box under G6 and not here; core doctor run --preflight printed error unexpected argument --preflight found and Usage: core doctor run, exit 2; a failing run exits 1 and prints no N check(s) failed line: the count is only in the CommandFailed event, as the intent says; no live state.db repair

## Job order
Jobs run on branch int-376 only. Agents never push to
main. Job I files this intent and nothing else. Then G1
(tests, no production change), then G2, G3, G4 and G5, one
commit each. G6 is a proof with no commit. G7 is the
laptop.

## Versions
- core minor (5.6.2 to 5.7.0), decided by Christian on
  2026-12-02. core doctor run now exits 1 when a check
  failed, which is a change a script can see, and the
  --preflight option is removed. The registry row in
  zero/registry/tools.toml and Cargo.lock move with
  Cargo.toml (INT-287, INT-292).

- zero-doctor patch (1.1.0 to 1.1.1), decided by
  Christian on 2026-12-02. rust_docs can now report a
  failure it used to hide; no definition format or probe
  name changes. The registry row and Cargo.lock move with
  Cargo.toml.

- Everything else: none. nsh-test stays 2.2.9 and
  novashell 6.2.5.
