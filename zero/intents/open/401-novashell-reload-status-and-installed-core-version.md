---
id: 401
date: 2026-12-17
type: fix
title: "NovaShell reload status and installed Core version"
status: in-progress
tags: [fix, bugfix]
format: 3
---

## Vision
Tell Christian when the current shell session can continue and identify the installed Core version separately.

## The Problem
After shipping only Core, reload correctly found the same nsh executable and still advised shipping first. This gives the user an unnecessary next step.

## The Solution
Keep the existing device and inode comparison. On a match, show a compact NovaShell reload heading, running shell version, installed Core version and session guidance. Read the deployed Core version directly with a bounded local check. On missing, malformed, slow or failed results, show unknown. Preserve the target path for diagnostics. Respect terminal color settings and plain output.

## Limits
- In scope: The current-build reload response, independent version observation and regression tests.
- Out of scope: Shipping, changing exec behavior, session storage, Friday, the welcome banner and other commands.
- How deep: Use existing Rust and project facilities. Keep successful no-op status and avoid side effects.
- Stop and ask: The version check would write persistent data, require elevated access or change reload semantics.
- Done means: Christian accepts evidence for every gate including deployed behavior.

## Success Criteria
- [ ] G0 - Capture the existing same-build output and a failing regression test before editing production code.
      ask:
      ruling:
      evidence:

- [ ] G1 - Show both versions from their respective sources and explain that the session can continue without shipping.
      ask:
      ruling:
      evidence:

- [ ] G2 - Prove unavailable, invalid and timed-out Core checks remain unknown and leave the shell responsive.
      ask:
      ruling:
      evidence:

- [ ] G3 - Verify plain and colored output, narrow terminals, target path visibility and no control codes in captured plain output.
      ask:
      ruling:
      evidence:

- [ ] G4 - Verify same-build reload preserves the session and different-build and failed exec behavior remains unchanged.
      ask:
      ruling:
      evidence:

- [ ] G5 - Review the exact diff and Seal. Run relevant unit and terminal tests, doors and Doctor.
      ask:
      ruling:
      evidence:

- [ ] G6 - Verify the deployed shell and Core independently on the laptop, then confirm the approved reload presentation and clean repository.
      ask:
      ruling:
      evidence:

