---
id: 369
date: 2026-11-28
type: future
title: "core writes the events table from fifteen places and the v2 table from two, so each table gets one writer"
status: in-progress
tags: [core, events, architecture, foundation]
depends_on: []
format: 3
---

## Vision
One event writer. Inside Core, every row that lands in
the events table is inserted by domains/events/bus.rs,
and every row that lands in events_v2 by
domains/events/signal.rs. Nothing else in the core crate
writes either table, and a test says so, so the owner
cannot quietly become fifteen again. Every row Core
writes stays exactly what it is today. This is
foundation item 6, and it is INT-167 P0c and P0d for the
core crate. nsh and four tools also write events; they
cannot reach a Core function, and they are the next
slice (see Limits).

## The Problem
Measured 2026-11-28 on a box checkout of origin/main
2f63e7e9 (core 5.6.0, zero-core 1.4.0, zero-doctor
1.1.0, novashell 6.2.1). Laptop state was not touched.
`cargo +1.88.0 test`: core 403, novashell 336,
zero-core 80, zero-doctor 97 (on the box one of those,
run.rs:149, fails because it reads
/home/christian/0-core; it passes on the laptop).

Core has three event APIs over two tables, and
hand-rolled inserts beside them. In the core crate there are
15 statements that INSERT INTO events and 2 that INSERT
INTO events_v2:
1. events::emit (events/bus.rs:60, moved there by
   INT-368): six columns, source_tool from the caller,
   correlation_id from NSH_SESSION_ID:NSH_EXECUTION_ID.
   Seven callers: deploy 173, doctor 269 and 312,
   friday/decisions.rs 22, snapshot 499, intent 1360
   and 3464.
2. runtime::EventWriter::write (runtime/mod.rs:225):
   four columns, payload wrapped as actor/result/detail,
   plus a JSONL line. Six callers: doctor 363 and 654,
   security 364, git 96, decisions 254 and 332. It sits
   in the runtime layer, below the domains.
3. Thirteen raw four-column inserts: anomaly 107,
   autobiography 271, bootstrap 391, deps 345, goals 175,
   narrative 214, planning 211, prioritize 367, security
   1151, stress 32, 456 and 535, tradeoffs 371.
4. events_v2: signal::emit (signal.rs:130; callers
   `core events emit-v2` and synthesis) and one raw
   insert by Friday's first speech (friday/mod.rs:1679).

The four-column writers leave source_tool to the table
default and correlation_id NULL; emit writes both. No
commit ever created the live table's source_tool and
correlation_id columns (INT-214: they were added by
ALTER TABLE on the laptop), so their live default is not
known from the repo. A single six-column statement would
change what the thirteen sites write on such a table,
and would fail on any events table without those columns.

Outside Core, 17 more statements write events: novashell
commands/mod.rs (11: 288, 2663, 2705, 2796, 3726, 3804,
3977, 4058, 4168, 4193, 4242) and scripting.rs:262,
zero-git commit.rs:90, zero-sandbox main.rs:532,
zero-daemon dbus.rs:324 and 340, friday-chat
main.rs:143. Core is a binary crate; none of them can
call it. They need the writer in zero-core first.

## The Solution
G1 adds red tests first, with no code change. In
events/mod.rs, `mod int369_one_writer_tests`:
- `int369_only_the_bus_inserts_into_events` (red): no
  non-comment line in zero/engine/src outside
  domains/events/bus.rs contains "insert" and
  "into events" (and not "into events_"). Today it lists
  the 14 lines outside bus.rs.
- `int369_only_signal_inserts_into_events_v2` (red): the
  same for "into events_v2" outside
  domains/events/signal.rs. Today it lists
  friday/mod.rs:1679.
Each fails on its assert_eq, none errors.

G2 gives each table one writer, one commit:
- events/bus.rs gains `record(db, domain, action,
  payload, ts)`, the four-column insert the thirteen
  sites wrote, word for word. emit is unchanged.
- runtime::EventWriter moves verbatim into events/bus.rs
  (so the runtime layer imports no domain); its insert
  becomes `record(..)`. events/mod.rs re-exports emit,
  record and EventWriter; the six callers name
  crate::domains::events::EventWriter.
- The thirteen raw sites call
  crate::domains::events::record with the same domain,
  action, payload and timestamp.
- signal.rs gains `insert(..)`, the one INSERT INTO
  events_v2; signal::emit calls it after validating.
  Friday's first speech calls it with the same values
  (intent_id, session_id and caused_by None, which is
  the NULL an omitted column holds).
G1's red tests turn green. Nothing else changes.

G3 is the box proof, with no repo commit
(writers.sh, compare.py): 31 Core commands that write
events, on a scratch HOME and state.db, main against the
branch, on the events table as runtime/mod.rs creates it
and on the pre-INT-214 table with two ALTERed columns,
each with and without NSH_SESSION_ID. A trigger copies
every inserted row, so rows stress deletes again are
seen. All 535 events rows, 3 events_v2 rows (Friday's
first speech included), 12 JSONL lines and 31 outputs
are identical in all four runs.

G4 is the laptop proof.

