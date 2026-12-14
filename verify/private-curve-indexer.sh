# Sourced only by demo-standalone.sh --private-curve-buy --with-indexer.
indexer_name=''
resolver_image=''
bedrock_compose=()

start_local_bedrock() {
  local snapshot="$scratch/lez" home="$scratch/bedrock-home"
  local docker_config="${DOCKER_CONFIG:-$HOME/.docker}"
  local bedrock_port
  git clone --quiet --no-local --no-checkout "$lez" "$snapshot" > "$scratch/bedrock.log" 2>&1 &&
    git -C "$snapshot" checkout --quiet --detach "$ACTOR_LEZ_REV" >> "$scratch/bedrock.log" 2>&1 ||
    fail 'local Bedrock snapshot failed'
  mkdir "$home"
  bedrock_port="$(loopback_port)"
  bedrock_url="http://127.0.0.1:$bedrock_port"
  project="launchpad-$(basename "$scratch" | cut -d. -f2 | tr '[:upper:]' '[:lower:]')"
  resolver_image="$project-bedrock-resolver"

  printf 'Resolving local Bedrock at the LEZ pin\n'
  env -u DOCKER_DEFAULT_PLATFORM docker build --file "$snapshot/bedrock/tools/resolver.Dockerfile" \
    --tag "$resolver_image" "$snapshot/bedrock/tools" >> "$scratch/bedrock.log" 2>&1 &&
    env -u DOCKER_DEFAULT_PLATFORM HOME="$home" CARGO_HOME="$home/.cargo" DOCKER_CONFIG="$docker_config" \
      BEDROCK_RESOLVER_IMAGE="$resolver_image" \
      just --working-directory "$snapshot" --justfile "$snapshot/Justfile" resolve-bedrock-node >> "$scratch/bedrock.log" 2>&1 ||
    fail 'official Bedrock resolver failed'

  bedrock_compose=(env -u DOCKER_DEFAULT_PLATFORM LEZ_COMPOSE_BEDROCK_PORT="$bedrock_port"
    LEZ_COMPOSE_BEDROCK_DEPLOYMENT_SETTINGS=./deployment-settings.yaml
    docker compose --env-file /dev/null --project-name "$project" --file "$snapshot/bedrock/docker-compose.yml")
  "${bedrock_compose[@]}" up --build --wait --wait-timeout 90 >> "$scratch/bedrock.log" 2>&1 ||
    fail 'local Bedrock did not start on loopback'
}

cleanup_local_indexer() {
  if [ -n "${indexer_name:-}" ]; then
    docker rm --force "$indexer_name" >/dev/null 2>&1 || true
  fi
  if [ -n "${bedrock_compose[0]:-}" ]; then
    "${bedrock_compose[@]}" down --volumes --rmi local >/dev/null 2>&1 || true
  fi
  if [ -n "${resolver_image:-}" ]; then
    docker image rm "$resolver_image" >/dev/null 2>&1 || true
  fi
}

start_local_indexer() {
  local curve_program="$1" channel_id indexer_port
  local image='harbor.status.im/logos-blockchain/logos-execution-zone/indexer_service:v0.4.1@sha256:ee018bd7d7d349a628cc5f0cabb766adce5671ad6d7c02c9e3b498f2ae6043ad'
  channel_id="$(rpc getChannelId 2>/dev/null | jq -er '.result | select(test("^[0-9a-f]{64}$"))' 2>/dev/null)" ||
    fail 'could not read the local sequencer channel ID'
  indexer_port="$(loopback_port)"
  indexer_url="http://127.0.0.1:$indexer_port"
  mkdir "$scratch/indexer-data"
  # SaleEventV1 selector, as in the generated on-chain IDL.
  jq -n --arg channel "$channel_id" --arg curve "$curve_program" '{
    channel_id: $channel,
    bedrock_config: {addr: "http://logos-blockchain-node-0:18080"},
    consensus_info_polling_interval: "1s",
    allow_chain_reset: false,
    event_filter: {sources: [{program_id: $curve, selectors: ["e1961d35ac82206c"]}]}
  }' > "$scratch/indexer.json"
  indexer_name="$project-indexer"
  # Replay verifies the disposable wallet's development proofs.
  docker run --detach --platform linux/amd64 --name "$indexer_name" --network "${project}_default" \
    --publish "127.0.0.1:$indexer_port:8779" --env RISC0_DEV_MODE=1 \
    --volume "$scratch/indexer.json:/etc/indexer_service/indexer_config.json:ro" \
    --volume "$scratch/indexer-data:/var/lib/indexer_service" \
    "$image" indexer_service /etc/indexer_service/indexer_config.json --data-dir /var/lib/indexer_service \
    > "$scratch/indexer-start.log" 2>&1 || fail 'stock local indexer did not start'
}

block_response() {
  local url="$1" method="$2" block="$3"
  curl --noproxy '*' --max-time 2 -fsS "$url" -H 'Content-Type: application/json' \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"$method\",\"params\":[$block]}"
}

sequencer_block_hash() {
  # LEZ v0.4.1 getBlock returns a base64 Borsh Block. Its header starts with ID, previous hash and hash.
  block_response "$endpoint" getBlock "$1" | python3 -I -c '
import base64, json, struct, sys
block = base64.b64decode(json.load(sys.stdin)["result"], validate=True)
block_id, block_hash = struct.unpack_from("<Q32x32s", block)
if block_id != int(sys.argv[1]):
    sys.exit(1)
print(block_hash.hex())
' "$1"
}

indexer_block_hash() {
  block_response "$indexer_url" getBlockById "$1" |
    jq -er --argjson block "$1" '
      .result.header | select((.block_id | tonumber) == $block) | .hash | select(test("^[0-9a-f]{64}$"))'
}

wait_for_indexed_blocks() {
  local first="$1" last="$2" label="$3" block expected actual deadline=$((SECONDS + 180))
  for ((block = first; block <= last; block++)); do
    expected="$(sequencer_block_hash "$block" 2>/dev/null)" ||
      fail "$label: could not read sequencer block $block"
    while ! actual="$(indexer_block_hash "$block" 2>/dev/null)"; do
      if [ "$(docker inspect --format '{{.State.Running}}' "$indexer_name" 2>/dev/null)" != true ]; then
        fail "$label: stock indexer exited before indexing block $block"
      fi
      ((SECONDS < deadline)) || fail "$label: stock indexer did not return block $block"
      sleep 1
    done
    [ "$expected" = "$actual" ] || fail "$label: block $block hash differs between sequencer and indexer"
  done
  printf 'Indexed %s: block hashes match (%s through %s)\n' "$label" "$first" "$last"
}

sequencer_tip() {
  rpc getLastBlockId 2>/dev/null | jq -er '.result | tostring | select(test("^[1-9][0-9]*$"))' 2>/dev/null
}

redact_install_failure() {
  awk '
    /^Error: segment [0-9]+ transaction did not finalize$/ { reason = "segment transaction did not finalize" }
    /^Error: failed to upload segment [0-9]+$/ { reason = "segment submission failed" }
    /^Error: header transaction did not finalize$/ { reason = "header transaction did not finalize" }
    /^Error: failed to create header$/ { reason = "header submission failed" }
    /^Error: --header must be a public account in the deployment wallet$/ { reason = "deployment wallet does not own the header" }
    /^Error: read guest binary / { reason = "could not read guest binary" }
    END { if (reason) print ": " reason }
  '
}
