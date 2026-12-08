---
id: 391
date: 2026-12-08
type: fix
title: "one batch: unknown stops being a made-up number in the history readers, the decision context, snapshot, nsh and zero-insightd, a decision lookup stops pasting SQL, the findings report shows what needs fixing, what is fixed and what is new, and nine already fixed findings get their proof and their trailer"
status: planned
tags: [batch, core, novashell, zero-insightd, findings, unknown-is-not-a-number, security]
depends_on: [390]
fixes: [F-0074, F-0075, F-0076, F-0077, F-0078, F-0158, F-0171, F-0173, F-0080, F-0168, F-0196, F-0197, F-0153, F-0155, F-0157, F-0159, F-0160, F-0166, F-0167, F-0175, F-0181]
format: 3
---

RULINGS (Christian): R1 the `findings` screen gains keys and a counts line and
nothing else: its list, its header words and its plain pipe output stay as
INT-307 ruled them. R2 "new" means filed on or after the day of the last
Release: commit, or the last 7 days when no release is found, and the report
says which. F-0079 and F-0111 are closed without a fix in this batch (reasons
below). Every other earlier ruling stands: 389 is held for the ship intent;
R1 of INT-390 (hardened refuses even with --allow-degraded) is its own later
intent and clippy is a later batch. Ids: this intent is 391, the new records
are F-0196, F-0197 and F-0198. Checked on origin/main e1677a27 and on every
branch of origin (79 refs): no 391, no F-0196 or higher exists.

## Vision
Core says "not measured" where it did not measure, and never a number it made
up: the history readers, the decision context, snapshot, the stress commands,
nsh and zero-insightd. A decision lookup stops pasting its text into SQL. When
Christian types `findings` he sees three things at once: what still needs
fixing (worst first, each with what is still needed), what is fixed (with the
commit that fixed it) and what is new since the last release. Findings that
turned out to be fixed already are closed with the test that proves it.

## The Problem
Checked 2026-12-08 on origin/main e1677a27 (INT-390 complete: core 5.10.0,
novashell 6.4.0, nsh-test 2.4.2, zero-insightd 0.1.2). Every claim was read in
the code on that commit, and every proof test named in B was run on the box
(cargo +stable 1.100.1, scratch HOME and ledger, never a live state.db).
`core bug list` on main reads 188 findings: 94 open, 91 solved, 3 closed.

A. STILL BROKEN (red test first, then the fix). Security first, then by file.
1. F-0158 (medium, security) decisions/mod.rs find_similar_context (~841)
   builds its SQL with format!: `LIKE '{}%'` from the first six bytes of the
   caller's hash and `LIMIT {}` from a number. A hash of `%%%%%%` matches every
   decision; a hash with a quote (`it's-1`) is a syntax error that is swallowed
   and returns nothing. It also cuts `&context_hash[..6]` after a length
   check only, so a hash such as `a` plus four two-byte letters panics.
2. F-0197 (low, new) decisions/mod.rs ~626 (decisions show):
   `&ctx_hash[..6]` panics when the stored hash is shorter than six bytes.
3. F-0077 (medium) decisions/mod.rs DecisionContext::capture (~55) reads
   cache/health_score (a file nothing writes, INT-378) and falls back to a
   made-up 95. The number feeds fingerprint(), risk_score() and the lines in
   decisions (192, 208, 893, 917-920, 1051) and simulate (36, 51-54, 187).
4. F-0074 (medium) events/mod.rs: six history readers turn a doctor run with
   no detail.health into 95 (why_health_since ~1250, why_causal ~1331,
   why_chain ~1429, why_suggest ~1778, why_workspace ~1985) or into 0
   (why_health ~473, health_str.parse().unwrap_or(0)).
5. F-0075 (medium) predict/mod.rs: health (~352, ~398) and decline (~469,
   ~481) turn a missing reading into 95, and `scores.last()...unwrap_or(95)`
   forecasts from a number nobody measured.
