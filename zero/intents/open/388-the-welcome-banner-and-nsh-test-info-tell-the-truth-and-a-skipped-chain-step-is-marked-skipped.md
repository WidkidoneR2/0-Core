---
id: 388
date: 2026-12-03
type: fix
title: "the welcome banner tells the truth when git cannot answer, the digest counts tools not rows, session mode uses the same health, a skipped chain step is marked skipped, nsh-test --info names all ten categories, and the build warning only appears when a newer nsh was built"
status: in-progress
tags: [banner, nsh-test, novashell, findings, build, openssl]
depends_on: [386]
fixes: [F-0136, F-0137, F-0138, F-0186, F-0187, F-0188, F-0189, F-0190, F-0192, F-0193]
format: 3
---

## Vision
The welcome banner, the digest and nsh-test --info say only what they measured.
A skipped step in a chain is marked skipped, in a chain of two parts as
well. A warning appears only when there is something to do. The workspace
builds on the OpenSSL the laptop has and cargo prints no warning for our own
manifest.

## The Problem
Re-checked 2026-12-03 on origin/main f7ce614a4ef22e448f08ff374f6a62605f0a89b2
(novashell 6.2.7, nsh-test 2.4.0). INT-386 must be on main before this
branch starts, because F-0136 to F-0138 and the free ids F-0186 to F-0188
are filed by INT-386 (truth-pass 15 to 17, then the next free id).

AMENDED 2026-12-07 (Christian, t695 and t696) on origin/main
464605433f6b5bde3adb2ba561d181391e57322c, after jobs I and J1 to J4 were on
branch int-388 (tip 484ddc7d7c66a0caced33ba40627ad387fa6bf0e) and Eric had
reviewed them. The amendment adds items 7 to 10, drops the strip claim of
item 4 (laptop evidence, below), adds 2-part chains to item 5, and widens
the scope to Cargo.lock and the root Cargo.toml.

1. Banner "clean and pushed" when git cannot answer (truth pass 15,
   F-0136). zero/shell/novashell/src/main.rs:4571-4594: both
   `git status --porcelain` and `git rev-list --count origin/main..HEAD`
   use `.output().ok()` and `.unwrap_or(0)`. A failed git call becomes
   0 dirty and 0 ahead, and the banner prints "clean and pushed". Ahead
   is counted against the local origin/main ref, not a fetch of the remote.

2. Digest "N tools with audit score < 70" counts every audit row ever
   written, not tools (truth pass 16, F-0137).
   zero/shell/novashell/src/digest.rs:116-122 is
   `SELECT COUNT(*) FROM audit_scores WHERE score < 70`.
   zero/engine/src/domains/audit/mod.rs:582-588 appends one row per
   tool per run and never replaces. After k runs, one tool below 70
   counts k times.

3. Banner session mode and banner health read different sources
   (truth pass 17, F-0138). The health number comes from
   `core_integration::health()` at main.rs:4405 (the health-status
   file, zero/shell/novashell/src/core_integration.rs:167-179). The
   mode line comes from session.rs:183-198, the newest events row
   with domain=doctor and payload detail.health. When that row is
   missing, session.rs:196 treats it as Recovery, and session.rs:243
   prints "Health advisory" next to a banner that can say
   "health unknown".

4. nsh-test warns "the shell tested is not the last cargo build
   (same version, other bytes): ship nsh, or set NSH_BIN" whenever
   `target/release/nsh` and the tested binary differ in bytes
   (zero/shell/nsh-test/src/banner.rs:141-148, facts at
   main.rs:8346-8347). It does not say which is newer or whether
   anything needs doing. Christian asked for this wording, and only
   when the built binary is newer:
   "you built a newer nsh than the one installed -- run: ship nsh".
   The full comparison (paths, times, sizes) belongs behind
   `nsh-test --info`. If the installed binary is newer, or the two
   have the same bytes, there is no warning. To be filed as F-0186.
   CORRECTED 2026-12-07. The first draft and job J2 assumed shipping
   strips the installed binary, so a strip-only difference had to be
   excluded. That is false. Laptop evidence (t696u, 2026-12-07):
   ~/.local/bin/nsh is 10.0M, 2 Dec 21:57; target/release/nsh is 10.0M,
   3 Dec 12:18; `cmp` says they differ at byte 25. Same size, so nothing
   stripped either file; they differ because they are two builds. In the
   repo, zero/tools/ship/src/main.rs:137-150 installs with std::fs::copy
   and a rename, and no Cargo profile, script or ship code runs strip.
   J2's strip comparison (nsh-test main.rs, bytes_match_after_strip) is
   therefore built on a wrong premise, and it also copies the release
   binary to a predictable file name in the temp directory with
   std::fs::copy, which follows a planted symlink and overwrites its
   target, runs `strip` found through PATH, answers "differs" when the
   copy or the strip fails (so it can print the warning on a guess), and
   runs before the --info exit (so --info can write). It is removed, not
   repaired: no temp copy, no strip. The rule is a plain one: warn only
   when the built binary has a later modification time AND its bytes
   differ; when a time or a file cannot be read, say unknown and print no
   warning.

