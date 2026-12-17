# ADR 0031: Shared launch setup and reusable pool policies

Status: Accepted; supply and settlement changes pending; private routes and readiness pending.

## Decision

### Factory and mechanism boundaries

Use the launch factory for common new-token creation, allocation, namespace binding and setup validation when rules match. Keep typed bonding-curve, fixed-price and weighted inputs separate. Namespace state is logical per-namespace configuration; this does not select a registry, shared physical schema, cross-factory account owner or deployment layout.

Keep each engine's pricing, pool state, custody and lifecycle effects separate. The ordered-pair curve pool owns pricing, real-reserve solvency, trading and token custody. The factory controls curve pool setup, pause and reserve recovery for settlement. It also owns launch supply, allocations, creator rights and settlement policy. Keep launch vocabulary outside pure curve math.

Reuse libraries, platform adapters, serialization and errors only where behavior matches. Do not force engines into a generic pool-state model. Each engine keeps its own custody, backing and account checks.

### Shared setup

For all three sale types, mint exactly the checked sum of positive sale inventory and optional creator allocation. Do not accept a separate total supply. Reject overflow before minting or funding. Only sale inventory enters the pool as launch tokens.

Each fresh public sale uses one creator-signed transaction. Minting, role initialization, allocation, pool preparation and funding are internal stages. Success leaves a funded sale, subject to its trading schedule. Failure rolls back sale state, token changes and sale events. No partial setup persists, and the creator cannot resume creation across transactions.

Only the pinned factory can prepare a sale pool. The curve and LBP guests bind to the factory program account at build time. Setup checks both that program account and the canonical factory sale sender. The public pool `Execute` entry point handles trades only. See [build contexts](../architecture/workspace-guide.md#build-contexts) for the pin and deployment order.

Curve setup prepares an unfunded pool, transfers `D` from factory custody, then activates the pool after checking vault backing. See [curve allocations](0008-curve-allocation-and-close.md) and [fixed-price setup](0032-fixed-price-lbp-setup.md) for their custody rules.

Weighted setup transfers inventory from factory custody and the full collateral seed from the creator. A vault donation cannot replace the seed. Check creator balance and vault capacity before transfer. Activate only with backed inventory and seed. Pay an `AfterSetup` allocation in the same transaction; keep an `AfterEnd` allocation in escrow. [ADR 0026](0026-lbp-clock-and-poke.md) defines weighted start and weights.

## Policy contract

Treat the calculations as pricing engines. Share ending, fee and optional eligibility policies through small typed configurations, not a runtime plugin system. `crates/sale-policy` owns common decisions; each caller owns custody accounting. Creation saves supported choices. Setup and pool entry reject substitutions. Policies must hold at the pool boundary even when callers bypass the factory or SDK.

Separate permission to trade from permission to settle. Preserve authority, freeze, inclusion-time bounds, allocations, seed backing, vault coverage and retries. Shared [ending rules](0025-sale-closing.md) keep inclusive starts and exclusive ends. Selected depletion is final and needs no scheduled-end payout bound; `Scheduled` ignores depletion for payouts. Empty inventory blocks buys. Settlement payouts cannot create depletion evidence.

All engines use collateral namespace fees and immutable factory trade modes. See [fees](0015-fee-accounting.md), [modes](0021-modes-and-open-limits.md), [weighted accounting](0030-lbp-pricing-collateral.md) and [manual settlement](0020-settlement-and-graduation.md). New policy choices require explicit accounting rules.

The shared buy allowlist uses `crates/eligibility-policy`, pre-approved public account batches and repeated authorized purchases. Setup preserves the initial policy. [Public execution evidence](../architecture/allowlist-proof.md#public-execution-evidence) does not supply private holdings or complete private routes; normal weighted builds use the pinned upstream clock under [ADR 0026](0026-lbp-clock-and-poke.md).

Creation fixes `PausePolicy` as disabled or creator-controlled. The current creator requests pause through the factory. Authenticate every call, including retries. Pause blocks swaps but permits fees and safe settlement. Resume cannot move the schedule, clear emergency freeze or reopen an ended sale. Authorized unchanged controls emit no change event.

## Program events

`SaleEventV1` identifies namespace, pricing engine and pool or launch. Emit public changes for setup, trades, controls, fees, allocation, closure and settlement. Source declarations define generated IDL payloads and selectors. Weighted legacy selectors and payload bytes remain unchanged. Changed shared payloads require updated decoders; do not claim old wire compatibility.

Record closure once through a successful pool operation, with reason and inclusion bounds. Time passing alone emits nothing. Allocation reads do not record closure. Fee events distinguish discharged liability from tokens transferred. Authenticated no-ops emit no change event. Failed transactions commit neither changes nor events. Indexer delivery and history are outside this contract; see [ADR 0027](0027-events-and-history.md).

## Reason and limits

Shared decisions reduce policy drift without making pricing state or custody interchangeable. Test through each engine's interface. Signed guest tests must check token effects, rollback and retries. See [execution limits](../architecture/workspace-guide.md#execution-and-evidence-limits). Private routes, real proofs and deployment readiness remain pending.

## Sources

- [Neutral curve pool boundary](https://github.com/bleu/lez-bonding-curve-launchpad/blob/778f92169ac08edf3cff02bbf2e45d770f176283/docs/adr/0006-neutral-bounded-pool-interface.md)
- [Typed sale inputs](0007-typed-sale-inputs.md)
- [Fixed-price and weighted sale proposal](https://github.com/logos-co/rfp/issues/119)
