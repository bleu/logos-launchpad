#!/usr/bin/env bash
set +x
set -euo pipefail
umask 077
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$root"
source verify/actor-tools.env

fail() { printf 'demo-standalone: %s\n' "$1" >&2; exit 1; }
private_buy=false
direct_buy=false
unset LAUNCHPAD_PRIVATE_PAYMENT_PROGRAM_ACCOUNT
case "$#:${1:-}" in
  0:) ;;
  1:--private-curve-buy) private_buy=true ;;
  1:--direct-curve-buy) private_buy=true; direct_buy=true ;;
  *) fail 'usage: LEZ_SRC=/path/to/lez bash verify/demo-standalone.sh [--private-curve-buy|--direct-curve-buy]' ;;
esac
[ -n "${LEZ_SRC:-}" ] || fail "set LEZ_SRC to a checkout at $ACTOR_LEZ_REV"
lez="$(cd "$LEZ_SRC" && pwd -P)" || fail 'cannot open LEZ_SRC'
[ "$(git -C "$lez" rev-parse HEAD 2>/dev/null)" = "$ACTOR_LEZ_REV" ] || fail "LEZ_SRC must be at $ACTOR_LEZ_REV"
git -C "$lez" diff --quiet HEAD -- || fail 'LEZ_SRC has changes to tracked files'
for tool in curl jq python3; do command -v "$tool" >/dev/null || fail "missing required tool: $tool"; done
bash verify/check-builds.sh --preflight

