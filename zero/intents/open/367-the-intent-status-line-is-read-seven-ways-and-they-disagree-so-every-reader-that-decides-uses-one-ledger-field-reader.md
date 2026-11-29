---
id: 367
date: 2026-11-28
type: future
title: "the intent status line is read seven ways and they disagree, so every reader that decides uses one ledger field reader"
status: in-progress
tags: [core, nsh, intent, ledger, foundation]
depends_on: []
format: 3
---

## Vision
An intent's status, id and title mean one thing
everywhere. zero_core::ledger already reads them from
the frontmatter (INT-310, INT-313), and `core intent
validate` uses the same rule. After this, that rule is
one public function, `zero_core::ledger::
frontmatter_value`, and the six places that read the
status line for themselves and then decide something
(list and cistart, validate, integrity, health, park,
and nsh's own ledger) call it instead. A file the
validator accepts reads the same in every one of them.
This is foundation item 4, first slice: the status
readers that decide. The display readers are named
below as follow-ups.

## The Problem
Measured 2026-11-28 on a box checkout of origin/main
bf809665 (core 5.5.2, zero-core 1.3.1, novashell 6.2.0,
nsh-test 2.2.8). Laptop state was not touched.
`cargo +1.88.0 test`: zero-core 79, core 397, novashell
335 passed.

The canonical rule is zero_core::ledger's private
`frontmatter` (zero-core ledger.rs:449): the file starts
with `---` at byte 0; the first line in the block whose
text after leading blanks starts with `key:` gives the
value, trimmed, outer quotes removed. load_from (410)
uses it. validate_issues (intent/mod.rs:807) has a copy
of the same rule. Five more readers parse the status
line their own way:
1. parse_intent (intent/mod.rs:254). It re-reads the
   file and takes the block from splitn(3, "---") even
   when the file does not start with `---` (262). It
   matches `key:` at column 0 only, the LAST line of a
   key wins, and it does not unquote id, status, date
   or type. A missing status becomes the folder name
   (324). It feeds read_open (203): `core intent list`,
   `list --json` (ledger_json.rs:73), in_progress_ids
   (166) which is the "In progress:" line of `d`
   (doctor/mod.rs:501), `cistart` (start, 1350), the
   dependency check, and Friday's planning and room.
2. frontmatter_status (integrity/mod.rs:577): the first
   line in the first twenty lines of the whole file
   whose trim starts with `status:`, compared as text to
   "status: in-progress" (1184) by the in-progress count
   check.
3. status_of (intent/finder.rs:67): the first column-0
   `status:` line anywhere, not unquoted. in_progress_
   files (78) uses it for `core intent health` (4773).
4. frontmatter_status_value (intent/mod.rs:5858): the
   block from the first `---` anywhere; used by `core
   intent park` (5894).
5. nsh's parse (novashell core_integration.rs:404):
   lines 0 to 20, bare headers with no fence, the LAST
   status line wins, `[ ]` stripped and quotes not. It
   feeds nsh's session, digest and health panel counts.

The same texts through verbatim copies of each reader
(survey.md, repro/readers.rs):
- `status: "in-progress"`: the ledger, validate and park
  read in-progress; parse_intent, finder and nsh read
  `"in-progress"`; integrity does not count it.
- `id: "904"`: the ledger reads 904; parse_intent reads
  `"904"`, so `cistart 904` finds no intent.
- an indented `  status: in-progress`: parse_intent
  falls back to `open`; finder reads nothing.
- `status:in-progress`: integrity does not count it.
- two status lines, planned then in-progress: the
  ledger reads planned; parse_intent and nsh read
  in-progress.
- a status line after line 20 of the frontmatter:
  integrity and nsh read nothing.
Every one of these files passes `core intent validate`.

End to end, debug core and nsh built from bf809665, a
scratch HOME under /tmp, ~/0-core pointing at a clean
worktree of bf809665. Nine scratch files in open/: 901
`status: "planned"`, 902 to 909 `status: "in-progress"`:
- `core intent validate`: All 86 intents valid.
- nsh `project list` (the ledger): 8 active, 36 planned.
- `core intent list --active`: Total: 0. `list --all`
  shows the status as `["in-progress"]`.
- `core integrity run`: 100%, no issues. Eight plain
  in-progress files alert (INT-360's test).
- `core intent health`: All active intents healthy.
- `core intent start 901`: refuses, "Intent is already
  "planned"", and the file is unchanged.
- `core intent park 902`: parks it, in-progress to
  planned.
So the same file is in progress for park and the
ledger, and not for list, d, health and integrity.

On the real tree, the 78 files in open/ and the record
shelves read the same in every reader (the one
difference is incidents/00-INDEX.md, an index file
that both skip). All 35 open files use the plain
`status: planned` form. So nothing on the tree is
wrong today; the divergence waits for the first quoted
or indented status.

The dependency direction is safe. zero-core depends on
nothing in the workspace; core, novashell, zero-git,
zero-daemon, zero-context and teach depend on it.
Friday lives inside core. A reader in zero-core adds
no edge.

## The Solution
G1 adds red tests first, with no code change:
- intent/mod.rs, a new `mod int367_one_reader_tests`
  at the end of the file. Nine scratch files (CASES:
  plain, quoted, quoted planned, quoted id, indented,
  no space after the colon, two status lines, status
  after line 20, a body quote), each accepted by the
  validator.
  - `int367_parse_intent_reads_what_the_ledger_reads`
    (red): for each file, parse_intent's id and status
    equal zero_core::ledger::load_from's.
  - `int367_in_flight_files_are_the_ledgers_in_progress`
    (red): finder::in_progress_files lists exactly the
    files the ledger calls in-progress (901, 902, 905,
    906, 908).
- integrity/mod.rs tests module, before
  int360_inprogress_count_alerts_on_eight_real, using
  int360_run:
  - `int367_inprogress_count_reads_a_quoted_status`
    (red): eight `status: "in-progress"` files give one
    issue starting "8 intents marked in-progress".
  - `int367_inprogress_count_ignores_a_quoted_planned`
    (guard, passes today): eight `status: "planned"`
    files that quote in-progress in the body give none.
- novashell core_integration.rs, at the end of mod
  tests: `int367_nsh_reads_the_status_the_ledger_reads`
  (red): parse's status equals the ledger's for eight of
  the same shapes.
Each red test fails on its assert_eq, none errors.

G2 is the one reader and the moves, one commit:
- zero-core ledger.rs: `pub fn frontmatter_value(content:
  &str, key: &str) -> Option<String>`, the body of the
  private frontmatter's field closure, unchanged, with
  None for no frontmatter or no such line. frontmatter
  calls it. Test `int367_frontmatter_value_is_the_
  ledger_field`.
- parse_intent reads every field through it (lists
  split as before, missing status still the folder,
  missing id or title still None). The `_stripped` and
  splitn lines go.
- validate_issues' field closure calls it and keeps its
  empty-is-missing filter. Behaviour identical.
- integrity: frontmatter_status is removed; the count
  check compares frontmatter_value(.., "status") with
  in-progress. The existing test
  status_is_the_frontmatter_line_not_a_mention keeps its
  name and its two inputs and asserts the ledger form
  (Some("planned"), None). This is the one existing test
  that changes, on purpose.
- finder: status_of is removed; in_progress_files uses
  frontmatter_value.
- park: frontmatter_status_value is removed; park uses
  frontmatter_value.
- nsh parse: status and depends_on through
  frontmatter_value; per-entry quote stripping of
  depends_on is kept.
- `int367_no_frontmatter_at_byte_0_is_no_status` in
  intent/mod.rs: a blank line before the fence and a
  file with no fence give no status anywhere and are not
  in flight; a fenced file with a body status and none
  in the frontmatter keeps the folder fallback.
G1's red tests turn green.

G3 is the box proof, with no repo commit:
- The end-to-end run above with the prototype: list
  --active shows 902 to 909, integrity alerts (82%, one
  issue), health lists the eight, `start 901` starts it,
  park is unchanged.
- The real tree, 18 read-only commands (validate; list
  plain, --all, --planned, --active, --complete,
  --cancelled, --json; health; blocked; graph; stats;
  gates --unmet and --none; deps 297; integrity run;
  nsh `project list` and `intents`): 1433 lines, byte
  identical between bf809665 and the prototype.
- readers-tree: every reader agrees with the ledger on
  the 78 real files.

G4 is the laptop proof.

A box prototype: G1 adds 170 test lines in three files.
G2 adds 158 lines and removes 159 in five files, tests
included: zero-core ledger.rs +52 -18 (most of it the
new test), intent/mod.rs +77 -85, integrity/mod.rs
+15 -16, finder.rs +5 -11, core_integration.rs +9 -29.
`cargo +1.88.0 test`: zero-core 79 to 80, core 397 to
402 (G1: 398 passed, 3 failed), novashell 335 to 336
(G1: 335 passed, 1 failed). Build has no warning at G1
and G2; zero-git, zero-daemon, zero-deadwood,
zero-context and teach still build. rustfmt reports
nothing on the changed lines.

## Limits
- In scope: zero_core::ledger::frontmatter_value and
  its test; parse_intent, validate_issues' field closure,
  integrity's count check and the removal of
  frontmatter_status, finder's status_of, park's
  frontmatter_status_value, nsh's parse; the one changed
  integrity test; seven int367_ tests; a zero-core minor
  bump, a core patch bump and a novashell patch bump at
  close.
- Out of scope: each named plainly, as follow-ups:
  - The display and scoring readers that scan the whole
    file for `title:`, `status:`, `id:`, `tags:` and the
    rest: strategy (834, 2289, 2316), genealogy (24),
    narrative (255, 265), partner (359), audit (622),
    intent story, predict_completion, auto_link, health
    title, frontmatter_title (4500), predict's
    read_intent_meta (543), zero-context (427), nsh
    intent_tui front_field (611). Follow-up intent: they
    read IntentFile fields or frontmatter_value.
  - Body `contains` tests: teach (206, `status:
    complete`), journal (249) and self_transform (216)
    (`type: in-progress`), strategy score_intents (2278,
    `status: deferred` drops a planned intent). Each is a
    behaviour question; follow-up intent.
  - Frontmatter block finders with no byte-0 check:
    is_index_frontmatter (213), gates' evidence_is_
    required (214), show's body (547), ledger_json (265),
    format_version's block, and set_frontmatter_status
    (the writer). Follow-up: one block function.
  - List fields (depends_on, tags, blocks, relates) have
    no shared splitter; core keeps quotes in entries and
    nsh strips them. Follow-up.
  - parse_intent's missing status becoming the folder
    name; a `---` inside a frontmatter value ending the
    block in every reader. Named in notes, not changed.
- How deep: four gates, an evening. One new public
  function in zero-core; three private readers removed;
  no new crate, dependency or file.
- Stop and ask: any existing test other than
  status_is_the_frontmatter_line_not_a_mention fails or
  needs a change; any of the 18 real-tree commands
  prints a different byte; a reader outside In scope
  seems to need a change; a design question about what
  a status is (quotes, duplicate keys, a missing fence)
  comes up that this text does not answer.
- Done means: G1 to G4 ticked with evidence.
- Must not change: the ledger's field rule itself, the
  validator's rules and messages, closed.tsv and
  historical-ids.tsv readers, set_frontmatter_status,
  the integrity threshold, weight and message, live
  state.db, any file outside the repo, and any secret or
  confidential value.

What changes for the user, plainly: nothing on today's
tree. A file with a quoted, indented, unspaced or late
status line now reads the same in list, d, cistart,
health, integrity, park and nsh as it does in validate.
A file with two status lines reads the first one
everywhere. A file whose frontmatter does not start at
byte 0 (validate already reports it as malformed) has
no status anywhere; parse_intent no longer reads it and
nsh no longer reads bare headers with no fence.

## Success Criteria
- [x] G1 red first: two int367_ tests in mod
      int367_one_reader_tests at the end of
      intent/mod.rs, two in the integrity tests module,
      one at the end of novashell core_integration.rs
      tests. Four fail on their assert (none errors), the
      quoted-planned guard passes, every existing test
      stays green (core 398 passed 3 failed, novashell
      335 passed 1 failed, zero-core 79).
      ask: today five readers disagree with the ledger on files validate accepts, and tests say so
      ruling: confirmed on int-367 2f63f4ea
      evidence: 2f63f4ea -- int367_ tests in intent mod.rs, integrity tests and novashell core_integration.rs, same lines as the box prototype; four fail on their assert, none errors, the quoted-planned guard passes; core 398 passed 3 failed, novashell 335 passed 1 failed, zero-core 79
- [x] G2 the one reader: zero_core::ledger::
      frontmatter_value and its test; parse_intent,
      validate, integrity, finder, park and nsh's parse
      call it; three private readers removed; the one
      named integrity test rewritten; the
      no-frontmatter test. zero-core 80, core 402,
      novashell 336 passed, no build warning.
      ask: every reader that decides on the status uses one function, and the red tests are green
      ruling: confirmed on int-367 af62df96
      evidence: af62df96 -- zero_core::ledger::frontmatter_value with its test; parse_intent, validate, integrity, finder, park and nsh parse call it; three private readers removed; one integrity test rewritten; same lines as the box prototype; zero-core 80, core 402, novashell 336, no build warning
- [x] G3 box proof: the scratch run turns list
      --active 0 to 8, integrity 100% to one alert,
      health none to eight, `start 901` refuses to
      starts; the 18 real-tree commands are byte
      identical; every reader agrees with the ledger on
      the 78 real files.
      ask: the quoted status reads the same everywhere and nothing on the real tree moved
      ruling: confirmed on box and cursor run
      evidence: scratch tree with quoted status files: list --active 0 to 8, integrity 100 pct to 82 pct with 1 alert, health lists 8, start 901 starts, park unchanged; 18 real-tree commands print 1433 identical lines on main and int-367
- [x] G4 laptop: `cargo test -p zero-core int367_`,
      `-p core int367_` and `-p novashell int367_` pass
      (1, 5 and 1 tests); `core intent validate` and
      `core intent list` print what they printed before
      on the laptop tree; d is green.
      ask: the laptop agrees, and validate, list and d are unchanged
      ruling: confirmed on laptop
      evidence: int367_ 1, 5 and 1 passed; core 402 of 402, novashell 336 of 336; validate and list --all byte identical between installed and built core; tree clean; doors 4 of 4 with nsh-test 150.2s; merge, 3 seals intact, d 96 pct with only the cistart status line uncommitted, Integrity 100 pct

## Job order
Jobs run on branch int-367 only. Agents never push to
main. Job I files the intent and G1 (same job). Then G2
(zero-core, core and novashell in one commit). G3 is a
proof with no commit. G4 is the laptop. The seal is the
first 16 hex of sha256 of int367-plan.txt:
b13a6e5ad9bfe69a.

## Versions
- zero-core minor (a new public function; 1.3.1 to
  1.4.0, as INT-328 took it to 1.3.0 for read_closed)
- core patch (readers fixed, no new command; 5.5.2 to
  5.5.3)
- novashell patch (nsh's parse fixed; 6.2.0 to 6.2.1)
