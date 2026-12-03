---
id: 385
date: 2026-12-03
type: fix
title: "nsh-test states what it tests and what it needs, the nine cases that fail under a scratch HOME are fixed or say plainly why they skip, and devshell refuses a HOME that is not the account home"
status: in-progress
tags: [nsh-test, devshell, tests, security, banner]
depends_on: []
format: 3
---

## Vision
A green nsh-test run means what its header says. The header
names the suite, the shell it measured and the build of that
shell, where the suite ran from, which home and which
databases it used, and how many cases exist. The footer says
how many passed, failed and could not run, and why. A case
that needs something the run does not have says so and
skips by name; it never fails for a reason that is not the
shell, and it never reaches for a file in the real home to
get what it needs. devshell, the sandbox the suite probes,
stops promising an empty home it cannot deliver.

## The Problem
Re-checked 2026-12-03 on origin/main
05d7250ea0a7ecc14ce993868d1a06fdd59a2d46 (core 5.9.1,
zero-core 1.6.0, novashell 6.2.7, nsh-test 2.2.10). Follows
INT-383. Every measurement ran on a box with cargo 1.88.0,
env -i, a scratch HOME under /tmp and a scratch
ZERO_STATE_DIR and ZERO_STATE_DB; no live state.db was
opened. Line numbers are on 05d7250e. Docs and finding text
were not trusted; each claim was read in code or re-run.

1. Nine cases fail on the laptop under env -i with a scratch
   HOME (Christian, INT-383 G11), on main and on int-383
   alike. Causes, by case:
   a. pwd_returns_path (main.rs 825). It asserts that the
      output of pwd contains $HOME. The harness runs the shell
      with NSH_KEEP_CWD=1 (main.rs 352), so pwd prints the
      directory nsh-test was started in, resolved to its real
      path. That directory is under $HOME only when the suite
      is started from a checkout that lives inside the home.
      With HOME a scratch directory holding a link to the
      checkout, the answer is the real checkout path.
      Measured: expected "/workspace/nt-intent/src" to
      contain "/tmp/nti-lap". A test bug.
   b. core_doctor_check_reads_only (2442), core_doctor_check_
      fingerprint (2518), core_fingerprint_show_colours
      (2607) and core_fingerprint_lifecycle (2713). Each runs
      Command::new("core") (2467, 2537, 2630, 2729), which is
      whatever core PATH finds first, not the core built from
      the tree, the stale-binary mistake INT-110 recorded; with
      no core on PATH it is "cannot run core". Each also reads
      the ledger at $HOME/.local/state/zero/state.db (2456,
      2534, 2627, 2726) instead of the ledger the run owns.
      Under a scratch HOME that file does not exist: core
      reports "state.db absent" and exits 1, and the first
      case cannot copy it. On a real HOME, three of the four
      (2534, 2627, 2726) point core at the LIVE ledger itself,
      not a copy. The need is real (core refuses to start with
      no ledger) and the answer already exists: running nsh
      once with ZERO_STATE_DB set creates a ledger (measured:
      81920 bytes, and core fingerprint show then exits 2 as
      the cases expect). A harness gap and a test bug, and the
      live-ledger reach is a safety defect in the tests.
   c. devshell_commands_are_on_path (3348). It checks the
      links in $HOME/.local/bin, which is ship's deployment of
      the scripts. A scratch HOME has no deployment. This case
      probes the user's installation, not the shell: it can
      only mean something against the account home.
   d. deadwood_strict_gate_passes (3724, repl.rs 97). The
      binary comes from DEADWOOD_BIN or the deployed
      $HOME/.local/bin/zero-deadwood; under a scratch HOME
      neither exists. Looking next to the nsh-test binary
      (target/debug, where cargo puts it) finds it, but the
      gate then also needs every deployable tool binary on
      PATH (measured: 12 flagged, "no binary on PATH" when
      only some are built). A harness gap: the suite must
      say what it needs.
   e. repl_277_g3_core_absent_from_path_still_starts (4504).
      The case removes PATH directories ending in /.local/bin,
      then its own control refuses if core still resolves. A
      PATH that also holds target/debug (the G11 run: PATH
      has target/debug, where cargo test -p core built core)
      still finds core, and the control, correctly, fails the
      row. Measured: "core still resolves from .../target/
      debug". A test bug: it must remove every directory that
      holds a core, not guess at one name.
   f. devshell_class_nothing_writable_or_connectable (1873).
      Not reproduced as a failure on the box (it passes
      there, 9154 ms), so the laptop message is needed to
      name it; see the confirmed mechanism in item 2.
