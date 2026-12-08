# LEZ actor development base

This temporary development base targets LEZ v0.4.1, commit `347821138182b9daf09b5a8472ef003d959f51b2`. It supplies Role Authority, clock helpers, thin guests and IDL tools. Launchpad uses the [vendored Token and ATA guests](../../third-party/lez-programs/README.md). This package has no sale rules. The application targets the same release. See the [workspace guide](../../docs/architecture/workspace-guide.md#execution-and-evidence-limits) for public testnet status and verification limits. There is no production deployment.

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

The root, `methods/` and `methods/guest/` directories in this package have separate lockfiles. The core supports guest Rust 1.94; the host tools use Rust 1.98.1. Root launchpad and weighted-math lockfiles are outside this foundation check.

Host execution uses the selected LEZ revision's checked-in `artifacts/lee/privacy_preserving_circuit/privacy_preserving_circuit.bin`. Its SHA-256 is `7c6fdebb140a4af30fdcab9c2234886360e088d93a840747cceb54bd8dcbdcae`. The selected upstream `artifacts/lez/programs/clock.bin` has SHA-256 `15bd3eb0eef66a2960f06cba62ad5ede544a632d2383abcdb00feb2460830375`. This lane does not build circuits or generate proofs.

## Commands

Run from the repository root:

```sh
bash verify/check-builds.sh --actor --preflight
bash verify/check-pins.sh --actor
cargo +1.98.1 test --manifest-path packages/lez-compat/Cargo.toml --workspace --locked
RISC0_BUILD_LOCKED=1 cargo +1.98.1 build --manifest-path packages/lez-compat/methods/Cargo.toml --release --locked
bash verify/check-idl.sh --actor
bash verify/check-builds.sh --actor
```

The final command selects repository-wide checks, including the root application and weighted math. `--actor` is an alias for the same platform. See the [workspace guide](../../docs/architecture/workspace-guide.md) for current check scope and evidence limits. Add `--execution` to run the sale and Role Authority guest tests. The local executor needs permission to start processes and use IPC. A sandbox rejection is not a passing result.

## Interfaces and addresses

The [actor interface](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/lee/state_machine/core/src/program/mod.rs) uses `ReceiveInput`, `Response` and Borsh messages. The Role Authority handler accepts the runtime's input and returns `Result<Response, Error>`. The guest entry points turn an error into a transaction failure. Do not construct authorization or sender evidence from client message fields.

A program account address identifies a deployment. An image ID identifies its binary. Pass the program account address to PDA derivation and callbacks. The generated `COMPAT_AUTHORITY_ID` is an image ID. Guest binaries and image IDs can depend on the build path.

Use `Bootstrap` to install the creation signer. Use `BootstrapTransferOnly` for the curve sale creator, who cannot renounce. Both require a grant for the role and a grant for the signer's Role Authority actor.

For handover, the holder calls `Nominate` at their Role Authority actor. The nominee calls `Accept` at their own actor. A signing key signs at the top level without a seed. A PDA's deriving program calls with a runtime seed grant and puts that seed in `Accept`. See [ADR 0006](../../docs/adr/0006-namespaces-and-authority.md).

A PDA holder can call `Forward` at its authority actor with a seed grant. `Forward` passes only that exact actor grant to the same account at the destination program. `ForwardWithConsent` also passes the named co-signer's exact Role Authority grant if the destination needs it. The destination must still verify the role and any required consent.

Derive and pin separate role addresses for namespace administrators and sale creators. Pin the trusted authority program address. Use `Check` and `verify` for authenticated role proofs. A namespace role proof grants no permission for another role. Role state stays private to the authority module.

Renunciation cannot reopen bootstrap.

The generated [IDL](idl/compat.json) describes public message/state types, including internal messages that reject direct calls. `AccountId` and `PdaSeed` are 32 bytes. `Actor` is an account ID followed by a program account ID. Standard Borsh rules apply to enum tags, lengths, options and little-endian integers. The generator reads Rust declarations; the wire fixtures check independently specified bytes. After an intentional wire change, run `bash verify/generate-idl.sh --actor` to update the checked-in schemas.

See the [workspace guide](../../docs/architecture/workspace-guide.md#execution-and-evidence-limits) for test coverage and limits.

## Sources and replacement

Role Authority uses the [vendored LEZ authority slot](../../third-party/lez-authority/README.md) for each namespace administrator and sale creator.

Use the selected upstream [wallet](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/lez/wallet/src/lib.rs), [native fees](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/lez/programs/fee/core/src/lib.rs), [clock](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/lez/programs/clock/core/src/lib.rs) and [event](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/lee/state_machine/core/src/program/mod.rs) interfaces for application integration. This package does not replace them or supply an execution engine.

The workspace guide tracks replacement of [token/ATA support](../../docs/architecture/workspace-guide.md#upstream-token-ata) and [role authority](../../docs/architecture/workspace-guide.md#upstream-authority). Keep repository build, pin and IDL tools where useful. See [ADR 0034](../../docs/adr/0034-lez-v04-migration.md) for the release decision.

## Clock helpers

`lez_compat_core::clock` uses the selected upstream clock. It authenticates timestamp replies and can defer a response until an inclusive millisecond interval passes. The response must set its final state. Factory and pool handlers resume this pending state before they decode domain messages. Sale rules and inclusion-time bounds remain in those handlers. This is a wire adapter, not a replacement clock.
