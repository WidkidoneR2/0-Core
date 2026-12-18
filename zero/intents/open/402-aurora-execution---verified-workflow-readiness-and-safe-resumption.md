---
id: 402
date: 2026-12-17
type: feature
title: "Aurora Execution - Verified Workflow Readiness and Safe Resumption"
status: in-progress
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
- [x] G0 - Record the manual baseline and failing fixtures for a repeated completion, an unrelated empty index and a successful commit with a missing note and six dirty files.
      ask: Accept the manual baseline and reproduced ambiguities?
      ruling: Accepted by Christian.
      evidence: INT402-G0.py SHA-256 b2bea1e8f02ce638a649ee59884b7618fd709121bb3cd1f641244ce71bb444d1. Five runs per synthetic case. Repeat 7 Git commands, median 12.2 ms. Unrelated empty index 6, 8.9 ms. Interrupted 6, 8.5 ms. Git subprocess wall time excludes setup and operator time. The first two gave identical cmp exit 1 and EOF. Six dirty paths looked identical before and after a successful commit with a missing note. Live checks unchanged.

- [x] G1 - Identify branch, HEAD, staged and unstaged paths, plan, commit, note and binary independently. Distinguish a release exemption from verified note bytes.
      ask: Accept the independent local evidence and Seal controls?
      ruling: Accepted by Christian.
      evidence: G1d trial 88b6d52b20a2e00c reproduced G1c dropping note evidence after a malformed Seal. All 8 Seal cases passed, including duplicate trailers and release controls. At 6d83fa3c the filing plan matched its note. The G5b plan differed at 6d83fa3c while the filing note stayed intact, then matched at f5338563. Running and installed Core hashes differed.

- [x] G2 - Repeat inspection after interruption. Preserve source, index, refs, notes and deployment. Never suggest repeating a verified commit. Identify unrelated changes without restoring them.
      ask: Accept the repeated interruption checks and path comparisons?
      ruling: Accepted by Christian.
      evidence: G2b trial 2c16b8266705cc1e checked 8 JSON and 4 plain reports before commit, with a missing note, after note attachment and after another edit. Six outside paths remained visible and overlap rose to one after the repeat edit. The missing-note report warned against recommitting. No fixture HOME writes observed during reports. On 8f1caf4f the original ledger was the sole unstaged path, outside the commit.

- [x] G3 - Vary source, HEAD, plan and binary separately. Explain which evidence is stale, what remains valid and which checks need repeating. Never infer permission from a previous result.
      ask: Accept the evidence comparisons and their limits?
      ruling: Accepted by Christian.
      evidence: G3 reproduced identical reports for different bytes at one dirty path. G3b distinguished both hashes. G3c trial 1f06439ffaccddb6 passed 22 additional reports covering prior input, source, plan, installed image, branch, notes and HEAD, including ignored prior advice. Changing plan whitespace left the note intact. A new HEAD required test and publication review. Matching executable bytes alone left deployment unknown.

- [x] G4 - Demonstrate useful local results offline without AI. Mark unobserved remote state unknown. Verify plain and narrow output, exit diagnostics and command count and elapsed time against G0.
      ask: Accept the measured cost and offline terminal behavior?
      ruling: Accepted by Christian.
      evidence: G4d release trial b2dee27d0d594629 used one local invocation per report. Repeat, empty and interrupted summary medians were 39.5, 31.2 and 39.0 ms versus G0 manual 7, 6 and 6 Git commands at 12.2, 8.9 and 8.5 ms. Fewer operator commands cost more wall time. Summary and details fit 80, 40 and 24 columns. Rendered, unavailable and usage exits were 0, 1 and 2. Remote remained unknown. No network isolation claimed.

- [x] G5 - Review the exact diff and Seal, run relevant tests, four doors and Doctor, and record warnings and the version decision.
      ask: Accept the reviewed implementation, documentation, warnings and Core minor bump decision?
      ruling: Accepted by Christian.
      evidence: G5b reproduced both G5 failures and passed numeric Intent and repository selection tests. Implementation f5338563 Seal f88234445d017305, formatted Git diff SHA-256 aeb1a0662b1e295d93d56efb788b180d966c31ac99ed03dcab5e3ed3425189b4. Six unrelated formatter edits were excluded, reproduced and backed up before linked checkout retirement. Linked hook warned of a missing local gate build. After integration Core, zero-docs and zero-gate built offline and locked. All four doors passed again with documentation edits. Doctor 26/27, only Git warned on uncommitted changes. Documentation 8f1caf4f Seal 17cf6f96b5b2efa8. Both Seals checked intact. Core minor planned from 5.13.3 to 5.14.0 for the new command. Deployment remains open.

- [x] G6 - Verify publication and Seal notes, compare the deployed artifact to its build, demonstrate the report on the laptop and confirm repository status.
      ask: Accept publication, deployed Core identity, readiness behavior and final checkout checks?
      ruling: Accepted by Christian.
      evidence: git ls-remote confirmed main cc080a6e82785cd619df441ab161bb0653704f94 and refs/notes/seals ae6d576e25be17b76942d8e9d70a24d38b89c588. Offline locked release build of Core and ship, then ship core --no-build installed only Core 5.13.3. cmp and SHA-256 matched release and installed Core bd804672e7a2ae420dab8443f9d576bc5ded809b011f1c1319ed36ba838bde9a. Direct and normal invocations of core intent readiness 402 with --plan and --details reported this running hash, an intact Seal 57805af92ca3e5ce and matching plan. Deployment was verified separately. Main clean, f5338563, 8f1caf4f and cc080a6e Seals intact, Doctor 27/27. A later version bump requires its own build and verification.