2. A product defect behind f. zero/scripts/devshell builds
   its overlays and its Law 0 probe around the variable
   HOME, not around the account's home from the password
   file. With HOME a scratch directory, only that directory
   is replaced by an empty overlay; the account's real home
   stays fully readable inside the sandbox, with every
   socket and credential it holds. Measured on the box:
   HOME=/tmp/x devshell sh -c "ls -A /home/box" lists the
   real home (.bashrc, .cache, .cargo, .config) from inside,
   and Law 0 passes. devshell's own text says home inside
   starts empty and undeclared names are absent by
   construction; that holds only when HOME is the account
   home. The class case walks every socket in the tree and
   tries connect(); a live agent socket under the real home
   is a hole it can find. A sandbox that cannot deliver a law
   refuses; this one does not know it failed. Security first.
3. The banner and the title (main.rs 8096 to 8190, 8260,
   7858) say less than they should, and some of it is
   untrue:
   a. The title is "nsh-test v2.2.10" with no subject. The
      help text says "the NovaShell behaviour suite",
      Cargo.toml says "nsh permanent regression suite --
      INT-202", README says "nsh permanent regression
      suite", and zero/registry/tools.toml 326 says "fsh
      regression and bash-conformance suite" (fsh is the old
      name). Four descriptions, none equal.
   b. "under test: 6.2.7" shows a version only (8139). The
      build id the shell reports with it is read and
      thrown away, and the path is shown only on a byte
      mismatch. The source-version check reads the relative
      path zero/shell/novashell/Cargo.toml (8158), so run
      from any other directory it is silent without saying it
      did not check.
   c. The header does not say which HOME, state database or
      cache the run uses, or where its results are stored.
      store_results (7791) writes to zero_core::paths::
      state_db() on every run, including a filtered run, and
      writes friday_knowledge rows.
   d. The count is not in the header, and the footer prints
      "Results: N / M passed" with M leaving out the cases
      that could not run (8261); the skipped line appears
      only when something skipped (8268), with no reasons
      summary, no total and no duration.
   e. --category=<c> runs the whole suite and filters only
      the lines it prints (8210, 8216). A name that matches
      nothing prints "Results: 0 / 0 passed" and "All tests
      passed" and exits 0. Measured on the box: 325 cases
      ran and were stored, rc=0 (log kept). A failure in a
      case outside the filter does not change the exit code.
   f. The stored Friday fact says "(100%%)": format! does not
      treat %% as an escape, so the text carries two percent
      signs (7858, 7867). It also says "All categories:
      heredoc, pipes, regression, tilde, vocabulary" when
      the suite has ten.
   g. --coverage lists six categories and omits repl,
      signals, hostile and leak (8282), then prints a fixed
      line "Untested paths: parallel blocks, signal handling,
      fd leak detection" (8312) although categories named
      signals and leak exist. --help does not mention
      --coverage, --perf, --version, the exit codes, or
      DEADWOOD_BIN (it names NSH_BIN and NSH_TEST_JOBS only).
   Not included: banner findings 15 to 17 (their own intent)
   and the shell's own banner.
4. Why a green run can be a lie today. Because of 1 and 3e,
   a run under a scratch HOME is red for reasons that are not
   the shell, so people stop reading the failures; and
   nothing in the header says that the run was a scratch run.

## The Solution
1. devshell (security, first). devshell and devshell-lib
   resolve the account home from the password file and
   refuse to start (exit 1, a message naming both homes)
   when HOME is a different directory, unless an explicit
   opt-in variable DEVSHELL_ALLOW_FOREIGN_HOME=1 is set, in
   which case the banner line says home=NOT-THE-ACCOUNT-HOME.
   No law is relaxed; one refusal is added. (Decision for
   Christian: refuse, or also overlay the account home.)
2. Harness helpers. nsh-test gains: core_bin() (the core next
   to the nsh-test executable, else the deployed one, else
   the case skips naming the build command; never PATH),
   seeded_ledger(dir) (runs the shell under test once with
   ZERO_STATE_DB inside the run directory, so every ledger a
   case touches is created by the run), deadwood_bin() with
   the same next-to-executable arm, and account_home() (the
   password-file home). No case reads $HOME/.local/state.
