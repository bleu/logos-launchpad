# ADR 0015: Namespace and creator fees

Status: Accepted internally; creator fees and other RFP departures: To be reviewed by Logos team

## Decision

### Sale rates and collection

All engines charge namespace fees in collateral: buy input or sell output. Curve factory collateral is token1. Every trade reads the current namespace rate. A namespace fee update applies to future trades on existing sales as well as new sales. SDK quotes use a current namespace snapshot and trades enforce the participant's slippage limit. The namespace administrator sets a rate from 0 to 9,999 basis points. Treasury and freeze are also live namespace settings.

Track accrued namespace fees separately from reserves and creator proceeds. Anyone can collect the full amount at any time. Collection is idempotent and pays the current namespace treasury, including fees accrued before a treasury change. The caller cannot redirect payment. Terminal settlement collects the remainder atomically with the relevant payout.

`collect-fees` takes an explicit list of factory launches in one namespace and sends one transaction. The list can mix sale types and include sales with no accrued fees. The command rejects empty lists, duplicates, invalid sales and lists above the limit before it sends. All payouts commit or roll back together. A revert can still cost a network fee. Split large lists across commands. If the reply is lost, check the printed hash with `launchpad tx-status`; the command does not resend.

If the curve pool is the treasury, record and clear the fee liability without self-transfer. Reserve withdrawal leaves those collected tokens in the vault. Do not treat them as liquidity. Fee-rate and treasury updates remain separate [administration operations](0006-namespaces-and-authority.md).

### Creator fees

At creation, the creator can set `creator_fee_bps` (0 to 9,999, default 0) and a recipient account outside the pool. A positive rate requires a nonzero recipient. Both terms stay fixed, even if the creator role changes. This applies to all sale types and both trade directions.

The namespace fee takes priority. On each trade, use `min(creator_fee_bps, 9_999 - namespace_bps)` for the creator. A namespace rate increase cannot push the combined rate to 100%. A later decrease restores the creator rate up to the new limit. The saved rate does not change.

Record creator fees separately from namespace fees, reserves and sale proceeds. Anyone can collect both balances together. Pay creator fees to the saved recipient and namespace fees to the current treasury. Settlement pays any remainder before the graduation split. Collection cannot change prices or pay a balance twice.

### Trade amounts

Calculate each fee separately as `ceil(gross * rate / 10_000)`. Subtract both from gross collateral to get net collateral. Reject zero or negative net amounts. Rounding can still consume a small trade. For exact-output trades, find the smallest gross amount that gives the required net. Start at `ceil(net * 10_000 / (10_000 - combined_bps))` and check both rounded fees. Separate rounding can cost one extra unit, so the starting amount may be too low.

Price buys with net collateral. For fixed-price buys, round token output down for exact input and required net collateral up for exact output. Spend the full gross input without a rounding refund. The maximum-input limit caps gross payment. On sells, check and debit the full gross output against available collateral. Pay the seller the net amount. Use checked arithmetic and reject zero output, inventory or slippage violations.

Weighted seed-inclusive accounting follows [ADR 0030](0030-lbp-pricing-collateral.md). Fixed-price recorded proceeds follow [ADR 0033](0033-fixed-price-lbp-recorded-collateral.md).

## Reason and limits

Fixed-price and weighted sales charge traders because both support `BuyAndSell`. Deducting the buy fee before pricing leaves net collateral to back the purchased tokens and records the treasury claim separately. With creator-borne buy fees, a fixed-price buyer could pay 100 units for 100 tokens while a 1-unit treasury claim leaves only 99 units for a full-price sell back. That model needs a creator subsidy, different sell terms or a buy-only restriction. Net-input pricing avoids this conflict without a separate subsidy. Creators receive net trading proceeds; buyers receive fewer tokens for the same gross input. Exact-output buyers pay the grossed-up amount. These effects must appear in quotes and confirmation views.

The proposed buy-only model can support creator-borne fees. This choice retains bidirectional sales and makes each trade pay its own namespace fee. It is a product change, not a consequence of shared code. [Balancer swap fees](https://balancer.gitbook.io/balancer-v2/concepts/fees) provide a precedent for trader-paid fees, but do not establish that this project's economics are externally approved. Fee burden does not require live rates or early collection; those are separate decisions.

Separate fees from backing so collection cannot change pricing or spend remaining obligations. Vault coverage, rounding and production-input evidence remain required; see [execution limits](../architecture/workspace-guide.md#execution-and-evidence-limits).

RFP-016 F.2 and F.10 specify a creation-time rate snapshot. A live rate gives all engines one rule and lets the administrator change fees for the whole namespace. Creators give up a guaranteed rate for the life of a sale. Anytime collection, trader-borne fees and payouts under the selected ending policy also differ from the RFP. See the [review register](../product/proposal-departures.md).

## Sources

- [Curve revised fee decision](https://github.com/bleu/lez-bonding-curve-launchpad/blob/778f92169ac08edf3cff02bbf2e45d770f176283/docs/adr/0005-dual-input-fees-and-monotonic-reserve-product.md)
- [Curve proposal](https://github.com/logos-co/rfp/issues/118)
- [Fixed-price and weighted sale proposal](https://github.com/logos-co/rfp/issues/119)
