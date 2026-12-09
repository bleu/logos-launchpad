# Allowlist proof design

Status: [ADR 0021](../adr/0021-modes-and-open-limits.md) defines public-account batch enrollment. Public buy admission and the SDK and CLI membership input support all three engines. Wallet Provider integration, full private execution and native private proving remain unverified.

## What goes on the list?

The creator approves public trading account addresses. Participants keep their keys. Private funding and return account IDs do not go to the creator.

This applies to bonding-curve, fixed-price and weighted buys. The approved public account is the account that trades. There is no separate approval-only or private checking account. This replaces the earlier proposal to approve private accounts directly.

The full list is not published. The public address used for a purchase is visible, as are the trade amounts and timing. Its membership path is public too. The creator locks the list commitment in the creation transaction. It cannot change after creation.

## Example: Alex prepares three accounts

Before the creator locks the list:

1. Alex's wallet creates public accounts A, B and C locally, without first funding or using them on-chain.
2. Alex gives the creator only those three public addresses.
3. The creator adds all three to the fixed list and delivers their membership data through a protected channel.
4. Alex keeps the membership files in private storage. Alex uses the file for the address selected in the wallet.

For each public address, run `wallet account new public --label member-a` and `wallet account id --account-id member-a` with a distinct label. After membership delivery, Alex needs no per-purchase approval from the creator.

Use `launchpad build-allowlist` with the sale identity and a JSON array of approved addresses. Pass its output to `create-sale --allowlist-bundle` and reuse it on retries. Keep the roster and bundle private. Send each member only their own proof.

## Participant membership file

A file contains one proof for one public trading address. The CLI reads the file and passes its data to the SDK. Neither tool generates, exports or delivers participant files.

| JSON field | Value |
| --- | --- |
| `version` | Integer `1` for this file format |
| `namespace` | Sale namespace as a base58 account ID |
| `pool` | Canonical pool ID as a base58 account ID |
| `address` | Approved public trading address as a base58 account ID |
| `path` | Object with `index` (unsigned 32-bit integer), `salt` (32 bytes) and `siblings` (17 hashes of 32 bytes each). Use JSON arrays of integers from 0 to 255 for bytes. |

Pass the file to `buy --membership-file <PATH>` or put its `TradeMembership` in the `TradeParticipant` passed to SDK `TradeClient::prepare`. The SDK checks the file against the selected sale, its saved policy and root, and the selected trader. The wallet must still sign for that trader. `price` needs no proof, and `sell` takes no file.

## How membership works

The method uses a SHA-256 Merkle tree: hashes combine approved addresses into one saved root. Each address has its own random salt and a randomly selected position. The creator delivers the salt, position and 17 sibling hashes needed to check that address against the root. The participant can reuse this path on later buys. No new eligibility zero-knowledge proof is needed per buy.

The fixed tree holds up to 131,072 addresses. Its context includes a version, the actual namespace and a sale-policy ID equal to the canonical pool `AccountId` bytes. The pool address does not depend on the root, so it can be computed before the tree is built. The pool must use its stored context/root and the actual public trader, rather than trust identity or policy values claimed in the proof. Native authorization must still bind each purchase.

## Membership format

Accounts, salts and hashes are raw 32-byte values. Reject duplicate accounts during enrollment. Choose each salt with a cryptographically secure random source and select positions randomly across the full tree.

| Value | Encoding |
| --- | --- |
| Context | Version `1:u8`, namespace `[u8; 32]`, canonical pool ID `[u8; 32]`; 65 bytes |
| Allowlist policy payload | Context followed by root `[u8; 32]`; 97 bytes |
| Membership path | Index `u32` little-endian, salt `[u8; 32]`, exactly 17 sibling hashes; 580 bytes |

Hash concatenated raw bytes with SHA-256. Each domain tag below ends with one zero byte.

```text
leaf = SHA256("LP/allowlist/leaf/v1\0" || context || account || salt)
padding = SHA256("LP/allowlist/pad/v1\0" || context || index:u32 little-endian)
node = SHA256("LP/allowlist/node/v1\0" || context || left || right)
```

Start at the leaf. At each level, the low bit of the current index selects whether the current hash is the left child (`0`) or right child (`1`), then shift the index right. Reject unsupported versions, indices at or above 131,072 and malformed encodings. Production messages use fixed-size fields; Borsh enum and optional-path tags add message bytes. The [maintained verifier](../../crates/eligibility-policy/src/lib.rs) and [independent vector](../../crates/eligibility-policy/tests/fixtures/merkle-vector.json) define and check these rules.

## Earlier measurements

The [SHA-256 and Poseidon comparison](https://github.com/bleu/logos-launchpad/blob/767360b88a410a67afd1be9ddceffa3b6529d4b1/docs/research/lbp-eligibility-proof.md#L68-L84) used a depth-17 tree with 100,000 approved addresses. It measured tree construction and complete membership-check executions in the earlier RISC Zero guest. The guest cycle counts include the full membership check rather than individual hash calls.

The [standalone verifier benchmark](https://github.com/bleu/logos-launchpad/blob/b17de27db81bf2f0acbae891580c8d230c9f56db/packages/eligibility-proof-lite/README.md#measured-results) measured local verification cost for the selected SHA-256 public verifier. Neither benchmark measures current pool buys, native private proofs or live latency.

## Purchase authorization

The pool checks membership and control of the actual public trader, even when a caller bypasses the app or factory. Membership data alone is insufficient. Spending from funding accounts also requires valid authority.

An approved address can make repeated or independent concurrent buys when current native and sale state permit. There is no allowlist spending cap, purchase counter or consumed allowance. A new address from the same wallet is not automatically approved. List capacity counts addresses, not people.

The [private transaction contract](private-participation.md#transaction-contract) owns funding, complete returns, wallet address selection and unresolved-attempt rules. See the [private-purchase flow](sequence-diagrams/private-purchase.md) for the planned sequence.

## Privacy limits

The creator knows that A, B and C were submitted together and can link their purchases. This is accepted for now. Reusing one address also links its purchases publicly. Different addresses do not prevent links from timing, amounts or other information.

The creator does not need Alex's private account IDs or keys. Private funding and return data must stay protected during proving and execution, outside app logs and public records. Proof creation stays local, without a remote prover or remote key custody. This privacy still needs verification on LEZ.

Public paths reveal the used address's salt, position and sibling hashes. These can reveal structure or help compare purchases. They do not guarantee that roster size or all list metadata stays hidden. Protect unused addresses with independent random salts and keep the full roster and enrollment bundles confidential. A revealed salt does not hide the already-public used address.

Account approval does not prove that each account belongs to a different person. Sharing full account keys can transfer control.

## Public execution evidence

Public pools store immutable policy and check admission for all three engines. [Workspace evidence](workspace-guide.md#execution-and-evidence-limits) covers actual-trader authority, replay rejection and complete public buys. Weighted public buys use the pinned upstream clock, which normal builds use. This evidence does not establish native private proving or deployment readiness.

## Remaining private work

Wallet Provider integration, protected membership delivery and recovery, native private holdings, complete private returns and full-route proof time/cost remain unverified. Their requirements and final-review gate are in [private participation](private-participation.md#evidence-still-required). Public-funded buys do not need the old private eligibility guest. No reduction in native privacy proof time is claimed.
