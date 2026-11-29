---
id: 368
date: 2026-11-28
type: future
title: "core calls friday from five domains and friday moves the health, so friday follows core and never decides"
status: in-progress
tags: [core, doctor, friday, architecture, foundation]
depends_on: []
format: 3
---

## Vision
Core never depends on Friday. Remove Friday and Core
still runs, prints the same report, and gives the same
health and exit code. Friday stays: everything she
prints today she still prints, after Core has finished,
from the one place allowed to join the two layers, the
dispatcher (app/dispatcher.rs, the composition root
INT-223 calls legitimate). This is foundation item 5,
and the first slice of INT-223: the arrows from the five
Core domains INT-223 named are reversed. INT-223 stays
open for the rest (the event bus provenance, a build
with Friday removed, the deadwood check).

## The Problem
Measured 2026-11-28 on a box checkout of origin/main
9d08fc3c (core 5.5.3, zero-core 1.4.0, zero-doctor
1.0.0, novashell 6.2.1). Laptop state was not touched.
`cargo +1.88.0 test`: core 402, novashell 336,
zero-core 80, zero-doctor 96 (on the box one of those,
run.rs:149, fails because it reads
/home/christian/0-core; it passes on the laptop).

Friday is not a separate crate or process. It is two
modules in the core crate, domains/friday and
domains/friday_arch. Core's Cargo dependencies
(zero-core, zero-doctor) touch no Friday crate, and Core
spawns no Friday binary on d, cistart or cicomplete. The
coupling is calls from Core domains into Friday, and a
Friday check inside the health score. A source scan
finds 23 lines in five files (survey.md):
1. doctor/mod.rs: record_probe_facts before scoring
   (297); the voice, milestone, journal, room line and
   cooldown block (589-675); usefulness (676-717); the
   brief (718-740); two event emits (270, 316).
2. intent/mod.rs: event emits in start (1360) and
   complete (3458); speak_on_complete (3564).
3. snapshot/mod.rs:499 and deploy/mod.rs:173: event
   emits. deploy/mod.rs:186: speak_on_error.
4. status.rs: friday::planning::active_intents (32) and
   friday::reasoning::reason (63).
The event emits write Core's own `events` table; the
writer only lives under friday/ (INT-251).

The Friday check (registry/doctor/checks.toml 283-290,
tier user, pass or warn) is scored, so Friday's state
moves the health. Same machine and tree, scratch HOME
and scratch state.db per case (repro/d-matrix.sh):
- no Friday tables: Friday unknown, Health 41%. That
  same `d` then creates 17 friday_* tables and 37 facts.
- run again: "warming up -- 0 patterns", Health 38%.
- 12 patterns and a fresh fact: pass, Health 44%.
- 3 patterns: 38%. Last fact 10 days old: 38%. Junk
  friday_patterns and friday_knowledge schemas: 38%.
The exit code is 0 in every case and nothing hangs:
every Friday call's error is ignored and none spawns a
process. A state.db write-locked by another process
stops core at startup after 5 s (exit 1), the same for
every command, so it is not a Friday failure. On the
laptop the Friday check is the 96% "27/28" of a warming
or stalled Friday.

cistart and cicomplete succeed with no Friday tables and
with a junk `events` table; the event is silently lost.
cicomplete's Friday line prints only when Friday's
planning tables exist (it needs friday_state); on a fresh
database it is silently absent.

## The Solution
G1 adds red tests first, with no code change:
- domains/mod.rs, `mod int368_layering_tests`:
  `int368_only_the_composition_root_names_friday`
  (red): no file under engine/src outside
  domains/friday, domains/friday_arch and
  app/dispatcher.rs names `domains::friday` on a
  non-comment line. Today it lists the 23 lines.
- zero-doctor registry.rs tests:
  `int368_friday_is_not_a_doctor_check` (red): no check
  in the real checks.toml has id or probe friday.
Each fails on its assert_eq, none errors.

