# LEZ actor development base

This temporary development base targets LEZ v0.4.1, commit `347821138182b9daf09b5a8472ef003d959f51b2`. It supplies token, ATA and role-authority handlers, thin guests and repository tools. It has no sale rules. The root application is migrated to the same revision. There is no second supported platform implementation. Nothing is deployed to testnet or production.

## Build requirements

| Requirement | Selected version |
| --- | --- |
| Host Rust and Cargo | `1.98.1` |
| RISC0 zkVM library, `cargo-risczero` and `r0vm` | `3.1.0` |
| RISC0 build library | `3.0.7` |
| RISC0 guest Rust | `1.94.1` |
| RISC0 C++ | `2024.1.5` |
| `rzup` command | `0.5.0` |
| zkOS wrapper | `2.2.3`, matching the LEZ program loader |

Install host Rust with `rustup toolchain install 1.98.1 --profile minimal --component rustfmt --component clippy`. Install and select the listed RISC0 components with `rzup`. Run the preflight below to check them. `RISC0_SERVER_PATH` can select an executor. Scaffold, SPEL CLI, a node, a sequencer and wallet state are not required. The shell checks use Python 3 and standard command-line tools.

The root, `methods/`, `methods/guest/` and `execution/` directories in this package have separate lockfiles. The core supports guest Rust 1.94; the host tools use Rust 1.98.1. Root launchpad and weighted-math lockfiles are outside this foundation check.

Host execution uses the selected LEZ revision's checked-in `artifacts/lee/privacy_preserving_circuit/privacy_preserving_circuit.bin`. Its SHA-256 is `7c6fdebb140a4af30fdcab9c2234886360e088d93a840747cceb54bd8dcbdcae`. The selected upstream `artifacts/lez/programs/clock.bin` has SHA-256 `15bd3eb0eef66a2960f06cba62ad5ede544a632d2383abcdb00feb2460830375`. This lane does not build circuits or generate proofs.

## Commands

Run from the repository root:

```sh
bash verify/check-builds.sh --actor --preflight
bash verify/check-pins.sh --actor
cargo +1.98.1 test --manifest-path packages/lez-compat/Cargo.toml --workspace --locked
RISC0_BUILD_LOCKED=1 cargo +1.98.1 build --manifest-path packages/lez-compat/methods/Cargo.toml --release --locked
bash verify/generate-idl.sh --actor
bash verify/check-idl.sh --actor
bash verify/check-builds.sh --actor
```

The final command selects repository-wide checks, including the root application and weighted math. `--actor` is an alias for the same platform. See the [workspace guide](../../docs/architecture/workspace-guide.md) for current check scope and evidence limits. Add `--execution` to include the optional token and seeded curve fixtures. The token fixture's separate command is:

```sh
RISC0_BUILD_LOCKED=1 cargo +1.98.1 test --manifest-path packages/lez-compat/execution/Cargo.toml --locked
```

The executor needs permission to start a local process and use local IPC. A filesystem sandbox can reject it with `Operation not permitted`. This is not a passing execution result. No network service or real-proof mode is needed. The fixture uses upstream fee-exempt test transactions; it does not establish wallet submission or network-fee behavior.

