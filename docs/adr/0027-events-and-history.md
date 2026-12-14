# ADR 0027: Events and history

Status: Accepted internally; program emission implemented; Testnet event read verified in Basecamp; local event delivery verified for one private-funded buy; failed-event retention: To be reviewed by Logos team.

## Decision

Publish versioned public program events for successful sale changes. `SaleEventV1` identifies namespace, pricing engine and pool or launch. Source declarations define payloads and selectors in generated IDLs. See [program event rules](0031-shared-launch-factory.md#program-events).

Use existing `lez-indexer-module` and block-explorer tooling; do not build a separate indexer. QML requests indexed listings, history and monitoring through a backend module read API, not direct indexer HTTP calls. The derived analytics view is excluded; history and monitoring remain in scope.

Do not add persistent private participant IDs to events. Pool state and trade effects remain public. Failed or reverted transactions commit no sale events. Discarding pre-failure events departs from LP-0012 retention and has status `To be reviewed by Logos team`.

## Reason and limits

Common schemas support shared consumers without merging sale state. Review payload compatibility and privacy; decoders must handle schema changes. Indexed state can lag and never authorizes a trade or replaces current-state checks.

A local stock LEZ v0.4.1 indexer returned one public bonding-curve trade event from Testnet 0.4, block `12535`. The event matched its transaction. The decoded namespace, sale type and pool matched the original setup and buy. The installed configured-sales app in Basecamp 0.3.2 displayed the trade through the shared core. It reported a connection error when the indexer endpoint was unavailable.

A separate stock LEZ v0.4.1 indexer matched the public sale event and successful receipt for a local private-funded bonding-curve buy. The event matched the namespace, pool and amounts: 107 collateral units in and 100 launch-token units out. The test wallet verified the private returns separately. See the [local check](../architecture/local-node-checks.md#check-the-public-sale-event).

A private-funded Testnet buy, ingestion by a hosted indexer and complete history remain unverified.

Local development execution is not a production proof. Do not claim full LP-0012 compliance. See [execution evidence](../architecture/workspace-guide.md#execution-and-evidence-limits).

## Sources

- [Curve proposal](https://github.com/logos-co/rfp/issues/118)
- [Fixed-price and weighted sale proposal](https://github.com/logos-co/rfp/issues/119)
