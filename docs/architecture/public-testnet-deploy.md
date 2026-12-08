# Public testnet deployment

## Set up the target

Run the [local execution checks](workspace-guide.md#manual-full-checks) with the pinned tools. Confirm LEZ v0.4.1 support with the testnet operator. Get the expected zone ID from a trusted source other than the RPC. The zone ID identifies the target; it does not give the software version.

Use a dedicated test wallet. Fund only the payer with test funds. Reserve separate public accounts for the program headers and the emergency authority. Do not use standalone fixtures or a wallet with real funds. In the wallet's `wallet_config.json`, set `sequencer.sequencer_addr` to the exact HTTPS endpoint. If `zone_id` is set, use the expected zone ID.

Create `.local/launchpad/public-deploy.json` at the Launchpad root. Replace the placeholders. Do not put keys or passwords in the file.

```json
{
  "endpoint": "https://testnet.example",
  "zone": "<expected zone ID, 64 hex digits>",
  "wallet_home": "/absolute/path/to/test-wallet",
  "payer": "<base58 payer account>",
  "token": "<base58 Token header>",
  "ata": "<base58 ATA header>",
  "authority": "<base58 Role Authority header>",
  "emergency_authority": "<base58 emergency authority account>"
}
```

## Deployment stages

Run the commands from the Launchpad root. `prepare` builds the guests and checks the target without opening wallet storage or sending transactions. Review its output before you run `deploy`. `deploy` uses the saved builds, opens the wallet if needed, and can spend test funds. Each program piece and header costs a fee.

First deploy Token, ATA, and Role Authority:

```sh
bash scripts/public-deploy.sh prepare
bash scripts/public-deploy.sh deploy
```

After those headers pass their checks, add `factory`, `curve`, and `lbp` to the JSON file. Use reserved base58 header accounts from the same wallet. The fixed Role Authority address in [`crates/curve-core/build.rs`](../../crates/curve-core/build.rs) must match the installed Role Authority header. Review any pin change before you build. Do not use `standalone-test` for public builds.

```sh
bash scripts/public-deploy.sh prepare launchpad
bash scripts/public-deploy.sh deploy launchpad
```

The script checks receipts and program headers. These checks do not prove base-chain finality.

## If an upload stops

Keep the prepared files and `.local/launchpad/attempts/`. An interrupted upload can spend fees without installing the header. Do not rebuild or retry to get around an attempt record. If `public-deploy.lock` remains, remove only the empty lock directory after you confirm that the script and helper have stopped.

For an interrupted Factory, Curve, or LBP upload with a saved `upload/` journal, run `bash scripts/public-deploy.sh resume launchpad factory`. Replace `factory` with `curve` or `lbp` if needed. After the recovered header passes its check, run `bash scripts/public-deploy.sh deploy launchpad` for the remaining guests.

For an older Token upload that stopped while it waited for the first segment, use `bash scripts/public-deploy.sh resume token "$last_hash"` with the last submitted segment hash. After Token passes its check, run `bash scripts/public-deploy.sh deploy` for ATA and Role Authority.

Recovery can spend test funds. If a transaction result is unknown or recovery stops, keep the records and ask the testnet operator to check the saved hashes before you send anything else.