6. F-0076 (medium) reaction/mod.rs eval_health_advisory (~183) counts a run
   with no detail.health as a made-up 95, so it dilutes the average and the
   "below 95" count.
7. F-0078 (medium) daemon/mod.rs status (~59): `fc["health"].as_u64()
   .unwrap_or(0)` prints "Health: 0%" when the daemon sent no health.
8. F-0173 (medium) stress/mod.rs scenario1 (~470) writes a 72 percent doctor
   row into the live events table and deletes it again. A crash between the
   two leaves a false doctor run in the record. (The deletion by pattern is
   fixed, INT-378: see B.)
9. F-0171 (medium) snapshot/mod.rs (~98): a tool with no audit row gets score 0
   (`unwrap_or(0)`), is ranked, and the JSON says "score":0.
10. F-0080 (medium) novashell commands/mod.rs: the checkpoint list (~6946)
    prints health 0 for a row with no detail.health, and `since` (~8771-8779)
    turns it into 95 for the first and last reading.
11. F-0168 (medium) zero-insightd src/main.rs Status (~295-305): a database
    without the zero_events or insights table prints "events observed: 0" and
    "pending insights: 0" and exits 0. (The unknown-argument and no-database
    halves are fixed, INT-382: see B.)
12. F-0196 (medium, new) the findings report. `findings` is the INT-307 screen
    (findings_tui.rs): open first, fixed last, keys o, h and a, and nothing
    that says how many are open, fixed or new. `core bug list` shows rows
    and a count line but no "still needs" line, no fixing commit and no new
    section. `core bug` (dashboard) shows counts only.

B. ALREADY FIXED IN CODE, NO TRAILER (proof by passing tests, then close).
All run on the box on main e1677a27 and passing:
13. F-0153 integrity 100 percent: int376_a_failed_autofix_stays_in_the_score_
    when_another_fix_worked, int376_quick_scan_is_not_100_when_the_tables_
    cannot_be_made (core, INT-376).
14. F-0155 snapshot panics on a fresh db: int378_snapshot_fresh_db_does_not_
    panic (core, INT-378).
15. F-0157 intent events not JSON: int379_intent_event_payload_is_json_with_
    the_id_as_a_string, int379_intent_event_payload_is_json_for_any_id_text
    (core, INT-379).
16. F-0159 stress deletes real rows: int378_stress_scenario1_keeps_a_real_
    doctor_row, int378_stress_scenario2_keeps_real_doctor_rows,
    int378_stress_events_keeps_a_real_stress_row (core, INT-378).
17. F-0160 UTF-8 byte slicing: int378_cut1_no_byte_slice_of_text_in_the_
    reproduced_sites, int378_cut2_no_byte_slice_of_text_in_the_other_core_
    sites, int378_cut1_clip_* (3), int378_cut1_decision_story_cut_inside_a_
    character, int378_cut1_snapshot_decision_cut_inside_a_character (core) and
    the int380_cut_tests scan of every crate (zero-core, 8 passing).
18. F-0166 friday-chat unwraps: int382_facts_on_empty_db_does_not_panic,
    int382_patterns_on_empty_db_does_not_panic, int382_events_on_empty_db_does_
    not_panic, int382_facts_on_empty_table_lists_none, int382_log_conversation_
    writes_a_correlation_id (friday-chat, 5 of 5, INT-382).
19. F-0167 db-browse `:` runs any SQL: int382_delete_is_refused,
    int382_drop_is_refused, int382_insert_is_refused, int382_pragma_assignment_
    is_refused, int382_default_open_is_read_only, int382_write_mode_is_explicit_
    and_confirmed and the guards (db-browse, 8 of 8, INT-382).
20. F-0175 JSON built with format!: int379_friday_decide_event_payload_is_json_
    for_typed_text (core, INT-379) and the int379_json_* and int380_json_*
    scans (core).
21. F-0181 tests write the real status file: int383_a_test_engine_gets_a_
    scratch_cache_home and int383_a_failed_command_still_writes_failure_to_the_
    caret_file (novashell, 2 of 2, INT-383).

