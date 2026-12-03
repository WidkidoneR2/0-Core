---
id: 378
date: 2026-12-02
type: fix
title: "core panics on a missing table and on accented text, builds SQL from typed text, deletes real rows in a stress cleanup and snapshot prints a made-up health, so core must fail soft, bind typed text, delete what it wrote and say what it measured"
status: in-progress
tags: [core, snapshot, tests]
depends_on: []
format: 3
---

## Vision
A first run of core, a quote typed in a filter and an accented
word in a decision are not events that can crash core or
change what it asks the database. A test that puts rows into
the ledger takes out those rows and no others. A report that
shows a health or a count of checks shows what the doctor
measured, or says that nothing was measured.

## The Problem
Re-checked 2026-12-02 on origin/main
1f5e143ab9d831933cd5284a426acf2ec3c21087 (core 5.7.0,
zero-doctor 1.1.1, novashell 6.2.6). Built core with rustc
1.88.0 and ran everything with env -i, a scratch HOME and a
scratch ZERO_STATE_DIR. Nothing under the laptop's home was
touched. These are findings 35, 36, 38, 39 and 40 of the truth
pass of 2026-11-29 and the invented health of F-0073, measured
again on this commit. All line numbers are on 1f5e143a, in
zero/engine/src/domains unless a path says otherwise. The core
suite on this commit passes 439 tests.

1. snapshot panics on a database without a decisions table
   (finding 35). snapshot/mod.rs line 117 prepares
   "SELECT description, outcome FROM decisions ..." and line
   118 unwraps it; line 144 does the same for events. On a
   fresh state.db: thread 'main' panicked at
   zero/engine/src/domains/snapshot/mod.rs:118:14 ... no such
   table: decisions, exit 101.

2. snapshot prints a health and a count of checks nobody
   measured (F-0073). snapshot/mod.rs lines 107 to 110 read
   health_cache() (zero-core paths.rs line 442, the file
   cache/health.txt) and end in .unwrap_or(95). Nothing in the
   tree writes that file. The doctor writes health_status_file()
   (paths.rs line 361; doctor/mod.rs line 661), which
   read_health() (paths.rs line 376) returns as an Option.
   Lines 166 and 167 set checks_passed and checks_total to the
   literals 23 and 23. On a machine whose doctor never ran:
   the text says "95% health", the JSON says "health": 95 and
   "checks": "23/23", and --save writes both to disk. The check
   counts of the newest doctor run are in health_patterns
   (checks_passed, checks_warned, checks_failed, checks_unknown;
   doctor/mod.rs lines 425 to 443). Four other domains read the
   same dead file and fall back to 95 (prioritize 18 to 23,
   goals 31 to 36, reaction 388 to 393, tradeoffs 33 to 38;
   F-0069 to F-0072); the Limits leave them out.

3. core friday decide and core friday ask fail on a fresh
   state.db (finding 36). friday/mod.rs line 134 ensure_tables
   calls planning::ensure_tables (friday/planning.rs line 27),
   whose INIT_TABLES (line 12) creates friday_session_context
   and not friday_state. maybe_roll_session (line 149) reads
   friday_state with .ok(), so a missing table reads as "no
   session", and start_session_internal then fails on the
   INSERT OR REPLACE INTO friday_state at line 94: Database
   error: no such table: friday_state, exit 1. The table is
   created only in friday/phase2.rs line 28.

4. SQL built from typed text (finding 38). events/mod.rs lines
   37 to 40 write the domain typed after core events filter
   into the query as AND domain = '{}'. knowledge/mod.rs lines
   403 to 405 do the same for core knowledge patterns. core
   events filter "it's" fails with: Database error: near "s":
   syntax error. A filter text of the form x' UNION SELECT name,
   'T', sql, 1796169700 FROM sqlite_master WHERE type='table' --
   lists the table names of the ledger as events. The other
   places where the core crate puts a name into SQL hold code
   constants or a hash that core computed (integrity/mod.rs 835
   and 2684, db/mod.rs 226, decisions/mod.rs 844) and are not
   changed.

5. the stress scenarios delete real doctor rows (finding 39).
   stress/mod.rs scenario1 (line 447) injects a doctor row with
   health 72 and removes it with DELETE ... payload LIKE '%72%'
   AND timestamp > now - 20 (line 517). scenario2 (line 527)
   injects five rows and removes them with DELETE ... timestamp
   = the second it used (line 576). events (line 14) removes
   every row with domain 'stress' (line 75). Measured on a
   scratch state.db: one real doctor row of 3 seconds ago whose
   payload holds 7203 went from 1 row to 0 after scenario1;
   45 real doctor rows, 5 of them on the seconds scenario2
   uses, went to 40 after it. For the length of a run the
   injected 72 row also stands in the ledger, where the banner
   and the session mode read the newest doctor row.

