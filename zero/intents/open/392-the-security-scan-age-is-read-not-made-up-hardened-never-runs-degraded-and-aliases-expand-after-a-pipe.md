---
id: 392
date: 2026-12-08
type: fix
title: "one batch: the security scan age is read and not made up in the decision context and the doctor, hardened never runs degraded, the shell guard reads its lists read-only, yazi gets a private cwd file, aliases expand after a pipe and inside if, the findings recount sees a junk record, tests stop reading the real tree through HOME, and two already fixed findings get their proof"
status: in-progress
tags: [batch, core, zero-doctor, zero-sandbox, novashell, nsh-test, findings, security, unknown-is-not-a-number]
depends_on: [391]
fixes: [F-0198, F-0199, F-0200, F-0149, F-0027, F-0204, F-0203, F-0201, F-0202, F-0162, F-0169, F-0040]
format: 3
---

RULINGS (Christian): R1 hardened never runs degraded: a policy that says
never_degrade = true (only hardened) refuses --allow-degraded before anything
runs, exit 3; every other policy keeps the escape hatch. R2 a missing or
unreadable scan date is never fresh: the decision context counts "never
scanned" as overdue and the doctor says the date is unreadable instead of
"today"; recent_error_count and update_recency_days print "not measured"
until something measures them. R3 F-0040 closes on the laptop: the 10704
character nsh-test case runs in the laptop gate, and only if it passes there
does Block C carry Fixes: F-0040. R4 an alias expands in every place nsh runs
a command (after a pipe, inside if, while, for, a brace group and a subshell)
as bash does, and the guard judges the expanded text on every door. Every
other earlier ruling stands: 389 is held for the ship intent; clippy is a
later batch. Ids: this intent is 392, the new records are F-0199 to F-0205.
Checked on origin/main 403a78c3 and on every branch of origin (81 refs): no
392, no F-0199 or higher exists.

## Vision
Security facts are read, never made up. The decision context and the doctor
say how old the last security scan really is, and say so when there is none.
The hardened sandbox refuses rather than runs unprotected, even when asked.
The shell guard reads its lists without writing to the database, and yazi's
cwd file belongs to one session. An alias works wherever a command does, and
the guard sees what the alias runs. The findings recount notices a file that
is not a real record. Tests prove the tree they were built from, not whatever
tree HOME points at, and they do not trip over each other.

## The Problem
Checked 2026-12-08 on origin/main 403a78c3 (INT-391 complete: core 5.11.0,
novashell 6.4.1, nsh-test 2.4.2, zero-doctor 1.1.2, zero-sandbox 3.1.0,
zero-insightd 0.1.3). Every claim was read in the code on that commit, and
the measured ones were run on the box (release nsh built from 403a78c3,
cargo 1.100.1, scratch HOME, state and ledger, never a live state.db).
The ledger on main reads 191 findings: 74 open, 112 solved, 5 closed.

A. STILL BROKEN (red test first, then the fix). Security first, then by file.
1. F-0199 (high, new, security) zero-doctor probes/security.rs (~97):
   core security scan writes "timestamp" as local `YYYY-MM-DD HH:MM:SS`
   (security/mod.rs ~249). The doctor parses it with parse_from_rfc3339,
   which needs a zone offset, so the parse always fails and unwrap_or(0)
   makes the age 0 days. The Security Audit line says "scanned today" after
   every scan and "consider rescan" can never show. Measured with chrono
   0.4: "2026-12-08 13:00:00" does not parse as RFC 3339.
2. F-0198 (high) decisions/mod.rs DecisionContext::capture (~66-68):
   recent_error_count 0, update_recency_days 7 and security_scan_age_days 1
   are literals. security_scan_age_days feeds risk_score (~110) and the
   "security scan outdated" lines in decisions (~223, ~934) and simulate
   (~66, ~194), so none of them can fire. The other two fields are read by
   nothing and are stored as numbers nobody measured.
