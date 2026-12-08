#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
source verify/actor-tools.env
source verify/token-ata-fixtures.env

export CURVE_EMERGENCY_AUTHORITY="${CURVE_EMERGENCY_AUTHORITY:-$(< crates/curve-core/tests/fixtures/emergency-authority.hex)}"
build=(env RISC0_BUILD_LOCKED=1 cargo +"$ACTOR_RUST_VERSION" build --manifest-path methods/Cargo.toml --release --locked)
fixture="$(< verify/fixtures/factory-program-account.hex)"

expect_failure() {
  local diagnostic="$1" output
  shift
  if output="$("$@" 2>&1)" || [[ "$output" != *"$diagnostic"* ]]; then
    printf 'Expected guest build failure: %s\n%s\n' "$diagnostic" "$output" >&2
    return 1
  fi
}

env -u LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT cargo +"$ACTOR_RUST_VERSION" check -p lbp-core --locked
LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$fixture" "${build[@]}"
expect_failure 'Set LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT to a nonzero 64-character hex account ID' \
  env -u LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT "${build[@]}"
for pin in '' "${fixture:1}" "${fixture}1"; do
  expect_failure 'LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT must be exactly 64 hex characters' \
    env LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$pin" "${build[@]}"
done
expect_failure 'LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT must contain only hexadecimal digits' \
  env LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="${fixture:0:63}z" "${build[@]}"
expect_failure 'LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT must not be the default account ID' \
  env LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$(printf '%064d' 0)" "${build[@]}"
LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$fixture" "${build[@]}"
printf 'Factory program pin validation passed. Local fixture guests restored.\n'
