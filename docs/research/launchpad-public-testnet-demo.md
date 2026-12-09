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