6. text cut at a byte count (finding 40). &s[..n] panics when
   byte n is inside a character. Reproduced: anomaly/mod.rs
   line 246 (a commit subject, 50 bytes), decisions/mod.rs
   line 1412 (45; core decision story), snapshot/mod.rs line
   273 (50): byte index N is not a char boundary; it is inside
   a two-byte character. The same shape, read in code:
   decisions 1017 (40), narrative 69 and 125, audit 724,
   journal 110, genealogy 469 and 528, friday/attention.rs 49
   and 296, friday/mod.rs 1303 and intent/mod.rs 4374 (a
   slug that keeps accented letters), knowledge 525 and 532
   (a function marked dead code). Slices of a hex hash ([..8],
   [..6]) are ASCII and are not changed. The same cuts exist
   outside the core crate; the Limits leave them out.

Not in this finding: a cut at a character count already exists
at novashell config.rs line 260 (INT-372); it is the pattern
the helper below follows in bytes.

## The Solution
In the core crate only, zero/engine/src/domains, plus tests.

1. snapshot: the two prepare calls at lines 117 and 143 no
   longer unwrap. A table that is not there holds no decisions
   and no events, so the list is empty.

2. snapshot health. health becomes an Option read from
   zero_core::paths::read_health(), the doctor's own file, the
   one owner of that path. checks becomes an Option read from
   the newest health_patterns row: passed, and the sum of
   passed, warned, failed and unknown as the total. No table or
   no row is None. Where there is no number the text line says
   "health not measured", the JSON says "health": null and
   "checks": null, and --save writes the same text and JSON.
   Where there is one the line says "N% health" and the JSON
   "checks": "passed/total". The 95 and the 23 and 23 are gone.
   The ratchet in doctor/mod.rs (health_class_tests, KNOWN)
   loses its snapshot row, as its own text asks.

3. friday_state: planning.rs INIT_TABLES creates friday_state
   with the same columns as phase2.rs line 28.

4. SQL: the domain is bound as ?1 in both places. The where
   clause of events is built from an integer and stays.

5. stress: each scenario keeps the id of every row it
   injects (last_insert_rowid after events::record) and
   deletes WHERE id = that id. events deletes the rows it wrote
   by the range of their ids, still only domain stress and
   action test.

6. cut: one function, domains::clip(s, max), in domains/mod.rs:
   the longest prefix of s of at most max bytes that ends on a
   character boundary. Every site above uses it with the byte
   count it has now, so the output for ASCII text is the same
   byte for byte and a cut inside a character backs up to the
   one before.

Tests, all named int378_ so the job gates can filter them.
Fifteen fail on main for the reason in The Problem: snapshot
on a database with no tables; snapshot health not measured,
measured and saved (three, each in a child process of the test
binary with env_clear and its own HOME, XDG_CACHE_HOME,
XDG_STATE_HOME and ZERO_STATE_DIR, the pattern INT-377 used);
a decision cut inside a character in snapshot and in decision
story; two source scans for the byte cuts and one for the SQL
text; events filter and knowledge patterns with a quote; the
three stress scenarios keeping real rows; friday_state present
after ensure_tables on a fresh database. Three more tests of
clip itself arrive with the helper. They use an in-memory
database and a capability context that logs to the temp
directory, never the real capability log or a state.db.

## Limits
- In scope: the core crate, zero/engine/src/domains: snapshot,
  events, knowledge, stress, friday (planning.rs, mod.rs,
  attention.rs), decisions, anomaly, narrative, audit,
  journal, genealogy, intent (one line), mod.rs (clip and the
  tests), and doctor/mod.rs (one KNOWN row removed).

- Out of scope: the other four readers of the dead health.txt
  (prioritize, goals, reaction, tradeoffs; F-0069 to F-0072).

- Out of scope: finding 37 (the intent start and complete
  payload that is not JSON) and other JSON built with format!
  from text.

- Out of scope: finding 41 (events order, two JSONL writers).

- Out of scope: every crate outside core: novashell, nsh-test,
  zero-core, zero-git, zero-sandbox, friday-chat, db-browse,
  zero-insightd, zero-gate and the rest, including their byte
  cuts and the novashell file-index query.

- Out of scope: the writers of the health files, the doctor's
  own judging, the schema of any table, and any change to what
  a command prints beyond the lines named under The Solution.

- Out of scope: the F-0069 to F-0073 records themselves and
  versions other than the close bump under Versions.

- How deep: the failing path of each finding and the proof
  that it cannot come back. Not a rewrite of snapshot,
  stress or the friday session.