3. The nine cases. a: compare pwd with the real path of the
   launch directory. b: use core_bin() and a seeded ledger;
   the live ledger is never named; a machine that cannot read
   all nine fingerprint inputs (measured: a VM with no board
   id makes record refuse) skips with the input named. c: a
   deployment probe, so it skips when HOME is not the account
   home, naming the reason, and stays red on the account
   home. d: deadwood_bin() as above, and a missing binary
   skips naming the build command. e: remove every PATH
   directory that holds a core, keep the control. f: the
   class case skips when HOME is not the account home and
   uses the devshell refusal as its own assertion row there.
   A skip is the existing three-state Outcome; skips are
   counted and listed.
4. Strict mode. NSH_TEST_STRICT=1 (and --strict) turns any
   skip into a failure, so a gate can demand a full run. The
   banner says STRICT. Default is unchanged.
5. Banner, title, footer. A pure module (banner.rs) renders
   them from facts; main only gathers facts. Spec in the
   README of the package and in J4. In short: one honest
   title (nsh-test X -- the NovaShell behaviour suite, the
   same words in --help, Cargo.toml, README and tools.toml),
   case and category counts, the shell with version, build
   id and path, the source check with its three answers
   (matches, mismatch, not checked and why), HOME marked
   account or scratch, the ledger and cache in use, where
   results go, workers, strict. Footer: passed, failed and
   skipped with reasons, total, duration, and an exit code
   that is 0, 1 or 2 (2 for a bad argument). --category
   runs only that category, an unknown name exits 2 with the
   list, a partial run does not overwrite the stored last-
   run fact, "All tests passed" prints only when at least one
   case ran and none failed. Fix the doubled percent signs and
   the category list. --coverage lists every category and
   drops its fixed prose. --help documents every flag,
   variable and exit code.
6. Nothing else relaxes. No shell behaviour changes, no
   case is deleted, no assertion is weakened except by being
   made to say what it needs: each changed case keeps its
   assertion and gains a precondition.

Tests are named int385_ (as int383_ was for INT-383), all added in J1 (tests only, no production
change). Red on main: the devshell refusal, the unknown
category, the percent signs, the banner renderer, the
source scans for Command::new("core") and the live ledger
path. Each uses a scratch directory, a pure function or a
source scan; none touches a real home, a real cache or a
live state.db. cargo build and test on the laptop use plain
cargo; the nsh-test build must include -p core and -p
zero-deadwood so the siblings exist.

## Limits
- In scope: zero/shell/nsh-test/src/main.rs,
  zero/shell/nsh-test/src/repl.rs, a new
  zero/shell/nsh-test/src/banner.rs, zero/shell/nsh-test/
  Cargo.toml (description only), README.md and CHANGELOG.md
  of nsh-test, zero/scripts/devshell and
  zero/scripts/devshell-lib, the nsh-test row description in
  zero/registry/tools.toml, and Cargo.lock only if cargo
  changes it (it must not).

- Out of scope: finding 22 in both halves; banner findings
  15, 16 and 17; the shell's own banner; any production code
  in novashell, core or zero-core; the devshell laws other
  than the one added refusal; changing where nsh-test stores
  its results (the banner only says where); zero-gate and
  zero-doctor; the cloud-VM safety_guard int372 failure; new
  cases beyond the int385_ tests; any later finding in the
  approved order; and versions other than the close bump
  under Versions.

- How deep: make the nine cases pass or skip for a stated
  reason, close the devshell HOME hole, and make the header
  and footer true. Not a rewrite of the harness or of
  devshell.

- Stop and ask: if a case cannot be made to fail for the
  reason in The Problem, if the devshell refusal breaks a
  case other than the named ones, if a fix needs a production
  change outside devshell, or if the laptop failure text of
  devshell_class does not match item 2.

- Done means: G1 through G4, G10 and G11 below pass, the
  laptop included. A ticked gate with empty evidence does not
  complete.

## Success Criteria
- [x] G1 red first: tests only, no production change, the
      int385_ tests. Each fails on main for the reason in
      The Problem and passes after its gate.
      ruling: confirmed on int-385 4986732d
      evidence: J1 red tests int385 only. On main they fail for the reasons in The Problem. J1 changes no behaviour.
      ask: the red tests fail on main for the reason in The
      Problem, and no production function was changed

- [x] G2 the harness and the nine cases (J2). Under env -i
      with a scratch HOME, nsh-test shows zero failures among
      the nine; each of them passes or skips naming its
      reason; a skip never hides a failure on the account
      home; no case names the live ledger; no case runs core
      from PATH.
      ruling: confirmed on int-385 bab7c14f
      evidence: Laptop 2026-12-03 under env -i with a scratch HOME on int-385 94d6830c: nsh-test 322 of 322 passed, 3 skipped by name with a reason, 325 cases in 19 s, no failed line. The int385 filter 20 passed.
      ask: the nine are fixed for the reason found, not
      silenced

