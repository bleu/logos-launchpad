#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT
printf '{}\n' > "$fixture/launchpad.json"
cp packages/lez-compat/idl/compat.json "$fixture/compat.json"
if bash verify/check-idl.sh --schema-dir "$fixture" > "$fixture/output" 2>&1; then
  printf 'application-idl-drift: accepted stale application schema\n' >&2
  exit 1
fi
grep -q 'launchpad IDL is stale' "$fixture/output"
printf 'application-idl-drift: stale application schema is rejected\n'
