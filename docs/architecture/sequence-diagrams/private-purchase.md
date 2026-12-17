# Private purchase

This diagram shows the [planned private route](../private-participation.md). The [local bonding-curve check](../local-node-checks.md#private-bonding-curve-buy-check) uses a temporary public trader and returns both assets in the buy transaction. It does not verify this flow.

```mermaid
sequenceDiagram
    actor Buyer
    participant CLI
    participant SDK
    participant Wallet as Local wallet
    participant LEZ

    Buyer->>CLI: Choose a private buy and limits
    CLI->>SDK: Prepare the buy
    SDK->>Wallet: Request approved access to private Token holdings
    opt Allowlisted buy
        Wallet-->>SDK: Select an approved public account for authorization only
    end
    SDK-->>CLI: Show quote, limits, fees and public effects
    SDK->>SDK: Save the attempt locally before submission
    SDK-->>CLI: Show local trade ID
    SDK->>Wallet: Request signing and submission
    Wallet->>Buyer: Request approval for the buy and one collection attempt
    Buyer->>Wallet: Approve for this session
    Wallet->>LEZ: Pay the public pool directly from a private Token holding
    LEZ->>LEZ: Check admission and limits, execute buy and create deferred messages atomically
    LEZ-->>Wallet: Trade outcome
    Wallet-->>SDK: Report outcome
    alt Confirmed
        SDK-->>CLI: Report committed buy and pending collection
        opt Wallet supports collection under the same approval
            CLI->>SDK: Attempt collection once
            SDK->>SDK: Save the collection attempt locally
            SDK->>Wallet: Request signing and submission of the claim
            Wallet->>LEZ: Collect this trade's output and any change together
            LEZ-->>Wallet: Collection outcome
            Wallet-->>SDK: Report outcome and sync private holdings
            SDK-->>CLI: Show collection status
        end
    else Rejected
        SDK-->>CLI: Show rejection and actual fees
    else Unknown
        SDK->>Wallet: Reconcile the original buy before any replacement
    end
```

The [approved public account](../allowlist-proof.md) only authorizes the buy. It never holds the trade assets. The wallet handles fees for both transactions. Do not switch to a public trade automatically.

Collection has no expiry. After an interruption, use `claim <trade-id>` with the participant's local record. Resolve any unknown claim outcome before retrying. Never repeat the buy to recover its output. See the [acceptance scenarios](../private-participation.md#acceptance-scenarios).