3. F-0200 (high, new, security) zero-sandbox src/main.rs (~733, ~830,
   ~947, ~997): every refusal gate ends in `&& !allow_degraded`, so
   `run --policy hardened --allow-degraded` runs the command without the
   seccomp filter or the network namespace the policy requires. The policy's
   own description says "refuses rather than degrading" (INT-390 R1).
4. F-0149 (low, security) novashell safety_guard.rs guard_list_contains
   (~598-627): every deny and allow check opens state.db read-write and runs
   CREATE TABLE IF NOT EXISTS. A check writes to the database, and on a
   read-only database with no list table the deny list reads as unreadable
   (None) although there is simply no list.
5. F-0027 (low, security) novashell main.rs (~3171): yazi is handed
   `--cwd-file /tmp/nsh-cwd.tmp`, one fixed name for every session and every
   user on the machine. Two handoffs can read each other's directory, and a
   file planted at that name decides where nsh goes next.
6. F-0204 (medium, new) novashell alias expansion: measured on a pty with
   alias zzd='echo ALIASED': `zzd one`, `true && zzd two`, `echo a ; zzd
   three` and `false || zzd four` print ALIASED; `echo x | zzd p1` prints
   "zzd: No such file or directory" and `if true; then zzd iff; fi` prints
   "sh: 1: zzd: not found".
7. F-0203 (medium, new) intent/findings.rs read_records (~227-246) turns any
   F-NNNN.md into a record, even one with no frontmatter (every field
   "unknown") or whose id names another finding. files_on_disk counts the
   same file, so the recount says "they agree" while the reports show a row
   of unknowns. Today all 191 files are good; nothing would notice a bad one.
8. F-0201 (low, new) tests that read the real tree through HOME. Measured:
   with env -i and a scratch HOME that has no 0-core link, the core test
   binary fails every_live_row_of_the_real_registry_is_compared and the nsh
   test binary fails every_delete_guard_dir_exists, rm_guard_names_every_
   crate_home_and_each_exists and blocks_aliased_rm_on_repo_source (579 and
   419 others pass). They test whichever tree HOME points at.
9. F-0202 (low, new) tests/int388_chain_marks.rs and tests/int390_nsh_
   truth.rs name their scratch folder from the process id and the clock and
   create it with create, so two threads with the same clock value collide:
   "scratch root: File exists" (seen in the INT-391 runs, passes on rerun).
   core's int379_support::run_child (domains/mod.rs ~805) names its folder
   the same way with create_dir_all: two children can share one folder and
   the first to finish removes it under the other.

B. ALREADY FIXED IN CODE, NO TRAILER (proof by passing tests, then close).
10. F-0162 zero-git exit codes: quick.rs, done.rs, commit.rs and
    rollback.rs end in require_command_ok, so a failed push or revert is an
    error and main exits non-zero. The proof so far was a source scan. This
    intent adds behavioural tests in tests/int392_zero_git.rs (a scratch repo
    whose origin does not exist; a revert that conflicts).
11. F-0169 the flaky record test: it raced on the real last-exit-status
    file. INT-377 made friday_daemon_event take the status from the engine
    and INT-383 gave every test engine a scratch cache home. Proof:
    int377_a_status_file_cannot_change_the_engine_status (behavioural, child
    process) and int383_a_test_engine_gets_a_scratch_cache_home pass on both
    cargos, and 20 runs in a row of the novashell record tests pass.

C. NOT REPRODUCED ON THE BOX, CLOSED ONLY BY THE LAPTOP (ruling R3)
12. F-0040 (high) a recalled long line plus appended text ran unchanged.
    Measured on the box with the release nsh from 403a78c3 on a pty: a
    10704 character line, then Up, then " ZZMARK", then Enter stored and ran
    the appended line (history rows of 10709 and 10716 characters, the second
    ending in ZZMARK) at 80 and 220 columns, with the first line pasted or
    typed in chunks, in under 2 seconds each. INT-390's driver typed the line
    one byte at a time and timed out; that is why it was never measured.
    This intent adds the nsh-test case repl_392_f0040_a_10704_character_
    recall_plus_append_runs_both. The laptop gate runs it. The case runs nsh
    on a pty, not inside a ghostty window; that is said, not hidden.

