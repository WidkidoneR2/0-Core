---
id: 380
date: 2026-12-02
type: fix
title: "novashell and five more tools cut text at a byte count that panics inside an accented letter and build SQL from typed text, and core writes JSON from pasted text, so text must be cut at a character, SQL bound and JSON written as JSON"
status: in-progress
tags: [novashell, core, zero-core, sql, tests]
depends_on: []
format: 3
---

## Vision
A word, a path, a commit message or a table name that holds an
accented letter, an emoji or a quote no longer stops a tool of
Project 0. Text that is shortened is shortened at a whole
character. SQL never has typed or configured text pasted into
it: it is bound, and a quote typed in a prefix, a domain or a
table name is only text. An event or a snapshot that core
writes as JSON is JSON whatever text it carries.

## The Problem
Re-checked 2026-12-02 on origin/main
034a2056e531a2a8fb4e13f58a8d1da009a9ce80 (core 5.9.0,
zero-core 1.5.0, novashell 6.2.6, nsh-test 2.2.9, db-browse
2.1.2, friday-chat 2.1.4, zero-daemon 5.0.1, zero-ade 1.0.2,
zero-sandbox 3.0.3). Built with rustc 1.88.0 and ran
everything with env -i, a scratch HOME and a scratch
ZERO_STATE_DIR. Nothing under the laptop's home was touched
and no live state.db was opened. This is the fourth doctor
intent. It takes finding 58 (text cut at a byte count),
finding 57 (SQL built from typed or configured text) and the
format! JSON sites INT-379 listed and left (the other JSON
built from text in core), each re-checked against the code of
this commit. Line numbers are on 034a2056: in
zero/shell/novashell/src unless a path says otherwise, and in
zero/engine/src/domains for core. The suites on this commit
pass: core 501, novashell 391, zero-core 63, 983 tests in all
with the crates below.

1. text is cut at a byte count that can be inside a character
   (finding 58). &s[..n] panics when byte n is inside a letter
   of more than one byte. Measured: NSH_SPINE=0 nsh -c with
   three letter e with an acute accent panics, "byte index 3
   is not a char boundary; it is inside bytes 2..4", at
   commands/mod.rs 10540 (the cut of the typed command for the
   did-you-mean line). The other sites were read in code and
   each cuts text a person or a file supplied: a command, a
   path, an environment value, a commit message, a
   description, a label, a table cell.
   Thirty-three sites in nine files:
   - novashell commands/mod.rs, fourteen: 2224 (list, the tail
     of a directory name, [len - 37..]), 2373 (env load), 2481
     and 2486 (env diff), 2672 (audit log), 5217 (env), 5622,
     8736 and 8791 (since, commit messages), 10540 and 10678
     (the typed command, [..3]), 12161, 16617 (render_chart
     label) and 16729 (format_table cell).
   - novashell health_tui.rs 429, intent_tui.rs 427,
     cheatsheet_tui.rs 514 and 527.
   - friday-chat main.rs 146, 274, 343, 398 and 478.
   - db-browse main.rs 223, 426, 512, 837 and 842.
   - zero-daemon daemon.rs 1032, zero-ade main.rs 166 and
     zero-sandbox main.rs 1509.
   - core intent/mod.rs 4156 and 4240: intent.date[..7],
     guarded only by len() >= 7, so a date line written with a
     non-ASCII character panics core intent burndown and core
     intent velocity (read in code).
   Read and left alone because they cannot split a character:
   truncate_safe (commands/mod.rs 107 to 115, which backs up
   to a boundary), 181, 4040 and 5457 (positions from
   char_indices or find), 7081, 7083, 7114 and git_tui 138 (a
   git hash, a git date and git status letters), history_tui
   (cuts by character), the hash cuts in zero-git, rollback.rs
   30 and 62, decisions 626, 839 and 996, doc_steward 175,
   simulate 107, bug.rs 1044 (checks is_ascii) and
   reasoning.rs 417 and 439 (git dates). novashell config.rs
   260 was fixed by INT-372.