5. In an `&&` chain of more than two parts, nsh prints a
   `[n/m]` header for every part, then may skip the command
   (zero/shell/novashell/src/main.rs:2303-2308 prints the header;
   :2332-2334 is `chain_skips` and `continue`). After a failed step,
   later parts still show `[3/4]` and `[4/4]` as if they ran.
   Measured on the laptop 2026-12-03 (t659u): `ls` is eza, `--full-time`
   exited 2, and the next two headers still printed. To be filed as F-0187.
   Job J4 marks skipped parts in chains of three or more. A chain of two
   parts prints no `[n/m]` line at all, so `false && echo hi` does not say
   that `echo hi` was skipped (measured on the box 2026-12-07 on branch
   tip 484ddc7d: stdout empty, stderr only "exited 1"). Christian
   (t695, t696): a 2-part chain marks a skipped part too, so
   `false && echo hi` prints `  [2/2] skipped`. A single command prints
   nothing new. A 2-part chain whose parts all run prints exactly what it
   prints today. The mark goes to the same stream as the existing marks
   of longer chains (stdout; F-0105 already records that stream as a
   defect and is not touched here).

6. `nsh-test --info` counts unique categories from the case list
   (zero/shell/nsh-test/src/main.rs:8344-8348), not from
   `Category::all()` (main.rs:50-63, ten names). `all_tests()` has
   cases in eight of those ten: Signals and Performance are declared
   and have no case. So `--info` prints "326 cases in 8 categories"
   while help and `--coverage` list ten. INT-385 fixed the stored
   last-run sentence and `--coverage`; `--info` was out of scope of
   INT-387. To be filed as F-0188.

7. The workspace does not build on OpenSSL 4 (to be filed as F-0189,
   red, high). Omarchy 4.6 on the laptop has OpenSSL 4.1.1. Cargo.lock
   pins openssl-sys 0.9.111 (Cargo.lock:1686-1689), reached through git2
   0.18 (zero/tools/zero-git/Cargo.toml:16, zero/shell/novashell/Cargo.toml:33),
   libgit2-sys and libssh2-sys. openssl-sys 0.9.111 stops at its
   build script (build/main.rs:472, "only compatible with OpenSSL 1.0.2
   through 1.1.1, or 3") so `doors` fails: core and validate pass, shell
   and nsh-test fail (laptop, t692u 2026-12-07). Laptop proof of the
   remedy (t694u): `cargo update -p openssl-sys --precise 0.9.118`, then
   `doors` passes 4 of 4. openssl-sys 0.9.118's build script names
   OpenSSL 4.x as supported (build/main.rs:473). Remedy size on the box:
   Cargo.lock only, two lines (version and checksum). Not tested against
   OpenSSL 4 on the box, which has OpenSSL 3.

8. The root Cargo.toml has 18 unused entries, and cargo 1.99 and newer
   print 18 warnings on every command (to be filed as F-0190, yellow,
   low; Cargo.toml:12-42). Unused workspace dependencies (14): anyhow,
   chrono, clap, dirs, fontdue, regex, serde_json, smithay,
   smithay-client-toolkit, thiserror, tokio, wayland-client,
   wayland-protocols, wayland-protocols-wlr. Unused [workspace.package]
   fields (4): version 9.1.0, edition, authors, license. Every member
   Cargo.toml was read: the only `workspace = true` uses are libc, serde
   and toml (zero/tools/zero-core, zero/tools/zero-doctor), and no
   member inherits a [workspace.package] field. Verified on the box in a
   scratch worktree: with those 18 entries removed, cargo 1.100.1
   prints no manifest warning, Cargo.lock does not change, and the
   workspace builds. The doctor line "Rust Docs: 18 rustdoc warning(s)"
   on the laptop (cargo 1.99.1) is these 18, read from the summary line
   "workspace (manifest) generated 18 warnings". Core itself has no
   rustdoc warning. The doctor mislabels this (zero/tools/zero-doctor/
   src/probes/internals.rs:164): that is F-0191, out of scope here.

9. Eric's review of J2 and J4 found test and safety defects (the
   review of 2026-12-07): six tests are still named "does not yet" or
   "is not yet" although they pass, so a green test reads as a red
   one; two session tests read the real health-status file under the
   account cache directory, so they pass or fail with the machine they
   run on; several tests only search the source text for a word, and one
   passes because the word "strip" appears in a comment; one test
   asserts that the case list has exactly 8 categories, which breaks the
   day a Signals case is added; the --info category names are a
   hard-coded string that can drift from Category::all(); and the digest
   (digest.rs, the audit query) reads a query error as zero with
   `.unwrap_or(0)`, which prints nothing, the same class as F-0136.
   They belong to the same intent because they are the proof of its
   own findings. They are not new findings.

