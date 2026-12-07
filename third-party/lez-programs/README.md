# Upstream Token and ATA

This temporary copy comes from [`logos-blockchain/lez-programs` PR #494](https://github.com/logos-blockchain/lez-programs/pull/494) at [commit `6a8d81d0e510f8f6ade5fb5cfcd16b73f5746769`](https://github.com/logos-blockchain/lez-programs/tree/6a8d81d0e510f8f6ade5fb5cfcd16b73f5746769). The copy uses a smaller Cargo workspace and pins LEZ `v0.4.1` (`347821138182b9daf09b5a8472ef003d959f51b2`) in place of `v0.4.0-rc6`. See [LICENSE-MIT](LICENSE-MIT).

Token has one added message, `LendInitialHoldingGrant`. It returns the grant for an empty initial holding to the program that controls that PDA. The factory needs this grant to call `NewDefinition` without a second signer. The existing Token messages are unchanged.

ATA keeps the upstream fungible messages and holding addresses. This copy omits the NFT commands and the `nft_core` crate.

Remove this copy when `logos-blockchain/lez-programs` provides Token and ATA for Launchpad's LEZ pin and the upstream builds pass the signed sale checks.
