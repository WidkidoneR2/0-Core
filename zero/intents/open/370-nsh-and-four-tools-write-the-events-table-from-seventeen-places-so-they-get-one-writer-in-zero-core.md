---
id: 370
date: 2026-11-28
type: future
title: "nsh and four tools write the events table from seventeen places, so they get one writer in zero-core"
status: in-progress
tags: [zero-core, novashell, events, architecture, foundation]
depends_on: []
format: 3
---

## Vision
One event writer outside Core. Every row that nsh,
zero-git, zero-sandbox, zero-daemon or friday-chat
puts in the events table is inserted by
zero/tools/zero-core/src/events.rs (db feature), and a
test says so for every crate under zero/, so the
writers cannot quietly become seventeen again. Every
row they write stays exactly what it is today. With
INT-369 (Core's bus.rs) this finishes foundation item
6, INT-167 P0c and P0d for the whole workspace.

## The Problem
Measured 2026-11-28 on a box checkout of origin/main
58d4270c (core 5.6.1, zero-core 1.4.0, novashell
6.2.1, zero-git 5.2.0, zero-sandbox 3.0.2, zero-daemon
5.0.0, friday-chat 2.1.3, zero-doctor 1.1.0). Laptop
state was not touched. `cargo +1.88.0 test`: core 405,
novashell 336, zero-core 80, zero-doctor 97 (on the box
run.rs:149 fails because it reads /home/christian;
it passes on the laptop), zero-git 2, zero-daemon 1,
friday-chat 0. zero-sandbox does not build with rustc
1.88 (cgroup.rs:60 compares a PathBuf with a str); with
the box's stable rustc 1.100 it has 3 tests.

Outside Core, 17 production statements INSERT INTO
events, in five crates, in five shapes:
1. novashell commands/mod.rs:288 emit_command (every
   dispatched command): six columns, source nsh,
   correlation_id from correlation(), Rust clock.
2. novashell commands/mod.rs 2663, 2705, 2796, 3726,
   3804, 3977, 4058 (make, launch, rename, copy, move,
   read, write): six columns, source nsh, timestamp
   from SQLite (`strftime('%s','now')`).
3. novashell commands/mod.rs 4168, 4193, 4242 (delete:
   --force, to trash, to trash across filesystems): six
   columns in another order, source nsh::delete.
4. novashell scripting.rs:262 (a script's `emit`): six
   columns, source nsh; it prints the error and stops
   the script if the insert fails.
5. zero-git commit.rs:90 (commit and push): six
   columns, source zero-git, correlation_id fixed ''.
6. zero-sandbox main.rs:532 (run) and zero-daemon
   dbus.rs:324 and 340 (logind suspend and wake): four
   columns, so source_tool keeps the table default and
   correlation_id stays NULL.
7. friday-chat main.rs:143 (each chat message): five
   columns, source friday-chat, no correlation_id.
No crate outside Core inserts into events_v2. The only
other INSERT INTO events lines are test fixtures
(novashell prompt.rs:608, zero-sandbox main.rs
1898-1901), inside #[cfg(test)] modules.

All five crates already depend on zero-core with the db
feature and on rusqlite 0.31; none can call Core.

The live table got source_tool and correlation_id by
ALTER TABLE (INT-214); no commit holds that ALTER, so
their live default is not known from the repo. One
six-column statement would change the rows of every
writer that omits a column, and would fail on a table
without them (INT-167 P0b). So the shapes stay.

## The Solution
G1 adds red tests first, with no code change. In
zero-core lib.rs, `mod int370_one_writer_tests`:
- `int370_only_zero_core_and_the_core_bus_insert_into_
  events` (red): no production line in any .rs file
  under zero/ contains "insert" and "into events" (not
  "into events_"), outside tools/zero-core/src/events.rs
  and engine/src/domains/events/bus.rs. Comment lines
  and #[cfg(test)] items are not production lines (an
  item ends at its own indentation's closing brace, so a
  brace in a string cannot end it). Today it lists the
  17 lines above.
- `int370_test_items_and_comments_are_not_production_
  lines` (green): the scan's own rule on a small text.
It fails on its assert_eq, it does not error.

G2 gives them one writer, one commit:
- zero-core src/events.rs (db feature): `record` (4
  columns), `record_with_source` (5), `record_with_
  correlation` (6) and `record_with_correlation_sqlite_
  now` (6, timestamp from strftime). Each is one fixed
  statement and returns rusqlite's own result. Four
  tests: each writer names only its columns, on the
  source schema and on the ALTERed one; the SQLite clock
  writer takes SQLite's time; a missing table is an
  error the caller sees. zero-core imports neither Core
  nor Friday.
- The 17 sites call them with the same domain, action,
  payload, timestamp, source_tool and correlation_id,
  and keep their own error handling (`let _`, `.ok()`,
  scripting's message). The seven SQLite-clock sites
  keep strftime; zero-git keeps ''; friday-chat keeps
  five columns; zero-sandbox and zero-daemon keep four.
  The delete sites name the same six values in the
  canonical column order.
- nsh's guards every_event_insert_carries_a_
  correlation_id and every_placeholder_has_a_bound_value
  (commands/mod.rs) read the zero_core::events calls in
  commands/mod.rs and scripting.rs: no raw insert is
  left, every call is a writer that takes a
  correlation_id, and every call passes correlation().
G1's red test turns green. Nothing else changes.

G3 is the box proof, with no repo commit
(g3-scripts/writers.sh, compare.py): 23 commands that
reach all 17 statements, on a scratch HOME and
state.db, main against the branch, on the events table
as Core creates it and on the pre-INT-214 table with
two ALTERed columns, each with and without
NSH_SESSION_ID. A trigger copies every inserted row.
zero-daemon's logind rows come from a private D-Bus
system bus with a stand-in that owns
org.freedesktop.login1 and sends PrepareForSleep; the
cross-filesystem delete uses /dev/shm. 42 rows and 23
outputs are identical in all four runs.

G4 is the laptop proof.

A box prototype: G1 adds 115 test lines in one file. G2
changes 8 files, +357 -107. `cargo +1.88.0 test`:
zero-core 80 to 86 in the workspace run (67 to 73 with
`-p zero-core --features db` alone; G1: 81 passed, 1
failed), core 405,
novashell 336, zero-doctor 97, zero-git 2, zero-daemon
1, friday-chat 0 unchanged; zero-sandbox 3 on stable.
No build warning; clippy counts per crate unchanged;
rustfmt clean on the changed lines.

## Limits
- In scope: zero-core events.rs and lib.rs (module and
  the int370_ tests), the 17 call sites, nsh's two
  event guards; bumps at close.
- Out of scope: each named plainly:
  - Core's bus.rs calling zero_core::events: row
    identical on the box (INT-369's 31 commands, four
    runs), but it touches core for no row change; a
    later option.
  - One statement for both shapes, or one timestamp
    source (INT-167 P0b): changes rows. Needs the
    laptop schema read first (finding 15).
  - zero-git's fixed '' correlation_id and
    friday-chat's missing one: row changes, findings.
  - friday-chat byte-slices a message at 200
    (main.rs:143) and unwraps friday_knowledge queries:
    findings.
  - The test fixtures that insert into events.
  - shell_history (item 7).
- How deep: four gates, an afternoon. Calls rerouted
  into one new module; no new crate, dependency, table,
  column or command.
- Stop and ask: any existing test fails; any row or
  output differs in G3; the change seems to need Core
  or Friday.
- Done means: G1 to G4 ticked with evidence.
- Must not change: what any command prints, any row's
  values, the events schema, live state.db, any file
  outside the repo, any secret.

What changes for the user, plainly: nothing he can see.
Every command prints and records exactly what it did.
Outside Core there is one place that writes the events
table, and a test fails if a second one appears.

## Success Criteria
- [x] G1 red first: int370_only_zero_core_and_the_core_
      bus_insert_into_events in zero-core lib.rs fails
      on its assert listing the 17 lines (none errors);
      every existing test stays green (zero-core 81
      passed 1 failed in the workspace run, core 405,
      novashell 336, zero-doctor 97).
      ask: today nsh and four tools insert into events from 17 statements, and a test says so
      ruling: confirmed on int-370 23d387ff
      evidence: 23d387ff -- int370_only_zero_core_and_the_core_bus_insert_into_events lists the 17 lines in order and fails on its assert, none errors; the other int370_ test passed; same as the box prototype; zero-core 81 passed 1 failed, core 405, novashell 336, zero-doctor 96 passed 1 failed in the workspace run
- [x] G2 one writer: zero_core::events has the four
      shapes; the 17 sites call them; nsh's guards read
      the calls. zero-core 86, core 405, novashell 336,
      zero-doctor 97, zero-git 2, zero-daemon 1 passed,
      no build warning.
      ask: only zero_core::events and Core's bus insert into events, and the red test is green
      ruling: confirmed on int-370 114c448a
      evidence: 114c448a -- zero_core::events has the four shapes and the 17 sites call them; nsh guards read the calls; same 8 files as the box prototype, 357 added 107 removed; int370_ 2 passed; workspace run zero-core 86, core 405, novashell 336, zero-git 2, zero-daemon 1, friday-chat 0; clippy equal to main
- [x] G3 box proof: writers.sh on main and branch, four
      runs (source and ALTERed schema, with and without
      a session); compare.py finds every row and output
      identical.
      ask: every row these crates write and every line they print is the same as before
      ruling: confirmed on box and cursor run
      evidence: four runs, source and ALTERed schema, with and without a session; rows.txt 44 lines 42 rows 0 differ; jsonl-files identical 0 files; 23 outputs identical; time offsets of at most 1 second treated as equal; four file_deleted rows on both builds; stand-in logind exercised on box and Cursor, not a real suspend
- [x] G4 laptop: `cargo test -p zero-core int370_`
      passes (2 tests); zero-core --features db 73,
      core 405, novashell 336, zero-doctor 97, zero-git
      2, zero-sandbox as on main, zero-daemon 1, friday-chat 0,
      no new failure; d unchanged; cistart and cicomplete
      unchanged.
      ask: the laptop agrees and nothing changed for the user
      ruling: confirmed on laptop
      evidence: int370_ 2 passed; zero-core --features db 73; core 405 of 405; zero-doctor 97 of 97; novashell 336 of 336; zero-git 2; zero-sandbox 3 on rustc 1.99.1; zero-daemon 1; friday-chat 0; d before HEALTHY 100 pct 27 of 27; tree clean; doors 4 of 4 with nsh-test 167.7s and validate pass; merge 58d4270c to 114c448a, 3 seals intact, cistart 370 planned to in-progress at 114c448a, d 96 pct 26 of 27 with the intent file uncommitted; Integrity 100 pct; cicomplete checked at close

## Job order
Jobs run on branch int-370 only. Agents never push to
main. Job I files the intent and G1 (same job). Then G2
(one commit). G3 is a proof with no commit. G4 is the
laptop.

## Versions
- zero-core minor (1.4.0 to 1.5.0): a new public module
  (as INT-367's reader took 1.3.1 to 1.4.0).
- novashell, zero-git, zero-sandbox, zero-daemon,
  friday-chat patch: inserts rerouted, every row and
  line unchanged.
- core, zero-doctor: none (untouched).