10. Record to file later, not fixed here: the doctor's Rust Docs check
   labels manifest warnings as rustdoc warnings (F-0191, yellow, low,
   zero/tools/zero-doctor/src/probes/internals.rs:161-164). The draft
   record is in the notes folder and is NOT part of this branch.

## The Solution
1. File F-0186, F-0187 and F-0188 (J-file), after INT-386 is on main
   so those ids are free. found_by INT-388, found_on 2026-12-03.
   Amendment (job J5): file F-0189 (high) and F-0190 (low), found_by
   INT-388, found_on 2026-12-07, in the same commit that amends this file.
2. nsh-test (J1 red, J2 fix). `--info` reports `Category::all().len()`
   (10) and lists the ten names. The header warning is shown only when
   the built `target/release/nsh` is newer than the one under test;
   the text is "you built a newer nsh than the one installed -- run: ship nsh".
   Paths, times and sizes go in `--info`, with the result of the
   comparison. No warning when the installed binary is newer or the
   bytes are the same. The strip comparison and its temp copy are
   removed (item 4); `--info` reads two files and writes nothing.
   Red tests first.
3. Welcome banner and digest (J3 red, J4 fix). When either git call
   fails, print "git unknown", never "clean and pushed". The digest
   counts distinct tools from the newest audit run only. Session mode
   uses the same health source as the banner; if health is unknown,
   the mode line does not say "Health advisory". Red tests first.
4. Chain display (in the same J3/J4, same crate). A skipped part is
   printed as skipped (for example `[3/4] skipped`), never as a bare
   header that looks like it ran. Amendment (job J6): in a 2-part chain
   a skipped part is printed as `  [2/2] skipped`; nothing else changes
   for 2-part chains, and a single command prints nothing new. The red
   test runs the built nsh with -c and a scratch HOME (an integration
   test of the novashell crate) and fails first.
5. Build (job J5, two commits, each one file). J5b: Cargo.lock only,
   openssl-sys 0.9.111 to 0.9.118 by
   `cargo update -p openssl-sys --precise 0.9.118`; no other package
   moves. J5c: the root Cargo.toml only; remove the 14 unused workspace
   dependencies and the whole [workspace.package] table, keep libc,
   serde and toml and the [workspace] keys; Cargo.lock does not change.
6. Honest tests and safe handling (job J6). Rename the six "not yet"
   tests to what they now prove. Make the two session tests independent
   of the real health-status file (the health is a parameter in the
   tests). Add behavioural tests where a test only searched the
   source text. Do not read a digest query error as zero. Replace the
   strip comparison as in item 4.
