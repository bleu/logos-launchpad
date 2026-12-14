# Launchpad packages

The admin app is for namespace administration. The configured-sales app is for creators and participants within a configured namespace. Both use one shared Rust core. See [package roles](../../docs/adr/0019-product-packages.md).

Both apps have a `Test backend` button. The configured-sales app can also read one indexed bonding-curve trade by transaction hash. Sale discovery, history, and trading workflows are not implemented yet.

## Requirements

Use macOS arm64. Install these tools yourself:

- [Nix](https://nixos.org/download/) with `nix-command` and `flakes` enabled, plus Xcode command line tools, to build the packages.
- [Basecamp 0.3.2](https://github.com/logos-co/logos-basecamp/releases/tag/0.3.2), macOS arm64.
- [Portable lgpm 0.3.0](https://github.com/logos-co/logos-package-manager/releases/tag/0.3.0), `lgpm-aarch64-macos.tar.gz`.

Make `nix` and `lgpm` available in your shell. Set `BASECAMP` to your installed Basecamp executable. Run the commands below from the repository root, in the same shell.

## Build

One command builds all three `.lgx` archives:

```sh
FLAKE="git+file://$PWD?dir=packages/launchpad"
nix --extra-experimental-features 'nix-command flakes' build --no-update-lock-file "$FLAKE" --out-link packages/launchpad/result-packages
```

Building the archives does not check module loading, wallet compatibility or sale execution. See the [workspace guide](../../docs/architecture/workspace-guide.md#execution-and-evidence-limits) for what needs separate verification.

## Install

Use a separate local data folder to keep your normal Basecamp data unchanged:

```sh
SESSION="$PWD/.local/launchpad/session"
lgpm --modules-dir "$SESSION/modules" --ui-plugins-dir "$SESSION/plugins" install --dir packages/launchpad/result-packages
```

## Run

```sh
"$BASECAMP" --user-dir "$SESSION"
```

Open `Launchpad admin` or `Launchpad sales` and click `Test backend`. Expect `Backend OK`. Use the same launch command after closing Basecamp to keep the installed apps and data.

To check an indexed trade, set `LAUNCHPAD_INDEXER_URL` to the loopback HTTP endpoint and set `LAUNCHPAD_INDEXER_NAMESPACE` and `LAUNCHPAD_INDEXER_CURVE_PROGRAM` to the trusted Base58 addresses before starting Basecamp. In `Launchpad sales`, enter the transaction hash and click `Read indexed trade`. For the connection error check, restart Basecamp with the indexer URL set to an unused loopback port.
