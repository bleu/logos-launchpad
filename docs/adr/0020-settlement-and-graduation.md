# ADR 0020: Manual settlement by the current creator

Status: Accepted internally; removal of graduation and its reserve is pending in code. To be reviewed by Logos team.

## Decision

Use only manual settlement for bonding-curve, fixed-price and weighted sales. After setup completes and the [sale ends](0025-sale-closing.md), the [current creator](0006-namespaces-and-authority.md) must authorize each settlement step, including retries. Closing a sale does not transfer tokens. Settlement uses public Token holdings. Private settlement is unsupported.

Pay all recorded unsold launch tokens and recorded collateral to the current creator. Do not burn unsold tokens or allow partial withdrawals. Weighted collateral includes the [seed](0030-lbp-pricing-collateral.md). Neither the seed nor pricing collateral gives a second payout right. A sale with no buyers can settle after it ends.

Pay remaining [accrued fees](0015-fee-accounting.md) to the current namespace treasury. Keep surplus in custody. Fee collection and creator allocation claims remain independent of settlement. The creator allocation keeps its own release rule.

[Creator deposit](0031-shared-launch-factory.md#launch-token-and-creator-deposit) includes only sale inventory and any creator allocation. Do not reserve tokens for graduation. Remove payout splits, the distribution program, graduation hooks and settlement adapters.

## Reason

If a required external program rejects a payout, the creator cannot withdraw even their own share. Direct payment removes that dependency. The creator handles any later payments to contributors or deposits into a DEX outside Launchpad.

## Completion and retries

For a bonding-curve sale, prepare factory custody, withdraw the pool's real reserves, then pay the creator from the recorded withdrawal amounts. For fixed-price and weighted sales, the factory must verify completion by the bound pool before it records completion.

Check custody backing before payout. Preserve the unsold count and record completion separately, even when both amounts are zero. Settlement cannot create depletion evidence. A failure rolls back the current transaction. Retry from the last committed stage. A completed payout cannot repeat.

See [verification boundaries](0022-verification-boundaries.md) and [execution limits](../architecture/workspace-guide.md#execution-and-evidence-limits).

## Sources

- [Curve proposal](https://github.com/logos-co/rfp/issues/118)
- [Curve PoC settlement decision](https://github.com/bleu/lez-bonding-curve-launchpad/blob/778f92169ac08edf3cff02bbf2e45d770f176283/docs/adr/0007-factory-closure-and-creator-settlement.md)
