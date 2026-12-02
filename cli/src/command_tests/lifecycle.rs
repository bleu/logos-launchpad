use std::{
    io::Write,
    path::{Path, PathBuf},
};

use clap::Parser;
use common::{HashType, block::TransactionReceipt};
use factory_core::{CreationStage, SettlementStage};
use launchpad_client::{FactorySale, MAX_FEE_COLLECTION_SALES, PublicWriteWallet, WriteTransport};
use lee::AccountId;
use lee_core::account::Actor;
use serde_json::Value;

use super::run_command as run_cli;
use super::{
    SALT,
    curve_fixture::{curve_sale, curve_state, funded_curve_pool},
    id,
    launchpad_transport::{self, FixtureTransport},
    namespace_writes::{BrokenProgress, Progress},
};
use crate::args::Cli;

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
        command,
        paused,
    )
    .await;
}

#[tokio::test]
async fn pause_sale_uses_the_saved_fixed_price_and_weighted_sales() {
    for weighted in [false, true] {
        let (mut node, factory, _) = funded_lbp_sale(weighted);
        assert_sale_pause(&mut node, factory, "pause-sale", true).await;
    }
}

#[tokio::test]
async fn resume_sale_uses_the_saved_fixed_price_and_weighted_sales() {
    for weighted in [false, true] {
        let (mut node, factory, _) = funded_lbp_sale(weighted);
        assert_sale_pause(&mut node, factory, "resume-sale", false).await;
    }
}

#[tokio::test]
async fn pause_sale_rejects_a_pool_that_is_not_funded() {
    let (node, factory, launch) = funded_lbp_sale(false);
    let mut pool = super::lbp_sale::funded_pool(factory, &launch);
    pool.funded = false;
    node.save_live(
        Actor::new(launch.pool_id, launch.lbp_program_id),
        borsh::to_vec(&pool).unwrap(),
    );
    let (_home, path, wallet, creator) = test_wallet(&node);
    let (code, result) = run_sale_command(
        wallet,
        factory,
        launch.namespace,
        "pause-sale",
        &path,
        &["--creator", &creator.to_string()],
        &mut Vec::new(),
    )
    .await;
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["error"]["category"], "pool_funding_pending");
    assert_eq!(node.sent_count(), 0);
}

fn funded_lbp_sale(weighted: bool) -> (FixtureTransport, Actor, factory_core::LbpLaunchState) {
    let (factory, mut launch) = super::reads::lbp_state(weighted);
    launch.creation_stage = factory_core::LbpCreationStage::Complete;
    launch.pause_policy = curve_core::PausePolicy::AuthorityControlled;
    let mut node = FixtureTransport::default();
    let pool = super::lbp_sale::funded_pool(factory, &launch);
    node.deploy(factory.program_account_id, programs::clock().id());
    node.save(factory, borsh::to_vec(&launch).unwrap());
    node.save(
        Actor::new(launch.pool_id, launch.lbp_program_id),
        borsh::to_vec(&pool).unwrap(),
    );
    (node, factory, launch)
}

