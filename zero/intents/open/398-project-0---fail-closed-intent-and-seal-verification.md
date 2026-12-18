---
id: 398
date: 2026-12-13
type: fix
title: "Project 0 - Fail-Closed Intent and Seal Verification"
status: in-progress
tags: [fix, bugfix]
format: 3
---

## Vision

Make Intent and Seal verification reliable and fail closed when governance evidence is malformed.

## The Problem

Commit 432f30ce carried a numeric Intent trailer and two Seal trailers. The range verifier silently skipped the commit because the Intent did not match the canonical INT- prefix.

## The Solution

Reproduce the defect with native Rust regression tests using real Git fixtures. Correct existing trailer validation and range verification without introducing another verification engine.

## Limits

- In scope: Intent and Seal trailer validation, existing verification paths and regression tests.
- Out of scope: Historical commit rewriting, historical evidence recovery, P0 numbering, Ledger redesign and unrelated working-tree changes.
- How deep: Smallest reliable native correction; preserve legitimate exemptions and commits without Intent trailers.
- Stop and ask: Conflicting governance rules, unexpected changes or scope expansion.
- Done means: Regression tests, independent review, deployment checks and canonical commit evidence verified.

## Success Criteria

- [x] G0 - Existing verification behavior established.
      ask: Accept the baseline behavior as established?
      ruling: Accepted by Christian on 2026-12-17.
      evidence: Parent d5c4fa80, zero/engine/src/domains/intent/trace.rs:1230-1232 skipped noncanonical Intent values. INT-398-review.md sections (a) and (c) document the historical bypass and baseline comparison.

- [x] G1 - Regression tests reproduce the silent bypass.
      ask: Accept the independent scratch reproduction and laptop regression checks?
      ruling: Accepted by Christian on 2026-12-17.
      evidence: INT-398-review.md sections (a) and (d) report int398_range_rejects_malformed_intent failing with baseline logic and passing on candidate 023291db (638 Core tests passed). Fixture used numeric Intent with one Seal. Laptop G6-2 steps 30-34 verified both real historical cases on the deployed correction.

- [x] G2 - Malformed Intent trailers rejected.
      ask: Accept the malformed Intent rejection evidence?
      ruling: Accepted by Christian on 2026-12-17.
      evidence: Laptop G6-2 steps 17-18 rejected Intent 398 with the exact malformed Intent diagnostic and exit 1. Steps 30-34 returned MalformedIntent and exit 1 for 432f30ce and 61274829.

- [x] G3 - Ambiguous Seal trailers rejected.
      ask: Accept the ambiguous Seal rejection evidence?
      ruling: Accepted by Christian on 2026-12-17.
      evidence: Laptop G6-2 steps 20-21 rejected two Seal trailers with the exact malformed or ambiguous Seal diagnostic and exit 1. Steps 25-28 passed all 49 hook cases.

- [x] G4 - Valid commits and legitimate exemptions preserved.
      ask: Accept preservation of valid inputs and legitimate exemptions?
      ruling: Accepted by Christian on 2026-12-17.
      evidence: INT-398-review.md section (c) reports unchanged verdicts for previously evaluated commits, including 59 release exemptions, on the initial candidate. Final d3154e08 trace.rs:1908,1997,2173 covers absent Intent and exemptions. Laptop G6-2 steps 23-24 accepted canonical input silently with exit 0 and step 41 passed the Core suite.

- [x] G5 - Independent review and applicable tests completed.
      ask: Accept the independent review together with the corrective evidence?
      ruling: Accepted by Christian on 2026-12-17.
      evidence: INT-398-review.md rejected candidate 023291db. Correction package v3 README and evidence/checks-v3.summary document R1-R3 red/green tests, 641 Core passes per toolchain and 49 hook passes. Final trace.rs:1266-1288 and .githooks/commit-msg address R1. Formatted v3 whole diff SHA-256 a608d6872f1808b10b348e557e88852e1e811033cf817304c2b331c53c098e09 matched the committed diff on the laptop, resolving Y1. Laptop G6-2 passed 49 hook tests and all four doors.

- [x] G6 - Corrected Core deployed and production verification completed.
      ask: Accept production deployment and verification?
      ruling: Accepted by Christian on 2026-12-17.
      evidence: 2026-12-17 laptop G6-1 steps 28-32 shipped Core 5.13.2. cmp passed with SHA-256 6c0f9429ac6431baa1e2ea520ded9941c57d53889e37084c5dc4b871b5f2af30 for both binaries. Separate nsh reload succeeded. G6-2 completed 43/43 steps, Doctor 27/27, doors 4/4 and clean final status.

- [x] G7 - Commit, Seal note and trace verified.
      ask: Accept the canonical commit, Seal note and trace?
      ruling: Accepted by Christian on 2026-12-17.
      evidence: Laptop G6-1 confirmed main and origin at d3154e08001f6dc497867e6967828cb9adb4d170. G6-2 steps 35-36 reported intact and traced Seal 8ba53271613b098d to INT-398. The 30488-byte plan and note share SHA-256 8ba53271613b098d5362c4ffea26756c105450677c488266fbd1a6d47a1a731a. Local and remote refs/notes/seals matched 1bdc84cb56e9de48374d80ab26429047cb655b5b.

