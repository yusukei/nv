#!/usr/bin/env bash
# Runner smoke test (AC-019, AC-022, DES-024): wrangler-compose without nv.
# wrangler-compose sits alone in a folder and only node/npm are on PATH: the
# dependencies are put in from package-lock.json, build / local up / ps / down
# and a remote --dry-run up / up against the fake Cloudflare API work, and the
# login hint names no nv command. Then: an old nv next to it stops, nv on PATH
# is used, and with neither nv nor node it stops.
# Needs: nv and wrangler-compose built side by side in $BIN, curl, python3, script.
set -euo pipefail
BIN=${BIN:?set BIN to the folder holding nv and wrangler-compose}
HERE=$(cd "$(dirname "$0")" && pwd)
WORK=$(mktemp -d)
cp -R "$HERE/fixture/." "$WORK/"
cd "$WORK"
git init -q .
echo 'STRIPE_KEY=sk_test_local' > .env.local
printf 'STRIPE_KEY=sk_test_remote\nCLOUDFLARE_ACCOUNT_ID=acc\n' > .env.staging
# A Worker folder with its own package.json gets its dependencies too.
printf '{"name":"api","private":true}\n' > api/package.json

# A Node that nv did not put on PATH: nv's own, reached directly.
NODE_DIR=$("$BIN/nv" run node -e 'process.stdout.write(require("path").dirname(process.execPath))')
ALONE=$(mktemp -d)
cp "$BIN/wrangler-compose" "$ALONE/"
WC="$ALONE/wrangler-compose"
SYS=/usr/bin:/bin:/usr/sbin:/sbin
export PATH="$ALONE:$NODE_DIR:$SYS" NV_LANG=en
export NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
command -v nv >/dev/null && { echo "FAIL: nv is on PATH"; exit 1; }
npm install --no-audit --no-fund >/dev/null
(cd api && npm install --no-audit --no-fund >/dev/null)

FAKE=
trap '"$WC" --env local down >/dev/null 2>&1 || true; [[ -n $FAKE ]] && kill "$FAKE" 2>/dev/null || true' EXIT
fail() { echo "FAIL: $*"; tail -30 up.out 2>/dev/null || true; exit 1; }

# Dependencies come from package-lock.json, and only when they differ.
rm -rf node_modules api/node_modules
out=$("$WC" --env local build 2>&1) || fail "build without nv: $out"
grep -q 'installing dependencies from package-lock.json' <<<"$out" || fail "no install: $out"
[[ -d node_modules/wrangler ]] || fail "wrangler not installed"
[[ -f api/node_modules/.wrangler-compose-sync ]] || fail "worker folder not synced"
out=$("$WC" --env local build 2>&1) || fail "second build: $out"
grep -q 'installing dependencies' <<<"$out" && fail "installed again: $out"
echo stale > node_modules/.wrangler-compose-sync
out=$("$WC" --env local build 2>&1) || fail "build after stale stamp: $out"
grep -q 'installing dependencies from package-lock.json' <<<"$out" || fail "stale stamp not noticed: $out"

# Local up, ps, down.
"$WC" --env local up > up.out 2>&1 &
for _ in $(seq 1 180); do grep -q 'running locally' up.out && break; sleep 1; done
grep -q 'running locally' up.out || fail "up did not start"
web=$(curl -fsS localhost:8787/) || fail "web did not answer"
[[ "$web" == web* ]] || fail "web: $web"
"$WC" --env local ps | grep -q 'running' || fail "ps"
"$WC" --env local down >/dev/null 2>&1 || fail "down"

# Not logged in: the hint names no nv command.
NOHOME=$(mktemp -d)
out=$(HOME=$NOHOME XDG_CONFIG_HOME=$NOHOME "$WC" --env staging --dry-run up 2>&1) && fail "ran without a login"
grep -q 'npx wrangler login' <<<"$out" || fail "login hint: $out"
grep -q 'nv run' <<<"$out" && fail "nv in the hint: $out"

# Remote --dry-run up and up against the fake Cloudflare API.
PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
python3 "$HERE/fake-cloudflare.py" "$PORT" 2> api.log &
FAKE=$!
for _ in $(seq 1 50); do curl -s "http://127.0.0.1:$PORT/" >/dev/null && break; sleep 0.1; done
export CLOUDFLARE_API_BASE_URL="http://127.0.0.1:$PORT/client/v4" CLOUDFLARE_API_TOKEN=fake
out=$("$WC" --env staging --dry-run up 2>&1) || fail "remote dry run: $out"
grep -q '+ create     Worker shop--staging--api' <<<"$out" || fail "remote plan: $out"
if [[ $(uname) == Darwin ]]; then
  out=$({ printf 'staging\n'; sleep 3; } | script -q /dev/null "$WC" --env staging up 2>&1)
else
  out=$(printf 'staging\n' | script -qec "$WC --env staging up" /dev/null 2>&1)
fi
grep -q 'deployed to environment staging' <<<"$out" || fail "remote up: $out"
unset CLOUDFLARE_API_TOKEN

# nv on PATH is used: its hint names nv.
PATHNV=$(mktemp -d); cp "$BIN/nv" "$PATHNV/"
out=$(PATH="$ALONE:$PATHNV:$SYS" HOME=$NOHOME XDG_CONFIG_HOME=$NOHOME "$WC" --env staging --dry-run up 2>&1) && fail "ran without a login (nv on PATH)"
grep -q 'nv run wrangler login' <<<"$out" || fail "nv on PATH not used: $out"

# An nv next to it that is too old stops everything.
printf '#!/bin/sh\necho "nv 0.1.0"\n' > "$ALONE/nv"; chmod +x "$ALONE/nv"
out=$("$WC" --env local build 2>&1) && fail "ran with an old nv"
grep -q '0.1.0' <<<"$out" && grep -q '0.1.21' <<<"$out" || fail "old nv message: $out"
rm "$ALONE/nv"

# Neither nv nor node: stops and says what to install.
out=$(PATH="$ALONE:$SYS" "$WC" --env local build 2>&1) && fail "ran without node"
grep -qi 'install nv or Node' <<<"$out" || fail "no-node message: $out"
echo "runner smoke: ok"