scratch="$(mktemp -d "${TMPDIR:-/tmp}/launchpad-standalone.XXXXXXXX")"
node_pid=''
cleanup() {
  local status=$?
  if [ -n "$node_pid" ]; then
    kill "$node_pid" 2>/dev/null || true
    wait "$node_pid" 2>/dev/null || true
  fi
  if [ "$status" != 0 ] && [ -f "$scratch/node.log" ]; then
    printf 'Standalone sequencer log:\n' >&2
    tail -40 "$scratch/node.log" >&2
  fi
  rm -rf -- "$scratch"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

cache="$root/target/standalone"
export RISC0_BUILD_LOCKED=1 RISC0_DEV_MODE=1
export RISC0_SERVER_PATH="${RISC0_SERVER_PATH:-$(command -v r0vm)}"
export LEE_WALLET_HOME_DIR="$scratch/wallet" LEE_WALLET_PASSWORD='' SUPPRESS_VERBOSE_PRINTS=1
export NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
export LAUNCHPAD_LOCAL_DATA="$scratch"
mkdir "$LEE_WALLET_HOME_DIR"

build() {
  local target="$1"
  shift
  CARGO_TARGET_DIR="$cache/$target" cargo +"$ACTOR_RUST_VERSION" build --locked "$@"
}

cached_executable() {
  [[ -f "$1" && ! -L "$1" && -s "$1" && -x "$1" ]]
}

printf 'Launchpad revision=%s LEZ revision=%s\n' "$(git rev-parse HEAD)" "$ACTOR_LEZ_REV"
printf 'Rust=%s RISC0=%s guest Rust=%s\n' "$ACTOR_RUST_VERSION" "$ACTOR_RISC0_VERSION" "$ACTOR_GUEST_RUST_VERSION"
node="$cache/lez/debug/sequencer_service"
wallet="$cache/lez/debug/wallet"
if [[ "${GITHUB_ACTIONS:-}" == true && "${LEZ_STANDALONE_CACHE_HIT:-}" == true ]] &&
  cached_executable "$node" && cached_executable "$wallet"; then
  printf 'Using cached LEZ sequencer and wallet\n'
else
  printf 'Building LEZ sequencer and wallet\n'
  build lez --manifest-path "$lez/Cargo.toml" -p sequencer_service -p wallet --features sequencer_service/standalone
fi

port="$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
endpoint="http://127.0.0.1:$port"
node_env=(env -i HOME="$HOME" PATH="$PATH" RUST_LOG=warn RISC0_DEV_MODE=1 RISC0_SERVER_PATH="$RISC0_SERVER_PATH")
# Empty blocks advance the upstream clock during scheduled sales.
jq '.block_create_timeout = "2s"' "$lez/lez/sequencer/service/networks/local.json" > "$scratch/local.json"
setup=("${node_env[@]}" "$node" setup "$scratch/node" --config "$scratch/local.json"
  --funding-public-key 2e03b2eff5a45478e7e79668d2a146cf2c5c7925bce927f2b1c67f2ab4fc0d26 --create-channel)
start=("$node" start "$scratch/node" --rpc-listen-address "127.0.0.1:$port"
  --metrics-listen-address 127.0.0.1:0 --gossip-listen-addr 127.0.0.1:0)
if $private_buy; then
  "${setup[@]}" > /dev/null 2>&1 || fail 'standalone sequencer setup failed'
  "${node_env[@]}" LOG_FORMAT=json RUST_LOG='warn,lee::validated_state_diff::public_backend=debug,sequencer_core=debug' \
    "${start[@]}" > >(python3 -I verify/private-curve-rollback.py "$scratch" >/dev/null 2>&1) 2>&1 &
else
  "${setup[@]}"
  "${node_env[@]}" "${start[@]}" > "$scratch/node.log" 2>&1 &
fi
node_pid=$!

rpc() {
  curl --noproxy '*' --max-time 2 -fsS "$endpoint" -H 'Content-Type: application/json' \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"$1\"}"
}
ready=0
for ((attempt = 0; attempt < 60; attempt++)); do
  kill -0 "$node_pid" 2>/dev/null || fail 'standalone sequencer exited during start'
  if rpc getLastBlockId 2>/dev/null | jq -e '(.result | tonumber) >= 1' >/dev/null; then
    ready=1
    break
  fi
  sleep 1
done
[ "$ready" = 1 ] || fail 'standalone sequencer did not produce its first block'
printf 'Standalone endpoint=%s zone=%s\n' "$endpoint" "$(rpc getZoneId | jq -ce '.result // error("missing zone ID")')"
jq --arg url "$endpoint" '.sequencer.sequencer_addr = $url | .seq_poll_timeout = "1s"' \
  "$lez/lez/wallet/configs/debug/wallet_config.json" > "$LEE_WALLET_HOME_DIR/wallet_config.json"

import_key() {
  local output account error_log="$scratch/wallet.log"
  # The wallet can print a recovery phrase during its first command.
  if $private_buy; then error_log=/dev/null; fi
  output="$("$wallet" account import public --secret "$1" 2> "$error_log")" || fail 'test wallet import failed'
  account="$(printf '%s\n' "$output" | awk '/^Imported public account Public\// {sub(/^.*Public\//, ""); print}')"
  [[ "$account" =~ ^[1-9A-HJ-NP-Za-km-z]+$ ]] || fail 'test wallet did not return one public account'
  printf '%s\n' "$account"
}
fixture_signer() { import_key "$(printf '%064x' "$1")"; }
account_hex() {
  python3 - "$1" <<'PY'
import sys
alphabet = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz'
value = 0
for char in sys.argv[1]:
    value = value * 58 + alphabet.index(char)
print(value.to_bytes(32, 'big').hex())
PY
}

# The two funded keys are from the pinned LEZ local genesis fixture.
payer="$(import_key 10a26a9aec7d34b82364eeae45c5294dbb0a764b000b94eeb9b58511dc487c4d)"
treasury="$(import_key 717940b1cc55e5d6b2066dbf1d9a3f26f212f4db08d02388177fcfedd8a9be1b)"
token="$(fixture_signer 1)"
ata="$(fixture_signer 2)"
authority="$(fixture_signer 3)"
factory="$(fixture_signer 4)"
curve="$(fixture_signer 5)"
lbp="$(fixture_signer 6)"
export LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT="$(account_hex "$token")"
export LAUNCHPAD_ATA_PROGRAM_ACCOUNT="$(account_hex "$ata")"
export LAUNCHPAD_AUTHORITY_PROGRAM_ACCOUNT="$(account_hex "$authority")"
export LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$(account_hex "$factory")"
export CURVE_EMERGENCY_AUTHORITY="$(account_hex "$treasury")"

build vendor --release --manifest-path third-party/lez-programs/Cargo.toml -p token-methods -p ata-methods
build compat --release --manifest-path packages/lez-compat/methods/Cargo.toml
methods_target=methods
if $direct_buy; then methods_target=direct-methods; fi
methods_feature=standalone-test
if $private_buy; then methods_feature=private-buy-check; fi
build "$methods_target" --release --manifest-path methods/Cargo.toml --features "$methods_feature"
build cli -p launchpad-cli --features standalone-test --bin launchpad --example deploy_local_guest

vendor_guests="$cache/vendor/riscv-guest"
compat_guests="$cache/compat/riscv-guest/lez-compat-methods/lez-compat-guests"
app_guests="$cache/$methods_target/riscv-guest/launchpad_methods/launchpad_programs"
guest_suffix=riscv32im-risc0-zkvm-elf/release
token_bin="$vendor_guests/token-methods/token-guest/$guest_suffix/token.bin"
ata_bin="$vendor_guests/ata-methods/ata-guest/$guest_suffix/ata.bin"
authority_bin="$compat_guests/$guest_suffix/compat_authority.bin"
factory_bin="$app_guests/$guest_suffix/factory.bin"
curve_bin="$app_guests/$guest_suffix/curve.bin"
lbp_bin="$app_guests/$guest_suffix/lbp.bin"
deploy="$cache/cli/debug/examples/deploy_local_guest"

if $direct_buy; then
  # Pin the exact guest from the first build before rebuilding the pool.
  export LAUNCHPAD_LOCAL_DIRECT_BUY_ELF="$scratch/direct_curve_buy.bin"
  cp "$app_guests/$guest_suffix/direct_curve_buy.bin" "$LAUNCHPAD_LOCAL_DIRECT_BUY_ELF"
  build cli -p launchpad-cli --features standalone-test --example private_payment_pin
  pin="$("$cache/cli/debug/examples/private_payment_pin" "$LAUNCHPAD_LOCAL_DIRECT_BUY_ELF")"
  [[ "$pin" =~ ^[a-f0-9]{64}$ ]] || fail 'invalid private payment account'
  export LAUNCHPAD_PRIVATE_PAYMENT_PROGRAM_ACCOUNT="$pin"
  build "$methods_target" --release --manifest-path methods/Cargo.toml --features "$methods_feature"
fi

install_guest() {
  local name="$1" expected="$2" output="$scratch/$1.json"
  shift 2
  if $private_buy; then
    "$deploy" "$@" --payer "$payer" > "$scratch/$name.txt" 2>/dev/null || fail "$name installation failed"
  else
    "$deploy" "$@" --payer "$payer" > "$scratch/$name.txt"
  fi
  jq -Rse --arg guest "$name" --arg account "$expected" '
    split("\n") as $lines
    | [$lines[] | select(startswith("program_account=")) | ltrimstr("program_account=")] as $accounts
    | [$lines[] | select(startswith("image_id=")) | ltrimstr("image_id=") | fromjson] as $images
    | select($accounts == [$account] and ($images | length) == 1 and ($images[0] | type) == "array")
    | {guest: $guest, program_account: $account, image_id: $images[0]}
  ' "$scratch/$name.txt" > "$output" || fail "unexpected $name installation"
  jq -c . "$output"
}
install_guest token "$token" "$token_bin" --kind token
install_guest ata "$ata" "$ata_bin" --kind ata
install_guest authority "$authority" "$authority_bin" --kind other --header "$authority"
for guest in factory curve lbp; do
  account="$guest"; binary="${guest}_bin"
  install_guest "$guest" "${!account}" "${!binary}" --kind launchpad --header "${!account}" \
    --token-guest "$token_bin" --ata-guest "$ata_bin" --authority-guest "$authority_bin"
done

jq -n --arg url "$endpoint" --arg factory "$factory" --slurpfile curve "$scratch/curve.json" \
  --slurpfile lbp "$scratch/lbp.json" '{sequencer_url: $url, deployments: [
  {factory: $factory, engine: {kind: "bonding-curve", program: $curve[0].program_account}, image_id: $curve[0].image_id},
  {factory: $factory, engine: {kind: "lbp", program: $lbp[0].program_account, namespace_program: $curve[0].program_account}, image_id: $lbp[0].image_id}
]}' > "$scratch/profile.json"