A box prototype: G1 adds 67 test lines in one file. G2
changes 19 files, +203 -149; 80 of those lines are the
EventWriter move. `cargo +1.88.0 test`: core 403 to 405
(G1: 403 passed, 2 failed), novashell 336, zero-core 80
and zero-doctor 97 unchanged. No build warning, clippy
count for core unchanged, rustfmt clean on the changed
files.

## Limits
- In scope: events/bus.rs, events/signal.rs,
  events/mod.rs, runtime/mod.rs (EventWriter leaves),
  the thirteen raw sites, the six EventWriter callers'
  path, friday/mod.rs's first speech, two int369_ tests;
  a core bump at close.
- Out of scope: each named plainly, as follow-ups:
  - The 17 writes in novashell, zero-git, zero-sandbox,
    zero-daemon and friday-chat: the writer moves to
    zero-core (db feature) first, then each crate calls
    it. That changes row values (seven nsh sites take
    the timestamp from SQLite, zero-git writes a fixed
    empty correlation_id, friday-chat none), so it needs
    its own intent and a laptop schema read.
  - One statement for both shapes (source_tool and
    correlation_id on every Core row): changes rows;
    INT-167 P0b.
  - zero_events (runtime::emit_runtime_event): a third
    event table, already one writer.
  - The JSONL mirror has two writers with one format
    (runtime::write_event_log and EventWriter's
    append_jsonl).
  - The intent emits write `{\"id\":\"901\"}` with
    backslashes, not JSON (intent 1360 and 3464); a
    payload change, on the findings list.
  - shell_history (item 7).
- How deep: four gates, an evening. Calls rerouted and
  one struct moved; no new file, crate, dependency,
  table, column or command.
- Stop and ask: any existing test fails; any row,
  JSONL line or output differs in G3; the change seems
  to need nsh or a tool crate.
- Done means: G1 to G4 ticked with evidence.
- Must not change: what any command prints, any row's
  values, the JSONL lines, the events or events_v2
  schema, emit's signature, live state.db, any file
  outside the repo, any secret.

What changes for the user, plainly: nothing he can see.
Every command prints and records exactly what it did.
Inside Core there is one place that writes each event
table, and a test fails if a second one appears.

## Success Criteria
- [x] G1 red first: int369_only_the_bus_inserts_into_
      events and int369_only_signal_inserts_into_
      events_v2 in events/mod.rs fail on their assert
      (none errors); every existing test stays green
      (core 403 passed 2 failed, zero-doctor 97,
      novashell 336, zero-core 80).
      ask: today Core inserts into events from 15 statements and into events_v2 from 2, and tests say so
      ruling: confirmed on int-369 b2d20358
      evidence: b2d20358 -- int369_only_the_bus_inserts_into_events lists 14 lines and int369_only_signal_inserts_into_events_v2 lists domains/friday/mod.rs:1679; both fail on their assert, none errors; same 67 lines as the box prototype; core 403 passed 2 failed, novashell 336, zero-core 80, zero-doctor same as base
- [x] G2 one writer per table: record and EventWriter in
      events/bus.rs, insert in events/signal.rs; the
      thirteen raw sites and Friday's first speech call
      them. core 405, zero-doctor 97, novashell 336,
      zero-core 80 passed, no build warning.
      ask: only bus.rs inserts into events and only signal.rs into events_v2, and the red tests are green
      ruling: confirmed on int-369 3ce669d6
      evidence: 3ce669d6 -- record and EventWriter in events/bus.rs, insert in events/signal.rs; the thirteen raw sites and Friday first speech call them; same 19 files and 352 lines as the box prototype; int369_ 2 passed; core 405, novashell 336, zero-core 80, zero-doctor 97 on the laptop, no build warning
- [x] G3 box proof: writers.sh on main and branch, four
      runs (source and ALTERed schema, with and without
      a session); compare.py finds every events row,
      events_v2 row, JSONL line and output identical.
      ask: every row Core writes and every line it prints is the same as before
      ruling: confirmed on box and cursor run
      evidence: four runs, source and ALTERed schema, with and without a session; rows.txt 44 lines 0 differ; jsonl.txt 12 lines 0 differ; 31 outputs identical; time offsets of at most 1 second treated as equal; 535 events rows and 3 events_v2 rows including friday_first_speech; left in the tables events 29, events_v2 3, zero_events 30; snapshot panics on both builds
- [x] G4 laptop: `cargo test -p core int369_` passes (2
      tests); core 405 of 405, zero-doctor 97 of 97,
      novashell 336 of 336; d unchanged; cistart and
      cicomplete unchanged.
      ask: the laptop agrees and nothing changed for the user
      ruling: confirmed on laptop
      evidence: int369_ 2 passed; core 405 of 405, zero-doctor 97 of 97, novashell 336 of 336; d 100 pct 27 of 27 before and after; tree clean; doors  ind4 of 4 with nsh-test 148.1s; merge 2f63e7e9 to 3ce669d6, 3 seals intact, cistart 369 normal, d 96 pct with only the status line uncommitted; cicomplete checked at close

## Job order
Jobs run on branch int-369 only. Agents never push to
main. Job I files the intent and G1 (same job). Then G2
(one commit). G3 is a proof with no commit. G4 is the
laptop.

## Versions
- core patch (5.6.0 to 5.6.1): writers rerouted and one
  struct moved, every row, line and command unchanged;
  no new command, table or column.
- zero-core, zero-doctor, novashell: none (untouched).