async fn assert_sale_pause(
    node: &mut FixtureTransport,
    factory: Actor,
    command: &str,
    paused: bool,
) {
    use wallet::WalletSequencerClient;

    let hash = HashType([32; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (_home, path, wallet, creator) = test_wallet(node);
    let (code, result) = run_sale_command(
        wallet,
        factory,
        curve_sale().namespace,
        command,
        &path,
        &["--creator", &creator.to_string()],
        &mut Vec::new(),
    )
    .await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    let (transaction, _) = node.get_transaction(hash).await.unwrap().unwrap();
    let (target, bytes) = transaction.public_call().unwrap();
    assert_eq!(target, factory);
    assert!(matches!(
        borsh::from_slice::<factory_core::Message>(bytes).unwrap(),
        factory_core::Message::SetPaused { creator: signer, paused: flag } if signer == creator && flag == paused
    ));
}

#[tokio::test]
async fn freeze_namespace_uses_the_saved_emergency_authority() {
    use wallet::WalletSequencerClient;

    let (node, signer, code, result) = run_namespace_freeze("freeze-namespace", true).await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    let (transaction, _) = node.get_transaction(FREEZE_HASH).await.unwrap().unwrap();
    let (target, bytes) = transaction.public_call().unwrap();
    assert_eq!(target, Actor::new(signer, id(3)));
    assert!(matches!(
        borsh::from_slice::<curve_core::Message>(bytes).unwrap(),
        curve_core::Message::SetFrozen { namespace, frozen: true } if namespace == id(1)
    ));

    let (node, _, code, result) = run_namespace_freeze("freeze-namespace", false).await;
    assert_eq!(code, 1, "{result}");
    assert_eq!(
        result["error"]["category"],
        "public_signing_key_unavailable"
    );
    assert_eq!(node.sent_count(), 0);
}

#[tokio::test]
async fn unfreeze_namespace_clears_only_the_emergency_freeze() {
    use wallet::WalletSequencerClient;

    let (node, signer, code, result) = run_namespace_freeze("unfreeze-namespace", true).await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    let (transaction, _) = node.get_transaction(FREEZE_HASH).await.unwrap().unwrap();
    let (target, bytes) = transaction.public_call().unwrap();
    assert_eq!(target, Actor::new(signer, id(3)));
    assert!(matches!(
        borsh::from_slice::<curve_core::Message>(bytes).unwrap(),
        curve_core::Message::SetFrozen { namespace, frozen: false } if namespace == id(1)
    ));
}

const FREEZE_HASH: HashType = HashType([33; 32]);

async fn run_namespace_freeze(
    command: &str,
    holds_role: bool,
) -> (FixtureTransport, AccountId, u8, Value) {
    let (namespace, program) = (id(1), id(3));
    let mut node = FixtureTransport::default();
    node.deploy(program, programs::clock().id());
    node.acknowledge(FREEZE_HASH, Some(TransactionReceipt::EXEMPT));
    let (_home, path, wallet, signer) = test_wallet(&node);
    node.save_live(
        Actor::new(curve_core::compute_config_pda(namespace, program), program),
        borsh::to_vec(&(
            *b"LZNSCONF",
            3_u16,
            namespace,
            0_u16,
            id(5),
            if holds_role { signer } else { id(6) },
            command == "unfreeze-namespace",
        ))
        .unwrap(),
    );
    let cli = Cli::try_parse_from([
        "launchpad",
        "--json",
        "--namespace",
        &namespace.to_string(),
        command,
        "--curve-program-path",
        path.to_str().unwrap(),
        "--curve-program-account",
        &program.to_string(),
    ])
    .unwrap();
    let mut output = Vec::new();
    let code = run_cli(
        cli,
        || -> eyre::Result<FixtureTransport> { panic!("namespace writes use the wallet") },
        || Ok(wallet),
        &mut output,
        &mut Vec::new(),
    )
    .await
    .unwrap();
    (node, signer, code, serde_json::from_slice(&output).unwrap())
}

#[tokio::test]
async fn claim_uses_the_saved_fixed_price_sale() {
    let (message, creator) = claim_for_lbp_sale(false).await;
    assert!(
        matches!(message, factory_core::Message::ClaimCreatorAllocation { creator: signer, .. } if signer == creator)
    );
}

#[tokio::test]
async fn claim_uses_the_saved_weighted_sale() {
    let (message, creator) = claim_for_lbp_sale(true).await;
    assert!(
        matches!(message, factory_core::Message::ClaimWeightedAllocation { creator: signer } if signer == creator)
    );
}

async fn claim_for_lbp_sale(weighted: bool) -> (factory_core::Message, AccountId) {
    use wallet::WalletSequencerClient;

    let (mut node, factory, launch) = funded_lbp_sale(weighted);
    let hash = HashType([34; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (_home, path, wallet, creator) = test_wallet(&node);
    let (code, result) = run_sale_command(
        wallet,
        factory,
        launch.namespace,
        "claim",
        &path,
        &["--creator", &creator.to_string()],
        &mut Vec::new(),
    )
    .await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    assert_eq!(node.sent_count(), 1);
    let (transaction, _) = node.get_transaction(hash).await.unwrap().unwrap();
    let (target, bytes) = transaction.public_call().unwrap();
    assert_eq!(target, factory);
    (borsh::from_slice(bytes).unwrap(), creator)
}

#[tokio::test]
async fn withdraw_fixed_price_pays_proceeds_in_one_transaction() {
    let (message, creator) = withdraw_for_lbp_sale(false).await;
    assert!(
        matches!(message, factory_core::Message::WithdrawFactoryProceeds { creator: signer, .. } if signer == creator)
    );
}

#[tokio::test]
async fn withdraw_weighted_pays_proceeds_in_one_transaction() {
    let (message, creator) = withdraw_for_lbp_sale(true).await;
    assert!(
        matches!(message, factory_core::Message::WithdrawWeightedProceeds { creator: signer } if signer == creator)
    );
}

async fn withdraw_for_lbp_sale(weighted: bool) -> (factory_core::Message, AccountId) {
    use wallet::WalletSequencerClient;

    let (mut node, factory, launch) = funded_lbp_sale(weighted);
    let (treasury, hash) = (id(21), HashType([35; 32]));
    save_namespace_config(
        &mut node,
        launch.namespace,
        launch.namespace_program_id,
        treasury,
    );
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (_home, path, wallet, creator) = test_wallet(&node);
    let (code, result) = run_sale_command(
        wallet,
        factory,
        launch.namespace,
        "withdraw",
        &path,
        &["--creator", &creator.to_string()],
        &mut Vec::new(),
    )
    .await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(
        result["executed_transaction_hashes"],
        serde_json::json!([hex::encode(hash)])
    );
    assert_eq!(node.sent_count(), 1);
    let (transaction, _) = node.get_transaction(hash).await.unwrap().unwrap();
    let holding = lez_compat_core::token::holding_address(
        curve_core::TOKEN_PROGRAM_ACCOUNT_ID,
        treasury,
        launch.collateral_definition_id,
    );
    assert!(transaction.affected_public_account_ids().contains(&holding));
    let (target, bytes) = transaction.public_call().unwrap();
    assert_eq!(target, factory);
    (borsh::from_slice(bytes).unwrap(), creator)
}

#[tokio::test]
async fn withdraw_cannot_bypass_a_saved_adapter_with_zero_shares() {
    let (curve_node, curve_factory, curve) = curve_graduation_fixture();
    let (lbp_node, lbp_factory, mut lbp) = funded_lbp_sale(true);
    lbp.graduation_hook = curve.graduation_hook;
    lbp_node.save_live(lbp_factory, borsh::to_vec(&lbp).unwrap());
    let pool = super::lbp_sale::funded_pool(lbp_factory, &lbp);
    lbp_node.save_live(
        Actor::new(lbp.pool_id, lbp.lbp_program_id),
        borsh::to_vec(&pool).unwrap(),
    );
    for (node, factory, namespace) in [
        (curve_node, curve_factory, curve.namespace),
        (lbp_node, lbp_factory, lbp.namespace),
    ] {
        let (_home, path, wallet, creator) = test_wallet(&node);
        let (code, result) = run_sale_command(
            wallet,
            factory,
            namespace,
            "withdraw",
            &path,
            &["--creator", &creator.to_string()],
            &mut Vec::new(),
        )
        .await;
        assert_eq!(code, 1, "{result}");
        assert_eq!(result["error"]["category"], "factory_policy");
        assert_eq!(node.sent_count(), 0);
    }
}

#[tokio::test]
async fn completed_lbp_withdrawal_checks_the_current_creator() {
    let (node, factory, mut launch) = funded_lbp_sale(false);
    launch.settlement_progress = lbp_core::SettlementProgress::ManualComplete;
    node.save_live(factory, borsh::to_vec(&launch).unwrap());
    let mut pool = super::lbp_sale::funded_pool(factory, &launch);
    pool.settlement_progress = launch.settlement_progress;
    node.save_live(
        Actor::new(launch.pool_id, launch.lbp_program_id),
        borsh::to_vec(&pool).unwrap(),
    );
    for current_creator in [false, true] {
        let (_home, path, wallet, creator) = test_wallet(&node);
        let role = Actor::new(
            launch.creator_role_id,
            curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
        );
        let holder = if current_creator { creator } else { id(17) };
        node.save_live(
            role,
            launchpad_transport::creator_role_state(role, factory, holder),
        );
        let (code, result) = run_sale_command(
            wallet,
            factory,
            launch.namespace,
            "withdraw",
            &path,
            &["--creator", &creator.to_string()],
            &mut Vec::new(),
        )
        .await;
        if current_creator {
            assert_eq!(code, 0, "{result}");
            assert_eq!(result["status"], "no_change");
        } else {
            assert_eq!(code, 1, "{result}");
            assert_eq!(result["error"]["category"], "creator_authority_mismatch");
        }
        assert_eq!(node.sent_count(), 0);
    }
}

fn save_namespace_config(
    node: &mut FixtureTransport,
    namespace: AccountId,
    program: AccountId,
    treasury: AccountId,
) {
    node.save(
        Actor::new(curve_core::compute_config_pda(namespace, program), program),
        borsh::to_vec(&(
            *b"LZNSCONF",
            3_u16,
            namespace,
            0_u16,
            treasury,
            id(6),
            false,
        ))
        .unwrap(),
    );
}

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
        let pool = super::lbp_sale::funded_pool(factory, &launch);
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

#[tokio::test]
async fn transfer_creator_requires_both_signatures_for_the_saved_role() {
    use common::transaction::LeeTransaction;
    use lee::{
        SignedTransaction as _,
        signature::{PublicAccountSecret, public_account_id},
    };
    use lez_compat_core::authority;
    use wallet::WalletSequencerClient;

    let (mut node, [address, _]) = fee_collection_fixture();
    let sale = curve_sale();
    let factory = Actor::new(address, sale.factory_program_id);
    let role_program = curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID;
    let role = Actor::new(curve_state(sale).creator_role_id, role_program);
    let hash = HashType([41; 32]);
    node.deploy(role_program, programs::clock().id());
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let successor_key = PublicAccountSecret::new([2; 32]);
    let successor = public_account_id(&successor_key);
    for both_keys in [false, true] {
        let (_home, path, mut wallet, creator) = test_wallet(&node);
        node.save_live(
            role,
            launchpad_transport::creator_role_state(role, factory, creator),
        );
        if both_keys {
            wallet
                .storage_mut()
                .key_chain_mut()
                .add_imported_public_account(successor_key.clone());
        }
        let cli = Cli::try_parse_from([
            "launchpad",
            "--json",
            "--namespace",
            &sale.namespace.to_string(),
            "transfer-creator",
            "--factory-program-account",
            &factory.program_account_id.to_string(),
            "--launch-salt",
            &hex::encode(SALT),
            "--authority-program-path",
            path.to_str().unwrap(),
            "--creator",
            &creator.to_string(),
            "--new-creator",
            &successor.to_string(),
        ])
        .unwrap();
        let mut output = Vec::new();
        let code = run_cli(
            cli,
            || -> eyre::Result<FixtureTransport> { panic!("sale writes use the wallet") },
            || Ok(wallet),
            &mut output,
            &mut Vec::new(),
        )
        .await
        .unwrap();
        let result: Value = serde_json::from_slice(&output).unwrap();
        if !both_keys {
            assert_eq!(code, 1, "{result}");
            assert_eq!(
                result["error"]["category"],
                "public_signing_key_unavailable"
            );
            assert_eq!(node.sent_count(), 0);
            continue;
        }
        assert_eq!(code, 0, "{result}");
        assert_eq!(result["transaction_hash"], hex::encode(hash));
        let (LeeTransaction::Public(tx), _) = node.get_transaction(hash).await.unwrap().unwrap()
        else {
            panic!("expected a public transfer");
        };
        let mut signed = tx.check_stateless().unwrap();
        signed.sort_unstable();
        let mut expected = [creator, successor];
        expected.sort_unstable();
        assert_eq!(signed, expected);
        let root = &tx.message().execution.root;
        assert_eq!(root.to, Actor::new(creator, role_program));
        assert!(
            matches!(borsh::from_slice::<authority::Message>(&root.message).unwrap(), authority::Message::Transfer { role: stable_role, successor: new_holder } if stable_role == role.account_id && new_holder == successor)
        );
        assert_eq!(node.sent_count(), 1);
    }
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

fn curve_graduation_fixture() -> (FixtureTransport, Actor, factory_core::FactoryState) {
    let (mut node, [address, _]) = fee_collection_fixture();
    let sale = curve_sale();
    let factory = Actor::new(address, sale.factory_program_id);
    let mut launch = curve_state(sale);
    launch.creation_stage = CreationStage::Active;
    launch.graduation_hook = Some(factory_core::GraduationHook {
        program_id: id(22),
        configuration: vec![],
    });
    node.save(factory, borsh::to_vec(&launch).unwrap());
    (node, factory, launch)
}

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

fn test_wallet(
    node: &FixtureTransport,
) -> (
    tempfile::TempDir,
    PathBuf,
    PublicWriteWallet<FixtureTransport>,
    AccountId,
) {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("guest.elf");
    std::fs::write(&path, programs::clock().elf()).unwrap();
    let (wallet, signer) =
        launchpad_transport::write_wallet(home.path(), node.clone(), WriteTransport::new);
    (home, path, wallet, signer)
}

async fn run_sale_command(
    wallet: PublicWriteWallet<FixtureTransport>,
    factory: Actor,
    namespace: AccountId,
    command: &str,
    path: &Path,
    flags: &[&str],
    errors: &mut impl Write,
) -> (u8, Value) {
    let cli = Cli::try_parse_from(
        [
            "launchpad",
            "--json",
            "--namespace",
            &namespace.to_string(),
            command,
            "--factory-program-path",
            path.to_str().unwrap(),
            "--factory-program-account",
            &factory.program_account_id.to_string(),
            "--launch-salt",
            &hex::encode(SALT),
        ]
        .into_iter()
        .chain(flags.iter().copied()),
    )
    .unwrap();
    let mut output = Vec::new();
    let code = run_cli(
        cli,
        || -> eyre::Result<FixtureTransport> { panic!("sale writes use the wallet") },
        || Ok(wallet),
        &mut output,
        errors,
    )
    .await
    .unwrap();
    (code, serde_json::from_slice(&output).unwrap())
}

#[tokio::test]
async fn collect_fees_flushes_the_sale_list_and_signed_hash_before_a_lost_reply() {
    let (mut transport, sales) = fee_collection_fixture();
    let mut errors = Progress::default();
    let signed = Progress::default();
    let (list_at_node, hash_at_node) = (errors.clone(), signed.clone());
    let sale_list = sales.map(|sale| sale.to_string());
    let review = format!("collect-fees sales={}\n", sale_list.join(","));
    transport.accept_and_lose_reply(None, move |hash| {
        assert_eq!(list_at_node.flushed(), review);
        assert_eq!(hash_at_node.flushed(), format!("signed tx_hash={hash}\n"));
    });

    let (code, result) = run_fee_collection(&transport, &sales, &mut errors, |node| {
        crate::public_write_transport(node, signed.clone())
    })
    .await;
    let signed = signed.flushed();
    let hash = signed.strip_prefix("signed tx_hash=").unwrap().trim_end();
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "pending");
    assert_eq!(result["submission"], "unknown");
    assert_eq!(result["transaction_hash"], hash);
    assert_eq!(result["executed_transaction_hashes"], serde_json::json!([]));
    assert_eq!(result["sales"], serde_json::json!(sale_list));
    assert!(
        errors
            .flushed()
            .contains(&format!("launchpad tx-status {hash}"))
    );
    assert_eq!(transport.sent_count(), 1);
}

#[tokio::test]
async fn collect_fees_reports_one_result_with_the_requested_sales() {
    let hash = HashType([31; 32]);
    let reverted = TransactionReceipt {
        success: false,
        ..TransactionReceipt::EXEMPT
    };
    for (count, receipt, status, exit) in [
        (1, TransactionReceipt::EXEMPT, "executed", 0),
        (2, reverted, "reverted", 1),
    ] {
        let (mut node, sales) = fee_collection_fixture();
        let sales = &sales[..count];
        node.acknowledge(hash, Some(receipt));
        let (code, result) =
            run_fee_collection(&node, sales, &mut Vec::new(), WriteTransport::new).await;

        assert_eq!(code, exit, "{result}");
        assert_eq!(result["status"], status);
        assert_eq!(result["submission"], "acknowledged");
        assert_eq!(result["transaction_hash"], hex::encode(hash));
        assert_eq!(
            result["sales"],
            serde_json::json!(sales.iter().map(ToString::to_string).collect::<Vec<_>>())
        );
        assert_eq!(node.sent_count(), 1);
    }
}

#[test]
fn collect_fees_requires_at_least_one_sale() {
    let error =
        Cli::try_parse_from(fee_collection_args(Path::new("factory.elf"), id(7), &[])).unwrap_err();
    assert_eq!(
        error.kind(),
        clap::error::ErrorKind::MissingRequiredArgument
    );
    assert!(error.to_string().contains("--sale"), "{error}");
}

#[tokio::test]
async fn collect_fees_sends_nothing_for_invalid_batches() {
    let (mut node, [valid, _]) = fee_collection_fixture();
    let foreign = save_fee_sale(
        &mut node,
        FactorySale {
            namespace: id(8),
            ..curve_sale()
        },
    );
    let oversized: Vec<_> = (0..=MAX_FEE_COLLECTION_SALES)
        .map(|index| id(20 + u8::try_from(index).unwrap()))
        .collect();
    for (sales, category, detail) in [
        (
            vec![valid, valid],
            "duplicate_fee_collection_sale",
            valid.to_string(),
        ),
        (
            vec![valid, foreign],
            "invalid_fee_collection_sale",
            foreign.to_string(),
        ),
        (
            oversized,
            "too_many_fee_collection_sales",
            MAX_FEE_COLLECTION_SALES.to_string(),
        ),
    ] {
        let signed = Progress::default();
        let (code, result) = run_fee_collection(&node, &sales, &mut Vec::new(), |node| {
            crate::public_write_transport(node, signed.clone())
        })
        .await;

        assert_eq!(code, 1, "{result}");
        assert_eq!(result["status"], "preparation_failed");
        assert_eq!(result["submission"], "not_sent");
        assert!(result["transaction_hash"].is_null());
        assert_eq!(result["error"]["category"], category, "{result}");
        assert!(
            result["error"]["message"]
                .as_str()
                .unwrap()
                .contains(&detail),
            "{result}"
        );
        assert!(signed.flushed().is_empty());
        assert_eq!(node.sent_count(), 0);
    }
}

#[tokio::test]
async fn collect_fees_sends_nothing_when_the_sale_list_cannot_be_flushed() {
    let (node, sales) = fee_collection_fixture();
    let signed = Progress::default();
    let (code, result) = run_fee_collection(&node, &sales, &mut BrokenProgress::Flush, |node| {
        crate::public_write_transport(node, signed.clone())
    })
    .await;

    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "preparation_failed");
    assert_eq!(result["submission"], "not_sent");
    assert!(result["transaction_hash"].is_null());
    assert!(signed.flushed().is_empty());
    assert_eq!(node.sent_count(), 0);
}

async fn run_fee_collection(
    transport: &FixtureTransport,
    sales: &[AccountId],
    errors: &mut impl Write,
    wrap: impl FnOnce(FixtureTransport) -> WriteTransport<FixtureTransport>,
) -> (u8, Value) {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("factory.elf");
    std::fs::write(&path, programs::clock().elf()).unwrap();
    let (wallet, signer) = launchpad_transport::write_wallet(home.path(), transport.clone(), wrap);
    let cli = Cli::try_parse_from(fee_collection_args(&path, signer, sales)).unwrap();
    let mut output = Vec::new();
    let code = run_cli(
        cli,
        || -> eyre::Result<FixtureTransport> { panic!("collect-fees uses the wallet") },
        || Ok(wallet),
        &mut output,
        errors,
    )
    .await
    .unwrap();
    (code, serde_json::from_slice(&output).unwrap())
}

fn fee_collection_args(path: &Path, payer: AccountId, sales: &[AccountId]) -> Vec<String> {
    let sale = curve_sale();
    [
        "launchpad",
        "--namespace",
        &sale.namespace.to_string(),
        "--json",
        "collect-fees",
        "--fee-payer",
        &payer.to_string(),
        "--factory-program-path",
        path.to_str().unwrap(),
        "--factory-program-account",
        &sale.factory_program_id.to_string(),
        "--namespace-program-account",
        &sale.curve_program_id.to_string(),
    ]
    .into_iter()
    .map(str::to_owned)
    .chain(
        sales
            .iter()
            .flat_map(|sale| ["--sale".to_owned(), sale.to_string()]),
    )
    .collect()
}

fn fee_collection_fixture() -> (FixtureTransport, [AccountId; 2]) {
    let mut transport = FixtureTransport::default();
    let sale = curve_sale();
    let program = programs::clock();
    transport.deploy(sale.factory_program_id, program.id());
    transport.save(
        Actor::new(
            curve_core::compute_config_pda(sale.namespace, sale.curve_program_id),
            sale.curve_program_id,
        ),
        borsh::to_vec(&(
            *b"LZNSCONF",
            3_u16,
            sale.namespace,
            0_u16,
            id(5),
            id(6),
            false,
        ))
        .unwrap(),
    );
    let sales = [SALT, [12; 32]].map(|launch_salt| {
        save_fee_sale(
            &mut transport,
            FactorySale {
                launch_salt,
                ..sale
            },
        )
    });
    (transport, sales)
}

fn save_fee_sale(node: &mut FixtureTransport, sale: FactorySale) -> AccountId {
    let mut state = curve_state(sale);
    state.creation_stage = CreationStage::Active;
    let address = factory_core::compute_factory_pda(
        sale.namespace,
        sale.factory_program_id,
        sale.launch_salt,
    );
    let actor = Actor::new(address, sale.factory_program_id);
    let pool = funded_curve_pool(&state, actor);
    node.save(actor, borsh::to_vec(&state).unwrap());
    node.save(
        Actor::new(state.pool_id, sale.curve_program_id),
        borsh::to_vec(&pool).unwrap(),
    );
    address
}

#[tokio::test(start_paused = true)]
async fn pending_curve_withdrawal_stops_and_preserves_both_hashes() {
    let (mut node, actor, state) = staged_curve_withdrawal();
    let pending = HashType([37; 32]);
    node.acknowledge(pending, None);
    let (_home, path, wallet, creator) = test_wallet(&node);
    let mut errors = Vec::new();
    let (code, result) = run_sale_command(
        wallet,
        actor,
        state.namespace,
        "withdraw",
        &path,
        &["--creator", &creator.to_string()],
        &mut errors,
    )
    .await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "pending");
    assert_eq!(result["submission"], "acknowledged");
    assert_eq!(result["transaction_hash"], hex::encode(pending));
    assert_eq!(
        result["executed_transaction_hashes"],
        serde_json::json!([hex::encode(FIRST_STAGE_HASH)])
    );
    assert_eq!(node.sent_count(), 2);
    assert!(
        String::from_utf8(errors)
            .unwrap()
            .contains(&format!("launchpad tx-status {}", hex::encode(pending)))
    );
}

#[tokio::test]
async fn reverted_curve_withdrawal_can_retry_from_saved_progress() {
    let (mut node, actor, mut state) = staged_curve_withdrawal();
    let reverted = HashType([38; 32]);
    let retry = HashType([39; 32]);
    node.acknowledge(
        reverted,
        Some(TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        }),
    );
    node.acknowledge(retry, Some(TransactionReceipt::EXEMPT));
    state.settlement_stage = SettlementStage::Complete;
    node.save_after_receipt(retry, actor, borsh::to_vec(&state).unwrap());
    for (code, status, hash, executed, sends) in [
        (1, "reverted", reverted, FIRST_STAGE_HASH, 2),
        (0, "executed", retry, retry, 3),
    ] {
        let (_home, path, wallet, creator) = test_wallet(&node);
        let (actual_code, result) = run_sale_command(
            wallet,
            actor,
            state.namespace,
            "withdraw",
            &path,
            &["--creator", &creator.to_string()],
            &mut Vec::new(),
        )
        .await;
        assert_eq!(actual_code, code, "{result}");
        assert_eq!(result["status"], status);
        assert_eq!(result["transaction_hash"], hex::encode(hash));
        assert_eq!(
            result["executed_transaction_hashes"],
            serde_json::json!([hex::encode(executed)])
        );
        assert_eq!(node.sent_count(), sends);
    }
}

const FIRST_STAGE_HASH: HashType = HashType([36; 32]);

fn staged_curve_withdrawal() -> (FixtureTransport, Actor, factory_core::FactoryState) {
    let (mut node, [address, _]) = fee_collection_fixture();
    let sale = curve_sale();
    let actor = Actor::new(address, sale.factory_program_id);
    let mut state = curve_state(sale);
    state.creation_stage = CreationStage::Active;
    state.settlement_stage = SettlementStage::Ready;
    node.acknowledge(FIRST_STAGE_HASH, Some(TransactionReceipt::EXEMPT));
    node.save_after_receipt(FIRST_STAGE_HASH, actor, borsh::to_vec(&state).unwrap());
    (node, actor, state)
}

#[tokio::test]
async fn completed_withdrawal_reports_no_new_execution() {
    let (code, result) = completed_curve_withdrawal(true).await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "no_change");
    assert_eq!(result["submission"], "not_sent");
    assert!(result["transaction_hash"].is_null());
    assert!(result.get("setup_stage").is_none());
    assert!(result.get("funded").is_none());
}

