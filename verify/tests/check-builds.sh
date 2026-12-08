#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
tmp="$(mktemp -d)"
tmp="$(cd "$tmp" && pwd -P)"
trap 'rm -rf "$tmp"' EXIT
fixture="$tmp/source"
mkdir -p "$fixture/verify/fixtures" "$tmp/bin"
printf '#!/bin/bash\nprintf "risc0-r0vm 3.1.0\\n"\n' > "$tmp/bin/r0vm"
chmod +x "$tmp/bin/r0vm"
export RISC0_HOME="$tmp/risc0" RISC0_SERVER_PATH="$tmp/bin/r0vm"
cp "$root/verify/check-builds.sh" "$root/verify/check-actor-builds.sh" "$root/verify/actor-tools.env" "$root/verify/token-ata-fixtures.env" "$root/verify/token-ata-guests.env" "$fixture/verify/"
cp "$root"/verify/fixtures/{factory,token,ata}-program-account.hex "$fixture/verify/fixtures/"
# These fixtures test shell commands and diagnostics, not guest execution or pins.
printf '#!/bin/bash\nprintf "pins %%s\\n" "$*" >> "$COMMAND_LOG"\n' > "$fixture/verify/check-pins.sh"
for lock in Cargo.lock methods/Cargo.lock methods/guest/Cargo.lock packages/lez-compat/Cargo.lock packages/lez-compat/methods/Cargo.lock packages/lez-compat/methods/guest/Cargo.lock packages/weighted-math/Cargo.lock packages/weighted-math/fuzz/Cargo.lock packages/weighted-math/zkvm/Cargo.lock packages/weighted-math/zkvm/methods/guest/Cargo.lock third-party/lez-programs/Cargo.lock third-party/lez-programs/programs/{token,ata}/methods/guest/Cargo.lock; do
  mkdir -p "$fixture/$(dirname "$lock")"
  printf 'fixture lock\n' > "$fixture/$lock"
done
for path in methods/guest/src/bin/curve.rs packages/lez-compat/methods/guest/src/bin/compat_authority.rs; do
  mkdir -p "$fixture/$(dirname "$path")"
  printf 'fixture source\n' > "$fixture/$path"
done
cat_script='#!/bin/bash
printf "cargo %s\n" "$*" >> "$COMMAND_LOG"
case "$*" in
  *"--manifest-path methods/Cargo.toml"*|*"--test role_authority_guest"*)
    printf "%s\n" "${LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT:-unset}" >> "$FACTORY_LOG" ;;
esac
case "$*" in
  *"build --workspace --release --locked"*|*"test --workspace --release --locked"*|*"--manifest-path methods/Cargo.toml"*|*"--test role_authority_guest"*|*"--example deploy_local_guest"*)
    printf "%s %s\n" "${LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT:-unset}" "${LAUNCHPAD_ATA_PROGRAM_ACCOUNT:-unset}" >> "$PIN_LOG" ;;
esac
case "$*" in
  *"--test actor_sale"*|*"--test role_authority_guest"*)
    printf "%s %s %s\n" "${LAUNCHPAD_UPSTREAM_TOKEN_ELF:-unset}" "${LAUNCHPAD_ATA_ELF:-unset}" "${LAUNCHPAD_DISTRIBUTION_FAULT_TOKEN_ELF:-unset}" >> "$ELF_LOG" ;;
esac
case "$*" in
  *"run --manifest-path packages/weighted-math/zkvm/Cargo.toml"*|*"--test release_overflow"*)
    printf "r0vm %s %s\n" "$RISC0_SERVER_PATH" "$(command -v r0vm)" >> "$EXECUTOR_LOG" ;;
esac
if [[ "$*" == *"metadata --format-version 1 --locked"* ]]; then
  mkdir -p upstream/artifacts/lez/programs upstream/programs/clock/core
  printf binary > upstream/artifacts/lez/programs/clock.bin
  printf "{\"packages\":[{\"name\":\"clock_core\",\"manifest_path\":\"%s/upstream/programs/clock/core/Cargo.toml\"}]}\n" "$PWD"
fi
if [[ -n "${FAIL_COMMAND:-}" && "$*" == *"$FAIL_COMMAND"* ]]; then exit 19; fi
if [[ -n "${DRIFT_LOCK:-}" ]]; then printf "changed\n" >> "$DRIFT_LOCK"; fi
if [[ "${NO_ARTIFACTS:-}" != 1 && "$*" == *"build --manifest-path methods/Cargo.toml"* ]]; then
  mkdir -p methods/target/riscv-guest/fixture/release
  printf binary > methods/target/riscv-guest/fixture/release/curve.bin
  printf binary > methods/target/riscv-guest/fixture/release/factory.bin
  printf binary > methods/target/riscv-guest/fixture/release/lbp.bin
  printf binary > methods/target/riscv-guest/fixture/release/graduation_adapter.bin
  printf binary > methods/target/riscv-guest/fixture/release/graduation_fault_adapter.bin
  printf binary > methods/target/riscv-guest/fixture/release/distribution_fault_token.bin