C. NEW FINDINGS FILED BY THIS INTENT (commit 0)
F-0196 (item 12), F-0197 (item 2) and F-0198 (high). F-0198: the decision
context invents recent_error_count 0, update_recency_days 7 and
security_scan_age_days 1 (decisions/mod.rs ~71-73). security_scan_age_days
is read by risk_score and by the "security scan is old" lines in decisions
and simulate, so they can never fire. F-0198 is NOT fixed here: the real
source of the last security scan needs its own look. It stays open, filed,
and will show in the NEW section of the report.

D. CLOSED WITHOUT A FIX (the record is edited, not a trailer)
F-0079: the 0 fallbacks are unreachable, `points.is_empty()` returns "No
health history found" (doctor/mod.rs ~821) before them (INT-390 ruling).
F-0111: the cargo doc warning is gone. `cargo doc --locked --workspace
--no-deps` prints 0 warnings on cargo 1.88.0 and 1.100.1 (measured on main
and again in G5).

E. HELD OUT OF THIS BATCH
F-0162 (zero-git exit code: its only proof is a source scan, so it needs a
behavioural test first), F-0169 (no description of the flake), F-0014, F-0039
and F-0040 (held), F-0130 (secrets in clear: too large), the clippy findings,
and every other open finding.

## The Solution
1. Red first, one commit: every failing test in G1 plus the guard tests.
2. Unknown is not a number. Where a doctor run has no detail.health it is not
   a reading: the six events readers, the two predict readers and the reaction
   advisory skip it (never 95, never 0); with no reading left they print "not
   measured" or "not enough data", and no trend, forecast or average is drawn.
   DecisionContext.health_score becomes Option<u8>, read from
   zero_core::paths::read_health() (what the doctor wrote); None adds no risk,
   prints "not measured" and fingerprints as `hx`; a known health fingerprints
   exactly as before and an old stored context still reads. daemon status
   prints "Health: not measured". snapshot keeps Option<i64> per tool: an
   unaudited tool prints "not audited", is not ranked and is "score":null in
   the JSON. novashell prints "not measured" in the checkpoint list and drops
   unmeasured runs from `since`. zero-insightd status prints "not available
   (no zero_events table)" per missing table and exits 1.
3. find_similar_context binds its values: `substr(context_hash, 1, length(?1))
   = ?1` and `LIMIT ?2`, with the prefix cut by str::get(..6) (no panic) and
   decisions show cut the same way. No text is pasted into SQL.
4. stress scenario1 stops writing a doctor row: the 72 is added in memory to
   the real readings and nothing is inserted or deleted.
