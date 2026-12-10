# Launchpad public testnet demo

On 2026-12-08, the Launchpad CLI at commit [`320b192d62ee0f6fa8b93deff3b4038e9b8436db`](https://github.com/bleu/logos-launchpad/commit/320b192d62ee0f6fa8b93deff3b4038e9b8436db) configured a fresh namespace on the [public LEZ testnet](https://testnet.lez.logos.co). Factory created and funded a buy-only bonding-curve sale. The buyer paid 3 units of test collateral, including 1 unit of protocol fee, and received 25 launch tokens.

## Programs used

| Program | Testnet account |
| --- | --- |
| Token | `9gKoKhbykUs7f2sM4M1Sm1omcvMyzXkvuweySY7dzFMf` |
| ATA | `FLvXAJNY6BYNu2KTp17fUaJJhECniYTdUQnhzxS5i9Yg` |
| Role Authority | `3YXat3BA73twQe8ZBrkRbzw3kL6cWs7YUdiu4Rhm9PuT` |
| Factory | `AmsgFEQ2vDt4x7dqDM4VcHS5FGMHEycRUNwGLpYNj72a` |
| Curve | `6nwWVXghdGVydByeMkiVPCu1EiALA2ghU8W8PKUyvZVr` |

## Verified transactions

| Action | LEZ block | Transaction hash |
| --- | ---: | --- |
| Configure namespace | 10055 | `d62471b27ff56875fa3b21eca01ec984051a4696dedb0654e929a2de7f2a6359` |
| Create and fund sale | 10090 | `e80e20e228b34942fbe8dcec89e0ae6995702e8a848c1766d82327065ce44967` |
| Buy 25 launch tokens | 10098 | `aaacc556df3f1092573bb07042d8da829bb67579a6e9923163a43679cf5017b8` |

Each transaction had a successful execution receipt. The pool went from 800 to 775 launch tokens, and the buyer's launch token ATA held 25 after the buy. This manual check did not verify base-chain finality. See the [LOG-76 evidence](https://linear.app/bleu-builders/document/log-76-public-testnet-demo-evidence-59bcd484b2a3) for the full receipts list, collateral prep, and repeat steps.

## Weighted sale, 2026-12-09

The CLI used the same `320b192` revision, Factory, namespace, and test collateral. The LBP program account was `ENLVYH5tHwg7fb7dhTJX17tfL5ZXB8WdDaxN88C3GBkr`. Factory created and funded pool `6WcPZdBBPsKURZhrp3VQxzFFzDqQqBAy9fUUnpyb665v` in one transaction. The buy-only sale ran from 16:45:56 to 17:15:56 UTC. The launch token weight decreased from 80% to 20% over that schedule.

| Action | LEZ block | Transaction hash |
| --- | ---: | --- |
| Create and fund weighted sale | 11168 | `02db9a9f47461e8b90760f6cd0aa566484313c49712a60f4389bc8b318063bd0` |
| Buy 25 launch tokens | 11173 | `460e80e3cba5a4dd9c364f69e68238bbf4c59030c05729f751e26e41986fedf4` |
| Poke weighted pool | 11182 | `7cbd31951142697031bd7be8ad62301f3f83d8c84f97b4740a9b2e47f1ea674c` |

The buy executed in one transaction before any poke. A separate wallet call then executed the permissionless poke with a fee payer and no creator signer authority. See [ADR 0026](../adr/0026-lbp-clock-and-poke.md) for how the pool records a weight checkpoint.

To check the receipts without sending a transaction, point the CLI at the same testnet and run `launchpad --json tx-status <hash>` for each row. Check for `executed` and the listed inclusion block. The deployed revision predates creator early close. This run did not check base-chain finality, token balances after the buy, or the saved checkpoint and its event.

## Bonding-curve lifecycle, 2026-12-10

This run used LEZ v0.4.1 and the CLI and SDK at `320b192`. Before signing, the operator checked the testnet zone and verified that all six pinned guest images were installed. The operator used the Rust SDK example directly for the buy and the CLI for the other actions.

| Action | LEZ block | Transaction hash |
| --- | ---: | --- |
| Configure namespace | 12524 | `75ca0b142a3cebc0b510cd8264f7cb604b4b3fb8dd202f0e24aa3f96c7e25929` |
| Update protocol fee | 12529 | `a4dacec1be800be27552fb9de00659a13b6be92f87c94797651536fc527ec2b6` |
| Create and fund sale | 12531 | `75f0cb300ad2e6b647236ecbf4b583ccbd8b8d93101f6b26dead4ead8406a44b` |
| Buy 25 launch tokens with the SDK | 12535 | `ecb49cc8b772c644369c15e4805ee5686a36901e13645edb9581adaf7eeb6c26` |
| Pause sale | 12539 | `b8308ec573e4aacb56385852aede38d968ca00865d1d1f0440c2c2356e69f49c` |
| Resume sale | 12543 | `329843da8d0fa51532434be78ac25e0bc0058b41b42184d8ddd45fc27bcddd4e` |
| Sell 10 launch tokens | 12545 | `967f05c02e672e0ef75108afc136856bfe1f408c85c564a1cf67d22f06b09343` |
| Collect protocol fees | 12564 | `d545376ac9e30f613a14dc283b1b0b80ca11911d7c4ca85512e2d5b3a871bce8` |
| Prepare settlement after scheduled close | 12571 | `6e7efd3c61a76719c26e5f59cb89dfec51dc271e049be7992a50bdea1e2fa8bc` |
| Move reserves from pool to factory | 12577 | `da41a9e6e69d081305c31ee2ff1167a0bd9f065725e96a880c2d2413467ea9ad` |
| Pay creator | 12581 | `51f9ad4243ea3668623db25562c6ef2211241e5db8557d40ab3a94d24056fe35` |

The namespace fee changed from 75 to 125 basis points. Pool `DptDrqavBvgJjKmSNMBnubnbc2UApVG8ZUZyRT1GXCje` started with 800 launch tokens. The buyer paid 27 collateral for 25 launch tokens. The sell quote returned `pool_paused` during the pause. After resume, the buyer sold 10 launch tokens for 9 collateral. The treasury received 2 collateral in protocol fees. Settlement reached `complete`: the creator received 785 launch tokens and 16 collateral, and the pool and factory holdings were empty.

All rows have LEZ execution receipts. This run did not check base-chain finality or run the fixed-price and weighted lifecycles below.

## Public review scope

One full public bonding-curve lifecycle is enough to check the shared SDK and CLI path on this deployment. The run checks namespace setup, signing, submission, receipt recovery, and the final payout against the public node. Repeating those checks for each sale mode adds little evidence about that shared path.

Fixed-price and weighted sales use the same LBP program, but their pricing and payout rules differ. The [standalone CI journey](https://github.com/bleu/logos-launchpad/actions/runs/48372908177/job/148551766171) checks both modes through trades, creator controls, fee collection, and settlement. The earlier public weighted buy also checks that the deployed LBP program can execute a trade. Use those results for sale-specific coverage. This scope does not establish a full public lifecycle for either LBP mode, public allowlist proof coverage, or coverage of a later review revision.

## Optional: repeat with three fresh sales

Use this procedure if the review needs separate public evidence for each sale mode. It uses the same deployment and builds the CLI and SDK at `320b192`. Later changes, including creator early close, are outside its scope.

### Build and check the target

Use Bash, `curl`, `jq`, `openssl`, Rust 1.98.1, and the RISC0 3.1.0 simulator. Set `RISC0_SERVER_PATH` to the simulator and `LEE_WALLET_HOME_DIR` to a dedicated test wallet for the exact HTTPS endpoint below. Confirm LEZ v0.4.1 support with the testnet operator. Set `GUESTS` to an absolute directory with the original or independently image-verified `token.bin`, `ata.bin`, `authority.bin`, `factory.bin`, `curve.bin`, and `lbp.bin`. Use the public deployment record as the source of the expected zone and image IDs. Do not use the live headers as their own pins.

Set `ADMIN` to a funded public test account that does not have a namespace yet. It is also the sale creator and fee payer for administration. Set `BUYER` to a second wallet-controlled public test account with native test funds. Set `TREASURY` to a separate public test account. Set `COLLATERAL` to the test collateral definition and fund the canonical collateral holdings of `ADMIN` and `BUYER`. The creator needs 800 collateral units to seed the weighted pool. All amounts below are in smallest units.

From the repository root, copy only the new SDK example into a disposable copy of the historical source. Build without `standalone-test`. Do not rebuild or deploy guests.

```bash
OLD=320b192d62ee0f6fa8b93deff3b4038e9b8436db
RUN=$(mktemp -d)
EXAMPLE=cli/examples/public_curve_buy.rs
git archive "$OLD" | tar -x -C "$RUN"
cp "$EXAMPLE" "$RUN/$EXAMPLE"
(
  export CURVE_EMERGENCY_AUTHORITY=22b3672647bcab852a2710671041ac4c0c78c16b6f392d3013806605a1002401
  export LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT=80f06716094e5297a505298a07ce310ced1a40824fe064066c97999f8fcd11ce
  export LAUNCHPAD_ATA_PROGRAM_ACCOUNT=d51e2ae8269e8d9b9a3fab0eec87364246030a2a423705fe95af4d552fe0edd5
  export CARGO_TARGET_DIR="$RUN/target"
  cargo +1.98.1 build --locked --manifest-path "$RUN/Cargo.toml" -p launchpad-cli \
    --bin launchpad --example public_curve_buy --example deploy_local_guest
)
LP="$RUN/target/debug/launchpad"
SDK="$RUN/target/debug/examples/public_curve_buy"
CHECK="$RUN/target/debug/examples/deploy_local_guest"
```

Run these read-only checks before signing. Each check must report `deployment_status=installed` and the expected program account and image ID. Stop if any check fails or the deployment does not match the trusted record.

```bash
ENDPOINT=https://testnet.lez.logos.co
ZONE=52a0e23142834d7fd34215a14622015982d3c0b2e5c0252a74addf9bb6671bcb
TOKEN=9gKoKhbykUs7f2sM4M1Sm1omcvMyzXkvuweySY7dzFMf
AUTHORITY=3YXat3BA73twQe8ZBrkRbzw3kL6cWs7YUdiu4Rhm9PuT
FACTORY=AmsgFEQ2vDt4x7dqDM4VcHS5FGMHEycRUNwGLpYNj72a
CURVE=6nwWVXghdGVydByeMkiVPCu1EiALA2ghU8W8PKUyvZVr
LBP=ENLVYH5tHwg7fb7dhTJX17tfL5ZXB8WdDaxN88C3GBkr
check_guest() {
  local result
  result=$("$CHECK" "$@" --check-only --payer "$ADMIN" --public-endpoint "$ENDPOINT" \
    --expected-zone "$ZONE" --test-wallet-home "$LEE_WALLET_HOME_DIR") || return
  printf '%s\n' "$result"
  grep -qx 'deployment_status=installed' <<< "$result"
}
DEPS=(--token-guest "$GUESTS/token.bin" --ata-guest "$GUESTS/ata.bin" --authority-guest "$GUESTS/authority.bin")
check_guest "$GUESTS/token.bin" --kind token &&
  check_guest "$GUESTS/ata.bin" --kind ata &&
  check_guest "$GUESTS/authority.bin" --header "$AUTHORITY" &&
  check_guest "$GUESTS/factory.bin" --kind launchpad --header "$FACTORY" "${DEPS[@]}" &&
  check_guest "$GUESTS/curve.bin" --kind launchpad --header "$CURVE" "${DEPS[@]}" &&
  check_guest "$GUESTS/lbp.bin" --kind launchpad --header "$LBP" "${DEPS[@]}"
```

Record the revision, LEZ version, endpoint, zone, and all six verified account and image ID pairs. Create the profile with the Curve and LBP image IDs from the trusted record. The profile is for reads and trades. It does not replace the six deployment checks.

```bash
PROFILE="$RUN/launchpad_profile.json"
CURVE_IMAGE='[3296106393,2769887624,4265446055,3197344732,237724302,4158150339,3784623557,766648658]'
LBP_IMAGE='[1897507012,2762679643,3250977247,3316464155,2902345063,3717260007,2927748353,1705712310]'
jq -n --arg url "$ENDPOINT" --arg factory "$FACTORY" --arg curve "$CURVE" --arg lbp "$LBP" \
  --argjson curve_image "$CURVE_IMAGE" --argjson lbp_image "$LBP_IMAGE" '{
    sequencer_url: $url, deployments: [
      {factory: $factory, engine: {kind: "bonding-curve", program: $curve}, image_id: $curve_image},
      {factory: $factory, engine: {kind: "lbp", program: $lbp, namespace_program: $curve}, image_id: $lbp_image}
    ]
  }' > "$PROFILE"
```

### Set up the namespace and sales

Run one write at a time. For each returned hash, run `"$LP" --json tx-status "$HASH"` on the same node. Require `executed` and an inclusion block before the next write. If a write is pending, included without a receipt, or unknown, stop and check the saved hash without resending. A signed hash is not an execution receipt. An execution receipt does not check base-chain finality.

```bash
NAMESPACE="$ADMIN"
ns() { "$LP" --json --namespace "$NAMESPACE" "$@"; }
NS_PROGRAM=(--curve-program-account "$CURVE" --curve-program-path "$GUESTS/curve.bin")
FACTORY_PROGRAM=(--factory-program-account "$FACTORY" --factory-program-path "$GUESTS/factory.bin")
LBP_PROGRAM=(--engine-program-account "$LBP" --namespace-program-account "$CURVE")
ns configure "${NS_PROGRAM[@]}" --treasury "$TREASURY" --protocol-fee-bps 75
# Check the receipt and namespace settings before you update the fee.
ns namespace-info --curve-program-account "$CURVE"
ns update-fee "${NS_PROGRAM[@]}" --admin "$ADMIN" --protocol-fee-bps 125
# Check the update receipt before you read the new fee.
ns namespace-info --curve-program-account "$CURVE"
```

Check the namespace treasury and fee rate. Choose a `START` in Unix seconds far enough ahead for both LBP sales to finish setup before it. Set `END` 30 minutes later. Check the dates against the LEZ Clock. The curve opens after setup and all three sales end on schedule.

```bash
START=$(( $(date -u +%s) + 600 ))
END=$(( START + 1800 ))
CURVE_SALT=$(openssl rand -hex 32)
FIXED_SALT=$(openssl rand -hex 32)
WEIGHTED_SALT=$(openssl rand -hex 32)
SALE=(--trade-mode buy-and-sell --pausable --ending-policy scheduled --end-timestamp "$END"
  --creator "$ADMIN" --collateral-definition "$COLLATERAL" --sale-reserve 800
  --creator-allocation 0 --uri https://example.invalid/test-sale.json)

ns create-sale "${SALE[@]}" "${FACTORY_PROGRAM[@]}" --engine bonding-curve \
  --engine-program-account "$CURVE" --launch-salt "$CURVE_SALT" --name 'Curve test sale' \
  --virtual-token-reserve 2000 --virtual-collateral-reserve 2000
```

Check the receipt and save its pool as `CURVE_POOL`. Build one private bundle for each restricted sale. Use the same salt and program accounts for its bundle and creation command.

```bash
umask 077
jq -n --arg buyer "$BUYER" '[$buyer]' > "$RUN/roster.json"
for ENGINE in fixed-price weighted; do
  SALT="$FIXED_SALT"
  if [ "$ENGINE" = weighted ]; then SALT="$WEIGHTED_SALT"; fi
  ns build-allowlist --engine "$ENGINE" --launch-salt "$SALT" \
    --collateral-definition "$COLLATERAL" --factory-program-account "$FACTORY" "${LBP_PROGRAM[@]}" \
    --addresses-file "$RUN/roster.json" --output "$RUN/$ENGINE.bundle.json" || break
done

ns create-sale "${SALE[@]}" "${FACTORY_PROGRAM[@]}" "${LBP_PROGRAM[@]}" \
  --engine fixed-price --launch-salt "$FIXED_SALT" --name 'Fixed-price test sale' \
  --allowlist-bundle "$RUN/fixed-price.bundle.json" --start-at "$START" \
  --price-collateral-units 2 --price-token-units 1
# Check the receipt and save FIXED_POOL before creating the last sale.
ns create-sale "${SALE[@]}" "${FACTORY_PROGRAM[@]}" "${LBP_PROGRAM[@]}" \
  --engine weighted --launch-salt "$WEIGHTED_SALT" --name 'Weighted test sale' \
  --allowlist-bundle "$RUN/weighted.bundle.json" --start-at "$START" --collateral-seed 800 \
  --token-weight-start 800000000000000000 --token-weight-end 200000000000000000
```

Check the last receipt and save `WEIGHTED_POOL`. Read `sale-info` for each pool. Check `funded`, the saved schedule, trade mode, and buy policy. Save `terms.factory` for fee collection and `terms.token_definition` for holding reads. Wait for a usable quote after the LBP start time.

### Trade and check creator controls

For each write, save the receipt and read the affected state or holdings again. For holding reads, query the canonical associated token account under the installed Token program. Use `holding_address` and `holding_balance` from [the pinned custody helpers](https://github.com/bleu/logos-launchpad/blob/320b192/crates/curve-core/src/token_custody.rs) to derive the address from owner and token definition and check the returned balance. For example, with `ATA_ACCOUNT` set to the derived address:

```bash
curl -fsS "$ENDPOINT" -H 'Content-Type: application/json' --data-binary "$(
  jq -nc --arg account "$ATA_ACCOUNT" --arg program "$TOKEN" '{
    jsonrpc: "2.0", id: 1, method: "getAccountView",
    params: [{account_id: $account, program_account_id: $program}]
  }'
)"
```

Read the buyer and pool launch token and collateral holdings before and after each trade. Check that a buy credits the exact launch amount within the reviewed collateral cap and that a sell debits the exact launch amount and meets the reviewed collateral floor. A quote does not reserve a price.

```bash
pool() { "$LP" --json "$1" --pool "$2" --profile "$PROFILE" "${@:3}"; }
pool sale-info "$CURVE_POOL"
pool sale-info "$FIXED_POOL"
pool sale-info "$WEIGHTED_POOL"
pool price "$CURVE_POOL" --tokens 25 --slippage-bps 500
# Set CAP to the approved max_amount_in. The example shows the prepared quote before it signs.
"$SDK" --profile "$PROFILE" --pool "$CURVE_POOL" --participant "$BUYER" \
  --tokens 25 --max-collateral "$CAP"
```

Check the SDK buy receipt and holding changes. For each restricted sale, set `ENGINE` and `POOL` to `fixed-price` and `FIXED_POOL`, then `weighted` and `WEIGHTED_POOL`. Run these steps for one pool at a time. Use the cap from that pool's quote.

```bash
pool price "$POOL" --tokens 25 --slippage-bps 500
# Set CAP to the approved max_amount_in. This first buy must fail at the client.
pool buy "$POOL" --participant "$BUYER" --tokens 25 --max-collateral "$CAP"
```

Require a missing-proof error, no signed hash, and unchanged sale and buyer state. Stop if the buy fails for a different reason or produces a hash. Create the buyer's membership file and retry with the proof. If the quote has changed, review a new cap first.

```bash
MEMBER="$RUN/$ENGINE.member.json"
jq -e --arg buyer "$BUYER" --arg namespace "$NAMESPACE" --arg pool "$POOL" '
  .members[] | select(.address == $buyer) | {version: 1, $namespace, $pool, address, path}
' "$RUN/$ENGINE.bundle.json" > "$MEMBER"
pool buy "$POOL" --participant "$BUYER" --tokens 25 --max-collateral "$CAP" \
  --membership-file "$MEMBER"
```

Check the approved buy receipt and the holding changes. For each of the three sales, set `SALT` and `POOL` to its saved values. Pause, read state, resume, and sell once. Check the receipts and read state after each control. While paused, the sell quote must fail. After resume, review the sell quote and use its `min_amount_out` as `FLOOR`.

```bash
sale_control() { ns "$1" "${FACTORY_PROGRAM[@]}" --launch-salt "$SALT" --creator "$ADMIN"; }
sale_control pause-sale
pool sale-info "$POOL"
pool price "$POOL" --sell --tokens 10 --slippage-bps 500
sale_control resume-sale
pool sale-info "$POOL"
pool price "$POOL" --sell --tokens 10 --slippage-bps 500
# Set FLOOR to the approved min_amount_out.
pool sell "$POOL" --participant "$BUYER" --tokens 10 --min-collateral "$FLOOR"
```

### Collect fees and settle

Set `CURVE_LAUNCH`, `FIXED_LAUNCH`, and `WEIGHTED_LAUNCH` to the `terms.factory` accounts from `sale-info`. Use launch accounts, not pool addresses. Read the treasury and each pool's collateral holdings before and after collection. Check the receipt and verify that the treasury receives the collateral debited from the pools. Record the fee payment separately from creator proceeds.

```bash
ns collect-fees "${FACTORY_PROGRAM[@]}" --namespace-program-account "$CURVE" \
  --fee-payer "$ADMIN" --sale "$CURVE_LAUNCH" --sale "$FIXED_LAUNCH" --sale "$WEIGHTED_LAUNCH"
```

Wait until the LEZ Clock reaches `END`. For each sale set `SALT` and `POOL` again, read the creator and pool holdings, and withdraw. Check the receipt, final settlement state, and the creator's launch token and collateral payouts. This procedure uses no graduation adapter and no creator allocation.

```bash
sale_control withdraw
pool sale-info "$POOL"
```

A curve withdrawal can send more than one transaction. If the command exits with a pending hash, wait for its execution receipt and read `sale-info` again. If settlement is still incomplete and no later hash is pending, run `withdraw` again to continue from the saved stage.

Keep public hashes, receipts, and state or balance readbacks. Mark each action as CLI or direct SDK. Keep wallet secrets, signed payloads, the roster, bundles, and unused proofs out of the record.
