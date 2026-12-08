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