fi
if [[ "${NO_ARTIFACTS:-}" != 1 && "$*" == *"build --manifest-path packages/lez-compat/methods/Cargo.toml"* ]]; then
  mkdir -p packages/lez-compat/methods/target/riscv-guest/fixture/release
  printf binary > packages/lez-compat/methods/target/riscv-guest/fixture/release/compat_authority.bin
  printf binary > packages/lez-compat/methods/target/riscv-guest/fixture/release/authority_owner_fixture.bin
fi
if [[ "$*" == *"build --manifest-path third-party/lez-programs/Cargo.toml"* ]]; then
  [ "${RISC0_BUILD_LOCKED:-}" = 1 ] || exit 20
  for guest in token ata; do
    dir="third-party/lez-programs/target/riscv-guest/$guest-methods/$guest-guest/riscv32im-risc0-zkvm-elf/release"
    mkdir -p "$dir"
    if [ "${EMPTY_VENDOR_GUEST:-}" = "$guest" ]; then
      : > "$dir/$guest.bin"
    else
      printf binary > "$dir/$guest.bin"
    fi
  done
fi
'
printf '%s' "$cat_script" > "$tmp/bin/cargo"
chmod +x "$tmp/bin/cargo"
export PATH="$tmp/bin:$PATH" COMMAND_LOG="$tmp/commands" EXECUTOR_LOG="$tmp/executors" FACTORY_LOG="$tmp/factories" PIN_LOG="$tmp/pins" ELF_LOG="$tmp/elfs"
factory_pin="$(< "$fixture/verify/fixtures/factory-program-account.hex")"
token_pin="$(< "$fixture/verify/fixtures/token-program-account.hex")"
ata_pin="$(< "$fixture/verify/fixtures/ata-program-account.hex")"
run_check() {
  : > "$COMMAND_LOG"
  : > "$EXECUTOR_LOG"
  : > "$FACTORY_LOG"
  : > "$PIN_LOG"
  : > "$ELF_LOG"
  status=0
  output="$(bash "$fixture/verify/check-builds.sh" "$@" 2>&1)" || status=$?
}
assert_contains() {
  [[ "$1" == *"$2"* ]] || { printf 'expected: %s\nactual: %s\n' "$2" "$1" >&2; exit 1; }
}
default_repository() {
  run_check
  [ "$status" = 0 ] || { printf '%s\n' "$output" >&2; exit 1; }
  local commands
  commands="$(< "$COMMAND_LOG")"
  assert_contains "$commands" 'cargo +1.98.1 build --workspace --release --locked'
  assert_contains "$commands" 'cargo +1.98.1 test --workspace --release --locked'
  assert_contains "$commands" 'cargo +1.98.1 build --manifest-path methods/Cargo.toml --release --locked'
  assert_contains "$commands" 'cargo +1.98.1 test --manifest-path packages/lez-compat/Cargo.toml --workspace --release --locked'
  assert_contains "$commands" 'cargo +1.98.1 build --manifest-path packages/lez-compat/methods/Cargo.toml --release --locked'
  assert_contains "$commands" 'cargo +1.98.1 test --manifest-path third-party/lez-programs/Cargo.toml --release --locked -p token_program -p ata_program --lib'
  assert_contains "$commands" 'cargo +1.98.1 build --manifest-path third-party/lez-programs/Cargo.toml --release --locked -p token-methods -p ata-methods'
  assert_contains "$commands" 'cargo +1.98.1 test --manifest-path packages/weighted-math/Cargo.toml --workspace --release --locked'
  assert_contains "$commands" 'cargo +1.98.1 run --manifest-path packages/weighted-math/zkvm/Cargo.toml --release --locked'
  assert_contains "$commands" 'cargo +1.98.1 test --manifest-path methods/Cargo.toml --release --features overflow-tests --test release_overflow --locked'
  [ "$(< "$FACTORY_LOG")" = "$(printf '%s\n' "$factory_pin" "$factory_pin")" ] || exit 1
  local pair="$token_pin $ata_pin"
  [ "$(< "$PIN_LOG")" = "$(printf '%s\n' "$pair" "$pair" "$pair" "$pair")" ] || exit 1
  assert_contains "$(< "$EXECUTOR_LOG")" "$(printf 'r0vm %s %s\nr0vm %s %s' "$RISC0_SERVER_PATH" "$RISC0_SERVER_PATH" "$RISC0_SERVER_PATH" "$RISC0_SERVER_PATH")"
  assert_contains "$output" 'sale actor execution deferred'
  [[ "$commands" != *guest-tests* && "$commands" != *execution/Cargo.toml* ]] || exit 1
  printf 'default-repository: passed\n'
}
missing_artifacts() {
  export NO_ARTIFACTS=1
  run_check
  [ "$status" = 1 ] || { printf 'missing guest artifacts accepted\n' >&2; exit 1; }
  assert_contains "$output" 'missing guest artifact: curve.bin'
  printf 'missing-artifacts: passed\n'
}
execution_lane() {
  unset LAUNCHPAD_CLOCK_ELF LAUNCHPAD_DISTRIBUTION_FAULT_TOKEN_ELF
  LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$(printf '%064x' 1)" \
    LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT="$(printf '%064x' 2)" LAUNCHPAD_ATA_PROGRAM_ACCOUNT="$(printf '%064x' 3)" \
    run_check --execution
  [ "$status" = 0 ] || { printf '%s\n' "$output" >&2; exit 1; }
  [ "$(< "$FACTORY_LOG")" = "$(printf '%s\n' "$factory_pin" "$factory_pin" "$factory_pin" "$factory_pin")" ] || exit 1
  local pair="$token_pin $ata_pin"
  [ "$(< "$PIN_LOG")" = "$(printf '%s\n' "$pair" "$pair" "$pair" "$pair" "$pair" "$pair" "$pair")" ] || exit 1
  local vendor="$fixture/third-party/lez-programs/target/riscv-guest"
  local token_elf="$vendor/token-methods/token-guest/riscv32im-risc0-zkvm-elf/release/token.bin"
  local ata_elf="$vendor/ata-methods/ata-guest/riscv32im-risc0-zkvm-elf/release/ata.bin"
  local fault_elf="$fixture/methods/target/riscv-guest/fixture/release/distribution_fault_token.bin"
  [ "$(< "$ELF_LOG")" = "$(printf '%s\n' "$token_elf $ata_elf unset" "$token_elf $ata_elf $fault_elf")" ] || exit 1
  assert_contains "$(< "$COMMAND_LOG")" 'cargo +1.98.1 test -p launchpad-cli --example deploy_local_guest --release --locked'
  assert_contains "$(< "$COMMAND_LOG")" 'cargo +1.98.1 test --manifest-path methods/Cargo.toml --locked --features actor-execution-tests --test actor_sale'
  assert_contains "$(< "$COMMAND_LOG")" 'cargo +1.98.1 test -p launchpad-client --locked --features actor-execution-tests --test role_authority_guest -- --ignored'
  assert_contains "$output" 'selected actor execution fixtures passed; service integration, real proofs and deployment readiness not tested'
  export LAUNCHPAD_CLOCK_ELF="$tmp/missing-clock.bin"
  run_check --execution
  [ "$status" = 1 ] || { printf 'missing role clock accepted\n' >&2; exit 1; }
  assert_contains "$output" 'set LAUNCHPAD_CLOCK_ELF to the pinned upstream'
  [[ "$(< "$COMMAND_LOG")" != *'--test role_authority_guest'* ]] || exit 1
  unset LAUNCHPAD_CLOCK_ELF
  printf 'execution-lane: passed\n'
}
regressions() {
  local variable command lock
  status=0
  output="$(PATH="$tmp/empty" /bin/bash "$fixture/verify/check-builds.sh" --preflight 2>&1)" || status=$?
  [ "$status" = 1 ] || exit 1
  assert_contains "$output" 'missing required tool: cargo'
  run_check --preflight
  [ "$status" = 0 ] || exit 1
  [ "$(< "$COMMAND_LOG")" = 'pins --tools' ] || exit 1
  for variable in RISC0_SKIP_BUILD RISC0_BUILD_DEBUG RISC0_RUST_SRC RUSTC RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_TARGET_DIR CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS CC_riscv32im_risc0_zkvm_elf CFLAGS_riscv32im_risc0_zkvm_elf; do
    export "$variable=override"
    run_check --preflight
    unset "$variable"
    [ "$status" = 1 ] || exit 1
    assert_contains "$output" "unset $variable for reproducible builds"
    [ ! -s "$COMMAND_LOG" ] || exit 1
  done
  LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT='' run_check --release
  [ "$status" = 1 ] || exit 1
  assert_contains "$output" 'set LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT to the release factory account'
  LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$factory_pin" run_check --release
  [ "$status" = 1 ] || exit 1
  assert_contains "$output" 'the local factory fixture is not a release factory account'
  local release_factory release_token release_ata invalid
  release_factory="$(printf '%064x' 1)"
  release_token="$(printf '%064x' 171)"
  release_ata="$(printf '%064x' 205)"
  for invalid in '' "${release_token:1}" "${release_token}1" "${release_token:0:63}z" "$(printf '%064x' 0)"; do
    LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$release_factory" LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT="$invalid" \
      LAUNCHPAD_ATA_PROGRAM_ACCOUNT="$release_ata" run_check --release
    [ "$status" = 1 ] || exit 1
    assert_contains "$output" 'set LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT to a release program account'
    LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$release_factory" LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT="$release_token" \
      LAUNCHPAD_ATA_PROGRAM_ACCOUNT="$invalid" run_check --release
    [ "$status" = 1 ] || exit 1
    assert_contains "$output" 'set LAUNCHPAD_ATA_PROGRAM_ACCOUNT to a release program account'
  done
  LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$release_factory" LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT="$release_token" \
    LAUNCHPAD_ATA_PROGRAM_ACCOUNT="$(printf '%s' "$release_token" | tr 'a-f' 'A-F')" run_check --release
  [ "$status" = 1 ] || exit 1
  assert_contains "$output" 'Token and ATA must use different release program accounts'
  LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$release_factory" LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT="$release_factory" \
    LAUNCHPAD_ATA_PROGRAM_ACCOUNT="$release_ata" run_check --release
  [ "$status" = 1 ] || exit 1
  assert_contains "$output" 'different from the factory'
  LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$release_factory" LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT="$release_token" \
    LAUNCHPAD_ATA_PROGRAM_ACCOUNT="$(printf '%s' "$token_pin" | tr 'a-f' 'A-F')" run_check --release
  [ "$status" = 1 ] || exit 1
  assert_contains "$output" 'local fixture accounts cannot be used for release Token or ATA'
  LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$release_factory" LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT="$release_token" \
    LAUNCHPAD_ATA_PROGRAM_ACCOUNT="e3312a1f889fdcc6c3ba03f217012fd5cc964d68cbb7cf9274cd069172a15971" run_check --release
  [ "$status" = 1 ] || exit 1
  assert_contains "$output" 'the compatibility Token account cannot be used for release Token or ATA'
  LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$release_factory" LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT="$release_token" \
    LAUNCHPAD_ATA_PROGRAM_ACCOUNT="$release_ata" run_check --release
  [ "$status" = 1 ] || exit 1
  assert_contains "$output" 'release builds require source at /tmp/logos-launchpad-release/source'
  [ ! -s "$COMMAND_LOG" ] || exit 1
  local guest
  for guest in token ata; do
    EMPTY_VENDOR_GUEST="$guest" run_check --execution
    [ "$status" = 1 ] || exit 1
    assert_contains "$output" "missing vendored guest artifact: $guest.bin"
    [ ! -s "$ELF_LOG" ] || exit 1
  done
  for command in 'build --workspace' 'test --workspace' 'build --manifest-path methods/Cargo.toml' 'test --manifest-path packages/lez-compat/Cargo.toml' 'build --manifest-path packages/lez-compat/methods/Cargo.toml' 'build --manifest-path third-party/lez-programs/Cargo.toml' 'test --manifest-path packages/weighted-math/Cargo.toml' 'run --manifest-path packages/weighted-math/zkvm/Cargo.toml' 'test --manifest-path methods/Cargo.toml'; do
    export FAIL_COMMAND="$command"
    run_check
    unset FAIL_COMMAND
    [ "$status" = 1 ] || exit 1
    assert_contains "$output" 'stage failed:'
    [[ "$output" != *'repository checks passed'* ]] || { printf 'reported success before lock check\n' >&2; exit 1; }
    local last=''
    while IFS= read -r last_line; do last="$last_line"; done < "$COMMAND_LOG"
    [[ "$last" == *"$command"* ]] || exit 1
  done
  for lock in Cargo.lock methods/guest/Cargo.lock packages/lez-compat/methods/guest/Cargo.lock packages/weighted-math/zkvm/methods/guest/Cargo.lock third-party/lez-programs/Cargo.lock third-party/lez-programs/programs/{token,ata}/methods/guest/Cargo.lock; do
    export DRIFT_LOCK="$lock"
    run_check
    unset DRIFT_LOCK
    [ "$status" = 1 ] || exit 1
    assert_contains "$output" 'lockfiles changed during build'
    [[ "$output" != *'repository checks passed'* ]] || { printf 'reported success before lock check\n' >&2; exit 1; }
  done
  printf '#!/bin/bash\nprintf "pin failure\\n" >&2\nexit 17\n' > "$fixture/verify/check-pins.sh"
  run_check
  [ "$status" = 17 ] || exit 1
  assert_contains "$output" 'pin failure'
  [ ! -s "$COMMAND_LOG" ] || exit 1
  printf 'regressions: passed\n'
}
case "${1:-all}" in
  default-repository) default_repository ;;
  all) default_repository; execution_lane; regressions ;;
  execution-lane) execution_lane ;;
  regressions) regressions ;;
  missing-artifacts) missing_artifacts ;;
  *) printf 'Unknown test: %s\n' "$1" >&2; exit 2 ;;
esac