- Stop and ask: if a fix needs a change to zero-core, to
  another crate, to a table schema, to Cargo.toml beyond the
  close bump, to what core prints beyond the snapshot health
  and checks lines, or if a fifteenth red test cannot be made
  to fail for the reason in The Problem.

- Done means: G1 through G10 below pass, the laptop
  included. A ticked gate with empty evidence does not
  complete.

## Success Criteria
- [x] G1 red first: tests only, no production change, 15 tests
      named int378_ in the core crate. cargo test -p core
      int378: 0 passed, 15 failed, each for the reason in The
      Problem; the three child-process tests ran their child.
      The whole suite: 439 passed, 15 failed.
      ask: the red tests fail on main for the reason in The
      Problem, and nothing else changes
      ruling: confirmed on int-378 ae147068
      evidence: Cursor job on origin/int-378 ae147068 (parent c2e7ecc9): 7 files changed, 499 insertions and 0 deletions, tests only; on that commit cargo test -p core int378 gave 0 passed and 15 failed; the box chain run of the same tree gave the whole suite 439 passed and 15 failed, and the J9 run on the final branch repeated the 15 failed at ae147068
- [x] G2 snapshot does not panic on a database without the
      decisions or events table (the two prepare calls).
      cargo test -p core int378_snapshot_fresh_db: 1 passed.
      The whole suite: 440 passed, 14 failed (the later gates).
      ask: a first run of core snapshot no longer panics
      ruling: confirmed on int-378 5223a96e
      evidence: Cursor job on origin/int-378 5223a96e (parent ae147068): one file, snapshot/mod.rs, 22 insertions and 15 deletions, matching the rehearsed diff; cargo test -p core int378_snapshot_fresh_db gave 1 passed; box chain run: the whole suite 440 passed and 14 failed as the gate says; on a fresh database main panics at snapshot/mod.rs:118 with no such table decisions and the branch prints the snapshot, rc 0
- [x] G3 snapshot says what the doctor measured: Option health
      from read_health(), Option checks from the newest
      health_patterns row, text and JSON and --save.
      cargo test -p core -- int378_snapshot_health
      g11_no_health_read: 4 passed (three new, one ratchet).
      The whole suite: 443 passed, 11 failed.
      ask: no number is shown that nobody measured
      ruling: confirmed on int-378 c8e4a056
      evidence: Cursor job on origin/int-378 c8e4a056 (parent 5223a96e): 2 files, doctor/mod.rs and snapshot/mod.rs, 56 insertions and 22 deletions, matching the rehearsed diff; the four named tests gave 4 passed; box chain run: the whole suite 443 passed and 11 failed as the gate says; box CLI proof: snapshot prints health not measured and snapshot --json prints null for health and checks where the doctor never ran
- [x] G4 clip helper, its three tests and the four sites of
      the first cut (anomaly 246, decisions 1017 and 1412,
      snapshot 273; three of them reproduced as panics).
      cargo test -p core int378_cut1: 6 passed. The whole
      suite: 449 passed, 8 failed.
      ask: the reproduced panics are gone
      ruling: confirmed on int-378 b33ba3bc
      evidence: Cursor job on origin/int-378 b33ba3bc (parent c8e4a056): 4 files, 65 insertions and 4 deletions, clip helper in domains/mod.rs and the four sites; cargo test -p core int378_cut1 gave 6 passed; box chain run: the whole suite 449 passed and 8 failed as the gate says; box CLI proof: decision story with a decision whose byte 45 is inside a character panicked on main at decisions/mod.rs:1412 and printed the arc on the branch
- [x] G5 the other byte cuts (narrative 69 and 125, audit 724,
      journal 110, genealogy 469 and 528, attention 49 and 296,
      friday/mod.rs 1303, intent/mod.rs 4374, knowledge 525 and
      532). cargo test -p core int378_cut2: 1 passed. The whole
      suite: 450 passed, 7 failed.
      ask: no listed site cuts text at a byte count
      ruling: confirmed on int-378 eb2b3a05
      evidence: Cursor job on origin/int-378 eb2b3a05 (parent b33ba3bc): 8 files, 16 insertions and 16 deletions, the other byte cuts now use clip; cargo test -p core int378_cut2 gave 1 passed; box chain run: the whole suite 450 passed and 7 failed as the gate says
- [x] G6 events filter and knowledge patterns bind the typed
      domain as ?1. cargo test -p core int378_sql: 3 passed.
      The whole suite: 453 passed, 4 failed.
      ask: typed text is a value in the query
      ruling: confirmed on int-378 4ef34625
      evidence: Cursor job on origin/int-378 4ef34625 (parent eb2b3a05): 2 files, events/mod.rs and knowledge/mod.rs, 11 insertions and 10 deletions, the typed domain is bound as a parameter; cargo test -p core int378_sql gave 3 passed; box chain run: the whole suite 453 passed and 4 failed as the gate says; box CLI proof: events filter and knowledge patterns with a quote gave Database error near s on main and rc 0 on the branch