export LAUNCHPAD_LOCAL_CREATOR="$(fixture_signer 11)" LAUNCHPAD_LOCAL_PARTICIPANT="$(fixture_signer 12)"
export LAUNCHPAD_LOCAL_SUCCESSOR="$(fixture_signer 13)" LAUNCHPAD_LOCAL_NEXT_ADMIN="$(fixture_signer 14)"
export LAUNCHPAD_LOCAL_COLLATERAL="$(fixture_signer 15)" LAUNCHPAD_LOCAL_INITIAL_HOLDING="$(fixture_signer 16)"
export LAUNCHPAD_LOCAL_FACTORY_ELF="$factory_bin" LAUNCHPAD_LOCAL_FACTORY_ACCOUNT="$factory"
export LAUNCHPAD_LOCAL_AUTHORITY_ELF="$authority_bin" LAUNCHPAD_LOCAL_LBP_ACCOUNT="$lbp"
export LAUNCHPAD_LOCAL_NAMESPACE="$payer" LAUNCHPAD_LOCAL_TREASURY="$treasury"
export LAUNCHPAD_LOCAL_CURVE_ELF="$curve_bin" LAUNCHPAD_LOCAL_CURVE_ACCOUNT="$curve"
run_test() {
  CARGO_TARGET_DIR="$cache/cli" cargo +"$ACTOR_RUST_VERSION" test --locked -p launchpad-cli --features standalone-test \
    --test local_node "$@"
}
if $private_buy; then
  export LAUNCHPAD_LOCAL_TOKEN_ELF="$token_bin" LAUNCHPAD_LOCAL_ATA_ELF="$ata_bin"
  export LAUNCHPAD_LOCAL_PRIVATE_BUY_ELF="$app_guests/$guest_suffix/private_curve_buy_check.bin"
  test_name='journeys::sales::private_curve_buy::demonstrate_private_curve_buy_on_standalone_lez'
  if $direct_buy; then test_name='journeys::sales::private_curve_buy::direct::direct_buy_on_standalone_lez'; fi
  run_test --no-run
  if ! run_test "$test_name" -- --exact --ignored --test-threads=1 > /dev/null 2>&1; then
    stage='start' result='private bonding-curve buy failed'
    if [ -f "$scratch/private-stage" ]; then
      label="$(< "$scratch/private-stage")"
      if [[ "$label" == rollback-* ]]; then result='private bonding-curve buy rollback unverified'; fi
      if [[ "$label" == lost-reply-* ]]; then result='private bonding-curve buy recovery unverified'; fi
      case "$label" in
        direct-setup|direct-exact-input|direct-exact-output|direct-price-move|direct-send|\
        direct-receipt|direct-balances|direct-claim-output|direct-claim-change) stage="$label" ;;
        setup) stage='sale setup' ;;
        private-setup) stage='private Token holding setup and funding' ;;
        mixed-send) stage='mixed transaction submission' ;;
        verify-returns) stage='private return checks' ;;
        deferred-setup) stage='deferred return setup' ;;
        deferred-buy) stage='deferred buy' ;;
        deferred-balances) stage='balance checks before collection' ;;
        claim-output) stage='launch token claim' ;;
        claim-change) stage='collateral change claim' ;;
        rollback-setup) stage='rollback sale setup' ;;
        rollback-send) stage='rollback transaction submission' ;;
        rollback-receipt) stage='rollback receipt checks' ;;
        rollback-state) stage='rollback state checks' ;;
        rollback-token-call) stage='proof of the final Token call' ;;
        lost-reply-setup) stage='lost-reply sale setup' ;;
        lost-reply-send) stage='lost-reply submission' ;;
        lost-reply-restart) stage='private wallet restart' ;;
        lost-reply-receipt) stage='original receipt lookup' ;;
        lost-reply-sync) stage='private wallet sync' ;;
        lost-reply-returns) stage='recovered private returns' ;;
        lost-reply-effects) stage='pool and public residue checks' ;;
      esac
    fi
    reason=''
    if [ -f "$scratch/private-error" ]; then
      label="$(< "$scratch/private-error")"
      case "$label" in
        'Unauthorized'|'InvalidMessage'|'InvalidState'|'InvalidPool'|'InvalidToken'|'Underfunded'|'WrongAccount'|\
        'expected a buy'|'expected a private buy'|'insufficient balance'|'curve operation failed'|'ATA owner must authorize'|\
        'assertion failed: input.from.is_none()'|'assertion failed: input.grants.contains'|'sender holding must authorize'|\
        'invalid mixed input'|'execution rules rejected a guest call'|'execution budget exceeded'|\
        'unknown guest program'|'guest execution failed'|'proof build failed'|'mixed transaction build failed'|\
        'node rejected submission'|'wallet could not submit the mixed transaction') reason=": $label" ;;
      esac
    fi
    fail "$result during $stage$reason"
  fi
  [ -f "$scratch/private-stage" ] && [ "$(< "$scratch/private-stage")" = complete ] \
    || fail 'private bonding-curve buy did not complete'
  if $direct_buy; then
    printf 'Direct bonding-curve buy passed on the local node in RISC0 development mode\n'
    exit 0
  fi
  printf 'Private bonding-curve buy, separate claims, rollback, and lost-reply recovery passed on the local node in RISC0 development mode\n'
else
  run_test demonstrate_sale_journeys_on_standalone_lez -- --ignored --nocapture --test-threads=1
fi