Foundation evidence below is separate from application results in the [workspace guide](../../docs/architecture/workspace-guide.md#execution-and-evidence-limits).

## Interfaces and addresses

The [actor interface](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/lee/state_machine/core/src/program/mod.rs) uses `ReceiveInput`, `Response` and Borsh messages. Both handlers accept the runtime's input and return `Result<Response, Error>`. The guest entry points turn an error into a transaction failure. Do not construct authorization or sender evidence from client message fields.

A program account address identifies a deployment. An image ID identifies its binary. Pass the program account address to PDA derivation and callbacks. The execution fixture alone uses `AccountId::from_builtin_program` to register a disposable test program. The generated `COMPAT_TOKEN_ID` and `COMPAT_AUTHORITY_ID` constants are image IDs, not deployment addresses. Guest binaries and IDs can depend on the build path; this foundation does not establish release identity across paths or operating systems.

`token::holding_address(program, owner, definition)` and `holding_seed` define canonical associated holdings. Each holding stores its definition, owner, token kind and balance. These holdings are public only; private purchase and authority execution is explicitly unsupported in the application helpers. A definition stores its name, kind, supply and optional metadata. Metadata is part of the definition actor state; there is no separate metadata actor in this temporary interface. Fungible amounts use checked `u128` arithmetic. Legacy role NFTs have one master unit; printing and general NFT products are outside this package.

Call `Create`, `Mint` or `Initialize` at the definition actor. `Create` and `Mint` require definition authorization. Call `Transfer`, `Burn` or `AssertNft` at the owner's actor for this token program. That actor requires the runtime's signer or PDA authorization, then calls the canonical holding. Credits and burns use synchronous messages. Another program can request `ReadState`; `read_reply` checks the expected token actor before decoding the upstream `StateReply`. `verify_nft_holder` checks a reply's token program, canonical holding, definition and owner. Token NFT support does not grant launchpad role rights.

Transactions that first reach an absent public holding need upstream `PublicAccountEvidence::Pda` with the token program address and `holding_seed`. Admission does not grant authorization. A signature grants permission only to declared account and program pairs. The execution tests sign for a specific zone and run without a node.

Call `BootstrapNamespaceAdmin` at the authorized namespace administrator role account. Use `BootstrapTransferOnly` for curve creator and direct pool-owner roles, which cannot renounce. `Bootstrap` is the general form for roles that can renounce and require key-successor consent. The policy is fixed at creation and survives transfer. The initial authority must approve in the same transaction for all three forms.

To act as the holder, call the holder's actor at the authority program. For namespace administration, `TransferKey` checks that the public initial descriptor derives the successor's address. The successor supplies no grant. `AssignKey` is an internal message. For other roles, `Transfer` requires the key successor's consent grant. See [ADR 0006](../../docs/adr/0006-namespaces-and-authority.md).

For `TransferPda`, the successor's owner program handles `PdaRequest` with `approve_pda(input, trusted_authority_program)`. The helper sends the required seed grant. Candidate owner programs must integrate this helper; arbitrary owner programs are not assumed to support it.

A PDA holder can call `Forward` at its authority actor with a seed grant. `Forward` passes only that exact actor grant to the same account at the destination program. When the destination requires successor consent, `ForwardWithConsent` also passes the named co-signer's exact Role Authority grant. The destination must still verify the role and any required consent.

Derive and pin separate role addresses for namespace administrators and sale creators. Pin the trusted token and authority program addresses. Use `Check` and `verify` for authenticated role proofs. A namespace role proof grants no permission for another role. Role state stays private to the authority module.

Bootstrap and transfers that require consent use synchronous messages with a checked epoch. A failed consent must reject the transaction. Renunciation cannot reopen bootstrap.

The generated [IDL](idl/compat.json) describes public message/state types, including internal messages that reject direct calls. `AccountId` and `PdaSeed` are 32 bytes. `Actor` is an account ID followed by a program account ID. Standard Borsh rules apply to enum tags, lengths, options and little-endian integers. The generator reads Rust declarations; the wire fixtures check independently specified bytes. Generate it again after a wire change. The CLI can encode a transfer:

```sh
cargo +1.98.1 run --manifest-path packages/lez-compat/Cargo.toml -p lez-compat-tools --locked -- encode-transfer 0101010101010101010101010101010101010101010101010101010101010101 0202020202020202020202020202020202020202020202020202020202020202 30
```

For other messages, serialize the public Rust message type with `borsh::to_vec`. The foundation does not generate replacement application SDKs or CLI commands.

## Evidence and limits

Host tests cover creation, metadata, exact supply, minting, transfer, burn, canonical holdings, legacy NFT holder changes, role consent, transfer, renunciation, PDA approval and role/program isolation.

The node-free token test uses the upstream executor. It checks transfers and confirms that failed transfers leave balances and nonce unchanged. This includes a failure after the source debit. It does not check sale flows, authority guest execution, service integration, wallet or module builds, private-route recovery or real proofs.

## Sources and replacement

The token and authority handlers are repository code that adapts reviewed behavior. They do not claim upstream wire or implementation equivalence. No third-party source files were copied into this package. Dependencies retain their licenses and notices. Reviewed references are the [legacy token types](https://github.com/logos-blockchain/logos-execution-zone/blob/a58fbce2ff48c58b7bb5001b1a27e64b9596ee3a/lez/programs/token/core/src/lib.rs), [admin-authority lifecycle](https://github.com/mmlado/spel-admin-authority/tree/479adf86f85b664073f359cfd2fd0087489f63a0), actor [wrapped-token authorization](https://github.com/logos-blockchain/logos-execution-zone/blob/f94ca8a7550fa0012222b9fb5990dfe44c54a3dc/lez/programs/wrapped_token/src/main.rs) and [flash-swap execution tests](https://github.com/logos-blockchain/logos-execution-zone/blob/f94ca8a7550fa0012222b9fb5990dfe44c54a3dc/lee/state_machine/src/state/tests/flash_swap.rs).

Use the selected upstream [wallet](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/lez/wallet/src/lib.rs), [native fees](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/lez/programs/fee/core/src/lib.rs), [clock](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/lez/programs/clock/core/src/lib.rs) and [event](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/lee/state_machine/core/src/program/mod.rs) interfaces for application integration. This package does not replace them or supply an execution engine.

The workspace guide tracks replacement of [token/ATA support](../../docs/architecture/workspace-guide.md#upstream-token-ata) and [role authority](../../docs/architecture/workspace-guide.md#upstream-authority), plus the [official-release compatibility check](../../docs/architecture/workspace-guide.md#release-check). Keep repository build, pin and IDL tools where useful. See [ADR 0034](../../docs/adr/0034-lez-v04-migration.md) for the decision.

## Clock helpers

`lez_compat_core::clock` uses the selected upstream clock. It authenticates timestamp replies and can defer a response until an inclusive millisecond interval passes. The response must set its final state. Factory and pool handlers resume this pending state before they decode domain messages. Sale rules and inclusion-time bounds remain in those handlers. This is a wire adapter, not a replacement clock.
