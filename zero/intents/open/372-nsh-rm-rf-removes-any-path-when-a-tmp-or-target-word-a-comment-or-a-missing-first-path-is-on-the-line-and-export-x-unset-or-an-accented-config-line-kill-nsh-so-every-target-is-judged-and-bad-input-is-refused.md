---
id: 372
date: 2026-11-29
type: fix
title: "nsh rm -rf removes any path when a /tmp or target word, a comment or a missing first path is on the line, and export =x, unset = or an accented config line kill nsh, so every target is judged and bad input is refused"
status: planned
tags: [novashell, safety, guard, foundation]
depends_on: []
format: 3
---

## Vision
A recursive force delete typed into nsh is judged by
what it would remove: every target, resolved the way
rm will resolve it. A /tmp or target word, a comment,
a missing first path or a relative path does not
excuse another target. The `-c` door never asks a
question, so a pipe can never answer one. A bad
config line, `export =x` or `unset =` gets an error
and a non-zero status; nsh, the login shell, keeps
running. This closes truth-pass findings 1 to 5 on
6cff549c and nothing else.

## The Problem
Measured 2026-11-29 on a box checkout of origin/main
6cff549c (novashell 6.2.3), debug nsh, scratch HOME
and ZERO_STATE_DB under /tmp, a git archive of the
SHA as the scratch ~/0-core, victims under
/workspace/int372-victim. Laptop state was not
touched. `cargo +1.88.0 test -p novashell`: 340
passed, plus the four one-test runs.

1. The rm -rf guard escapes on a substring.
   safety_guard.rs:131-133 skips the check when
   "/tmp/", "/tmp ", "target/" or "./target" appears
   anywhere in the line. The DELETE prompt
   (exec.rs:372-379) reads only the first operand,
   and only if it exists. The repo-source block
   (exec.rs:294-310) matches an absolute path as a
   substring of the line. On `nsh -c`:
   `rm -rf /tmp/int372-none $V/v`,
   `rm -rf /tmp/int372-none/ $V/v`,
   `rm -rf ./target $V/v`,
   `rm -rf /tmp/int372-none /tmp/../workspace/int372-victim/v`
   and `cd $V && rm -rf /tmp/int372-none target/../v`
   each exit 0 and remove the victim.
   `cd ~/0-core/zero && rm -rf /tmp/int372-none engine`
   exits 0 and zero/engine is gone. Control:
   `rm -rf $V/v` is refused and kept; the absolute
   `rm -rf ~/0-core/zero/engine` is blocked as repo
   source. At the interactive prompt (real pty):
   `rm -rf /tmp/int372-none $V/a` removes with no
   question; `cd ~/0-core/zero` then `rm -rf engine`,
   yes, DELETE removes zero/engine.
   `/bin/rm -rf ~/0-core/zero/shell`, yes, removes
   zero/shell with no DELETE and no repo-source block:
   preexec compares ctx.cmd to "rm" (exec.rs:294, 372,
   1412), while the guard reads `/bin/rm` as rm
   (main.rs:190).
2. config.rs:260 cuts a config.nsh line at byte 40
   (`&line[..line.len().min(40)]`) in validate(),
   which runs on every start (main.rs:2101). A line of
   39 x, an e-acute, then yyyy: `nsh -c 'echo alive'`
   panics at config.rs:260:140, exit 101; the pty
   REPL thread panics, exit 101, nothing runs.
3. `export =x` calls std::env::set_var with the name
   "" (engine.rs:479); `unset =` calls remove_var with
   the name "=" (engine.rs:494). Both panic, exit 101,
   on `nsh -c` and at the prompt (REPL thread
   panicked). `export  =x`, `export ==` and
   `unset A=B` do the same. `let =x`, `persist =x` and
   a bare `=x` do not panic.
