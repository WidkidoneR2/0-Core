---
id: 375
date: 2026-12-02
type: fix
title: "core status and core version read Friday tables and call Friday rules on the Core path, and core status prints a constant 100 percent health, so Core reports must depend on nothing from Friday and say only what they measured"
status: in-progress
tags: [core, friday, status]
depends_on: []
format: 3
---

## Vision
core status and core version are Core reports. They read
no Friday table, call no Friday code on the Core path,
and print only what Core measured. If Friday has
something to add, it is a section printed after Core is
finished, and Friday failing, panicking or being absent
changes neither the Core text nor the exit code.

## The Problem
Re-checked 2026-12-02 on origin/main
6d937ae7a2125c6b677ae56a7bef794a723ebb9f (core 5.6.1,
nsh-test 2.2.9, novashell 6.2.5). Nothing under
zero/engine changed between 16be9ec9, where finding 31
was first re-checked, and 6d937ae7, so every line number
below holds on both. Built core with rustc 1.88.0 and
ran it on a scratch HOME with a scratch state.db. The
live state.db was not opened.

INT-368 moved the doctor path behind optional_friday and
stated the rule that Core never depends on Friday. Two
Core commands still break it.

1. core status calls Friday's reasoning directly, outside
   optional_friday: zero/engine/src/app/dispatcher.rs
   line 28 (reasoning::reason), passed on at line 29.
   Measured: in a scratch copy where reason() (defined
   at reasoning.rs line 307) panics on purpose, core
   status prints nothing and exits 101, while core
   version, which never calls reason(), is unaffected.
   By reading, not run: reason() reaches a rule that
   slices a pacman.log line by bytes (reasoning.rs
   lines 418 and 421, time[..8] and time[8..]), which
   can panic on a line with a multi-byte character and
   would end core status the same way.

2. status.rs, a Core file, reads three Friday tables and
   prints Friday lines: friday_decisions (line 58),
   friday_knowledge (line 63), friday_contradictions
   (line 75), the "Memory: N decisions recorded, N
   knowledge facts" line (lines 109 to 114), Friday's
   anomaly block (lines 117 to 133) and the contradiction
   line (lines 135 to 143). Each read is unwrap_or(0).
   Measured on a state.db with no friday table at all:
   core status exits 0 and prints "Memory: 0 decisions
   recorded, 0 knowledge facts", as if both had been
   measured. With three, five and one seeded rows it
   prints those numbers, so the dependency is real.

3. core status prints "Health 100%  Integrity 100%" from
   two constants: status.rs lines 30 and 31
   (health_str = "100%", integrity_str = "100%"), shown
   at lines 82 to 92 whatever the state. Measured: the
   same line on an empty ledger. This is not Friday, but
   it is the same function and the same kind of lie: a
   number nothing measured.

4. core version reads friday_knowledge and
   friday_patterns (dispatcher.rs lines 52 and 57) and an
   intelligence_version key (lines 34 and 38) whose
   default is the invented text v18 (Synthesis Engine);
   core --version prints a different invented number,
   "intelligence v53" (cli/parser.rs line 5). Measured on
   one binary: core version says v18, core --version says
   v53.

5. The guard INT-368 added passes on all of this.
   zero/engine/src/domains/mod.rs
   int368_only_the_composition_root_names_friday looks
   for one string, domains::friday, and exempts
   app/dispatcher.rs entirely, so line 28 is invisible
   to it. It never looks at friday_ table names. cargo
   test -p core: 405 passed on 6d937ae7, including that
   test.

When Friday is absent, core does not fail. With no
friday table, status and version exit 0 and print zeros.
The fault is the claim, not a crash, plus the one
unguarded call in item 1.

Nothing else parses core status. A search of the tree
found no script, test or tool that reads its text.

Related, not in this intent: Core domains partner,
autonomy and strategy read friday_readiness_log
(partner/mod.rs line 11, autonomy/mod.rs line 53,
strategy/mod.rs lines 31, 1605, 1963 and 2164),
synthesis reads friday_patterns and friday_brief
(synthesis/mod.rs line 69), daemon reads friday_status
(daemon/mod.rs line 62), and the doctor prints the same
invented intelligence line (doctor/mod.rs lines 538 to
546). zero-doctor still compiles a Friday probe
(probe.rs line 80, probes/internals.rs lines 72 to 88).
These are the same class and are left for later intents;
a ratchet test in G1 names them so no new file can join
them.

