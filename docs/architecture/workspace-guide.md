# Workspace guide

The application uses one selected LEZ actor revision. There is no supported legacy lane or deployed state to migrate. [ADR 0034](../adr/0034-lez-v04-migration.md) owns the revision decision; [repository layout](repository-layout.md) defines package roles.

## Light development checks

Run `bash verify/check-dev.sh` for everyday work. It runs locked host tests for the core sale crates, compatibility support, weighted math and launchpad core logic. It uses the checked-in emergency-authority fixture when the variable is unset and omits debug symbols unless the caller selects another setting. It needs host Rust, but no RISC0 tools, node or wallet setup.

Plain `cargo test --locked` selects only the root core crates. Client and CLI tests need explicit package selection or `--workspace`. Guest builds, execution tests and package builds are manual. Light checks do not establish client, wire or runtime compatibility.

## Build contexts

Full checks use LEZ v0.4.1 (`347821138182b9daf09b5a8472ef003d959f51b2`), host Rust 1.98.1, guest Rust 1.94.1, RISC0 3.1.0 and zkOS wrapper 2.2.3. The RISC0 build library is 3.0.7; it has a separate version from the zkVM and executor. The [development base guide](../../packages/lez-compat/README.md) gives installation requirements. Scaffold and SPEL CLI are not required.

Curve host and guest builds require `CURVE_EMERGENCY_AUTHORITY`, a nonzero 64-character hex account ID. For local tests, run this from the repository root:

```sh
export CURVE_EMERGENCY_AUTHORITY="$(< crates/curve-core/tests/fixtures/emergency-authority.hex)"
```

The built guest contains that selection; transaction callers cannot replace it. See [ADR 0028](../adr/0028-token-custody-and-freeze.md).

