---
id: 379
date: 2026-12-02
type: fix
title: "core says a health of 95 that nobody measured in four more commands, writes event payloads that are not JSON and lists events and dependencies in an order that changes, so core must say not measured, write JSON and list in one order"
status: in-progress
tags: [core, doctor, events, tests]
depends_on: []
format: 3
---

## Vision
A machine whose doctor never ran is not shown a health by any
command of core. It is shown that none was measured. An event
that core writes is JSON whatever text it carries, in the ledger
and in the JSONL log, and every list core prints comes out in
the same order every time it is asked.

## The Problem
Re-checked 2026-12-02 on origin/main
731c2bb48f8929e15077d652b4b41e5e29abf0fd (core 5.8.0,
zero-doctor 1.1.1, novashell 6.2.6, nsh-test 2.2.9). Built core
with rustc 1.88.0 and ran everything with env -i, a scratch HOME
and a scratch ZERO_STATE_DIR. Nothing under the laptop's home
was touched and no live state.db was opened. This is the third
doctor intent. It takes the four readers INT-378 left out
(F-0069 to F-0072), finding 37 with finding 56 (JSON built from
text) and finding 41 (the order of events and of a list, two
copies of the JSONL writer), each re-checked against the code
of this commit. All line numbers are on 731c2bb4, in
zero/engine/src/domains unless a path says otherwise. The core
suite on this commit passes 457 tests.

1. four commands read the health from a file nothing writes and
   say 95 (F-0069 to F-0072). prioritize/mod.rs lines 17 to 24,
   goals/mod.rs 30 to 37, reaction/mod.rs 387 to 394 and
   tradeoffs/mod.rs 32 to 39 each read health_cache() (the file
   cache/health.txt) and end in unwrap_or(95). The doctor writes
   health_status_file(), which zero_core::paths::read_health()
   returns as an Option. On a scratch machine whose doctor never
   ran: core goals priority says "Health: 95%  Gate: expansion
   enabled"; core prioritize explain says "(health: 95%)" and
   "Health 95% >= 95% - no gate applied" (prioritize 60, 318,
   392); core react bounds says "Current health: 95%" and opens
   all three gates, and core react audit says "Health: 95%"
   (reaction 408, 637, 714); core tradeoff balance draws
   "Stability [##########] 95%" and core tradeoff analyze gives
   the stability axis 0.95 and leans "stability" (tradeoffs 72,
   117, 439, 473). With the doctor's file written as 80 the
   output is the same, 95, because the file they read is not
   the one the doctor writes: core goals generate proposes no
   health goal at 80 (goals 88 to 96). Every number in these
   commands is invented: the gates of reaction (80 for
   maintenance, 95 for expansion, lines 408 to 420) read 95
   on every machine where nobody wrote health.txt by hand.

