use common::{HashType, block::TransactionReceipt};
use lee::AccountId;

use super::launchpad_transport::{FixtureTransport, write_wallet};
use crate::{AccountLocation, ProgramHandle, WriteTransport, create_token, token_definition_id};

#[tokio::test]
async fn create_token_submits_once_and_returns_the_definition_without_a_sale() {
    let factory = ProgramHandle {
        account_id: AccountId::new([7; 32]),
        image: programs::clock(),
    };
    let mut transport = FixtureTransport::default();
    transport.deploy(factory.account_id, factory.image_id());
    let hash = HashType([33; 32]);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, signer) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let salt = [3; 32];
    let receipt = create_token(
        &wallet,
        &factory,
        AccountLocation::Public(signer),
        salt,
        "BLUE".into(),
        12_000,
    )
    .await
    .unwrap();
    assert_eq!(transport.sent_count(), 1);
    assert_eq!(receipt.transaction_hash, hash);
    assert_eq!(
        receipt.token_definition_id,
        factory_core::compute_definition_pda(signer, factory.account_id, salt)
    );
    assert_eq!(
        receipt.token_definition_id,
        token_definition_id(factory.account_id, signer, salt)
    );
}
