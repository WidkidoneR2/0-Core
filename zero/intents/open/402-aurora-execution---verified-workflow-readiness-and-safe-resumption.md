---
id: 402
date: 2026-12-17
type: feature
title: "Aurora Execution - Verified Workflow Readiness and Safe Resumption"
status: planned
tags: [feature, rust]
format: 3
---

## Vision
Let Christian see what succeeded, what remains unknown and which step is safe to consider next after an interruption.

## The Problem
A repeated INT-398 completion stopped at an empty index. In INT-401 the commit succeeded before verification stopped on six unrelated formatting changes. A generic exit code left the commit and Seal note states unclear.

## The Solution
Add a read-only Core readiness report for one intent. Inspect existing evidence for the plan, checkout, commit, Seal note, tests, publication and deployment. Show the evidence behind each conclusion and the next suggested command with its effects. Keep authorization with Christian. A matching hash alone cannot grant approval. INT-226 separately covers work without an intent.

## Limits
- In scope: Local inspection, concise terminal diagnostics, safe resumption guidance, stale evidence detection and repeatable verification.
- Out of scope: Running suggested actions, automatic retries, hook edits, global shell changes, new persistent storage, and changing release or approval rules.
- How deep: Reuse authoritative readers. Start with disposable fixtures. Mark missing or inaccessible evidence unknown and explain how to check it.
- Stop and ask: Verification requires privileges, persistent changes, a new approval mechanism or overwriting work.
- Done means: Christian accepts the evidence for all seven gates, including deployed behavior and measured workflow cost.

## Success Criteria
- [ ] G0 - Record the manual baseline and failing fixtures for a repeated completion, an unrelated empty index and a successful commit with a missing note and six dirty files.
      ask:
      ruling:
      evidence:

- [ ] G1 - Identify branch, HEAD, staged and unstaged paths, plan, commit, note and binary independently. Distinguish a release exemption from verified note bytes.
      ask:
      ruling:
      evidence:

- [ ] G2 - Repeat inspection after interruption. Preserve source, index, refs, notes and deployment. Never suggest repeating a verified commit. Identify unrelated changes without restoring them.
      ask:
      ruling:
      evidence:

- [ ] G3 - Vary source, HEAD, plan and binary separately. Explain which evidence is stale, what remains valid and which checks need repeating. Never infer permission from a previous result.
      ask:
      ruling:
      evidence:

- [ ] G4 - Demonstrate useful local results offline without AI. Mark unobserved remote state unknown. Verify plain and narrow output, exit diagnostics and command count and elapsed time against G0.
      ask:
      ruling:
      evidence:

- [ ] G5 - Review the exact diff and Seal, run relevant tests, four doors and Doctor, and record warnings and the version decision.
      ask:
      ruling:
      evidence:

- [ ] G6 - Verify publication and Seal notes, compare the deployed artifact to its build, demonstrate the report on the laptop and confirm repository status.
      ask:
      ruling:
      evidence:

