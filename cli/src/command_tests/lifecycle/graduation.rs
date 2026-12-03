use common::{HashType, block::TransactionReceipt};
use factory_core::SettlementStage;
use lee::AccountId;
use lee_core::account::Actor;
use serde_json::Value;

use super::{
    FixtureTransport, curve_graduation_fixture, funded_lbp_sale, id, run_sale_command,
    save_namespace_config, test_wallet,
};
use crate::command_tests::lbp_sale::funded_pool;

#[tokio::test]
async fn graduate_reports_the_observed_curve_stage_after_one_call() {
    let (mut node, factory, mut launch) = curve_graduation_fixture();
    node.acknowledge(GRADUATION_HASH, Some(TransactionReceipt::EXEMPT));
    launch.settlement_stage = SettlementStage::Ready;
    node.save_after_receipt(GRADUATION_HASH, factory, borsh::to_vec(&launch).unwrap());
    let result = assert_graduation_execution(&node, factory, launch.namespace, false, &[]).await;
    assert_eq!(result["observed_settlement_stage"], "ready");
    assert_eq!(result["needs_another_call"], true);
}

#[tokio::test]
async fn the_creator_can_pay_for_graduation_without_granting_creator_authority() {
    let (mut node, factory, launch) = curve_graduation_fixture();
    node.acknowledge(GRADUATION_HASH, Some(TransactionReceipt::EXEMPT));
    assert_graduation_execution(&node, factory, launch.namespace, true, &[]).await;
}

#[tokio::test]
async fn graduate_reports_completion_for_both_lbp_engines() {
    use launchpad_client::distribution::{Configuration, Rule, VERSION};
    use wallet::WalletSequencerClient;

    let destination = id(24);
    for weighted in [false, true] {
        let (mut node, factory, mut launch) = funded_lbp_sale(weighted);
        let configuration = Configuration {
            version: VERSION,
            launch_rules: vec![Rule {
                destination,
                bps: 10_000,
            }],
            collateral_rules: vec![Rule {
                destination,
                bps: 10_000,
            }],
        };
        launch.graduation_hook = Some(factory_core::GraduationHook {
            program_id: id(22),
            configuration: borsh::to_vec(&configuration).unwrap(),
        });
        save_namespace_config(
            &mut node,
            launch.namespace,
            launch.namespace_program_id,
            id(21),
        );
        node.save(factory, borsh::to_vec(&launch).unwrap());
        let pool = funded_pool(factory, &launch);
        node.save(
            Actor::new(launch.pool_id, launch.lbp_program_id),
            borsh::to_vec(&pool).unwrap(),
        );
        node.acknowledge(GRADUATION_HASH, Some(TransactionReceipt::EXEMPT));
        launch.settlement_progress = lbp_core::SettlementProgress::Graduated;
        node.save_after_receipt(GRADUATION_HASH, factory, borsh::to_vec(&launch).unwrap());
        let result = assert_graduation_execution(
            &node,
            factory,
            launch.namespace,
            false,
            &["--distribution"],
        )
        .await;
        assert_eq!(result["observed_settlement_stage"], "graduated");
        assert_eq!(result["needs_another_call"], false);
        let (transaction, _) = node
            .get_transaction(GRADUATION_HASH)
            .await
            .unwrap()
            .unwrap();
        let holding = lez_compat_core::token::holding_address(
            curve_core::TOKEN_PROGRAM_ACCOUNT_ID,
            destination,
            launch.token_definition_id,
        );
        assert!(transaction.affected_public_account_ids().contains(&holding));
    }
}

#[tokio::test]
async fn graduate_keeps_the_executed_hash_when_progress_cannot_be_read() {
    let (mut node, factory, launch) = curve_graduation_fixture();
    node.acknowledge(GRADUATION_HASH, Some(TransactionReceipt::EXEMPT));
    node.save_after_receipt(GRADUATION_HASH, factory, vec![0]);
    let result = assert_graduation_execution(&node, factory, launch.namespace, false, &[]).await;
    assert_eq!(result["graduation_progress_verified"], false);
    assert!(result["observed_settlement_stage"].is_null());
    assert!(result["needs_another_call"].is_null());
}

#[tokio::test]
async fn graduate_keeps_the_executed_hash_when_curve_progress_is_stale() {
    let (mut node, factory, mut launch) = curve_graduation_fixture();
    launch.settlement_stage = SettlementStage::Ready;
    node.save(factory, borsh::to_vec(&launch).unwrap());
    node.acknowledge(GRADUATION_HASH, Some(TransactionReceipt::EXEMPT));
    let result = assert_graduation_execution(&node, factory, launch.namespace, false, &[]).await;
    assert_eq!(result["graduation_progress_verified"], false);
    assert!(result["observed_settlement_stage"].is_null());
    assert!(result["needs_another_call"].is_null());
}

#[tokio::test(start_paused = true)]
async fn pending_graduation_reports_the_hash_without_observed_progress() {
    let (mut node, factory, launch) = curve_graduation_fixture();
    let pending = HashType([42; 32]);
    node.acknowledge(pending, None);
    let (_home, path, wallet, payer) = test_wallet(&node);
    let mut errors = Vec::new();
    let (code, result) = run_sale_command(
        wallet,
        factory,
        launch.namespace,
        "graduate",
        &path,
        &[
            "--fee-payer",
            &payer.to_string(),
            "--creator-hint",
            &id(23).to_string(),
        ],
        &mut errors,
    )
    .await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "pending");
    assert_eq!(result["transaction_hash"], hex::encode(pending));
    assert!(result.get("observed_settlement_stage").is_none());
    assert_eq!(node.sent_count(), 1);
    assert!(
        String::from_utf8(errors)
            .unwrap()
            .contains(&format!("launchpad tx-status {}", hex::encode(pending)))
    );
}

const GRADUATION_HASH: HashType = HashType([40; 32]);

async fn assert_graduation_execution(
    node: &FixtureTransport,
    factory: Actor,
    namespace: AccountId,
    payer_is_creator: bool,
    extra_flags: &[&str],
) -> Value {
    use common::transaction::LeeTransaction;
    use lee::{Authority, SignedTransaction as _};
    use wallet::WalletSequencerClient;

    let (_home, path, wallet, payer) = test_wallet(node);
    let creator = if payer_is_creator { payer } else { id(23) };
    let (payer_arg, hint) = (payer.to_string(), creator.to_string());
    let mut flags: Vec<&str> = vec!["--fee-payer", &payer_arg, "--creator-hint", &hint];
    flags.extend_from_slice(extra_flags);
    let (code, result) = run_sale_command(
        wallet,
        factory,
        namespace,
        "graduate",
        &path,
        &flags,
        &mut Vec::new(),
    )
    .await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(result["transaction_hash"], hex::encode(GRADUATION_HASH));
    assert_eq!(node.sent_count(), 1);
    let (transaction, _) = node
        .get_transaction(GRADUATION_HASH)
        .await
        .unwrap()
        .unwrap();
    let LeeTransaction::Public(tx) = &transaction else {
        panic!("expected a public graduation");
    };
    assert_eq!(tx.check_stateless().unwrap(), [payer]);
    assert!(
        tx.message()
            .public_context
            .actors
            .values()
            .all(|authority| *authority == Authority::None),
        "the fee payer must not grant application authority",
    );
    let (target, bytes) = transaction.public_call().unwrap();
    assert_eq!(target, factory);
    assert!(
        matches!(borsh::from_slice::<factory_core::Message>(bytes).unwrap(), factory_core::Message::ExecuteGraduationHook { creator_hint: Some(hint) } if hint == creator)
    );
    result
}
