---
id: 400
date: 2026-12-16
type: fix
title: "Close four stale findings without a fix: F-0001, F-0021, F-0053 and F-0062"
status: in-progress
tags: [fix, bugfix, findings, ledger]
format: 3
---

## Vision
The findings ledger tells the truth about F-0001, F-0021, F-0053 and F-0062. Each describes a state that no longer exists at 1a0b9070, so each is closed through its own record field closed_without_fix, with the reason and the evidence. None is marked fixed, because no commit fixed it.

## The Problem
Checked 2026-12-16 on origin/main 1a0b9070. core bug list reads 203 findings: 42 open, 156 solved, 5 closed.
- F-0001 says one copy of INT-249 remains in planned/. zero/intents/planned/ does not exist; f0415b3e (INT-313 stage 4) moved live intents to open/, and INT-249 is cancelled in closed.tsv on 2026-12-12.
- F-0021 says the contradiction count reads planned intents as active. friday_arch/mod.rs:156 counts zero_core::ledger::with_status("in-progress") since dc6dd7d8.
- F-0053 says cancel leaves the intent file behind. cancel_intent finds the file through folders::ACTIVE, which is open only (intent/mod.rs:5967), and close_file stages the removal and the closed.tsv row.
- F-0062 says cistart looks in planned/ and future/. cistart finds the intent through folders::PENDING, which is open only (folders.rs:18, intent/mod.rs:1447).

## The Solution
One ledger commit changes only the closed_without_fix line of F-0001, F-0021, F-0053 and F-0062, through the reviewed fpatch plan with Seal bfc19e51a6dc355f. Each line carries its reason and the evidence read at 1a0b9070. The commit carries Intent: INT-400, Seal: bfc19e51a6dc355f and Refs: for the four findings, and no Fixes: trailer. The close changes no crate version: cicomplete 400 --skip-bumps.

## Limits
- In scope: the closed_without_fix line of zero/intents/findings/F-0001.md, F-0021.md, F-0053.md and F-0062.md; this intent; the gate evidence recorded in this intent.
- Out of scope: F-0178, which stays open because non-reproduction is not proof of correction; F-0092, F-0093 and F-0142, whose historical fix attribution is held (B1); every other finding; code, tests and crate versions; the INT-398 and INT-399 documents.
- How deep: the smallest ledger change that records the four closures truthfully. No redesign of the ledger.
- Stop and ask: if the fpatch plan Seal is not bfc19e51a6dc355f; if a finding record changed since 1a0b9070; if the ledger counts after the commit are not 203 findings, 38 open, 156 solved, 9 closed; if F-0178 does not stay open.
- Done means: the four records are closed without a fix, the ledger reads 38 open, 156 solved, 9 closed, F-0178 is open, and every gate below is ticked with recorded evidence.

## Success Criteria
- [x] G1 the four stale closures. The closed_without_fix line of F-0001, F-0021, F-0053 and F-0062 carries its reason, applied by the fpatch plan with Seal bfc19e51a6dc355f, and no other line changes.
      ask: Are exactly the four records closed without a fix, each with its reason?
      ruling: confirmed on the laptop
      evidence: the A2 commit changed only the closed_without_fix line of F-0001, F-0021, F-0053 and F-0062, applied by the fpatch plan with Seal bfc19e51a6dc355f; the records hash to ced9216828ca9ce5, dcd8781fab6c4b94, 0ce553e7f535a7d4 and b9af48f6e00db248

- [x] G2 the ledger after the commit. core bug list reads 203 findings: 38 open, 156 solved, 9 closed, and F-0178 reads open.
      ask: Does the ledger show the four closures and keep F-0178 open?
      ruling: confirmed on the laptop
      evidence: after the A2 commit, core bug list reads 203 findings: 38 open, 156 solved, 9 closed, 0 unknown, and core bug show F-0178 reads state open

- [x] G3 the ledger is valid. core intent validate reports every intent valid, and core intent seals check reports the INT-400 commits intact.
      ask: Do validate and the seal check pass?
      ruling: confirmed on the laptop
      evidence: after the A2 commit, core intent validate reports all 69 intents valid, and core intent seals check reports the A2 commit intact
