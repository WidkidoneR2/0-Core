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
- [x] G0 - Capture the existing same-build output and a failing regression test before editing production code.
      ask: Accept the pre-change reproduction?
      ruling: Accepted by Christian.
      evidence: G0 before production edits. Installed 6cce0d015237 and debug 7855489668df both showed ship-first advice and omitted both version rows. INT401-G0.py returned RED with synthetic Core 9.8.7.

- [x] G1 - Show both versions from their respective sources and explain that the session can continue without shipping.
      ask: Accept the independent versions and session guidance?
      ruling: Accepted by Christian.
      evidence: G5g debug 24c794b8bb60 passed the same regression with NovaShell 6.6.1 and synthetic Core 9.8.7. G6b showed installed Core 5.13.3 and confirmed the current session can continue.

- [x] G2 - Prove unavailable, invalid and timed-out Core checks remain unknown and leave the shell responsive.
      ask: Accept the failure handling and responsiveness results?
      ruling: Accepted by Christian.
      evidence: G5g G2 passed 13/13 with 11 unknown results and two valid controls. The slow reply returned unknown in 261 ms. The shell continued and the recovery control reported 4.3.2.

- [x] G3 - Verify plain and colored output, narrow terminals, target path visibility and no control codes in captured plain output.
      ask: Accept the presentation including natural wrapping on narrow terminals?
      ruling: Accepted by Christian.
      evidence: G5g G3 passed 7/7. Pipe, NO_COLOR and dumb were plain. Colored output preserved text and path. One line exceeded 40 columns and five exceeded 24. G6b displayed the target path on the laptop.

- [x] G4 - Verify same-build reload preserves the session and different-build and failed exec behavior remains unchanged.
      ask: Accept the baseline and candidate session comparisons?
      ruling: Accepted by Christian.
      evidence: G5g G4 passed 6/6 private PTY runs, 3/3 comparisons. Same build retained the session with exit 0. Replacement retained PID and changed session. Failed exec retained session with error 1. All continued.

- [x] G5 - Review the exact diff and Seal. Run relevant unit and terminal tests, doors and Doctor.
      ask: Accept the reviewed change, four amendment plans and verification results?
      ruling: Accepted by Christian.
      evidence: 7d70f087 includes the approved five baseline formatting edits. Two-file diff SHA-256 40405816cc3d7189cda1f103849564023628ad5f74a3f2a1093bde3ee1892ee3. Seal da1ed8edf15849dc covers G5b. Commit body references G1, G5d and G5f. Three focused tests and 33 debug checks passed, including 6/6 shell fallback cases. G5j reproduced six unrelated formatter changes. G5k backed them up and restored all six. G5L verified both published refs. G6c confirmed intact trace, four doors passed and Doctor 27/27.

- [x] G6 - Verify the deployed shell and Core independently on the laptop, then confirm the approved reload presentation and clean repository.
      ask: Accept the deployed behavior, binary identities and clean checkout?
      ruling: Accepted by Christian.
      evidence: G6a-G6c on 7d70f087. Release and installed nsh matched byte for byte, SHA-256 3567d9e11cd8f5bc10cf789aca8c7521d5677ef458c3a6f94ee307dab83cece5. Installed Core unchanged, SHA-256 7258e5869f5ccb3fd00dedb88744426112d522cb54ee60f20a72507ae0a62474. After exec, reload showed NovaShell 6.6.1 already current, Core 5.13.3 installed, session guidance and /home/christian/.local/bin/nsh. Final status clean on main tracking origin/main.

