# Standalone LEZ checks

Run these checks from the Launchpad root in a separate Bash shell. Use a disposable LEZ v0.4.1 node and wallet on loopback. Do not use real funds or log wallet keys, recovery phrases, or signed transactions.

## Run the sale check

Install the [pinned tools](workspace-guide.md#build-contexts), `curl`, `jq`, and Python 3. Point `LEZ_SRC` at a clean checkout of `ACTOR_LEZ_REV` in [`verify/actor-tools.env`](../../verify/actor-tools.env).

```sh
LEZ_SRC=/path/to/lez bash verify/demo-standalone.sh
```

The command uses a fresh standalone node and test wallet. It reuses builds in `target/standalone/` and removes the node data and wallet when it exits. The CLI creates one token and trades it in two concurrent sales. A failed deposit between the two sale creations must leave the creator's balance unchanged and create no sale or pool.

The CLI also runs bonding-curve, fixed-price, and weighted sales through funding, trades, and manual settlement. The suite checks competing buys and failed trades against execution receipts and on-node balances. It also checks role changes, fee collection and rollback, and recovery from a lost sale creation reply.

The [standalone job in Rust CI](../../.github/workflows/ci.yml) runs the same command. For individual wallet and namespace checks, use the manual steps below.

## Private bonding-curve buy check

Install the [pinned tools](workspace-guide.md#build-contexts), `curl`, `jq`, and Python 3. From the Launchpad root, clone LEZ at the pinned revision into a sibling directory, or use an existing clean checkout at that revision. The runner builds the [vendored Token and ATA guests](../../third-party/lez-programs/README.md) and starts a disposable node and wallet. No wallet setup or funds are required.

```sh
git clone https://github.com/logos-blockchain/logos-execution-zone.git ../logos-execution-zone
git -C ../logos-execution-zone checkout --detach 347821138182b9daf09b5a8472ef003d959f51b2
LEZ_SRC=../logos-execution-zone bash verify/demo-standalone.sh --private-curve-buy
```

This development check uses a temporary public trader. It tests separate claims but does not test [direct private payment](private-participation.md) or a price change during proving.

The buy check verifies that one exact-output buy on a bonding-curve sale without an allowlist returns the purchased launch tokens and unused collateral to private Token holdings in the same transaction. Neither return needs a claim or a second send. Both public trader holdings are empty after the buy.

The deferred check uses another exact-output buy. The SDK prepares missing private holdings before the buy and skips setup for matching holdings. The wallet receives two pending Token messages at blinded addresses. Neither private holding has a balance after the buy. The first claim credits only the launch tokens. The second credits the collateral change. Neither message remains pending.

The rollback check uses a separate sale and a fresh public trader. The final Token transfer asks for one unit more than the public collateral holding contains. The check matches that call to a failed receipt in the inclusion block and verifies that the sale, pool, vaults, and public and private Token holdings stay unchanged. The runner keeps raw node traces and private wallet data out of its logs.

The lost-reply check drops the submission reply after the node accepts the buy. A fresh process opens the disposable wallet and the SDK's local attempt record. It finds the original receipt and syncs both private Token returns without a second buy.

The check uses `RISC0_DEV_MODE=1` and a public fee payer. It checks local execution, inclusion, and recovery. It does not check real proof verification, base-chain finality, private gas refunds, or Wallet Provider approval. The product route remains disabled.

## Direct private payment check

Run each standalone check separately. They share the CLI build directory.

```sh
LEZ_SRC=../logos-execution-zone bash verify/demo-standalone.sh --direct-curve-buy
```

The runner pins the payment guest in a standalone build of the bonding curve. The buyer pays the pool vault directly from a private Token holding. A public trade moves the price after preparation. The exact-input buyer collects fewer tokens within the approved limit. The exact-output buyer collects the requested tokens, then claims unused collateral separately.

A third buy allows no price change. After another buyer moves the price, the node rejects the transaction. The check verifies that the buyer keeps the payment, the pool and both vaults stay unchanged, and neither destination receives a credit.

The check uses a public fee payer and `RISC0_DEV_MODE=1`. It does not verify private fee refunds, real proofs or finality. Ordinary builds reject direct private buys.

The test controls the price change and can calculate the expected credits. A wallet that restarts after a confirmed buy cannot use a new quote to recover those amounts. The pinned LEZ receipt reports success and fees. Pending Token messages do not identify the transaction that created them. Until the SDK can verify the pool event for that transaction, collection stays pending. See the [recovery test](../../crates/launchpad-client/tests/private_collection.rs).

## Start the node

Set up the [pinned tools and emergency-authority fixture](workspace-guide.md#build-contexts). Set `LEZ_SRC` to a separate LEZ checkout at `ACTOR_LEZ_REV` in [`verify/actor-tools.env`](../../verify/actor-tools.env). If port 3040 is in use, choose a free port and use it in the commands and wallet config below.

```sh
source verify/token-ata-fixtures.env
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

Wait for `getLastBlockId` to return block 1 or later. To check restart, stop the node, wait for it to exit, and repeat the `start` and `node_pid=$!` lines with the same node home. Check that the node still returns its stored blocks.

```sh
kill -0 "$node_pid" && curl --noproxy '*' -fsS http://127.0.0.1:3040 -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"getLastBlockId"}'
```

Copy `$LEZ_SRC/lez/wallet/configs/debug/wallet_config.json` into `$LEE_WALLET_HOME_DIR` and set `sequencer.sequencer_addr` to `http://127.0.0.1:3040`. Use `$wallet` to import the two accounts from the [v0.4.1 `wallet-import-test-accounts` recipe](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/Justfile#L175-L179). Redirect the first wallet command's output to `/dev/null`. It can print a recovery phrase even with `SUPPRESS_VERBOSE_PRINTS=1`.

## Check the Rust wallet

Use base58 account IDs without `Public/`. Run the tests in series so they do not use the same signer nonce.

```sh
export LAUNCHPAD_LOCAL_SENDER=CcW7moBaTvevSPRaSVh7MWobnDkReSjb7Bnvdaqk7oaP
export LAUNCHPAD_LOCAL_RECIPIENT=D2c6uvpxM7wVUTZsxbc6gdeqiPWfSU5WkE6ymPRh276F
cargo +1.98.1 test --locked -p launchpad-cli --test local_node wallet_ -- --ignored --nocapture --test-threads=1
```

A transaction receipt gives the execution result. For a Launchpad write, use `launchpad tx-status <hash>` on the same node. See the [CLI write result rules](workspace-guide.md#cli-sale-creation-reads-and-public-write-results). Standalone blocks do not prove base-chain finality.

## Configure a namespace

Deploy the compatibility Role Authority guest with the same test wallet.

```sh
export CARGO_TARGET_DIR="$scratch/launchpad-target"
export RISC0_BUILD_LOCKED=1
unset RISC0_SKIP_BUILD LAUNCHPAD_AUTHORITY_PROGRAM_ACCOUNT
cargo +1.98.1 build --locked --manifest-path packages/lez-compat/methods/Cargo.toml
compat_elf="$CARGO_TARGET_DIR/riscv-guest/lez-compat-methods/lez-compat-guests/riscv32im-risc0-zkvm-elf/release/compat_authority.bin"
cargo +1.98.1 run --locked -p launchpad-cli --example deploy_local_guest -- "$compat_elf" --payer "$LAUNCHPAD_LOCAL_SENDER"
```

Use `program_account_hex` from that deployment. The `standalone-test` feature lets the Curve guest and CLI use that address instead of the fixed Role Authority address. The build needs a Factory address, but this check does not create a sale or deploy Factory. Use the test fixture only for this local build.

```sh
export LAUNCHPAD_AUTHORITY_PROGRAM_ACCOUNT='<program_account_hex from the authority deployment>'
export LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT="$(< verify/fixtures/factory-program-account.hex)"
cargo +1.98.1 build --locked --features standalone-test --manifest-path methods/Cargo.toml
export LAUNCHPAD_LOCAL_CURVE_ELF="$CARGO_TARGET_DIR/riscv-guest/launchpad_methods/launchpad_programs/riscv32im-risc0-zkvm-elf/release/curve.bin"
cargo +1.98.1 run --locked -p launchpad-cli --example deploy_local_guest -- "$LAUNCHPAD_LOCAL_CURVE_ELF" --payer "$LAUNCHPAD_LOCAL_SENDER"
```

Use the base58 `program_account` from the Curve deployment. The test configures the namespace through the CLI, checks the receipt, and reads back the settings.

```sh
export LAUNCHPAD_LOCAL_CURVE_ACCOUNT='<program_account from the curve deployment>'
export LAUNCHPAD_LOCAL_NAMESPACE="$LAUNCHPAD_LOCAL_SENDER"
export LAUNCHPAD_LOCAL_TREASURY="$LAUNCHPAD_LOCAL_RECIPIENT"
cargo +1.98.1 test --locked -p launchpad-cli --features standalone-test --test local_node configure_namespace_on_standalone_lez -- --ignored --nocapture
```

Stop the node with `kill "$node_pid"` and wait for it to exit. Delete the scratch directory. It contains unencrypted test wallet keys.

## Deploy a guest to a public testnet

See the [public testnet deployment guide](public-testnet-deploy.md). Do not use the standalone wallet or fixtures for a public deploy.
