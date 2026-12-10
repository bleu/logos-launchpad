# Launchpad public testnet demo

The Launchpad CLI at [`320b192`](https://github.com/bleu/logos-launchpad/commit/320b192d62ee0f6fa8b93deff3b4038e9b8436db) configured a fresh namespace on the [public LEZ testnet](https://testnet.lez.logos.co). Factory created and funded a buy-only bonding-curve sale. The buyer paid 3 units of test collateral, including 1 unit of protocol fee, and received 25 launch tokens.

## Programs used

| Program | Testnet account |
| --- | --- |
| Token | `9gKoKhbykUs7f2sM4M1Sm1omcvMyzXkvuweySY7dzFMf` |
| ATA | `FLvXAJNY6BYNu2KTp17fUaJJhECniYTdUQnhzxS5i9Yg` |
| Role Authority | `3YXat3BA73twQe8ZBrkRbzw3kL6cWs7YUdiu4Rhm9PuT` |
| Factory | `AmsgFEQ2vDt4x7dqDM4VcHS5FGMHEycRUNwGLpYNj72a` |
| Curve | `6nwWVXghdGVydByeMkiVPCu1EiALA2ghU8W8PKUyvZVr` |
| LBP | `ENLVYH5tHwg7fb7dhTJX17tfL5ZXB8WdDaxN88C3GBkr` |

## Verified transactions

| Action | LEZ block | Transaction hash |
| --- | ---: | --- |
| Configure namespace | 10055 | `d62471b27ff56875fa3b21eca01ec984051a4696dedb0654e929a2de7f2a6359` |
| Create and fund sale | 10090 | `e80e20e228b34942fbe8dcec89e0ae6995702e8a848c1766d82327065ce44967` |
| Buy 25 launch tokens | 10098 | `aaacc556df3f1092573bb07042d8da829bb67579a6e9923163a43679cf5017b8` |

The pool went from 800 to 775 launch tokens, and the buyer's launch token ATA held 25 after the buy. See the [deployment evidence](https://linear.app/bleu-builders/document/log-76-public-testnet-demo-evidence-59bcd484b2a3) for the full receipts and collateral setup.

## Weighted sale

On the same revision, Factory created and funded pool `6WcPZdBBPsKURZhrp3VQxzFFzDqQqBAy9fUUnpyb665v` in one transaction. The launch token weight decreased from 80% to 20% over 30 minutes.

| Action | LEZ block | Transaction hash |
| --- | ---: | --- |
| Create and fund weighted sale | 11168 | `02db9a9f47461e8b90760f6cd0aa566484313c49712a60f4389bc8b318063bd0` |
| Buy 25 launch tokens | 11173 | `460e80e3cba5a4dd9c364f69e68238bbf4c59030c05729f751e26e41986fedf4` |
| Poke weighted pool | 11182 | `7cbd31951142697031bd7be8ad62301f3f83d8c84f97b4740a9b2e47f1ea674c` |

The buy executed before the permissionless poke. This check did not read the balances after the buy or the saved [weight checkpoint](../adr/0026-lbp-clock-and-poke.md).

## Bonding-curve lifecycle

The full run used LEZ v0.4.1 and Launchpad `320b192`. Preflight verified the testnet zone and six installed guest images. The buy used the Rust SDK directly. All other actions used the CLI.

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

The fee changed from 75 to 125 basis points. The buyer paid 27 collateral for 25 launch tokens. The sell quote returned `pool_paused` during the pause. After resume, the buyer sold 10 launch tokens for 9 collateral. The treasury received 2 collateral. Settlement reached `complete`: the creator received 785 launch tokens and 16 collateral, with none left in the pool or factory holdings.

To verify any row, run `launchpad --json tx-status <hash>` against the same testnet. Check for `executed` and the listed inclusion block. These receipts prove LEZ execution. Base-chain finality was not checked.

## Public review scope

One full bonding-curve run checks the shared SDK and CLI path on the deployed network. Fixed-price and weighted use the same LBP program. The public weighted buy checks that deployment, and [standalone CI](https://github.com/bleu/logos-launchpad/actions/runs/48372908177/job/148551766171) checks both modes through settlement. This evidence does not cover public allowlist proofs or later review revisions.

## Repeat the bonding-curve run

Use Bash, Rust 1.98.1, the RISC0 3.1.0 simulator (`RISC0_SERVER_PATH`), and a dedicated test wallet (`LEE_WALLET_HOME_DIR`) for `https://testnet.lez.logos.co`. Confirm LEZ v0.4.1 with the operator. Set `GUESTS` to the directory with independently verified guest binaries. Use a fresh `ADMIN` and separate `BUYER` and `TREASURY` accounts. Fund `ADMIN` and `BUYER` with native test units and give `BUYER` test `COLLATERAL` in its canonical ATA.

From the repository root, build the historical CLI and the direct SDK example in a temporary directory. Do not deploy guests.

```bash
RUN=$(mktemp -d)
git archive 320b192 | tar -x -C "$RUN"
cp cli/examples/public_curve_buy.rs "$RUN/cli/examples/"
CURVE_EMERGENCY_AUTHORITY=22b3672647bcab852a2710671041ac4c0c78c16b6f392d3013806605a1002401 \
LAUNCHPAD_TOKEN_PROGRAM_ACCOUNT=80f06716094e5297a505298a07ce310ced1a40824fe064066c97999f8fcd11ce \
LAUNCHPAD_ATA_PROGRAM_ACCOUNT=d51e2ae8269e8d9b9a3fab0eec87364246030a2a423705fe95af4d552fe0edd5 \
CARGO_TARGET_DIR="$RUN/target" \
cargo +1.98.1 build --locked --manifest-path "$RUN/Cargo.toml" -p launchpad-cli \
  --bin launchpad --example public_curve_buy --example deploy_local_guest
LP="$RUN/target/debug/launchpad"
```

Before signing, verify the five programs used by the curve against the trusted deployment record. Set `AUTHORITY`, `FACTORY`, and `CURVE` from the table. Require `deployment_status=installed` and the expected account and image ID from every check. Do not use live headers as their own pins.

```bash
check_guest() {
  "$RUN/target/debug/examples/deploy_local_guest" "$@" --check-only --payer "$ADMIN" \
    --public-endpoint https://testnet.lez.logos.co --test-wallet-home "$LEE_WALLET_HOME_DIR" \
    --expected-zone 52a0e23142834d7fd34215a14622015982d3c0b2e5c0252a74addf9bb6671bcb
}
deps=(--token-guest "$GUESTS/token.bin" --ata-guest "$GUESTS/ata.bin" --authority-guest "$GUESTS/authority.bin")
check_guest "$GUESTS/token.bin" --kind token
check_guest "$GUESTS/ata.bin" --kind ata
check_guest "$GUESTS/authority.bin" --header "$AUTHORITY"
check_guest "$GUESTS/factory.bin" --kind launchpad --header "$FACTORY" "${deps[@]}"
check_guest "$GUESTS/curve.bin" --kind launchpad --header "$CURVE" "${deps[@]}"
```

Create the read and trade profile:

```bash
PROFILE="$RUN/launchpad_profile.json"
jq -n --arg factory "$FACTORY" --arg curve "$CURVE" '{
  sequencer_url: "https://testnet.lez.logos.co", deployments: [
    {factory: $factory, engine: {kind: "bonding-curve", program: $curve},
     image_id: [3296106393,2769887624,4265446055,3197344732,237724302,4158150339,3784623557,766648658]}
  ]
}' > "$PROFILE"
```

Run one write at a time. Check its execution receipt and state or canonical ATA balances before the next write. If the CLI exits with a pending hash, check that hash until its outcome is known. Do not resend an unresolved transaction.

```bash
ns() { "$LP" --json --namespace "$ADMIN" "$@"; }
curve=(--curve-program-account "$CURVE" --curve-program-path "$GUESTS/curve.bin")
factory=(--factory-program-account "$FACTORY" --factory-program-path "$GUESTS/factory.bin")
ns configure "${curve[@]}" --treasury "$TREASURY" --protocol-fee-bps 75
ns update-fee "${curve[@]}" --admin "$ADMIN" --protocol-fee-bps 125
ns namespace-info --curve-program-account "$CURVE"
```

Set `END` to a future LEZ Clock time in Unix seconds. Leave enough time to trade before the scheduled close. Generate a fresh salt for each sale.

```bash
SALT=$(openssl rand -hex 32)
ns create-sale "${factory[@]}" --engine bonding-curve --engine-program-account "$CURVE" \
  --launch-salt "$SALT" --name 'Curve test sale' --uri https://example.invalid/test-sale.json \
  --creator "$ADMIN" --collateral-definition "$COLLATERAL" --sale-reserve 800 --creator-allocation 0 \
  --virtual-token-reserve 2000 --virtual-collateral-reserve 2000 \
  --trade-mode buy-and-sell --pausable --ending-policy scheduled --end-timestamp "$END"
```

Set `POOL` from the creation result or `terms.pool` from `sale-info`. Set `LAUNCH` to `terms.factory`. If the creation response has no pool but the receipt shows execution, look it up without signing:

```bash
ns sale-info --engine bonding-curve --launch-salt "$SALT" --collateral-definition "$COLLATERAL" \
  --factory-program-account "$FACTORY" --engine-program-account "$CURVE"
```

Review the buy cap (`CAP`) and sell floor (`FLOOR`) before signing. The sell quote must fail while the pool is paused.

```bash
pool() { "$LP" --json "$1" --pool "$POOL" --profile "$PROFILE" "${@:2}"; }
control() { ns "$1" "${factory[@]}" --launch-salt "$SALT" --creator "$ADMIN"; }
pool sale-info
pool price --tokens 25 --slippage-bps 500
"$RUN/target/debug/examples/public_curve_buy" --profile "$PROFILE" --pool "$POOL" \
  --participant "$BUYER" --tokens 25 --max-collateral "$CAP"
control pause-sale
pool price --sell --tokens 10 --slippage-bps 500
control resume-sale
pool price --sell --tokens 10 --slippage-bps 500
pool sell --participant "$BUYER" --tokens 10 --min-collateral "$FLOOR"
ns collect-fees "${factory[@]}" --namespace-program-account "$CURVE" --fee-payer "$ADMIN" --sale "$LAUNCH"
```

After the LEZ Clock reaches `END`, run `control withdraw`. If it exits with a pending hash, wait for its receipt. Run `control withdraw` again only if settlement is incomplete and no later hash is pending. Check `pool sale-info` and verify the creator payout and empty pool and factory holdings. Keep public receipts and readbacks. Keep wallet secrets and signed payloads out of the record.