#[tokio::test]
async fn completed_withdrawal_rejects_a_former_creator() {
    let (code, result) = completed_curve_withdrawal(false).await;
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["error"]["category"], "creator_authority_mismatch");
}

async fn completed_curve_withdrawal(current_creator: bool) -> (u8, Value) {
    let sale = curve_sale();
    let factory_account =
        factory_core::compute_factory_pda(sale.namespace, sale.factory_program_id, SALT);
    let actor = Actor::new(factory_account, sale.factory_program_id);
    let mut transport = FixtureTransport::default();
    let mut state = curve_state(sale);
    state.creation_stage = CreationStage::Active;
    state.settlement_stage = SettlementStage::Complete;
    transport.save(actor, borsh::to_vec(&state).unwrap());
    let mut pool = funded_curve_pool(&state, actor);
    pool.closure_observed = true;
    pool.pool.lifecycle = pool::PoolLifecycle::Withdrawn;
    transport.save(
        Actor::new(state.pool_id, sale.curve_program_id),
        borsh::to_vec(&pool).unwrap(),
    );
    let (_home, path, wallet, signer) = test_wallet(&transport);
    let role = Actor::new(
        state.creator_role_id,
        curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID,
    );
    transport.save_live(
        role,
        launchpad_transport::creator_role_state(
            role,
            actor,
            if current_creator { signer } else { id(17) },
        ),
    );
    let result = run_sale_command(
        wallet,
        actor,
        sale.namespace,
        "withdraw",
        &path,
        &["--creator", &signer.to_string()],
        &mut Vec::new(),
    )
    .await;
    assert_eq!(transport.sent_count(), 0);
    result
}
