#!/usr/bin/env bash
# What wrangler-compose relies on in nv (REQ-013, AC-013, DES-013). If this
# fails, wrangler-compose breaks too: change both in the same version.
#   nv run: puts dependencies in from package-lock.json only when they differ,
#           keeps stdout for the command, returns its exit code
#   nv --version: one line "nv <x.y.z>"
# Needs: nv built in $BIN, network for npm and Node the first time.
set -euo pipefail
BIN=${BIN:?set BIN to the folder holding nv}
NV="$BIN/nv"
HERE=$(cd "$(dirname "$0")" && pwd)
export NV_LANG=en
W=$(mktemp -d); cd "$W"
cp "$HERE/../../wrangler-compose/tests/fixture/.node-version" .
printf '{"name":"contract","private":true}\n' > package.json
fail() { echo "FAIL: $*"; exit 1; }
"$NV" run npm install --no-audit --no-fund ms@2.1.3 >/dev/null 2>&1 || fail "npm install"

# Dependencies that differ from the lockfile are put in first, then only once.
rm -rf node_modules
err=$("$NV" run node -e 0 2>&1 >/dev/null) || fail "run after removing node_modules"
grep -q 'installing dependencies from package-lock.json' <<<"$err" || fail "not synced: $err"
[[ -f node_modules/ms/package.json ]] || fail "ms not installed"
err=$("$NV" run node -e 0 2>&1 >/dev/null) || fail "second run"
grep -q 'installing' <<<"$err" && fail "synced again: $err"

# stdout is the command's alone, even while nv installs.
rm -rf node_modules
out=$("$NV" run node -e "process.stdout.write('x')" 2>/dev/null)
[[ "$out" == x ]] || fail "stdout: [$out]"

# The command's exit code comes back.
set +e; "$NV" run node -e "process.exit(3)" 2>/dev/null; code=$?; set -e
[[ $code == 3 ]] || fail "exit code $code"

# nv --version: one line, "nv <x.y.z>".
v=$("$NV" --version)
[[ "$v" =~ ^nv\ [0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "version: [$v]"
echo "wrangler-compose contract: ok"
