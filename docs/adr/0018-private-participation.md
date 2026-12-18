# ADR 0018: Direct private payment and deferred collection

Status: Accepted internally. The change to the proposed public intermediary needs external approval. LEZ and wallet support remain unverified.

## Decision

Use direct private Token payments to public pools for exact-input and exact-output buys and both permitted sell forms in all three sale types. Keep public trading available. Never switch a private request to public trading automatically.

The pool checks the participant's limits at execution. Payment, pool changes and native LEZ deferred messages commit together. Only the participant can collect. Collect the output first and any change in a separate transaction. Collection has no deadline and does not depend on the sale remaining open. Do not add a Launchpad claim registry.

## Reason and limits

A participant expects 100 tokens and accepts at least 95. Another buy changes the output to 98 while the wallet prepares the proof. A proof for immediate delivery of 100 can fail even though 98 meets the limit. Retrying with a new proof exposes the participant to the same problem again.

Deferring output alone does not fix exact-output buys. The debit can also change. Pay the approved maximum up front and defer the difference between that maximum and the actual cost. This fixes the private debit before proving without fixing the execution price.

Direct payment removes the need to fund and empty a temporary public account. An [allowlisted buy](0021-modes-and-open-limits.md) still needs purchase-bound authorization from an approved public account. The account does not hold the participant's funds.

The [LEZ v0.4.1 wallet](https://github.com/logos-blockchain/logos-execution-zone/blob/347821138182b9daf09b5a8472ef003d959f51b2/lez/wallet/src/lib.rs#L2526-L2534) groups only native credits. Use separate Token claims until the wallet can combine them. A custom receipt would require the pool to keep funds for pending claims. Keep that responsibility with LEZ.

## Recovery and privacy

The LEZ wallet owns private transaction history, manual collection and recovery. It can match pending messages to the participant's private holdings. A second history in Launchpad could disagree with the wallet after a lost reply or a restart. Neither the SDK nor the CLI keeps a private transaction journal or offers a participant claim command. Public transaction recovery and creator allocation claims stay in Launchpad.

The SDK requests submission once through the wallet and reports the status and transaction hash when available. Never repeat a private transaction automatically. The participant checks uncertain outcomes in the wallet and uses it to collect each outstanding message. Each claim can cost a network fee. Tokens cannot be spent until collected. See the [participation contract](../architecture/private-participation.md) for the required checks.

Keep proving and keys local to the participant. Amounts and timing remain visible. Removing the public intermediary does not guarantee unlinkability or shorter proving times. The [existing local check](../architecture/local-node-checks.md#private-bonding-curve-buy-check) uses a temporary public trader in development mode. It tests separate Token claims but does not verify direct private payment or [wallet recovery](0029-wallet-integration.md).

## Sources

- [Private buys when the price changes](https://github.com/bleu/logos-launchpad/issues/104)
- [RFP-015 public intermediary](https://github.com/logos-co/rfp/blob/061df863b1af6c431a67753ea278e1e7950faddc/RFPs/RFP-015-bonding-curve-launchpad.md#L533-L541)
- [Curve proposal](https://github.com/logos-co/rfp/issues/118)
- [Fixed-price and weighted sale proposal](https://github.com/logos-co/rfp/issues/119)
