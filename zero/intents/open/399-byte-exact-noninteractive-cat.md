---
id: 399
date: 2026-12-14
type: future
title: "Byte-exact noninteractive cat"
status: in-progress
tags: [nsh, regression, compatibility]
format: 3
---

## Vision
NovaShell preserves byte-exact command output in noninteractive execution while retaining its interactive presentation capabilities.

## The Problem
Native cat incorrectly applies presentation behavior to noninteractive output. Eight isolated experiments established seven failures and one pass. The existing trimmed-output test helper conceals newline-related defects.

## The Solution
Introduce permanent byte-exact regression tests before correcting native cat. Separate presentation from data processing. Preserve existing pipeline behavior and interactive rendering.

## Limits
- In scope: native cat, execution routing, byte-exact regression coverage.
- Out of scope: unrelated parser, history, integrity and rendering changes.
- How deep: establish RED, implement correction, establish GREEN, independently verify.
- Stop and ask: unexpected failures, scope expansion, conflicting working-tree changes or deployment risks.
- Done means: every mandatory gate satisfied with recorded evidence.

## Success Criteria

- [x] G0 — Reproduce byte-output defects.
      ask: Are the failures reproducible against a verified binary?
      ruling: Seven FAIL, one PASS, zero UNKNOWN.
      evidence: ~/AI/logs/nsh-cat-red-x0rwh4ui/result.json; binary integrity True.

- [ ] G1 — Establish permanent RED regression coverage.
      ask: Do the eight byte-exact tests reproduce the observed behavior?
      ruling:
      evidence:

- [ ] G2 — Correct noninteractive cat.
      ask: Are file contents preserved exactly, including binary data and multiple files?
      ruling:
      evidence:

- [ ] G3 — Preserve interactive presentation.
      ask: Does interactive rendering retain its intended behavior?
      ruling:
      evidence:

- [ ] G4 — Full regression verification.
      ask: Do all mandatory tests pass without unresolved regressions?
      ruling:
      evidence:

- [ ] G5 — Independent verification.
      ask: Has an independent reviewer verified the implementation and evidence?
      ruling:
      evidence:

- [ ] G6 — Deployment verification.
      ask: Does the deployed binary match the verified build and pass operational checks?
      ruling:
      evidence:

- [ ] G7 — Seal, trace and knowledge retention.
      ask: Are the changes, evidence and engineering lessons permanently traceable?
      ruling:
      evidence:

