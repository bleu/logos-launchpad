# ADR 0017: Fresh quotes and explicit slippage limits

Status: Accepted

## Decision

Integrations must obtain fresh quotes and set limits from the participant's selected slippage tolerance. Never silently use an unrestricted trade. The program checks limits against current pricing reserves and applicable fees. Actor execution and SDK quotes share pricing calculations and immutable trade-mode checks under [ADR 0021](0021-modes-and-open-limits.md). For weighted quotes, the SDK reads the saved second from the canonical clock. Weighted trade instructions carry no caller timestamp. The program reads its own clock and enforces the inclusion window under [ADR 0026](0026-lbp-clock-and-poke.md).

For all factory engines, exact-input `min_amount_out` limits the participant's receipt after both fees on a sell. Exact-output buy `max_amount_in` caps the full collateral debit, including fees. Exact-output sell `max_amount_in` caps the launch-token debit for the requested net collateral. The program rounds the required launch-token debit up and rejects a trade if the debit exceeds the cap. SDK quotes and public execution must enforce the same [trade mode](0021-modes-and-open-limits.md#sale-modes).

For public trades in all three engines, the SDK and CLI accept an explicit amount limit or a slippage tolerance of 0 to 9,999 basis points. If neither is set, use 100 basis points (1%). Round a maximum spend down and a minimum receipt up. After approval, submit the displayed limit once. A changed price or an unknown result must not cause an automatic retry.

The [CLI](../architecture/workspace-guide.md#cli-sale-creation-reads-and-public-write-results) can quote all four trade forms without a wallet. A quote does not check the participant's membership or reserve a price.

The UI must show the tolerance and handle rejected limits without promising the quoted output. Test stale quotes and rejected limits in the SDK, CLI and app. See [execution and evidence limits](../architecture/workspace-guide.md#execution-and-evidence-limits).

## Sources

- [Curve proposal](https://github.com/logos-co/rfp/issues/118)
- [Reviewed curve context](https://github.com/bleu/lez-bonding-curve-launchpad/blob/778f92169ac08edf3cff02bbf2e45d770f176283/CONTEXT.md)
