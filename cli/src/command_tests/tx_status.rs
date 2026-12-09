use clap::Parser;
use common::block::TransactionReceipt;
use launchpad_client::PublicWriteWallet;
use serde_json::Value;

use super::{FixtureTransport, namespace_writes::configure_with_lost_reply, run_command};
use crate::args::Cli;

#[tokio::test]
async fn tx_status_checks_the_hash_shown_before_the_lost_reply() {
    let (node, hash) = accepted_transaction(Some(TransactionReceipt::EXEMPT)).await;

    let (code, result) = check_status(&node, &hash).await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(result["transaction_hash"], hash);
    assert_eq!(result["inclusion_block"], 1);
    assert_eq!(result["base_chain_finality"], "not_verified");
}

#[tokio::test]
async fn tx_status_reports_a_reverted_receipt() {
    let (node, hash) = accepted_transaction(Some(TransactionReceipt {
        success: false,
        ..TransactionReceipt::EXEMPT
    }))
    .await;

    let (code, result) = check_status(&node, &hash).await;
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "reverted");
    assert_eq!(result["transaction_hash"], hash);
    assert_eq!(result["inclusion_block"], 1);
}

#[tokio::test]
async fn tx_status_reports_inclusion_without_a_receipt() {
    let (node, hash) = accepted_transaction(None).await;

    let (code, result) = check_status(&node, &hash).await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "included");
    assert_eq!(result["inclusion_block"], 1);
}

#[tokio::test]
async fn tx_status_reports_unknown_for_an_unseen_hash() {
    let (node, known_hash) = accepted_transaction(Some(TransactionReceipt::EXEMPT)).await;
    let hash = "00".repeat(32);
    assert_ne!(known_hash, hash);

    let (code, result) = check_status(&node, &hash).await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "unknown");
    assert_eq!(result["transaction_hash"], hash);
    assert!(result["inclusion_block"].is_null());
    assert_eq!(result["lookup_errors"], serde_json::json!([]));
}

#[tokio::test]
async fn tx_status_keeps_the_block_when_receipt_lookup_fails() {
    let (mut node, hash) = accepted_transaction(None).await;
    node.fail_receipt_lookup();

    let (code, result) = check_status(&node, &hash).await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "included");
    assert_eq!(result["inclusion_block"], 1);
    assert_eq!(
        result["lookup_errors"],
        serde_json::json!(["receipt lookup failed"])
    );
}

#[tokio::test]
async fn tx_status_keeps_the_receipt_when_the_block_lookup_fails() {
    let (mut node, hash) = accepted_transaction(Some(TransactionReceipt::EXEMPT)).await;
    node.fail_transaction_lookup();

    let (code, result) = check_status(&node, &hash).await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert!(result["inclusion_block"].is_null());
    assert_eq!(
        result["lookup_errors"],
        serde_json::json!(["transaction lookup failed"])
    );
}

#[tokio::test]
async fn tx_status_does_not_use_another_transactions_block() {
    let (mut node, known_hash) = accepted_transaction(Some(TransactionReceipt::EXEMPT)).await;
    node.return_transaction_for_any_hash(known_hash.parse().unwrap());
    let hash = "00".repeat(32);
    assert_ne!(known_hash, hash);

    let (code, result) = check_status(&node, &hash).await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "unknown");
    assert!(result["inclusion_block"].is_null());
    assert_eq!(
        result["lookup_errors"],
        serde_json::json!(["node returned a different transaction hash"])
    );
}

#[test]
fn tx_status_rejects_a_malformed_hash_before_lookup() {
    for hash in ["ab".to_owned(), "gg".repeat(32)] {
        let error = Cli::try_parse_from(["launchpad", "tx-status", &hash]).unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
    }
}

async fn accepted_transaction(receipt: Option<TransactionReceipt>) -> (FixtureTransport, String) {
    let mut node = FixtureTransport::default();
    let (code, result, hash) = configure_with_lost_reply(&mut node, receipt).await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(node.sent_count(), 1);
    (node, hash)
}

pub(super) async fn check_status(node: &FixtureTransport, hash: &str) -> (u8, Value) {
    let cli = Cli::try_parse_from(["launchpad", "tx-status", hash, "--json"]).unwrap();
    let sends_before = node.sent_count();
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let code = run_command(
        cli,
        || Ok(node.clone()),
        || -> eyre::Result<PublicWriteWallet<FixtureTransport>> {
            panic!("tx-status must not open a signing wallet")
        },
        &mut output,
        &mut errors,
    )
    .await
    .unwrap();
    assert!(errors.is_empty());
    assert_eq!(node.sent_count(), sends_before);
    (code, serde_json::from_slice(&output).unwrap())
}
