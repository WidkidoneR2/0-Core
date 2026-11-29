---
id: 366
date: 2026-11-28
type: future
title: "a brace group is cut at its semicolons and never runs, so nsh runs it in this shell and judges every command in it"
status: in-progress
tags: [nsh, grouping, guard, safety, parser]
depends_on: []
format: 3
---

## Vision
In bash, `{ cd dir; X=1; }` runs its commands in the
current shell: the cd and the variable stay after it,
and `a && { b; c; } || d` treats the group as one
command. nsh cannot do this today. It cuts the group at
its semicolons and runs `{` as a program. After this,
nsh runs a brace group itself, in this session, as bash
does. The destructive-command guard judges every command
inside it, as it does inside a ( ) group since INT-364.
So the new feature brings no new gap. A `{` or `}` that
is a word (`echo {`, `{a,b}`, `${X}`, `find -exec {}`)
is not changed.

## The Problem
Measured 2026-11-28 on a box checkout of origin/main
ea63c2df (novashell 6.1.7, nsh-test 2.2.7), nsh built
with cargo --release. Each line was run as `nsh -c` in
its own scratch directory under /tmp, with a scratch
HOME and a scratch ZERO_STATE_DB, once with sh as dash
(the box) and once with sh as bash (as on the laptop).
Laptop state was not touched. `cargo +1.88.0 test -p
novashell`: 331 passed.

How a brace group is read today:
1. split_semicolons_marked (main.rs:340) keeps a loop,
   an if, a case and a ( ) group whole
   (line_has_compound, main.rs:472; scan_compounds,
   main.rs:770). It knows nothing about `{`, so
   `{ echo a; echo b; }` becomes three segments:
   `{ echo a`, `echo b` and `}`.
