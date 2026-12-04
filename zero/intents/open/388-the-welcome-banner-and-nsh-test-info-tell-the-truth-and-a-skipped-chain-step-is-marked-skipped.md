---
id: 388
date: 2026-12-03
type: fix
title: "the welcome banner tells the truth when git cannot answer, the digest counts tools not rows, session mode uses the same health, a skipped chain step is marked skipped, nsh-test --info names all ten categories, and the build warning only appears when a newer nsh was built"
status: planned
tags: [banner, nsh-test, novashell, findings]
depends_on: [386]
fixes: [F-0136, F-0137, F-0138, F-0186, F-0187, F-0188]
format: 3
---

## Vision
The welcome banner, the digest and nsh-test --info say only what they measured.
A skipped step in a chain is marked skipped. A warning appears only when
there is something to do.

## The Problem
Re-checked 2026-12-03 on origin/main f7ce614a4ef22e448f08ff374f6a62605f0a89b2
(novashell 6.2.7, nsh-test 2.4.0). INT-386 must be on main before this
branch starts, because F-0136 to F-0138 and the free ids F-0186 to F-0188
are filed by INT-386 (truth-pass 15 to 17, then the next free id).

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
   differ only because shipping strips the binary, there is no warning.
   To be filed as F-0186.

5. In an `&&` chain of more than two parts, nsh prints a
   `[n/m]` header for every part, then may skip the command
   (zero/shell/novashell/src/main.rs:2303-2308 prints the header;
   :2332-2334 is `chain_skips` and `continue`). After a failed step,
   later parts still show `[3/4]` and `[4/4]` as if they ran.
   Measured on the laptop 2026-12-03 (t659u): `ls` is eza, `--full-time`
   exited 2, and the next two headers still printed. To be filed as F-0187.

6. `nsh-test --info` counts unique categories from the case list
   (zero/shell/nsh-test/src/main.rs:8344-8348), not from
   `Category::all()` (main.rs:50-63, ten names). `all_tests()` has
   cases in eight of those ten: Signals and Performance are declared
   and have no case. So `--info` prints "326 cases in 8 categories"
   while help and `--coverage` list ten. INT-385 fixed the stored
   last-run sentence and `--coverage`; `--info` was out of scope of
   INT-387. To be filed as F-0188.

## The Solution
1. File F-0186, F-0187 and F-0188 (J-file), after INT-386 is on main
   so those ids are free. found_by INT-388, found_on 2026-12-03.
2. nsh-test (J1 red, J2 fix). `--info` reports `Category::all().len()`
   (10) and lists the ten names. The header warning is shown only when
   the built `target/release/nsh` is newer than the one under test;
   the text is "you built a newer nsh than the one installed -- run: ship nsh".
   Paths, times and sizes go in `--info`. No warning when the installed
   binary is newer or the bytes differ only because shipping strips it.
   Red tests first.
3. Welcome banner and digest (J3 red, J4 fix). When either git call
   fails, print "git unknown", never "clean and pushed". The digest
   counts distinct tools from the newest audit run only. Session mode
   uses the same health source as the banner; if health is unknown,
   the mode line does not say "Health advisory". Red tests first.
4. Chain display (in the same J3/J4, same crate). A skipped part is
   printed as skipped (for example `[3/4] skipped`), never as a bare
   header that looks like it ran. Red tests first.
5. Process. Each job that fixes a listed finding commits with
   `--trailer "Fixes: F-NNNN"`.

## Limits
- In scope: zero/shell/novashell/src/main.rs, digest.rs, session.rs
  and tests; zero/shell/nsh-test/src/banner.rs, src/main.rs and tests;
  three new finding records F-0186 to F-0188; and the novashell and
  nsh-test version rows at close.

- Out of scope: filing or marking any other finding; changing how
  health is measured; fetching origin/main for the banner; the audit
  writer in core (only the digest count); cases, exit codes and stored
  nsh-test results; d, doors, zero-gate, core (except the three
  records); themes; and the bump rule proposal (later).

- How deep: make the six lies true. Not a redesign of the banner.

- Stop and ask: if "newer" cannot be decided honestly (missing times,
  or a strip that looks like a new build), if the newest audit run
  cannot be named, or if a record id would collide.

- Done means: G1 to G3, G10 and G11 pass, the laptop included. A
  ticked gate with empty evidence does not complete.

## Success Criteria
- [ ] G1 nsh-test --info names all ten categories, and the build
      warning appears only when the built binary is newer, with the
      agreed text, and the comparison detail is in --info. Red first.
      ruling:
      evidence:
      ask: --info is true, and the warning is only actionable

- [ ] G2 the banner and digest tell the truth (F-0136, F-0137, F-0138).
      git unknown when git cannot answer; the digest counts distinct
      tools from the newest run; session mode uses the same health
      as the banner. Red first.
      ruling:
      evidence:
      ask: no healthy default when the measurement failed

- [ ] G3 a skipped && step is marked skipped (F-0187). Red first.
      ruling:
      evidence:
      ask: a failed step does not look like the later ones ran

- [ ] G10 box proof, no commit: env -i, scratch HOME and ledger;
      the red tests then green; a chain that stops still marks the
      later steps skipped; --info prints 10 categories; clippy and
      rustfmt not above main. No live state.db. No push.
      ruling:
      evidence:
      ask: nothing a user can see changed except the lines named

- [ ] G11 laptop: plain cargo (never cargo +toolchain); nsh-test
      --info; the warning case; a four-part && chain that fails at
      step 2; the banner after a failed git; and d. Then this intent
      closes with no trailer refusal.
      ruling:
      evidence:
      ask: the laptop agrees

## Job order
Job I files this intent and the three records on branch int-388
(hyphen), after INT-386 is on main. J1 (nsh-test red) and J3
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
