---
id: 390
date: 2026-12-08
type: fix
title: "one batch: stderr follows stdout in nsh, a missing command exits 127, multi-line aliases and not-found words tell the truth, the doctor labels its counts, every build and doc prints no warning, and five findings already fixed get their proof and their trailer"
status: in-progress
tags: [batch, nsh, novashell, zero-doctor, zero-git, warnings, findings]
depends_on: [388]
fixes: [F-0164, F-0183, F-0151, F-0152, F-0036, F-0094, F-0038, F-0150, F-0037, F-0060, F-0191, F-0194, F-0195]
format: 3
---

RULINGS (Christian, 2026-12-08, t720u): R2 a missing command exits 127 (in
this batch). R3 F-0039 and F-0040 stay open with guard tests (in this batch).
R4 the doctor shows cargo manifest warnings under their own label (in this
batch). R1 hardened refuses even with --allow-degraded: its OWN later intent,
not here. R5 no warnings on final includes clippy: a LATER batch, not here.
R6 this intent is 390, the new records are F-0194 and F-0195; 389 is held for
the ship intent. Checked on origin/main 5397a713 and on every branch of origin
(78 refs): no 389, no 390, no F-0194 or higher exists.

## Vision
nsh does what the line says: `cmd 2>&1` sends both streams where stdout goes (down
the pipe, into the capture), a command that does not exist exits 127, a multi-line command runs the
text the safety guard judged, and a control byte in a not-found word is shown.
The doctor says what it counted. Every build on the laptop's cargo 1.100 and on
1.88, dev and release, and the docs, print no warning at all. Findings that
turned out to be fixed already are closed with the test that proves it, not
with a tick.

## The Problem
Checked 2026-12-08 on origin/main 5397a713 (INT-388 complete: novashell 6.3.0,
nsh-test 2.4.1, zero-gen 1.0.2). Every claim below was measured on the box with
cargo +stable (1.100.1) and nsh built from that commit, with a scratch HOME,
scratch XDG_STATE_HOME and a scratch ZERO_STATE_DB. Nothing here is taken from
an old gate or an old intent.

A. STILL BROKEN (red first, then fixed; rulings R2 and R4 apply to items 3 and 6)
1. F-0036 (high) 2>&1 does not send stderr where stdout goes, unless stdout
   is a file. `sh -c 'echo err 1>&2; echo out' 2>&1 | wc -l` prints 1 and err
   appears on the terminal; bash prints 2. The same bug without a pipe:
   `sh -c 'echo err 1>&2; echo out' 2>&1` with stdout captured to a file
   leaves err on stderr and out on stdout (bash puts both in the file). This
   is why a door that pipes cargo through 2>&1 counts stdout only. Cause:
   zero/shell/novashell/src/spine/plan.rs (the redirect loop, `fd == 2 &&
   *n == 1`): when no stdout file is set it resolves 2>&1 to
   StderrTarget::Inherit ("stdout is still the terminal"). Inherit means a
   separate copy of the process's stderr, not a copy of stdout. The executors
   (commands/mod.rs spawn_pipeline and open_stderr_sink, ~10300) only know
   how to share a stdout FILE.
2. F-0094 (medium) a multi-line input skips alias expansion at execution.
   main.rs:4075-4081 judges guard_line (alias expanded) and then runs the raw
   `line` through pty_exec::run_with_capture_and_scan. Measured: with alias
   zzd, typing `echo "a` newline `b" ; zzd` prints `sh: 2: zzd: not found`,
   exit 127. The same site exists at main.rs:4150 (the heredoc branch).
3. F-0038 (medium) a command that does not exist exits 1, bash and POSIX give
   127. Measured: `nsh -c nosuch_zz` exit 1. Ruling R2: exit 127. Sites: commands/mod.rs 10390,
   10434, 10480, 10565 and 10690 all return CommandResult::Error(msg, 1) for
   FlowError::CommandNotFound. explain_exit_code (commands/mod.rs:9248)
   already knows 127.