2. `{ echo a` runs `{` as a program: "command not found:
   {". Then `echo b` runs alone, then `}` fails the same
   way. A group of one command (`{ cd sub; }`) runs
   nothing.
3. A brace group inside a loop, an if or a case already
   works, because sh gets that whole line (INT-285).

Behaviour against bash, 64 lines (behave.py, built on
INT-363's harness: exit code, stdout and the files left
must match bash -c). On ea63c2df 17 match and 47 differ,
the same with sh as dash and as bash. Among the 47:
- every plain group: `{ echo a; echo b; }`,
  `{ cd sub; }; pwd`, `{ X=1; }; echo X=$X`,
  `true && { echo yes; } || { echo no; }`, nested groups,
  `( { echo in; } )`, `{ (echo p); echo q; }`,
  `{ exit 3; }; echo after`;
- every group with a redirect, a pipe, `&` or `time`:
  `{ echo a; echo b; } > f.txt` writes an empty file
  and prints b, `{ echo a; echo b; } | wc -l` prints b
  and fails, `echo x | { read y; echo got $y; }` fails;
- and some that are not about groups (named under
  Limits).
The 17 that match: groups inside a loop, an if, a case
and a piped while; `echo {`, `echo }`, `echo { }`,
`echo a{b c}d`; quoted and escaped braces; `${X}`;
`find -exec echo {} \;`; `awk '{ print $2 }'`; and
three by luck (`{ false; }; echo rc=$?` prints rc=1
because `}` fails too).
Measured on main: `sh -c 'dd ...'` typed alone runs the
dd (the door reads the word `sh`).

Guard, 40 lines (guard.py, built on INT-365's harness,
same sentinels: `dd` writing s.bin in the scratch
directory, `rm -rf victim` on a scratch directory by a
relative path, and `./sudo ./rm marker` where ./sudo is
a symlink to touch; no real sudo was run). On ea63c2df,
the same with sh as dash and as bash:
- caught (8): `dd ...` alone, and the lines where the
  guarded command happens to be its own segment after a
  cut: `{ echo a; dd; }`, `{ echo a; { echo b; rm -rf
  victim; }; }`, `{ echo x | dd; }`, `{ (dd); }`,
  `{ echo a; rm -rf victim; } > g.txt`, and the group
  inside a for and an if.
- not run, and not by the guard (19): `{ dd; }`,
  `{ rm -rf victim; }`, `{ ./sudo ./rm marker; }`,
  `{ true && dd; }`, `{ dd;}`, `{ /usr/bin/dd; }`,
  `{ LC_ALL=C dd; }`, `true && { dd; }`, `true; { dd; }`,
  `false || { rm -rf victim; }`, `{ dd; } && true`,
  `{ { dd; }; }`, `( { dd; } )`, `{ dd; } > g.txt`,
  `{ dd; } | cat`, `echo x | { dd; }`, `{ dd; } & wait`,
  `time { dd; }` and `{ sh -c 'dd'; }`. The guard never
  saw them: the dd sat in a segment whose first word was
  `{` and that segment failed.
- missed (1): `{ echo $(dd); }` (the substitution runs
  while the failed segment is expanded).
- quiet, as they should be (12).
So today the guard has no gap here only because the
groups do not run. Making them run without judging what
is inside would open one; G1's second test and G3 check
that it does not.

At the prompt, in a pty: `{ cd sub; }` then `pwd` shows
the old directory, and `{ ZZ366=kept; }` then
`echo var=$ZZ366` prints `var=`; both groups print
"command not found: {" and "command not found: }".
`{ dd ...; }` asks nothing and runs nothing.

## The Solution
G1 adds `mod int366_brace_group_tests` at the end of
main.rs, with INT-364's scratch helper (a scratch
directory with `sudo` as a symlink to touch, so
`<dir>/sudo <dir>/rm <dir>/marker` is refused as
FORBIDDEN without asking and before any list is read).
Each line runs through run_input on a fresh engine with
an in-memory db, as `nsh -c` runs it after the door.
- `int366_a_brace_group_runs_in_this_session` (red
  today): `{ ZZ366A=kept; }; echo $ZZ366A > f`,
  `{ echo a; echo b; } > /dev/null; echo b > f`,
  `false && { echo no > f; } || { echo yes > f; }`,
  `{ false; true; }; echo $? > f` and
  `{ { echo deep > f; }; }`, each checked by what f
  holds.
- `int366_every_command_in_a_brace_group_is_judged`:
  `{ C; }`, `{ echo a; C; }`, `{ true && C; }`,
  `true && { C; }`, `{ { C; }; }`, `( { C; } )`,
  `{ echo x | C; }`: no marker, last exit 1. It passes
  today, because nothing in a group runs. It is the
  safety net written first: it must still pass once G2
  makes groups run.

G2 is the reader and the runner, one commit (the reader
alone would change how lines are cut with nothing to run
the piece):
- main.rs: `RegionCloser::Brace`; `opens_brace_group`
  (a `{` at a command position, right after another
  group's `{`, or after a `time` at a command position,
  and followed by a blank or a newline) and
  `closes_brace_group` (a `}` after `;`, `&`, a newline,
  `}` or `)`, and a word of its own), as bash reads the
  reserved words.
- line_has_compound and scan_compounds learn the brace
  group with INT-363's rules for a ( ) group: a group
  followed by `;`, `&&`, `||` or the end is one piece
  nsh runs; a redirect, a pipe or `&` after it, or a
  `time` or a pipe before it, makes it a piece sh gets
  whole (line_has_sh_only_group, so INT-364's
  guard_every_command judges every command in it).
  scan_compounds also reports whether every region it
  opened was closed.
- `brace_group_body(line)`: the inside of a brace group
  that is the whole segment, read by scan_compounds
  (one piece, closed, not one for sh); None for
  anything else.
