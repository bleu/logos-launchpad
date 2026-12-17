# Product goals and use cases

This brief describes the planned launchpad. It is not a list of shipped features. Use the terms in [CONTEXT.md](../../CONTEXT.md), the decisions in the [ADR index](../adr/README.md) and the current [execution limits](../architecture/workspace-guide.md#execution-and-evidence-limits).

## Goal

Give creators a choice of fixed-price, bonding-curve or weighted sales on LEZ. Give participants fresh quotes, explicit trade limits and sale history. Let operators use these tools within independent namespaces.

The product responds to [RFP-015](https://github.com/logos-co/rfp/blob/master/RFPs/RFP-015-bonding-curve-launchpad.md) and [RFP-016](https://github.com/logos-co/rfp/blob/master/RFPs/RFP-016-lbp-launchpad.md), with [bonding-curve](https://github.com/logos-co/rfp/issues/118) and [fixed-price and weighted sale](https://github.com/logos-co/rfp/issues/119) proposals. Internal acceptance does not establish external approval. The ADR index keeps RFP departures marked `To be reviewed by Logos team` visible.

## Users and interfaces

The admin app handles namespace administration. The configured-sales app handles creator and participant actions within its configured namespace. The apps are separate packages with separate authority roles. They use a non-UI shared core; the CLI uses the same SDK logic. See [ADR 0019](../adr/0019-product-packages.md).

| Actor | Goal | Rule |
| --- | --- | --- |
| Namespace administrator | Set the fee rate and treasury in separate operations; manage administration | Each sale keeps its creation namespace. Administration does not grant creator rights ([0006](../adr/0006-namespaces-and-authority.md)) |
| Emergency authority | Freeze or unfreeze swaps in a namespace | Separate from creator pause and namespace administration ([0028](../adr/0028-token-custody-and-freeze.md)) |
| Creator | Configure and fund a sale | Immutable typed inputs and shared setup policies; separate pricing and custody ([0031](../adr/0031-shared-launch-factory.md)) |
| Participant | Inspect, quote and trade | A fresh quote does not reserve a price. Use an explicit slippage limit; sell only when the trade mode permits ([0017](../adr/0017-quotes-and-slippage.md), [0021](../adr/0021-modes-and-open-limits.md)) |
| Participant | Use a sale allowlist | Prove membership and control of the approved public account. For a private buy, the approved public account only authorizes the purchase ([allowlist design](../architecture/allowlist-proof.md)) |
| Participant | Use and recover a private trade | Pay the public pool directly from a private Token holding. Collect one trade's output and any change separately, without expiry ([private participation](../architecture/private-participation.md)) |
| Any caller | Collect namespace fees | Pay all accrued fees to the current treasury; the caller cannot redirect them ([0015](../adr/0015-fee-accounting.md)) |
| Creator | Settle manually without an adapter | Receive unsold inventory, recorded collateral and `R` after the selected ending condition; allocation claims remain separate ([0020](../adr/0020-settlement-and-graduation.md)) |
| Any caller | Execute or retry a configured graduation hook | Use the saved adapter and post-close settlement route. Callback success does not prove DEX liquidity ([0020](../adr/0020-settlement-and-graduation.md)) |
| Participant or operator | Inspect listings and history | Read the existing indexer through a backend module API. Chain state governs execution ([0027](../adr/0027-events-and-history.md)) |

## Sale types

| Rule | Fixed-price sale | Bonding-curve sale | Weighted sale |
| --- | --- | --- | --- |
| Pricing and backing | [Exact ratio in smallest units](../adr/0032-fixed-price-lbp-setup.md); [recorded collateral starts at zero](../adr/0033-fixed-price-lbp-recorded-collateral.md) | [Virtual reserves set prices; real reserves back payouts](../adr/0009-curve-arithmetic.md) | [Creator funds a collateral seed](../adr/0030-lbp-pricing-collateral.md); balances and [scheduled weights](../adr/0026-lbp-clock-and-poke.md) set prices |
| Ending policy | `Scheduled`, `Depletion` or `Either` | `Scheduled`, `Depletion` or `Either` | `Scheduled` or `Either`; schedule end required |

One [creator-signed transaction](../adr/0031-shared-launch-factory.md#shared-setup) creates and funds a fresh sale. The [graduation reserve `R`](../adr/0020-settlement-and-graduation.md#graduation-reserve) stays outside trading. Donations do not increase payout rights.

All three sale types support exact-input and exact-output buys. `BuyAndSell` also enables both sell forms. Creators can set an optional [aggregate buy limit per block](../adr/0021-modes-and-open-limits.md#limits-and-open-work). Each capped buy is valid for one block only. This constrains the planned private route. See [trade modes](../adr/0021-modes-and-open-limits.md#sale-modes) and [slippage](../adr/0017-quotes-and-slippage.md).

All sales use the current namespace fee on collateral. Anyone can collect accrued fees for the current treasury before settlement. Retained sell fees stay in reserves or recorded proceeds. See [fee accounting](../adr/0015-fee-accounting.md) and [ending rules](../adr/0025-sale-closing.md).

See the [creation and private-purchase sequences](../architecture/sequence-diagrams/README.md) for flows.

The planned private route uses the same sale limits for buys and permitted sells. It never switches to a public trade automatically. One approval covers any required holding setup, the trade and one automatic attempt per claim in the same CLI session. The wallet handles each network fee. After an interruption, use `claim <trade-id>` to resume collection without repeating the trade.

## Mini-app acceptance criteria

These checks define the expected public flows for all three sale types in the same two mini-apps. See the [private trade acceptance scenarios](../architecture/private-participation.md#acceptance-scenarios) for the private route.

| App and flow | Pass condition |
| --- | --- |
| Admin: create and select a namespace | A signer can create a namespace without permission from another namespace. Selecting it shows its fee rate and treasury. Changing the selection shows the settings for the new namespace. |
| Admin: update fees or treasury | The current administrator can change either setting without changing the other. A signer who only administers a different namespace cannot change either setting and sees why the action failed. |
| Admin: hand over or renounce administration | The current administrator keeps control until the nominee accepts. After acceptance, only the new administrator can change settings. After renunciation, no account can use the former administrator role. |
| Configured sales: create a sale | The creator can review the allocation, pricing inputs and sale policies before approval. Successful creation funds the sale inventory in the configured namespace. The graduation reserve is separate and cannot be bought. |
| Configured sales: set up pricing | A bonding-curve sale requires virtual reserves. A fixed-price sale requires a positive price. A weighted sale requires a collateral seed, start and end weights, and an explicit start with a later end. An invalid price or weight schedule prevents creation, and the app shows which input to correct. |
| Configured sales: check quotes | A bonding-curve quote uses the current virtual reserves. A fixed-price quote uses the saved price and shows fees separately. A new weighted quote uses current pricing balances and the scheduled weight for the pricing second from the LEZ clock. It does not require a separate weight checkpoint. |
| Configured sales: approve a trade | Before approval, the participant sees quoted input and output, fees, the current price, price impact, and the maximum input or minimum receipt. The app submits the approved limit. If the required input exceeds the maximum or the receipt falls below the minimum, the trade fails. The app reports why and does not retry automatically. A `BuyOnly` sale does not offer a sell action. |
| Configured sales: buy on an allowlisted sale | An approved public trading account can buy with its matching membership proof when the other trade checks pass. A missing proof or one for a different account or sale does not permit a buy. Before approval, the app shows that the trading address and its proof are public. |
| Configured sales: close early | Early close is off by default and can only be enabled at creation. The app shows the saved policy to participants. Only the current creator of an enabled sale can close it early. After close, the app shows that trading has ended and offers the saved settlement route. See [ADR 0025](../adr/0025-sale-closing.md). |
| Configured sales: manage and settle | The current creator can pause and resume trades if the sale permits pause and has not ended. Settlement is unavailable until the sale ends. The creator can then settle manually if there is no adapter. If there is an adapter, the app offers the saved graduation route without a manual bypass. |
| Configured sales: inspect and collect fees | The app shows the accrued fees for each sale. Any caller can collect them for one sale or several sales in the configured namespace. The fees go to the current treasury. Collecting again with no new accrual makes no second payment. |
| Configured sales: browse sales and history | The app shows its configured namespace and its fee rate and treasury. Listings and purchase history include only that namespace. Stale listings do not override current trade or settlement rules. |

## Scope limits

Six programs are installed on the LEZ v0.4.1 public testnet. Namespace setup, sale creation and trades on testnet remain unverified. There is no production deployment. See the [workspace guide](../architecture/workspace-guide.md#execution-and-evidence-limits) for evidence and limits.

The QML apps and shared core remain status placeholders. Private routes return explicit unsupported errors. Normal weighted trades use the pinned upstream clock; [ADR 0026](../adr/0026-lbp-clock-and-poke.md#pricing-clock) states its limits. Weighted math is unaudited.

Allowlists apply to buys in all three engines. Approval permits repeated buys without a purchase cap and does not prove human uniqueness. The wallet should prefer an unused approved address and warn before deliberate reuse. Fresh addresses do not guarantee unlinkability. See [ADR 0021](../adr/0021-modes-and-open-limits.md) and the [public execution evidence](../architecture/allowlist-proof.md#public-execution-evidence).

The [proposal review register](proposal-departures.md) lists departures that still need Logos review. Wallet integration awaits LP-0021 under [ADR 0029](../adr/0029-wallet-integration.md). Privacy warnings are required before approval; acknowledgement frequency remains undecided.

Use the existing indexer and explorer; a separate indexer and derived analytics view are outside scope. See [verification boundaries](../adr/0022-verification-boundaries.md) and [repository layout](../architecture/repository-layout.md).
