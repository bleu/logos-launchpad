# ADR 0006: Namespace isolation and AccountId administration

Status: Accepted; actor compatibility and execution limits remain.

## Decision

Use permissionless namespaces with stable identities. Bind each sale to its creation namespace. Keep namespace-scoped derivation and isolated ATA custody. Namespace state is logical configuration; this decision does not select a registry, shared physical schema or cross-factory account owner.

Use separate role actors from `lez-compat-core::authority` for each namespace administrator and each sale creator. Each role actor uses the [vendored Admin Authority slot](../../third-party/lez-authority/README.md). Launchpad keeps its own role addresses and callbacks. Do not use a global administrator PDA. Namespace administration grants no creator rights. The factory controls each curve pool and its reserves. There is no transferable pool owner role.

Initialize each role with its creation signer. The signer must consent in the creation transaction. Leave no public claim window. Keep authority data behind its API; do not decode private role bytes or store a second administrator field. Readonly namespace data exposes a format version, not role bytes.

Use the [original LEZ two-step handover](https://github.com/mmlado/lez-authority/blob/07194421bc8d1c09ac641275878808a57245bb9d/lez-admin-authority/README.md#two-step-handover) for the namespace administrator and every sale creator. The current holder nominates an address and keeps all rights until the nominee accepts. The holder can replace the nomination or cancel it with the zero address. A signing-key nominee signs its own acceptance. A program-derived address (PDA) accepts through its deriving program, with a runtime seed grant. Handover does not change the role address.

A creator handover transfers all remaining creator rights, including [early close](0025-sale-closing.md#creator-early-close) if the sale permits it, allocation claims and manual settlement. Transfer does not change the sale terms or custody. The creator cannot withdraw pool reserves directly. The curve creator role cannot renounce because lifecycle operations such as settlement need an authorized caller.

Namespace administrator transfer preserves the fee rate and treasury. Renunciation is terminal and has no fee, active-pool or freeze guard. Transfer and renunciation preserve the separate emergency role.

Fee-rate and treasury updates are separate explicit operations. Each preserves the other setting and administrator. Neither transfers administration. See the [roles in the product brief](../product/prd.md#users-and-interfaces).

## Reason and limits

Separate roles prevent namespace administration from granting sale custody rights. The library manages each slot. LEZ grants and exact sender checks in the Launchpad handler decide who can use it. See the [execution evidence](../architecture/workspace-guide.md#execution-and-evidence-limits). No deployed state needs migration or backward compatibility.

## Sources

- [Reviewed `spel-admin-authority` implementation](https://github.com/mmlado/spel-admin-authority/tree/479adf86f85b664073f359cfd2fd0087489f63a0)
- [Embedded account support](https://github.com/mmlado/spel-admin-authority/blob/479adf86f85b664073f359cfd2fd0087489f63a0/docs/adr/0007-embedded-account-support.md)
- [Official administration documentation](https://docs.logos.co/lez/extensions/admin-authority)
- [SPEL extension pull request](https://github.com/logos-co/spel/pull/257)