4. F-0150 (low) the same finding for ls: `ls /nonexistent` prints a
   "[??] could not list" line and exits 1; ls exits 2. Site: sys_files
   (commands/mod.rs, the Err branch that returns Value::Unknown; value.rs:162
   maps every Unknown to exit 1).
5. F-0037 (low) the not-found message prints the command word raw
   (error.rs:22 Display and error.rs:52 display_colored), so a control byte
   such as DEL is invisible: `\x7fd` reads "command not found: d".
6. F-0191 (low) the doctor Rust Docs check counts the first stderr line that
   contains "generated" and "warning". On cargo 1.99 and newer that is
   "warning: workspace (manifest) generated 18 warnings", so d printed "18
   rustdoc warning(s)" with core having none.
   zero/tools/zero-doctor/src/probes/internals.rs, docs_measurement.
7. F-0194 (low, new) zero-git lists serde_json and chrono and uses neither:
   no source or test line names either crate. `cargo build --release
   --workspace` on cargo 1.100.1 prints two cargo::unused_dependencies
   warnings (zero/tools/zero-git/Cargo.toml:23 and :24). The dev all-targets
   build on the same cargo prints none, which is why INT-388 missed it, and
   cargo 1.88 prints none either.
8. F-0195 (low, new) `cargo doc --workspace --no-deps` prints 7 rustdoc
   warnings on cargo 1.88 and 1.100: friday-chat src/main.rs:540 (the doc
   comment "friday where [field] [op] [value]" makes five broken intra-doc
   links) and ship src/main.rs:104-105 (<mtime> and <version> read as HTML
   tags). core's own docs are clean, so F-0111 is not reproduced (dropped).

B. ALREADY FIXED IN CODE, NO TRAILER (proof by existing tests, then close)
9. F-0164 (high) hardened runs without seccomp. Fixed by INT-381 (735cd6a7):
   the filter applies with or without --isolate and hardened requires seccomp
   and net (sandbox-policies.toml). Passing on the box today:
   int381_hardened_applies_seccomp_without_isolate_flag,
   int381_hardened_with_isolate_seccomp_applies_both,
   int381_hardened_requires_net, int381_required_seccomp_apply_failure_still_exits_3
   (zero-sandbox, 17 of 17 in tests/int381_contract.rs).
10. F-0183 (medium) seccomp numbers are x86_64 only but aarch64 was accepted.
    Fixed by INT-381: apply_filter and build_filter_for refuse any other arch.
    Passing: int381_supported_arch_is_x86_64_only, int381_filter_refuses_non_x86_64.
11. F-0151 (high) core status depends on Friday. Fixed by INT-368 and INT-375:
    status runs Core first and Friday runs inside optional_friday. Passing:
    int375_status_arm_names_friday_only_inside_optional_friday,
    the_text_has_no_friday_words_and_no_memory_line,
    friday_tables_change_nothing_in_the_core_text (core).
12. F-0152 (medium) core doctor run exits 0 when checks fail. Fixed by INT-376.
    Passing: int376_doctor_run_decides_its_exit_after_optional_friday,
    int376_the_doctor_has_no_dead_preflight_flag (core).
13. F-0060 (medium) a brace group with if and fi. Fixed by INT-366: measured
    `{ echo a; if false; then echo b; else echo c; fi; echo d; }` runs all of
    it. No test names if inside a brace group, so this intent adds
    int390_f0060_brace_group_with_if_fi_runs (green at once).

C. NOT REPRODUCED (kept open until measured; a test guards it)
14. F-0039 (medium) DEL reached the buffer as text. Measured on a pty: a
    leading DEL, DELs mid-line, and DEL typed ahead during `sleep 2` all
    delete correctly. The original line was typed during a 48 second doors
    run. Ruling R3: it stays open. This intent adds the pty case
    repl_390_f0039_typed_ahead_del_deletes (passes today) as a guard and does
    NOT mark the finding green; its record gets a still-needs line.
