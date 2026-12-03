---
id: 381
date: 2026-12-02
type: fix
title: "hardened runs with no seccomp filter or refuses when net is isolated, so the filter must apply with isolation, hardened must require net, hints must name policy-list, HOME must not invent a path, and the filter must refuse on any arch but x86_64"
status: in-progress
tags: [zero-sandbox, seccomp, tests]
depends_on: []
format: 3
---

## Vision
A command run under the hardened sandbox policy gets the
controls that policy names: a seccomp filter and an isolated
network, together. If a required control cannot be applied, the
run is refused with exit 3, unless the operator passes
--allow-degraded. A hint names the real command policy-list. The
tool does not invent /home/christian when HOME is unset. The
filter refuses on any architecture but x86_64 rather than
applying x86_64 syscall numbers elsewhere.

## The Problem
Re-checked 2026-12-02 on origin/main
a62490332635bd6fce140732192b190e87a052cd (core 5.9.1,
zero-core 1.6.0, novashell 6.2.7, zero-sandbox 3.0.4).
zero-sandbox was built with rustc 1.100.1 (cargo +stable): it
does not compile with rustc 1.88.0 on this commit (cgroup.rs 60,
E0277, PathBuf == str). Every test and every command ran with
env -i, a scratch HOME, a scratch XDG_STATE_HOME and a scratch
ZERO_STATE_DIR. Nothing under the laptop home was touched and no
live state.db was opened. This is the next doctor intent after
INT-380. It takes finding 44 (hardened and seccomp), finding 45
(the policy-list typo and the HOME fallback) and finding 65 (the
filter's syscall numbers on another arch), each re-checked
against this commit. Line numbers are on a6249033 in
zero/tools/zero-sandbox/src unless a path says otherwise.

Christian approved the fix on 2026-12-02: apply seccomp together
with network isolation, and make hardened require net too.

1. The hardened policy does not do what it claims (finding 44).
   zero/registry/sandbox-policies.toml 77 to 83: hardened has
   require = ["seccomp"], allow_net = false, and the description
   "Requires what it claims -- refuses rather than degrading".
   It is the only policy with a non-empty require. The other six
   (default, untrusted, network-tool, build, strict, devbox)
   have an empty require; untrusted and strict also have
   allow_net = false.
   main.rs 684: seccomp_enabled is true only if --isolate is
   seccomp or full. A policy require of seccomp does not set
   this flag.
   main.rs 676 to 681: network_isolated is true if --net-off,
   allow_net is false, or isolate is net or full.
   main.rs 706: apply_seccomp = seccomp_enabled &&
   !network_isolated.
   main.rs 707 to 713: if both are on, the run records
   "seccomp: not applied because network isolation is on
   (unresolved: the filter may block the syscalls unshare
   needs)" and does not apply the filter. The comment at 701 to
   705 leaves that incompatibility unresolved.
   main.rs 714 to 718: apply_filter(false) runs in the parent
   and is inherited. Success prints "Seccomp filter applied".
   main.rs 723 to 740: unmet is every degrade line whose text
   starts with a required name, so "seccomp" matches that drop
   message. If unmet is not empty and --allow-degraded was not
   passed, the tool prints REFUSED and exits 3; the command
   never runs. If seccomp was never attempted, it is not in the
   degrade list, so a require of seccomp is not unmet. That is
   the silent miss.
   main.rs 992 to 1001: a failed unshare refuses only when
   require contains "net". hardened does not list net, so a
   missing unshare falls back and runs with no isolation.
   Measured on a scratch HOME (probe: /proc/self/status Seccomp
   and /proc/net/dev; /sys/class/net still lists host ifaces
   after unshare --net on this kernel, so it is not the probe):
   - run --policy hardened, no isolate: exit 0, child Seccomp 0,
     only lo in /proc/net/dev, degraded empty. Required control
     never attempted. Network isolation did happen.
   - the same with --isolate seccomp or --isolate full: REFUSED,
     the drop message, exit 3. The command did not run.
   - the same with --isolate seccomp --allow-degraded: exit 0,
     Seccomp 0, the drop message in the report.
   - --isolate seccomp and no policy: filter applied, Seccomp 2,
     host net, exit 0.
   - After --isolate seccomp applied the filter, a child unshare
     --net --map-root-user, unshare --mount, and unshare --net
     --map-root-user --pid --fork --mount all succeeded, with
     Seccomp 2 still on. The non-strict filter (seccomp_filter.rs)
     blocks only 175, 313, 176, 169, 246 and 320. It does not
     block unshare (272), clone (56), clone3 (435) or mount
     (165). The drop is not a real incompatibility on this box.
   The other six policies never take the exit-3 gate for
   seccomp. --isolate full, or --net-off --isolate seccomp, or
   untrusted --isolate seccomp, drop the filter, print the
   degrade, and continue with exit 0.

2. Hints name a command that does not exist, and HOME falls back
   to a hardcoded path (finding 45).
   main.rs 122: the clap command is PolicyList, kebab-case
   policy-list (handler 1393).
   policy.rs 95, missing file: "Run: core sandbox policy list".
   policy.rs 111, unknown name: "run: zero-sandbox policy list".
   Measured: policy-list lists the seven policies, exit 0;
   policy list is an unrecognized subcommand, exit 2, and clap
   names policy-list in its tip; run --policy nosuch exits 3
   with the typo; a missing file exits 3 with the typo.
   main.rs 232 to 234: home() returns HOME, or
   "/home/christian" if unset. Used for the default --watch
   (553), snapshot and restore targets (1229, 1313), and path
   shortening (423, 434, 445). zero_core::paths::home() panics
   if HOME is unset, so a --policy run with HOME unset never
   uses this fallback (it panics in policy load). Measured:
   HOME unset, XDG_STATE_HOME still scratch, no --watch: exit 1,
   "Watch directory does not exist: /home/christian/0-core".
   /home/christian was not created on this box (the path does
   not exist here).

3. The filter accepts aarch64 and then uses x86_64 syscall
   numbers (finding 65). seccomp_filter.rs build_filter matches
   x86_64 and aarch64, and fills the rule map with x86_64
   numbers in both cases. This box and the laptop are x86_64, so
   the wrong arm is not hit today. The honest fix is to refuse
   on any arch but x86_64, with a test that does not depend on
   the host arch.

4. A compile break on the pinned toolchain. cgroup.rs 60,
   here == *"/sys/fs/cgroup", is E0277 on rustc 1.88.0 (can't
   compare PathBuf with str) and compiles on rustc 1.100.1.
   INT-380 left this out of scope. This intent takes it as its
   own small job so cargo +1.88.0 can check and test
   zero-sandbox. It is a compile fix only, not a behaviour
   change. This is a stated widening of the original three
   findings.

The suites: cargo +stable test -p zero-sandbox on main has 3
tests, all passing. cargo +1.88.0 test of zero-core, novashell,
core, db-browse, friday-chat, zero-daemon and zero-ade is 1038
tests; 1037 pass and 1 fails on this depth-1 clone
(zero-core ledger::tests::historical_list_covers_every_old_prefix_id_git_names,
"git did not name 180"). The same 1 failure is present on main
and after every job of this intent; it is a limit of the
shallow clone, not a change of this work. The laptop's full
repository is the place that test is expected to pass (G11).

## The Solution
1. A policy require that contains "seccomp" turns the filter
   on, the same as --isolate seccomp or full. The drop
   "seccomp not applied because network isolation is on" is
   removed. apply_seccomp is seccomp_enabled. apply_filter(false)
   stays; the filter is never switched to strict (strict blocks
   mount, which --isolate full uses). A real apply failure still
   degrades, and the exit-3 gate still refuses when a required
   control actually failed, unless --allow-degraded is passed.
2. hardened require = ["seccomp", "net"]. The unshare-fail
   path already refuses when "net" is required (main.rs 992 to
   1001). The description becomes "Requires seccomp and network
   isolation -- refuses rather than degrading". The doctor
   sandbox check counts name = lines in the policy file and
   still reports 7 policies active; the README table that says
   7 policies stays true. No other copy of the require list had
   to change.
3. policy.rs hints say "zero-sandbox policy-list". home()
   returns a Result and errors with "HOME environment variable
   must be set" if HOME is unset; default --watch, snapshot and
   restore use that Result. Path shortening uses shorten(),
   which leaves the path alone when HOME is unset, so a run
   that passed --watch does not panic at the report.
4. seccomp_filter.rs supports only x86_64. apply_filter returns
   Err on any other arch, naming the arch and that only x86_64
   is supported. A test hook (supported_arch / build_filter_for)
   checks aarch64, riscv64 and x86 without depending on the
   host arch.
5. cgroup.rs 60 compares here.as_path() with Path::new
   ("/sys/fs/cgroup"), so rustc 1.88.0 compiles the crate.

Tests are named int381_, 18 in all on the finished crate: 17 in
tests/int381_contract.rs (added in J1, tests only) and 1 unit
test in seccomp_filter.rs (arrives with J3, because it needs
the new hook). Of the 17 in J1, 5 pass on main and guard what
must not change, and 12 fail for the reason in The Problem.
They start the built binary with a scratch HOME, a scratch
XDG_STATE_HOME and a scratch ZERO_STATE_DIR, or they read
source, or they are a pure unit of the unmet prefix rule. They
never touch a real home or a live state.db. Every zero-sandbox
gate runs with cargo +stable (install rustc 1.100.1 with rustup
if it is missing). After J2, cargo +1.88.0 check and test of
zero-sandbox also run.

## Limits
- In scope: zero/tools/zero-sandbox/src (main.rs, policy.rs,
  seccomp_filter.rs, cgroup.rs),
  zero/tools/zero-sandbox/tests/int381_contract.rs, and
  zero/registry/sandbox-policies.toml.

- Out of scope: a strict seccomp filter, an aarch64 syscall
  table, bwrap, cgroup memory delegation, allow_env, applying
  seccomp in the child after unshare (the current parent-apply
  path was proven with unshare on this box; the laptop repeats
  it in G11), nsh-test, zero-doctor, the README or doctor count
  of 7 policies (still true), and versions other than the close
  bump under Versions.

- Out of scope: making the shallow-clone ledger test pass on
  this box (it needs a full git history; G11 on the laptop).

- How deep: the failing path of each finding and the proof
  that it cannot come back. Not a rewrite of the sandbox, of
  unshare, or of the policy file format.

- Stop and ask: if a fix needs a change to a Cargo.toml beyond
  the close bump, to a second crate, to apply_filter(true), or
  if a red test cannot be made to fail for the reason in The
  Problem.

- Done means: G1 through G11 below pass, the laptop included.
  A ticked gate with empty evidence does not complete.

## Success Criteria
- [x] G1 red first: tests only, no production change, 17 tests
      named int381_ in zero-sandbox tests/int381_contract.rs.
      cargo +stable test -p zero-sandbox -- int381: 5 passed,
      12 failed, each failure for the reason in The Problem.
      The whole crate: 8 passed, 12 failed (the 3 audit tests
      still pass). Main of this crate is 3 passed. cargo
      +1.88.0 check -p zero-sandbox still fails at cgroup.rs 60
      with E0277.
      ask: the red tests fail on main for the reason in The
      Problem, and nothing else changes
      ruling: confirmed on int-381 5f8a3435
      evidence: J1 red tests only, no production change. int381 tests 5 passed 12 failed, each failure for the reason in The Problem. Whole crate 8 passed 12 failed. Checked by Cursor and by Eric against the GitHub commit.
- [x] G2 cgroup.rs compiles with rustc 1.88.0. cargo +1.88.0
      check -p zero-sandbox succeeds. cargo +stable test -p
      zero-sandbox -- int381: still 5 passed, 12 failed. The
      whole crate: still 8 passed, 12 failed. cargo +1.88.0
      test -p zero-sandbox: 8 passed, 12 failed.
      ask: the pinned toolchain can build this crate
      ruling: confirmed on int-381 2ae1113a
      evidence: J2 cgroup.rs compares Path with Path. cargo 1.88.0 check -p zero-sandbox succeeds. int381 tests still 5 passed 12 failed, whole crate still 8 passed 12 failed. Cursor ran it on 1.88.0 and 1.100.1.
- [x] G3 the filter refuses any arch but x86_64. cargo +stable
      test -p zero-sandbox -- int381: 7 passed, 11 failed (the
      source test int381_filter_refuses_non_x86_64 now passes,
      and the unit test added in seccomp_filter.rs also passes).
      The whole crate: 10 passed, 11 failed.
      ask: aarch64 is not accepted with the x86_64 syscall list
      ruling: confirmed on int-381 e38ffd6f
      evidence: J3 the filter refuses any arch but x86_64. int381 tests 7 passed 11 failed, whole crate 10 passed 11 failed. The source test and the new unit test pass.
- [x] G4 the filter applies with network isolation, and a
      policy that requires seccomp turns it on. cargo +stable
      test -p zero-sandbox -- int381: 13 passed, 5 failed (the
      later hint, HOME, require-net and policy-show tests). The
      whole crate: 16 passed, 5 failed.
      ask: hardened without --isolate applies seccomp and
      isolates the network; --isolate full applies both
      ruling: confirmed on int-381 09d68bc2
      evidence: J4 the filter applies with network isolation and require seccomp turns it on. int381 tests 13 passed 5 failed, whole crate 16 passed 5 failed.
- [x] G5 hardened requires net. cargo +stable test -p
      zero-sandbox -- int381: 15 passed, 3 failed (the two
      hints and HOME). The whole crate: 18 passed, 3 failed.
      ask: a missing unshare under hardened exits 3, and
      policy-show lists seccomp and net
      ruling: confirmed on int-381 2e23e68a
      evidence: J5 hardened requires net. int381 tests 15 passed 3 failed, whole crate 18 passed 3 failed. A missing unshare under hardened exits 3.
- [x] G6 the hints name policy-list. cargo +stable test -p
      zero-sandbox -- int381: 17 passed, 1 failed (HOME). The
      whole crate: 20 passed, 1 failed.
      ask: a missing file or an unknown name tells the operator
      to run zero-sandbox policy-list
      ruling: confirmed on int-381 de008f1d
      evidence: J6 the hints name policy-list. int381 tests 17 passed 1 failed, whole crate 20 passed 1 failed.
- [x] G7 HOME does not fall back to a hardcoded path. cargo
      +stable test -p zero-sandbox -- int381: 18 passed, 0
      failed. The whole crate: 21 passed, 0 failed. cargo
      +1.88.0 test -p zero-sandbox: 21 passed, 0 failed.
      ask: with HOME unset the error says HOME must be set, and
      does not mention /home/christian
      ruling: confirmed on int-381 61c8e718
      evidence: J7 HOME has no hardcoded fallback. int381 tests 18 passed 0 failed, whole crate 21 passed 0 failed on 1.100.1 and on 1.88.0. Other crates 1038 passed 0 failed. clippy and rustfmt clean.
- [x] G10 box proof, no commit: with env -i, a scratch HOME, a
      scratch XDG_STATE_HOME and a scratch ZERO_STATE_DIR, never
      a live one. The 18 int381 tests (17 contract plus the J3
      unit test) pass 20 runs of 20. The 12 red tests fail on
      main. A built zero-sandbox on main and on the branch, each
      on a scratch HOME: --policy hardened (main: exit 0,
      Seccomp 0; branch: exit 0, Seccomp 2, only lo);
      --policy hardened --isolate seccomp or --isolate full
      (main: exit 3 and the drop message; branch: exit 0,
      Seccomp 2, only lo); --allow-degraded on that path (main:
      exit 0, Seccomp 0, drop recorded; branch: exit 0, Seccomp
      2); untrusted --isolate seccomp and default --isolate full
      (main: drop and Seccomp 0; branch: Seccomp 2); policy-list
      works on both; the typo policy list is exit 2 on both;
      unknown policy and missing file hints (main: policy list;
      branch: policy-list); HOME unset with no --watch (main:
      /home/christian/0-core, exit 1; branch: "HOME environment
      variable must be set", exit 1, no hardcoded path).
      cargo +stable clippy --all-targets -p zero-sandbox
      warnings for the crate are not above main (main: 0;
      branch: 0; shared workspace warnings are the same).
      rustfmt --check on the four rust files of the crate, and
      on the new test file, is clean on the branch; the three
      production files of main are already clean.
      ask: nothing a user can see changed except the lines
      named under The Solution
      ruling: confirmed on the box on 61c8e718, no commit
      evidence: Box proof on the tip with env -i and scratch HOME, no live state. 18 int381 tests pass 20 runs of 20, 12 fail on main. hardened without isolate: main Seccomp 0, branch Seccomp 2. hardened with isolate seccomp or full: main exit 3, branch exit 0 and Seccomp 2. policy-list hints and HOME unset message as designed. clippy 0 crate warnings on main and branch, rustfmt clean.
- [x] G11 laptop: cargo +stable test -p zero-sandbox (21
      passed), cargo +1.88.0 test -p zero-sandbox (21 passed;
      if 1.88.0 is missing, rustup toolchain install 1.88.0
      --profile minimal and rustup component add clippy), the
      same hardened, isolate-full and unshare-after-filter
      probes as G10 against the laptop kernel (Seccomp and
      /proc/net/dev, not /sys/class/net), cargo test -p
      zero-core -- historical_list_covers_every_old_prefix_id_git_names
      (this is the one test the box could not pass on a
      depth-1 clone), ship zero-sandbox, d. No live state.db
      repair.
      ask: the laptop agrees
      ruling: confirmed on the laptop on 61c8e718
      evidence: Laptop on 61c8e718 with the system cargo 1.99.1 and rustc 1.99.1, no rustup so no 1.88.0 run on the laptop. zero-sandbox 4 plus 17 passed 0 failed. Other crates 522 core, 3 db-browse, 405 nsh, 103 zero-core, 1 zero-daemon passed. The historical git names test passed. Probes on this kernel: hardened, hardened with isolate seccomp, hardened with isolate full, and unshare after the filter all exit 0 with Seccomp 2 and only lo. d 27 of 27 healthy. ship zero-sandbox follows at the close.

## Job order
Jobs run on branch int-381 only. Agents never push to main and
open no pull request. Job I files this intent and nothing
else. Then J1 (G1 red tests, no production change), J2 to J7
(G2 to G7, one commit each, in this order: J2 is the compile
fix, J3 changes only seccomp_filter.rs, J4 and J7 both change
main.rs so they run one after the other, and J5 and J6 each
touch a file no other job touches), J10 (G10, a proof with no
commit). G11 is the laptop.

## Versions
- zero-sandbox minor (3.0.4 to 3.1.0): hardened now applies
  seccomp and requires net, --isolate full applies the filter,
  and a non-x86_64 host is refused. That is a contract change,
  not only a crash fix. To be confirmed by Christian at close.
  The registry row in zero/registry/tools.toml, the row in
  zero/tools/README.md and Cargo.lock move with Cargo.toml
  (INT-287, INT-292), which is what cicomplete with
  --bump zero-sandbox=minor does.

- Everything else: none. core stays 5.9.1, zero-core 1.6.0,
  novashell 6.2.7, db-browse 2.1.3, friday-chat 2.1.5,
  zero-daemon 5.0.2, zero-ade 1.0.3, nsh-test 2.2.9 and
  zero-doctor 1.1.1.
