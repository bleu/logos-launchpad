# ADR 0031: Shared launch setup and reusable pool policies

Status: Accepted internally. Creator deposits are pending implementation. The current factory still creates a new token for each sale.

## Decision

### Factory and mechanism boundaries

Use the launch factory for creator deposits, allocation, namespace binding and setup validation when rules match. Keep typed bonding-curve, fixed-price and weighted inputs separate. Namespace state is logical per-namespace configuration; this does not select a registry, shared physical schema, cross-factory account owner or deployment layout.

Keep each engine's pricing, pool state, custody and lifecycle effects separate. The ordered-pair curve pool owns pricing, real-reserve solvency, trading and token custody. The factory controls curve pool setup, pause and reserve recovery for settlement. It also owns allocations, creator rights and settlement policy. Keep launch vocabulary outside pure curve math.

Reuse libraries, platform adapters, serialization and errors only where behavior matches. Do not force engines into a generic pool-state model. Each engine keeps its own custody, backing and account checks.

### Launch token and creator deposit

A project can sell tokens from its treasury without creating a different token with the same name. Use the token definition ID to identify the launch token. Each program instruction, SDK call or CLI command creates one sale. Several sales can use the same token at the same time. Each has separate custody and terms.

The SDK and CLI offer an optional `create-token` transaction. It creates a fixed supply without mint authority and returns the token definition ID. The creator can keep the tokens or use them later. `create-sale` requires a token definition ID and never creates a token. A failed sale does not undo token creation.

For all three sale types, the factory takes the [full deposit](0020-settlement-and-graduation.md#graduation-reserve) from the signing creator's launch-token ATA. A separate treasury must first transfer the tokens to the creator. The factory accepts compatible tokens with or without mint authority. It reads the total supply and mint authority from the token definition and saves both values at setup. The SDK reports these values alongside the current values. The deposit can cover only part of the supply. A mint authority can increase the supply later.

The creator selects the [trade mode](0021-modes-and-open-limits.md#sale-modes). In `BuyAndSell`, holders can sell tokens they acquired elsewhere. For example, an existing holder can withdraw all available collateral before a buyer tries to sell back. `BuyOnly` blocks all sales back to the pool. The factory does not track where holders got their tokens.

### Shared setup

Each fresh public sale uses one creator-signed transaction. The deposit, role initialization, allocation, pool preparation and funding are internal stages. Success leaves a funded sale, subject to its trading schedule. Failure rolls back sale state, token changes and sale events. No partial setup persists, and the creator cannot resume creation across transactions.

Only the pinned factory can prepare a sale pool. The curve and LBP guests bind to the factory program account at build time. Setup checks both that program account and the canonical factory sale sender. The public pool `Execute` entry point handles trades only. See [build contexts](../architecture/workspace-guide.md#build-contexts) for the pin and deployment order.

Curve setup prepares an unfunded pool, transfers `D` from factory custody, then activates the pool after checking vault backing. It keeps `R` in reserve escrow and the separate creator allocation in escrow. See [curve allocations](0008-curve-allocation-and-close.md) and [fixed-price setup](0032-fixed-price-lbp-setup.md) for their custody rules.

Weighted setup transfers inventory from factory custody and the full collateral seed from the creator. A vault donation cannot replace the seed. Check creator balance and vault capacity before transfer. Activate only with backed inventory and seed. Pay an `AfterSetup` allocation in the same transaction; keep an `AfterEnd` allocation in escrow. [ADR 0026](0026-lbp-clock-and-poke.md) defines weighted start and weights.

## Policy contract

Treat the calculations as pricing engines. Share ending, fee and optional eligibility policies through small typed configurations, not a runtime plugin system. `crates/sale-policy` owns common decisions; each caller owns custody accounting. Creation saves supported choices. Setup and pool entry reject substitutions. Policies must hold at the pool boundary even when callers bypass the factory or SDK.

Separate permission to trade from permission to settle. Preserve authority, freeze, inclusion-time bounds, allocations, seed backing, vault coverage and retries. Shared [ending rules](0025-sale-closing.md) keep inclusive starts and exclusive ends. Selected depletion is final and needs no scheduled-end payout bound; `Scheduled` ignores depletion for payouts. Empty inventory blocks buys. Settlement payouts cannot create depletion evidence.

All engines use collateral namespace fees and immutable factory trade modes. See [fees](0015-fee-accounting.md), [modes](0021-modes-and-open-limits.md), [weighted accounting](0030-lbp-pricing-collateral.md) and [settlement routes](0020-settlement-and-graduation.md). New policy choices require explicit accounting rules. All engines save the shared immutable graduation policy at creation.

The shared buy allowlist uses `crates/eligibility-policy`, pre-approved public account batches and repeated authorized purchases. Setup preserves the initial policy. [Public execution evidence](../architecture/allowlist-proof.md#public-execution-evidence) does not supply private holdings or complete private routes; normal weighted builds use the pinned upstream clock under [ADR 0026](0026-lbp-clock-and-poke.md).

Creation fixes `PausePolicy` as disabled or creator-controlled. The current creator requests pause through the factory. Authenticate every call, including retries. Pause blocks swaps but permits fees and safe settlement. Resume cannot move the schedule, clear emergency freeze or reopen an ended sale. Authorized unchanged controls emit no change event.

## Program events

`SaleEventV1` identifies namespace, pricing engine and pool or launch. Emit public changes for setup, trades, controls, fees, allocation, closure, settlement and graduation. Source declarations define generated IDL payloads and selectors. Weighted legacy selectors and payload bytes remain unchanged. Changed shared payloads require updated decoders; do not claim old wire compatibility.

Record closure once through a successful pool operation, with reason and inclusion bounds. Time passing alone emits nothing. Allocation reads do not record closure. Fee events distinguish discharged liability from tokens transferred. Authenticated no-ops emit no change event. Failed transactions commit neither changes nor events. Indexer delivery and history are outside this contract; see [ADR 0027](0027-events-and-history.md).

## Reason and limits

Shared decisions reduce policy drift without making pricing state or custody interchangeable. Test through each engine's interface. Signed guest tests must check token effects, rollback and retries; callback success does not prove DEX liquidity. See [execution limits](../architecture/workspace-guide.md#execution-and-evidence-limits). Private routes, real proofs and deployment readiness remain pending.

## Sources

- [Neutral curve pool boundary](https://github.com/bleu/lez-bonding-curve-launchpad/blob/778f92169ac08edf3cff02bbf2e45d770f176283/docs/adr/0006-neutral-bounded-pool-interface.md)
- [Typed sale inputs](0007-typed-sale-inputs.md)
- [Fixed-price and weighted sale proposal](https://github.com/logos-co/rfp/issues/119)