15. F-0040 (high) a recalled long line plus appended text ran unchanged.
    Measured on a pty at 1500 characters: Up, then " ZZMARK", Enter stored and
    ran the appended line (shell_history row ends in ZZMARK, exit 0). The
    original was 10704 characters; see the note in summary.md for the one long
    measurement taken on the box. This intent adds
    repl_390_f0040_recalled_long_line_plus_append_runs_both (1500 characters,
    passes today) and keeps the finding open with a still-needs note (ruling R3).

D. HELD OUT OF THIS BATCH
F-0079 (unreachable: the empty history already returns "No health history
found" before the 0 fallback), F-0014 (needs a design ruling: rename the 24h
and 7d labels or compute them from the run timestamps), F-0111 (not
reproduced), and every other open finding (see summary.md).

## The Solution
1. Red first, one commit. Add every failing test (list in Success Criteria)
   in one commit, plus the passing guard tests. The red ones must fail on
   this tree for the stated reason; the guard tests must pass.
2. F-0036: `2>&1` with no stdout file lowers to a new stderr target (name
   left to Cursor, for example StderrTarget::DupStdout) meaning "a copy of
   wherever this process's stdout points at spawn". A single command and the
   last stage of a pipeline get a duplicate of fd 1 (via
   std::io::stdout().as_fd().try_clone_to_owned()). A stage that is not the
   last gets a std::io::pipe() pair (stable since 1.87, so 1.88 has it): the
   child's stdout and stderr are the writer and its clone, and the reader is
   the next stage's stdin. A stage with `> file` keeps sharing the file as
   today. `cmd 2>&1 > out` keeps stderr on the original stdout, as in bash
   (the left-to-right rule in plan.rs stays).
3. F-0094: in main.rs run the guard_line (the string the guard judged), not
   line, at 4080 and 4150. The history row keeps the typed text.
4. F-0038 and F-0150: the five CommandNotFound returns become exit 127; a
   found-but-not-executable command keeps its current code unless a test shows
   a clear answer (stop and ask). ls on a path it cannot read exits 2 with the
   same printed text. `&&` still stops and `||` still runs after both.
5. F-0037: one helper escapes control bytes (DEL as \x7f, others as \xNN,
   newline as \n) for both the Display and display_colored of FlowError.
6. F-0191: docs_measurement counts only rustdoc summary lines (a line whose
   crate part ends in `doc)`), sums them, and reports cargo manifest warnings
   under their own label ("N cargo manifest warning(s)", status warn), never
   as rustdoc warnings and never hidden.
7. F-0194: remove serde_json and chrono from zero/tools/zero-git/Cargo.toml.
   F-0195: escape the brackets in the friday-chat doc comment and put the two
   ship names in backticks. Cargo.lock changes only in zero-git's own
   dependency list; if anything else moves, stop.
8. Ledger: commit 0 files this intent, F-0191, F-0194 and F-0195; one
   `ledger:` commit adds the Fixes trailers for the findings that pass; every
   non-green finding (F-0039, F-0040) gets a still-needs line and Refs only.

## Limits
- In scope: zero/shell/novashell/src/spine/plan.rs, commands/mod.rs (the
  not-found returns, sys_files, spawn_pipeline), error.rs, main.rs (the two
  pty_exec calls) and zero/shell/novashell/tests/int390_nsh_truth.rs (new);
  zero/shell/nsh-test/src/main.rs (the three repl cases and any existing case
  that pins exit 1 for a missing command); zero/tools/zero-doctor/src/probes/
  internals.rs; zero/tools/zero-git/Cargo.toml; the doc comments in
  zero/tools/friday-chat/src/main.rs and zero/tools/ship/src/main.rs; Cargo.lock
  (zero-git entry only); the findings records named above; this intent.