G2 reverses the arrows, one commit:
- events/bus.rs (new): `emit`, moved verbatim from
  friday/events.rs; events/mod.rs re-exports it;
  friday/events.rs keeps the name with `pub use`. The
  six Core emits call crate::domains::events::emit.
- doctor::run returns the checks (Vec<CheckResult>)
  instead of (). record_probe_facts and the three
  Friday blocks leave it, moved verbatim into
  friday/after_doctor.rs `after_doctor(ctx, checks)`,
  which first prints zero-doctor's friday probe message
  when it warns ("Friday: warming up -- ..." or
  "learning stalled -- ..."), read before the probe
  facts, as the check did.
- checks.toml: the friday check is removed (28 checks
  to 27). zero-doctor's probe and its tests stay.
  registry.rs: 28 to 27 and judging 26 to 25.
- complete_intent returns Ok(Some(title)) when it
  completed and Ok(None) when already complete;
  speak_on_complete leaves it.
- deploy::record no longer calls speak_on_error.
- status::run takes Friday's observations as an
  argument and lists in-progress intents with
  intent::in_progress_ids, sorted (the reader d's "In
  progress" line uses).
- dispatcher: `optional_friday(step)` runs a Friday
  step inside catch_unwind. doctor run calls
  after_doctor after doctor::run returns Ok; complete
  calls speak_on_complete on Some(title); deploy record
  calls speak_on_error after Ok when outcome is not
  success; status reads reason() and passes it in.
G1's red tests turn green. Nothing else changes.

G3 is the box proof, with no repo commit:
- d-matrix: Health is 41% in all six Friday states
  (main: 41, 38, 44, 38, 38, 38); Friday's lines print
  as before, plus the warm-up or stall line in Friday's
  section; exit 0 throughout.
- d-diff, same seeded db, main against the prototype:
  only the check count (28 to 27), the Friday row, the
  Unknown/Passed counts, Health 44% to 41% and the fact
  count (one probe fact fewer) differ; every other line
  is byte identical, the Friday lines included.
- complete-line: cicomplete prints the same Friday line
  on both; a second cicomplete says already complete.

G4 is the laptop proof.

A box prototype: G1 adds 66 test lines in two files. G2
changes 13 files, +331 -255; about 210 of those lines
are verbatim moves (the doctor block to after_doctor.rs,
emit to bus.rs). `cargo +1.88.0 test`: core 402 to 403
(G1: 402 passed, 1 failed), zero-doctor 96 to 97 (G1: 96
passed, 1 failed, laptop count), novashell 336 and
zero-core 80 unchanged. No build warning; rustfmt clean
on the changed lines.

## Limits
- In scope: the five Core files, doctor::run's return,
  complete_intent's return, status::run's argument,
  events/bus.rs, friday/after_doctor.rs, the dispatcher
  arms for doctor run, intent complete, deploy record
  and status, the friday check in checks.toml, two
  int368_ tests and the two registry counts; a core
  bump at close.
- Out of scope: each named plainly, as follow-ups:
  - nsh's "Friday: switching to performance for
    compilation" (novashell main.rs:2262): not Friday,
    prints even when powerprofilesctl is missing,
    restores only at the next input line. On the
    findings list for a later nsh intent; not here.
  - nsh friday_daemon_event (main.rs:4682): only on
    NSH_SPINE=0; a silent daemon costs ~0.7 s a command.
  - zero-doctor's friday probe living in a Core crate;
    moving it into Friday is a zero-doctor major change.
  - A build with Friday removed (a cargo feature) and a
    deadwood check: INT-223.
  - d's exit code (always 0, and nsh's `d` drops it).
  - Friday's writes during d (tables, journal, voice)
    stay Friday's; whether d should let Friday write at
    all is a Friday question.
- How deep: four gates, an evening. Moves and two
  changed return types; one new file each side; no new
  crate, dependency or command.
- Stop and ask: an existing test other than the two
  registry counts fails; a Core line in d-diff changes
  beyond the Friday check; a Friday line stops printing;
  the fix seems to need zero-doctor code or nsh.
