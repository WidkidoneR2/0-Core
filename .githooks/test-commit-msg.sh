#!/usr/bin/env bash
# INT-306: the commit-msg hook. Not a zero-gate stage. cargo test -p core runs
# g5_commit_msg_hook, which runs this. A message with no Intent: is left alone.
# A message with Intent: INT-xxx and no Seal: of 16 lowercase hex is refused,
# unless it carries Release:, and that exemption is printed.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
hook="$root/.githooks/commit-msg"
if [[ ! -x "$hook" ]]; then
    echo "REFUSE: $hook is not an executable hook" >&2
    exit 1
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

one() {
    local name=$1 expect=$2 needle=$3 body=$4
    local f="$tmp/$name"
    printf '%s' "$body" > "$f"
    local before after err rc
    before=$(cat "$f")
    set +e
    err=$("$hook" "$f" 2>&1)
    rc=$?
    set -e
    after=$(cat "$f")
    if [[ "$before" != "$after" ]]; then
        echo "REFUSE: $name: the hook rewrote the message" >&2
        exit 1
    fi
    if [[ "$rc" != "$expect" ]]; then
        echo "REFUSE: $name: exit $rc, wanted $expect" >&2
        printf '%s\n' "$err" >&2
        exit 1
    fi
    if [[ -n "$needle" && "$err" != *"$needle"* ]]; then
        echo "REFUSE: $name: output did not contain: $needle" >&2
        printf '%s\n' "$err" >&2
        exit 1
    fi
    if [[ -z "$needle" && -n "$err" ]]; then
        echo "REFUSE: $name: expected no output, got:" >&2
        printf '%s\n' "$err" >&2
        exit 1
    fi
    echo "ok $name"
}

one no-intent 0 "" "just a subject
"
one prose 0 "" "mentioned

The prose names Intent: INT-9 but not as a trailer line.
"
one subject-only 0 "" "Intent: INT-306
"
# INT-398 D1: the subject is never a trailer and never counted, with or without a body.
one subject-with-body 0 "" "Intent: INT-306

body text
"
one not-an-id 1 "refused:" "fix

Intent: not-an-id
"
one numeric 1 "refused:" "fix

Intent: 398
"
one empty 1 "refused:" "fix

Intent:
"
one mixed 1 "refused:" "fix

Intent: INT-398
Intent: junk
Seal: 0123456789abcdef
"
one duplicate-seal 1 "refused:" "fix

Intent: INT-398
Seal: 0123456789abcdef
Seal: fedcba9876543210
Release: nsh 1.2.3
"
# INT-398 R1. An Intent: line git does not read as a trailer is refused.
one divider 1 "outside the trailer block" "fix

Intent: INT-398
Seal: fedcba9876543210

---
notes after a divider
"
one divider-tight 1 "outside the trailer block" "fix

Intent: INT-398
Seal: fedcba9876543210
---
notes
"
one split-paragraph 1 "outside the trailer block" "fix

Intent: 397

Seal: 5afe370f7dd21dde
"
one later-paragraph 1 "outside the trailer block" "fix

Intent: INT-398
Seal: fedcba9876543210

Note: x
"
one prose-block 1 "outside the trailer block" "fix

prose one
prose two
prose three
prose four
Intent: INT-398
"
# INT-398 Y5. What must still pass, and key case.
one comma-list 0 "" "fix

Intent: INT-1, INT-2
Seal: 0123456789abcdef
"
one lowercase-key 0 "" "fix

intent: INT-5
Seal: 0123456789abcdef
"
one uppercase-key-bare 1 "refused:" "fix

INTENT: 398
Seal: 0123456789abcdef
"
nbsp=$'\302\240'
one nbsp 1 "refused:" "fix

Intent: INT-398${nbsp}
Seal: 0123456789abcdef
"
one no-seal 1 "refused:" "fix

Intent: INT-306
"
one uppercase 1 "refused:" "fix

Intent: INT-306
Seal: 0123456789ABCDEF
"
one short 1 "refused:" "fix

Intent: INT-306
Seal: 0123456789abcde
"
one sealed 0 "" "fix

Intent: INT-306
Seal: 0123456789abcdef
"
one release 0 "release exemption used" "INT-295: complete; nsh 5.3.12

Intent: INT-295
Release: nsh 5.3.12, nsh-test 2.0.15
"
one release-and-seal 0 "release exemption used" "bump

Intent: INT-9
Seal: 0123456789abcdef
Release: nsh 1.2.3
"
# INT-386. A sealed message that names F-NNNN needs Fixes: or Refs: for that id.
one fixes-for-the-id 0 "" "see F-0001

Intent: INT-386
Seal: aab56e82efbc134a
Fixes: F-0001
"
one refs-for-the-id 0 "" "see F-0001

Intent: INT-386
Seal: aab56e82efbc134a
Refs: F-0001
"
one different-id 1 "Fixes: F-0001" "see F-0001

Intent: INT-386
Seal: aab56e82efbc134a
Fixes: F-0002
"
one prose-mention 1 "Fixes: F-0001" "see F-0001 in the body

Intent: INT-386
Seal: aab56e82efbc134a
"
one not-tokens 0 "" "see F-12345 and XF-0012