D. NEW FINDINGS FILED BY THIS INTENT (commit 0)
F-0199, F-0200, F-0201, F-0202, F-0203 and F-0204 (fixed here) and F-0205
(medium, left open on purpose): Friday's health forecast never prints a 24h
number below 90 or a 72h number below 85 (phase2.rs ~873, max(90.0) and
max(85.0)), so a health of 40 forecasts 90. It belongs with F-0014 and F-0015
in the forecast batch, which needs its own ruling.

E. HELD OUT OF THIS BATCH
F-0130 (secrets in clear: its own security intent, it touches three tables,
one of them an immutable audit table, and needs a ruling on what counts as a
secret), F-0014, F-0015 and F-0205 (forecast: needs a design ruling and
touches the doctor line, the nsh health screen, Friday and a reaction rule),
F-0039 (not reproduced, INT-390 R3 stands), the clippy findings, and every
other open finding.

## The Solution
1. Red first, one commit: every failing test in G1 plus the guard tests and
   the zero-git proof tests.
2. One reader of the scan age. zero-doctor gains pub fn scan_age_days_at(
   path, now) and scan_age_days(): None when there is no scan file or its
   timestamp cannot be read, else the whole days since it. It reads the
   format the scan writes (local YYYY-MM-DD HH:MM:SS) and RFC 3339. A date
   in the future is unreadable, not 0. The Security Audit probe uses it:
   "scanned N days ago", "consider rescan" over 7 days, and a warn "scan
   date unreadable (<text>) -- run: core security scan" when it is None.
3. The decision context uses the same reader: security_scan_age_days becomes
   Option<i64>. None or more than 7 days adds the risk and prints "security
   scan outdated" (or "security scan never run" for None) in decisions and
   simulate. recent_error_count and update_recency_days become Option and
   None ("not measured", null in JSON). An old stored context still reads.
4. zero-sandbox: SandboxPolicy gains never_degrade (default false); the
   hardened row in zero/registry/sandbox-policies.toml sets it true. With
   that policy, --allow-degraded is refused right after the policy loads,
   before any control is applied or any command runs: exit 3 and the text
   "REFUSED -- policy hardened never runs degraded; --allow-degraded is not
   accepted". Every gate keeps refusing as before.
5. The guard opens state.db read-only and creates nothing. No list table
   means an empty list (Some(false)); any other failure stays None.
6. yazi's cwd file lives in a directory nsh creates for this process with
   mode 0700 (create, never create_all; a name that exists is skipped), and
   the file is removed after nsh reads it.
7. Aliases: each simple command nsh runs, in a pipeline stage or inside a
   compound body, goes through commands::expand_aliases for its command word
   before it runs, and the guard checks the expanded command. A line with no
   alias in it is byte for byte the same as today.
8. The recount: read_records keeps only a file that has frontmatter and an
   id equal to its file name. Every other F-NNNN.md is named under the
   recount line as "not a record: F-NNNN.md (<reason>)", the recount says
   they disagree and the exit code is 1, as for any disagreement today.
9. Tests: the four HOME readers run in a child process whose HOME is a
   scratch folder with a 0-core link to the checkout this crate was built
   from (from CARGO_MANIFEST_DIR); the two scratch_root helpers and core's
   run_child add a process counter to the name and skip a name that exists.
10. Ledger: commit 0 files this intent and F-0199 to F-0205; each fix commit
    carries its Fixes trailer; one `ledger:` commit carries Fixes: F-0162 and
    Fixes: F-0169 and names the proof tests. F-0040 waits for the laptop
    (R3). Nothing is green without a passing test.