Application builds require separate `LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT` and `LAUNCHPAD_ATA_PROGRAM_ACCOUNT` pins. For a manual local build, run `source verify/token-ata-fixtures.env`. Curve and LBP guest builds also require `LAUNCHPAD_FACTORY_PROGRAM_ACCOUNT`. Use nonzero 64-digit hex account addresses with no prefix. Use the actual program accounts for [public deployment](public-testnet-deploy.md#deployment-stages). The [local namespace check](local-node-checks.md#configure-a-namespace) uses the Factory test address.

| Workspace | Contents | Command from the repository root |
| --- | --- | --- |
| Root `Cargo.toml` | Curve math, pool, handlers, client and CLI | `cargo +1.98.1 test --workspace --locked` |
| `packages/lez-compat/` | Temporary role authority, clock helpers and IDL tools | See the [development base guide](../../packages/lez-compat/README.md) |
| `third-party/lez-programs/` | Vendored fungible Token and ATA handlers and guests | See the [vendor notes](../../third-party/lez-programs/README.md) |
| `packages/weighted-math/` | Independent kernel, harness and numerical fixtures | `cargo +1.98.1 test --manifest-path packages/weighted-math/Cargo.toml --workspace --locked` |
| Launchpad core workspaces | Separate logic and native adapter workspaces | See the [package README](../../packages/launchpad/README.md) |
| `methods/guest/` | Application actor guest entry points | `RISC0_BUILD_LOCKED=1 cargo +1.98.1 build --manifest-path methods/Cargo.toml --release --locked` |
| `packages/weighted-math/zkvm/` | Weighted-math host/guest parity | `RISC0_BUILD_LOCKED=1 cargo +1.98.1 run --manifest-path packages/weighted-math/zkvm/Cargo.toml --release --locked` |
| `packages/weighted-math/fuzz/` | Weighted trade invariant fuzz target | Run `cargo +nightly fuzz run trade_invariant` from that workspace |

Root Cargo commands do not include nested workspaces. Keep their lockfiles separate. `RISC0_BUILD_LOCKED=1` locks nested guest builds; outer Cargo `--locked` alone does not. Fuzzing needs nightly Rust and `cargo-fuzz`.

## Manual full checks

Run from the repository root after setting `CURVE_EMERGENCY_AUTHORITY` as above:

```sh
bash verify/check-pins.sh
bash verify/check-builds.sh --execution
bash verify/check-idl.sh
```

The build script runs locked host and guest checks and verifies that lockfiles stay unchanged. `check-builds.sh` and `check-weighted-clock.sh` select the local factory, Token and ATA accounts for tests. Do not use these accounts for release builds. For `check-builds.sh --release`, supply the three deployment accounts.

`check-pins.sh` checks application and compatibility dependencies against the selected actor revision. `generate-idl.sh` generates the actor schemas from Rust declarations. `check-idl.sh` checks drift and Borsh wire fixtures. The application schema is [`idl/launchpad.json`](../../idl/launchpad.json); the compatibility schema is separate. The application schema includes serialized private types. Schema `imports` lists parent modules to search when a type is not defined in the current module. The old SPEL instruction schemas are not supported. Regenerate after changing message types; do not edit generated output by hand.

Root handlers accept `ReceiveInput` and return `Result<Response, Error>`. Guests turn handler errors into transaction failure. Program account addresses identify deployments; image IDs identify binaries. Use program account addresses for PDA derivation and callbacks. Rebuild clients and guests together after wire changes. See the [actor interface guide](../../packages/lez-compat/README.md#interfaces-and-addresses).

Application, SDK and CLI timestamps use Unix seconds. Programs convert stored bounds to LEZ milliseconds with checked arithmetic. Response validity windows enforce start-inclusive, end-exclusive inclusion-block time. Saved clock data cannot enforce the current block's deadline. See [sale closing](../adr/0025-sale-closing.md).

Run the [standalone LEZ checks](local-node-checks.md) for sale creation, trades, settlement, and recovery through the CLI and Rust SDK. These integration tests need a disposable node and wallet. Ordinary Cargo test runs ignore them.

Run upstream private-route probes by hand in a separate checkout when you evaluate a candidate dependency. Leave the Launchpad pin unchanged and keep these probes out of CI. See the [local private check and its limits](local-node-checks.md#private-bonding-curve-buy-check).

## CLI sale creation, reads and public write results

Run `launchpad <command> --help` for flags. See the ADRs for [role handover](../adr/0006-namespaces-and-authority.md), [ending rules](../adr/0025-sale-closing.md) and [payouts](../adr/0020-settlement-and-graduation.md). Creator pause and namespace freeze are separate controls. Use `graduate` when a sale has a saved adapter, even when its shares are zero. Check the saved stage before repeating a successful graduation call.

This example uses a disposable local namespace, deployed programs, funded test accounts and a trusted Factory binary. Set the variables to values from that environment. Set `TOKEN` to the launch token definition ID. The creator needs 850 tokens in their ATA for this [deposit](../adr/0031-shared-launch-factory.md#launch-token-and-creator-deposit).

If you need a new token, use a fresh 32-byte hex `TOKEN_SALT`. Set `TOKEN` to `token_definition` in the result. Skip this step for an existing token.

```sh
launchpad --json create-token --creator "$CREATOR" --token-salt "$TOKEN_SALT" \
  --factory-program-account "$FACTORY_ACCOUNT" --factory-program-path "$FACTORY_ELF" \
  --name "Example" --total-supply 2000
```

Use a fresh 32-byte hex sale salt for each sale.

```sh
launchpad --json create-sale --engine bonding-curve --trade-mode buy-and-sell \
  --namespace "$NAMESPACE" --launch-salt "$SALT" --creator "$CREATOR" \
  --factory-program-account "$FACTORY_ACCOUNT" --factory-program-path "$FACTORY_ELF" \
  --engine-program-account "$CURVE_PROGRAM_ACCOUNT" --collateral-definition "$COLLATERAL" \
  --token-definition "$TOKEN" --uri ipfs://example --sale-reserve 800 --creator-allocation 50 \
  --virtual-token-reserve 2000 --virtual-collateral-reserve 100
```

Set `POOL` to the `pool` address in the successful result. If creation reports `verification_failed`, check the acknowledged transaction hash before you retry. See [allowlist setup](allowlist-proof.md) for restricted buys.

Pass `--allow-early-close` to `create-sale` to give the current creator the option to end trading early. Use `close-sale` with the same Factory, namespace and sale salt, and sign as the current creator. Settlement is a separate command. See [ADR 0025](../adr/0025-sale-closing.md#creator-early-close).

### Deployment profile

Save `launchpad_profile.json` next to `wallet_config.json`, or pass `--profile PATH` to a pool command. Use the sequencer URL from the wallet config and public deployment details from a trusted source. Replace the example addresses and image ID with your own values:

```json
{
  "sequencer_url": "http://127.0.0.1:8080",
  "deployments": [
    {
      "factory": "FACTORY_ACCOUNT",
      "engine": { "kind": "bonding-curve", "program": "CURVE_PROGRAM_ACCOUNT" },
      "image_id": [1, 2, 3, 4, 5, 6, 7, 8]
    }
  ],
  "default_participant": "PUBLIC_WALLET_ACCOUNT"
}
```

Fixed-price and weighted sales share the `lbp` engine. For that entry, set `program` to the LBP program account and add `namespace_program` with the namespace program account. Use base58 account addresses. The local deployment helper prints `image_id` as a JSON array. Copy the expected ID from the trusted binary or deployment record. Do not use the live program header as its own pin.

`price` and `sale-info --pool` need neither an image pin nor a signing wallet. `buy` and `sell` need the selected engine's `image_id` and a public account controlled by the wallet. Use `default_participant` or pass `--participant` to override it. Keep keys and membership proofs out of the profile.

### Quote, trade and read sale terms

```sh
launchpad sale-info --pool "$POOL"
launchpad price --pool "$POOL" --tokens 100 --slippage-bps 100
# Set CAP to the maximum spend from the quote before you run this command.
launchpad buy --pool "$POOL" --tokens 100 --max-collateral "$CAP"
```

A quote does not reserve a price. Pass the approved maximum spend or minimum receipt as an absolute limit when you trade later. If you pass `--slippage-bps` to `buy` or `sell` instead, the CLI applies it to a fresh quote. Review the trade and limit before approval. See [ADR 0017](../adr/0017-quotes-and-slippage.md) for the limit rules. A saved sale state does not prove that trading is open. See [allowlist membership](allowlist-proof.md#participant-membership-file) for buys that require a proof.

In Rust, use `TradeClient::prepare` to quote and build a trade for review, then `PreparedTrade::submit` to send it once with the reviewed limit. For a separate `TradeClient::quote`, take the approved amount from its `bound` field and pass it as `TradeLimit::Absolute` for the same pool and order when you prepare the trade. Use the same node for review and submission.

The CLI prints `signed tx_hash=<hash>` to stderr before each public send. This is a signed hash, not a receipt. With `--json`, stdout still contains one result. `executed` requires a successful receipt. `pending` exits with code `3`, retains the hash, and stops later writes.

Before replacing a pending transaction, run `launchpad tx-status <hash>` against the same configured node. It submits nothing and needs no signing wallet. `included` or `unknown` does not establish execution or failure. This command does not verify base-chain finality.

## CI

[Root CI](../../.github/workflows/ci.yml) runs formatting, static pins, mock shell regressions and the light host tests on pushes to `main` and pull requests. The standalone job runs the [sale suite](local-node-checks.md) on a fresh LEZ node alongside the light checks. Full builds, client/CLI and IDL checks, guest parity and node-free execution still require `workflow_dispatch` with `full` enabled. Package installation, app smoke actions, public testnet integration, fuzz campaigns and real proofs remain separate checks.

## Execution and evidence limits

The [six public programs](system.md#public-testnet-program-instances) are installed on the LEZ v0.4.1 testnet. Deployment checks found successful receipts and immutable headers that match the saved images on the expected zone. This does not prove base-chain finality or check namespace setup, sale creation or trading on testnet.

Add `--execution` to `check-builds.sh` to run the contract and signed SDK guest tests without a node. The script builds the application, Role Authority, Token and ATA guests. It also finds the pinned upstream clock guest. Set `LAUNCHPAD_CLOCK_ELF` to override the clock path. Execution needs local processes and IPC. A sandbox rejection is not a passing result.

The [sale tests](../../methods/tests/actor_sale.rs) and [signed SDK tests](../../crates/launchpad-client/tests/role_authority_guest.rs) load the vendored Token and ATA guests at the local program accounts. The SDK tests issue fresh collateral in disposable state. They check [single-transaction creation](../adr/0031-shared-launch-factory.md#shared-setup) for all three sale types, a first buy into an absent ATA, and weighted funding with surplus. A failed buyer credit leaves balances and sale state unchanged. A retry succeeds after the fault is removed.

The contract tests cover trades, fee collection, settlement, graduation, distribution and [allowlisted buys](../../methods/tests/actor_sale/allowlist.rs). The [creator early-close tests](../../methods/tests/actor_sale/early_close.rs) check the exclusive deadline and weighted settlement before the scheduled end. The tests also check payouts to first-use treasury and distribution ATAs. The old Token guest and its state format are not used. Replacing a guest to inject a test fault does not establish live adapter replacement.

The [namespace SDK tests](../../crates/launchpad-client/tests/namespace_admin.rs) check that the current administrator signs the nomination and the nominee signs acceptance. They also check that the SDK stops before submission if the nominee's key is missing or the Role Authority image does not match. These tests use a scripted transport.

Host tests, including scripted CLI and SDK receipts, do not prove guest execution. Local guest execution does not establish real proofs, live sequencer timing, wallet integration, package loading or DEX liquidity. The sale tests check nested calls during pending graduation. They do not cover an adapter that never sends its graduation reply. Adapter size and cost remain unverified. Private routes remain unsupported. See the [private route requirements](private-participation.md#transaction-contract) and [package requirements](../../packages/launchpad/README.md).

The standalone suite checks public creation, trades, and post-close settlement against a disposable sequencer. Its receipts do not prove base-chain finality. The separate delayed-settlement scope item remains unresolved.

For stable release image IDs, the build script requires `/tmp/logos-launchpad-release/source` with `--release`. Build paths can change guest binaries and IDs; cross-OS identity remains unverified. See [verification boundaries](../adr/0022-verification-boundaries.md).

## Licenses

Project-owned launchpad packages use [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at the recipient's option. Weighted math retains its own MIT license and the Balancer comparator notices in `packages/weighted-math/crates/harness/balancer-ref/`. Third-party dependencies keep their own licenses.

## Weighted pricing clock

Normal builds use the upstream clock under [ADR 0026](../adr/0026-lbp-clock-and-poke.md). There is no mock guest or build flag. Run `bash verify/check-weighted-clock.sh` for focused host and sale guest checks, or `bash verify/check-builds.sh --execution` for the full gate with the emergency-authority setup above. Commands use locked dependencies.

Actor execution fixtures use upstream `test-utils` in debug host builds. LEZ rejects that feature in release builds. Guest binaries and production host checks still use release builds. Release-overflow checks keep their release profile.

The [host tests](../../crates/lbp-core/tests/weighted_trading.rs) and [guest tests](../../methods/tests/actor_sale.rs) cover authenticated reads, malformed and block-ID replies, replay rejection, setup bounds, freeze, fractional schedules, checkpoint events and rollback. A real upstream `Tick` changes a later price. Stale-clock fixtures also check inclusion-time rejection without state or nonce changes. These checks do not prove sequencer ordering, timestamp trust or proof generation time.

## Platform replacement checklist

The migration is complete for the selected public actor interfaces, not for all product or readiness requirements. The [dated upstream source check](../research/logos-v02-v04-migration-check.md) is background evidence, not a current compatible dependency set. Temporary support and its source/evidence record remain in the [development base guide](../../packages/lez-compat/README.md).

Each replacement must switch client/program interfaces together, remove superseded temporary code and rerun affected host, wire and guest checks with fresh disposable state. Preserve canonical addresses, token-definition checks, authority, custody, accounting and atomic rollback. No deployed-state conversion or backward compatibility is required.

- [ ] <a id="upstream-token-ata"></a> Replace the [vendored Token and ATA](../../third-party/lez-programs/README.md) when upstream provides versions for the selected LEZ pin and the signed sale checks pass. Verify [token creation and sale funding](../adr/0031-shared-launch-factory.md#launch-token-and-creator-deposit) separately. No existing upstream deployment pair has been verified as a replacement for the vendored pair.
- [ ] <a id="upstream-authority"></a> Replace the [vendored LEZ authority slot](../../third-party/lez-authority/README.md) when upstream supports the selected LEZ revision and the signed role tests pass. Preserve Launchpad's role rules in [ADR 0006](../adr/0006-namespaces-and-authority.md).
- [ ] <a id="upstream-framework"></a> Replace temporary conversion/generation helpers where supported LEZ/SPEL helpers fit. Keep useful repository build, pin, IDL and verification commands; a full framework is not required.
- [ ] <a id="upstream-wallet"></a> Integrate compatible wallet/provider and module interfaces under [ADR 0029](../adr/0029-wallet-integration.md). Use platform network-fee handling; missing support is a platform dependency, not grounds for a replacement wallet or fee mechanism. Finish package loading and backend smoke checks without replacing the existing shells.
- [ ] <a id="deferred-evidence"></a> Complete deferred service integration, real proofs, live verification and focused guest gaps listed above. Use host tests for routine work; do not require a full network. Full private-route completion remains separate work under [ADR 0018](../adr/0018-private-participation.md).

## Distribution adapter checks

Do not deploy `distribution_fault_adapter` or `distribution_fault_token`. They are test guests. See [ADR 0036](../adr/0036-graduation-adapter-delivery.md) for the adapter rules and `launchpad distribution --help` for commands.

After you select the [local build settings](#build-contexts), run:

```sh
cargo +1.98.1 test -p distribution-adapter --locked
cargo +1.98.1 test -p launchpad-client --test distribution --locked
```

The [full execution check](#manual-full-checks) covers distribution against the Factory, pool, Role Authority, Token, and ATA guests. Its fault fixtures do not verify live adapter replacement.

## Graduation reserve checks

The distribution execution tests also cover reserve setup, sellout, manual payouts, surplus, pricing isolation and callback rollback. See [ADR 0020](../adr/0020-settlement-and-graduation.md#graduation-reserve) for the reserve and [ADR 0021](../adr/0021-modes-and-open-limits.md#limits-and-open-work) for the optional per-block buy limit.