## The Solution
In zero/engine only. No Cargo feature, no new crate.

core status: status::run takes no Friday input. The three
friday_ queries, the observation block, the contradiction
line and the Memory line leave status.rs. Health comes
from the one table the doctor owns for it,
health_patterns (doctor/mod.rs line 399: health_pct,
timestamp), read as the latest row and shown with its age,
for example "Health 100% (doctor run 3h ago)". With no row
it prints "Health: not measured here -- run: d". The
Integrity number leaves the line, as decided: the stored
integrity value can still read 100 when its tables cannot
be made (finding 33), so status prints no Integrity
number until that fix lands. The text is
composed by a small pure function that returns a String, so
tests check it without capturing stdout. Intents, today's
deploys and commits, and the recommendation stay.

Friday's part: dispatcher Command::Status calls
status::run(ctx)? and then
optional_friday(|| friday::status_section(ctx)).
status_section is new, lives in domains/friday, and
prints the old Memory, observation and contradiction lines
only when Friday's tables are readable, and nothing when
they are not. reason() runs only there, after Core is
done, inside catch_unwind. A panic in it cannot change the
Core text or the exit code.

core version and core --version: print "core {version}",
"Project 0: {version}" (read through paths::read_version
as today) and the tagline. The intelligence line and the
"Friday: N facts, N patterns" line move into
friday::version_section inside optional_friday, printed
only when readable. cli/parser.rs long_version becomes the
plain package version, so both commands agree and no
invented number remains.

The doctor's Intelligence line and the other Core readers
of friday_ tables stay as they are in this intent and are
listed above for follow-ups.

Tests: in zero/engine, the G1 source scans in
domains/mod.rs beside the INT-368 test, then unit tests
in status.rs and the dispatcher for the composed text and
the optional_friday swallow. They never touch a live
state.db and never spawn a second core.

## Limits
- In scope: zero/engine/src/domains/status.rs,
  zero/engine/src/app/dispatcher.rs (the Status and
  Version arms), zero/engine/src/cli/parser.rs (the long
  version text), a new status_section and version_section
  in zero/engine/src/domains/friday, and tests in
  zero/engine/src/domains/mod.rs, status.rs and the
  dispatcher.

- Out of scope: the partner, autonomy, strategy,
  synthesis, genealogy and daemon readers of Friday data;
  the doctor's Intelligence line (doctor and Integrity
  batch, findings 32 to 35 and 38 to 40); zero-doctor's
  Friday probe; the Integrity percentage and finding 33;
  building core without Friday as a Cargo feature; core
  friday and core friday-arch commands; novashell and
  nsh-test; the banner (findings 15 to 17); versions
  other than the close bump under Versions.

- How deep: what core status and core version read and
  print, and where Friday is called from them. Not how
  Friday computes anything, not the doctor, not the other
  Core domains.

- Stop and ask: if a fix needs a change to the doctor, the
  integrity domain, another Core domain, Cargo.toml
  beyond the close bump, a Friday table schema, or a new
  Cargo feature; if core status would need a live
  state.db to be tested; or if the Health line cannot be
  read from health_patterns without writing to it.

- Done means: G1 through G5 below pass, the laptop
  included. A ticked gate with empty evidence does not
  complete.

