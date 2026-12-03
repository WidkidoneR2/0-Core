---
id: 382
date: 2026-12-03
type: fix
title: "db-browse refuses unconfirmed writes, zero-git exits non-zero when push or revert failed, insightd unknown args are not Status and Status does not panic if no db, friday-chat fails soft with a correlation id, fmt gate does not re-stage unstaged changes"
status: in-progress
tags: [db-browse, zero-git, zero-insightd, friday-chat, zero-gate, tests]
depends_on: []
format: 3
---

## Vision
These five tools refuse rather than fail open. db-browse opens
the live database read-only by default and will not run a
write statement unless the operator passes --write and types
WRITE. zero-git quick, commit, done and rollback exit non-zero
when a push or a revert they attempted has failed. insightd
does not treat unknown arguments, including --version, as
Status, and Status does not panic when the database is
missing. friday-chat does not unwrap friday_knowledge: it
fails soft with a message, and it records a non-empty
correlation id through the existing record API. The
formatting gate does not re-stage a file that still has
unstaged changes.

## The Problem
Re-checked 2026-12-03 on origin/main
735cd6a72b078a6862ca786d24cfa31977726b2b (core 5.9.1,
zero-core 1.6.0, novashell 6.2.7, db-browse 2.1.3, zero-git
5.2.1, zero-insightd 0.1.1, friday-chat 2.1.5, zero-gate
0.1.2, zero-sandbox 3.1.0). Every test and every command ran
with env -i, a scratch HOME, a scratch XDG_STATE_HOME and a
scratch ZERO_STATE_DIR. Nothing under the laptop home was
touched and no live state.db was opened. This is the next
doctor intent after INT-381. It takes five still-open
findings from the panics and unsafe-exits group Christian
approved as the next repair, each re-checked against this
commit: finding 48 first (security), then 42, 49, 46 and 47.
None of these five is too large for one intent: each is a
small, isolated crate change, and jobs that touch different
files can run side by side after the red tests. Line numbers
are on 735cd6a7.

1. db-browse runs any SQL, including DELETE and DROP, on the
   live database (finding 48).
   zero/tools/db-browse/src/main.rs 117 to 118: App::new
   opens the database with open_state_db(), which is
   read-write (zero/tools/zero-core/src/state_db.rs 34).
   open_state_db_readonly() already exists at state_db.rs 39;
   the sentinel table is shell_history.
   main.rs 312: run_sql(db, sql) executes the string as
   written. There is no check for SELECT, no refusal of
   DELETE, DROP, INSERT or a PRAGMA assignment, and no
   write-mode flag.
   main.rs 307 to 310: query_table builds a SELECT and calls
   run_sql with two arguments.
   main.rs 611 to 612: main collects argv; there is no
   --write flag and no confirmation prompt. A query typed
   into the tool, including DELETE FROM or DROP TABLE, runs
   on the opened live database.

2. zero-git quick, commit, done and rollback exit 0 when a
   push or a revert has failed (finding 42).
   zero/tools/zero-git/src/main.rs maps Err to exit 1 and
   Ok to exit 0. The four commands return Ok(()) after they
   print that the push or the revert failed, so the process
   still exits 0.
   commands/quick.rs 45 to 50: after "Push failed" it
   returns Ok(()).
   commands/done.rs 51 to 55: the same.
   commands/commit.rs 399 to 410: push is optional (the user
   may decline); when a requested push fails it prints
   "Push failed" and still returns Ok(()).
   commands/rollback.rs 223 to 228: after "revert failed"
   it returns Ok(()).

3. insightd treats unknown arguments, including --version,
   as Status, and Status panics when the database is missing
   (finding 49).
   zero/tools/zero-insightd/src/main.rs 10 to 16: from_args
   matches start, insights, log and signal-log; the default
   arm is Cmd::Status. --version, -V, --help, -h, help and
   any other unknown word all run Status.
   main.rs 22 and 268 to 269: open_db opens the path
   read-write, and Status calls open_db().expect("db error").
   The same expect is on Insights, Log and Start (297, 302,
   316). When the file is missing, the process panics and
   exits 101 instead of printing an error and exiting 1.

