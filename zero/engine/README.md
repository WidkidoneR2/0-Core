# 🌲 core

## 📖 Description

The single Rust engine at the heart of Project 0 -- health, intent ledger, integrity, prediction, and Friday the reasoning layer, in one binary.

---

## 📝 Changelog

See [CHANGELOG.md](./CHANGELOG.md).

---

## Build

```sh
cargo build -p core
```

## Intent readiness

Inspect local workflow evidence with a positive numeric intent ID.
From the project root after the build above, try these examples.

```sh
./target/debug/core intent readiness 402
./target/debug/core intent readiness 402 --details
./target/debug/core intent readiness 402 --json
```

The summary identifies the latest matching commit and suggests a next step.
The command inspects the configured project checkout. Check the reported
branch and HEAD even when invoking it from a different working directory.

- `--details` shows paths, hashes and diagnostics. Use `--json` separately
  for machine-readable evidence.
- `--plan PATH` compares exact file bytes with the matching commit's note.
  A different plan can coexist with an intact note.
- `--previous PATH` compares selected fields with a saved readiness JSON
  report for the same intent. Previous advice carries no authority.
- Supply regular files up to 8 MiB each. Keep saved reports outside the
  checkout. Untracked contents are excluded from worktree hashing.
  Path overlap alone cannot establish ownership.

Exit 0 means a report rendered, even with a missing note. Exit 1 means
inspection failed. Invalid command usage exits 2. The report grants no
approval and leaves tests, remote state and deployment unknown.
See [resuming sealed work](../../docs/CONVENTIONS.md#resuming-sealed-work).

## Deploy

```sh
ship   # builds the release and deploys to ~/.local/bin
```
