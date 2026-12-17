# Private participation and recovery

This is the planned [private route](../adr/0018-private-participation.md). The [local bonding-curve check](local-node-checks.md#private-bonding-curve-buy-check) covers an earlier design. It does not establish support for this route.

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

For example, if the maximum is 10 and the gross cost is 9, return 1 to the private input holding. Do not deduct the protocol fee twice. Reject a cost above 10. Payment, pool updates and native LEZ deferred messages must all commit or all roll back. Pending amounts are no longer available for trading, fee collection, settlement or graduation.

## Collection

Only the participant can collect. With the current wallet, a trade and its output claim take two transactions after holding setup. If an exact-output trade has change, claim it in a third transaction. Skip the change claim when the trade spends the full maximum. See [ADR 0018](../adr/0018-private-participation.md) for the wallet limit.

Confirm each claim before starting the next. Stop on failure or an unknown outcome. If the output claim succeeds and the change claim fails, only the change remains due. Keep separate trades independent, even when several are pending for the same wallet. LEZ tracks the deferred messages. There is no Launchpad claim registry.

Collection does not trade again. It does not check price, slippage, admission or the sale's current trading state. A pause, freeze, close, settlement or graduation must not prevent collection. There is no expiry. The participant cannot spend the output until collection succeeds.

## Allowlist policy

For an [allowlisted buy](allowlist-proof.md), prove membership and control of an approved public account for this purchase. A membership path alone is insufficient. Do not send funds through that account. Sells do not require membership.

Prefer an unused approved account per attempt. Keep the account reserved while the outcome is unknown. Warn before intentional reuse and never switch accounts silently. Reuse still requires fresh authorization. Do not introduce an allowance, a one-buy restriction or a private checking account.

## Approval and fees

Before approval, show the quote, limits, destinations, protocol fee, public effects and the cost or uncertainty of each network fee, including setup if needed. Explain that collection is separate. Each transaction requires funds only for its own fee. Use the LEZ wallet's fee controls, pay privately and return unused fee reserves privately. Warn if funds may be insufficient for collection. A rejected transaction can still cost a fee.

One approval covers any required setup, the trade and one automatic attempt per claim in the same CLI session, subject to wallet authorization. If the wallet cannot authorize collection on those terms, leave it pending. Do not store approval for later use. A changed trade needs fresh approval. The [wallet integration](../adr/0029-wallet-integration.md) must enforce these boundaries.

## Persisted progress and recovery

Print a local trade ID before submission. Keep a participant-local record with separate attempts for setup, trade, output and change. Save each attempt's identity, state and provider recovery reference before any call that can broadcast. Add the transaction ID when known. Match replies to the original attempt. Keep only the references needed for recovery. The record cannot authorize spending.

| Result | Action |
| --- | --- |
| Submission may have started | Reconcile the original attempt before sending anything else. A timeout, missing hash, RPC acknowledgement or closed app does not establish the outcome. |
| Trade rejected | Refresh wallet and sale state before building a replacement. Obtain new approval. |
| Trade confirmed | Record the purchase before attempting collection. Never repeat it to fix collection or wallet sync. |
| Collection interrupted, rejected or unfunded | Do not retry automatically. For a confirmed buy, exit with code `0`, show `buy: confirmed` and `collection: pending`, and print `claim <trade-id>`. Disclose any unresolved submission. |
| Participant runs `claim <trade-id>` | Reconcile the original trade and each prior claim. After a confirmed trade, obtain fresh approval for only the outstanding claims. Never resubmit an unresolved transaction. |
| Individual claim confirmed | Sync private balances. Report delayed sync separately. Never repeat this claim. |

Starting the CLI does not submit a transaction. Each command covers one trade. There is no claim list. A missing local record is not permission to repeat a trade.

## Privacy and responsibilities

The SDK owns transaction construction and recovery. CLI and QML clients display progress and use SDK rules. The wallet controls keys, signing, private state and address rotation. Keep witnesses and proofs inside a protected participant-local proving boundary. Do not use remote proving or key custody.

Omit trader identity from private trade events. Preserve public trader identity on public trades and sale accounting on both routes. Check public messages, Token events, logs and indexer output for permanent private IDs. Do not put private IDs, balances, keys, membership secrets or proof inputs in the SDK journal or telemetry. Amounts, timing and pool changes remain visible. The creator can link approved addresses. Blinding and address rotation do not guarantee unlinkability.

## Acceptance scenarios

- Move the price in both directions after preparation. Check the execution amounts and reject trades outside the approved bounds. Check exact-output change and an exact spend with no change.
- Reject unauthorized payment, incorrect vault credit, changed destinations and mismatched allowlist authorization. Check replay protection and public trading separately.
- Force a late trade failure. Check that payment, pool state and deferred messages roll back together. Check network fees separately.
- Interrupt collection after the output claim. Recover only the change after graduation. Reject duplicate collection. Keep another pending trade intact.
- Test missing output holdings, private fee payment and refunds, insufficient collection funds, lost replies and interrupted wallet sync. Check that the CLI never repeats a confirmed buy or automatically retries collection.

Record unsupported LEZ or wallet behavior as a blocker. Development-mode execution does not measure proof time or establish production readiness. See [verification boundaries](../adr/0022-verification-boundaries.md).
