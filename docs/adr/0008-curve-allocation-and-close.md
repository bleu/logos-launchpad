# ADR 0008: Curve allocations

Status: Accepted internally; To be reviewed by Logos team

## Decision

Mint purchasable curve allocation `D`, optional graduation reserve `R` and the separate creator allocation. Check their sum before minting. Fund only `D` into the pool; keep `R` in mint custody and creator allocation in its separate escrow. `R` cannot affect trading or depletion. Post-close payouts follow the shared [graduation policy](0020-settlement-and-graduation.md).

## Creation checks

For both trade modes, reject a sale if one smallest collateral unit before fees can buy all of `D`. With initial virtual launch-token reserve `Vt` and collateral reserve `Vc`, that unit buys `floor(Vt / (Vc + 1))` tokens. Such a sale has only one positive price for the whole allocation.

If the creator sets a [per-block limit](0021-modes-and-open-limits.md#limits-and-open-work), require at least `ceil(Vt / Vc)` launch tokens. This conservative bound lets a fresh block cover one initial price step. For example, with `Vt = 1000` and `Vc = 10`, a limit of 10 lets the first buyer pay 1 for 10. The next 10 cost zero and paying 1 buys 156. Require at least 100 instead. A partially used block can still require a wait.

See [final buys](0009-curve-arithmetic.md#final-exact-output-buy) for rounding after a trade and [ending rules](0025-sale-closing.md) for the required fallback.

## Reason and limits

Factory allocation policy keeps launch terms outside the neutral curve pool. [Ending rules](0025-sale-closing.md) govern payout eligibility. These rules do not define fixed-price or weighted allocations. External Logos review remains pending.

## Sources

- [Curve proposal](https://github.com/logos-co/rfp/issues/118)
- [Curve PoC settlement decision](https://github.com/bleu/lez-bonding-curve-launchpad/blob/778f92169ac08edf3cff02bbf2e45d770f176283/docs/adr/0007-factory-closure-and-creator-settlement.md)