- [x] G3 devshell refuses a foreign HOME (J3). HOME=scratch
      devshell exits 1 naming both homes and runs nothing;
      the account home still starts and every existing
      devshell case still passes; the opt-in banner reads
      home=NOT-THE-ACCOUNT-HOME.
      ruling: confirmed on int-385 277fe702, follow-up fix in 94d6830c
      evidence: Laptop 2026-12-03: devshell refuses a HOME that is not the account home. Under the scratch HOME the two devshell cases skip naming INT-385 G3. A J5 follow-up made devshell_write_inside_never_reaches_host skip by name and added a scan test that every devshell case names the foreign home skip.
      ask: the one added refusal, nothing relaxed

- [x] G4 banner, title, footer and arguments (J4). The
      header, footer, help, category, strict, percent and
      coverage items in The Solution 4 and 5 hold; the same
      description text appears in Cargo.toml, README,
      --help and tools.toml.
      ruling: confirmed on int-385 eb1443e9, follow-up fix in 94d6830c
      evidence: Laptop 2026-12-03: one title, header and footer with counts and skip reasons. NSH_TEST_STRICT=1 on the regression category listed 3 skips as failures and exited non-zero. nsh-test --category=bogus printed the category list and exited 2. A J5 follow-up added the strict footer line and fixed the crate directory ratchet.
      ask: the header is true and an unknown category cannot
      be green

- [x] G10 box proof, no commit: env -i, scratch HOME, scratch
      ZERO_STATE_DIR; the int385_ tests, the nsh-test and
      novashell suites, a full nsh-test run under a
      laptop-like PATH (target/debug first), the same run
      under the account home on the box, strict mode, a
      bogus category, results compared with main, clippy and
      rustfmt not above main. No live state.db. No push.
      ruling: confirmed on the box on 94d6830c, no commit
      evidence: Box proof on the Cursor cloud VM for J4 and J5, no commit. It found the crate directory ratchet and devshell regressions that J5 fixed. Remaining VM failures are VM only: no fd, no zero-gate, checkout not named 0-core, deadwood needs deployed binaries.
      ask: nothing a user can see changed except the lines
      named under The Solution

- [x] G11 laptop: plain cargo build of nsh-test, core and
      zero-deadwood, the int385_ filter and the suites, the
      Block 2 style scratch run (it must show no failure,
      with any skip named), a bogus category (exit 2), ship
      of nsh-test after the close bump, and d. Never cargo
      +toolchain.
      ruling: confirmed on the laptop on 94d6830c
      evidence: Laptop 2026-12-03 on 94d6830c: tests-ok from Block 1 (int385 20 passed, nsh-test 44, novashell 407, other crates 522 and more all passed), full scratch HOME run SUITE-RC0 322 of 322, strict exit non-zero, bogus category exit 2, no last-exit-status file under the scratch HOME, d 27 of 27 healthy 100 percent.
      ask: the laptop agrees

## Job order
Job I files this intent on branch int-385 (hyphen), one
commit, no other file. J1 is G1 (red tests, one commit).
After J1, J2, J3 and J4 may run side by side: J3 touches only
the devshell scripts; J2 and J4 both edit main.rs, in
different regions (J2 the cases and helpers, J4 main, the
store function and the new banner module); if two finish
together the later push rebases onto int-385 and never
force-pushes. J10 is G10 on a box, no commit. G11 is the
laptop. Agents push branch int-385 only. Eric reviews.
Christian merges, seals, ships and runs d.

## Versions
Do not bump any crate on the branch. The close bump, to be
confirmed by Christian at close (running Block 0 approves
this plan), is:
- nsh-test minor 2.2.10 to 2.3.0 (new flags, a new header
  and footer, new exit code 2; a shipped tool)
Unchanged: core 5.9.1, zero-core 1.6.0, novashell 6.2.7 (no
novashell source changes; cicomplete is told bump nsh=skip),
zero-sandbox 3.1.0, zero-daemon 5.0.2, zero-ade 1.0.3,
db-browse 2.2.0, zero-git 5.3.0, zero-insightd 0.1.2,
friday-chat 2.1.6, zero-gate 0.2.0, zero-doctor 1.1.1.
devshell is a script, not a crate. The close command is
cicomplete 385 --bump nsh-test=minor --bump nsh=skip, with
the matching registry, README and Cargo.lock rows (INT-287,
INT-292).