- Out of scope: any change to zero-sandbox, core, zero-gen or zero-core code
  (their findings close by test and trailer only); the hardened policy versus
  --allow-degraded change (ruling R1: hardened refuses even with the flag; its
  own later intent, with zero-sandbox 3.2.0); clippy (ruling R5: no warnings on
  final includes clippy, F-0178 and F-0179; a later batch); F-0014; the value-pipeline and spine design; function
  definitions in nsh (`f() { ...; }` does not parse and is not claimed here);
  the nsh-test banner; the EDOO-33 status messages.
- How deep: make the stated lies true. No redesign of the spine, the pipeline
  executor or the doctor.
- Stop and ask: if the pipe fix changes any existing nsh-test case other than
  one that pins exit 1 for a missing command; if exit 127 breaks a case that is
  not about a missing command; if Cargo.lock moves any other package; if a
  guard test turns red; if a fix needs unsafe code.
- Done means: every gate below passes, the laptop included, with no warning
  from any of the four warning gates. A ticked gate with empty evidence does
  not complete.

## Success Criteria
- [x] G1 one red commit. The red tests fail for the stated reasons and the
      guard tests pass: int390_f0036_stderr_dup_on_first_pipeline_stage,
      int390_f0036_single_command_middle_stage_and_last_stage, int390_f0038_not_found_exits_127,
      int390_f0038_not_found_still_stops_and_chains, int390_f0150_ls_missing_path_exits_2,
      int390_f0037_control_byte_in_not_found_word_is_shown,
      int390_f0191_manifest_warnings_are_not_rustdoc_warnings,
      int390_f0191_rustdoc_summaries_are_summed, repl_390_f0094_multiline_quote_expands_alias.
      Guards that pass today: int390_f0060_brace_group_with_if_fi_runs,
      repl_390_f0039_typed_ahead_del_deletes,
      repl_390_f0040_recalled_long_line_plus_append_runs_both.
      ruling: confirmed on int-390 22377fc8, the one red commit, with cf4ef32a filing the intent first
      evidence: Box 2026-12-08 on 22377fc8, cargo 1.88.0, env -i with a scratch HOME and state: the red tests fail for the stated reasons. Five int390_nsh_truth tests fail (f0036 twice, f0038 twice, f0150), int390_f0037 in error.rs fails, both int390_f0191 zero-doctor tests fail, and repl_390_f0094 fails with sh: 1: zzd: not found. The guards int390_f0060, repl_390_f0039 and repl_390_f0040 pass. cf4ef32a files the intent and the three records first.
      ask: the tests fail before the fix and for the right reason

- [x] G2 nsh (F-0036, F-0094, F-0038, F-0150, F-0037): the red tests are
      green, `cmd 2>&1 | wc -l` counts both streams and a plain `cmd 2>&1` captured by the caller holds both, `nosuch && echo x` and
      `nosuch || echo y` behave as before, a multi-line alias runs expanded.
      ruling: confirmed on int-390 b9da80df, 2e83a641, 3b6969b6, 3b266276 and dd651e05, red first in 22377fc8
      evidence: Box on 78f014e9, cargo 1.88.0 and 1.100.1: int390_nsh_truth 6 of 6 pass, the int390_f0037 unit test passes, and repl_390_f0094 passes in the nsh-test run. Laptop on 78f014e9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the gate printed f0036-ok and f0038-ok, and doors showed nsh-test pass (37.2s).
      ask: a pipeline and a not-found command behave as in bash

- [x] G3 doctor (F-0191): the two zero-doctor tests are green and d on the
      laptop shows its Rust Docs line with the right label.
      ruling: confirmed on int-390 5f15cda7, red first in 22377fc8
      evidence: Box on 78f014e9, cargo 1.88.0 and 1.100.1: both int390_f0191 zero-doctor tests pass. Laptop on 78f014e9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): both int390_f0191 tests ran in the named int390_ test run, which printed 44 ok and 0 FAILED (proof-tests-ok).
      ask: d says what it counted

