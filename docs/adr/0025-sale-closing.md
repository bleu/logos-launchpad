# ADR 0025: Shared sale ending rules

Status: Accepted internally. Settlement before a weighted sale's scheduled end and deferral of the minimum curve duration need Logos review.

## Decision

Check an immutable ending policy at the pool boundary. [ADR 0031](0031-shared-launch-factory.md) defines shared policy ownership. No sale ends on a collateral-raised target.

| Policy | Trading and settlement | Supported creation |
| --- | --- | --- |
| `Scheduled` | Ends at the configured end; depletion does not permit early settlement | Bonding-curve, fixed-price and weighted sales |
| `Depletion` | Ends when the selected recorded reserve is exhausted | Bonding-curve and fixed-price sales; no end timestamp |
| `Either` | Ends at selected depletion or the configured end, whichever occurs first | Bonding-curve, fixed-price and weighted sales |

A bonding-curve sale must have a scheduled end or permit creator early close. Reject `Depletion` with early close disabled at creation. This gives the creator a way to settle if buyers stop before sellout. A [zero quote](0009-curve-arithmetic.md#final-exact-output-buy) alone does not end a sale.

All sales reject the legacy `Manual` ending value. No final trade or separate close transaction is required for an automatic ending. Weighted sales require their schedule end for pricing and as a settlement fallback, including with `Either`. A bonding-curve sale with a configured expiry must be created and funded in one transaction before that expiry.

Selected depletion is final: later trades cannot reopen that sale. `Scheduled` ignores depletion for ending decisions. Empty inventory prevents buys, but on its own it does not permit early proceeds or `AfterEnd` allocation payouts for a `Scheduled` sale. Only recorded trading depletion counts; settlement payouts cannot create depletion evidence. Pause and namespace freeze block trades without moving the schedule or changing settlement rights.

Public application, SDK and CLI timestamps remain Unix seconds. Programs convert stored schedule bounds to LEZ milliseconds with checked arithmetic and attach response validity windows. LEZ checks these against the inclusion-block timestamp: starts are inclusive and ends are exclusive. Buys must enter before a configured end; scheduled payouts must enter at or after it. Saved clock data can be from the previous block and cannot enforce these deadlines. Caller `now` values remain hints; any lifecycle branch they select must have the matching inclusion-time bound. Selected depletion needs no scheduled-end lower bound, including for weighted `Either` payouts and retries. See the [time research note](../research/lez-clock-and-transaction-time.md) for upstream sources and producer-timestamp limits.

After a valid ending, all three engines settle unsold inventory, recorded collateral and the separate graduation reserve `R` through the saved [payout route](0020-settlement-and-graduation.md). Manual settlement requires current creator authority and no configured adapter. Preserve the unsold count and record completion separately. Partial withdrawals and duplicate payouts are unsupported. Pricing collateral grants no separate payout right.

The separate `AfterEnd` allocation is available after a valid ending and can be claimed before or after proceeds settlement. Keep `AfterSetup` behavior unchanged. Fee collection, settlement and allocation claims remain available while frozen. Controls reject ended sales; repeated authorized pause or resume calls otherwise succeed without another change event. Resume cannot clear namespace freeze.

## Creator early close

The creator can enable early close only at Factory creation. It is off by default. All three sale types use the same rule: the current creator can close a funded sale before its automatic ending, even before its start or while swaps are paused or frozen. A timed close must enter a LEZ block before the scheduled end. If selected depletion has already ended the sale, early close fails.

Early close stops trading permanently and emits one close event. It does not move tokens or change the schedule. The saved settlement route and `AfterEnd` claims become available at once. Settlement needs a separate transaction. Neither resume nor thaw reopens the sale.

## Reason and limits

RFP-015 asks for creator close. The creation option makes this permission visible to participants before they trade. Using one rule for all sale types means a weighted sale can settle before its scheduled end after early close. RFP-016 ties withdrawal to the scheduled end, so this difference needs Logos review.

The submitted curve proposal lists an enforced minimum duration under Soft-3. RFP-015 calls for enough time for the private route. Defer the minimum until the private route works and we can measure its proof and inclusion latency. The previous five-minute value had no measured basis. Short public sales are possible in the interim. Creator pause and depletion can also shorten trading.

Trading and payout eligibility must follow the same saved policy. Local guest checks cover transfers, burns, rollback and retries, not live clock support, private execution or production readiness. See [workspace evidence](../architecture/workspace-guide.md#execution-and-evidence-limits) and [fee policy](0015-fee-accounting.md).

## Sources

- [RFP-015 bonding-curve launchpad](https://github.com/logos-co/rfp/blob/master/RFPs/RFP-015-bonding-curve-launchpad.md)
- [RFP-016 fixed-price and weighted sales](https://github.com/logos-co/rfp/blob/master/RFPs/RFP-016-lbp-launchpad.md)
