#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"


check_rejected() {
  local output
  if output="$(bash "$root/verify/demo-standalone.sh" 2>&1)"; then
    printf 'invalid LEZ source accepted\n' >&2
    exit 1
  fi
  [[ "$output" == *"$1"* ]] || { printf '%s\n' "$output" >&2; exit 1; }
}

unset LEZ_SRC
check_rejected 'set LEZ_SRC to a checkout at'
export LEZ_SRC="$root"
check_rejected 'LEZ_SRC must be at'