- [x] G4 warnings, dev: `cargo build --locked --workspace --all-targets` prints
      0 lines starting with `warning` on cargo +1.88.0 and on cargo 1.100.1.
      ruling: confirmed on int-390 3f65860c, d81dd820 and e91e4504
      evidence: Box on 78f014e9: cargo build --locked --workspace --all-targets prints 0 lines containing warning on cargo 1.88.0 and on cargo 1.100.1. Laptop on 78f014e9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the gate printed dev-warnings-0.
      ask: no warning on a development build

- [x] G5 warnings, release: `cargo build --locked --release --workspace`
      prints 0 lines starting with `warning` on cargo +1.88.0 and on cargo
      1.100.1 (this is the build ship runs). F-0194.
      ruling: confirmed on int-390 3b266276 and 3f65860c, the two commits that drop an unused dependency
      evidence: Box on 78f014e9: cargo build --locked --release --workspace prints 0 lines containing warning on cargo 1.88.0 and on cargo 1.100.1. Laptop on 78f014e9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the gate printed release-warnings-0.
      ask: no warning on the build that ships

- [x] G6 warnings, docs: `cargo doc --locked --workspace --no-deps` prints 0
      lines starting with `warning` on both cargos. F-0195.
      ruling: confirmed on int-390 d81dd820 and e91e4504
      evidence: Box on 78f014e9: cargo doc --locked --workspace --no-deps prints 0 lines containing warning on cargo 1.88.0 and on cargo 1.100.1. Laptop on 78f014e9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the gate printed doc-warnings-0.
      ask: no warning in the docs

- [x] G7 tests: `cargo test -q --locked --no-fail-fast` for novashell,
      nsh-test, zero-doctor, zero-sandbox and core passes on both cargos, and
      the existing proofs for F-0164, F-0183, F-0151 and F-0152 still pass by
      name (the 11 names listed in B).
      ruling: confirmed on int-390 737872cc and 78f014e9
      evidence: Box on 78f014e9: cargo test --locked --workspace --no-fail-fast passes 1332 tests on cargo 1.88.0 and on cargo 1.100.1, with one environmental failure in each, zero-doctor the_quick_scan_is_the_critical_tier_and_nothing_else, which reads /home/christian/0-core and fails the same way on main. The 12 proof tests for F-0164, F-0183, F-0151, F-0152 and F-0060 pass by name. Laptop on 78f014e9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): 32 test result: ok lines, 0 FAILED, workspace-tests-ok (the zero-doctor quick-scan test passes there); named run 44 ok, 0 FAILED, proof-tests-ok.
      ask: the four closed findings stay proven

- [x] G8 ledger: F-0191, F-0194 and F-0195 are filed in commit 0; the Fixes
      trailers exist only for findings whose test passes; F-0039 and F-0040
      carry a still-needs line and only Refs trailers; core intent validate passes.
      ruling: confirmed on int-390 cf4ef32a and 737872cc
      evidence: cf4ef32a files F-0191, F-0194 and F-0195. Fixes trailers exist only on fix commits whose test passes: F-0036, F-0038, F-0150, F-0037, F-0094, F-0191, F-0194, F-0195 and, on 737872cc, F-0164, F-0183, F-0151, F-0152, F-0060. F-0039 and F-0040 carry a still-needs line and Refs trailers only. Box: core intent validate prints All 77 intents valid.
      ask: no finding is green without a passing test

- [x] G9 box proof, no commit: env -i, scratch HOME and ledger; the red tests
      then green; the 3 guard tests pass before and after; the full nsh-test
      failure list equals main's on the same box; no live state.db; no push.
      ruling: confirmed on the box on 78f014e9, no commit
      evidence: Box 2026-12-08, env -i, scratch HOME and state, no live state.db, no push. nsh-test on 78f014e9 with cargo 1.88.0: 329 cases, 303 passed, 6 skipped, 20 failed. Main 5397a713: 326 cases and the same 20 failed in two repeat runs, plus one flaky ctrl_z case in a first run. The 3 guard tests pass before and after.
      ask: nothing a user can see changed except the lines named

