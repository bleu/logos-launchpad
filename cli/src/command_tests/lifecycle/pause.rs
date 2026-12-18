use common::{HashType, block::TransactionReceipt, transaction::LeeTransaction};
use lee::{AccountId, Authority, SignedTransaction as _};
use lee_core::account::Actor;
use wallet::WalletSequencerClient;

use super::{
    FixtureTransport, curve_sale, fee_collection_fixture, funded_lbp_sale, id, launchpad_transport,
    run_sale_command, save_emergency_config, test_wallet,
};
use crate::command_tests::lbp_sale::funded_pool;

#[tokio::test]
async fn pause_sale_uses_the_saved_curve_sale() {
    assert_curve_pause("pause-sale", true).await;
}

#[tokio::test]
async fn resume_sale_uses_the_saved_curve_sale() {
    assert_curve_pause("resume-sale", false).await;
}

async fn assert_curve_pause(command: &str, paused: bool) {
    let (mut node, [address, _]) = fee_collection_fixture();
    assert_sale_pause(
        &mut node,
        Actor::new(address, curve_sale().factory_program_id),
        curve_sale().curve_program_id,
        command,
        paused,
    )
    .await;
}

#[tokio::test]
async fn pause_sale_uses_the_saved_fixed_price_and_weighted_sales() {
    for weighted in [false, true] {
        let (mut node, factory, launch) = funded_lbp_sale(weighted);
        assert_sale_pause(
            &mut node,
            factory,
            launch.namespace_program_id,
            "pause-sale",
            true,
        )
        .await;
    }
}

#[tokio::test]
async fn resume_sale_uses_the_saved_fixed_price_and_weighted_sales() {
    for weighted in [false, true] {
        let (mut node, factory, launch) = funded_lbp_sale(weighted);
        assert_sale_pause(
            &mut node,
            factory,
            launch.namespace_program_id,
            "resume-sale",
            false,
        )
        .await;
    }
}

#[tokio::test]
async fn creator_key_alone_cannot_pause_or_resume_a_sale() {
    for command in ["pause-sale", "resume-sale"] {
        let (node, factory, launch) = funded_lbp_sale(false);
        let (_home, path, wallet, creator) = test_wallet(&node);
        let role = Actor::new(
            launch.creator_role_id,
            curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
        );
        node.save_live(
            role,
            launchpad_transport::creator_role_state(role, factory, creator),
        );
        save_emergency_config(
            &node,
            launch.namespace,
            launch.namespace_program_id,
            id(6),
            false,
        );
        let (code, result) = run_sale_command(
            wallet,
            factory,
            launch.namespace,
            command,
            &path,
            &[],
            &mut Vec::new(),
        )
        .await;
        assert_eq!(code, 1, "{result}");
        assert_eq!(
            result["error"]["category"],
            "public_signing_key_unavailable"
        );
        assert_eq!(node.sent_count(), 0);
    }
}

#[tokio::test]
async fn pause_sale_rejects_a_pool_that_is_not_funded() {
    let (node, factory, launch) = funded_lbp_sale(false);
    let mut pool = funded_pool(factory, &launch);
    pool.funded = false;
    node.save_live(
        Actor::new(launch.pool_id, launch.lbp_program_id),
        borsh::to_vec(&pool).unwrap(),
    );
    let (_home, path, wallet, _) = test_wallet(&node);
    let (code, result) = run_sale_command(
        wallet,
        factory,
        launch.namespace,
        "pause-sale",
        &path,
        &[],
        &mut Vec::new(),
    )
    .await;
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["error"]["category"], "pool_funding_pending");
    assert_eq!(node.sent_count(), 0);
}

async fn assert_sale_pause(
    node: &mut FixtureTransport,
    factory: Actor,
    namespace_program: AccountId,
    command: &str,
    paused: bool,
) {
    let hash = HashType([32; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (_home, path, wallet, signer) = test_wallet(node);
    save_emergency_config(
        node,
        curve_sale().namespace,
        namespace_program,
        signer,
        false,
    );
    let (code, result) = run_sale_command(
        wallet,
        factory,
        curve_sale().namespace,
        command,
        &path,
        &[],
        &mut Vec::new(),
    )
    .await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    let Some((LeeTransaction::Public(tx), _)) = node.get_transaction(hash).await.unwrap() else {
        panic!("expected a public sale control transaction");
    };
    assert_eq!(tx.check_stateless().unwrap(), [signer]);
    assert_eq!(
        tx.message()
            .public_context
            .actors
            .get(&Actor::new(signer, namespace_program)),
        Some(&Authority::Signer)
    );
    let root = &tx.message().execution.root;
    assert_eq!(root.to, factory);
    assert_eq!(
        borsh::from_slice::<factory_core::Message>(&root.message).unwrap(),
        factory_core::Message::SetPaused {
            emergency_authority: signer,
            paused
        }
    );
}