## Limits
- In scope: zero/tools/zero-doctor/src/probes/security.rs; zero/engine/src/
  domains/decisions/mod.rs and simulate/mod.rs (the scan age and the two
  unmeasured fields only); zero/tools/zero-sandbox/src/main.rs, policy.rs,
  its tests and the hardened row of zero/registry/sandbox-policies.toml;
  zero/shell/novashell/src/safety_guard.rs, main.rs (the yazi file),
  commands/mod.rs, engine.rs and exec.rs (alias expansion only), commands/
  guards.rs and exec.rs tests (F-0201), tests/int388_chain_marks.rs and
  tests/int390_nsh_truth.rs (scratch_root only); zero/engine/src/domains/
  intent/findings.rs and bug.rs (the recount only), integrity/mod.rs (one
  test) and domains/mod.rs (run_child's folder name only); zero/shell/nsh-test/src/main.rs (new cases) and repl.rs (a raw
  write helper if needed); zero/tools/zero-git/tests (new test file only);
  the records F-0199 to F-0205; this intent.
- Out of scope: F-0130, F-0014, F-0015, F-0205, F-0039, clippy; zero-git,
  zero-core, db-browse and friday-chat code; any change to what state_of
  means; the security advisory screen in security/mod.rs; any policy other
  than hardened.
- How deep: make the stated facts true. No redesign of the sandbox, the
  guard, the decision screens or the alias table. Existing tests are not
  edited, except one that pins an invented number (list it in the commit
  body) and the four F-0201 tests, which keep their assertions and only move
  into a child process.
- Stop and ask: if a fix needs unsafe code beyond the existing set_var in
  test children; if a security guard or policy would relax; if an existing
  test other than those named must change; if Cargo.lock moves; if a proof
  test in B fails (drop that finding from the ledger commit and say so); if
  the F-0040 case fails on the box (that is a reproduction: report it).
- Done means: every gate below passes, the laptop included, with no warning
  from any warning gate. A ticked gate with empty evidence does not complete.

## Success Criteria
- [x] G1 one red commit. The red tests fail for the stated reasons and the
      guard tests pass. Red: int392_f0199_a_scan_ten_days_old_says_ten_days,
      int392_f0199_an_unreadable_scan_date_is_not_today, int392_f0199_scan_
      age_days_reads_the_scan_format, int392_f0198_a_scan_ten_days_old_is_a_
      risk_signal, int392_f0198_no_scan_at_all_is_a_risk_signal, int392_
      f0198_unmeasured_fields_are_null, int392_f0198_simulate_names_an_old_
      scan, int392_f0200_hardened_refuses_allow_degraded, int392_f0149_a_
      check_creates_no_table, int392_f0149_no_list_table_is_an_empty_list,
      int392_f0027_the_cwd_file_is_private_to_this_session, int392_f0203_*
      (two), int392_f0202_same_clock_twice_gives_two_roots (two files), and
      the nsh-test cases repl_392_f0204_alias_after_a_pipe_runs and repl_392_
      f0204_alias_inside_if_runs. Guards that pass today: int392_f0199_rfc3339_
      still_reads, int392_f0199_no_scan_file_still_warns, int392_f0198_
      a_fresh_scan_adds_no_signal, int392_f0200_hardened_without_the_flag_is_
      unchanged, int392_f0200_other_policies_still_accept_allow_degraded,
      int392_f0149_a_denied_word_is_still_found, int392_f0149_missing_
      database_is_unknown, int392_f0203_good_records_still_agree, repl_392_
      f0204_alias_after_and_still_runs, repl_392_f0204_guard_judges_an_alias_
      after_a_pipe, repl_392_f0040_a_10704_character_recall_plus_append_runs_
      both and the four int392_f0162 zero-git tests. F-0201's red is the
      measured run: the four named tests fail under a HOME with no 0-core link.
      ruling: confirmed on int-392 1144b627, the one red commit, with afb65944 filing the intent and F-0199 to F-0205 first
      evidence: Box on 1144b627, the one red commit: the commit body lists 16 red tests with the reason each failed, among them int392_f0199_a_scan_ten_days_old_says_ten_days (scanned today), int392_f0198_unmeasured_fields_are_null (the values are 0 and 7), int392_f0200_hardened_refuses_allow_degraded (exit 0, the command runs) and repl_392_f0204_alias_after_a_pipe_runs (zzd: No such file or directory). The guard tests listed there pass. afb65944 files the intent and F-0199 to F-0205 first.
      ask: the tests fail before the fix and for the right reason

