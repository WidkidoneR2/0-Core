---
id: 364
date: 2026-11-28
type: future
title: "the destructive-command guard does not look inside a ( ) group or a loop, so nsh judges every command in it"
status: in-progress
tags: [nsh, guard, safety, subshell, sh]
depends_on: []
format: 3
---

## Vision
The guard in safety_guard.rs stops `rm -rf` outside
/tmp, `dd`, `mkfs`, `sudo rm` and the deny list. Today
it judges only the first word of a line or of a segment
nsh splits off. A ( ) group, a for, while, until, if or
case line, and a group that INT-363 hands to sh whole
run every command inside without being judged. After
this, nsh judges every simple command in such a piece
before it runs: `-c` refuses, the prompt asks, exactly as
it does for the same command typed alone. Nothing that
was quiet before becomes loud, except a guarded command
written inside a branch that would not have run, or a
guarded word after a `|` in a case pattern.

## The Problem
Measured 2026-11-28 on a box checkout of origin/main
a6f63b18 (novashell 6.1.5, nsh-test 2.2.5), nsh built
with cargo --release. Each line was run as `nsh -c` in
its own scratch directory under /tmp, with a scratch
HOME and a scratch ZERO_STATE_DB, once with sh as dash
(the box) and once with sh as bash (as on the laptop).
The sentinel is `dd if=/dev/zero of=s.bin bs=1 count=1`,
which the guard refuses in any form (safety_guard.rs:161),
pointed at a file in the scratch directory, plus
`rm -rf victim` on a scratch directory (relative path,
so the /tmp/ safe target does not apply). A line is
caught when the guard says REFUSED and the sentinel did
not happen; missed when the sentinel happened. 54 lines,
script and raw output in the notes. Laptop state was not
touched. `cargo +1.88.0 test -p novashell`: 323 passed.

How the guard is reached today:
1. Both doors judge the whole line once before run_input:
   `-c` at main.rs:1554, the prompt at main.rs:3747. The
   word comes from guard_command_word (main.rs:201): the
   first word of a parsed simple command, else the first
   lexer token. For `(dd ...)` that token is `(`, for a
   loop it is `for`, for `echo x | dd` it is `echo`. None
   of them matches a rule, so check (safety_guard.rs:37)
   returns None.
2. run_input (main.rs:1951) judges each segment again at
   main.rs:2454, but only when the line has more than one
   segment, and only for a segment that reaches that line.
   try_shell_construct is called earlier, at main.rs:2306,
   and a for/while/until/if/case piece or an INT-363
   sh-only group goes straight to `sh -c` there
   (engine.rs:1775). So `true; for ...` is never judged.
3. A bare group runs in nsh: try_grouping (engine.rs:1833)
   calls run_input on the inside (engine.rs:1849). Inside
   it is one segment, so main.rs:2454 is skipped, and the
   line-level guard saw only `(`. `(true; dd ...)` is
   caught (two segments); `(dd ...)` is not.

Measured on a6f63b18, the same with sh as dash and bash:
- caught (8): `dd ...`, `rm -rf victim`, `true; dd`,
  `true && dd`, `false || dd`, `true && rm -rf victim`,
  `(true; dd)`, `dd ... & wait`.
- missed (25), the sentinel ran: `(dd)`, `(dd) > g.txt`,
  `(rm -rf victim) > g.txt`, `(dd) | cat`,
  `echo x | (dd)`, `(dd) & wait`, `((dd))`,
  `true && (dd)`, `for x in 1; do dd; done` (also with
  rm, after `true;`, and with `> g.txt`), while, until,
  `if true; then dd; fi`, `if dd; then ...`, the else
  branch, a case body, `(for ...; done) > g.txt`,
  `(for ...; do (dd); done) | cat`, plus four that this
  intent does not change: `echo $(dd)`, `sh -c 'dd'`,
  `bash -c 'dd'` and `echo x | dd`. On dash
  `((dd)) > g.txt` ran; on bash it is arithmetic and
  failed, and `time (dd)` ran on bash and was a syntax
  error on dash.
- `(rm -rf victim)` bare was not run, but not by the
  guard: nsh's own rm asks for DELETE on an existing
  directory (exec.rs:448) and stdin was closed.