- [x] G7 the stress scenarios remove the rows they inserted,
      by id. cargo test -p core int378_stress: 3 passed. The
      whole suite: 456 passed, 1 failed.
      ask: a stress run leaves every real row
      ruling: confirmed on int-378 cb7e37d1
      evidence: Cursor job on origin/int-378 cb7e37d1 (parent 4ef34625): one file, stress/mod.rs, 39 insertions and 21 deletions, blob 13aacf059905; cargo test -p core int378_stress gave 3 passed; box chain run: the whole suite 456 passed and 1 failed as the gate says; box CLI proof: with a real doctor row stress scenario1 left 0 real rows on main and 1 real row on the branch
- [x] G8 friday_state exists after ensure_tables on a fresh
      database. cargo test -p core int378_friday_state: 1
      passed. The whole suite: 457 passed, 0 failed.
      ask: core friday decide and ask no longer fail on a fresh
      database
      ruling: confirmed on int-378 c4722560
      evidence: Cursor job on origin/int-378 c4722560 (parent cb7e37d1): one file, friday/planning.rs, 6 insertions, blob eb281174e2b9; cargo test -p core int378_friday_state gave 1 passed; the whole suite gave 457 passed and 0 failed; box CLI proof: friday decide gave Database error no such table friday_state on main and Decision recorded on the branch
- [x] G9 box proof, no commit: with env -i, a scratch HOME and
      a scratch ZERO_STATE_DIR, never a live one. The whole
      core suite passes 457 of 457 on the branch and the
      int378 tests pass 20 runs of 20; the 15 red tests fail
      on main. A built core on main and on the branch, each on
      a fresh scratch state.db: core snapshot, core snapshot
      --json and core snapshot --save, core events filter
      "it's", core knowledge patterns "it's", core friday
      decide and core friday ask, core decision story with a
      decision whose 45th byte is inside a character, core
      stress scenario1 and scenario2 with a real doctor row.
      Main panics or errs or deletes as in The Problem; the
      branch does not. clippy warnings for core not above
      main (715 bin, 842 test on main), rustfmt --check on
      zero/engine/src/main.rs the same 17 hunks as main (11 in
      integrity, 6 in intent, none new).
      ask: nothing a user can see changed except the lines
      named under The Solution
      ruling: confirmed on the box on c4722560, no commit
      evidence: box proof, no commit, on c4722560 with the branch code identical to the rehearsed chain except the filed intent: Cursor J9 run gave the whole suite 457 passed 0 failed, cargo test -p core int378 18 passed in the first run and 20 more runs with 0 failures, and the J1 commit ae147068 15 failed; box run of the same tree gave 20 of 20 clean runs of the suite (457) and of int378 (18); clippy core 714 warnings and 841 with all targets against main 715 and 842, the same one error at ledger_json.rs:932 as main; rustfmt 17 hunks, 11 in integrity and 6 in intent, as main; CLI before and after on fresh scratch databases as under G2 to G8
- [x] G10 laptop: cargo test -p core and -p novashell (the
      doors), doors run three times, d. core snapshot shows
      the health the doctor last wrote and its check counts,
      core snapshot --json shows the same numbers, core events
      filter "it's" prints no database error, core decision
      story prints without a panic. No live state.db repair.
      ask: the laptop agrees
      ruling: confirmed on the laptop on c4722560
      evidence: laptop on c4722560: cargo test -q -p core -p novashell gave 457 passed 0 failed and 391 passed 0 failed; doors run three times gave 4 passed 0 failed each time (core, shell, nsh-test, validate); d gave HEALTHY 100 percent 27 of 27 with All 77 intents valid; core snapshot printed 100 percent health; core snapshot --json printed health 100 and checks 27/27; core events filter with it quote s printed the Event Ledger with no database error; core decision story printed the story with no panic; no live state.db repair

## Job order
Jobs run on branch int-378 only. Agents never push to main and
open no pull request. Job I files this intent and nothing
else. Then J1 (G1 red tests, no production change), J2 to J8
(G2 to G8, one commit each), J9 (G9, a proof with no commit).
G10 is the laptop.

## Versions
- core minor (5.7.0 to 5.8.0), to be confirmed by Christian at
  close. core snapshot --json now says null where it said a
  number, and several commands that crashed now answer. The
  registry row in zero/registry/tools.toml and Cargo.lock move
  with Cargo.toml (INT-287, INT-292), which is what cicomplete
  --bump core=minor does.

- Everything else: none. zero-doctor stays 1.1.1, nsh 6.2.6
  and nsh-test 2.2.9.