## Success Criteria
- [x] G1 red first: tests in zero/engine only, no
      production change. Source scans in domains/mod.rs:
      status.rs has no non-comment line naming friday,
      Friday or observations; the Status and Version
      arms of dispatcher.rs name Friday code or a
      friday_ table only inside an optional_friday
      closure; status.rs has no "100%" literal;
      parser.rs and the Version arm carry no invented
      intelligence number. Plus a ratchet that is green
      now: no file outside domains/friday, domains/
      friday_arch and the dispatcher names a friday_
      table, except an allow-list of the known readers
      (partner, autonomy, strategy, synthesis,
      genealogy, daemon); a listed file that no longer
      names one fails the test so the list only shrinks.
      ask: the scans fail on main for the reasons in The
      Problem, the ratchet passes, and nothing else
      changes
      ruling: confirmed on int-375 30035f0c
      evidence: 30035f0c changes only zero/engine/src/domains/mod.rs, 280 added 0 removed, blob 2c466ac6, no production change; it adds the module int375_report_independence_tests with six tests that read source files and never run core or open a state.db; on the box at main 6d937ae7 plus this diff cargo test -p core int375 gave 1 passed and 5 failed: the five scans fail for the reasons in The Problem (status.rs names Friday or observations on 7 lines and holds a constant 100% on 3 lines, the Status arm names Friday outside optional_friday on 1 line, the Version arm on 3 lines, and parser.rs and the dispatcher carry an intelligence number) and the ratchet int375_friday_names_stay_inside_friday_and_the_known_readers passes; the whole crate gave 406 passed and 5 failed against 405 passed and 0 failed on main; on a scratch simulation of the fix all six passed, and five scratch mutations each failed alone for their own reason (a new friday_ name in runtime/mod.rs, a stale daemon entry, a Friday call outside optional_friday, a 100% literal in status.rs, an intelligence number in parser.rs); clippy for core 717 warnings as on main; rustfmt shows no new hunks
- [x] G2 core status: the Solution for status. status::run
      takes no Friday input; Health reads the latest
      health_patterns row with its age or says it is not
      measured; no Integrity number; the composing
      function is pure. Dispatcher Status calls
      status::run then optional_friday with the new
      friday::status_section. Unit tests: no Friday
      table gives text with no Friday words and no
      "decisions recorded", and Ok; a health row gives
      its number and age; no row gives "not measured";
      a panicking step in optional_friday does not
      propagate. The G1 status scans go green. clippy
      warnings for core not above the 717 on main and
      rustfmt shows 0 hunks on the touched files, checked
      on the box before the commit is sent.
      ask: core status depends on nothing from Friday
      and prints only what Core measured
      ruling: confirmed on int-375 69f3169a
      evidence: 69f3169a changes four files under zero/engine/src: domains/status.rs 287 added 130 removed blob 5d936459, domains/friday/sections.rs new with 188 lines blob eee841c7, domains/friday/mod.rs 2 added blob 0453c48c, app/dispatcher.rs 22 added 3 removed blob cf83584b; these blobs equal the patch tested on the box; status::run takes no Friday input, reads the latest health_patterns row with its age or prints not measured, prints no Integrity number, and the Status arm calls status::run then optional_friday with friday::status_section; on the box cargo test -p core gave 423 passed and 2 failed, the two being the version scans that stay red until G3, and the three status scans and the ratchet passed; clippy for core 715 warnings against 717 on main, rustfmt 0 hunks on the four touched files; binary runs on copies of scratch fixtures, all exit 0: no Friday tables gave Core text only with Health not measured here and no Memory line; seeded Friday tables gave the same Core text and then after the Recommendation Memory 3 decisions recorded, 5 knowledge facts and 1 active contradiction; a health row of 96 percent 3 hours old gave Health 96% (doctor run 3h ago) where main printed 100%; the laptop run is under G5
- [x] G3 core version: the Solution for version. The
      Version arm prints the core version, the Project 0
      version and the tagline; the intelligence and
      Friday lines move into friday::version_section
      inside optional_friday; cli/parser.rs long_version
      is the plain package version. Unit test: the clap
      long version equals the package version. The G1
      version scans go green. clippy and rustfmt as in
      G2.
      ask: core version and core --version agree and
      carry no invented number
      ruling: confirmed on int-375 fe3de25f
      evidence: fe3de25f changes four files under zero/engine/src: app/dispatcher.rs 4 added 29 removed blob 13b83b02, cli/parser.rs 15 added 1 removed blob 3d8a04f8, domains/friday/mod.rs 1 added 1 removed blob 022d5f43, domains/friday/sections.rs 100 added blob 7e40bd33; these blobs equal the patch tested on the box; the Version arm prints the core version, the Project 0 version and the tagline, and friday::version_section runs inside optional_friday; on the box cargo test -p core gave 429 passed and 0 failed (main 405), cargo test -p core int375 gave 7 passed and 0 failed, clippy for core 715 warnings against 717 on main, rustfmt 0 hunks on the four touched files; binary runs on copies of scratch fixtures: core version and core --version both print core 5.6.1, core version adds Project 0 1.0.0 and the tagline, a Friday facts and patterns line follows only when the Friday tables are readable, and an intelligence line prints only when both domain_state keys are stored (with both keys added to a scratch copy it printed intelligence v9 and the scratch name); the laptop run is under G5
