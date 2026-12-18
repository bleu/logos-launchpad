# ADR 0034: LEZ v0.4 migration and local compatibility support

Status: Accepted; the application and compatibility workspace use LEZ v0.4.1.

## Decision

Target the official LEZ v0.4.1 release. Keep one supported platform. When we selected this release, there was no deployed state to migrate. Testnet state is disposable. Breaking account and interface changes are permitted.

Keep platform adaptation separate from pricing and engine-specific lifecycle rules. Change handlers, source IDLs, generated artifacts, SDK callers and CLI behavior together. Root handlers use `handle(&ReceiveInput) -> Result<Response, Error>` and typed Borsh messages.

Use the vendored upstream fungible [Token and ATA programs](../../third-party/lez-programs/README.md). Pin their program accounts separately from their image IDs. To spend, authorize the owner's ATA actor. Read the balance at the canonical holding under Token. Require each public credit destination in the transaction so that settlement cannot defer a credit. Keep the launch token URI in the factory sale record.

The current factory creates the launch token during setup. [ADR 0031](0031-shared-launch-factory.md#launch-token-and-creator-deposit) replaces this step with a creator deposit. The vendored Token has a narrow grant reply so the factory can authorize both the definition and the empty initial holding. Keep temporary Role Authority in `packages/lez-compat/`. Use direct actor interfaces and narrow helpers.

Follow [ADR 0006](0006-namespaces-and-authority.md) for role creation and two-step handover. Rebuild the application and Role Authority guests together and update clients when the message layouts change.

Authenticate callback program and account addresses before accepting token or role proofs. Do not claim upstream wire equivalence.

Use supported upstream wallet, network-fee, clock and event primitives where available. Do not build a replacement wallet/provider or separate network-fee mechanism. Repository-owned build, interface-generation and verification tools can remain after runtime support is replaced.

Use the upstream generic wallet with its RPC client type. Setup and weighted pricing use upstream timestamp reads under [ADR 0026](0026-lbp-clock-and-poke.md). Rebuild application and compatibility guests together when the platform pin changes.

Use ordinary host tests by default and optional node-free guest execution without a running node or local network. Keep heavy execution checks explicit and report gaps. Host tests and generated messages do not prove cross-program execution or rollback. [ADR 0022](0022-verification-boundaries.md) defines readiness requirements.

## Reason and limits

The stable release gives the application one target. Remove the vendored copy when upstream provides Token and ATA for the Launchpad LEZ pin and the local checks pass, including token creation and sale funding. See the [workspace guide](../architecture/workspace-guide.md) for the tools and current execution evidence.

Private purchase and authority helpers return explicit unsupported errors. Package loading, service integration, wallet workflows and real proofs remain unverified. Local execution does not prove deployment or production readiness.
