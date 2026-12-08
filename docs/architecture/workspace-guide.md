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

Run the [standalone LEZ checks](local-node-checks.md) to configure a namespace through the CLI and check Rust wallet recovery. These tests need a disposable node and are ignored by ordinary test runs.

Run upstream private-route probes by hand only when evaluating a candidate dependency. Use a separate checkout and the tools required by that revision. Keep these probes out of Launchpad CI and leave the Launchpad pin unchanged. See [LOG-61](https://linear.app/bleu-builders/issue/LOG-61/check-logos-wallet-and-private-route-support) for commands and results.

## CLI namespace administration

The current administrator signs `nominate-admin --admin <ID> --nominee <ID>`. Use `--cancel` in place of `--nominee` to clear the nomination. The nominee signs `accept-admin --nominee <ID>` in a separate transaction. Both commands also need `--namespace`, `--curve-program-account` and `--role-authority-program-path`. Use the trusted Role Authority binary at that path. See [ADR 0006](../adr/0006-namespaces-and-authority.md) for the handover rules.

Recreate disposable state that uses the old role format. There is no stored-state migration.

## CLI payout terms

`create-sale` uses `--graduation-launch-bps` and `--graduation-collateral-bps`. Both must be explicit with `--graduation-hook-program-id`, including zero values. [ADR 0020](../adr/0020-settlement-and-graduation.md) defines the payout rules.

## CLI sale controls and settlement

Use `--namespace`, `--factory-program-account`, `--factory-program-path` and `--launch-salt` with `pause-sale`, `resume-sale`, `claim`, `withdraw` and `graduate`. The SDK reads the funded sale to select the engine. `pause-sale`, `resume-sale`, `claim` and `withdraw` take the current holder's public `--creator` account.

`pause-sale` applies to one sale. `freeze-namespace` and `unfreeze-namespace` take `--namespace`, `--curve-program-path` and `--curve-program-account`. Only the saved emergency authority can freeze or unfreeze a namespace. `namespace-info` shows `emergency_authority` and `frozen`. Namespace admin rights alone do not grant either sale control or freeze rights.

The saved [ending rules](../adr/0025-sale-closing.md) apply at the inclusion block. There is no `close` command. Pause and freeze do not stop weighted sale time or extend the end. Resume does not lift a freeze or reopen a sale after its end. Eligible fee collection, claims and settlement can proceed during a freeze. A saved open state does not establish that trading is still open.

For a funded bonding-curve sale, the current Creator signs `nominate-creator --creator <ID> --nominee <ID>`. Use `--cancel` in place of `--nominee` to clear the nomination. The nominee signs `accept-creator --nominee <ID>` in a separate transaction. Both commands need `--namespace`, `--factory-program-account`, `--launch-salt` and `--role-authority-program-path`. Use the trusted Role Authority binary at that path. See [ADR 0006](../adr/0006-namespaces-and-authority.md).

`claim` pays the creator allocation when eligible. `withdraw` pays manual proceeds and can take several transactions for a bonding curve. If the sale has a saved adapter, use `graduate` even when the adapter shares are zero. Manual withdrawal cannot replace that route.

`graduate` takes `--creator-hint` for the current holder and `--fee-payer` for the only signer. Use `--distribution` for a saved distribution adapter. Each call submits one transaction. After a successful receipt, the command reports the observed stage and whether another call is needed. The read does not show which transaction changed the stage. If the read cannot confirm progress, the result still reports `executed` and keeps the hash. Check the saved stage before you call again. A completed callback does not establish that DEX liquidity exists. See [ADR 0036](../adr/0036-graduation-adapter-delivery.md).

## CLI sale creation, reads and public write results

`create-sale` requires `--engine bonding-curve`, `--engine fixed-price` or `--engine weighted`. Use an existing namespace and deployed program account IDs. Pass `--engine-program-account` for each engine and `--namespace-program-account` for fixed-price and weighted sales. `create-sale --help` lists the engine inputs.

For fixed-price creation, pass `--start-now` or `--start-at` with a Unix second and the price ratio in smallest units. For weighted creation, pass `--start-at`, `--end-timestamp`, the collateral seed and both weight endpoints on the `10^18` scale. The program checks chain time. See [fixed-price setup](../adr/0032-fixed-price-lbp-setup.md) and [weighted time and weight bounds](../adr/0026-lbp-clock-and-poke.md).

Buys are open by default. To make a [sale allowlist](allowlist-proof.md), run `build-allowlist` with a JSON array of approved public trading addresses and the same sale identity as `create-sale`. Pass the bundle to `create-sale --allowlist-bundle` and reuse it on retries. Use `--allowlist-root` for a root made elsewhere. Keep the roster and bundle private. Send each member only their own proof through a private channel.

Creation checks that setup finished and the pool is funded. The success result includes `pool`. Give that address to participants. A matching retry needs the current creator's signing key. If creation reports `verification_failed`, check the acknowledged transaction hash before you retry.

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
launchpad price --pool "$POOL" --collateral 256
launchpad buy --pool "$POOL" --collateral 256 --min-tokens 395
launchpad sell --pool "$POOL" --tokens 100 --min-collateral 40
launchpad sale-info --pool "$POOL"
```

Use `buy --tokens 400 --max-collateral 258` to fix the number of launch tokens to receive. Use `sell --collateral 40 --max-tokens 100` to fix the collateral to receive after both fees. Use `price --sell --collateral 40` to quote that sell. Sells require `BuyAndSell`.

`sale-info` reads saved terms and setup progress. It does not estimate whether trading is open. For setup before the pool exists, use the explicit sale identity: `--namespace`, `--engine`, `--launch-salt`, `--collateral-definition` and the deployment accounts. See `sale-info --help`.

In Rust, bind the read transport and trusted deployments once with `TradeClient::new(&transport, &deployments)`. Call `client.quote(pool, trade).await?` or `client.prepare(pool, trade, participant).await?`. After review, submit with `prepared.submit(&wallet).await?` against the same node. Use `TradeRequest` for a custom limit and `TradeParticipant` for an allowlisted buy.

Weighted quotes and previews show the saved chain second used for pricing. The program checks the inclusion window separately. `price` does not need a membership file.

For an allowlisted sale, use the existing wallet to prepare a public trading address before the creator sets the allowlist:

```sh
wallet account new public --label member-a
wallet account id --account-id member-a
```

Share only the base58 public address with the creator. Keep your keys, recovery data, private funding IDs and private return IDs to yourself.

When you receive your [membership file](allowlist-proof.md#participant-membership-file), keep it in private storage. For either `buy` form, add `--membership-file <PATH>`. Use the approved address as `default_participant` or pass it with `--participant`. Use the wallet that controls that address. You can reuse the file for later buys. Omit it for open buys and sells. The CLI reads the supplied file for that command and does not keep a copy or print the proof.

`buy` and `sell` preview the limit on standard error and ask for approval. For scripts, pass `--yes` to skip the prompt. A decline reports `cancelled` and exits `1` without sending. See [ADR 0017](../adr/0017-quotes-and-slippage.md) for limit options and the default.

Before each public send, the CLI prints `signed tx_hash=<hash>` to stderr. This is the hash of the signed transaction. It does not show that the node received it. With `--json`, stdout still contains one result.

A public write reports `executed` only after a successful receipt. An already-complete command can report `no_change`. Both exit `0`. Preparation failure, rejection before send and a reverted receipt exit `1`. Invalid command arguments exit `2`. A write with an unknown outcome reports `pending` and exits `3`. It includes the hash even if the node did not reply. A pending stage stops later writes. The result keeps hashes of earlier steps with successful receipts.

Before you replace a pending transaction, run `launchpad tx-status <hash>` against the same configured node. It checks one hash without opening a signing wallet or sending a transaction. It reports `executed` (exit `0`), `reverted` (exit `1`), `included` when the block is known but execution is unknown (exit `3`), or `unknown` (exit `3`). An unknown result does not show that the transaction was never sent. The command does not verify base-chain finality.

## CI

[Root CI](../../.github/workflows/ci.yml) runs formatting, static pins, mock shell regressions and the light host tests on pushes and pull requests. Full builds, client/CLI and IDL checks, guest parity and node-free execution run only through `workflow_dispatch` with `full` enabled. The full job is manual for now. Package installation, app smoke actions, live service integration, fuzz campaigns and real proofs remain separate checks.

## Execution and evidence limits

The [six public programs](system.md#public-testnet-program-instances) are installed on the LEZ v0.4.1 testnet. Deployment checks found successful receipts and immutable headers that match the saved images on the expected zone. This does not prove base-chain finality or check namespace setup, sale creation or trading on testnet.

Add `--execution` to `check-builds.sh` to run the contract and signed SDK guest tests without a node. The script builds the application, Role Authority, Token and ATA guests. It also finds the pinned upstream clock guest. Set `LAUNCHPAD_CLOCK_ELF` to override the clock path. Execution needs local processes and IPC. A sandbox rejection is not a passing result.

The [sale tests](../../methods/tests/actor_sale.rs) and [signed SDK tests](../../crates/launchpad-client/tests/role_authority_guest.rs) load the vendored Token and ATA guests at the local program accounts. The SDK tests issue fresh collateral in disposable state. They check [single-transaction creation](../adr/0031-shared-launch-factory.md#shared-setup) for all three sale types, a first buy into an absent ATA, and weighted funding with surplus. A failed buyer credit leaves balances and sale state unchanged. A retry succeeds after the fault is removed.

The contract tests cover trades, fee collection, settlement, graduation, distribution and [allowlisted buys](../../methods/tests/actor_sale/allowlist.rs). They check payouts to first-use treasury and distribution ATAs. The old Token guest and its state format are not used. Replacing a guest to inject a test fault does not establish live adapter replacement.

The [namespace SDK tests](../../crates/launchpad-client/tests/namespace_admin.rs) check that the current administrator signs the nomination and the nominee signs acceptance. They also check that the SDK stops before submission if the nominee's key is missing or the Role Authority image does not match. These tests use a scripted transport.

Host tests, including scripted CLI and SDK receipts, do not prove guest execution. Local guest execution does not establish real proofs, live sequencer timing, wallet integration, package loading or DEX liquidity. The sale tests check nested calls during pending graduation. They do not cover an adapter that never sends its graduation reply. Adapter size and cost remain unverified. Private routes remain unsupported. See the [private evidence requirements](private-participation.md#evidence-still-required) and [package requirements](../../packages/launchpad/README.md).

Ordinary post-close settlement has local execution coverage. The separate delayed-settlement scope item remains unresolved. SDK and CLI tests for public creation and trades use scripted node replies. The live CLI-to-sequencer paths remain unverified.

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

- [ ] <a id="upstream-token-ata"></a> Replace the [vendored Token and ATA](../../third-party/lez-programs/README.md) when upstream provides versions for the selected LEZ pin and the signed sale checks pass. Verify that the factory can still issue the full launch supply with only the creator's signature. No existing upstream deployment pair has been verified as a replacement for the vendored pair.
- [ ] <a id="upstream-authority"></a> Replace the [vendored LEZ authority slot](../../third-party/lez-authority/README.md) when upstream supports the selected LEZ revision and the signed role tests pass. Preserve Launchpad's role rules in [ADR 0006](../adr/0006-namespaces-and-authority.md).
- [ ] <a id="upstream-framework"></a> Replace temporary conversion/generation helpers where supported LEZ/SPEL helpers fit. Keep useful repository build, pin, IDL and verification commands; a full framework is not required.
- [ ] <a id="upstream-wallet"></a> Integrate compatible wallet/provider and module interfaces under [ADR 0029](../adr/0029-wallet-integration.md). Use platform network-fee handling; missing support is a platform dependency, not grounds for a replacement wallet or fee mechanism. Finish package loading and backend smoke checks without replacing the existing shells.
- [x] <a id="release-check"></a> Select the stable LEZ v0.4.1 release and verify its dependency pins, generated artifacts and node-free execution.
- [ ] <a id="deferred-evidence"></a> Complete deferred service integration, real proofs, live verification and focused guest gaps listed above. Use host tests for routine work; do not require a full network. Full private-route completion remains separate work under [ADR 0018](../adr/0018-private-participation.md).

## Distribution adapter checks

The handler is in `crates/distribution-adapter/`. The guest is `methods/guest/src/bin/distribution_adapter.rs`. It registers as `DISTRIBUTION_ADAPTER_ELF` in the methods crate. `distribution_fault_adapter` and `distribution_fault_token` are test fixtures; do not deploy them. The SDK owns configuration validation, previews and transaction account declarations.

After you select the [local build settings](#build-contexts), run:

```sh
cargo +1.98.1 test -p distribution-adapter --locked
cargo +1.98.1 test -p launchpad-client --test distribution --locked
```

The [full execution check](#manual-full-checks) runs distribution against the real factory, pool, Role Authority, Token, and ATA guests. It swaps test guests to inject and repair faults in disposable state. This does not verify live adapter replacement.

The CLI accepts `distribution encode --file rules.json` and `distribution preview --file rules.json --launch-balance 101 --collateral-balance 11` without a wallet or namespace. These commands check structure and percentages only. JSON uses `version: 1` and the two rule lists; each rule has `destination` as a base58 string and `bps` as an integer. Preview balances are explicit inputs and are estimates until execution.

For distribution sale creation, use `create-sale --distribution-configuration rules.json` with `--graduation-hook-program-id` and both graduation percentages. This option replaces `--graduation-hook-configuration`. Before it opens the wallet or submits creation, the CLI checks the recipients against custody for the selected namespace, factory deployment, adapter deployment and launch salt. SDK callers use `distribution::hook` and place its result in the typed sale inputs. Raw opaque configuration does not perform this sale-specific check.

Use `distribution initialize` with the adapter deployment, factory deployment, launch salt, sale kind and fee payer in the selected namespace. It reads configuration from the factory. Use `graduate --distribution` to admit saved recipient accounts for any supported sale. Use `distribution remaining` with the same identity after graduation. Run `--help` for exact flags.

## Graduation reserve checks

Creation accepts `graduation_reserve` for each sale type. CLI creation uses `--graduation-reserve`, with zero as the default. Status output includes the saved reserve. The reserve remains in the existing mint custody after allocation. It does not enter the pool or change prices. ADR 0020 owns the [reserve rules](../adr/0020-settlement-and-graduation.md#graduation-reserve).

The distribution execution tests also cover reserve setup, sellout, manual payouts, surplus, pricing isolation and callback rollback. Rebuild guests and clients after a wire change. Recreate disposable local state.

All sale types use the live namespace fee and can set `per_block_token_limit`. CLI creation uses `--per-block-token-limit` in the smallest launch-token units. Capped buys require a canonical block-ID reply and an exact following-block inclusion window. The LBP launch-state format is version 8. Recreate local sale state and rebuild guests and clients after the wire changes. Private-route proof validity and live inclusion success remain unverified.
