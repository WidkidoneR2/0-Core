---
id: 386
date: 2026-12-03
type: fix
title: "the findings screen turns green by itself: the truth-pass findings are filed, the ones already fixed are marked with their real fix commits, and a close refuses an intent that fixes a finding without saying so"
status: in-progress
tags: [findings, ledger, trace, cicomplete, commit-msg, process]
depends_on: []
format: 3
---

## Vision
When a finding is fixed, the findings screen shows it green
without anyone remembering to tell it. Every defect we fix is a
record on the screen, red while it is open. A fix that does not
name its finding cannot be closed, so the screen cannot fall
behind the work again.

## The Problem
Re-checked 2026-12-03 on origin/main
bc82ea57d03c0092ce4e5273d4158dc5cc554d9f (core 5.9.1). Christian
typed findings after INT-372 to INT-385 and nothing had turned
green. Measured on a scratch copy of main with a read-only
script and one box run of core bug list; no live state.db was
opened.

1. How the screen decides. zero/engine/src/domains/intent/
   findings_tui.rs paints a row Tone::Fixed (green) or
   Tone::Open (red); the tone comes from view.rs assemble, from
   state_of (trace.rs:130). A record is Fixed only when some
   commit on the checked-out branch carries a trailer
   "Fixes: F-NNNN" naming it: trace::trailers (trace.rs:61)
   runs git log with the Fixes trailer on HEAD, and a value is
   a finding only if it is exactly F- and four digits
   (is_finding_id, trace.rs:75; INT-300 R4). Fixed is never
   stored (findings.rs header). A record whose
   closed_without_fix is not "no" reads Closed and is painted
   red too (view.rs:205).

2. The records. zero/intents/findings holds 114 records,
   F-0001 to F-0121 with F-0081 to F-0087 absent (an id is
   never reused). 41 are Fixed; 73 are Open or Closed (69
   open, 3 closed with a stated reason, 1 with no closed
   field). The last commit with a Fixes trailer is f8c477f3
   of 2026-11-24 (INT-331). From 2026-11-25 to 2026-12-03 no
   commit carries one; INT-372 to INT-385 fixed many defects
   and added none.

3. The truth-pass findings were never filed. The 66 numbered
   findings of the 2026-12-03 truth pass (and the doctor-batch
   findings 50 to 65, a and 50-ver) exist only in notes and in
   the intent texts. No file in zero/intents/findings names
   them, so no trailer can point at them. Some are already
   records under another number: truth-pass 21 is F-0088, 47 is
   F-0061, 59 is F-0110. 64 are new (see tp-catalog.tsv and
   tp-to-f-map.tsv in the package; the first free id is F-0122).

4. Recent work did fix older records and nothing says so.
   Verified in the code on main, with the commit that did it
   (git log -S on the named line):
   - F-0069 goals, F-0070 prioritize, F-0071 tradeoffs, F-0072
     reaction, F-0073 snapshot: read_health returns Option, no
     made-up 95 (INT-379 J3 2d98ac58, J2 32de7aca, J5 1c69db4d,
     J4 33c42113; INT-378 J3 c8e4a056).
   - F-0061 the fmt gate no longer re-stages unstaged files:
     INT-382 J6 4b5f5a25.
   - F-0088 nsh-test builds on its own: INT-383 J2 a79cf925.
   That is 7 of the 73. The same reading shows records that
   are NOT fixed although a neighbour is: F-0074, F-0075,
   F-0076, F-0077 and F-0078 still carry unwrap_or(95) or
   unwrap_or(0) at the sites they name. So the count of the
   rest needs a per-record reading, not a guess; J2 does it.

5. Nothing forces the trailer. The commit-msg hook (.githooks/
   commit-msg, and commit_message_gate in trace.rs which must
   agree with it) checks only Intent and Seal. cicomplete
   (complete_intent, intent/mod.rs:3366) checks the gate
   boxes and the version decisions and never looks at
   findings. cistart does not list findings. A commit message
   may name F-0069 in prose and the screen still shows it red.

