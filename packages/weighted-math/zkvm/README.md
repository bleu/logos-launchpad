# RISC0 guest checks

This is a separate Cargo workspace. The kernel and independent host harness use Rust 1.94.0 without RISC0 dependencies. This workspace builds the same kernel as a guest. It checks host/guest bit parity and guest cycles. These checks do not establish full weighted-sale program or LEZ compatibility. The kernel remains unaudited.

The independent mpmath oracle and numerical checks are in `../crates/harness`. Matching host and guest results do not replace those checks. See [qualification checks and limits](../docs/qualification.md) and the [historical cycle measurements](../docs/zkvm-cycles.md).

## Layout

- `methods/guest` reads the word protocol, calls the kernel and commits each result and its cycle count. Its release profile enables overflow checks.
- `methods` builds and embeds the guest ELF and image ID.
- `host` runs fixture parity and cycle checks. It exits with an error on a mismatch.

The guest protocol is unchanged: input starts with the operation and case count, then four little-endian `u32` words per `u128` operand. Each journal record has a 16-byte little-endian result and an 8-byte little-endian cycle count.

## Tools

Weighted-math parity uses the same executor as the LEZ guest checks. Use the versions in [`verify/build-tools.env`](../../../verify/build-tools.env) and the [workspace guide](../../../docs/architecture/workspace-guide.md#build-contexts).

Install the pinned `rzup` with the [RISC0 installation guide](https://dev.risczero.com/api/zkvm/install). Then run from the repository root:

```sh
source verify/build-tools.env
rzup install rust "$RISC0_RUST_VERSION"
rzup install cpp "$RISC0_CPP_VERSION"
rzup install r0vm "$RISC0_TOOLS_VERSION"
rzup default r0vm "$RISC0_TOOLS_VERSION"
rzup install cargo-risczero "$RISC0_TOOLS_VERSION"
```

Put the selected binaries on `PATH`. If `RISC0_SERVER_PATH` is set, it must point to the same `r0vm`. Run `bash verify/check-builds.sh --preflight` to check the selected tools.

## Build and test

Run from the repository root. These example commands place build files outside the checkout.

```sh
source verify/build-tools.env
export CARGO_TARGET_DIR="${TMPDIR:-/tmp}/weighted-math-zkvm"
RISC0_BUILD_LOCKED=1 cargo +"$ACTOR_RUST_VERSION" test --manifest-path packages/weighted-math/zkvm/Cargo.toml --locked -p zkvm-host
RISC0_BUILD_LOCKED=1 cargo +"$ACTOR_RUST_VERSION" build --release --manifest-path packages/weighted-math/zkvm/Cargo.toml --locked -p zkvm-host
```

The command test rejects unknown arguments before guest execution. Regular tests do not generate a proof.

## Guest parity

```sh
RISC0_EXECUTOR=ipc "$CARGO_TARGET_DIR/release/zkvm-host"
```

The default command executes each fixture in the guest and compares it with a host kernel call. It prints per-call and whole-session cycles. Padded executor segment cycles describe proof workload, not measured proof time. This command creates no proof.