- [x] G10 laptop: plain cargo (never cargo +toolchain): G4, G5, G6 and G7 with
      the warning counts printed; doors 4 of 4; `sh -c 'echo err 1>&2; echo out'
      2>&1 | wc -l` prints 2; `nosuch_zz; echo $?` prints 127; d with Rust Docs
      labelled correctly. Then this intent closes with no trailer refusal.
      ruling: confirmed on the laptop on 78f014e9
      evidence: Laptop on 78f014e9, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): gate-ok; doors 4 passed, 0 failed (core, shell, nsh-test, validate); returned clean to main.
      ask: the laptop agrees

## Job order
ONE Cursor job on branch int-390 (hyphen), from origin/main 5397a713:
commit 0 files this intent and the records F-0191, F-0194, F-0195; J1 the red commit; J2 spine/plan.rs and commands/mod.rs spawn_pipeline
(F-0036); J3 commands/mod.rs not-found and ls (F-0038, F-0150); J4 error.rs
(F-0037); J5 main.rs (F-0094); J6 zero-doctor (F-0191); J7 manifest and doc
comments (F-0194, F-0195); J8 records and the ledger commit; then J9 the box
proof and the push of branch int-390 only. Every commit carries the seal of
this plan; fix commits carry `--trailer "Fixes: F-NNNN"`. Eric reviews.
Christian merges, seals, ships and runs d.

## Versions
Do not bump any crate on the branch. The close bump, confirmed by Christian
when he runs Block 0: novashell minor 6.3.0 to 6.4.0 (a missing command now
exits 127, ls 2, a pipeline carries stderr, a multi-line alias expands);
nsh-test patch 2.4.1 to 2.4.2 (three cases added, any pinned exit 1 updated);
zero-doctor patch 1.1.1 to 1.1.2 (the label); zero-git patch 5.3.0 to 5.3.1
(two dependencies removed); friday-chat patch 2.1.6 to 2.1.7 and ship patch
1.0.2 to 1.0.3 (doc comments only). Unchanged: core, zero-sandbox, zero-gen,
zero-core (no code change; their findings close by test and trailer). The
sandbox change of ruling R1 is its own later intent (zero-sandbox minor 3.1.0
to 3.2.0 there). The close command is cicomplete 390 --bump nsh=minor
--bump nsh-test=patch --bump zero-doctor=patch --bump zero-git=patch
--bump friday-chat=patch --bump ship=patch with every other crate skipped.

## Close record
Written at close on 2026-12-08 by Block C, which Christian runs.
Seal. One sealed plan governs INT-390: de7ddae96067b808. Every one of the 13 branch commits carries it as its Seal trailer, so does this record commit, and at close that plan text is kept under refs/notes/seals on each of them, so core intent seals re-checks every one. The release commit carries Release: instead of Seal: and keeps the same note.
Changes beyond the plan text, accepted at close. 3b266276 also removed thiserror from novashell (its Cargo.toml line and its Cargo.lock edge): FlowError now writes its own Display, so nothing in novashell names thiserror any more, and cargo 1.100 would have warned about it in a release build. The plan expected the lock to move only for zero-git. 78f014e9 updated nsh-test case-names.txt and the locked count from 326 to 329 for the three new repl cases, which the INT-374 unit tests require. The F-0039 guard case covers a leading DEL and a mid-line DEL; the sleep typeahead sub-case did not pass and is recorded as a still-needs line on F-0039.
Open on purpose (ruling R3): F-0039 and F-0040 stay open with guard tests and a still-needs line, and carry Refs trailers only. Not in this intent (rulings R1 and R5): hardened refusing even with --allow-degraded, and clippy under no warnings on final.
Versions at close: nsh minor 6.3.0 to 6.4.0, nsh-test patch 2.4.1 to 2.4.2, zero-doctor patch 1.1.1 to 1.1.2, zero-git patch 5.3.0 to 5.3.1, friday-chat patch 2.1.6 to 2.1.7, ship patch 1.0.2 to 1.0.3. No other crate changed.