5. The findings report (F-0196). `core bug report [--since DAY]` prints three
   plain sections and a counts line: STILL NEEDS FIXING (open and unknown,
   grouped high, medium, low, unrated, each with where it is and a "still
   needs" line, and a "refs" line for each commit that names it with Refs:),
   FIXED (newest first, the day and the fixing commit), and NEW (filed on or
   after the last Release: commit's day, or the last 7 days) plus a CLOSED
   WITHOUT FIX list. State comes only from state_of and the Fixes trailers, so
   a fix moves a finding from the first section to the second by itself. The
   findings screen shows a counts line (still needs, fixed, new) and gains the
   keys f (fixed) and n (new); the list, header and pipe output do not change.
6. Ledger: commit 0 files this intent and F-0196, F-0197, F-0198; the fix
   commits carry their Fixes trailers; one `ledger:` commit carries the nine
   proof-only trailers and names the proof tests; one `ledger:` commit closes
   F-0079 and F-0111 (the closed_without_fix line). Nothing is green without
   a passing test.

## Limits
- In scope: zero/engine/src/domains/decisions/mod.rs, simulate/mod.rs and
  security/mod.rs (the DecisionContext readers only), events/mod.rs,
  predict/mod.rs, reaction/mod.rs, daemon/mod.rs, stress/mod.rs,
  snapshot/mod.rs; zero/engine/src/domains/intent/bug.rs, trace.rs (one
  reader of Refs: trailers and the last Release: day), view.rs and
  findings_tui.rs (additive only), plus the clap enum in cli/parser.rs and the
  arm in app/dispatcher.rs for `core bug report`; zero/shell/novashell/src/
  commands/mod.rs; zero/tools/zero-insightd/src/main.rs and its tests; the
  records F-0196 to F-0198, F-0079, F-0111 and the nine proof-only records
  only for the trailer commit; this intent.
- Out of scope: F-0198 (filed, not fixed); alignment and commits_today in the
  daemon status (same class, not named by F-0078); the other invented fields
  of DecisionContext; zero-sandbox, zero-core, zero-git, db-browse and
  friday-chat code; the hardened policy change (own intent); clippy; any
  change to what state_of means; any change to INT-307's list line, header
  words or plain output.
- How deep: make the stated lies true. No redesign of decisions, events or
  the findings screen. Existing tests are not edited, except one that pins an
  invented number (list it in the commit body) and the INT-307 tests which
  must pass unchanged.
- Stop and ask: if a fix needs unsafe code; if a security guard or policy
  would relax; if an existing test other than one pinning an invented number
  must change; if Cargo.lock moves; if a proof test in B does not pass (drop
  that finding from the ledger commit and say so); if an INT-307 test fails.
- Done means: every gate below passes, the laptop included, with no warning
  from any warning gate. A ticked gate with empty evidence does not complete.

## Success Criteria
- [ ] G1 one red commit. The red tests fail for the stated reasons and the
      guard tests pass. Red: int391_f0158_hash_of_percent_signs_matches_nothing,
      int391_f0158_hash_with_a_quote_is_found, int391_f0158_hash_with_a_wide_
      letter_does_not_panic, int391_f0197_short_hash_does_not_panic,
      int391_f0077_unknown_health_is_not_95, int391_f0077_known_health_
      fingerprints_as_before, int391_f0074_* (six, one per reader),
      int391_f0075_* (health, decline), int391_f0076_advisory_skips_a_run_
      without_health, int391_f0078_daemon_health_missing_is_not_0, int391_
      f0173_scenario1_inserts_no_row, int391_f0171_unaudited_tool_is_not_
      scored, int391_f0080_* (checkpoints, since), int391_f0168_status_
      without_tables_is_not_0, int391_f0196_* (the report tests of G4).
      Guards that pass today: int391_f0158_plain_hash_still_finds_its_
      decisions, int391_f0074_a_measured_run_still_counts, int391_f0171_an_
      audited_tool_keeps_its_score, int391_f0168_status_with_tables_still_
      counts.
      ruling:
      evidence:
      ask: the tests fail before the fix and for the right reason

- [ ] G2 core (F-0158, F-0197, F-0077, F-0074, F-0075, F-0076, F-0078,
      F-0173, F-0171): the red tests are green; no reader prints 95 or 0 for a
      reading that was not taken; a lookup with `%%%%%%` or a quote matches
      exactly its own prefix; stress writes no doctor row.
      ruling:
      evidence:
      ask: Core says not measured, and a lookup cannot be talked into SQL

- [ ] G3 nsh and zero-insightd (F-0080, F-0168): the red tests are green; the
      checkpoint list and `since` print "not measured" for an unmeasured run;
      status names a missing table and exits 1.
      ruling:
      evidence:
      ask: the shell and the daemon status do not invent a number

- [ ] G4 the findings report (F-0196): tests green for: three sections from a
      mixed ledger with the counts line; open grouped high, medium, low,
      unrated with a still-needs line; a Refs: commit shown under its open
      finding; a Fixes: trailer moves a finding from STILL NEEDS to FIXED
      with its commit and day (same records, before and after); NEW on the
      boundary day and the 7-day fallback; a scratch git repo end to end
      (record, Fixes commit, Release commit); unreadable git still prints and
      exits 3; plain ASCII; the screen's counts line and the f and n keys;
      all INT-307 and INT-300 tests unchanged and passing.
      ruling:
      evidence:
      ask: findings shows needs fixing, fixed and new, and updates itself

- [ ] G5 warnings: on cargo +1.88.0 and on cargo 1.100.1, `cargo build
      --locked --workspace --all-targets`, `cargo build --locked --release
      --workspace` and `cargo doc --locked --workspace --no-deps` each print 0
      lines starting with `warning` (the doc count proves F-0111).
      ruling:
      evidence:
      ask: no warning in dev, release or docs

- [ ] G6 tests: `cargo test -q --locked --no-fail-fast` for core, novashell,
      nsh-test, zero-insightd, zero-core, friday-chat and db-browse passes on
      both cargos, and every proof test named in B passes by name.
      ruling:
      evidence:
      ask: the nine closed findings stay proven

- [ ] G7 ledger: F-0196, F-0197 and F-0198 are filed in commit 0; the Fixes
      trailers exist only for findings whose test passes (12 fix commits and
      the nine proof findings); F-0079 and F-0111 carry a closed_without_fix
      reason; F-0198 stays open; `core intent validate` and `core bug check`
      report nothing new; `core bug list` on the branch shows the expected
      counts.
      ruling:
      evidence:
      ask: no finding is green without a passing test

- [ ] G8 box proof, no commit: env -i, scratch HOME and ledger, no live
      state.db; the red tests then green; the guard tests pass before and after;
      the full nsh-test failure list equals main's; no push except int-391.
      ruling:
      evidence:
      ask: nothing a user can see changed except the lines named

- [ ] G9 laptop: plain cargo (never cargo +toolchain): G5 and G6 with the
      warning counts printed; doors 4 of 4.
      ruling:
      evidence:
      ask: the laptop agrees

- [ ] G10 laptop, the report: `core bug report` and `findings` show the three
      views. After the ledger commits `core bug list` on the branch reads 191
      findings: 74 open (94, less 19 fixed and 2 closed, plus F-0198), 112
      solved (91 plus 21) and 5 closed (3 plus F-0079 and F-0111). After the
      merge `core bug report` lists F-0196, F-0197 and F-0198 under NEW.
      ruling:
      evidence:
      ask: the report matches the ledger

## Job order
ONE Cursor job on branch int-391 (hyphen), from origin/main e1677a27:
commit 0 files this intent and F-0196, F-0197, F-0198; J1 the red commit; J2
decisions/mod.rs (F-0158, F-0197, F-0077); J3 events/mod.rs (F-0074); J4
predict/mod.rs (F-0075); J5 reaction/mod.rs (F-0076); J6 daemon/mod.rs
(F-0078); J7 stress/mod.rs (F-0173); J8 snapshot/mod.rs (F-0171); J9
novashell commands/mod.rs (F-0080); J10 zero-insightd (F-0168); J11 the
findings report in bug.rs (F-0196); J12 the ledger commits; then J13 the box
proof and the push of branch int-391 only. Every commit carries the seal of
this plan; fix commits carry `--trailer "Fixes: F-NNNN"`. Eric reviews.
Christian merges, seals, ships and runs d.

## Versions
Do not bump any crate on the branch. The close bump, confirmed by Christian
when he runs Block 0: core minor 5.10.0 to 5.11.0 (new `core bug report`,
new keys on `findings`, readers say "not measured", a safer lookup);
novashell patch 6.4.0 to 6.4.1 (two outputs say "not measured");
zero-insightd patch 0.1.2 to 0.1.3 (status names a missing table). Unchanged:
nsh-test 2.4.2, zero-core 1.6.0, zero-sandbox 3.1.0, zero-git 5.3.1,
friday-chat 2.1.7, db-browse 2.2.0, ship 1.0.3, zero-doctor 1.1.2 and every
other crate (their findings close by test and trailer, no code change).
The close command is cicomplete 391 --bump core=minor --bump nsh=patch
--bump zero-insightd=patch with every other crate skipped.