2. SQL is built from typed or configured text (finding 57).
   - commands/mod.rs 13311 (find_cmd, the fd command): the
     prefix is pasted into LIKE '{}%'. Measured on a three-row
     file_index: fd /a'b is a syntax error, fd with the prefix
     zz' OR 1=1 OR path LIKE ' lists all three rows, and fd
     /a/_lpha lists /a/alpha.txt because _ and % are wildcards
     in the pasted pattern.
   - db.rs 1169 to 1182 (query_events): the domain is pasted
     into the query. Its callers are events_table (6166),
     events (12078) and since, and the domain is typed.
     Measured: db events --domain a'b is a syntax error.
   - triggers.rs 151: the domain of an event trigger comes
     from the trigger's config and is pasted into the query,
     so a domain with a quote is a syntax error and one with
     SQL in it runs.
   - commands/mod.rs 3615 and 3618: db events --domain X
     --action Y pastes both with push_str(format!). The
     raw-SQL passthrough of db is by design (finding 48) and
     stays; only these two pasted filters change.
   - db-browse main.rs 290 and 300: a table name is pasted
     between double quotes in the count and the select. A
     table name with a quote in it breaks both.
   Checked and fine (a constant, an integer or a LIKE pattern
   already bound as a parameter): commands/mod.rs 3652, 3663
   and 3673, db.rs 509, 522, 882, 1124, 1138 and 1690,
   digest.rs 97, main.rs 5875 and 6352, and nsh-test 2463.