2. events are written as text that is not JSON (finding 37 and
   finding 56). intent/mod.rs lines 1364 and 3468 write the
   payload of intent_started and intent_completed from a raw
   string that keeps its backslashes: {\"id\":\"378\"} is not
   JSON (read in code; started and completed intents change the
   repository, so they were not run). friday/decisions.rs line 26
   builds {"what":"{}","ties_to":"{}"} from what a person typed,
   decisions/mod.rs line 260 builds the description of a
   recorded decision the same way, and events/bus.rs lines 110
   to 115 (EventWriter::write, the writer of decisions, git, doctor
   and security) builds
   {"actor":"{}","result":"{}","detail":{}} from actor, result
   and a detail text. A quote or a backslash in the text makes
   the stored payload invalid JSON. Measured on a scratch
   state.db: core friday decide 'say "hi" now' stores
   {"what":"say "hi" now","ties_to":"INT-9"}, core decision
   record 'pick "A" over B' stores a payload that json.loads
   rejects, and the JSONL log line of that event is not JSON
   either, because bus.rs lines 124 to 155 (append_jsonl) and
   runtime/mod.rs lines 9 to 39 (write_event_log) push the
   domain, the action and the payload into the line without
   escaping them: one JSONL line of one, not JSON.
   Other places build JSON from text with format!; they are
   listed under the Limits and not changed here.

3. lists come out in an order that changes (finding 41).
   a. Seven queries in events/mod.rs sort by timestamp DESC
      with no tie-break: lines 39 and 44 (core events list,
      since and filter), 605 (trace_last), 638 (trace_domain),
      1120 (ledger_query), 1321 and 1419 (the last doctor runs).
      Events of one second come out in an order that depends on
      the query plan. Measured: three events of one second
      written in turn and read with core events filter came out
      oldest first without idx_events_timestamp and newest first
      with it, in the same database.
   b. Two copies of the JSONL line builder, byte for byte (the
      bus.rs one and runtime/mod.rs), so a fix must be made
      twice. write_event_log is marked allow(dead_code) at
      runtime/mod.rs line 6 and has six callers (narrative 218,
      deps 343, snapshot 547, anomaly 107, security 1151,
      bootstrap 391); events::emit is marked allow(dead_code)
      at bus.rs line 22 and has callers in doctor (269, 333),
      snapshot (546), friday/decisions (22), intent (1360, 3464)
      and deploy (173). Both marks are stale.
   c. core deps graph and core deps risk build their lists from
      a HashMap. The tools of one domain (deps/mod.rs line 31)
      come out in hash order and the risk list (line 140) sorts
      by count only, so equal counts are in hash order. Measured
      with eight scratch tools and eight dependencies of equal
      count: five runs of each command gave five different
      outputs.

4. Not in this intent, read and measured on this commit.
   The other places that read the dead file or invent a health
   stay filed: decisions/mod.rs line 59 (F-0077; core decision
   record prints "Health: 95%" even after this intent), events
   (F-0074), predict (F-0075), reaction/mod.rs line 183 (F-0076,
   the health read from the doctor's events), doctor history
   (F-0079) and the shell commands (F-0080). The cuts of text at
   a byte count and the SQL built from typed text in the crates
   outside core (findings 57 and 58) and the other format!
   JSON sites in core are the next intent.

## The Solution
In the core crate only, zero/engine/src, plus tests.

1. the four readers. Each of prioritize, goals, reaction and
   tradeoffs reads zero_core::paths::read_health() and keeps the
   Option. Where there is no number the text says "not
   measured" in the place of the number and no number is
   computed from it.
   - prioritize: the health gate of a goal adds nothing and the
     reason reads "Health not measured - no gate applied"; the
     headers read "(health: not measured)".
   - goals: generate says "Health not measured - run: d" and
     proposes no health goal; priority says "Health: not
     measured  Gate: not applied - run: d".
   - reaction: the stability rules always fire as before. The
     gates that need a health (maintenance, expansion and a
     rule of no class) stay closed while no health is measured,
     because nothing shows that the machine is healthy enough.
     bounds and audit say "not measured" and show those gates
     as CLOSED (health not measured). Where a health exists the
     lines are the ones of today, with the measured number.
   - tradeoffs: the stability axis is "? Stability (not
     measured)" and its stored score is "n/a/0.30", the balance
     shows "Stability  not measured", and the overall
     confidence is never "high" while stability is not measured.
   Where the doctor wrote a number, every line shows that
   number and the gates act on it. The rows of the ratchet in
   doctor/mod.rs (health_class_tests, KNOWN) for these four
   files (F-0069, F-0070, F-0071, F-0072; eight rows) are
   removed, as its own text asks. The row F-0076 stays.

2. JSON. runtime/mod.rs gets json_text (a text as a JSON string,
   made by serde_json) and json_value (a payload that already is
   JSON stays as it is, any other text becomes a JSON string, and
   a payload with a line break is written compactly). EventWriter
   writes actor, result and detail with them; the intent events,
   the friday decision event and the decision-created event write
   their text with json_text. A payload that was valid JSON on
   one line is stored byte for byte as before.

3. one JSONL line. runtime::event_log_line builds the line,
   runtime::write_event_log writes it, and EventWriter calls it
   instead of its own copy. The two stale allow(dead_code) marks
   are removed. A line is one JSON object and one line break
   whatever the domain, the action and the payload hold.

4. order. The seven newest-first queries of events/mod.rs sort
   by timestamp DESC, id DESC. The tools of a domain in core
   deps graph are sorted by name and the risk list is sorted by
   count, then by name.

Tests, all named int379_ so the job gates can filter them. Thirty-
three arrive in J1 and thirty of them fail on main for the
reason in The Problem: twelve child-process tests of the four
commands (the pattern INT-378 used: the test binary runs itself
with env_clear and its own HOME, XDG_CACHE_HOME, XDG_STATE_HOME
and ZERO_STATE_DIR, writes or does not write the doctor's file,
and the parent reads what the command printed), ten source
scans, four JSON payload tests (the event writer twice, the
friday decision, the recorded decision), one JSONL test (every
line parses), four event order tests and two deps order tests.
The other three pass on main and guard what must not change: a
detail that already was JSON is kept as it was, and the event
order with the index. Eleven more arrive with the fixes: three gate
tests of the reaction classes, one of the tradeoffs confidence,
four of the JSON helpers and the JSONL line, two of the intent
payload and one scan of the events queries. They use an in-memory
database and a capability context that logs to the temp
directory, never the real capability log or a state.db, and
events are written with events::record.

## Limits
- In scope: the core crate, zero/engine/src: runtime/mod.rs
  (the JSON helpers and the one JSONL builder), domains:
  prioritize, goals, reaction, tradeoffs, events (mod.rs and
  bus.rs), intent (one helper and two lines), friday
  (decisions.rs), decisions (one payload), deps, mod.rs (the
  test helpers and the scans) and doctor/mod.rs (eight KNOWN
  rows removed).

- Out of scope: the other readers of the dead health file and
  the invented health elsewhere: decisions (F-0077), events
  (F-0074), predict (F-0075), reaction line 183 (F-0076),
  doctor history (F-0079), the shell commands (F-0080), the
  daemon.

- Out of scope: the other format! JSON in core that carries
  text from outside: doctor/mod.rs 338 (a check message),
  snapshot/mod.rs 384 and 396 and the render_json template
  (names, descriptions, the git remote), git/mod.rs 102 (a branch
  name), synthesis/mod.rs 136, deploy/mod.rs 153,
  security/mod.rs 1147. Their other fields are numbers or
  constants. They are the next intent with the other crates.

- Out of scope: every crate outside core: the byte cuts of text
  (novashell, friday-chat, db-browse, zero-daemon, zero-ade,
  zero-sandbox) and the SQL built from typed text in novashell
  (findings 57 and 58), zero-core, zero-doctor, nsh-test.

- Out of scope: the ASC queries of events/mod.rs, the other
  ORDER BY timestamp DESC queries outside events, the writers
  of the health files, table schemas, and any change to what a
  command prints beyond the lines named under The Solution.

- Out of scope: the F-0069 to F-0072 records themselves and
  versions other than the close bump under Versions.

- How deep: the failing path of each finding and the proof
  that it cannot come back. Not a rewrite of the reaction
  engine, the tradeoff scoring or the event bus.

- Stop and ask: if a fix needs a change to zero-core, to
  another crate, to a table schema, to Cargo.toml beyond the
  close bump, to what core prints beyond the lines named under
  The Solution, or if a red test cannot be made to fail for
  the reason in The Problem.

- Done means: G1 through G11 below pass, the laptop included.
  A ticked gate with empty evidence does not complete.

## Success Criteria
- [x] G1 red first: tests only, no production change, 33 tests
      named int379_ in the core crate. cargo test -p core
      -- int379: 3 passed, 30 failed, each failure for the
      reason in The Problem; the child-process tests ran their
      child. The whole suite: 460 passed, 30 failed.
      ask: the red tests fail on main for the reason in The
      Problem, and nothing else changes
      ruling: confirmed on int-379 2d147e37
      evidence: J1 2d147e37 on int-379: 33 int379_ tests and no production change; at that commit core -- int379 gave 3 passed and 30 failed (Cursor J1 and J10 runs); the suite 460 passed and 30 failed
- [x] G2 prioritize reads read_health() and says not measured.
      cargo test -p core -- int379_prioritize
      int379_health_prioritize g11_no_health_read: 5 passed
      (three commands, one scan, one ratchet). The whole suite:
      464 passed, 26 failed (the later gates).
      ask: no health is shown that nobody measured
      ruling: confirmed on int-379 32de7aca
      evidence: J2 32de7aca: prioritize reads read_health and says not measured; the suite 464 passed and 26 failed; commit and blobs verified on GitHub
- [x] G3 goals reads read_health() and says not measured.
      cargo test -p core -- int379_goals int379_health_goals
      g11_no_health_read: 5 passed. The whole suite: 468
      passed, 22 failed.
      ask: no health goal is judged on a made-up number
      ruling: confirmed on int-379 2d98ac58
      evidence: J3 2d98ac58: goals reads read_health and says not measured and proposes no health goal; the suite 468 passed and 22 failed; commit and blobs verified on GitHub
- [x] G4 reaction reads read_health(), says not measured and
      keeps the gates that need a health closed without one.
      cargo test -p core -- int379_reaction
      int379_health_reaction g11_no_health_read: 8 passed. The
      whole suite: 475 passed, 18 failed.
      ask: a machine with no measured health does not run
      maintenance and expansion reactions
      ruling: confirmed on int-379 33c42113
      evidence: J4 33c42113: reaction reads read_health; without a measured health the maintenance and expansion gates stay CLOSED and the stability rules always fire; the suite 475 passed and 18 failed; verified on GitHub
- [x] G5 tradeoffs reads read_health(), scores no stability
      without it and never gives high confidence then.
      cargo test -p core -- int379_tradeoffs
      int379_health_tradeoffs g11_no_health_read: 6 passed.
      The whole suite: 480 passed, 14 failed.
      ask: the stability axis is measured or says it is not
      ruling: confirmed on int-379 1c69db4d
      evidence: J5 1c69db4d: tradeoffs scores no stability without a measured health and never says high confidence then; the suite 480 passed and 14 failed; verified on GitHub
- [x] G6 JSON helpers, EventWriter and one JSONL line builder,
      the two stale allow(dead_code) marks removed.
      cargo test -p core -- int379_event_writer
      int379_event_log_line int379_every_jsonl int379_json_text
      int379_json_value int379_json_event_writer int379_jsonl
      int379_no_stale: 10 passed. The whole suite: 489 passed,
      9 failed.
      ask: every event and every JSONL line is JSON
      ruling: confirmed on int-379 a2c0fc58
      evidence: J6 a2c0fc58: json_text and json_value helpers and one event_log_line builder; the two stale allow dead_code marks removed; the suite 489 passed and 9 failed; verified on GitHub
- [x] G7 the intent, friday decision and decision-created events
      carry text as JSON. cargo test -p core -- int379_intent
      int379_friday int379_decision int379_json_intent
      int379_json_friday int379_json_decision: 7 passed. The
      whole suite: 496 passed, 4 failed.
      ask: a quote typed in a decision no longer breaks its event
      ruling: confirmed on int-379 11d53a1f
      evidence: J7 11d53a1f: intent and friday and decision events carry typed text as JSON; the suite 496 passed and 4 failed; verified on GitHub
- [x] G8 the events queries break a tie by id. cargo test -p
      core -- int379_events: 5 passed. The whole suite: 499
      passed, 2 failed.
      ask: events of one second come out in one order
      ruling: confirmed on int-379 ddaf6683
      evidence: J8 ddaf6683: events listings break a one second tie by row id; the suite 499 passed and 2 failed; verified on GitHub
- [x] G9 deps graph and risk come out in one order. cargo test
      -p core -- int379_deps: 2 passed. The whole suite: 501
      passed, 0 failed.
      ask: the same command shows the same list twice
      ruling: confirmed on int-379 2ac39aa0
      evidence: J9 2ac39aa0: deps graph and risk sorted by name; core -- int379_deps 2 passed; the whole core suite 501 passed and 0 failed
- [x] G10 box proof, no commit: with env -i, a scratch HOME and
      a scratch ZERO_STATE_DIR, never a live one. The whole
      core suite passes 501 of 501 on the branch and the
      int379 tests pass 20 runs of 20; the 30 red tests fail on
      main. A built core on main and on the branch, each on a
      scratch state.db: core goals priority, goals generate,
      prioritize explain, react bounds, react audit, tradeoff
      balance and tradeoff analyze, once with no health file and
      once with the doctor's file at 80; core friday decide and
      core decision record with a quote, the payloads parsed;
      core events filter on three events of one second with and
      without the timestamp index; core deps graph and deps risk
      five times each. Main says 95, stores payloads that do not
      parse, lists events in two orders and deps in five; the
      branch does not. clippy warnings for core not above main
      (bin 714, test 841 on main), rustfmt --check on
      zero/engine/src/main.rs the same 17 hunks as main (11 in
      integrity, 6 in intent, none new).
      ask: nothing a user can see changed except the lines
      named under The Solution
      ruling: confirmed on the box on 2ac39aa0, no commit
      evidence: J10 made no commit: tip 2ac39aa0 is 10 commits over main 731c2bb4; the core suite 501 of 501; int379 tests 44 passed in the first run and in 20 more runs; the 13 blobs match. On the box with a scratch state: main prints Health 95 with no health file while the branch says not measured; main stores payloads that are not JSON while the branch stores JSON; deps graph and risk gave 5 different outputs in 5 runs on main and 1 on the branch. The events tie order was not shown by the CLI run (same order on both) and rests on unit tests. clippy core bin 705 (main 714) and test 832 (main 841); the one error at ledger_json.rs line 932 is main own; rustfmt the same 17 hunks as main
- [x] G11 laptop: cargo test -p core and -p novashell (the
      doors), doors run three times, d. core goals priority,
      core prioritize explain, core react bounds and core
      tradeoff balance show the health the doctor last wrote
      (or "not measured" if the file is absent), core friday
      decide with a quote stores JSON, core events filter and
      core deps graph print the same order twice. No live
      state.db repair.
      ask: the laptop agrees
      ruling: confirmed on the laptop on 2ac39aa0
      evidence: laptop on int-379 at 2ac39aa0 run by Christian 2026-12-02: cargo test core 501 passed and novashell 391 passed; doors three times 4 of 4 pass; d 27 of 27 and 100 percent; goals priority and prioritize explain and react bounds and tradeoff balance show the measured 100 from the health file; deps graph and deps risk the same twice (cmp); events filter doctor lists newest first with no error. Not run on the laptop: the not measured path and friday decide with a quote (box and unit tests only; no live state.db was touched)

## Job order
Jobs run on branch int-379 only. Agents never push to main and
open no pull request. Job I files this intent and nothing
else. Then J1 (G1 red tests, no production change), J2 to J9
(G2 to G9, one commit each, in this order: J2 to J5 each remove
rows of the same ratchet and J7 uses the helper of J6, so none
of them runs side by side with another; J8 and J9 touch files
no other job touches), J10 (G10, a proof with no commit). G11
is the laptop.

## Versions
- core minor (5.8.0 to 5.9.0), to be confirmed by Christian at
  close. Four commands now say "not measured" where they said
  95, the reaction gates stay closed without a measured
  health, and stored event payloads that were not JSON are
  JSON. The registry row in zero/registry/tools.toml and
  Cargo.lock move with Cargo.toml (INT-287, INT-292), which is
  what cicomplete --bump core=minor does.

- Everything else: none. zero-doctor stays 1.1.1, nsh 6.2.6
  and nsh-test 2.2.9.
