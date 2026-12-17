# ADR 0009: Checked curve pricing and reserve solvency

Status: Accepted internally. The final buy rule changes the reviewed PoC baseline and needs Logos review.

## Decision

Use checked `u128` constant-product arithmetic with pool-favouring rounding. Each initial virtual reserve must be positive and below `2^64`. Save their product as immutable `initial_k`; initialize current `k` to it.

Virtual reserves set prices but cannot back withdrawals. Cap output by the matching real reserve and exclude accrued fees from pricing reserves. Check arithmetic at runtime; creation bounds do not prove every trade safe.

Factory curve sales can set a retained sell fee at creation. It defaults to zero. It retains collateral inside the pool and can increase `k`. This changes the fixed invariant specified in the curve proposal and needs Logos review. Namespace fees remain separate from reserves.

Curve pool quotes use current `k`. Retained sell collateral `r` increases it by `k_after = k_before + virtual_token_after * r`, with checked arithmetic. Namespace fees do not increase `k`. At zero retained sell-fee rate, `k == initial_k`. The virtual-reserve product stays at least current `k`; rounding can make that product decrease between trades.

## Solvency argument

### Pricing and rounding

Let `V_in` and `V_out` be the virtual reserves in trade direction. Let `e` be the net pricing input and `q` the output before any sell fees. An exact-input trade pays `q = V_out - ceil(k / (V_in + e))`. An exact-output trade requires `e = ceil(k / (V_out - q)) - V_in`. For an exact-output buy, `q` is the requested launch-token amount. For an exact-output sell, find a gross `q` that pays the requested net collateral after both separately rounded [sell fees](0015-fee-accounting.md#retained-sell-fees). Round output down and required input up. Reject zero outputs and zero payments. Apply the [final buy rule](#final-exact-output-buy) before checking payment. In both forms, ceiling division gives `(V_in + e) * (V_out - q) >= k` before the retained fee is added.

On a sell, let `r` be retained collateral and `V_token'` the updated virtual launch-token reserve. Adding `r` to the virtual collateral reserve increases the virtual product by `V_token' * r`. The program adds the same amount to `k`, so the product still covers the new `k`. This inequality is a pricing check. Real reserves still limit every output independently.

### Final exact-output buy

If the formula gives zero for **all** remaining real token0, charge one smallest collateral unit before namespace fees. Apply the usual fee and maximum debit checks. Add that unit to the real and virtual collateral reserves. This increases the virtual product above `k` without changing `k`. Reject a zero-cost partial buy. Exact-input buys still reject excess output. Sells do not change.

With virtual reserves of 1,000 launch tokens and 10 collateral units, buying 799 of 800 costs 40 units. Buying 800 at once also costs 40. If the participant chooses 799, another participant can buy the last token for 1. The sale then raises 41 before fees. Keep the inventory available because a zero quote can cover a large share of `D`. With `D = 150`, buying 100 for 2 leaves 50.

For an exact-output buy, the SDK quotes the full remaining inventory against the same state. Offer it only if it fits the remaining block allowance and the total debit including fees is identical. Keep the requested amount unless the participant selects the larger amount. Submit a normal [exact-output buy](0017-quotes-and-slippage.md) with the approved limit.

### Real backing

Let `B` be the collateral vault balance, `C` the real collateral reserve, and `F` the accrued namespace fees. At activation, `C` and `F` are zero and the launch-token vault covers the sale inventory `D`. The [graduation reserve `R`](0020-settlement-and-graduation.md#graduation-reserve) stays outside the pool and cannot back a trade. The balance changes below apply to trades between a participant account and a separate pool account.

| Operation | Why backing is preserved |
| --- | --- |
| Buy, either form | The buyer pays net pricing input `e` plus namespace fee `f`. The vault gains `e + f`, `C` gains `e`, and `F` gains `f`. The launch-token vault and its real reserve both fall by the output, which cannot exceed that reserve. |
| Sell, either form | Require gross collateral output `q <= C` before fees. The participant receives `q - f - r`, where `f` is the namespace fee. The vault loses that net amount, `C` falls by `q - r`, and `F` gains `f`. The drop in `C + F` equals the vault debit. The launch-token vault and its real reserve both gain the participant's input. |
| Collect fees | A transfer to a separate treasury reduces `B` and `F` by the same amount and does not change `C`. If the vault is the treasury, clear `F` without a transfer and leave `C` unchanged. |

Each accepted operation therefore preserves `B >= C + F` and launch-token backing. Unsolicited transfers only increase the vault balances. Post-close payouts use the recorded reserves and accrued fees under the [settlement rules](0020-settlement-and-graduation.md); they do not spend surplus. When a transaction fails, its state changes and token transfers roll back together.

### Arithmetic limits

Each initial virtual reserve is at most `2^64 - 1`, so their product is less than `2^128` and fits in `u128`. This only bounds `initial_k`. Later reserves and the current `k` can grow. The program checks quote arithmetic, reserve and fee updates, `C + F`, and both the multiply and add for `k + V_token' * r`. A zero pricing divisor, an amount outside its reserve, or a result that cannot fit causes rejection rather than a wrapped value. The proof compares virtual products as mathematical integers. The program checks the product bound with ceiling division, so it does not require the updated product to fit in `u128`.

A state snapshot cannot prove the history of retained fees or `k` updates. See the [pricing formulas](../../crates/curve-math/src/lib.rs), [pool implementation](../../crates/pool/src/lib.rs), [randomized invariant tests](../../crates/pool/tests/proptest_invariants.rs) and [execution limits](../architecture/workspace-guide.md#execution-and-evidence-limits).

## Sources

- [Curve PoC bounds ADR](https://github.com/bleu/lez-bonding-curve-launchpad/blob/778f92169ac08edf3cff02bbf2e45d770f176283/docs/adr/0004-u128-bounds-for-the-curve-arithmetic.md)
- [Curve PoC revised fee/invariant ADR](https://github.com/bleu/lez-bonding-curve-launchpad/blob/778f92169ac08edf3cff02bbf2e45d770f176283/docs/adr/0005-dual-input-fees-and-monotonic-reserve-product.md)
