# Private participation and recovery

This is the planned [private route](../adr/0018-private-participation.md). The [local bonding-curve check](local-node-checks.md#private-bonding-curve-buy-check) tests separate Token claims with a temporary public trader. It does not verify direct private payment or wallet-only recovery.

## Transaction contract

Before the trade, initialize a missing private output holding in a separate transaction. Wait for confirmation and refresh the quote before submission. Never change the approved limits. The trade pays the public pool directly from one funded private Token holding. Collection delivers the trade's output and any change to the participant. Do not use temporary public trading accounts or fall back to a public trade.

The wallet must control the input holding and the private output destination. Check the asset definitions and account types before approval. Bind the payment, pool, terms and destinations to the authorized trade. Verify that the correct pool vault receives the payment. Existing vault surplus is not evidence of payment.

Use the same pricing, custody, [fees](../adr/0015-fee-accounting.md) and sale controls as public trading. The pool applies the [participant's limits](../adr/0017-quotes-and-slippage.md) to the execution price. Never relax those limits on retry.

| Trade | Pay up front | Defer at execution |
| --- | --- | --- |
| Exact-input buy | Specified collateral | All launch tokens, at least the minimum |
| Exact-output buy | Maximum collateral | Requested launch tokens and any collateral above the actual gross cost |
| Exact-input sell in `BuyAndSell` | Specified launch tokens | Net collateral after fees, at least the minimum |
| Exact-output sell in `BuyAndSell` | Maximum launch tokens | Requested net collateral and any launch tokens above the actual debit |

For example, if the maximum is 10 and the gross cost is 9, return 1 to the private input holding. Do not deduct either trade fee twice. Reject a cost above 10. Payment, pool updates and native LEZ deferred messages must all commit or all roll back. Pending amounts are no longer available for trading, fee collection or settlement.

## Collection

Only the participant can collect. After the trade confirms, the participant uses the LEZ wallet to collect the output manually in a second transaction after holding setup. If an exact-output trade has change, claim it in a third transaction. Skip the change claim when the trade spends the full maximum. See [ADR 0018](../adr/0018-private-participation.md) for the wallet limit.

The wallet must show pending messages in private history. Confirm each claim before starting the next. Stop on failure or an unknown outcome. If the output claim succeeds and the change claim fails, only the change remains due. Keep separate trades independent, even when several are pending for the same wallet. LEZ tracks the deferred messages. There is no Launchpad claim registry.

Collection does not trade again. It does not check price, slippage, admission or the sale's current trading state. A pause, freeze, close or settlement must not prevent collection. There is no expiry. The participant cannot spend the output until collection succeeds.

## Allowlist policy

For an [allowlisted buy](allowlist-proof.md), prove membership and control of an approved public account for this purchase. A membership path alone is insufficient. Do not send funds through that account. Sells do not require membership.

Prefer an unused approved account per attempt. Keep the account reserved while the outcome is unknown. Warn before intentional reuse and never switch accounts silently. Reuse still requires fresh authorization. Do not introduce an allowance, a one-buy restriction or a private checking account.

## Approval and fees

Before approval, show the quote, limits, destinations, both trade fees, public effects and the cost or uncertainty of each network fee, including setup if needed. Explain that collection is separate. Each transaction requires funds only for its own fee. Use the LEZ wallet's fee controls, pay privately and return unused fee reserves privately. Warn if funds may be insufficient for collection. A rejected transaction can still cost a fee.

The [wallet](../adr/0029-wallet-integration.md) requests approval for setup if needed and for the trade. Trade approval does not authorize collection. The participant starts each claim in the wallet. Launchpad never starts collection or repeats a private transaction automatically.

## Submission and recovery

The SDK requests submission once per approved transaction through the LEZ wallet. The CLI displays the status and the transaction hash when available. Neither keeps a private transaction journal. The participant can close Launchpad and use the wallet's private history to check the original transaction and collect pending messages.

| Result | Action |
| --- | --- |
| Outcome unknown | Stop and check the original submission in the wallet. A timeout, missing hash or RPC acknowledgement does not establish the outcome. Do not send a replacement. |
| Trade rejected | Refresh wallet and sale state before proposing a new trade. Obtain fresh approval. |
| Trade confirmed | Report success and direct the participant to the wallet for collection. Never repeat the trade to fix collection or delayed balance sync. |
| Claim interrupted or unfunded | Check the claim status in the wallet. Collect only messages that are still due after the wallet resolves prior attempts. |

Launchpad has no participant claim command. Public transaction recovery and creator allocation claims are unchanged.

## Privacy and responsibilities

The SDK builds the trade. CLI and QML clients use SDK rules. The wallet controls keys, signing, private state and address rotation. Keep witnesses and proofs inside a protected participant-local proving boundary. Do not use remote proving or key custody.

Omit trader identity from private trade events. Preserve public trader identity on public trades and sale accounting on both routes. Check public messages, Token events, logs and indexer output for permanent private IDs. Do not put private IDs, balances, keys, membership secrets or proof inputs in logs or telemetry. Amounts, timing and pool changes remain visible. The creator can link approved addresses. Blinding and address rotation do not guarantee unlinkability.

## Acceptance scenarios

- Move the price in both directions after preparation. Check the execution amounts and reject trades outside the approved bounds. Check exact-output change and an exact spend with no change.
- Reject unauthorized payment, incorrect vault credit, changed destinations and mismatched allowlist authorization. Check replay protection and public trading separately.
- Force a late trade failure. Check that payment, pool state and deferred messages roll back together. Check network fees separately.
- Close Launchpad after the trade. Collect the output in the wallet. Restart the wallet and collect only the change after settlement. Reject duplicate collection. Keep another pending trade intact.
- Test missing output holdings, private fee payment and refunds, insufficient collection funds, lost replies and interrupted wallet sync. Check that the SDK reports an unknown result without resubmitting. Verify recovery in the wallet without Launchpad records.

Record unsupported LEZ or wallet behavior as a blocker. Development-mode execution does not measure proof time or establish production readiness. See [verification boundaries](../adr/0022-verification-boundaries.md).
