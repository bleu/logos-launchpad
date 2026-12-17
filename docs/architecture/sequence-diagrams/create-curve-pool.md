# Create a curve pool

This diagram shows the planned deposit flow in one creator-signed transaction for a fresh public curve sale. The configured-sales app and LP-0021 wallet integration remain planned. See the [workspace guide](../workspace-guide.md#execution-and-evidence-limits) for execution evidence.

The namespace must exist. The creator supplies typed sale terms, including `D`, `R`, the separate creator allocation and supported policies. [ADR 0031](../../adr/0031-shared-launch-factory.md) owns shared setup; [ADR 0008](../../adr/0008-curve-allocation-and-close.md) owns curve allocation rules.

```mermaid
sequenceDiagram
    actor Creator
    participant Factory as Shared launch factory
    participant Namespace as Namespace state
    participant Tokens as Token custody
    participant Pool as Curve pool

    Creator->>Factory: Create sale with token definition ID and immutable terms
    Factory->>Namespace: Validate binding and settings
    Factory->>Tokens: Read supply and mint authority, then collect creator deposit
    Factory->>Factory: Initialize creator role
    Factory->>Tokens: Split D into factory custody and creator allocation into escrow
    Note over Factory,Tokens: R remains in reserve escrow
    Factory->>Pool: Prepare unfunded pool with saved policies
    Factory->>Tokens: Transfer D to pool vault
    Factory->>Pool: Activate after custody checks
```

Success leaves a funded pool. Failure rolls back sale state, token changes and sale events. Namespace administration does not grant creator rights, and the administrator does not approve creation.

The pool accepts setup only from the pinned factory. The factory retains control of the pool and its reserves. Saved graduation terms govern post-close payouts. See [settlement and graduation](../../adr/0020-settlement-and-graduation.md) and [ending rules](../../adr/0025-sale-closing.md).