4. friday-chat unwraps friday_knowledge and records no
   correlation id (finding 46).
   zero/tools/friday-chat/src/main.rs 337 to 338:
   friday_facts does prepare("SELECT fact FROM
   friday_knowledge ...").unwrap(). The same unwrap style
   is on friday_patterns (314), friday_events (291) and the
   intent_commits query in friday_intent (270). A missing
   table panics the process.
   main.rs 137 to 157: log_conversation calls the record
   API with no correlation id. zero-core already has
   record_with_correlation in
   zero/tools/zero-core/src/events.rs 52, which is the clean
   existing API.

5. The formatting gate re-stages whole files even when they
   have unstaged changes (finding 47).
   zero/tools/zero-gate/src/main.rs 346 to 376: gate_rustfmt
   runs cargo fmt on every staged .rs path, then git add on
   those paths, with no check for unstaged changes. That
   can copy unstaged work into the index.
   Verdict has no Debug derive; tests must not format a
   verdict with {:?}.

## The Solution
1. Finding 48. A helper browse_open(write_confirmed) opens
   the database: read-only via open_state_db_readonly() when
   write_confirmed is false, and read-write via
   open_state_db() only when it is true. App::new takes a
   write_mode flag and calls browse_open; its body does not
   call open_state_db() directly, so a source test can see
   the default path. is_read_sql allows SELECT, EXPLAIN,
   VALUES, WITH ... SELECT, and PRAGMA without an equals
   sign. It refuses INSERT, UPDATE, DELETE, DROP, ALTER,
   CREATE, REPLACE, ATTACH, DETACH, VACUUM, REINDEX,
   ANALYZE, a PRAGMA assignment, and a second statement.
   run_sql(db, sql, write_mode) refuses when write_mode is
   false and is_read_sql is false: the headers are
   ["error"] and the message contains "refused" and
   "write mode". query_table calls run_sql with
   write_mode false. The CLI flag --write must be followed
   by typing exactly WRITE on stdin; otherwise the tool
   bails and the database is not opened.
2. Finding 42. A helper pub(crate) fn require_command_ok(ok:
   bool, what: &str) -> anyhow::Result<()> lives in
   commands/mod.rs. After the existing "Push failed" or
   "revert failed" print, the command returns
   require_command_ok(...). commit.rs uses a push_failed
   flag because push is optional (the user may decline, and
   that path stays Ok). main.rs already maps Err to exit 1.
3. Finding 49. from_args gains Version (--version or -V),
   Help (--help, -h or help) and Unknown(s). Unknown and
   the help/version arms do not run Status; unknown exits
   2. Bare argv or status still runs Status.
   open_db(write: bool) -> Result<Connection, String> opens
   read-only when write is false (Status, Insights, Log; no
   WAL pragma) and read-write when write is true (Start).
   There is no expect("db error"). A missing database
   prints an error and exits 1, not 101.
4. Finding 46. correlation_id() is the non-empty value of
   NSH_SESSION_ID, or friday-chat:{pid} if that variable is
   unset or empty (never a blank id). log_conversation
   calls record_with_correlation with that id.
   mapped_rows fail-soft: friday_facts, friday_patterns,
   friday_events and the intent_commits query in
   friday_intent return a message instead of panicking. The
   facts message contains "friday_knowledge is not
   available (no table)".
5. Finding 47. has_unstaged_changes runs git diff --quiet
   -- path (exit 0 is clean, exit 1 is dirty). If a staged
   .rs file has unstaged changes, gate_rustfmt returns
   Verdict::Fail whose message contains "unstaged", and it
   does not run cargo fmt or git add on that file. If the
   path is clean, it formats and re-stages as it does now.
   Tests build a scratch cargo and git repo; they never use
   the product tree, and they never format a Verdict with
   {:?}.

Tests are named int382_, 24 in all, all added in J1 (tests
only, no production change). Of the 24, 6 pass on main and
guard what must not change, and 18 fail for the reason in
The Problem. They use a scratch HOME and a scratch
ZERO_STATE_DIR, an in-memory or scratch database, a source
scan, or a scratch git repo. They never touch a real home
or a live state.db. Every gate on the laptop uses plain
cargo (the laptop has no rustup; never cargo +toolchain).
A box without pkg-config may need OPENSSL_DIR=/usr,
OPENSSL_LIB_DIR=/usr/lib/x86_64-linux-gnu and
OPENSSL_INCLUDE_DIR=/usr/include; the laptop already
builds the repo and does not need that hint.

## Limits
- In scope: zero/tools/db-browse/src/main.rs,
  zero/tools/zero-git/src/commands/mod.rs,
  zero/tools/zero-git/src/commands/quick.rs,
  zero/tools/zero-git/src/commands/done.rs,
  zero/tools/zero-git/src/commands/commit.rs,
  zero/tools/zero-git/src/commands/rollback.rs,
  zero/tools/zero-git/tests/int382_zero_git.rs,
  zero/tools/zero-insightd/src/main.rs,
  zero/tools/zero-insightd/tests/int382_insightd.rs,
  zero/tools/friday-chat/src/main.rs, and
  zero/tools/zero-gate/src/main.rs.

- Out of scope: the remaining unwrap calls in friday_why,
  friday_recall, friday_trace, friday_natural, friday_where,
  friday_show and friday_explain; findings 21, 22 and 63;
  banner findings 15, 16 and 17; any later finding in the
  approved repair order; a new zero-core record API; a
  change to the zero-git path where the user declines to
  push (that path stays Ok); a second confirmation UI
  besides typing WRITE; nsh-test; zero-doctor; and versions
  other than the close bump under Versions.

- How deep: the failing path of each of the five findings
  and the proof that it cannot come back. Not a rewrite of
  db-browse, zero-git, insightd, friday-chat or zero-gate.

- Stop and ask: if a fix needs a change to a Cargo.toml on
  the branch, a new zero-core API, a write mode that runs
  without confirmation, or if a red test cannot be made to
  fail for the reason in The Problem.

- Done means: G1 through G11 below pass, the laptop
  included. A ticked gate with empty evidence does not
  complete.

## Success Criteria
- [x] G1 red first: tests only, no production change, 24
      tests named int382_ across the five crates. cargo
      test with the int382 filter: 6 passed, 18 failed,
      each failure for the reason in The Problem.
      ruling: confirmed on int-382 c70c315b
      evidence: J1 red tests only, no production change, 24 int382 tests: 6 passed and 18 failed on the branch before the fixes, each failure for the reason in The Problem. Checked by Cursor and by Eric against the GitHub commit.
      ask: the red tests fail on main for the reason in The
      Problem, and no production function was changed

- [x] G2 db-browse refuses unconfirmed writes. cargo test
      -p db-browse -- int382: 8 passed, 0 failed. The crate
      suite is 11 passed, 0 failed.
      ruling: confirmed on int-382 f5ac1619
      evidence: J2 db-browse opens read-only by default and refuses non-read SQL unless --write is confirmed by typing WRITE. int382 tests 8 passed 0 failed, whole crate 11 passed 0 failed. Built binary on the box: DELETE and DROP refused and the scratch row kept; SELECT and PRAGMA table_info still return rows.
      ask: default open is read-only, write SQL is refused
      unless --write is confirmed by typing WRITE, and
      SELECT and PRAGMA table_info still return rows

- [x] G3 zero-git exits non-zero when push or revert failed.
      cargo test -p zero-git -- int382: 5 passed, 0 failed.
      ruling: confirmed on int-382 35d0ade3
      evidence: J3 zero-git quick, commit, done and rollback exit non-zero when a push or a revert failed. int382 tests 5 passed 0 failed, whole crate 7 passed 0 failed.
      ask: after a failed push or revert, quick, commit,
      done and rollback return Err, and a successful path
      still returns Ok

- [x] G4 insightd unknown args are not Status, and Status
      does not panic if no db. cargo test -p zero-insightd
      -- int382: 4 passed, 0 failed.
      ruling: confirmed on int-382 3969f345
      evidence: J4 insightd unknown arguments are not Status and Status does not panic without a database. int382 tests 4 passed 0 failed, whole crate 4 passed 0 failed. Box and laptop probes: unknown word exits 2, status with no database exits 1 with no panic, --version prints the version and exits 0.
      ask: --version and an unknown word do not run Status
      and exit 2, and a missing database exits 1, not 101

- [x] G5 friday-chat fails soft with a correlation id.
      cargo test -p friday-chat -- int382: 5 passed, 0
      failed.
      ruling: confirmed on int-382 d0af0bfd
      evidence: J5 friday-chat fails soft and records a non-empty correlation id through record_with_correlation. int382 tests 5 passed 0 failed, whole crate 5 passed 0 failed.
      ask: facts, patterns and events do not panic when
      the table is missing, the facts message names
      friday_knowledge, and log_conversation writes a
      non-empty correlation id

- [x] G6 the fmt gate does not re-stage unstaged changes.
      cargo test -p zero-gate -- int382: 2 passed, 0 failed.
      The crate suite is 10 passed, 0 failed.
      ruling: confirmed on int-382 4b5f5a25 and bebf9287
      evidence: J6 and J7 the formatting gate refuses to re-stage a file with unstaged changes. int382 tests 2 passed 0 failed, whole crate 10 passed 0 failed. J7 moves the new function above the gate_rustfmt doc comment so clippy for zero-gate is 0 warnings, equal to main.
      ask: a staged file with unstaged changes yields Fail
      whose message contains unstaged, and a clean staged
      file still Passes after format

- [x] G10 box proof, no commit: with env -i, a scratch HOME,
      a scratch XDG_STATE_HOME and a scratch ZERO_STATE_DIR,
      repeat the int382 tests, the five crate suites,
      clippy and rustfmt not above main, and a built-binary
      check of each finding. No live state.db. No push.
      ruling: confirmed on the box on bebf9287, no commit
      evidence: Box proof by Cursor on the J6 tip with env -i, scratch HOME and no live state.db. 24 int382 tests pass 21 runs of 21. Crates: db-browse 11, zero-git 7, zero-insightd 4, friday-chat 5, zero-gate 10, all passed 0 failed. rustfmt clean on all five crates. clippy warnings equal main except zero-gate, which had one new warning at J6 and 0 after J7 so it equals main. Eric repeated the J7 tip on the box: zero-gate 10 passed, rustfmt and clippy clean.
      ask: nothing a user can see changed except the lines
      named under The Solution

- [x] G11 laptop: plain cargo test of the int382 filter and
      of the five crate suites, ship of the five crates
      after the close bump, and d. Never cargo +toolchain.
      ruling: confirmed on the laptop on bebf9287
      evidence: Laptop on bebf9287 with the system cargo 1.99.1 and rustc 1.99.1, plain cargo, no rustup. 24 int382 tests passed 0 failed. Five crates: db-browse 11, zero-git 7, zero-insightd 4, friday-chat 5, zero-gate 10 passed. Other crates: core 522, nsh 405, zero-core 103, zero-daemon 1, zero-sandbox 21 passed 0 failed. The historical git names test passed. Probes with scratch HOME: db-browse --write with a wrong word refused, insightd unknown word refused, status with no database exits cleanly with no panic. d showed 27 of 27 healthy, 100 percent, All 77 intents valid.
      ask: the laptop agrees

## Job order
Job I files this intent on branch int-382 (hyphen), one
commit, no other file. J1 is G1: the 24 red tests, one
commit, no production change. J2 is G2 (db-browse). J3 is
G3 (zero-git). J4 is G4 (insightd). J5 is G5
(friday-chat). J6 is G6 (zero-gate). J2 through J6 may run
side by side after J1, because they touch different files;
if two finish together, the later push rebases onto
int-382 and never force-pushes. J10 is G10 on a box, no
commit. G11 is the laptop. Agents push branch int-382
only. Eric reviews. Christian merges, seals, ships and
runs d.

## Versions
Do not bump any crate on the branch. The close bump, to be
confirmed by Christian at close (running Block 0 approves
this plan), is:
- db-browse minor 2.1.3 to 2.2.0 (default open and write
  contract)
- zero-git minor 5.2.1 to 5.3.0 (exit-code contract)
- zero-insightd patch 0.1.1 to 0.1.2 (bugfix)
- friday-chat patch 2.1.5 to 2.1.6 (bugfix)
- zero-gate minor 0.1.2 to 0.2.0 (gate contract)
Unchanged: core 5.9.1, zero-core 1.6.0, novashell 6.2.7,
zero-sandbox 3.1.0, zero-daemon 5.0.2, zero-ade 1.0.3,
nsh-test 2.2.9, zero-doctor 1.1.1. The close command is
cicomplete 382 --bump db-browse=minor --bump zero-git=minor
--bump zero-insightd=patch --bump friday-chat=patch --bump
zero-gate=minor, with the matching registry, README and
Cargo.lock rows (INT-287, INT-292).
