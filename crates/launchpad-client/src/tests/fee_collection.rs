use std::sync::{Arc, Mutex};

use common::{HashType, block::TransactionReceipt, transaction::LeeTransaction};
use curve_core::token_custody::{
    ATA_PROGRAM_ACCOUNT_ID, ata_actor, holding_address, holding_seed, token_actor,
};
use lee::{
    AccountId, PublicAccountEvidence, SignedTransaction as _, V03State,
    authenticate_transaction_at_head,
};
use lee_core::account::Actor;
use wallet::WalletSequencerClient;

use crate::{ClientError, MAX_FEE_COLLECTION_SALES, ProgramHandle, WriteTransport, collect_fees};

use super::{
    fixtures::{
        matching_factory_pool, pool_snapshot, sale, valid_factory_state, valid_lbp_factory_state,
    },
    launchpad_transport::{FixtureTransport, TEST_ZONE, write_wallet},
    lbp_fixture::funded_pool,
};

fn batch_fixture() -> (FixtureTransport, ProgramHandle, [(Actor, Actor); 3]) {
    let sale = sale();
    let mut node = FixtureTransport::default();
    let program = ProgramHandle {
        account_id: sale.factory_program_id,
        image: programs::clock(),
    };
    node.deploy(program.account_id, program.image_id());
    let (_, config) = pool_snapshot();
    node.save(config_actor(), borsh::to_vec(&config).unwrap());

    let mut curve = valid_factory_state(sale);
    curve.creator_fee_bps = 500;
    curve.creator_fee_recipient = AccountId::new([17; 32]);
    let curve_pool = matching_factory_pool(&curve);
    let curve_launch = launch_actor(sale.namespace, program.account_id, curve.launch_salt);
    let curve_pool_actor = Actor::new(curve.pool_id, sale.curve_program_id);
    node.save(curve_launch, borsh::to_vec(&curve).unwrap());
    node.save(curve_pool_actor, borsh::to_vec(&curve_pool).unwrap());

    let mut lbp = |weighted, salt| {
        let mut launch = valid_lbp_factory_state(weighted);
        launch.launch_salt = salt;
        launch.graduation_hook = None;
        launch.creator_fee_bps = 500;
        launch.creator_fee_recipient = AccountId::new(if weighted { [18; 32] } else { [19; 32] });
        let actor = launch_actor(sale.namespace, program.account_id, salt);
        launch.token_definition_id =
            factory_core::compute_definition_pda(sale.namespace, program.account_id, salt);
        launch.creator_role_id =
            factory_core::compute_creator_role_pda(sale.namespace, program.account_id, salt);
        launch.creator_escrow_id =
            factory_core::compute_escrow_pda(sale.namespace, program.account_id, salt);
        launch.pool_id = lbp_core::compute_pool_pda(
            sale.namespace,
            launch.lbp_program_id,
            launch.token_definition_id,
            launch.collateral_definition_id,
            actor.account_id,
        );
        let pool_actor = Actor::new(launch.pool_id, launch.lbp_program_id);
        let mut pool = funded_pool(actor, &launch);
        pool.accrued_fees = 7;
        pool.accrued_creator_fees = 3;
        node.save(actor, borsh::to_vec(&launch).unwrap());
        node.save(pool_actor, borsh::to_vec(&pool).unwrap());
        (actor, pool_actor)
    };
    let fixed = lbp(false, [2; 32]);
    let weighted = lbp(true, [3; 32]);
    (
        node,
        program,
        [(curve_launch, curve_pool_actor), fixed, weighted],
    )
}

fn launch_actor(namespace: AccountId, factory: AccountId, salt: [u8; 32]) -> Actor {
    Actor::new(
        factory_core::compute_factory_pda(namespace, factory, salt),
        factory,
    )
}

fn config_actor() -> Actor {
    let sale = sale();
    Actor::new(
        curve_core::compute_config_pda(sale.namespace, sale.curve_program_id),
        sale.curve_program_id,
    )
}

fn holding(owner: AccountId) -> Actor {
    token_actor(holding_address(owner, sale().collateral_definition))
}