- [x] G2 the scan age (F-0199, F-0198): the red tests are green; the doctor
      and the decision context read the age through scan_age_days; an old
      scan warns, a missing or unreadable date is never "today", and a fresh
      scan adds no signal.
      ruling: confirmed on int-392 2534b3e8 and 27b95027, red first in 1144b627
      evidence: Box on a7c16385, cargo 1.88.0 and 1.100.1: the int392_ tests for the scan age pass in the named run of 35 ok. 2534b3e8 makes the doctor read the scan file timestamp and 27b95027 makes a missing or unreadable scan date overdue (R2). Laptop on a7c16385, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the named run printed 35 ok and 0 FAILED, proof-tests-ok.
      ask: a security warning can fire when it should

- [x] G3 the sandbox (F-0200): hardened with --allow-degraded exits 3 and
      the command never runs; hardened without the flag and every other
      policy behave exactly as on main; all int381 contract tests pass.
      ruling: confirmed on int-392 1bae2f80, red first in 1144b627
      evidence: 1bae2f80 adds never_degrade = true to the hardened row only, and hardened with --allow-degraded exits 3 before the command runs (R1). The INT-381 contract test int381_allow_degraded_runs_when_net_is_missing now expects exit 3 and the text never runs degraded, the one existing test this batch changed on purpose. Laptop on a7c16385: 0 FAILED in the workspace test run.
      ask: hardened refuses rather than runs unprotected

- [x] G4 the shell (F-0149, F-0027, F-0204, F-0040): the guard check creates
      no table and opens read-only; the yazi file is in a 0700 folder of this
      process; an alias runs after a pipe and inside if, and the guard
      refuses an aliased FORBIDDEN command after a pipe; the 10704 character
      case passes on the box.
      ruling: confirmed on int-392 69f58494, da8493f6 and f2190faa, and the fix-ups 4e2e3709, 546479aa, 63ec4e2a and e6cbdabb and a7c16385
      evidence: 69f58494 opens the guard list read-only, da8493f6, 4e2e3709 and 546479aa give yazi a private 0700 directory that is removed when yazi returns and never reuse a planted symlink, and f2190faa expands an alias in every command position (R4). f2190faa also expanded cat after a pipe, so a cat alias (bat on the laptop) drew its box there. e6cbdabb and a7c16385 keep the name cat when cat reads from a pipe, including a cat first inside a subshell or group after a pipe. Box on 2026-12-08 with alias cat set to a stand-in that prints BATBOX, on a pty: echo pipe-in piped into (cat; echo pipe-after) printed BATBOX on the nsh built from e6cbdabb and printed pipe-in then pipe-after with no BATBOX on a7c16385. Laptop on a7c16385: repl_392 was 10 of 10 pass on debug and on release, and repl_392_f0040 passed in 1242 ms debug and 1085 ms release.
      ask: the guard reads, the alias works, nothing is shared in /tmp

- [x] G5 warnings: on cargo +1.88.0 and on cargo 1.100.1, `cargo build
      --locked --workspace --all-targets`, `cargo build --locked --release
      --workspace` and `cargo doc --locked --workspace --no-deps` each print 0
      lines starting with `warning`.
      ruling: confirmed on the box on a7c16385 with cargo 1.88.0 and 1.100.1, and on the laptop on a7c16385 with plain cargo 1.100.1, 0 warning lines each
      evidence: Box on a7c16385: dev all-targets, release workspace and doc workspace no-deps each print 0 lines containing warning on cargo 1.88.0 and on cargo 1.100.1. Laptop on a7c16385, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the gate printed dev-warnings-0, release-warnings-0 and doc-warnings-0.
      ask: no warning in dev, release or docs