- Done means: G1 to G4 ticked with evidence.
- Must not change: Friday's wording, the order of d's
  lines (no heading is added above Friday's lines), health_percent, the cache writer, the event
  payloads, cistart/cicomplete behaviour, live state.db,
  any file outside the repo, any secret.

What changes for the user, plainly: d shows 27/27
checks, not 28/28; the Friday row leaves the Internals
box; health no longer drops when Friday is warming up or
stalled, and Friday says so on her own line at the
bottom instead. Friday's lines stay at the bottom
exactly as they look today, with no new heading.
Everything else prints as before. Christian approved
these choices on 2026-11-28.

## Success Criteria
- [x] G1 red first: int368_only_the_composition_root_
      names_friday in domains/mod.rs and int368_friday_
      is_not_a_doctor_check in zero-doctor registry.rs
      fail on their assert (none errors); every existing
      test stays green (core 402 passed 1 failed,
      zero-doctor 96 passed 1 failed, novashell 336,
      zero-core 80).
      ask: today Core calls Friday from five files and Friday is a scored check, and tests say so
      ruling: confirmed on int-368 597d2192
      evidence: 597d2192 -- int368_only_the_composition_root_names_friday in domains/mod.rs lists 23 lines in 5 files and int368_friday_is_not_a_doctor_check in zero-doctor registry.rs; both fail on their assert, none errors; same 66 lines as the box prototype; core 402 passed 1 failed, zero-doctor one more fail than base, novashell 336, zero-core 80
- [x] G2 the arrows reversed: emit in events/bus.rs;
      doctor's Friday code in friday/after_doctor.rs
      called by the dispatcher; the friday check
      removed; complete, deploy and status hand off
      through the dispatcher. core 403, zero-doctor 97,
      novashell 336, zero-core 80 passed, no build
      warning.
      ask: no Core domain names Friday, Friday is not scored, and the red tests are green
      ruling: confirmed on int-368 20963eec
      evidence: 20963eec -- events::emit in events/bus.rs; doctor Friday code in friday/after_doctor.rs called by the dispatcher; friday check removed from checks.toml; complete, deploy and status hand off through the dispatcher; same 586 lines as the box prototype; core 403, novashell 336, zero-core 80, zero-doctor 97 on laptop, no build warning
- [x] G3 box proof: d-matrix Health 41% in all six
      Friday states (main 41/38/44/38/38/38); d-diff
      differs only in the Friday check, its counts and
      one probe fact; the cicomplete Friday line is
      identical.
      ask: Friday's state no longer moves the health and Friday still says everything she said
      ruling: confirmed on box and cursor run
      evidence: branch Health 41 pct in all six Friday states, main 41/38/44/38/38/38; no Friday row, stall and warming-up lines print at the bottom; cicomplete Friday line identical; write-locked db exits 1 on both builds
- [x] G4 laptop: `cargo test -p core int368_` and
      `-p zero-doctor int368_` pass (1 and 1 test);
      core 403 of 403, zero-doctor 97 of 97; d shows
      27/27 and the same Friday lines as before; cistart
      and cicomplete of a scratch-free run unchanged.
      ask: the laptop agrees, d is green at 27 checks and Friday still speaks
      ruling: confirmed on laptop
      evidence: int368_ 1 and 1 passed; core 403 of 403, zero-doctor 97 of 97, novashell 336 of 336; d 100 pct 27 of 27 with the same Friday lines; tree clean; doors 4 of 4 with nsh-test 147.4s; merge, 3 seals intact, cistart 368 normal, d 96 pct with only the status line uncommitted; cicomplete checked at close

## Job order
Jobs run on branch int-368 only. Agents never push to
main. Job I files the intent and G1 (same job). Then G2
(one commit). G3 is a proof with no commit. G4 is the
laptop.

## Versions
- core minor (5.5.3 to 5.6.0): d's check set changes
  (28 checks to 27) and Friday no longer moves the
  health; no new command. Approved by Christian
  2026-11-28.
- zero-doctor: none (tests only).
