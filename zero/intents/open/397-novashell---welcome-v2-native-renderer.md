---
id: 397
date: 2026-12-13
type: feature
title: "NovaShell - Welcome V2 Native Renderer"
status: in-progress
tags: [feature, rust]
format: 3
---

## Vision

Build a beautiful, intelligent, responsive and verifiable native NovaShell welcome screen.

## The Problem

The existing welcome screen lacks a unified visual hierarchy. Presentation and data collection are intertwined, making layout testing difficult.

## The Solution

Separate native Rust presentation from existing authoritative data collection. Preserve session briefing timing, startup ordering and existing metrics. Use existing dependencies and compile-time version metadata.

## Limits

- In scope: Native welcome rendering, semantic colors, terminal width handling, plain text and regression tests.
- Out of scope: New wrappers, runtime dependencies, database migrations, prompt changes, new configuration settings and unrelated fixes.
- How deep: Welcome presentation and the minimum integration needed to preserve existing behavior.
- Stop and ask: Overlapping changes, conflicting contracts, new dependencies, scope expansion or failed verification.
- Done means: Reviewed native renderer, passing applicable tests, measured startup performance and verified deployed behavior.

## Success Criteria

- [ ] G0 — Existing owners, configuration, terminal capabilities and risk reviewed.
      ask: Record release evidence and remaining limitations.
      ruling: Reviewed existing collector and risk boundaries; terminal capability limitations remain.
      evidence: Source recon; zero/RISK.toml; existing startup order retained.

- [x] G1 — Native renderer separates presentation from collection.
      ask: Record release evidence and remaining limitations.
      ruling: Native presentation approved.
      evidence: Revision 5 Seal 5afe370f7dd21dde; main.rs SHA256 prefix 0ac43b95c660159c.

- [x] G2 — Unknown, stale, degraded and verified states remain truthful.
      ask: Record release evidence and remaining limitations.
      ruling: Preserve measured and unknown states; no claim of deployed suite verification.
      evidence: Health 96%; suite 343/343 recorded HEAD match; targeted tests 4/4.

- [ ] G3 — Narrow, standard, wide and plain-text rendering verified.
      ask: Record release evidence and remaining limitations.
      ruling: Header width and plain rendering tested; legacy briefing and terminal capability coverage incomplete.
      evidence: header_plain_width_and_control_safety and header_zero_width_preserves_truth_lines passed.

- [ ] G4 — Existing session timing, metrics, configuration and prompt preserved.
      ask: Record release evidence and remaining limitations.
      ruling: Preserve existing briefing timing and prompt; long-gap visual check outstanding.
      evidence: Debug welcome observed; duplicate briefing regression passed; 240 aliases, 4 settings.

- [ ] G5 — Startup performance measured before and after; regressions resolved.
      ask: Record release evidence and remaining limitations.
      ruling: Owner approved deferral of precise first-prompt latency.
      evidence: 10 runs each: baseline and candidate 523.6 ms combined startup/exit; memory 33.1 vs 33.0 MiB; live state and harness overhead.

- [ ] G6 — Independent review completed and findings resolved.
      ask: Record release evidence and remaining limitations.
      ruling: Owner approved INT-397-only deferral of independent certification; not a pass.
      evidence: Qwen review insufficient: /home/christian/AI/logs/int397-review.tW12HA/review.log; diff SHA256 4e4dbe79123dd09fa25adfad991ab233ca2a8e1975bef2e4e37c454cc5f50b04.

- [x] G7 — Debug tests, doors, Doctor, ship and deployed verification recorded.
      ask: Record release evidence and remaining limitations.
      ruling: Deployed and operationally verified; release exceptions remain documented.
      evidence: Commits be0f52b9 and d2fecf9a pushed; isolated optimized build zero warnings; 469 unit and 16 integration tests passed from home with NO_COLOR=1. Initial isolated run 467/469: timeline color sensitivity and scratch cwd sensitivity; neither test changed. Binary SHA256 d3ca4b2a02b8c1d1bc605ecd9775b45d873cadd1c4584c0d4d4248cf838a4d15 matched installed nsh. Ship 1 installed, 0 failed; reload displayed Welcome V2 and prompt. Post-deploy doors 4/4; Doctor 26/27, zero failures, Git advisory; integrity 100%, fingerprint a56683c54812378b.

## Outstanding verification and findings

- G3/G4: terminal capability, legacy briefing width, grapheme coverage and long-gap visual verification remain incomplete.
- G5/G6: owner-authorized deferrals above remain deferrals, not passes.
- Pager-associated terminal unresponsiveness and push-hook Intent detection anomaly remain unresolved; no root cause established.
- Isolated test sensitivities remain unresolved; no fresh matched baseline comparison performed.
