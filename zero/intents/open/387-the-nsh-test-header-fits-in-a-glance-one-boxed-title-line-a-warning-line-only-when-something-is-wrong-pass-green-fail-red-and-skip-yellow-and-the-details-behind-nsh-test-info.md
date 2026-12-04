---
id: 387
date: 2026-12-03
type: feature
title: "the nsh-test header fits in a glance: one boxed title line, a warning line only when something is wrong, pass green, fail red and skip yellow, and the details behind nsh-test --info"
status: in-progress
tags: [nsh-test, tests, output, colour]
depends_on: []
format: 3
---

## Vision
A person who runs nsh-test sees in one glance which suite ran,
against which shell, and whether it passed. Green means pass,
red means fail, yellow means skipped or worth a look. Nothing
on the screen is there unless it helps that glance; the full
detail is one flag away.

## The Problem
Re-checked 2026-12-03 on origin/main
0d931d94adfd75e01ec5c848c84dc55c6b8da727 (nsh-test 2.3.1,
novashell 6.2.7). Christian ran nsh-test on the laptop after
INT-384 and said the header is too much information for a
title, and that pass should be green and fail red.

1. The header INT-385 added prints eight lines before the
   first case: the title, the case and category count with
   workers, shell, source, home, ledger, cache and results.
   main.rs then prints a workers line again in run_cases, and
   when the shell tested is not the last cargo build it adds
   a four-line block. Paths that are right on every normal
   run are printed on every run.
2. Status tokens are plain [pass], [FAIL] and [skip]. The
   footer is plain text ("Results: N / M passed", "S skipped",
   "N cases in T s"). No colour anywhere, though d and doors
   on the same laptop use it.
3. The same facts that matter are worth keeping: a source
   version MISMATCH, a shell that is not the last build, a
   scratch HOME, and a partial run that stores nothing. They
   are lost in the eight lines today.
4. Nothing parses this text. .githooks/lib/nsh-test-gate.sh,
   zero/scripts/doors and zero-gate read the exit code or
   their own output, so the header and footer may change.

## The Solution
1. Header (banner.rs render_header). One bold boxed line:
   the box corner, the test tube, "nsh-test <version>",
   "NovaShell <version>" and "<n> cases", plus "STRICT" when
   strict. Then one warning line per problem, only when it is
   true: source MISMATCH (red), shell is not the last cargo
   build, scratch HOME, partial run (yellow). Then the bottom
   edge. A clean full run is two lines.
2. Cases. Every case line stays, with [pass] green, [fail] red
   and [skip] yellow. The repeated workers line is removed.
3. Footer (render_footer). A heavy rule, then one line
   "Passed: N" green, "Skipped: S" yellow and "Failed: F" red
   with the d emoji, then "<n> cases in <t> s". Skip groups in
   yellow, the STRICT notice in red. The last line is "All
   tests passed" in green or "<n> tests failed" in red. The
   exit code does not change.
4. nsh-test --info prints the old detail block (render_info,
   the INT-385 lines) and exits 0 without running a case. When
   the shell path and its build identity are the same string
   the shell line prints it once. --help names --info and the
   colour rule.
5. Colour rule (colour_wanted, pure): on for a terminal; off
   for a pipe or file, under NO_COLOR, and for TERM=dumb;
   CLICOLOR_FORCE set and not 0 forces it on. With colour off
   no escape byte is printed.
6. The Rust source stays ASCII: the box characters and emoji
   are written as \u escapes. CHANGELOG.md gets one entry.

## Limits
- In scope: zero/shell/nsh-test/src/banner.rs,
  zero/shell/nsh-test/src/main.rs and
  zero/shell/nsh-test/CHANGELOG.md.

- Out of scope: any case, any test result or exit code, the
  case count, the order of cases, novashell, core, zero-core,
  zero-gate, nsh-test-gate.sh, doors, d, the category count
  that --info prints (a full run shows 8 of the 10 declared
  categories; logged for the banner findings), a config file
  for colours, themes, and versions other than the close bump
  under Versions.

- How deep: output only. No change to how a case runs, what it
  judges or what is stored.

- Stop and ask: if a test fails on the branch that passes on
  main in the same environment, if a script or gate is found
  that parses the old header or footer text, if colour escapes
  reach a pipe, or if a change outside the in-scope list is
  needed.

- Done means: G1, G10 and G11 below pass, the laptop included.
  A ticked gate with empty evidence does not complete.

## Success Criteria
- [x] G1 header, footer, --info and colour (J1). The int387
      unit tests pass (clean title is two lines; STRICT
      suffix; one line per problem; token colours; footer
      green and red; no escape byte with colour off; the
      colour rule); the int385 tests pass against render_info;
      nsh-test unit tests pass except what fails identically
      on main; fmt clean; clippy count not above main; the
      added lines are ASCII; only the three in-scope files
      change.
      ruling: confirmed on int-387 f1358717
      evidence: J1 f1358717 on the Cursor cloud VM: 7 int387 header tests pass, int385 tests pass on render_info, fmt clean, clippy 228 on both trees, added lines ASCII, three files only; laptop 55 of 55 nsh-test unit tests pass.
      ask: the header fits in a glance and colour never reaches
      a pipe

- [x] G10 box proof, no commit. A real run through a pty shows
      the boxed title, coloured tokens and coloured footer; the
      same run piped has no escape byte; NO_COLOR and TERM=dumb
      turn colour off; CLICOLOR_FORCE=1 turns it on in a pipe;
      --info prints the detail block and runs no case; exit
      codes match main for a passing run and an unknown
      category.
      ruling: confirmed on the box on f1358717, no commit
      evidence: Box proof on the Cursor cloud VM, no commit: boxed title, green tokens and green footer through a pty; no escape byte piped, under NO_COLOR or TERM=dumb; CLICOLOR_FORCE=1 colours a pipe; --info runs no case; exit codes 0 and 2 match main.
      ask: nothing but the look changed

- [x] G11 laptop: plain cargo build and test of nsh-test, a
      category run and a full run on Christian's terminal with
      colour, nsh-test --info, and a piped run with no colour.
      Never cargo +toolchain.
      ruling: confirmed on the laptop on f1358717
      evidence: Laptop plain cargo 1.99.1: 55 unit tests pass; tilde run boxed and green; --info prints the details; piped run has no escape byte; full run 326 passed, 0 skipped, 0 failed in 23 s; d 96 percent, only warning network offline.
      ask: Christian sees it and agrees

## Job order
Job I files this intent on branch int-387 (hyphen), one
commit, no other file. J1 is G1. J10 is G10 on a box, no
commit. G11 is the laptop. Agents push branch int-387 only.
Eric reviews. Christian merges, seals, ships and runs d.

## Versions
Do not bump any crate on the branch. The close bump, to be
confirmed by Christian at close (running Block 0 approves this
plan), is:
- nsh-test minor 2.3.1 to 2.4.0 (a new flag, --info, and new
  output; a shipped tool)
Unchanged: core 5.9.1, zero-core 1.6.0, novashell 6.2.7 (no
novashell source changes, so cicomplete is given no nsh
decision), zero-gate 0.3.0 and every other crate. The close
command is cicomplete 387 --bump nsh-test=minor, with the
matching registry, README and Cargo.lock rows (INT-287,
INT-292).
