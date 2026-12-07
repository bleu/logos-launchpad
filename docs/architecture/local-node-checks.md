# Standalone LEZ checks

Run these checks on demand against LEZ v0.4.1. Use a separate Bash shell from the Launchpad root. Use a fresh node home, a fresh wallet home and upstream test accounts. The standalone checks stay on loopback. Do not use real funds. Keep wallet storage, private keys, recovery phrases and signed transactions out of logs and commits.

## Start the node

Use the [pinned tools and emergency-authority fixture](workspace-guide.md#build-contexts). Run `source verify/token-ata-fixtures.env` for these wallet and namespace checks, which do not create sales. Set `LEZ_SRC` to a separate LEZ checkout at the `ACTOR_LEZ_REV` in [`verify/actor-tools.env`](../../verify/actor-tools.env). Make sure no process is listening on port 3040. If the port is in use, choose an unused port and replace 3040 in the commands and wallet config below. Build both upstream binaries and start the standalone sequencer:

```sh
scratch=$(mktemp -d)
export LEE_WALLET_HOME_DIR="$scratch/wallet"
export LEE_WALLET_PASSWORD='' SUPPRESS_VERBOSE_PRINTS=1
export RISC0_SERVER_PATH="$(command -v r0vm)" RISC0_DEV_MODE=1 RUST_LOG=warn
unset SEQUENCER_CONFIG SEQUENCER_GOSSIP_BOOTSTRAP_PEER
unset OTEL_EXPORTER_OTLP_TRACES_ENDPOINT OTEL_EXPORTER_OTLP_ENDPOINT
mkdir -m 700 "$LEE_WALLET_HOME_DIR"
CARGO_TARGET_DIR="$scratch/lez-target" cargo +1.98.1 build --manifest-path "$LEZ_SRC/Cargo.toml" \
  --locked -p sequencer_service -p wallet --features sequencer_service/standalone
node="$scratch/lez-target/debug/sequencer_service"
wallet="$scratch/lez-target/debug/wallet"
"$node" setup "$scratch/node" --config "$LEZ_SRC/lez/sequencer/service/networks/local.json" \
  --funding-public-key 2e03b2eff5a45478e7e79668d2a146cf2c5c7925bce927f2b1c67f2ab4fc0d26 --create-channel
"$node" start "$scratch/node" --rpc-listen-address 127.0.0.1:3040 \
  --metrics-listen-address 127.0.0.1:0 --gossip-listen-addr 127.0.0.1:0 &
node_pid=$!
```

Wait until the new process is running and `getLastBlockId` returns block 1 or later. To check restart, stop it with `kill "$node_pid"` and wait for it to exit. Repeat the `start` and `node_pid=$!` lines with the same node home. The node must still return its stored blocks.

```sh
kill -0 "$node_pid" && curl --noproxy '*' -fsS http://127.0.0.1:3040 -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"getLastBlockId"}'
```

Copy `$LEZ_SRC/lez/wallet/configs/debug/wallet_config.json` into `$LEE_WALLET_HOME_DIR` and set `sequencer.sequencer_addr` to `http://127.0.0.1:3040`. Use `$wallet` to import the two test accounts from the [v0.4.1 `wallet-import-test-accounts` recipe](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/Justfile#L175-L179). Redirect the first wallet invocation's output to `/dev/null`. It can print a recovery phrase even with `SUPPRESS_VERBOSE_PRINTS=1`. Do not copy the private keys into this repository.

## Check the Rust wallet

From the Launchpad root, set `CURVE_EMERGENCY_AUTHORITY` as shown in the [workspace guide](workspace-guide.md#build-contexts). Set the test accounts to plain base58 IDs, without `Public/`. Run one wallet test at a time so the tests do not use the same signer nonce:

```sh
export LAUNCHPAD_LOCAL_SENDER=CcW7moBaTvevSPRaSVh7MWobnDkReSjb7Bnvdaqk7oaP
export LAUNCHPAD_LOCAL_RECIPIENT=D2c6uvpxM7wVUTZsxbc6gdeqiPWfSU5WkE6ymPRh276F
cargo +1.98.1 test --locked -p launchpad-cli --test local_node wallet_ -- --ignored --nocapture --test-threads=1
```

A send response can show that the node received the transaction. The transaction lookup gives the inclusion block, and the receipt gives the execution result. A failed receipt can still cost a fee. For a Launchpad write, copy the signed hash shown before the send and run `launchpad tx-status <hash>` on the same node. See the [public CLI write result rules](workspace-guide.md#cli-sale-creation-reads-and-public-write-results). The standalone node simulates Bedrock, so its block status does not prove base-chain finality. These checks use the Rust wallet only.

## Select a factory header before building

Create an unused public account in the deployment wallet before you build the curve and LBP guests. Use this account only for the factory program header. Do not fund it or use it as a payer. For the standalone checks, use the disposable wallet above:

```sh
"$wallet" account new public --label launchpad-factory
FACTORY_HEADER="$("$wallet" account id --account-id launchpad-factory)"
```

The wallet prints the header account in base58. Export the same account as 64 hex digits for the build, with no prefix:

```sh
LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$(python3 - "$FACTORY_HEADER" <<'PY'
import sys

alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
value = 0
for digit in sys.argv[1]:
    value = value * 58 + alphabet.index(digit)
print(value.to_bytes(32, "big").hex())
PY
)"
export LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT
```

For a Launchpad deployment that will run sales, select separate Token and ATA header accounts. Export their hex addresses as `LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT` and `LAUNCHPAD_ATA_PROGRAM_ACCOUNT` before the build. Deploy the trusted guests with `--kind token` and `--kind ata`; these options use the selected addresses. Deploy the sale programs with `--kind launchpad --token-guest "$TOKEN_BIN" --ata-guest "$ATA_BIN"`. The two paths must point to trusted local guest builds. Before the first deployment write, the helper checks both installed headers against those images.

Build the application guests with these pins. When you deploy `factory.bin`, pass `--header "$FACTORY_HEADER"` to `deploy_local_guest`. The example rejects a header outside the wallet or already present on the target. It creates a fresh header if you omit the flag. Check that the factory's `program_account_hex` matches the build pin. If you change the factory header, rebuild the curve and LBP guests before deployment.

## Configure a namespace

With the same test accounts and `CURVE_EMERGENCY_AUTHORITY` set, build and deploy the compatibility authority guest. Keep the selected factory pin for the application guest build below. The namespace check does not create a sale, so it does not need the factory installed.

```sh
export CARGO_TARGET_DIR="$scratch/launchpad-target"
export RISC0_BUILD_LOCKED=1
unset RISC0_SKIP_BUILD LAUNCHPAD_AUTHORITY_PROGRAM_ACCOUNT
cargo +1.98.1 build --locked --manifest-path packages/lez-compat/methods/Cargo.toml
compat_elf="$CARGO_TARGET_DIR/riscv-guest/lez-compat-methods/lez-compat-guests/riscv32im-risc0-zkvm-elf/release/compat_authority.bin"
cargo +1.98.1 run --locked -p launchpad-cli --example deploy_local_guest -- "$compat_elf" --payer "$LAUNCHPAD_LOCAL_SENDER"
```

Copy `program_account_hex` into `LAUNCHPAD_AUTHORITY_PROGRAM_ACCOUNT` (64 hex characters, no prefix). Select `standalone-test` for both the curve guest and the CLI so they use the same deployed authority. Normal builds ignore the variable and keep the fixed role-authority address. Stock standalone LEZ has no program at that address.

```sh
export LAUNCHPAD_AUTHORITY_PROGRAM_ACCOUNT='<program_account_hex from the authority deployment>'
cargo +1.98.1 build --locked --features standalone-test --manifest-path methods/Cargo.toml
export LAUNCHPAD_LOCAL_CURVE_ELF="$CARGO_TARGET_DIR/riscv-guest/launchpad_methods/launchpad_programs/riscv32im-risc0-zkvm-elf/release/curve.bin"
cargo +1.98.1 run --locked -p launchpad-cli --example deploy_local_guest -- "$LAUNCHPAD_LOCAL_CURVE_ELF" --payer "$LAUNCHPAD_LOCAL_SENDER"
```

Use the `program_account` value from the curve deployment. It is a base58 address. The test expects `launchpad configure` to report `executed`. It then checks the receipt and inclusion block independently and reads the saved settings with `launchpad namespace-info`.

```sh
export LAUNCHPAD_LOCAL_CURVE_ACCOUNT='<program_account from the curve deployment>'
export LAUNCHPAD_LOCAL_NAMESPACE="$LAUNCHPAD_LOCAL_SENDER"
export LAUNCHPAD_LOCAL_TREASURY="$LAUNCHPAD_LOCAL_RECIPIENT"
cargo +1.98.1 test --locked -p launchpad-cli --features standalone-test --test local_node configure_namespace_on_standalone_lez -- --ignored --nocapture
```

When done, stop the node with `kill "$node_pid"`, then wait for it to exit. Delete the scratch directory created above. It contains unencrypted test wallet keys.

## Deploy a guest to a public testnet

Run the [local execution checks](workspace-guide.md#manual-full-checks) and select the [pinned tools](workspace-guide.md#build-contexts). Confirm LEZ v0.4.1 support with the testnet operator. Get the expected zone ID from a trusted source separate from the RPC response. A zone match checks identity. It does not check the software version.

Use a dedicated test wallet. Fund only the payer for deployment. Create separate public accounts for the Token, ATA and Role Authority headers. Use a separate account for the emergency authority. Do not use standalone fixture accounts or a wallet with real funds. In the existing `wallet_config.json`, set `sequencer.sequencer_addr` to the exact HTTPS endpoint. If `zone_id` is set, it must match the expected zone.

Create `.local/launchpad/public-deploy.json` in this worktree. This file is ignored by Git. Use these fields and replace the placeholder values. Do not put wallet passwords or keys in this file.

```json
{
  "endpoint": "https://testnet.example",
  "zone": "<operator-confirmed zone ID, 64 hex digits>",
  "wallet_home": "/absolute/path/to/test-wallet",
  "payer": "<base58 account ID>",
  "token": "<base58 header ID>",
  "ata": "<base58 header ID>",
  "authority": "<base58 Role Authority header ID>",
  "emergency_authority": "<base58 account ID>"
}
```

From the Launchpad root, run `prepare` first. It builds the vendored Token and ATA guests and `compat_authority`. It checks the zone, payer balance and headers without opening wallet storage. Review the output. Run `deploy` yourself in a normal terminal. This command can open the wallet, sign and spend test funds.

```sh
bash scripts/public-deploy.sh prepare
bash scripts/public-deploy.sh deploy
```

`deploy` uses the saved binaries and settings without rebuilding. It checks all headers before any upload. It skips an installed guest only if its immutable loader header has the expected image ID. For each new write, it waits up to five minutes for a successful receipt and matching loader state. It retries timed-out confirmation reads within that limit. It does not resend a write. These checks do not prove base-chain finality. Each segment and header costs a fee. A positive payer balance does not show that it covers all uploads.

### Deploy Factory, Curve and LBP

After the dependency stage passes, add `factory`, `curve` and `lbp` to the JSON file. Use reserved base58 header IDs from the same test wallet. The normal Role Authority pin in [`crates/curve-core/build.rs`](../../crates/curve-core/build.rs) must match the verified Role Authority header. Review and change that pin separately if required. Do not use `standalone-test` to override it. The script checks the installed dependencies against the saved dependency binaries before it builds the application guests.

```sh
bash scripts/public-deploy.sh prepare launchpad
bash scripts/public-deploy.sh deploy launchpad
```

### If an upload stops

Keep `.local/launchpad/attempts/` and the prepared files. An interrupted upload can spend fees without installing a header. `deploy` skips a matching immutable header. If the header is absent after an attempt, it stops. Rebuilding does not clear an attempt. If a stopped process left `public-deploy.lock`, remove only the empty lock directory after you confirm that the script and its helper are no longer running.

For a stopped Factory upload with a saved `upload/` journal, run this command from the Launchpad root. Use `curve` or `lbp` in place of `factory` if that guest stopped.

```sh
bash scripts/public-deploy.sh resume launchpad factory
```

The script builds only the host helper and keeps the saved guest binaries. Before it opens the wallet, it checks the recorded transactions and live segments on the expected zone. If any result is unknown or conflicts with the saved plan, it stops. If the header is missing, recovery can sign and spend test funds for the remaining writes. It keeps the original journal and records new writes in `recovery/`.

If recovery stops, keep both journals and ask the testnet operator to check the saved hashes. Do not start a second paid recovery. After the recovered header passes its check, run `bash scripts/public-deploy.sh deploy launchpad` to install the other application guests that are still missing.

Use this command only if the old helper stopped while waiting for the first Token segment. Use the last hash that the helper printed. If you cannot confirm which write was last, ask the testnet operator to check before you proceed.

```sh
bash scripts/public-deploy.sh resume token <last-submitted-segment-hash>
```

`resume` checks the receipt and the live segment against the saved Token binary before it opens the wallet. It builds only the host helper. If the Token header is still missing, it reuses the paid segment and sends only the missing Token writes. If recovery stops again, keep the recovery record and check the saved hashes with the operator. Do not start another paid recovery. After Token passes, run `bash scripts/public-deploy.sh deploy` for ATA and Role Authority.
