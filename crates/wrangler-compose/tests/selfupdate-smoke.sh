#!/usr/bin/env bash
# self update and skills smoke test (AC-023, DES-025). Builds nv and
# wrangler-compose with NV_RELEASE_BASE pointing at a local HTTP server that
# serves a fake release 9.9.9, then: --check changes nothing, update replaces
# wrangler-compose alone (nv is not added), replaces nv next to it too, a bad
# checksum replaces nothing, the latest version does nothing. Skills: HOME is a
# temporary folder; wrangler-compose and nv install one skill between them,
# and wrangler-compose's uninstall leaves nv's skill.
# Needs: cargo, python3, curl.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
WORK=$(mktemp -d)
PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
REL="$WORK/release"; mkdir -p "$REL"
TARGET=$(rustc -vV | sed -n 's/^host: //p')
export NV_LANG=en NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
NV_RELEASE_BASE="http://127.0.0.1:$PORT" CARGO_TARGET_DIR="$ROOT/target/selfupdate-smoke" \
  cargo build -q --manifest-path "$ROOT/Cargo.toml" -p nv -p wrangler-compose
BUILT="$ROOT/target/selfupdate-smoke/debug"
NOW=$("$BUILT/wrangler-compose" --version | awk '{print $2}')

for t in nv wrangler-compose; do
  printf '#!/bin/sh\necho "%s 9.9.9"\n' "$t" > "$REL/$t-$TARGET"
done
sums() { (cd "$REL" && shasum -a 256 nv-"$TARGET" wrangler-compose-"$TARGET" > SHA256SUMS); }
echo 9.9.9 > "$REL/VERSION"; sums
(cd "$REL" && exec python3 -m http.server "$PORT" --bind 127.0.0.1) >/dev/null 2>&1 &
SERVER=$!
trap 'kill $SERVER 2>/dev/null || true' EXIT
for _ in $(seq 1 50); do curl -s "http://127.0.0.1:$PORT/VERSION" >/dev/null && break; sleep 0.1; done
fail() { echo "FAIL: $*"; exit 1; }
fresh() { local d; d=$(mktemp -d); for t in "$@"; do cp "$BUILT/$t" "$d/"; done; echo "$d"; }

# --check says what is new and changes nothing.
D=$(fresh wrangler-compose)
before=$(shasum "$D/wrangler-compose")
out=$("$D/wrangler-compose" self update --check 2>&1) || fail "check: $out"
grep -q "9.9.9 is available (installed: $NOW)" <<<"$out" || fail "check message: $out"
[[ $(shasum "$D/wrangler-compose") == "$before" ]] || fail "check changed the file"

# wrangler-compose alone: replaced, before and after shown, nv not added.
out=$("$D/wrangler-compose" self update 2>&1) || fail "update alone: $out"
grep -q "updated .*wrangler-compose $NOW -> 9.9.9" <<<"$out" || fail "update message: $out"
[[ $("$D/wrangler-compose" --version) == "wrangler-compose 9.9.9" ]] || fail "not replaced"
[[ ! -e "$D/nv" ]] || fail "nv was added"
[[ -z $(ls "$D" | grep -v '^wrangler-compose$' || true) ]] || fail "left files: $(ls -a "$D")"

# With nv next to it, nv goes to the same version.
D=$(fresh wrangler-compose nv)
"$D/wrangler-compose" self update >/dev/null 2>&1 || fail "update with nv"
[[ $("$D/nv" --version) == "nv 9.9.9" ]] || fail "nv not replaced"
[[ $("$D/wrangler-compose" --version) == "wrangler-compose 9.9.9" ]] || fail "wrangler-compose not replaced"

# A checksum that does not match: nothing is replaced.
D=$(fresh wrangler-compose nv)
echo "0000000000000000000000000000000000000000000000000000000000000000  wrangler-compose-$TARGET" > "$REL/SHA256SUMS"
grep "nv-$TARGET" <(cd "$REL" && shasum -a 256 "nv-$TARGET") >> "$REL/SHA256SUMS"
out=$("$D/wrangler-compose" self update 2>&1) && fail "updated with a bad checksum"
grep -q 'nothing was replaced' <<<"$out" || fail "bad checksum message: $out"
[[ $("$D/wrangler-compose" --version) == "wrangler-compose $NOW" ]] || fail "replaced despite the checksum"
[[ $("$D/nv" --version) == "nv $NOW" ]] || fail "nv replaced despite the checksum"
sums

# Already the latest: nothing changes.
echo "$NOW" > "$REL/VERSION"
out=$("$D/wrangler-compose" self update 2>&1) || fail "latest: $out"
grep -q "$NOW is the latest version" <<<"$out" || fail "latest message: $out"

# Skills: one between the two tools; wrangler-compose removes only its own.
H=$(mktemp -d); mkdir "$H/.claude"
export HOME=$H USERPROFILE=$H
out=$("$BUILT/wrangler-compose" install skill 2>&1) || fail "install skill: $out"
for d in "$H/.claude/skills" "$H/.agents/skills"; do
  [[ -f "$d/wrangler-compose/SKILL.md" && -f "$d/wrangler-compose/.nv-managed" ]] || fail "skill not in $d"
done
grep -q "installed skill wrangler-compose for Claude Code" <<<"$out" || fail "install message: $out"
"$BUILT/nv" install skill >/dev/null 2>&1 || fail "nv install skill"
"$BUILT/wrangler-compose" install skill >/dev/null 2>&1 || fail "install skill again"
[[ $(ls "$H/.claude/skills") == $'nv\nwrangler-compose' ]] || fail "skills: $(ls -a "$H/.claude/skills")"
cmp -s "$H/.claude/skills/wrangler-compose/SKILL.md" "$ROOT/crates/wrangler-compose/skill/SKILL.md" || fail "skill text"
out=$("$BUILT/wrangler-compose" uninstall skill 2>&1) || fail "uninstall: $out"
[[ ! -e "$H/.claude/skills/wrangler-compose" && ! -e "$H/.agents/skills/wrangler-compose" ]] || fail "skill left"
[[ -f "$H/.claude/skills/nv/SKILL.md" ]] || fail "nv's skill was removed"
echo "selfupdate smoke: ok"