Intent: INT-386
Seal: aab56e82efbc134a
"
one fixes-line-only 0 "" "the subject names nothing

Intent: INT-386
Seal: aab56e82efbc134a
Fixes: F-0001
"
one no-intent-mention 0 "" "see F-0001

"
one release-with-mention 0 "release exemption used" "see F-0001

Intent: INT-386
Release: nsh 1.2.3
"

# The refusal says what to add.
f="$tmp/says-what"
printf '%s' "fix

Intent: INT-306
" > "$f"
set +e
err=$("$hook" "$f" 2>&1)
rc=$?
set -e
if [[ "$rc" != 1 || "$err" != *"Seal:"* || "$err" != *"Release:"* ]]; then
    echo "REFUSE: the refusal does not say to add Seal: or Release:" >&2
    printf '%s\n' "$err" >&2
    exit 1
fi
echo "ok says-what"

# INT-398 R2. A scan that fails must refuse with its own message; a legitimate zero still passes.
# Failures are simulated with a PATH shim in front of the real tools, or a count that is not a number.
shim() {
    local dir="$tmp/shim-$1"
    mkdir -p "$dir"
    printf '#!/bin/sh\necho "%s: simulated failure" >&2\nexit %s\n' "$1" "$2" > "$dir/$1"
    chmod +x "$dir/$1"
    printf '%s' "$dir"
}

scan() {
    local name=$1 expect=$2 needle=$3 body=$4 path=$5
    local f="$tmp/$name"
    printf '%s' "$body" > "$f"
    local err rc
    set +e
    err=$(PATH="$path" "$hook" "$f" 2>&1)
    rc=$?
    set -e
    if [[ "$rc" != "$expect" ]]; then
        echo "REFUSE: $name: exit $rc, wanted $expect" >&2
        printf '%s\n' "$err" >&2
        exit 1
    fi
    if [[ -n "$needle" && "$err" != *"$needle"* ]]; then
        echo "REFUSE: $name: output did not contain: $needle" >&2
        printf '%s\n' "$err" >&2
        exit 1
    fi
    echo "ok $name"
}

outside="fix

Intent: INT-306

Seal: 0123456789abcdef
"
sealed="fix

Intent: INT-306
Seal: 0123456789abcdef
"
plain="subject

body text
"
grep2=$(shim grep 2)
tail2=$(shim tail 2)
tail1=$(shim tail 1)
countbad="$tmp/shim-count"
mkdir -p "$countbad"
printf '#!/bin/sh\necho many\nexit 0\n' > "$countbad/grep"
chmod +x "$countbad/grep"

scan r2-zero-match 0 "" "$plain" "$PATH"
scan r2-zero-match-sealed 0 "" "$sealed" "$PATH"
scan r2-grep-fails-outside 1 "could not be counted" "$outside" "$grep2:$PATH"
scan r2-grep-fails-sealed 1 "could not be counted" "$sealed" "$grep2:$PATH"
scan r2-grep-fails-zero 1 "could not be counted" "$plain" "$grep2:$PATH"
scan r2-tail-fails-outside 1 "could not be read to count" "$outside" "$tail2:$PATH"
scan r2-tail-fails-zero 1 "could not be read to count" "$plain" "$tail1:$PATH"
scan r2-count-not-a-number 1 "could not be counted" "$sealed" "$countbad:$PATH"

# INT-398 R3. A failed finding-mention scan must refuse with its own message; valid behaviour is unchanged.
# The shim fails only grep -o calls, which only the INT-386 scan uses.
r3shim="$tmp/shim-r3"
mkdir -p "$r3shim"
printf '#!/bin/sh\nfor a in "$@"; do case "$a" in -o*) echo "grep: simulated failure" >&2; exit 2;; esac; done\nexec /usr/bin/grep "$@"\n' > "$r3shim/grep"
chmod +x "$r3shim/grep"

r3unmarked="see F-0001 in the body

Intent: INT-306
Seal: 0123456789abcdef
"
r3marked="see F-0001 in the body

Fixes: F-0001
Intent: INT-306
Seal: 0123456789abcdef
"
r3refs="see F-0001 in the body

Refs: F-0001
Intent: INT-306
Seal: 0123456789abcdef
"
r3none="no mention

Intent: INT-306
Seal: 0123456789abcdef
"

scan r3-unmarked-still-refused 1 "refused: F-0001" "$r3unmarked" "$PATH"
scan r3-fixes-still-passes 0 "" "$r3marked" "$PATH"
scan r3-refs-still-passes 0 "" "$r3refs" "$PATH"
scan r3-no-mention-still-passes 0 "" "$r3none" "$PATH"
scan r3-scan-fails-unmarked 1 "could not be scanned" "$r3unmarked" "$r3shim:$PATH"
scan r3-scan-fails-fixes 1 "could not be scanned" "$r3marked" "$r3shim:$PATH"
scan r3-scan-fails-refs 1 "could not be scanned" "$r3refs" "$r3shim:$PATH"
scan r3-scan-fails-no-mention 1 "could not be scanned" "$r3none" "$r3shim:$PATH"
echo "commit-msg ok"
