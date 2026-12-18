# Private purchase

This diagram shows the [planned private route](../private-participation.md). The [local bonding-curve check](../local-node-checks.md#private-bonding-curve-buy-check) tests separate claims with a temporary public trader. It does not verify direct private payment or wallet-only recovery.

```mermaid
sequenceDiagram
    actor Buyer
    participant CLI
    participant SDK
    participant Wallet as LEZ wallet
    participant LEZ

    Buyer->>CLI: Choose a private buy and limits
    CLI->>SDK: Prepare the buy
    SDK->>Wallet: Request approved access to private Token holdings
    opt Allowlisted buy
        Wallet-->>SDK: Select an approved public account for authorization only
    end
    SDK-->>CLI: Show quote, limits, fees and public effects
    opt Missing private output holding
        SDK->>Wallet: Request holding setup
        Buyer->>Wallet: Approve setup
        Wallet->>LEZ: Initialize the holding
        LEZ-->>Wallet: Confirm setup
        Wallet-->>SDK: Report setup status and hash
        SDK-->>CLI: Refresh quote and keep approved limits
    end
    SDK->>Wallet: Request buy submission once
    Buyer->>Wallet: Approve the buy
    Wallet->>LEZ: Pay the public pool from the private holding
    LEZ->>LEZ: Check limits and admission, commit buy and deferred messages together
    LEZ-->>Wallet: Buy result if available
    Wallet-->>SDK: Status and hash if known
    SDK-->>CLI: Report status and hash if known
    opt Unknown outcome
        Buyer->>Wallet: Check private history
        Wallet->>LEZ: Check the original buy without resubmitting
        LEZ-->>Wallet: Buy status
    end
    opt Confirmed buy only
        Wallet-->>Buyer: Show pending Token messages
        Buyer->>Wallet: Collect output
        Wallet->>LEZ: Claim output
        LEZ-->>Wallet: Claim status
        opt Output confirmed and change due
            Buyer->>Wallet: Collect change
            Wallet->>LEZ: Claim change
            LEZ-->>Wallet: Claim status
        end
    end
```

The [approved public account](../allowlist-proof.md) only authorizes the buy. It never holds the trade assets. The wallet handles fees for each transaction. Do not switch to a public trade automatically.

Collection has no expiry. After an interruption, check the original transaction in the wallet before collecting outstanding messages. Never repeat the buy to recover its output. See the [acceptance scenarios](../private-participation.md#acceptance-scenarios).