4. Other spellings of a recursive force delete are
   not judged: the guard needs "-rf" or "-fr" in the
   text and the first word rm (safety_guard.rs:130).
   `rm -r -f $V/v`, `rm --recursive --force $V/v`,
   `rm -R --force $V/v`, `env rm -rf $V/v`,
   `echo $V/v | xargs rm -rf` and `find $V/v -delete`
   each exit 0 and remove the victim. `/bin/rm -rf` is
   already refused.
5. On `nsh -c` the DELETE prompt reads the caller's
   stdin (exec.rs:436-447) with no IS_DASH_C check;
   challenge_gate (safety_guard.rs:265-277) already
   says `-c` must never ask.
   `echo DELETE | nsh -c "rm -rf $V/v # /tmp/"` prints
   the prompt and removes the victim, and so does
   `echo DELETE | nsh -c "rm -rf /tmp/int372-real"`.
   With stdin from /dev/null the prompt prints and
   cancels.

## The Solution
In novashell only, four files.

safety_guard.rs: the rm rule judges each target.
The first simple command of the line is read with the
canonical tokenizer (commands::tokenize on
simple_commands_in), an unquoted `#` comment and
redirects removed. Recursive force is read from the
flags (`-rf`, `-r -f`, `-fR`, `--recursive --force`,
GNU prefixes such as `--rec`), and the old "-rf"
substring test is kept beside it on that command's
words. Every operand is resolved: `~` from HOME, a
relative path against the current directory, `.` and
`..` folded, the parent resolved through symlinks (the
whole path for a trailing `/`). A target is excused
only when it is spelled the way main excused it
("/tmp/" or "/tmp" at the end; "target/" or
"./target") AND it resolves strictly under /tmp, or at
or under a directory named target. A word only the
shell can read (`$`, a backquote, a backslash, a
brace, `~user`, a glob before the last name) is never
excused. `env ... rm`, `xargs ... rm` (its targets come
from stdin, so never excused) and `find ... -delete`
or `-exec rm -rf` (the start paths are the targets,
`.` when none) are judged the same way.
rm_is_recursive_force moves here from exec.rs so the
guard and preexec read flags one way.

exec.rs preexec: the rm rules match rm by base name,
so `/bin/rm` and `/usr/bin/rm` meet the catastrophic
block, the repo-source block and the DELETE prompt.
The repo-source block also blocks any operand at or
under a protected dir, as written or through a
symlink, beside the old text match. The DELETE prompt
lists every operand that exists and one DELETE covers
them all. On `-c` it never asks: it refuses, exit 1,
and reads nothing.

config.rs: the unknown-directive message shows the
first 40 characters, not 40 bytes.

engine.rs: export and unset refuse a name the
environment cannot hold (empty, an `=`, a NUL) and a
value with a NUL: an error on stderr, status 1, the
shell keeps running.

Box prototype, uncommitted: the same scripts that
showed each finding on 6cff549c show it closed; the
controls are unchanged (`rm -rf $V/v` refused on -c,
`/bin/rm -rf` refused on -c, `rm file` removes,
`rm -rf /tmp/int372-none` exits 0, `rm -rf /` refused).
`cargo +1.88.0 test -p novashell`: 353 passed (340
plus 13).

Behaviour that changes beyond the five bugs, for
Christian to accept:
- `-c` refuses every rm -rf with a target that exists,
  scratch included (`nsh -c 'rm -rf /tmp/x'` with
  /tmp/x present), even from a terminal. Main asked
  into stdin: a pipe answered, /dev/null cancelled, a
  terminal let a person type DELETE.
- Interactive: `rm -rf /tmp/none /tmp/x` now asks
  DELETE for /tmp/x (main asked nothing because the
  first target was missing); the prompt shows every
  existing target.
- Interactive `/bin/rm -rf X` now also asks DELETE,
  and `/bin/rm -rf` of /, /home or repo source is
  blocked, as `rm -rf` already was.
- `cd zero && rm -rf engine` is blocked as repo source
  after the yes (main: yes, DELETE, removed).
