# System overview

Public setup, trading, controls, fee collection, settlement and graduation use the selected LEZ actor interface. Local checks do not establish live readiness. The QML apps and shared core are package placeholders; wallet, indexed reads and private routes remain incomplete. See [evidence limits](workspace-guide.md#execution-and-evidence-limits).

## Public testnet program instances

The [public deploy script](public-testnet-deploy.md#deployment-stages) installs six programs in two stages. Each box in the two deploy groups is one instance. Arrows point from the caller to the program it calls.

```mermaid
flowchart TB
    subgraph Launchpad[Deploy second: Launchpad]
        Factory["Factory<br/>Creates sales and allocates supply<br/>Coordinates controls and settlement"]
        Curve["Curve<br/>Runs bonding-curve pools<br/>Stores namespace settings"]
        LBP["LBP<br/>Runs fixed-price and weighted pools"]
    end

    subgraph Dependencies[Deploy first: dependencies]
        Role["Role Authority: Launchpad compatibility guest<br/>Checks admin and creator roles<br/>Manages role handover"]
        ATA["ATA: third party, vendored<br/>Derives holdings by owner and asset<br/>Checks approval to spend"]
        Token["Token: third party, patched<br/>Records supply and balances<br/>Applies token transfers"]
    end

    Clock["LEZ Clock: third party<br/>Supplies time and block ID<br/>Already on the network"]
    Distribution["Distribution Adapter: optional<br/>Splits graduation assets by percentage<br/>Deploy separately"]

    Factory -->|Set up, fund and control| Curve
    Factory -->|Set up, fund and control| LBP
    LBP -->|Read namespace settings| Curve
    Factory -->|Create and check creator roles| Role
    Curve -->|Create and check admin roles| Role
    Factory -->|Fund sale| Token
    Launchpad -->|Create holdings or spend| ATA
    ATA -->|Forward holding operations| Token
    Launchpad -->|Read time or block ID| Clock
    Factory -.->|Call the saved graduation hook| Distribution
    Distribution -->|Pay recipients| ATA
```

Curve and LBP each price trades and keep custody for their own pools. Factory, Curve and LBP read balances from Token and use ATA to authorize spending. The [vendored Token copy](../../third-party/lez-programs/README.md) has a patch for the separate `create-token` transaction. Role Authority uses the [third-party Admin Authority library](../../third-party/lez-authority/README.md), which has no separate deployment.

Namespace settings, fee treasuries and the emergency authority are state or accounts, with no separate program to install. The LEZ Program Loader is already on the network and installs the six programs. Weighted pricing uses the [LEZ Clock](workspace-guide.md#weighted-pricing-clock); its math is unaudited. The optional Distribution Adapter does not create DEX liquidity.

The CLI uses the Launchpad client to call LEZ. The planned admin app is for namespace administration. The planned configured-sales app is for creators and participants. Planned QML reads go through the shared-core backend module API. Wallet and indexer integration remain pending. Indexed data can lag; programs enforce current state.

## Flows and contracts

- [Creation and private-purchase flows](sequence-diagrams/README.md)
- [Shared launch setup and policies](../adr/0031-shared-launch-factory.md)
- [Namespace and role authority](../adr/0006-namespaces-and-authority.md)
- [Settlement and graduation](../adr/0020-settlement-and-graduation.md)
- [Package responsibilities](repository-layout.md)
- [Private participation and recovery](private-participation.md)
