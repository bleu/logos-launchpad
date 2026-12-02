use std::{io::Write, path::Path};

use clap::Parser;
use common::{HashType, block::TransactionReceipt};
use factory_core::{CreationStage, SettlementStage};
use launchpad_client::{FactorySale, MAX_FEE_COLLECTION_SALES, WriteTransport};
use lee::AccountId;
use lee_core::account::Actor;
use serde_json::Value;

use super::run_command as run_cli;
use super::{
    SALT,
    curve_fixture::{curve_sale, curve_state, curve_write_args, funded_curve_pool},
    id,
    launchpad_transport::{self, FixtureTransport},
    namespace_writes::{BrokenProgress, Progress},
};
use crate::args::Cli;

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

#[tokio::test]
async fn completed_withdrawal_reports_no_new_execution() {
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
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("guest.elf");
    std::fs::write(&path, programs::clock().elf()).unwrap();
    let (wallet, signer) =
        launchpad_transport::write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = curve_write_args("withdraw", &path, signer);
    args.extend([
        "--curve-program-account".into(),
        sale.curve_program_id.to_string(),
    ]);
    let cli = Cli::try_parse_from(args).unwrap();
    let mut output = Vec::new();
    let code = run_cli(
        cli,
        || -> eyre::Result<FixtureTransport> { panic!("withdraw uses the wallet") },
        || Ok(wallet),
        &mut output,
        &mut Vec::new(),
    )
    .await
    .unwrap();
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&output));
    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(result["status"], "no_change");
    assert_eq!(result["submission"], "not_sent");
    assert!(result["transaction_hash"].is_null());
    assert!(result.get("setup_stage").is_none());
    assert!(result.get("funded").is_none());
    assert_eq!(transport.sent_count(), 0);
}