- `find DIR -delete`, `env rm -rf`, `xargs rm -rf`,
  `rm -r -f` and `rm --recursive --force` are asked at
  the prompt and refused on -c unless every target is
  excused. `nsh -c "find . -name '*.orig' -delete"` is
  now refused.
- Spellings main excused that resolve elsewhere are
  asked: `rm -rf ./tmp/x`, a relative `foo/tmp/x`,
  `rm -rf /tmp x`, `rm -rf ./targetx`,
  `rm -rf target/../x`.
- The line-level check reads the first command only:
  `rm x # -rf` is not asked (main was, from the
  comment). A later `; rm -rf ...` is judged as its
  own segment, as on main.

## Limits
- In scope: novashell safety_guard.rs, exec.rs,
  config.rs, engine.rs; unit tests in safety_guard.rs
  and exec.rs.
- Out of scope: named as follow-ups: truth-pass
  findings 6 and on (lifecycle rows, history, secrets,
  exit status, banner 15-17); Core's Friday call
  (finding 31); zero-sandbox hardened (44); the banner;
  every other tool; a pty case in nsh-test (finding
  22). Spellings that still delete with no question on
  the prototype, measured on -c: `sh -c 'rm -rf X'`,
  `bash -c 'rm -rf X'`, `nice rm -rf X`,
  `nohup rm -rf X`, `timeout 5 rm -rf X`, `rm -r X`
  (no -f), `find X -exec rm -r {} +`, and other
  programs that delete (perl rmtree). Not decided
  here: a hard block for a parent of repo source
  (`rm -rf ~/0-core`, `cd ~/0-core && rm -rf zero`,
  which ask yes and DELETE, as on main); letting an
  existing /tmp or target dir skip DELETE.
- How deep: the guard and preexec rules for a
  recursive force delete, the -c DELETE door, the
  config message, export and unset names. No new
  policy tier, no table, no schema change.
- Stop and ask: if a change needs Core, Friday, a
  schema change, a new guard tier, or a change to when
  nsh asks or refuses for a command not named above.
- Done means: G1 through G4 below pass, the laptop
  included. A ticked gate with empty evidence does
  not complete.

## Success Criteria
- [ ] G1 red first: four int372_ tests in
      safety_guard.rs fail on main and nothing else
      changes. check() passes `rm -rf /tmp/int372-none
      /int372-victim/v` and `rm -r -f /int372-victim/v`;
      validate() panics on the accented line;
      try_export panics on `export =x`.
      ask: the four tests fail on main and nothing
      else changes
      ruling:
      evidence:
- [ ] G2 the fix: every target judged, rm by base
      name, DELETE over every existing target, -c
      never asks, config message by characters,
      export and unset refuse a bad name. 13 int372_
      tests pass (the four G1 tests unchanged, nine
      new); novashell 353 passed (340 on main plus
      13); clippy and rustfmt equal to main; new
      comments name INT-372; new lines ASCII except
      existing strings moved unchanged.
      ask: each finding closed in code and unit tests,
      and nothing else moved
      ruling:
      evidence:
- [ ] G3 box proof: the same -c and pty scripts on
      main and the branch, scratch HOME and ~/0-core
      under /tmp. Main shows The Problem; the branch
      refuses or blocks each case and keeps every
      victim; the controls match main.
      ask: the same scripts, main against branch,
      show the bug then the fix
      ruling:
      evidence:
- [ ] G4 laptop: novashell tests, doors and d as on
      main; a few guard lines checked on the laptop
      against a scratch dir under /tmp only. No real
      checkout or live state.db is used as a target.
      ask: the laptop agrees
      ruling:
      evidence:

## Job order
Jobs run on branch int-372 only. Agents never push to
main. Job I files this intent and adds the G1 tests
(no production change). Then G2 (the fix, one
commit). G3 is a proof with no commit. G4 is the
laptop.

## Versions
- novashell patch (6.2.3 to 6.2.4). The fix makes
  existing guard rules read what they were written to
  read and stops three panics; the -c refusal applies
  the rule challenge_gate already states. No new
  command, table or policy tier.
- Everything else: none.
