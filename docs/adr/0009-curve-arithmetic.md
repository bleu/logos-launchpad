# ADR 0009: Checked curve pricing and reserve solvency

Status: Accepted as the reviewed PoC baseline

## Decision

Use checked `u128` constant-product arithmetic with pool-favouring rounding. Each initial virtual reserve must be positive and below `2^64`. Save their product as immutable `initial_k`; initialize current `k` to it.

Virtual reserves set prices but cannot back withdrawals. Cap output by the matching real reserve and exclude accrued fees from pricing reserves. Check arithmetic at runtime; creation bounds do not prove every trade safe.

Keep `k == initial_k` for the full sale. The virtual-reserve product can exceed `k` because of rounding. Neither [fee](0015-fee-accounting.md#creator-fees) changes the constant.

For example, start with 200 virtual launch tokens, 100 virtual collateral units and 150 tokens for sale. With a 5% creator fee and no namespace fee, Alice pays 106 units for 100 tokens. The curve receives 100 and the creator earns 6. Selling all 100 tokens back pays Alice 95 and earns the creator 5 more. The reserves return to their starting values. Bob pays 106 for the same 100 tokens. Collection of the 11 units does not change that quote.

## Solvency argument

### Pricing and rounding

Let `V_in` and `V_out` be the virtual reserves in trade direction. Let `e` be the net pricing input and `q` the output before any sell fees. An exact-input trade pays `q = V_out - ceil(k / (V_in + e))`. An exact-output trade requires `e = ceil(k / (V_out - q)) - V_in`. For an exact-output buy, `q` is the requested launch-token amount. For an exact-output sell, find a gross `q` that pays the requested net collateral after both separately rounded [sell fees](0015-fee-accounting.md#creator-fees). Round output down and required input up. Reject a quote if either input or output is zero. In both forms, ceiling division gives `(V_in + e) * (V_out - q) >= k`. Real reserves still limit every output independently.

### Real backing

Let `B` be the collateral vault balance, `C` the real collateral reserve, and `F` the sum of both accrued fees. At activation, `C` and `F` are zero and the launch-token vault covers the sale inventory `D`. The [graduation reserve `R`](0020-settlement-and-graduation.md#graduation-reserve) stays outside the pool and cannot back a trade. The balance changes below apply to trades between a participant account and a separate pool account.

| Operation | Why backing is preserved |
| --- | --- |
| Buy, either form | The buyer pays net pricing input `e` plus total fees `f`. The vault gains `e + f`, `C` gains `e`, and `F` gains `f`. The launch-token vault and its real reserve both fall by the output, which cannot exceed that reserve. |
| Sell, either form | Require gross collateral output `q <= C` before fees. The participant receives `q - f`, where `f` includes both fees. The vault loses that net amount, `C` falls by `q`, and `F` gains `f`. The drop in `C + F` equals the vault debit. The launch-token vault and its real reserve both gain the participant's input. |
| Collect fees | Each external fee transfer reduces `B` and `F` by the same amount and does not change `C`. If the vault is the treasury, clear only the namespace claim without a transfer and leave `C` unchanged. |

Each accepted operation therefore preserves `B >= C + F` and launch-token backing. Unsolicited transfers only increase the vault balances. Post-close payouts use the recorded reserves and accrued fees under the [settlement rules](0020-settlement-and-graduation.md); they do not spend surplus. When a transaction fails, its state changes and token transfers roll back together.

### Arithmetic limits

Each initial virtual reserve is at most `2^64 - 1`, so their product is less than `2^128` and fits in `u128`. Later reserves can grow. Check quote arithmetic, reserve and fee updates and `C + F`. A zero pricing divisor, an amount outside its reserve, or a result that cannot fit causes rejection rather than a wrapped value. The proof compares virtual products as mathematical integers. The program checks the product bound with ceiling division, so it does not require the updated product to fit in `u128`.

See the [pricing formulas](../../crates/curve-math/src/lib.rs), [pool implementation](../../crates/pool/src/lib.rs), [randomized invariant tests](../../crates/pool/tests/proptest_invariants.rs) and [execution limits](../architecture/workspace-guide.md#execution-and-evidence-limits).

## Sources

- [Curve PoC bounds ADR](https://github.com/bleu/lez-bonding-curve-launchpad/blob/778f92169ac08edf3cff02bbf2e45d770f176283/docs/adr/0004-u128-bounds-for-the-curve-arithmetic.md)
- [Curve PoC revised fee/invariant ADR](https://github.com/bleu/lez-bonding-curve-launchpad/blob/778f92169ac08edf3cff02bbf2e45d770f176283/docs/adr/0005-dual-input-fees-and-monotonic-reserve-product.md)
