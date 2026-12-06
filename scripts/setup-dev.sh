#!/usr/bin/env sh
set -e
cd "$(dirname "$0")/.."

if command -v lefthook >/dev/null 2>&1; then
  lefthook install
  echo "Git hooks installed (pre-commit: cargo fmt, pre-push: rustfmt --check)."
elif command -v go >/dev/null 2>&1; then
  echo "lefthook not found; installing with: go install github.com/evilmartians/lefthook/v2@latest"
  go install github.com/evilmartians/lefthook/v2@latest
  if command -v lefthook >/dev/null 2>&1; then
    lefthook install
    echo "Git hooks installed."
  else
    echo "Install lefthook (ensure \"$(go env GOPATH 2>/dev/null || echo '$HOME/go')/bin\" is on PATH), then run: lefthook install"
    exit 1
  fi
else
  echo "Install lefthook: https://github.com/evilmartians/lefthook#install"
  echo "Then run: lefthook install"
  exit 1
fi