- engine.rs: `try_brace_group`, called in
  try_shell_construct right after try_grouping. It runs
  the inside through run_input in this engine. Nothing
  is saved or restored, so a cd, a variable or an
  export stays, the status is the last command's, and
  `exit` inside leaves the shell, as in bash. A new
  `brace_depth` counts it, and in_group() is true while
  it runs, so the per-segment guard (main.rs:2559)
  judges every piece inside, as INT-364 made it do for a
  ( ) group. group_depth and INT-328's rule for ( ) are
  unchanged. Eight nested brace groups run; a ninth is
  refused with exit 2 and nothing in it runs.
- One existing test line changes, on purpose:
  `int363_which_lines_need_sh_for_a_group` listed
  `{ echo a; echo b; } > f` as a line that is not a
  group for sh. It now is, like `(echo a) > f`, so the
  line moves to the other list in the same test.
- Two tests in a new `mod int366_brace_group_reader` at
  the end of main.rs: what is a group and what its
  inside is (quotes, `;}`, nesting, a ( ) and a for
  inside, the chain operators around it, and the six
  forms sh gets), and what is not (`echo {`, `{a,b}`,
  `${HOME}`, `{echo a; }`, `{ echo a }`, an unclosed
  group, quoted and escaped braces, `! {`, `f() {`,
  `find -exec {}`). G1's red test turns green.

G3 is the box proof, with no repo commit. Measured with
the prototype, the same with sh as dash and as bash
except where named:
- behave.py: 17 to 49 lines match bash with dash, 17 to
  50 with bash; 0 lines that matched now differ. Still
  different (15 with dash, 14 with bash), all named under
  Limits.
- guard.py: caught 8 to 26; not run 19 to 0; 0 lines
  that were caught or quiet changed; the 12 quiet lines
  stay quiet. 18 not-run lines are now caught. Missed
  are `{ echo $(dd); }` (missed before too) and
  `{ sh -c 'dd'; }` (not run before, now run, exactly
  as `sh -c 'dd'` typed alone runs: text inside an
  argument is not read, the INT-364 and INT-365
  boundary).
- INT-363's 88 lines: one line changes, `brace-group`
  `{ echo a; echo b; }`, from differing from bash to
  matching it (same=66 to 67 with dash, 72 to 73 with
  bash). INT-364's 54 lines: two lines change, `brace`
  and `brace-redirect`, from not run to caught (33 to 35
  caught). INT-365's 38 lines: the same bytes on both
  builds.
- At the prompt, in a pty: `{ dd ...; }` is challenged
  naming the dd, `no` blocks it and leaves no file, `yes`
  runs it; `{ echo a; dd ...; }` asks once. `{ cd sub; }`
  then `pwd` shows sub; `{ ZZ366=kept; }` then
  `echo var=$ZZ366` prints var=kept.
- A deny list word (`tac`, in a scratch state.db):
  `{ tac /dev/null; }` is refused; `{ echo tac; }` is
  quiet.
- Timing: 40 runs each, `{ echo a; echo b; }` median
  8.7 ms against 8.0 ms for `echo a; echo b`: noise.