7. Process. Each job that fixes a listed finding commits with
   `--trailer "Fixes: F-NNNN"`. J5b carries `Fixes: F-0189`, J5c
   `Fixes: F-0190`. The J5 amendment commit and J6 commits carry the
   new seal (this plan's), the earlier commits keep the first seal.

## Limits
- In scope: zero/shell/novashell/src/main.rs, digest.rs, session.rs
  and tests (including a new zero/shell/novashell/tests directory);
  zero/shell/nsh-test/src/banner.rs, src/main.rs and tests; this
  intent file; five finding records, F-0186 to F-0190; Cargo.lock, the
  one openssl-sys entry only; the root Cargo.toml, the 18 unused
  entries only; and the novashell and nsh-test version rows at close.

- Out of scope: filing or marking any other finding (F-0191, the
  doctor Rust Docs label, is to be filed later and is not fixed here);
  changing how health is measured; fetching origin/main for the
  banner; the audit writer in core (only the digest count); cases,
  exit codes and stored nsh-test results; d, doors, zero-gate, core
  and zero-doctor (except the five records); the git2 feature change
  (default-features = false, a separate proposal); any other
  Cargo.lock or Cargo.toml change; the stream of the chain marks
  (F-0105); themes; and the bump rule proposal (later).

- How deep: make the six lies true. Not a redesign of the banner.

- Stop and ask: if "newer" cannot be decided honestly (missing
  times), if the newest audit run cannot be named, if a record id would
  collide, if `cargo update -p openssl-sys --precise 0.9.118` moves any
  other package, or if a member Cargo.toml uses an entry about to be
  removed from the root.

- Done means: G1 to G5, G10 and G11 pass, the laptop included. A
  ticked gate with empty evidence does not complete.

## Success Criteria
- [x] G1 nsh-test --info names all ten categories, and the build
      warning appears only when the built binary is newer and its
      bytes differ, with the agreed text, and the comparison detail
      and result are in --info. No strip, no temp copy, --info writes
      nothing. Red first.
      ruling: confirmed on int-388 1b1210bb, ed1cfa74, ff4c6b59 and 6ed4c6b4, red first in a3b5534f
      evidence: Laptop 2026-12-08 on f4fabfdc, cargo 1.100.1: nsh-test --info shows 326 cases in 10 categories with all ten names and the source, home, ledger, built, tested and compare lines (compare: built binary is newer and differs). The J7 test that --info creates nothing and leaves a ledger alone passes after the J8a fix, nsh-test 61 of 61. Box J10: red first, the compare cases follow the rule (warning only when the built nsh is newer and its bytes differ), no strip or temp copy is left.
      ask: --info is true, and the warning is only actionable

- [x] G2 the banner and digest tell the truth (F-0136, F-0137, F-0138).
      git unknown when git cannot answer; the digest counts distinct
      tools from the newest run; session mode uses the same health
      as the banner. Red first.
      ruling: confirmed on int-388 484ddc7d and ed1cfa74, red first in 22ef4aff
      evidence: Laptop 2026-12-08 on f4fabfdc: the banner started with GIT_DIR pointing at a missing folder shows git unknown, not clean and pushed. novashell 419 of 419 pass, among them the J3 red tests for the digest count and session health, now green. Box J10: red on J3, green on J4 and J6a.
      ask: no healthy default when the measurement failed

- [x] G3 a skipped && step is marked skipped, in a chain of two parts
      too: false && echo hi prints [2/2] skipped; a single command and
      a 2-part chain that runs print what they print today (F-0187).
      Red first.
      ruling: confirmed on int-388 484ddc7d and ed1cfa74, red first in 22ef4aff and ba6f273b
      evidence: Laptop 2026-12-08 on f4fabfdc: nsh -c false and echo hi prints [2/2] skipped. A 4-part chain that fails at step 2 prints [3/4] skipped and [4/4] skipped. int388_chain_marks 5 of 5 pass. Box J10: the 2-part test was red on 8c1c2c0d and green on ed1cfa74, and a 2-part chain that runs and a single command print what they printed before.
      ask: a failed step does not look like the later ones ran

- [x] G4 the build works on OpenSSL 4 and cargo prints no manifest
      warning (F-0189, F-0190): Cargo.lock differs from main in the
      openssl-sys entry only, the root Cargo.toml keeps only the three
      used workspace dependencies, and on the laptop doors passes 4 of
      4 and d no longer shows 18 rustdoc warnings. Proof is the laptop.
      ruling: confirmed on int-388 94f098d2, 8c1c2c0d, 6aa75833 and f4fabfdc. 6aa75833 also removed crossterm from zero-gen, beyond the 17 entries of amendment 2, accepted at close as a dependency proven unused (Close record)
      evidence: Laptop 2026-12-08 on f4fabfdc, OpenSSL 4, cargo 1.100.1: cargo build --locked --workspace --all-targets is clean with 0 warnings, doors 4 passed 0 failed, d Rust Docs clean with 0 warnings. Cargo.lock moves openssl-sys to 0.9.118 (94f098d2) and drops only the lock entries of the removed unused dependencies (6aa75833). The root Cargo.toml keeps libc, serde and toml (8c1c2c0d). zero-gen holds the secret in Zeroizing (f4fabfdc).
      ask: the laptop builds with its own OpenSSL, with no warning

- [x] G5 the tests tell the truth: the six renamed tests, the session
      tests independent of the real health file, behavioural tests
      instead of source-text ones, the digest error not read as zero.
      ruling: confirmed on int-388 ed1cfa74 and 6ed4c6b4
      evidence: Box J10 on ed1cfa74: the six not-yet tests are renamed, the session tests take health as a parameter, behavioural git_stdout and compare tests replace source-text ones, and a digest query error prints audit scores unknown. Laptop 2026-12-08 on f4fabfdc: core 541, novashell 419, int388_chain_marks 5, nsh-test 61 and zero-gen 1 all pass.
      ask: a green test means the behaviour, on any machine

- [x] G10 box proof, no commit: env -i, scratch HOME and ledger;
      the red tests then green; a chain that stops still marks the
      later steps skipped, 2-part chains included; --info prints 10
      categories and writes nothing; no strip or temp copy remains;
      the full nsh-test failure list equals origin/main's on the same
      box; clippy and rustfmt not above main. No live state.db. No push.
      ruling: confirmed on the box on f4fabfdc, no commit
      evidence: Box 2026-12-08, env -i, scratch HOME and ledger, no live state.db, no push. J10 on ed1cfa74 with cargo 1.88: red then green, chain marks, --info 10 categories, no strip or temp copy, full nsh-test failure list equal to main (20 and 20), clippy 267 on each, no new rustfmt diff. The --info cache write J10 found was removed in ff4c6b59. Recheck on f4fabfdc with cargo 1.100.1: build 0 warnings, novashell 419, int388_chain_marks 5, nsh-test 61, zero-gen 1, all pass.
      ask: nothing a user can see changed except the lines named

- [x] G11 laptop: plain cargo (never cargo +toolchain); doors on
      OpenSSL 4; nsh-test --info; the warning case; false && echo hi
      and a four-part && chain that fails at step 2; the banner after
      a failed git; and d with Rust Docs clean. Then this intent
      closes with no trailer refusal.
      ruling: confirmed on the laptop on f4fabfdc
      evidence: Laptop 2026-12-08 on f4fabfdc, plain cargo 1.100.1, OpenSSL 4: Block 1 tests-ok (build 0 warnings, core 541, novashell 419, int388_chain_marks 5, nsh-test 61, zero-gen 1 pass, git diff clean). doors 4 of 4. nsh-test --info 10 categories. false and echo hi gives [2/2] skipped, the 4-part chain gives [3/4] skipped and [4/4] skipped. The banner with a missing GIT_DIR shows git unknown. d HEALTHY 27 of 27, 0 warnings, 0 failed, Rust Docs 0 warnings, Intent Ledger all 77 valid.
      ask: the laptop agrees

## Job order
Job I filed this intent and the three records on branch int-388
(hyphen). J5 (amendment): commit 0 amends this file and files F-0189 and
F-0190, then J5b (Cargo.lock) and J5c (root Cargo.toml). J6: a red test
for the 2-part chain, then the code and test fixes. J1 (nsh-test red) and J3
(novashell red, G2 and G3) may run side by side: they touch
different crates. J2 waits for J1. J4 waits for J3. J10 is the box
proof. G11 is the laptop. Agents push branch int-388 only. Eric
reviews. Christian merges, seals, ships and runs d.

## Versions
Do not bump any crate on the branch. The close bump, to be
confirmed by Christian at close (running Block 0 approves this
plan), is novashell minor 6.2.7 to 6.3.0 (the banner, the digest
and the chain display) and nsh-test patch 2.4.0 to 2.4.1 (the
warning and --info count), with the matching registry, README and
Cargo.lock rows (INT-287, INT-292). Unchanged: core. The close
command is cicomplete 388 --bump novashell=minor --bump nsh-test=patch.

## Amendment 2

INT-388 amendment 2, asked for by Christian 2026-12-08 (t707u: clean
up all warnings and the test failed), replaces nothing of the first
plan (seal 0acbda46e905253e) or amendment 1 (seal e605887c7eab6ef9)
and adds to them. Origin/main is
464605433f6b5bde3adb2ba561d181391e57322c. Branch int-388 is at
ff4c6b59f53ae962120faee1582da234b926f0c1 (jobs I, J1 to J7 pushed;
Eric reviewed). Cause: the laptop has cargo 1.100.1, Eric's box proofs
used 1.88. On 1.100 (1) the J7 test
int388_info_creates_nothing_and_leaves_a_ledger_alone fails because it
looks for nsh one directory above the test binary, and cargo 1.100
keeps test binaries under target/debug/build/<crate>/<hash>; (2) cargo
prints 17 unused-dependency warnings in 11 member crates (F-0192,
low); (3) zero-gen lists zeroize and never wipes a secret (F-0193,
medium). Added to the scope: nsh-test main.rs, the test finds nsh by
walking up from the test binary to the first directory that holds it,
and says to build novashell when it is missing; the member Cargo.toml
files of core, nsh-test, db-browse, friday-chat, teach, zero-ade,
zero-context, zero-deadwood, zero-docs, zero-gen and zero-insightd,
removing only the 17 entries cargo 1.100 names, and the matching
Cargo.lock lines; zero-gen src/main.rs, the generated secret is held
in zeroize::Zeroizing so it is wiped after it is shown, and zeroize
stays. Job J8 commit 0 appends an amendment 2 note to the intent file
and files F-0192 and F-0193; J8a is the test fix; J8b is the 17
manifest removals and Cargo.lock; J8c is zero-gen zeroize. Every job
is checked with cargo 1.100 (stable) and 1.88, and the box proof is
redone with 1.100. G4 now also means cargo 1.100 prints no warning for
cargo build --workspace --all-targets. Versions at close: the first
plan's bumps stand (novashell minor, nsh-test patch) and zero-gen gets
a patch for the wipe; crates whose only change is a removed unused
manifest line are not bumped, their binaries behave the same. Agents
push branch int-388 only. Eric reviews. Christian merges, seals, ships
and runs doors and d on the laptop.

## Close record
Written at close on 2026-12-08 by Block C, which Christian runs.
Seals. Three sealed plans govern INT-388 and none replaces another. Each commit carries the Seal trailer of the plan it was made under, and at close that plan text is kept under refs/notes/seals on that commit, so core intent seals re-checks every one:
- first plan 0acbda46e905253e on 0cb0d4e6, a3b5534f, 22ef4aff, 1b1210bb, 484ddc7d (jobs I and J1 to J4);
- amendment 1 e605887c7eab6ef9 on 4bad4285, 94f098d2, 8c1c2c0d, ba6f273b, ed1cfa74, ff4c6b59 (J5 to J7);
- amendment 2 c0dd0304d46c155e on dd762f83, 6ed4c6b4, 6aa75833, f4fabfdc (J8) and on this record commit. The release commit carries Release: instead of Seal: and keeps the same note.
Out-of-plan change, accepted at close: 6aa75833 also removed crossterm from zero-gen, beyond the 17 entries amendment 2 names, and the comment line above clap in teach. zero-gen never used crossterm (no use in its source on main or on the branch) and cargo 1.100 named it unused once ratatui was gone. Behaviour does not change.
Front matter: fixes gains F-0192 and F-0193. Amendment 2 scoped both and their Fixes trailers are on 6aa75833 and f4fabfdc, but dd762f83 did not add them to fixes.
Versions at close (amendment 2): nsh minor 6.2.7 to 6.3.0, nsh-test patch 2.4.0 to 2.4.1, zero-gen patch 1.0.1 to 1.0.2. core, db-browse, friday-chat, teach, zero-ade, zero-context, zero-deadwood, zero-docs and zero-insightd lost only unused manifest lines and are recorded as skip.
