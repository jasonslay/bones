#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
BASE_URL="${BONES_E2E_URL:-http://127.0.0.1:18080}"
MAIN_REF="${BONES_MAIN_REF:-origin/main}"

if ! git rev-parse --verify "${MAIN_REF}^{commit}" >/dev/null 2>&1; then
  git fetch --no-tags --depth=1 origin main
  MAIN_REF="origin/main"
fi

cp web/app.js /tmp/bones-pr-app.js
restore_app_js() {
  if [[ -f /tmp/bones-pr-app.js ]]; then
    cp /tmp/bones-pr-app.js web/app.js
  fi
}
trap restore_app_js EXIT

echo "== PR client hardening markers =="
grep -q 'connectEpoch' web/app.js
grep -q 'requireSend' web/app.js
grep -q 'armCreateWatchdog' web/app.js

echo "== PR client: returning-user happy path =="
node tests/e2e/returning-user-create.mjs

git show "${MAIN_REF}:web/app.js" > web/app.js

echo "== origin/main client: returning-user happy path =="
node tests/e2e/returning-user-create.mjs

if grep -q 'armCreateWatchdog' web/app.js; then
  echo "origin/main unexpectedly includes armCreateWatchdog"
  exit 1
fi

restore_app_js
trap - EXIT
echo "compare-main-client ok"