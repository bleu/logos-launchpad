#!/usr/bin/env bash
set -euo pipefail
fail() { printf 'check-builds: %s\n' "$1" >&2; exit 1; }
case "${1:-}" in
  ''|--preflight|--execution|--release) [ "$#" -le 1 ] || fail 'usage: check-builds.sh [--preflight|--execution|--release]' ;;
  *) fail 'usage: check-builds.sh [--preflight|--execution|--release]' ;;
esac
command -v cargo >/dev/null 2>&1 || fail 'missing required tool: cargo'
for variable in RISC0_SKIP_BUILD RISC0_BUILD_DEBUG RISC0_RUST_SRC RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_TARGET_DIR CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS CC_riscv32im_risc0_zkvm_elf CFLAGS_riscv32im_risc0_zkvm_elf; do
  [ -z "$(printenv "$variable" || true)" ] || fail "unset $variable for reproducible builds"
done
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$root"
source verify/actor-tools.env
release_account() {
  local setting="$1"
  local account="${!setting:-}"
  if [[ ! "$account" =~ ^[0-9a-fA-F]{64}$ || "$account" =~ ^0{64}$ ]]; then
    fail "set $setting to a release program account (nonzero, 64 hex characters)"
  fi
  printf '%s' "$account" | LC_ALL=C tr 'A-F' 'a-f'
}
if [ "${1:-}" != --preflight ]; then
  fixture_factory="$(< verify/fixtures/factory-program-account.hex)"
fi
if [ "${1:-}" = --release ]; then
  factory_account="${LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT:-}"
  if [[ ! "$factory_account" =~ ^[0-9a-fA-F]{64}$ || "$factory_account" =~ ^0{64}$ ]]; then
    fail 'set LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT to the release factory account (nonzero, 64 hex characters)'
  fi
  [ "$factory_account" != "$fixture_factory" ] || fail 'the local factory fixture is not a release factory account'
  token_account="$(release_account LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT)"
  ata_account="$(release_account LAUNCHPAD_ATA_PROGRAM_ACCOUNT)"
  [ "$token_account" != "$ata_account" ] || fail 'Token and ATA must use different release program accounts'
  factory_account="$(printf '%s' "$factory_account" | LC_ALL=C tr 'A-F' 'a-f')"
  [ "$token_account" != "$factory_account" ] && [ "$ata_account" != "$factory_account" ] || fail 'Token and ATA must use release program accounts different from the factory'
  for account in "$token_account" "$ata_account"; do
    case "$account" in
      "$fixture_factory"|"$(< verify/fixtures/token-program-account.hex)"|"$(< verify/fixtures/ata-program-account.hex)")
        fail 'local fixture accounts cannot be used for release Token or ATA' ;;
      e3312a1f889fdcc6c3ba03f217012fd5cc964d68cbb7cf9274cd069172a15971)
        fail 'the compatibility Token account cannot be used for release Token or ATA' ;;
    esac
  done
  release_root="$(cd /tmp && pwd -P)/logos-launchpad-release/source"
  [ "$root" = "$release_root" ] || fail 'release builds require source at /tmp/logos-launchpad-release/source'
  [ -O "$root" ] && [ -O "$root/.." ] || fail 'release source and its parent must be owned by the current user'
fi
bash verify/check-pins.sh --tools
printf 'check-builds: actor prerequisites passed; scaffold and SPEL CLI are not required\n'
[ "${1:-}" != --preflight ] || exit 0
if [ "${1:-}" != --release ]; then
  export LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$fixture_factory"
  printf 'check-builds: launchpad guests use the local factory fixture\n'
  source verify/token-ata-fixtures.env
fi
release_lock=''
cleanup_release_lock() { [ -z "$release_lock" ] || rmdir "$release_lock"; }
if [ "${1:-}" = --release ]; then
  lock="$(cd /tmp && pwd -P)/logos-launchpad-release.lock"
  mkdir -m 700 "$lock" || fail 'release build lock is occupied; leave it unchanged'
  release_lock="$lock"
  trap cleanup_release_lock EXIT
fi
base=packages/lez-compat
vendor=third-party/lez-programs
lockfiles=(Cargo.lock methods/Cargo.lock methods/guest/Cargo.lock "$base/Cargo.lock" "$base/methods/Cargo.lock" "$base/methods/guest/Cargo.lock" packages/weighted-math/Cargo.lock packages/weighted-math/fuzz/Cargo.lock packages/weighted-math/zkvm/Cargo.lock packages/weighted-math/zkvm/methods/guest/Cargo.lock
  "$vendor/Cargo.lock" "$vendor/programs/token/methods/guest/Cargo.lock" "$vendor/programs/ata/methods/guest/Cargo.lock")