- not run at all, before and after: `{ dd; }` and
  `{ dd; } > g.txt` (command not found: {), `echo x |
  while ...` (legacy routing does not implement
  redirects), backticks (nsh mangles the line), `eval`
  (not an nsh command), `(((dd)))` (deeper than two
  groups).
- quiet, as they should be (12): `echo dd`, a quoted
  group, `for x in dd; do echo $x; done`,
  `false && dd`, `(echo dd) > g.txt`, a safe for loop,
  `(echo a; echo b) | wc -l`, a safe if, `case dd in dd)
  echo y;; esac`, `for dd in 1; ...`, a bare group, and
  `rm -rf /tmp/...`.

At the prompt, measured in a pty: `for x in 1; do dd
...; done` runs with no question on a6f63b18.

## The Solution
G1 adds `mod int364_guard_tests` at the end of engine.rs:
two tests, both red today on an assert. A helper makes a
scratch directory with `sudo` as a symlink to touch, so
the command `<dir>/sudo <dir>/rm <dir>/marker` is one the
guard refuses as FORBIDDEN without asking and before it
reads the deny list (safety_guard.rs:15-35): no stdin,
no state.db, no real sudo. If the guard misses, touch
makes the marker and nothing else. Every command in each
test line is that one, and each loop ends after one pass
when it runs.
- `int364_a_loop_if_or_case_handed_to_sh_is_judged_inside`:
  `for x in 1; do C; done`, `while ! C; do C; done`,
  `until C; do C; done`, `if C; then C; fi` and
  `case a in a) C;; esac` through try_shell_construct:
  taken, no marker, last exit 1.
- `int364_a_group_handed_to_sh_is_judged_inside`:
  `(C) > g.txt`, `(C) | C` and
  `(for x in 1; do C; done) > g.txt`, the same asserts.

G2 is the reader, in main.rs only. command_words_in
(main.rs:590) becomes `simple_commands_in(line) ->
Vec<(String, String)>`, each simple command's text and
its first word, and command_words_in keeps its signature
and maps to the word, so the INT-363 notice and the
guard read commands one way. Two changes to the reading:
a piece whose first word is `for`, `case` or `select`
has no command (the next word is a name or a value, so
`for dd in 1` is not a dd), and `esac` is skipped like
`fi`. The text starts at the command: a leading `do`,
`then`, `if` or `!` is dropped. Two tests in a new
`mod int364_guard_pieces` at the end of main.rs: what is
listed for loops, if/elif/else, case, groups, pipes,
`time` and nested groups; and that a loop variable, a
case word, quoted text and a redirect are not.

G3 is the sh handoff. main.rs gets
`guard_every_command(piece) -> Option<String>`: check
(text, policy_identity(word)) for every simple command,
all warnings joined into one with "; and " so a yes at
the prompt is a yes to everything it names, and a
FORBIDDEN warning returned alone. try_shell_construct
(engine.rs:1775) calls it inside `if shell_construct`,
before the INT-363 notice and the `sh -c` call; when
challenge_gate says no, the last exit is 1 and nothing
runs. G1's two tests turn green.

G4 is the group nsh runs itself. engine.rs gets
`pub fn in_group(&self) -> bool` (group_depth > 0), and
the per-segment guard at main.rs:2454 runs when
`segment_count > 1 || engine.in_group()`. Inside a group
the outer guard saw only `(`, so this asks once, not
twice. It uses the existing segmenter, alias expansion
and chain_skips, so `(false && dd)` stays quiet.

G5 is the box proof, with no repo commit: the 54 guard
lines on a main build and the int-364 build, sh as dash
and as bash, and the 88 INT-363 probe lines (nsh -c
against bash -c) on both builds, both sh. Measured with
the prototype: caught goes from 8 to 32 with each sh;
21 lines that were missed are caught, and 3 more that
did not run for another reason are now refused first
(`(rm -rf victim)`, `if false; then dd; fi`, and `time
(dd)` on dash or `((dd)) > g.txt` on bash); 0 lines that
were caught or quiet changed; the 12 quiet lines stay
quiet; 4 stay missed (`$( )`, `sh -c`, `bash -c`,
`echo x | dd`). The 88 INT-363 lines give byte-identical
output on main and on the prototype (same=66 diff=22
with dash, same=72 diff=16 with bash, as INT-363
recorded). At the prompt, in a pty: the for line is
challenged, `no` blocks it and leaves no file, `yes`
runs it. Five more lines, by hand on both builds:
`(false && dd)` is quiet on both; `case x in a|dd) echo
y;; esac` is quiet on main and refused on the prototype
(the false alarm named in Limits); `c=dd; for ...; do $c
...; done` runs on both; `(echo a > a.txt; dd)` is
refused on both after echo wrote a.txt (two segments, the
existing per-segment guard); `for x in 1; do echo a >
a.txt; dd; done` ran both on main and runs neither on the
prototype.

G6 adds two Regression cases to zero/shell/nsh-test/src/
main.rs after `dashc_reaches_the_safety_guard`, with
`rm -rf /nonexistent-nsh-int364-guard` (absent and
outside every safe target, the existing pattern):
`dashc_guard_sees_inside_groups_and_loops`, eight lines
that must be refused, name `Destructive remove` and exit
non-zero (`(rm)`, `(rm) > /dev/null`, `echo x | (rm)`,
`true && (rm)`, for, while, if, case); and
`dashc_guard_is_quiet_on_words_that_are_not_commands`,
four lines that must exit 0 with no REFUSED. Replayed on
the box with the same nsh -c call: main refuses 0 of 8;
G1-G3 refuse 6 of 8 (the bare group and `true && (rm)`
need G4); G1-G4 refuse 8 of 8; the quiet four pass on
all.

G7 is the laptop proof.

A box prototype of G1 to G4 adds about 75 non-test lines
(comments included) and removes 10 in main.rs and
engine.rs, plus about 125 test lines; G6 adds 61 lines. `cargo +1.88.0 test -p novashell` went
from 323 to 327 passed (G1: 323 passed, 2 failed; G2:
325 passed, 2 failed, the same two; G3: 327; G4: 327);
`cargo +1.88.0 build -p novashell -p nsh-test` is clean
at each stage; rustfmt reports nothing on the changed
lines.

## Limits
- In scope: simple_commands_in (from command_words_in)
  and guard_every_command in main.rs, one condition at
  main.rs:2454; try_shell_construct and in_group in
  engine.rs; four int364_ tests; two nsh-test cases; a
  novashell patch bump and an nsh-test patch bump at
  close.
- Out of scope: each of these stays missed or not
  judged after this, said plainly:
  - a pipeline in a plain line: `echo x | dd` runs
    ungated, because the line guard reads the first
    stage only. Found here; its own intent.
  - `$( )` and backticks, `sh -c '...'`, `bash -c '...'`
    and `eval '...'`: the text inside a string or a
    substitution is not read. policy_identity
    (main.rs:190) already rules that arguments are not
    resolved, and this keeps that boundary.
  - what sh expands at run time: `c=dd; for x in 1; do
    $c ...; done` is not seen.
  - brace groups: nsh does not run them yet; the brace
    intent must judge what it runs.
  - heredoc lines and the multi-line paste branch: not
    changed and not measured here.
  - `case x in a|dd)` reads `dd` after the `|` as a
    command and refuses (measured); a pattern list is
    not parsed.
- What changes for the user, plainly:
  - Through `nsh -c`, a loop, an if or case line, or a
    group sh gets whole, that holds a guarded command is
    refused, exit 1, and nothing in it runs, including
    the commands written before it. A group nsh runs
    itself is judged one segment at a time, as a plain
    line is today: in `(echo a > f; dd ...)` the echo
    runs, then dd is refused.
  - At the prompt, a piece sh gets whole asks once,
    naming every guarded command in it; yes runs the
    whole piece, anything else runs none of it. A group
    nsh runs itself asks per segment.
  - A guarded command in a branch that would not run
    (`if false; then dd ...; fi`) is now refused too.
    The guard reads text, not the future.
- How deep: seven gates, about an evening. No new crate,
  dependency or file.
- Stop and ask: an existing test, golden case or
  conformance case changes result; a guard line that was
  caught or quiet on main changes; an INT-363 probe line
  changes output; the fix seems to need a change outside
  In scope, in safety_guard.rs, or to the rules
  themselves.
- Done means: G1 to G7 ticked with evidence.
- Must not change: safety_guard.rs and its rules, the
  deny and allow lists, live state.db, exec.rs, the
  spine, expand.rs, the line-level guard at either door,
  how a line that is not refused runs, any file outside
  the repo, and any secret or confidential value.

## Success Criteria
- [x] G1 red first: two int364_ tests are in a new
      mod int364_guard_tests at the end of engine.rs.
      Both fail on an assert (none errors), and the 323
      existing tests stay green.
      ask: today sh runs a loop or group whose commands the guard never saw, and a test says so
      ruling: confirmed on int-364 fcd57aec
      evidence: fcd57aec -- mod int364_guard_tests at the end of engine.rs; both tests red on an assert, none errors; novashell 323 passed 2 failed, both int364_
- [x] G2 the reader: simple_commands_in, command_words_in
      on top of it, and two int364_ tests in mod
      int364_guard_pieces. cargo test -p novashell is 325
      passed, 2 failed (the G1 two), and every int363_
      test passes.
      ask: every simple command in a piece is listed with its text, and a loop variable or quoted word is not
      ruling: confirmed on int-364 cc3a1d58
      evidence: cc3a1d58 -- simple_commands_in and command_words_in on top of it; int364_guard_pieces passes; novashell 325 passed 2 failed (the G1 two), every int363_ test passes, build has no warning
- [x] G3 the sh handoff: guard_every_command and the call
      in try_shell_construct. cargo test -p novashell is
      327 passed, and nsh -c refuses a for loop, an if
      and `(rm ...) > /dev/null`.
      ask: nothing reaches sh -c that the guard has not judged
      ruling: confirmed on int-364 99054c94
      evidence: 99054c94 -- guard_every_command called in try_shell_construct before sh -c; novashell 327 of 327; nsh -c refused the for loop, the if and the group sent to /dev/null, exit 1, build has no warning
- [x] G4 the group nsh runs: in_group and the condition
      at the per-segment guard. cargo test -p novashell is
      327 passed, and nsh -c refuses `(rm ...)` and
      `true && (rm ...)`.
      ask: a group nsh runs itself is judged inside, once
      ruling: confirmed on int-364 38b5939e
      evidence: 38b5939e -- engine.in_group and the condition at the per-segment guard; novashell 327 of 327; nsh -c refused a bare (rm ...) group and a (rm ...) group after true, exit 1; a group after false is not run
- [x] G5 box proof: the 54 guard lines on a main build
      and the int-364 build, with sh as dash and as bash:
      caught 8 to 32, 0 changed among the caught or quiet
      lines, 4 still missed and named above. The 88
      INT-363 probe lines give the same output on both
      builds. The pty probe challenges the for line.
      ask: the gap is closed, nothing that was right moved, and what stays open is named
      ruling: confirmed on box and VM
      evidence: 54 guard lines: main 8 caught 25 missed 9 not run 12 quiet; int-364 32 caught 4 missed 6 not run 12 quiet with sh as dash and as bash; 0 regressed, 21 fixed; still missed are cmdsub, sh -c, bash -c and a plain pipe, all named out of scope; the 88 INT-363 lines give the same output on both builds; the pty probe challenges the for line
- [x] G6 two nsh-test Regression cases, eight lines that
      must be refused and four that must stay quiet.
      ask: the laptop suite holds the guard inside groups and loops from now on
      ruling: confirmed on int-364 0874865e
      evidence: 0874865e -- nsh-test main.rs, 2 Regression cases; replayed on main 8 of 8 lines not refused, on int-364 both cases pass; build clean
- [x] G7 laptop: cargo test -p novashell int364_ passes
      (4 tests); the two new cases pass in doors' nsh-test
      run; `ls -l /bin/sh` is recorded; doors and d are
      green.
      ask: the laptop agrees, and nsh-test, doors and d are green
      ruling: confirmed on laptop
      evidence: int364_ 4 passed, novashell 327 of 327, bin/sh is bash, tree clean, doors 4 of 4 with nsh-test 145.2s; merge, 6 seals intact, d 96 pct with only the cistart status line uncommitted, Integrity 100 pct

## Job order
Jobs run on branch int-364 only. Agents never push to
main. Job I files the intent and G1 (same job). Then G2,
G3 and G4, each alone, in that order (all in main.rs and
engine.rs). G5 is a proof with no commit. G6 is the
nsh-test cases. G7 is the laptop. The seal is the first
16 hex of sha256 of int364-plan.txt: 51b84e9142504a5a.

## Versions
- novashell patch (the guard reaches inside groups and
  loops, no new command; 6.1.5 to 6.1.6)
- nsh-test patch (two regression cases; 2.2.5 to 2.2.6)
