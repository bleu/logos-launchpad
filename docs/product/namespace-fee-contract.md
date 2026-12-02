# Namespace, custody and fee overview

These rules apply to fixed-price, bonding-curve and weighted sales. The linked ADRs define the contract. Use the terms in [CONTEXT.md](../../CONTEXT.md); see the [workspace guide](../architecture/workspace-guide.md#execution-and-evidence-limits) for implementation evidence.

## Roles

Anyone can create a namespace with an administrator, fee rate and treasury. Each sale keeps its creation namespace. Namespace administration does not grant creator rights.

| Action | Authority |
| --- | --- |
| Change fee or treasury in separate operations | Current namespace administrator |
| Transfer administration to a signing-key account | Current namespace administrator only; no successor consent |
| Transfer administration to a PDA | Current namespace administrator, with PDA owner-program approval and a runtime seed grant |
| Renounce administration permanently | Current administrator |
| Create a sale or authorize manual payouts without an adapter | Sale creator role |
| Execute a configured graduation hook | Anyone, after the selected ending condition |
| Collect namespace fees | Anyone; payment goes to the current treasury |

For a signing-key successor, the successor's public initial signing-key descriptor must match its address. It does not prove possession of the signing key. See [role authority](../adr/0006-namespaces-and-authority.md) for bootstrap and transfer rules.

Namespace, creator and direct pool-owner roles remain separate. See [settlement routes](../adr/0020-settlement-and-graduation.md).

## Funds

Account checks cover the expected address, program owner, token definition and permission. Curve custody must cover real reserves and accrued fees. During trading, fixed-price and weighted vaults must satisfy `vault >= recorded collateral + accrued fees`. Weighted pricing collateral includes the seed but excludes namespace fees and surplus. Donations do not increase payout rights.

See [custody and freeze](../adr/0028-token-custody-and-freeze.md), [curve arithmetic](../adr/0009-curve-arithmetic.md), [fixed-price recorded collateral](../adr/0033-fixed-price-lbp-recorded-collateral.md) and [weighted pricing collateral](../adr/0030-lbp-pricing-collateral.md).

## Fees and settlement

Namespace fees use collateral buy input or sell output. Buys price net collateral after fees; exact-output buys gross up the required net amount. Retained sell fees stay in reserves or recorded proceeds and are separate from collectible namespace fees. [ADR 0015](../adr/0015-fee-accounting.md) defines rates, rounding, collection and treasury aliases.

All sale types use the current namespace rate. A rate update applies to future trades on active sales. The trade fails if the live namespace fee and saved retained sell fee would consume the entire sell output. See [fee accounting](../adr/0015-fee-accounting.md).

The selected ending policy controls creator payouts and `AfterEnd` allocations. Fee collection does not wait for settlement. A failed settlement transaction must roll back its effects; earlier completed stages stay complete. Recorded completion prevents duplicate payouts. See [ending rules](../adr/0025-sale-closing.md) and [settlement](../adr/0020-settlement-and-graduation.md).

## Events and errors

[ADR 0031](../adr/0031-shared-launch-factory.md#program-events) defines committed sale events. Source declarations and the [generated actor schema](../../idl/launchpad.json) define payloads and error types. Event emission does not establish indexer delivery or history. Apps read the existing indexer through the backend module API under [ADR 0027](../adr/0027-events-and-history.md).