- [x] G6 tests: `cargo test -q --locked --no-fail-fast` for core, novashell,
      nsh-test, zero-doctor, zero-sandbox, zero-git, zero-core, zero-insightd,
      friday-chat and db-browse passes on both cargos; the core and novashell
      test binaries also pass under a scratch HOME with no 0-core link
      (F-0201); the two scratch_root files pass 20 runs in a row (F-0202);
      every proof test named in B passes by name.
      ruling: confirmed on the laptop on a7c16385, 0 FAILED; the box has one zero-doctor failure from its scratch HOME, named in the evidence
      evidence: Box on a7c16385, cargo 1.100.1 and cargo 1.88.0: 1404 tests passed and one failed, run::tests::the_quick_scan_is_the_critical_tier_and_nothing_else in zero-doctor, because the scratch HOME cannot read the check set (No such file or directory). Laptop on a7c16385, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): 35 test result: ok lines, 0 FAILED, workspace-tests-ok; named run 35 ok, 0 FAILED, proof-tests-ok.
      ask: tests prove the tree they were built from

- [x] G7 ledger (F-0203): F-0199 to F-0205 are filed in commit 0; the
      Fixes trailers exist only for findings whose test passes (9 fix
      commits and the two proof findings); F-0205 and F-0040 stay open on the
      branch; a junk record makes the recount disagree and names the file;
      `core intent validate` and `core bug check` report nothing new; `core
      bug list` on the branch reads 198 findings, 70 open, 123 solved, 5
      closed.
      ruling: confirmed on int-392 afb65944 and 3867f0e0 and on the laptop on a7c16385
      evidence: Laptop on a7c16385, plain cargo 1.100.1 (Arch rust 1:1.100.1-1): the gate printed bug-list-ok (198 findings: 70 open, 123 solved, 5 closed, 0 unknown), f0198-fixed-ok, f0205-open-ok, recount-ok and validate-ok (All 77 intents valid). On the branch F-0040 and F-0205 stay open. This Block C commit carries Fixes: F-0040 because G9 passed (R3), and checks the ledger after that commit.
      ask: no finding is green without a passing test

- [x] G8 box proof, no commit: env -i, scratch HOME and ledger, no live
      state.db; the red tests then green; the guard tests pass before and
      after; the full nsh-test failure list equals main's apart from the new
      cases; no push except int-392.
      ruling: confirmed on the box on a7c16385, no commit
      evidence: Box 2026-12-08, scratch HOME with the cat alias, no live state.db, no push. nsh-test 339 cases on a7c16385: 312 passed, 6 skipped, 21 failed. The same nsh-test against the nsh built from origin/main 403a78c3: 308 passed, 6 skipped, 25 failed. Every failure on a7c16385 also fails on main, and the four extra failures on main are new repl_392 alias cases. On e6cbdabb two cat-in-a-subshell cases failed; both pass on a7c16385.
      ask: nothing a user can see changed except the lines named

- [x] G9 laptop: plain cargo (never cargo +toolchain): G5 and G6 with the
      warning counts printed; doors 4 of 4; the nsh-test case repl_392_f0040
      passes on the laptop (R3).
      ruling: confirmed on the laptop on a7c16385, R3 met, so this Block C commit carries Fixes: F-0040
      evidence: Laptop on a7c16385, plain cargo 1.100.1 (Arch rust 1:1.100.1-1), 2026-12-08: all 61 gate steps passed and ended with gate-ok on main. 0 warnings on dev, release and doc, 35 test result: ok lines and 0 FAILED, 35 named ok, doors 4 passed 0 failed, repl_392 10 of 10 on debug and on release. R3 is met: repl_392_f0040_a_10704_character_recall_plus_append_runs_both passed on the laptop in 1242 ms debug and 1085 ms release, so F-0040 closes in this Block C.
      ask: the laptop agrees

- [x] G10 laptop, the ledger: `core bug report` and `findings` show F-0199 to
      F-0205 under NEW and the nine fixed ones under FIXED; after Block C
      (Fixes: F-0040 when G9 passed) `core bug list` reads 198 findings, 69
      open, 124 solved, 5 closed.
      ruling: confirmed on the laptop on a7c16385 before Block C, and by the ledger checks in this Block C after its commit
      evidence: Laptop on a7c16385 before Block C: core bug report reads still needs fixing 70 (high 1, medium 20, low 48, unrated 1), fixed 123, closed without fix 5, new 14 since 2026-12-08, and the recount agrees. After this Block C commit the gate checks in this paste expect 198 findings, 69 open, 124 solved, 5 closed, with F-0040 fixed. The findings screen itself was not opened on the laptop in this gate.
      ask: the report matches the ledger

