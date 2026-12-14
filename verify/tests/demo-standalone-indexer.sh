#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
fixture="$(mktemp -d "${TMPDIR:-/tmp}/standalone-indexer-test.XXXXXXXX")"
trap 'rm -rf -- "$fixture"' EXIT
mkdir -p "$fixture/verify" "$fixture/bin" "$fixture/lez/lez/sequencer/service/networks" \
  "$fixture/lez/lez/wallet/configs/debug" "$fixture/target/standalone/lez-bedrock/debug" \
  "$fixture/target/standalone/cli/debug/examples"
cp "$root/verify/"{demo-standalone.sh,private-curve-indexer.sh,private-curve-rollback.py,actor-tools.env} "$fixture/verify/"
printf '{}\n' > "$fixture/lez/lez/sequencer/service/networks/local.json"
printf '{}\n' > "$fixture/lez/lez/wallet/configs/debug/wallet_config.json"
printf 'true\n' > "$fixture/verify/check-builds.sh"
source "$fixture/verify/actor-tools.env"
export ACTOR_LEZ_REV FIXTURE_TRACE="$fixture/trace"

cat > "$fixture/bin/git" <<'EOF'
#!/usr/bin/env bash
case "$1:$3" in
  -C:rev-parse) printf '%s\n' "$ACTOR_LEZ_REV" ;;
  -C:diff) exit 0 ;;
  clone:--no-local) [[ "$FIXTURE_CASE" != snapshot-failure ]] && mkdir "$6" ;;
  -C:checkout) [[ "$6" == "$ACTOR_LEZ_REV" && "$2" == "$LAUNCHPAD_LOCAL_DATA/lez" ]] ;;
  *) printf 'fixture revision\n' ;;
esac
EOF
cat > "$fixture/bin/just" <<'EOF'
#!/usr/bin/env bash
set -eu
[[ "$2" == "$LAUNCHPAD_LOCAL_DATA/lez" && "$5" == resolve-bedrock-node ]] || exit 89
[[ "$HOME" == "$LAUNCHPAD_LOCAL_DATA/bedrock-home" && -z "${RISC0_DEV_MODE:-}" ]] || exit 89
printf 'resolved bedrock\n' >> "$FIXTURE_TRACE"
EOF
cat > "$fixture/bin/docker" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
case "$1" in
  image) printf 'image cleanup\n' >> "$FIXTURE_TRACE" ;;
  build) ;;
  compose)
    [[ "$LEZ_COMPOSE_BEDROCK_PORT" =~ ^[0-9]+$ && "$5" == launchpad-* ]] || exit 90
    [[ "$7" == "$LAUNCHPAD_LOCAL_DATA/lez/bedrock/docker-compose.yml" ]]
    printf 'bedrock %s\n' "$8" >> "$FIXTURE_TRACE" ;;
  run)
    [[ "$8" == launchpad-*_default && "${10}" == 127.0.0.1:*:8779 ]] || exit 90
    [[ "${11}" == --env && "${12}" == RISC0_DEV_MODE=1 ]] || exit 90
    [[ "${17}" == harbor.status.im/logos-blockchain/logos-execution-zone/indexer_service:v0.4.1@sha256:ee018bd7d7d349a628cc5f0cabb766adce5671ad6d7c02c9e3b498f2ae6043ad ]] || exit 90
    jq -e '.channel_id == ("ab" * 32) and .allow_chain_reset == false and
      .bedrock_config.addr == "http://logos-blockchain-node-0:18080" and
      .event_filter == {sources: [{program_id: "12345", selectors: ["e1961d35ac82206c"]}]}' \
      "$LAUNCHPAD_LOCAL_DATA/indexer.json" >/dev/null
    printf 'indexer start\n' >> "$FIXTURE_TRACE" ;;
  inspect) printf 'false\n' ;;
  rm) printf 'indexer down\n' >> "$FIXTURE_TRACE"; [[ "$3" == launchpad-*-indexer ]] ;;
  down) printf 'inherited compose cleanup\n' >> "$FIXTURE_TRACE" ;;
  *) exit 91 ;;
esac
EOF
cat > "$fixture/bin/curl" <<'EOF'
#!/usr/bin/env python3
import base64, json, os, pathlib, re, struct, sys
call = json.loads(sys.argv[-1])
assert re.fullmatch(r"http://127\.0\.0\.1:[0-9]+", sys.argv[6])
method = call["method"]
if method == "getLastBlockId":
    result = 2 if pathlib.Path(os.environ["LAUNCHPAD_LOCAL_DATA"], "installed-token").exists() else 1
elif method == "getZoneId":
    result = "1" * 64
elif method == "getChannelId":
    result = "ab" * 32
elif method in ("getBlock", "getBlockById"):
    block = call["params"][0]
    block_hash = bytes([block]) * 32
    if method == "getBlock":
        result = base64.b64encode(struct.pack("<Q32x32s", block, block_hash)).decode()
    else:
        if os.getenv("FIXTURE_CASE") == f"gap-{block}":
            result = None
        else:
            result = {"header": {"block_id": block, "hash": block_hash.hex()}}
            if os.getenv("FIXTURE_CASE") == f"mismatch-{block}":
                result["header"]["hash"] = "ff" * 32
else:
    sys.exit(92)