6. Precedent for marking after the fact: commit 54a6a008
   (2026-11-15), an empty commit whose subject lists "F-0089
   (7684d9d9), ..." and whose trailers are Fixes: F-0089 and
   five more. The screen then shows the fix date as the date of
   that ledger commit, and the real fix commit only in the
   subject. core intent seals check passes on a range with no
   Intent trailer (measured: "no commit in the range carries
   Intent:", exit 0).

## The Solution
1. File the truth-pass findings (J1). 64 new records,
   F-0122 to F-0185 in catalog order, written exactly as core
   intent find writes them (the same frontmatter), one commit,
   plus one non-record file zero/intents/findings/
   TRUTH-PASS-MAP.md (the reader ignores names that are not
   F-NNNN.md) mapping every truth-pass number to its F id,
   including the 3 existing ones. The old number stays in the
   text: what begins "[truth pass N]". Severity from the
   truth pass (H high, M medium, L low); found_by INT-386;
   found_on 2026-12-03; at filled from the notes where the
   catalog has none (28 unknown and 19 bare names today).
2. Verify before marking (J2, read only, no commit). For every
   Open record, old and new, J2 reads the named site on main
   and rules fixed, open or unclear, citing the file and line
   or the test, and for a fixed one the commit that fixed it
   (git log -S or -G, the intent branch commit, never a merge).
   The table goes to Eric, then Christian. Nothing is marked
   from old text.
3. Mark the fixed ones (J3). From the approved table, one empty
   commit per fixing intent, as 54a6a008 did: subject "ledger:
   Fixes trailers for F-NNNN (sha), ...", a Fixes: trailer for
   each, Intent: INT-386 and Seal. Run on a scratch ledger
   first: core bug list shows each as solved and core bug
   check reports no problem it did not report before.
4. Declare what an intent fixes (J4). Format 3 gains an
   optional frontmatter line fixes: [F-NNNN, ...]. cistart
   prints each declared finding with its severity and state.
   cicomplete refuses to close while a declared finding has no
   commit on the branch with its Fixes trailer, naming the
   finding and the trailer to add; it also refuses when a
   commit of the intent (one carrying Intent: INT-N) names
   a finding in its message with no Fixes: or Refs: trailer
   for it, naming the commit. Refs: is a new trailer meaning
   "mentions, does not fix"; it is never counted as a fix.
   The refusal is the same stop_close the gate check uses; no
   existing refusal is relaxed; nothing is skipped by a flag.
5. Refuse at commit time (J5). The commit-msg hook and
   commit_message_gate apply the same mention rule to the
   message being written, so the mistake is caught when it is
   made. The two must agree (the existing test runs the
   script).
6. Show it (J6, optional, see the questions). The detail
   screen already names the fixing commit and its seal
   (view.rs g7_detail_names_the_fixing_commit_and_the_seal);
   J6 adds the intent that commit belongs to. The list stays
   ID and Description as ruled; no column is added.
7. Process. The job template for every later intent says: a
   job that fixes a listed finding commits with --trailer
   "Fixes: F-NNNN".

## Limits
- In scope: zero/intents/findings (new records and
  TRUTH-PASS-MAP.md only), empty ledger commits, zero/engine/
  src/domains/intent/mod.rs, trace.rs, view.rs, bug.rs only
  as the checks below need, .githooks/commit-msg and its test,
  and the zero/engine version rows at close.

- Out of scope: editing or deleting any existing record;
  storing "fixed" in a record; changing how state_of decides;
  fixing any finding; the screen layout other than J6; the
  Intent and Seal rules; the pre-push seal check; novashell;
  any crate other than the core engine; and filing findings
  the truth pass did not number.

- How deep: file, verify, mark, and add two checks. Not a
  redesign of findings or of the ledger.

- Stop and ask: if a finding cannot be ruled from the code, if
  a fix commit cannot be named, if a record would collide with
  an existing id, if the mention rule refuses a commit that is
  not about a finding, or if cicomplete cannot read git.

- Done means: G1 to G5, G10 and G11 pass, the laptop included,
  and the findings screen on the laptop shows the verified
  fixes green. A ticked gate with empty evidence does not
  complete.

## Success Criteria
- [x] G1 the truth-pass findings are records (J1). 64 files
      F-0122 to F-0185, no existing file changed, the map
      names all 67 numbers, core bug check shows no problem
      kind it did not show before.
      ruling: confirmed on int-386 7e41968a
      evidence: J1 7e41968a: 64 records F-0122 to F-0185 and TRUTH-PASS-MAP.md added, no existing record changed; core bug check shows no new problem kind (1 missing-field, 18 no-location, same as main).
      ask: every truth-pass number is on the screen once

- [x] G2 the verification table (J2, no commit). Every Open
      record is ruled with a site, a test or a commit; no
      ruling rests on old text.
      ruling: confirmed with Christian, who approved the table line by line, no commit
      evidence: J2 table of 137 rows reviewed by Eric; the 27 FIXED rows approved by Christian on 2026-12-03, the 110 others stay open; table sha256 4415aafd4b846b0b447186b9b73de0c80a7c55d942b3a4964579a9ef97199132.
      ask: Christian approves the table line by line

- [x] G3 the fixed ones are marked (J3). Each approved fix
      has a ledger commit with its Fixes trailer and the real
      fix SHA in the subject; core bug list shows them
      solved; nothing else changed.
      ruling: confirmed on int-386 684f0cec
      evidence: J3 nine ledger commits 270e0489 to 684f0cec, empty, 27 Fixes trailers each with its real fix SHA in the subject; core bug list went from 134 open 41 solved 3 closed to 107 open 68 solved 3 closed; check kinds unchanged.
      ask: only verified fixes turned green

- [x] G4 close and start know the findings (J4). A declared
      finding without its trailer stops cicomplete; a commit
      that names a finding without Fixes: or Refs: stops it;
      cistart lists the declared findings; red first.
      ruling: confirmed on int-386 fb8a6eb3
      evidence: J4 fb8a6eb3 (11 int386 tests, core 533 pass): a declared finding without its trailer and an unmarked mention stop cicomplete, Refs never counts as a fix, no skip flag; red first on 6eb821d6 (5 of 7 fail); scratch close refused F-0042 unsolved and passed after the Fixes commit.
      ask: an intent cannot close and leave a finding red

- [x] G5 the commit-msg hook agrees (J5). The same mention
      rule at commit time; the script and commit_message_gate
      agree on every case of the test.
      ruling: confirmed on int-386 394a8fb4
      evidence: J5 394a8fb4 (core 541 pass, commit-msg test ok): the hook refuses a prose mention of F-0001 and passes with Refs or Fixes; red first on 9d103ba8 (2 of 8 gate tests fail).
      ask: the mistake is caught when it is made

- [x] G10 box proof, no commit: env -i, scratch HOME and
      ledger; the red tests then green, core bug list and
      check before and after the ledger commits on a scratch
      clone, a rehearsal of a close with and without the
      trailer, clippy and rustfmt not above main. No live
      state.db. No push.
      ruling: confirmed on the box on 03d12baa, no commit
      evidence: Box proof on 03d12baa, no commit: int386 tests red then green; core 541 passed against 522 on main; core findings piped 178 lines with no escape byte; clippy 783 on both trees; fmt differences preexisting and equal; no real state.db opened.
      ask: nothing a user can see changed except the lines
      named under The Solution

- [x] G11 laptop: plain cargo build of core, the tests, the
      findings screen after the merge showing the marked
      records green, and a close of this intent that itself
      needs no trailer refusal. Never cargo +toolchain.
      ruling: confirmed on the laptop on 03d12baa
      evidence: Laptop plain cargo 1.99.1 on 03d12baa: 19 int386 tests pass, core 541 pass, commit-msg ok, tests-ok; COUNTS-OK, CHECK-SAME-AS-MAIN-OK, MARKED-ROWS-OK, PIPED-FINDINGS-OK; d HEALTHY 100 percent, 27 of 27, 0 warnings.
      ask: the laptop agrees

## Job order
Job I files this intent on branch int-386 (hyphen), one
commit. J1 (records) and J2 (verification, no commit) may run
at once. J3 waits for the approved J2 table. J4 (engine) and
J5 (hook) touch different files and may run side by side with
J1 and J2; J6 only if Christian says yes. J10 is the box
proof. G11 is the laptop. Agents push branch int-386 only.
Eric reviews. Christian merges, seals, ships and runs d.

## Versions
Do not bump any crate on the branch. The close bump, to be
confirmed by Christian at close (running Block 0 approves this
plan), is core (the engine crate) minor 5.9.1 to 5.10.0: cistart
and cicomplete gain checks and Format 3 a line. Unchanged:
zero-core 1.6.0, novashell 6.2.7 (not touched, so cicomplete is
given no nsh decision), nsh-test 2.3.0 (2.3.1 if INT-384 closes
first), zero-gate 0.2.0 (0.3.0 if INT-384 closes first). The
hook is a script, not a crate. The close command is cicomplete
386 --bump core=minor, with the matching registry, README and
Cargo.lock rows (INT-287, INT-292).