before="$(shasum -a 256 "${lockfiles[@]}")"
check_locks() {
  local status=$? changed=0
  trap - EXIT
  [ "$before" = "$(shasum -a 256 "${lockfiles[@]}")" ] || changed=1
  cleanup_release_lock || status=1
  [ "$changed" = 0 ] || fail 'lockfiles changed during build'
  if [ "$status" = 0 ]; then
    printf 'check-builds: repository checks passed; lockfiles unchanged; real proofs, service integration and deployment readiness not tested\n'
  fi
  exit "$status"
}
trap check_locks EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
export RISC0_BUILD_LOCKED=1
run() {
  local stage="$1"
  shift
  printf '\ncheck-builds: %s\n' "$stage"
  "$@" || fail "stage failed: $stage"
}
check_guest_artifacts() {
  local methods="$1" source guest artifact
  local sources=("$methods"/guest/src/bin/*.rs)
  [ -f "${sources[0]}" ] || fail "missing guest sources: $methods/guest/src/bin"
  for source in "${sources[@]}"; do
    guest="${source##*/}"
    guest="${guest%.rs}"
    artifact="$(find "$methods/target/riscv-guest" -type f -path "*/release/$guest.bin" -size +0c -print -quit 2>/dev/null)" || true
    [ -n "$artifact" ] || fail "missing guest artifact: $guest.bin"
  done
}
run 'host, client and CLI (release, locked)' cargo +"$ACTOR_RUST_VERSION" build --workspace --release --locked
run 'host, client and CLI tests (release, locked)' cargo +"$ACTOR_RUST_VERSION" test --workspace --release --locked
run 'launchpad guests (release, locked)' cargo +"$ACTOR_RUST_VERSION" build --manifest-path methods/Cargo.toml --release --locked
check_guest_artifacts methods
run 'compatibility host and wire tools (release, locked)' cargo +"$ACTOR_RUST_VERSION" build --manifest-path "$base/Cargo.toml" --workspace --release --locked
run 'compatibility host and wire tests (release, locked)' cargo +"$ACTOR_RUST_VERSION" test --manifest-path "$base/Cargo.toml" --workspace --release --locked
run 'compatibility guests (release, locked)' cargo +"$ACTOR_RUST_VERSION" build --manifest-path "$base/methods/Cargo.toml" --release --locked
check_guest_artifacts "$base/methods"
run 'vendored Token and ATA host tests (release, locked)' cargo +"$ACTOR_RUST_VERSION" test --manifest-path "$vendor/Cargo.toml" --release --locked -p token_program -p ata_program --lib
run 'vendored Token and ATA guests (release, locked)' cargo +"$ACTOR_RUST_VERSION" build --manifest-path "$vendor/Cargo.toml" --release --locked -p token-methods -p ata-methods
source verify/token-ata-guests.env
select_token_ata_guests "$root"
run 'weighted-math host (release, locked)' cargo +"$ACTOR_RUST_VERSION" build --manifest-path packages/weighted-math/Cargo.toml --workspace --release --locked
run 'weighted-math host tests (release, locked)' cargo +"$ACTOR_RUST_VERSION" test --manifest-path packages/weighted-math/Cargo.toml --workspace --release --locked
run 'weighted-math guest parity (execution only, release, locked)' cargo +"$ACTOR_RUST_VERSION" run --manifest-path packages/weighted-math/zkvm/Cargo.toml --release --locked
run 'release overflow tests (host and guest execution, locked)' cargo +"$ACTOR_RUST_VERSION" test --manifest-path methods/Cargo.toml --release --features overflow-tests --test release_overflow --locked
if [ "${1:-}" = --execution ]; then
  run 'deployment helper example tests (release, locked)' cargo +"$ACTOR_RUST_VERSION" test -p launchpad-cli --example deploy_local_guest --release --locked
  run 'seeded sale trade and fee actor execution (locked)' cargo +"$ACTOR_RUST_VERSION" test --manifest-path methods/Cargo.toml --locked --features actor-execution-tests --test actor_sale
  if [ -z "${LAUNCHPAD_CLOCK_ELF:-}" ]; then
    LAUNCHPAD_CLOCK_ELF="$(cargo +"$ACTOR_RUST_VERSION" metadata --format-version 1 --locked | python3 -c '
import json, sys
from pathlib import Path
package = next(p for p in json.load(sys.stdin)["packages"] if p["name"] == "clock_core")
for parent in Path(package["manifest_path"]).parents:
    artifact = parent / "artifacts/lez/programs/clock.bin"
    if artifact.is_file():
        print(artifact)
        break
')" || fail 'cannot locate pinned upstream clock artifact'
  fi
  [ -s "${LAUNCHPAD_CLOCK_ELF:-}" ] || fail 'set LAUNCHPAD_CLOCK_ELF to the pinned upstream artifacts/lez/programs/clock.bin'
  export LAUNCHPAD_CLOCK_ELF
  for entry in "AUTHORITY:$base/methods:compat_authority" "OWNER:$base/methods:authority_owner_fixture" "CURVE:methods:curve" "FACTORY:methods:factory" "LBP:methods:lbp" "ADAPTER:methods:graduation_adapter" "GRADUATION_FAULT:methods:graduation_fault_adapter" "DISTRIBUTION_FAULT_TOKEN:methods:distribution_fault_token"; do
    IFS=: read -r role methods guest <<< "$entry"
    artifact="$(find "$methods/target/riscv-guest" -type f -path "*/release/$guest.bin" -size +0c -print -quit)"
    [ -n "$artifact" ] || fail "missing role execution guest: $guest.bin"
    export "LAUNCHPAD_${role}_ELF=$root/$artifact"
  done
  run 'signed SDK and role authority actor execution (locked)' cargo +"$ACTOR_RUST_VERSION" test -p launchpad-client --locked --features actor-execution-tests --test role_authority_guest -- --ignored
  printf 'check-builds: selected actor execution fixtures passed; service integration, real proofs and deployment readiness not tested\n'
else
  printf 'check-builds: sale actor execution deferred; select --execution for available real fixtures\n'
fi