print(json.dumps({"jsonrpc": "2.0", "id": 1, "result": result}))
EOF
cat > "$fixture/bin/cargo" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
[[ "$1" == +1.98.1 ]]
shift
case "$*" in
  'build --locked --manifest-path '*'/lez/Cargo.toml -p sequencer_service -p wallet')
    [[ "$CARGO_TARGET_DIR" == */lez-bedrock ]]
    printf 'normal sequencer build\n' >> "$FIXTURE_TRACE" ;;
  'build --locked --manifest-path '*'/lez/Cargo.toml'*) exit 93 ;;
  'build --locked '*) ;;
  'test --locked '*--no-run) ;;
  'test --locked '*demonstrate_private_curve_buy_on_standalone_lez*)
    [[ "$LAUNCHPAD_LOCAL_INDEXED_BUY" == 1 && "$RISC0_DEV_MODE" == 1 ]] || exit 94
    printf 'complete' > "$LAUNCHPAD_LOCAL_DATA/private-stage"
    printf '{"amount_out":"100"}\n' > "$LAUNCHPAD_LOCAL_DATA/indexed-buy.json"
    printf 'fixture private output\n' >&2
    printf 'private fixture\n' >> "$FIXTURE_TRACE" ;;
  'run --locked --manifest-path packages/launchpad/core/logic/Cargo.toml --example check_indexed_trade -- '*)
    [[ "$LAUNCHPAD_INDEXER_URL" =~ ^http://127\.0\.0\.1:[0-9]+$ && -z "${RISC0_DEV_MODE:-}" ]] || exit 94
    [[ "$8" == "$LAUNCHPAD_LOCAL_DATA/indexed-buy.json" ]]
    jq -e '.amount_out == "100"' "$8" >/dev/null
    printf 'checker\n' >> "$FIXTURE_TRACE"
    [[ "$FIXTURE_CASE" != checker-failure ]] || exit 96
    printf 'Indexed private-funded buy matched\n' ;;
  *) exit 94 ;;
esac
EOF
cat > "$fixture/target/standalone/lez-bedrock/debug/sequencer_service" <<'EOF'
#!/usr/bin/env bash
set -eu
[[ "$RISC0_DEV_MODE" == 1 ]]
case "$1" in
  setup) jq -e '.bedrock_config.node_url | test("^http://127[.]0[.]0[.]1:[0-9]+$")' "$4" ;;
  start) printf 'fixture private node log\n' >&2; exec sleep 60 ;;
  *) exit 95 ;;
esac
EOF
cat > "$fixture/target/standalone/lez-bedrock/debug/wallet" <<'EOF'
#!/usr/bin/env bash
set -eu
jq -e '.seq_poll_timeout == "1s" and .seq_tx_poll_max_blocks == 60' \
  "$LEE_WALLET_HOME_DIR/wallet_config.json" >/dev/null
printf 'Imported public account Public/12345\n'
EOF
cat > "$fixture/target/standalone/cli/debug/examples/deploy_local_guest" <<'EOF'
#!/usr/bin/env bash
set -eu
if [[ "$3" == token ]]; then
  printf 'install token\n' >> "$FIXTURE_TRACE"
  if [[ "$FIXTURE_CASE" == install-failure ]]; then
    printf 'Error: segment 3 transaction did not finalize\nfixture private output\n' >&2
    exit 97
  fi
  touch "$LAUNCHPAD_LOCAL_DATA/installed-token"
fi
printf 'program_account=12345\nimage_id=[1,2,3,4,5,6,7,8]\n'
EOF
chmod +x "$fixture/bin/"* "$fixture/target/standalone/lez-bedrock/debug/"* \
  "$fixture/target/standalone/cli/debug/examples/deploy_local_guest"

run_case() {
  local scenario="$1" expected_status="$2" pattern="$3" status=0 output
  : > "$FIXTURE_TRACE"
  output="$(env PATH="$fixture/bin:$PATH" TMPDIR="$fixture" LEZ_SRC="$fixture/lez" RISC0_SERVER_PATH=/dev/null \
    GITHUB_ACTIONS=true LEZ_STANDALONE_CACHE_HIT=true RISC0_DEV_MODE=1 FIXTURE_CASE="$scenario" \
    indexer_name=inherited-indexer resolver_image=inherited-resolver bedrock_compose="$fixture/bin/docker" \
    bash "$fixture/verify/demo-standalone.sh" --private-curve-buy --with-indexer 2>&1)" || status=$?
  if [[ "$status" != "$expected_status" || "$output" != *"$pattern"* || "$output" == *'fixture private '* ]]; then
    printf 'Unexpected %s result with status %s:\n%s\n' "$scenario" "$status" "$output" >&2
    exit 1
  fi
  if [[ "$scenario" == snapshot-failure ]]; then
    [[ ! -s "$FIXTURE_TRACE" ]]
  else
    grep -qx 'indexer down' "$FIXTURE_TRACE"
    grep -qx 'bedrock down' "$FIXTURE_TRACE"
  fi
  [[ -z "$(find "$fixture" -name indexed-buy.json -print)" ]]
}

run_case snapshot-failure 1 'local Bedrock snapshot failed'
run_case mismatch-1 1 'genesis: block 1 hash differs'
! grep -Eq 'install token|private fixture|checker' "$FIXTURE_TRACE" || exit 1
run_case install-failure 1 'token installation failed: segment transaction did not finalize'
grep -qx 'install token' "$FIXTURE_TRACE"
! grep -Eq 'private fixture|checker' "$FIXTURE_TRACE" || exit 1
run_case gap-2 1 'first guest installation (Token): stock indexer exited before indexing block 2'
grep -qx 'install token' "$FIXTURE_TRACE"
! grep -Eq 'private fixture|checker' "$FIXTURE_TRACE" || exit 1
run_case checker-failure 1 'indexed sale event check failed'
grep -qx 'private fixture' "$FIXTURE_TRACE"
run_case success 0 'Indexed private-funded buy matched'
[[ "$(grep -E 'normal sequencer build|install token|private fixture|checker' "$FIXTURE_TRACE")" == \
  $'normal sequencer build\ninstall token\nprivate fixture\nchecker' ]]