#[tokio::test]
async fn one_public_transaction_collects_a_mixed_list_including_a_zero_fee_sale() {
    let (mut node, program, actors) = batch_fixture();
    let sale = sale();
    let sales = actors.map(|(launch, _)| launch.account_id);
    let hash = HashType([41; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, payer) = write_wallet(home.path(), node.clone(), WriteTransport::new);

    let receipt = collect_fees(
        &wallet,
        &program,
        sale.namespace,
        sale.curve_program_id,
        &sales,
        payer,
    )
    .await
    .unwrap();

    assert_eq!(receipt.sales, sales);
    assert_eq!(receipt.transaction_hash, hash);
    assert_eq!(node.sent_count(), 1);
    let Some((LeeTransaction::Public(tx), _)) = node.get_transaction(hash).await.unwrap() else {
        panic!("missing public transaction");
    };
    assert_eq!(tx.check_stateless().unwrap(), [payer]);
    let head = V03State::new().with_zone(TEST_ZONE);
    authenticate_transaction_at_head(&tx, &head, |_, _| None).unwrap();
    let message = tx.message;
    assert_eq!(message.execution.root.to, actors[0].0);
    assert_eq!(
        borsh::from_slice::<factory_core::Message>(message.execution.root.message.as_ref())
            .unwrap(),
        factory_core::Message::CollectFees {
            namespace: sale.namespace,
            namespace_program: sale.curve_program_id,
            sales: sales.to_vec(),
        },
    );
    assert_eq!(message.fee.unwrap().payer, payer);
    let declared_actors = &message.public_context.actors;
    assert!(declared_actors.contains_key(&config_actor()));
    for (launch, pool) in actors {
        for actor in [
            launch,
            pool,
            ata_actor(pool.account_id),
            holding(pool.account_id),
        ] {
            assert!(declared_actors.contains_key(&actor));
        }
    }
    for recipient in [17, 18, 19].map(|id| AccountId::new([id; 32])) {
        assert!(declared_actors.contains_key(&holding(recipient)));
        assert!(
            message
                .admission_evidence
                .contains(&PublicAccountEvidence::Pda {
                    program: ATA_PROGRAM_ACCOUNT_ID,
                    seed: holding_seed(recipient, sale.collateral_definition),
                })
        );
    }
    let treasury = pool_snapshot().1.treasury;
    assert!(declared_actors.contains_key(&holding(treasury)));
    assert!(
        message
            .admission_evidence
            .contains(&PublicAccountEvidence::Pda {
                program: ATA_PROGRAM_ACCOUNT_ID,
                seed: holding_seed(treasury, sale.collateral_definition),
            })
    );
}

#[tokio::test]
async fn invalid_sale_lists_send_nothing_and_report_the_problem() {
    let node = FixtureTransport::default();
    let program = ProgramHandle {
        account_id: sale().factory_program_id,
        image: programs::clock(),
    };
    let home = tempfile::tempdir().unwrap();
    let (wallet, payer) = write_wallet(home.path(), node.clone(), WriteTransport::new);
    let duplicate = AccountId::new([9; 32]);
    let too_many: Vec<_> = (0..=MAX_FEE_COLLECTION_SALES)
        .map(|id| AccountId::new([id as u8; 32]))
        .collect();
    for input in [&[][..], &[duplicate, duplicate], &too_many] {
        let err = collect_fees(
            &wallet,
            &program,
            sale().namespace,
            sale().curve_program_id,
            input,
            payer,
        )
        .await
        .unwrap_err();
        match input.len() {
            0 => assert!(matches!(err, ClientError::EmptyFeeCollection)),
            2 => {
                assert!(
                    matches!(err, ClientError::DuplicateFeeCollectionSale(id) if id == duplicate)
                );
                assert!(err.to_string().contains(&duplicate.to_string()));
            }
            count => assert!(matches!(
                err,
                ClientError::TooManyFeeCollectionSales { count: actual, max }
                    if actual == count && max == MAX_FEE_COLLECTION_SALES
            )),
        }
    }
    assert_eq!(node.sent_count(), 0);
}

#[tokio::test]
async fn a_single_sale_uses_the_treasury_changed_after_the_wallet_opened() {
    let (mut node, program, actors) = batch_fixture();
    let sales = [actors[2].0.account_id];
    let hash = HashType([42; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, payer) = write_wallet(home.path(), node.clone(), WriteTransport::new);
    let mut config = pool_snapshot().1;
    let previous_treasury = config.treasury;
    config.treasury = AccountId::new([31; 32]);
    node.save_live(config_actor(), borsh::to_vec(&config).unwrap());

    let receipt = collect_fees(
        &wallet,
        &program,
        sale().namespace,
        sale().curve_program_id,
        &sales,
        payer,
    )
    .await
    .unwrap();

    assert_eq!(receipt.sales, sales);
    assert_eq!(receipt.transaction_hash, hash);
    assert_eq!(node.sent_count(), 1);
    let Some((LeeTransaction::Public(tx), _)) = node.get_transaction(hash).await.unwrap() else {
        panic!("missing public transaction");
    };
    let actors = tx.message.public_context.actors;
    assert!(actors.contains_key(&holding(config.treasury)));
    assert!(!actors.contains_key(&holding(previous_treasury)));
}

#[tokio::test]
async fn a_reverted_batch_reports_one_failed_hash_without_retry() {
    let (mut node, program, actors) = batch_fixture();
    let sales = actors.map(|(launch, _)| launch.account_id);
    let hash = HashType([43; 32]);
    node.acknowledge(
        hash,
        Some(TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        }),
    );
    let home = tempfile::tempdir().unwrap();
    let (wallet, payer) = write_wallet(home.path(), node.clone(), WriteTransport::new);

    let error = collect_fees(
        &wallet,
        &program,
        sale().namespace,
        sale().curve_program_id,
        &sales,
        payer,
    )
    .await
    .unwrap_err();

    assert!(matches!(error, ClientError::PublicWriteReverted { hash: actual } if actual == hash));
    assert_eq!(node.sent_count(), 1);
}

#[tokio::test]
async fn a_lost_send_reply_preserves_the_list_and_signed_hash_shown_before_send() {
    let (mut node, program, actors) = batch_fixture();
    let sales = [actors[2].0.account_id, actors[0].0.account_id];
    let preview = Arc::new(Mutex::new(Vec::new()));
    let preview_at_node = Arc::clone(&preview);
    node.accept_and_lose_reply(Some(TransactionReceipt::EXEMPT), move |hash| {
        assert_eq!(*preview_at_node.lock().unwrap(), [(sales, hash)]);
    });
    let home = tempfile::tempdir().unwrap();
    let preview_at_send = Arc::clone(&preview);
    let (wallet, payer) = write_wallet(home.path(), node.clone(), |node| {
        WriteTransport::new(node).with_before_send(move |hash| {
            preview_at_send.lock().unwrap().push((sales, hash));
            Ok(())
        })
    });

    let error = collect_fees(
        &wallet,
        &program,
        sale().namespace,
        sale().curve_program_id,
        &sales,
        payer,
    )
    .await
    .unwrap_err();

    let ClientError::PublicWritePending {
        hash,
        acknowledged: false,
        ..
    } = error
    else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(*preview.lock().unwrap(), [(sales, hash)]);
    assert_eq!(node.sent_count(), 1);
    let Some((LeeTransaction::Public(tx), _)) = node.get_transaction(hash).await.unwrap() else {
        panic!("missing public transaction");
    };
    assert_eq!(tx.message.execution.root.to, actors[2].0);
    assert!(matches!(
        borsh::from_slice::<factory_core::Message>(tx.message.execution.root.message.as_ref()).unwrap(),
        factory_core::Message::CollectFees { sales: submitted, .. } if submitted == sales
    ));
}

#[tokio::test]
async fn a_pool_bound_to_the_wrong_collateral_rejects_the_whole_list() {
    let (node, program, actors) = batch_fixture();
    let (launch, pool_actor) = actors[2];
    let account = node.get_account_view(pool_actor).await.unwrap().unwrap();
    let bytes = account.data.actor_state(pool_actor.program_account_id);
    let mut pool = lbp_core::PoolAccount::decode(bytes.as_ref()).unwrap();
    pool.collateral_definition_id = AccountId::new([32; 32]);
    node.save_live(pool_actor, borsh::to_vec(&pool).unwrap());
    let sales = actors.map(|(launch, _)| launch.account_id);
    let home = tempfile::tempdir().unwrap();
    let (wallet, payer) = write_wallet(home.path(), node.clone(), WriteTransport::new);

    let error = collect_fees(
        &wallet,
        &program,
        sale().namespace,
        sale().curve_program_id,
        &sales,
        payer,
    )
    .await
    .unwrap_err();

    assert!(matches!(
        error,
        ClientError::InvalidFeeCollectionSale { sale, source }
            if sale == launch.account_id && matches!(*source, ClientError::FactorySaleMismatch)
    ));
    assert_eq!(node.sent_count(), 0);
}

#[tokio::test]
async fn a_pool_with_invalid_block_allocation_rejects_the_whole_list() {
    let (mut node, program, actors) = batch_fixture();
    let (launch, pool_actor) = actors[2];
    let account = node.get_account_view(pool_actor).await.unwrap().unwrap();
    let bytes = account.data.actor_state(pool_actor.program_account_id);
    let mut pool = lbp_core::PoolAccount::decode(bytes.as_ref()).unwrap();
    pool.block_allocation.tokens_sold = 1;
    node.save_live(pool_actor, borsh::to_vec(&pool).unwrap());
    node.acknowledge(HashType([45; 32]), Some(TransactionReceipt::EXEMPT));
    let sales = actors.map(|(launch, _)| launch.account_id);
    let home = tempfile::tempdir().unwrap();
    let (wallet, payer) = write_wallet(home.path(), node.clone(), WriteTransport::new);

    let error = collect_fees(
        &wallet,
        &program,
        sale().namespace,
        sale().curve_program_id,
        &sales,
        payer,
    )
    .await
    .unwrap_err();

    assert!(matches!(
        error,
        ClientError::InvalidFeeCollectionSale { sale, source }
            if sale == launch.account_id && matches!(*source, ClientError::FactorySaleMismatch)
    ));
    assert_eq!(node.sent_count(), 0);
}

#[tokio::test]
async fn a_sale_in_another_namespace_rejects_the_whole_list() {
    let (mut node, program, actors) = batch_fixture();
    let other = crate::FactorySale {
        namespace: AccountId::new([91; 32]),
        ..sale()
    };
    let other_launch = launch_actor(other.namespace, program.account_id, other.launch_salt);
    node.save(
        other_launch,
        borsh::to_vec(&valid_factory_state(other)).unwrap(),
    );
    let sales = [actors[0].0.account_id, other_launch.account_id];
    let home = tempfile::tempdir().unwrap();
    let (wallet, payer) = write_wallet(home.path(), node.clone(), WriteTransport::new);

    let error = collect_fees(
        &wallet,
        &program,
        sale().namespace,
        sale().curve_program_id,
        &sales,
        payer,
    )
    .await
    .unwrap_err();

    assert!(matches!(
        error,
        ClientError::InvalidFeeCollectionSale { sale, source }
            if sale == other_launch.account_id
                && matches!(*source, ClientError::FeeCollectionNamespaceMismatch)
    ));
    assert_eq!(node.sent_count(), 0);
}

#[tokio::test]
async fn manual_lbp_withdrawal_admits_the_saved_fee_recipient_without_its_signature() {
    for (salt, recipient) in [(2, 19), (3, 18)] {
        let (mut node, program, _) = batch_fixture();
        let hash = HashType([41; 32]);
        node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
        let home = tempfile::tempdir().unwrap();
        let (wallet, creator) = write_wallet(home.path(), node.clone(), WriteTransport::new);
        crate::withdraw_factory_proceeds(
            &wallet,
            &program,
            sale().namespace,
            [salt; 32],
            creator,
            0,
        )
        .await
        .unwrap();
        let Some((LeeTransaction::Public(tx), _)) = node.get_transaction(hash).await.unwrap()
        else {
            panic!("missing public transaction");
        };
        assert_eq!(tx.check_stateless().unwrap(), [creator]);
        assert!(
            tx.message
                .public_context
                .actors
                .contains_key(&holding(AccountId::new([recipient; 32])))
        );
    }
}