- [x] G4 box proof: on a scratch HOME and a scratch
      state.db, never a live one. With reason() forced to
      panic in a scratch copy, core status exits 0 and
      prints the same Core text as without the panic
      (it exited 101 and printed nothing before). With
      no friday table and with seeded friday tables the
      Core part of status is identical and only the
      Friday part after it differs. cargo test -p core
      passes with the 405 of main plus the new tests. No
      commit.
      ask: Friday absent, failing or panicking changes
      nothing in the Core report
      ruling: confirmed on the box on fe3de25f, no commit
      evidence: box tree equal to fe3de25f (git tree 6d1049bf) with scratch HOME and ZERO_STATE_DIR and copies of four scratch fixtures (no Friday tables, Friday tables seeded, a health row only, both), never a live state.db; three temporary edits, each built, run and reverted and none committed: a panic at the top of reasoning::reason, a panic in stored_intelligence (the query path of version_section) and a panic in count (the query helper shared by both Friday sections); core status, core version and core --version exited 0 in every run; with reason() panicking, core status on the seeded fixtures printed the whole Core report, equal to the run without the panic minus the Friday lines, no Friday line reached stdout, and the panic message went to stderr only; on the fixtures with no Friday tables reason() is never called and stderr stayed empty; without a panic the Core part of status is identical for no Friday tables and seeded tables and only the Friday lines after it differ; with the panic in stored_intelligence or in count, core version printed the full Core text with exit 0 and the panic on stderr; core --version never touched Friday; after the revert git diff was empty, the staged diff matched the G3 patch (sha256 affe8601a6513e21) and cargo test -p core gave 429 passed and 0 failed; notes in /workspace/0-core-notes/int375/g4 on the box
- [x] G5 laptop: cargo test -p core and the shell door
      (cargo test -p novashell -p nsh-test), doors and d
      as on main, then core status, core version and
      core --version run once on the laptop and pasted.
      The Health line shows the doctor's real number or
      "not measured". No live state.db repair.
      ask: the laptop agrees
      ruling: confirmed on the laptop on fe3de25f
      evidence: Christian ran it on the laptop at fe3de25f with the tree clean and HEAD checked against origin: cargo test -p core gave 429 passed and 0 failed; cargo test -p novashell -p nsh-test gave novashell 389 passed and nsh-test 21 passed 0 failed; doors passed 4 of 4 (core 0.4s, shell 0.5s, nsh-test 23.1s, validate 0.0s); d showed HEALTHY 100 percent 27 of 27 with the ledger valid for 77 intents and the tree clean; core status printed the Core text first: Health 100% (doctor run under a minute ago), 0 intents active, Today 1 deploy(s) 0 commit(s), the Recommendation, and after it Memory 5 decisions recorded, 1293 knowledge facts; no Integrity number; core version printed core 5.6.1, Project 0 1.0.0 and the tagline, then an intelligence v53 (Ground State) line and a Friday line with 1293 facts and 19 patterns; core --version printed core 5.6.1; the intelligence line prints from domain_state values only when both keys are stored and nothing in the tree writes them, so it is a stored value and not a measurement; it is within this intent and goes to the doctor and Integrity batch as a finding (doctor/mod.rs lines 538 to 546 and this line) and is not changed here; no live state.db repair

## Job order
Jobs run on branch int-375 only. Agents never push to
main. Job I files this intent and nothing else. Then G1
(tests, no production change). Then G2 (status, one
commit). Then G3 (version, one commit). G4 is a proof
with no commit. G5 is the laptop.

## Versions
- core patch (5.6.1 to 5.6.2), decided by Christian on
  2026-12-02. The change removes claims Core could not
  back and moves Friday behind the existing optional
  step; it adds no command and no option. The registry
  row in zero/registry/tools.toml and Cargo.lock move
  with Cargo.toml (INT-287, INT-292).

- Everything else: none. nsh-test stays 2.2.9, novashell
  6.2.5 and zero-doctor 1.1.0; this intent changes none
  of them.