G4 adds two Regression cases to zero/shell/nsh-test/src/
main.rs after `dashc_guard_is_quiet_on_a_pipe_that_is_not_a_pipe`:
`dashc_brace_group_runs_in_this_shell` (`{ cd /tmp; };
pwd` prints /tmp, `{ ZZ366=kept; }; echo $ZZ366` prints
kept, `{ false; } || { echo yes; }` prints yes, each
exit 0) and `dashc_guard_sees_every_command_in_a_brace_group`
(eight lines with `rm -rf /nonexistent-nsh-int366-guard`,
absent and outside every safe target, that must be
refused, name `Destructive remove` and exit non-zero:
G1's seven shapes plus `{ ...; } > /dev/null`). Replayed
on the box with the same nsh -c call: main gets 0 of 3
right and refuses 2 of 8; the prototype passes both.

G5 is the laptop proof.

A box prototype adds about 105 non-test lines (comments
included) and removes 5 in main.rs, adds 32 and removes
2 in engine.rs, plus 183 test lines in main.rs (one
existing test line moved) and 57 in nsh-test.
`cargo +1.88.0 test -p novashell` went from 331 to 335
passed (G1: 332 passed, 1 failed; G2: 335); `cargo
+1.88.0 build -p novashell -p nsh-test` is clean at each
stage; rustfmt reports nothing on the changed lines.

## Limits
- In scope: the brace reader in main.rs
  (RegionCloser::Brace, opens_brace_group,
  closes_brace_group, line_has_compound, scan_compounds,
  brace_group_body), try_brace_group, brace_depth and
  in_group in engine.rs, the one moved line in
  int363_which_lines_need_sh_for_a_group, four int366_
  tests, two nsh-test cases, a novashell minor bump and
  an nsh-test patch bump at close.
- Out of scope: each named plainly:
  - A brace group with a redirect (`{ cd x; } > f`) goes
    to sh whole, like a ( ) group, so a cd or variable
    inside it does not stay. Bash keeps them. Measured:
    `{ cd sub; } > f.txt; pwd` and `{ X=5; } > f.txt;
    echo X=$X`. Running it in this shell needs nsh to
    redirect its own output; that is a follow-up intent.
    A group with a pipe, `&` or `time` also goes to sh;
    bash runs a piped or backgrounded group in a subshell
    too, so only nsh-only words are lost, and the INT-363
    note names them.
  - A brace group typed over several lines at the prompt
    goes through the multi-line branch (main.rs:3858) to
    sh, as today; measured: it prints the same on both
    builds. Not changed.
  - Shell functions (`f() { ...; }`, `function g {
    ...; }`): nsh has none; not changed.
  - Text inside a substitution or an argument is not
    read (`{ echo $(dd); }`, `{ sh -c 'dd'; }`), as for
    INT-364 and INT-365.
  - Found while measuring, not about groups, not fixed:
    a newline inside `nsh -c` text is not a command
    separator (`echo a<newline>echo b` prints "a echo
    b"); `:` is not an nsh command; `nsh -c 'echo
    {1..3}'` and `{a,b}` are not expanded (the prompt
    runs expand_braces, `-c` does not); `${X:-d}` is not
    expanded; `! cmd` and `wait` as INT-363 and INT-365
    recorded; `{echo a; }` and `{ echo a }` give command
    not found with exit 1 where bash gives a syntax error
    with exit 2.
- What changes for the user, plainly:
  - `{ ...; }` alone or in a chain now runs in this
    session: cd, variables and exports stay; its status
    is its last command's; `exit` inside leaves nsh, at
    the prompt too.
  - Every command inside is judged when nsh reaches it,
    as it is for the same commands typed with `;`. Through
    `-c` a refused command exits 1 and the commands after
    it in the group still run, exactly as `true; dd ...;
    echo after` and `( dd ...; echo after )` do today
    (measured). At the prompt a no blocks that command.
  - A group with a redirect, a pipe, `&` or `time` runs in
    sh, judged first as a whole (INT-364).
  - A `&` job started inside a group is not listed by
    `jobs` (the group gets its own job table, as a ( )
    group does).
- How deep: five gates, about an evening. No new crate,
  dependency or file.
- Stop and ask: any existing test, golden case or
  conformance case changes result other than the one
  named line; a guard line that was caught or quiet on
  main changes; an INT-363, INT-364 or INT-365 probe line
  changes other than the three named; the fix seems to
  need a change outside In scope, in safety_guard.rs, or
  to the rules themselves.
- Done means: G1 to G5 ticked with evidence.
- Must not change: safety_guard.rs and its rules, the
  deny and allow lists, live state.db, exec.rs, the
  spine, expand.rs, the line-level guard at either door,
  try_grouping and group_depth, how a line with no brace
  group runs, any file outside the repo, and any secret
  or confidential value.

## Success Criteria
- [x] G1 red first: two int366_ tests are in a new
      mod int366_brace_group_tests at the end of main.rs.
      The session test fails on its assert (none errors);
      the guard test passes; the 331 existing tests stay
      green.
      ask: today a brace group never runs, a test says so, and the guard net is written before groups run
      ruling: confirmed on int-366 35d4f6be
      evidence: 35d4f6be -- mod int366_brace_group_tests at the end of main.rs, same lines as the box prototype; the session test is red on its assert, left empty right kept, none errors; the guard net test passes; novashell 332 passed 1 failed, the int366_ session test
- [x] G2 the reader and the runner: the brace reader in
      main.rs, try_brace_group and brace_depth in
      engine.rs, the one moved int363_ line, and two
      int366_ tests in mod int366_brace_group_reader.
      cargo test -p novashell is 335 passed, every int363_,
      int364_ and int365_ test passes, and nsh -c
      `{ cd /tmp; }; pwd` prints /tmp while
      `{ rm -rf ...; }` is refused.
      ask: a brace group runs in this session, every command in it is judged, and a brace that is a word is not a group
      ruling: confirmed on int-366 12b4d99c
      evidence: 12b4d99c -- main.rs brace reader and brace_group_body, engine.rs try_brace_group and brace_depth, the one moved int363_ line, same lines as the box prototype; novashell 335 of 335, build has no warning; nsh -c ran a cd group then pwd and printed /tmp, kept a variable set in a group, and refused 8 of 8 rm -rf lines inside groups with exit 1
- [x] G3 box proof: behave.py 17 to 49 (dash) and 50
      (bash) of 64 lines match bash, 0 regressed; guard.py
      caught 8 to 26, not run 19 to 0, 0 changed among the
      caught or quiet lines, 2 missed and named. INT-363,
      INT-364 and INT-365 probes change only the three
      named lines. The pty probes challenge the group and
      keep cd and a variable.
      ask: groups work, the guard sees inside them, nothing that was right moved, and what stays open is named
      ruling: confirmed on box and VM
      evidence: 64 lines against bash -c: main 17 match, int-366 49 with sh as dash and 50 as bash, 0 regressed; 40 guard lines: main 8 caught 1 missed 19 not run 12 quiet, int-366 26 caught 2 missed 0 not run 12 quiet, 0 regressed; still missed are cmdsub and sh -c, named; INT-363 88 lines change only the brace-group line, INT-364 54 lines only brace and brace-redirect, INT-365 38 lines identical; pty probe challenges the group naming dd, no blocks it and yes runs it; session probe keeps cd and a variable
- [x] G4 two nsh-test Regression cases: three lines that
      must run in this shell and eight that must be
      refused.
      ask: the laptop suite holds brace groups and the guard inside them from now on
      ruling: confirmed on int-366 3745ba6c
      evidence: 3745ba6c -- nsh-test main.rs only, 2 Regression cases; replayed on main 3 of 3 wrong and 6 of 8 not refused, on int-366 both cases pass; build clean
- [x] G5 laptop: cargo test -p novashell int366_ passes
      (4 tests); the two new cases pass in doors' nsh-test
      run; `ls -l /bin/sh` is recorded; doors and d are
      green.
      ask: the laptop agrees, and nsh-test, doors and d are green
      ruling: confirmed on laptop
      evidence: int366_ 4 passed, novashell 335 of 335, bin/sh is bash, tree clean, doors 4 of 4 with nsh-test 151.6s; merge, 4 seals intact, d 96 pct with only the cistart status line uncommitted, Integrity 100 pct

## Job order
Jobs run on branch int-366 only. Agents never push to
main. Job I files the intent and G1 (same job). Then G2
(main.rs and engine.rs). G3 is a proof with no commit.
G4 is the nsh-test cases. G5 is the laptop. The seal is
the first 16 hex of sha256 of int366-plan.txt:
295b547ffdbec30f.

## Versions
- novashell minor (brace groups are a new thing nsh
  runs; 6.1.7 to 6.2.0)
- nsh-test patch (two regression cases; 2.2.7 to 2.2.8)