3. core builds JSON for events and for the snapshot from text
   with format! (the rest of finding 56). INT-379 made
   EventWriter and the JSONL line write any text as JSON;
   these sites build the payload they hand to it. A quote or a
   backslash in the text makes it invalid JSON, or, for git
   status, makes the whole detail a JSON string that holds
   text that is not JSON.
   - doctor/mod.rs 338: the event of a failed check pastes the
     id, the name and the message of the probe (read in code).
   - snapshot/mod.rs 384 (tool names and versions), 396
     (decision descriptions and outcomes; a description had
     its double quotes swapped for single ones, which is lossy
     and still breaks on a backslash or a line break), 407
     (policies) and 412 (the render_json template: version,
     date, git_remote twice). Measured: core decision record
     with a quote and a backslash, then core snapshot --json:
     json.loads says Invalid \escape.
   - git/mod.rs 102: the branch name. Measured on a branch
     named fix"q: the stored detail is a string, not an
     object.
   - synthesis/mod.rs 136: the brief, with the same quote swap
     (read in code).
   - deploy/mod.rs 153: the tool, the version and the outcome
     are typed. Measured: core deploy record 'my"tool' 1.0
     success stores {"tool":"my"tool",...}.
   - security/mod.rs 1147: the patch is typed. Measured:
     security simulate with a quote stores a payload
     json.loads rejects.
   - narrative/mod.rs 214: --since is typed. Measured:
     narrative --since 'a"b' stores a payload json.loads
     rejects.

4. Not in this intent, read on this commit. The other readers
   of the dead health file and the invented health stay filed:
   decisions (F-0077), events (F-0074), predict (F-0075),
   reaction line 183 (F-0076), doctor history (F-0079) and the
   shell commands (F-0080). zero-sandbox does not compile with
   rustc 1.88.0 on main (cgroup.rs 60, E0277), so it cannot be
   built or tested on the box; its one cut is changed here and
   proved by a source scan.

## The Solution
In zero-core (one small module), novashell, friday-chat,
db-browse, zero-daemon, zero-ade, zero-sandbox and core, plus
tests.

1. one helper, zero_core::text. clip(s, n) returns the longest
   prefix of s of at most n bytes that ends on a character
   boundary, and clip_tail(s, n) the longest suffix of at most
   n bytes that starts on one. For ASCII text they are the
   byte slices they replace, so no line a person sees today
   changes, and a text that holds a wide character is
   shortened one character earlier at most instead of
   panicking. Every site of problem 1 uses it, with the same
   byte count as before; core intent/mod.rs uses .get(..7) on
   the date, which is None where byte 7 is inside a letter, so
   that intent is left out of the month count.

2. SQL binds what was typed. query_events and the event
   trigger bind the domain as a parameter. db events builds
   its query with a pure function, db_events_sql, that returns
   the SQL and the values to bind. The fd prefix is bound too,
   with ESCAPE and the characters backslash, % and _ escaped,
   so a prefix is the literal start of a path: a quote is only
   a quote, and % and _ are no longer wildcards in it.
   db-browse puts a table name between double quotes with any
   double quote in it doubled (quote_ident).

3. JSON is written as JSON. The sites of problem 3 build their
   payload with crate::runtime::json_text (INT-379) for every
   text they hold, in small pure functions that tests call:
   failed_check_payload, status_payload, brief_payload,
   deploy_payload, simulate_payload and run_payload, and
   render_json in snapshot. A payload with plain text is the
   same bytes as before, apart from the swapped quotes in a
   description or a brief that held a quote.

4. tests, all named int380_ so the job gates can filter them.
   Fifty-five in all. Thirty-one arrive in J1 and twenty-five
   of them fail on main for the reason in The Problem; the
   other six pass on main and guard what must not change (the
   scanner sees the shapes it must, every other cut in the
   tree was reviewed, the four filters of the events listing,
   a trigger that fires on a recent event of its domain, a
   plain fd prefix, a snapshot of plain text). Twenty-four
   more arrive with the fixes: five of the helper, two of
   format_table, two of the fd prefix and the db events
   filters, three of db-browse and twelve of the core
   payloads. The scans live in zero-core and read every file
   under zero/, as the INT-370 ratchet does, so they cover
   zero-sandbox and the screens that no test can draw: a cut
   ratchet that flags [..N], [0..N], [..x.len().min(N)],
   [x.len() - N..] and the cut variables of the shell, with a
   reviewed list of twenty cuts of ASCII text, each with its
   reason, and one scan per SQL site and per JSON site. The
   helper tests, the format_table tests, the SQL tests and the
   payload tests run the code with accented text, quotes,
   backslashes and line breaks. They use an in-memory database
   or a temp directory, never a real state.db.

## Limits
- In scope: zero/tools/zero-core/src (text.rs, lib.rs with the
  scans), zero/shell/novashell/src (commands/mod.rs, db.rs,
  triggers.rs, health_tui.rs, intent_tui.rs,
  cheatsheet_tui.rs), zero/tools/friday-chat, db-browse,
  zero-daemon, zero-ade and zero-sandbox (one cut each, and
  the identifier quoting in db-browse), and
  zero/engine/src/domains: doctor, git, synthesis, deploy,
  security, narrative, snapshot, intent (two lines) and mod.rs
  (the scans), plus tests.

- Out of scope: the readers of the dead health file and the
  invented health (F-0074, F-0075, F-0076, F-0077, F-0079,
  F-0080), and the daemon beyond its one cut.

- Out of scope: the raw SQL passthrough of db and query (by
  design, finding 48), the SQL that uses only constants,
  integers or parameters, the fd command's other behavior, and
  table schemas.

- Out of scope: making zero-sandbox compile with rustc 1.88.0
  (the comparison at cgroup.rs 60), and any other change to
  zero-sandbox.

- Out of scope: drawing the screens: health_tui, intent_tui
  and cheatsheet_tui change one cut each and are checked by
  the scans and the helper tests, not by a terminal.

- Out of scope: the F-0069 to F-0072 records, nsh-test and
  zero-doctor, and versions other than the close bump under
  Versions.

- How deep: the failing path of each finding and the proof
  that it cannot come back. Not a rewrite of any command, of
  the snapshot or of the event bus.

- Stop and ask: if a fix needs a change to a table schema, to
  Cargo.toml beyond the close bump, to what a command prints
  beyond the lines named under The Solution, or if a red test
  cannot be made to fail for the reason in The Problem.

- Done means: G1 through G11 below pass, the laptop included.
  A ticked gate with empty evidence does not complete.

## Success Criteria
- [x] G1 red first: tests only, no production change, 31 tests
      named int380_ in zero-core, novashell and core. cargo
      test -p zero-core -p novashell -p core -- int380: 6
      passed, 25 failed, each failure for the reason in The
      Problem. The whole suite: 989 passed, 25 failed (the
      later gates). Main passes 983.
      ask: the red tests fail on main for the reason in The
      Problem, and nothing else changes
      ruling: confirmed on int-380 a1e89af2
      evidence: J1 on origin/int-380 a1e89af2, tests only. Box and Cursor runs: the int380 filter gives 6 passed and 25 failed at this commit, each failure for the reason in The Problem. The 25 pass at the tip.
- [x] G2 the text helper. cargo test -p zero-core --
      int380_text: 5 passed. The whole suite: 994 passed, 25
      failed (the later gates).
      ask: one helper cuts at a character and is the byte
      slice for ASCII
      ruling: confirmed on int-380 04d0c9b6
      evidence: J2 04d0c9b6, zero_core::text clip and clip_tail. Blobs on GitHub equal the rehearsed blobs. The five int380_text tests pass at the tip.
- [x] G3 novashell commands/mod.rs cuts at a character in its
      fourteen sites. cargo test -p zero-core -p novashell --
      int380_cuts_novashell_commands int380_format_table: 3
      passed. The whole suite: 997 passed, 24 failed (the
      later gates).
      ask: no typed command, path, value or message panics the
      shell
      ruling: confirmed on int-380 61f6ced5
      evidence: J3 61f6ced5, fourteen byte cuts in novashell commands now cut at a character. Blobs on GitHub equal the rehearsed blobs. Its three tests pass at the tip.
- [x] G4 the three novashell screens cut at a character. cargo
      test -p zero-core -- int380_cuts_novashell_screens: 1
      passed. The whole suite: 998 passed, 23 failed (the
      later gates).
      ask: no screen panics on an accented title
      ruling: confirmed on int-380 61e63b61
      evidence: J4 61e63b61, the three novashell screens cut at a character. Blobs equal the rehearsed blobs. The test passes at the tip. The screens themselves were not opened by eye, they are covered by the test and the scan.
- [x] G5 novashell binds the domain, the trigger domain, the
      db events filters and the fd prefix. cargo test -p
      zero-core -p novashell -- int380_sql_events_listing
      int380_sql_event_trigger int380_sql_db_events
      int380_events_listing_tests int380_trigger_tests
      int380_find_tests: 15 passed. The whole suite: 1010
      passed, 13 failed (the later gates).
      ask: a quote in typed or configured text is text, not
      SQL
      ruling: confirmed on int-380 daaff9f6
      evidence: J5 daaff9f6, domain, trigger domain, db events filters and the fd prefix are bound, and the fd prefix is literal. Blobs equal the rehearsed blobs. Its 15 tests pass at the tip.
- [x] G6 friday-chat and db-browse cut at a character and
      db-browse quotes a table name. cargo test -p zero-core
      -p db-browse -- int380_cuts_friday_chat
      int380_cuts_db_browse int380_sql_db_browse int380_tests:
      6 passed. The whole suite: 1016 passed, 10 failed (the
      later gates).
      ask: a long accented message or a table name with a
      quote does not stop the tool
      ruling: confirmed on int-380 97cdc0ee
      evidence: J6 97cdc0ee, friday-chat and db-browse cut at a character and db-browse quotes a table name. Blobs equal the rehearsed blobs. Its 6 tests pass at the tip.
- [x] G7 zero-daemon, zero-ade and zero-sandbox cut at a
      character. cargo test -p zero-core --
      int380_cuts_daemon_ade_and_sandbox: 1 passed. The whole
      suite: 1017 passed, 9 failed (the later gates).
      zero-sandbox is covered by the scan only, it does not
      compile with rustc 1.88.0.
      ask: no description or last line panics a tool
      ruling: confirmed on int-380 99c8deea
      evidence: J7 99c8deea, zero-daemon, zero-ade and zero-sandbox cut at a character. Blobs equal the rehearsed blobs. The test passes at the tip. The zero-sandbox line is covered by the scan, and the laptop cargo check of zero-sandbox passed.
- [x] G8 core writes the payload of six events as JSON
      (doctor, git, synthesis, deploy, security, narrative).
      cargo test -p core -- int380_json_doctor int380_json_git
      int380_json_synthesis int380_json_deploy
      int380_json_security int380_json_narrative
      int380_payload_tests: 18 passed. The whole suite: 1035
      passed, 3 failed (the later gates).
      ask: a quote typed into one of these commands no longer
      breaks its event
      ruling: confirmed on int-380 0600a46d
      evidence: J8 0600a46d, six core events write JSON for any text. Blobs equal the rehearsed blobs. Its 18 tests pass at the tip, and the box CLI proof parsed the deploy, security and narrative payloads.
- [x] G9 the snapshot JSON is JSON, and the intent date is cut
      with .get. cargo test -p zero-core -p core --
      int380_json_snapshot int380_snapshot_json
      int380_cuts_core_intent: 4 passed. The whole suite: 1038
      passed, 0 failed.
      ask: core snapshot --json parses for any decision text
      ruling: confirmed on int-380 9a5bee5e
      evidence: J9 9a5bee5e, snapshot JSON is JSON and the intent date is cut with get. Blobs equal the rehearsed blobs. Its 4 tests pass. The laptop snapshot json parsed. The intent date cut is covered by the test and the scan only.
- [x] G10 box proof, no commit: with env -i, a scratch HOME
      and a scratch ZERO_STATE_DIR, never a live one. The
      whole suite passes 1038 of 1038 on the branch and the 55
      int380 tests pass 20 runs of 20; the 25 red tests fail
      on main. A built nsh and core on main and on the branch,
      each on a scratch state.db: NSH_SPINE=0 nsh -c with
      three accented letters (main panics, the branch says
      command not found), fd with the prefixes /a/, zz' OR 1=1
      OR path LIKE ', /a/_lpha and /a'b, and db events
      --domain a'b; core deploy record, security simulate,
      narrative --since, git status on a branch named fix"q
      and core snapshot --json after a decision with a quote
      and a backslash, the payloads parsed. Main panics, lists
      three rows for the injected prefix, stores payloads that
      do not parse and prints a snapshot that does not parse;
      the branch does not. clippy --all-targets warnings not
      above main in any crate (main: core bin 705 and test
      832, db-browse 11, friday-chat 19, zero-ade 4, zero-core
      lib 19 and test 21, zero-daemon 20; branch: core bin 701
      and test 828, db-browse 10, the rest the same; novashell
      prints none; the run ends in the one error of main,
      using a non-octal value to set unix file permissions in
      intent/ledger_json.rs, which is not ours), rustfmt
      --check on the root file of each crate with the hunks of
      main and none new (core zero/engine/src/main.rs the same
      17: 11 in integrity, 6 in intent; novashell the same 5;
      zero-core, db-browse, friday-chat, zero-daemon, zero-ade
      and zero-sandbox 0).
      ask: nothing a user can see changed except the lines
      named under The Solution
      ruling: confirmed on the box on 9a5bee5e, no commit
      evidence: J10 box proof, no commit, tip 9a5bee5e, main 034a2056 unchanged, 22 blobs equal. The whole suite is 1038 passed and 0 failed. The 55 int380 tests pass 21 runs of 21. Red at J1 is 6 passed and 25 failed. Clippy warnings are not above main in any crate (core bin 701 against 705, test 828 against 832, db-browse 10 against 11, others the same) and the run ends in the one error of main at intent/ledger_json.rs line 932, which is not ours. Rustfmt hunks are those of main, none new. The box CLI proof showed main panics or writes bad JSON and the branch does not. zero-sandbox was not built on the box.
- [x] G11 laptop: cargo test -p zero-core -p novashell -p core
      -p db-browse -p friday-chat -p zero-daemon -p zero-ade
      and cargo check -p zero-sandbox (it does not compile
      with rustc 1.88.0, so the laptop's rustc is the first
      build of its one changed line), doors run three times,
      d. nsh with an unknown command typed with NSH_SPINE=0
      says did you mean, fd README lists files, core snapshot
      --json parses and core events filter prints. No live
      state.db repair.
      ask: the laptop agrees
      ruling: confirmed on the laptop on 9a5bee5e
      evidence: Laptop run on int-380 at 9a5bee5e. cargo test of the seven crates passed (522, 405, 103, 3, 1 and the small ones, 0 failed), cargo check -p zero-sandbox passed, doors passed three times (4 of 4 each), d showed HEALTHY 100 with 27 of 27, core snapshot json parsed, NSH_SPINE=0 nsh -c cargp said command not found and did you mean cargo, core events filter doctor printed the ledger. Not shown: fd README listed no files because the file index on the laptop is empty, so the literal prefix with results was proven on the box only. friday decide with a quote and the not-measured path were not run on the laptop. No live state.db repair.

## Job order
Jobs run on branch int-380 only. Agents never push to main and
open no pull request. Job I files this intent and nothing
else. Then J1 (G1 red tests, no production change), J2 to J9
(G2 to G9, one commit each, in this order: J2 adds the helper
every later job uses, J3 and J5 both change commands/mod.rs so
they run one after the other, and J4, J6, J7, J8 and J9 each
touch files no other job touches), J10 (G10, a proof with no
commit). G11 is the laptop.

## Versions
- zero-core minor (1.5.0 to 1.6.0): a new public module,
  zero_core::text. core patch (5.9.0 to 5.9.1), novashell
  patch (6.2.6 to 6.2.7), db-browse patch (2.1.2 to 2.1.3),
  friday-chat patch (2.1.4 to 2.1.5), zero-daemon patch (5.0.1
  to 5.0.2), zero-ade patch (1.0.2 to 1.0.3) and zero-sandbox
  patch (3.0.3 to 3.0.4): each fixes a panic or a wrong
  payload with no new feature. All to be confirmed by
  Christian at close. The registry rows in
  zero/registry/tools.toml and Cargo.lock move with each
  Cargo.toml (INT-287, INT-292), which is what cicomplete with
  one --bump per crate does.

- Everything else: none. nsh-test stays 2.2.9 and zero-doctor
  1.1.1.
