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

- [ ] G0 - Existing verification behavior established.
      ask:
      ruling:
      evidence:

- [ ] G1 - Regression tests reproduce the silent bypass.
      ask:
      ruling:
      evidence:

- [ ] G2 - Malformed Intent trailers rejected.
      ask:
      ruling:
      evidence:

- [ ] G3 - Ambiguous Seal trailers rejected.
      ask:
      ruling:
      evidence:

- [ ] G4 - Valid commits and legitimate exemptions preserved.
      ask:
      ruling:
      evidence:

- [ ] G5 - Independent review and applicable tests completed.
      ask:
      ruling:
      evidence:

- [ ] G6 - Corrected Core deployed and production verification completed.
      ask:
      ruling:
      evidence:

- [ ] G7 - Commit, Seal note and trace verified.
      ask:
      ruling:
      evidence:

