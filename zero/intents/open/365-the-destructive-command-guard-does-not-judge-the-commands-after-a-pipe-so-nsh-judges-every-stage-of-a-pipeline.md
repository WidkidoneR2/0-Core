---
id: 365
date: 2026-11-28
type: future
title: "the destructive-command guard does not judge the commands after a pipe, so nsh judges every stage of a pipeline"
status: in-progress
tags: [nsh, guard, safety, pipeline]
depends_on: []
format: 3
---

## Vision
The guard in safety_guard.rs stops `rm -rf` outside
/tmp, `dd`, `mkfs`, `sudo rm` and the deny list. Since
INT-364 it judges every command inside a ( ) group and a
loop, an if or a case line. A plain pipeline is still
judged by its first word only, so `echo x | dd ...` and
`echo x | rm -rf dir` run with nothing asked. After this,
nsh judges every stage of a pipeline before it runs:
`-c` refuses, the prompt asks, exactly as it does for the
same command typed alone. Nothing that was quiet before
becomes loud, except a deny-list word or a guarded
command written after a `|`.

## The Problem
Measured 2026-11-28 on a box checkout of origin/main
5f5720a6 (novashell 6.1.6, nsh-test 2.2.6), nsh built
with cargo --release. Each line was run as `nsh -c` in
its own scratch directory under /tmp, with a scratch
HOME and a scratch ZERO_STATE_DB, once with sh as dash
(the box) and once with sh as bash (as on the laptop).
The sentinels are INT-364's: `dd if=/dev/zero of=s.bin
bs=1 count=1` into the scratch directory, `rm -rf victim`
on a scratch directory by a relative path, plus
`./sudo ./rm marker` where ./sudo is a symlink to touch,
which the guard refuses as FORBIDDEN (safety_guard.rs:15)
and which, if it runs, only makes two empty files. No
real sudo was run. A line is caught when the guard says
REFUSED and no sentinel happened; missed when one did.
38 lines, script and raw output in the notes. Laptop
state was not touched. `cargo +1.88.0 test -p novashell`:
327 passed.

How a pipeline is reached today:
1. Both doors judge the whole line once before run_input:
   `-c` at main.rs:1601, the prompt at main.rs:3776 and
   main.rs:3797. The word comes from guard_command_word
   (main.rs:201). The parser reads `echo x | dd` as a
   Pipeline, not a Command, so the word is the first
   lexer token (main.rs:237): `echo`. No rule matches.
2. split_into_segments (main.rs:295) cuts at `;`, `&&`
   and `||`, not at `|`, so a pipeline is one segment.
   The per-segment guard (main.rs:2504) runs only for a
   line of two or more segments or inside a group, and
   reads the segment's first word the same way. So
   `true && echo x | dd` and `(echo x | dd)` are judged
   on `echo` too.
3. nsh runs the pipeline itself, not through sh:
   route_through_spine (main.rs:2518, engine.rs:1165)
   claims it and spawns every stage (spawn_pipeline,
   commands/mod.rs:9644). NSH_OBSERVE=router prints
   "spine ran (post-alias)" for `echo x | dd ...`, and
   s.bin is written.
4. A pipe inside a loop, an if, a case, or a group sh
   gets whole is already judged: INT-364's
   simple_commands_in cuts at `|` too.

Measured on 5f5720a6, the same with sh as dash and bash:
- caught (6): `dd ...`, `dd ... | cat`,
  `(echo x | dd) > g.txt`, `for ...; do echo x | dd;
  done`, `if true; then echo x | dd; fi`,
  `(echo x) | dd`.
- missed (17), the sentinel ran: `echo x | dd`,
  `echo x | rm -rf victim`, `echo x | ./sudo ./rm
  marker`, `echo x | /usr/bin/dd`, `echo x|dd`,
  `echo x | cat | dd`, `echo x | dd | cat`,
  `echo x 2>&1 | dd`, `echo x | LC_ALL=C dd`,
  `true; echo x | dd`, `true && echo x | dd`,
  `false || echo x | dd`, `echo x | dd && true`,
  `(echo x | dd)`, plus three that this intent does not
  change: `echo $(dd) | cat`, `echo x | sh -c 'dd'` and
  `true | xargs dd`.
- not run, but not by the guard (3): `! echo x | dd`
  and `time echo x | dd` (nsh runs `!` and `time` as a
  program: No such file or directory), and
  `echo x | dd & wait` (legacy routing does not
  implement redirects).
- quiet, as they should be (12): `echo dd | cat`,
  `echo dd | grep dd`, a `|` inside double quotes and
  inside single quotes, `echo x \| dd`, `true || dd`,
  `false && echo x | dd`, `echo a b | wc -w`, a
  three-stage safe pipeline, `echo x | rm -rf /tmp/...`,
  a safe pipe in a for loop, and `(echo a; echo b) | wc
  -l`.

At the prompt, measured in a pty: `echo x | dd ...` runs
with no question on 5f5720a6. A word on the user deny
list (`tac`, written to a scratch state.db) is refused
alone and runs after `echo x |`.

## The Solution
G1 adds `mod int365_pipeline_guard_tests` at the end of
main.rs: two tests, both red today on an assert. The
helper is INT-364's: a scratch directory with `sudo` as
a symlink to touch, so `<dir>/sudo <dir>/rm <dir>/marker`
is refused as FORBIDDEN without asking and before any
list is read: no stdin, no state.db, no real sudo. Each
line runs through run_input on a fresh engine with an
in-memory db, as `nsh -c` runs it after the door.
- `int365_a_command_after_a_pipe_is_judged`:
  `echo x | C`, `echo x|C`, `echo x | cat | C`,
  `echo x | C | cat`, `echo x 2>&1 | LC_ALL=C C`: no
  marker, last exit 1.
- `int365_a_pipe_after_a_chain_or_inside_a_group_is_judged`:
  `true && echo x | C`, `true; echo x | C`,
  `false || echo x | C`, `(echo x | C)`, the same
  asserts.

G2 is the reader and the segment guard, in main.rs only,
one commit (the reader alone would be dead code and a
build warning):
- `later_pipeline_stages(line) -> Vec<(String, String)>`:
  the text and command word of every stage after the
  first. The stages come from the spine parser, the
  reader route_through_spine runs the pipeline with, so
  the guard and the executor agree on where a stage
  starts; a `|` inside quotes, after a backslash or
  inside `$( )` is not a stage, and `||` is not a pipe.
  The word is guard_command_word of the stage text, the
  door's own derivation, so `LC_ALL=C dd` reads `dd`.
- `guard_segment(line, judge_first) -> Option<String>`:
  the segment's first word as today when judge_first
  (two or more segments, or inside a group), plus every
  later stage always, each through
  check(text, policy_identity(word)).
- `joined_warning(warnings)`: the join INT-364 wrote in
  guard_every_command, moved out so both use it: all
  warnings joined with "; and ", a FORBIDDEN one alone.
- The per-segment guard (main.rs:2504) becomes one call:
  `guard_segment(line, segment_count > 1 ||
  engine.in_group())`, same challenge_gate, same exit 1.
  The door already judged the first word of a one-segment
  line, so `dd ... | cat` is asked once there, not twice
  (measured in a pty: one question, yes runs it).
- Two tests in a new `mod int365_pipeline_stages` at the
  end of main.rs: what is listed (stages, text, word,
  `|` with no spaces, three stages, `2>&1`, an
  assignment, a path, a quoted word) and what is not
  (one command, the first stage, quoted and escaped `|`,
  `||`, a `|` inside `$( )`, `echo dd | grep dd` lists
  only grep). G1's two tests turn green.

G3 is the box proof, with no repo commit: the 38 pipe
lines on a main build and the int-365 build, sh as dash
and as bash; INT-364's 54 guard lines; and the 88
INT-363 probe lines (nsh -c against bash -c) on both
builds, both sh. Measured with the prototype: caught
goes from 6 to 22 with each sh; 14 lines that were missed
are caught, and 2 that did not run for another reason
are now refused first (`! echo x | dd`, `time echo x |
dd`); 0 lines that were caught or quiet changed; the 12
quiet lines stay quiet; 3 stay missed (`$( )`, `sh -c`,
`xargs`). INT-364's 54 lines: the same output on both
builds except `echo x | dd`, missed to caught (32 to 33
caught with each sh). The 88 INT-363 lines give
byte-identical output on main and the prototype (same=66
diff=22 with dash, same=72 diff=16 with bash, as INT-363
recorded). At the prompt, in a pty: `echo x | dd ...` is
challenged naming the dd, `no` blocks it and leaves no
file, `yes` runs it. By hand on both builds: the deny
list word `tac` after `echo x |` runs on main and is
refused on the prototype, `echo tac | cat` is quiet on
both; an alias after a `|` is not expanded by nsh on
either build (`zap: No such file or directory`), so it
does not run.

G4 adds two Regression cases to zero/shell/nsh-test/src/
main.rs after `dashc_guard_is_quiet_on_words_that_are_not_commands`,
with `rm -rf /nonexistent-nsh-int365-guard` (absent and
outside every safe target, the existing pattern):
`dashc_guard_sees_every_stage_of_a_pipeline`, eight lines
that must be refused, name `Destructive remove` and exit
non-zero (the five pipe shapes of G1's first test, plus
`true &&`, `false ||` and the group); and
`dashc_guard_is_quiet_on_a_pipe_that_is_not_a_pipe`, four
lines that must exit 0 with no REFUSED (`echo rm dd |
grep dd`, a quoted `|`, `echo x \| dd`, `true || rm`).
Replayed on the box with the same nsh -c call: main
refuses 0 of 8; the prototype refuses 8 of 8; the quiet
four pass on both.

G5 is the laptop proof.

A box prototype of G1 and G2 adds about 60 non-test lines
(comments included) and removes 8 in main.rs, plus 121
test lines; G4 adds 61 lines. `cargo +1.88.0 test -p
novashell` went from 327 to 331 passed (G1: 327 passed,
2 failed; G2: 331); `cargo +1.88.0 build -p novashell -p
nsh-test` is clean at each stage; rustfmt reports
nothing on the changed lines.

## Limits
- In scope: later_pipeline_stages, guard_segment and
  joined_warning in main.rs, the one call at
  main.rs:2504; four int365_ tests; two nsh-test cases;
  a novashell patch bump and an nsh-test patch bump at
  close.
- Out of scope: each of these stays missed or not
  judged after this, said plainly:
  - `$( )` and backticks, `sh -c '...'`, `bash -c
    '...'`, `eval '...'` and `xargs cmd`: the text
    inside a string, a substitution or an argument is
    not read. policy_identity (main.rs:190) already
    rules that arguments are not resolved, and this
    keeps that boundary. `true | xargs dd` and
    `echo $(dd) | cat` were measured: they still run.
  - a line the parser does not read as one complete
    pipeline has no later stage here. Of the measured
    lines, every one whose later stage ran on main is
    caught, except the three named above.
  - `echo x | dd & wait`, `! cmd | ...` and `time cmd |
    ...` as nsh runs them today; the last two are
    refused first now, but `!` and `time` themselves are
    not changed.
  - brace groups, heredoc lines and the multi-line
    paste branch: not changed and not measured here.
- What changes for the user, plainly:
  - Through `nsh -c`, a pipeline with a guarded command
    in any stage is refused, exit 1, and no stage runs.
  - At the prompt, a guarded command after a `|` asks
    once, naming every guarded later stage; yes runs the
    pipeline, anything else runs none of it.
  - When the first stage and a later stage are both
    guarded (`dd ... | dd ...`), the prompt asks twice:
    the door for the first, the segment for the rest
    (measured in a pty). `-c` refuses at the first.
  - A word on the user deny list is now refused after a
    `|` too, as it is alone.
- How deep: five gates, about an evening. No new crate,
  dependency or file.
- Stop and ask: an existing test, golden case or
  conformance case changes result; a guard line that was
  caught or quiet on main changes; an INT-363 probe line
  changes output; the fix seems to need a change outside
  In scope, in safety_guard.rs, or to the rules
  themselves.
- Done means: G1 to G5 ticked with evidence.
- Must not change: safety_guard.rs and its rules, the
  deny and allow lists, live state.db, exec.rs, engine.rs,
  the spine, expand.rs, the line-level guard at either
  door, how a line that is not refused runs, any file
  outside the repo, and any secret or confidential
  value.

## Success Criteria
- [x] G1 red first: two int365_ tests are in a new
      mod int365_pipeline_guard_tests at the end of
      main.rs. Both fail on an assert (none errors), and
      the 327 existing tests stay green.
      ask: today nsh runs a command after a pipe that the guard never saw, and a test says so
      ruling: confirmed on int-365 2c6ffdd0
      evidence: 2c6ffdd0 -- mod int365_pipeline_guard_tests at the end of main.rs, same lines as the box prototype; both tests red on the assert the guard let a pipe stage run, none errors; novashell 327 passed 2 failed, both int365_
- [x] G2 the reader and the segment guard:
      later_pipeline_stages, guard_segment,
      joined_warning, the one call in run_input and two
      int365_ tests in mod int365_pipeline_stages. cargo
      test -p novashell is 331 passed, every int364_
      test passes, and nsh -c refuses `echo x | rm ...`
      and `true && echo x | rm ...`.
      ask: every stage of a pipeline is judged before it runs, and a quoted or escaped pipe or || is not a stage
      ruling: confirmed on int-365 3cfb0078
      evidence: 3cfb0078 -- main.rs only: joined_warning, guard_segment, later_pipeline_stages and the one call in run_input, same lines as the box prototype; novashell 331 of 331, build has no warning; nsh -c refused echo x then a pipe into rm -rf, also after true, exit 1; a quoted pipe ran
- [x] G3 box proof: the 38 pipe lines on a main build and
      the int-365 build, with sh as dash and as bash:
      caught 6 to 22, 0 changed among the caught or quiet
      lines, 3 still missed and named above. INT-364's 54
      lines change only `echo x | dd`, to caught. The 88
      INT-363 probe lines give the same output on both
      builds. The pty probe challenges the pipe line.
      ask: the gap is closed, nothing that was right moved, and what stays open is named
      ruling: confirmed on box and VM
      evidence: 38 pipe lines with sh as dash and as bash: main 6 caught 17 missed 3 not run 12 quiet; int-365 22 caught 3 missed 1 not run 12 quiet; 0 regressed, 14 fixed; still missed are cmdsub, sh -c and xargs, not run is the pipe with a trailing ampersand, all named; INT-364 54 lines change only the plain pipe line, 32 to 33 caught; the 88 INT-363 lines give the same output on both builds; the box pty probe challenges the pipe line, no blocks it and yes runs it
- [x] G4 two nsh-test Regression cases, eight lines that
      must be refused and four that must stay quiet.
      ask: the laptop suite holds the guard on every stage of a pipeline from now on
      ruling: confirmed on int-365 bc150f3c
      evidence: bc150f3c -- nsh-test main.rs only, 2 Regression cases; replayed on main 8 of 8 lines not refused, on int-365 both cases pass; build clean
- [x] G5 laptop: cargo test -p novashell int365_ passes
      (4 tests); the two new cases pass in doors' nsh-test
      run; `ls -l /bin/sh` is recorded; doors and d are
      green.
      ask: the laptop agrees, and nsh-test, doors and d are green
      ruling: confirmed on laptop
      evidence: int365_ 4 passed, novashell 331 of 331, bin/sh is bash, tree clean, doors 4 of 4 with nsh-test 145.8s; merge, 4 seals intact, d 96 pct with only the cistart status line uncommitted, Integrity 100 pct

## Job order
Jobs run on branch int-365 only. Agents never push to
main. Job I files the intent and G1 (same job). Then G2
(main.rs only). G3 is a proof with no commit. G4 is the
nsh-test cases. G5 is the laptop. The seal is the first
16 hex of sha256 of int365-plan.txt: 8a24d46189bc9253.

## Versions
- novashell patch (the guard judges every stage of a
  pipeline, no new command; 6.1.6 to 6.1.7)
- nsh-test patch (two regression cases; 2.2.6 to 2.2.7)
