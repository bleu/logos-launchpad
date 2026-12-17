# ADR 0008: Curve allocations

Status: Accepted internally; To be reviewed by Logos team

## Decision

The [creator deposit](0031-shared-launch-factory.md#launch-token-and-creator-deposit) covers purchasable curve allocation `D`, optional graduation reserve `R` and the separate creator allocation. Fund only `D` into the pool; keep `R` in reserve escrow and creator allocation in its separate escrow. `R` cannot affect trading or depletion. Post-close payouts follow the shared [graduation policy](0020-settlement-and-graduation.md).

## Reason and limits

Factory allocation policy keeps launch terms outside the neutral curve pool. [Ending rules](0025-sale-closing.md) govern payout eligibility. These rules do not define fixed-price or weighted allocations. External Logos review remains pending.

## Sources

- [Curve proposal](https://github.com/logos-co/rfp/issues/118)
- [Curve PoC settlement decision](https://github.com/bleu/lez-bonding-curve-launchpad/blob/778f92169ac08edf3cff02bbf2e45d770f176283/docs/adr/0007-factory-closure-and-creator-settlement.md)
