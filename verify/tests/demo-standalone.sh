#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"

check_rejected() {
  local expected="$1" output
  shift
  if output="$(bash "$root/verify/demo-standalone.sh" "$@" 2>&1)"; then
    printf 'invalid runner invocation accepted\n' >&2
    exit 1
  fi
  [[ "$output" == *"$expected"* ]] || { printf '%s\n' "$output" >&2; exit 1; }
}

unset LEZ_SRC LEZ_STANDALONE_CACHE_HIT
check_rejected 'set LEZ_SRC to a checkout at'
check_rejected 'usage:' --with-indexer
check_rejected 'set LEZ_SRC to a checkout at' --private-curve-buy --with-indexer
export LEZ_SRC="$root"
check_rejected 'LEZ_SRC must be at'

fixture="$(mktemp -d "${TMPDIR:-/tmp}/standalone-test.XXXXXXXX")"
trap 'rm -rf -- "$fixture"' EXIT
binaries="$fixture/target/standalone/lez/debug"
mkdir -p "$fixture/verify" "$fixture/bin" "$fixture/lez/lez/sequencer/service/networks" "$binaries"
cp "$root/verify/demo-standalone.sh" "$root/verify/actor-tools.env" "$root/verify/private-curve-rollback.py" "$fixture/verify/"
source "$fixture/verify/actor-tools.env"
export ACTOR_LEZ_REV
printf '{}\n' > "$fixture/lez/lez/sequencer/service/networks/local.json"

cat > "$fixture/bin/git" <<'EOF'
#!/usr/bin/env bash
case "${3:-}" in
  rev-parse) printf '%s\n' "${FIXTURE_LEZ_REV:-$ACTOR_LEZ_REV}" ;;
  diff) exit 0 ;;
  *) printf 'fixture revision\n' ;;
esac
EOF
cat > "$fixture/verify/check-builds.sh" <<'EOF'
#!/usr/bin/env bash
printf 'Fixture preflight\n'
exit "${FIXTURE_PREFLIGHT_STATUS:-0}"
EOF
cat > "$fixture/bin/cargo" <<'EOF'
#!/usr/bin/env bash
if [[ "${FIXTURE_RUN_PRIVATE_TEST:-}" == true ]]; then
  shift # The runner selects the pinned Rust toolchain.
  name='journeys::sales::private_curve_buy::demonstrate_private_curve_buy_on_standalone_lez'
  case "$*" in
    'build --locked '*) exit 0 ;;
    'test --locked -p launchpad-cli --features standalone-test --test local_node --no-run') exit 0 ;;
    "test --locked -p launchpad-cli --features standalone-test --test local_node $name -- --exact --ignored --test-threads=1")
      printf '%s' "${FIXTURE_PRIVATE_STAGE:-verify-returns}" > "$LAUNCHPAD_LOCAL_DATA/private-stage"
      printf 'Fixture private Rust output\n' > "$LAUNCHPAD_LOCAL_DATA/private-error"
      printf 'Fixture private Rust output\n' >&2
      exit 74 ;;
    *) exit 75 ;;
  esac
fi
printf 'Fixture Cargo: %s\n' "$*"
exit 71
EOF
for tool in curl jq; do
  printf '#!/usr/bin/env bash\nprintf "12345\\n"\n' > "$fixture/bin/$tool"
done
cat > "$fixture/bin/python3" <<'EOF'
#!/usr/bin/env bash
if [[ "$1" == -I ]]; then
  while IFS= read -r line; do :; done
else
  printf '12345\n'
fi
EOF
cat > "$binaries/sequencer_service" <<'EOF'
#!/usr/bin/env bash
if [[ -f "${0%/*}/run-private-test" ]]; then
  case "$1" in
    setup) exit 0 ;;
    start) printf 'Fixture private node trace\n' >&2; exec sleep 60 ;;
    account) printf 'Imported public account Public/12345\n'; exit 0 ;;
  esac
fi
printf 'Fixture sequencer: %s\n' "$1"
exit 72
EOF
cp "$binaries/sequencer_service" "$binaries/wallet"
mkdir -p "$fixture/lez/lez/wallet/configs/debug" "$fixture/target/standalone/cli/debug/examples"
printf '{}\n' > "$fixture/lez/lez/wallet/configs/debug/wallet_config.json"
printf '#!/usr/bin/env bash\nexit 0\n' > "$fixture/target/standalone/cli/debug/examples/deploy_local_guest"
chmod +x "$fixture/bin/"* "$binaries/"* "$fixture/target/standalone/cli/debug/examples/deploy_local_guest"

check_path() {
  local expected_status="$1" expected_output="$2" output status=0
  shift 2
  local mode="${1:-}"
  local args=()
  if [[ "$mode" == --private-curve-buy ]]; then
    args+=("$1")
    shift
  fi
  output="$(env PATH="$fixture/bin:$PATH" LEZ_SRC="$fixture/lez" RISC0_SERVER_PATH=/dev/null \
    "$@" bash "$fixture/verify/demo-standalone.sh" ${args[@]+"${args[@]}"} 2>&1)" || status=$?
  if [[ "$mode" == --private-curve-buy && ( "$output" == *'Fixture sequencer:'* || "$output" == *'Fixture private '* ) ]]; then
    printf 'Private mode printed raw output\n' >&2
    exit 1
  fi
  if [[ "$status" != "$expected_status" || "$output" != *"$expected_output"* ]]; then
    printf 'Expected status %s and %s, got status %s:\n%s\n' "$expected_status" "$expected_output" "$status" "$output" >&2
    exit 1
  fi
}

check_path 71 'Fixture Cargo:' GITHUB_ACTIONS=false LEZ_STANDALONE_CACHE_HIT=true
check_path 71 'Fixture Cargo:' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=
check_path 71 'Fixture Cargo:' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=false
check_path 72 'Fixture sequencer: setup' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true
check_path 1 'standalone sequencer setup failed' --private-curve-buy GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true
: > "$binaries/run-private-test"
check_path 1 'private bonding-curve buy failed during private return checks' --private-curve-buy \
  GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true FIXTURE_RUN_PRIVATE_TEST=true
check_path 1 'rollback unverified during proof of the final Token call' --private-curve-buy \
  GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true FIXTURE_RUN_PRIVATE_TEST=true FIXTURE_PRIVATE_STAGE=rollback-token-call
check_path 1 'recovery unverified during private wallet restart' --private-curve-buy \
  GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true FIXTURE_RUN_PRIVATE_TEST=true FIXTURE_PRIVATE_STAGE=lost-reply-restart
rm "$binaries/run-private-test"
check_path 73 'Fixture preflight' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true FIXTURE_PREFLIGHT_STATUS=73
check_path 1 'LEZ_SRC must be at' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true FIXTURE_LEZ_REV=wrong
rm "$binaries/wallet"
check_path 71 'Fixture Cargo:' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true
ln -s sequencer_service "$binaries/wallet"
check_path 71 'Fixture Cargo:' GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true