## Job order
ONE Cursor job on branch int-392 (hyphen), from origin/main 403a78c3:
commit 0 files this intent and F-0199 to F-0205; J1 the red commit; J2
zero-doctor probes/security.rs (F-0199); J3 decisions/mod.rs and simulate/
mod.rs (F-0198); J4 zero-sandbox (F-0200); J5 safety_guard.rs (F-0149); J6
main.rs yazi file (F-0027); J7 alias expansion (F-0204); J8 findings.rs and
bug.rs (F-0203); J9 the HOME readers (F-0201); J10 scratch_root (F-0202);
J11 the ledger commit (F-0162, F-0169); then J12 the box proof and the push
of branch int-392 only. Every commit carries the seal of this plan; fix
commits carry `--trailer "Fixes: F-NNNN"`. Eric reviews. Christian merges,
seals, ships and runs d.

## Versions
Do not bump any crate on the branch. The close bump, confirmed by Christian
when he runs Block 0: core minor 5.11.0 to 5.12.0 (the decision context reads
the scan age and names a missing scan, the recount names a junk record);
zero-doctor minor 1.1.2 to 1.2.0 (the real scan age and a new public reader);
zero-sandbox minor 3.1.0 to 3.2.0 (a new policy field; hardened refuses
--allow-degraded); novashell patch 6.4.1 to 6.4.2 (aliases after a pipe and
inside if, a read-only guard, a private yazi file); nsh-test patch 2.4.2 to
2.4.3 (new cases). Unchanged: zero-git 5.3.1 (tests only), zero-core 1.6.0,
zero-insightd 0.1.3, friday-chat 2.1.7, db-browse 2.2.0, ship 1.0.3 and
every other crate. The close command is cicomplete 392 --bump core=minor
--bump zero-doctor=minor --bump zero-sandbox=minor --bump nsh=patch --bump
nsh-test=patch with every other crate skipped.

## Close record
Written at close on 2026-12-08 by Block C, which Christian runs.
Seal. One sealed plan governs INT-392: 7eda813b0a226ce2. Every one of the 22 branch commits carries it as its Seal trailer, so does this record commit, and at close that plan text is kept under refs/notes/seals on each of them, so core intent seals re-checks every one. The release commit carries Release: instead of Seal: and keeps the same note.
Changes beyond the plan text, accepted at close. f2190faa made an alias expand in every command position, and that also expanded cat after a pipe, so the laptop cat alias (bat) drew its box there. e6cbdabb keeps the name cat when that command reads from a pipe, and a7c16385 does the same for a cat first inside a subshell or group after a pipe. A plain cat that leads still expands. The F-0201 tests were vacuous: the child filter kept the crate prefix, so the child ran zero tests. d2ae6451 and 823f797e make each parent require one test that ran and passed. 63ec4e2a makes the pipe guard case require the refusal, because it passed on main. 4e2e3709 and 546479aa remove the yazi directory when yazi returns and refuse a planted symlink. 306900a2 raised the registered-case lock and edited the existing test int374_case_names_match_the_committed_list for it; the lock is 339 at the tip. 1bae2f80 changed the existing INT-381 contract test to expect exit 3 for hardened with --allow-degraded (R1).
Ledger. 3867f0e0 is the empty ledger commit with Fixes: F-0162 and F-0169. This record commit carries Fixes: F-0040, because the laptop gate on a7c16385 passed repl_392_f0040 (R3).
Open on purpose: F-0205 stays open, with F-0014 and F-0015 for the forecast batch. Not in this intent: F-0130 (secrets), F-0039 and clippy.
Versions at close: core minor 5.11.0 to 5.12.0, zero-doctor minor 1.1.2 to 1.2.0, zero-sandbox minor 3.1.0 to 3.2.0, nsh patch 6.4.1 to 6.4.2, nsh-test patch 2.4.2 to 2.4.3. zero-git 5.3.1 has only new tests and does not bump.
