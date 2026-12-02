use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};

use clap::Parser;
use common::block::TransactionReceipt;
use launchpad_client::{PublicWriteWallet, WriteTransport};
use lee::signature::{PublicAccountSecret, initial_key, public_account_id};
use lee_core::account::Actor;
use serde_json::Value;

use super::run_command as run_cli;
use super::{
    id,
    launchpad_transport::{self, FixtureTransport},
};
use crate::args::Cli;

use ConfigureDeployment::{Clock, HeaderOnly, Missing, MissingSegments};

#[tokio::test(start_paused = true)]
async fn configure_reports_pending_with_the_acknowledged_hash() {
    let hash = common::HashType([21; 32]);
    let mut transport = FixtureTransport::default();
    transport.acknowledge(hash, None);
    let (code, result) = run_configure(transport.clone(), HeaderOnly).await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "pending");
    assert_eq!(result["submission"], "acknowledged");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    assert_eq!(transport.sent_count(), 1);
}

#[tokio::test]
async fn configure_reports_pending_when_receipt_lookup_fails() {
    let hash = common::HashType([24; 32]);
    let mut transport = FixtureTransport::default();
    transport.acknowledge(hash, None);
    transport.fail_receipt_lookup();
    let (code, result) = run_configure(transport.clone(), HeaderOnly).await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "pending");
    assert_eq!(result["submission"], "acknowledged");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    assert_eq!(transport.sent_count(), 1);
}

#[tokio::test]
async fn configure_reports_unknown_submission_when_the_node_does_not_reply() {
    let mut transport = FixtureTransport::default();
    transport.lose_send_response();
    let (code, result) = run_configure(transport.clone(), HeaderOnly).await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "pending");
    assert_eq!(result["submission"], "unknown");
    assert!(
        result["transaction_hash"]
            .as_str()
            .unwrap()
            .parse::<common::HashType>()
            .is_ok()
    );
    assert_eq!(transport.sent_count(), 1);
}

#[derive(Clone, Default)]
pub(super) struct Progress(Arc<Mutex<ProgressBuffer>>);

impl Progress {
    pub(super) fn flushed(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().flushed.clone()).unwrap()
    }
}

#[derive(Default)]
struct ProgressBuffer {
    pending: Vec<u8>,
    flushed: Vec<u8>,
}

impl Write for Progress {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().pending.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut buffer = self.0.lock().unwrap();
        let pending = std::mem::take(&mut buffer.pending);
        buffer.flushed.extend(pending);
        Ok(())
    }
}

#[tokio::test]
async fn configure_flushes_the_signed_hash_before_the_node_loses_the_reply() {
    let mut transport = FixtureTransport::default();
    let (code, result, hash) = configure_with_lost_reply(&mut transport, None).await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "pending");
    assert_eq!(result["submission"], "unknown");
    assert_eq!(result["transaction_hash"], hash);
    assert_eq!(transport.sent_count(), 1);
}

pub(super) async fn configure_with_lost_reply(
    transport: &mut FixtureTransport,
    receipt: Option<TransactionReceipt>,
) -> (u8, Value, String) {
    let progress = Progress::default();
    let at_node = progress.clone();
    transport.accept_and_lose_reply(receipt, move |hash| {
        assert_eq!(
            std::str::from_utf8(&at_node.0.lock().unwrap().flushed).unwrap(),
            format!("signed tx_hash={}\n", hex::encode(hash))
        );
    });

    let (code, result) = run_configure_with_transport(transport.clone(), HeaderOnly, |node| {
        crate::public_write_transport(node, progress.clone())
    })
    .await;
    let flushed = &progress.0.lock().unwrap().flushed;
    let hash = std::str::from_utf8(flushed)
        .unwrap()
        .strip_prefix("signed tx_hash=")
        .unwrap()
        .trim_end()
        .to_owned();
    (code, result, hash)
}

#[tokio::test]
async fn configure_does_not_send_when_the_hash_cannot_be_written() {
    assert_hash_output_failure(BrokenProgress::Write).await;
}

#[tokio::test]
async fn configure_does_not_send_when_the_hash_cannot_be_flushed() {
    assert_hash_output_failure(BrokenProgress::Flush).await;
}

pub(super) enum BrokenProgress {
    Write,
    Flush,
}

impl Write for BrokenProgress {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Write => Err(io::ErrorKind::BrokenPipe.into()),
            Self::Flush => Ok(bytes.len()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Write => panic!("cannot flush a failed write"),
            Self::Flush => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
}

async fn assert_hash_output_failure(progress: BrokenProgress) {
    let mut transport = FixtureTransport::default();
    transport.lose_send_response();
    let (code, result) = run_configure_with_transport(transport.clone(), HeaderOnly, |node| {
        crate::public_write_transport(node, progress)
    })
    .await;
    assert_eq!(transport.sent_count(), 0);
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "preparation_failed");
    assert_eq!(result["submission"], "not_sent");
    assert!(result["transaction_hash"].is_null());
}

#[tokio::test]
async fn configure_reports_execution_after_a_successful_receipt() {
    let hash = common::HashType([22; 32]);
    let mut transport = FixtureTransport::default();
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (code, result) = run_configure(transport, HeaderOnly).await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(result["submission"], "acknowledged");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
}

#[tokio::test]
async fn configure_reports_a_reverted_receipt_as_failure() {
    let hash = common::HashType([23; 32]);
    let mut transport = FixtureTransport::default();
    transport.acknowledge(
        hash,
        Some(TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        }),
    );
    let (code, result) = run_configure(transport, HeaderOnly).await;
    assert_eq!(code, 1);
    assert_eq!(result["status"], "reverted");
    assert_eq!(result["submission"], "acknowledged");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
}

#[tokio::test]
async fn configure_reports_preparation_failure_without_sending() {
    let transport = FixtureTransport::default();
    let (code, result) = run_configure(transport.clone(), Missing).await;
    assert_eq!(code, 1);
    assert_eq!(result["status"], "preparation_failed");
    assert_eq!(result["submission"], "not_sent");
    assert!(result["transaction_hash"].is_null());
    assert_eq!(result["error"]["category"], "read_program_header");
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn configure_does_not_submit_when_zone_lookup_fails() {
    let mut transport = FixtureTransport::default();
    transport.fail_zone_lookup();
    let (code, result) = run_configure(transport.clone(), HeaderOnly).await;
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "preparation_failed");
    assert_eq!(result["submission"], "not_sent");
    assert!(result["transaction_hash"].is_null());
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn configure_reports_preparation_failure_when_wallet_cannot_load_program() {
    let transport = FixtureTransport::default();
    let (code, result) = run_configure(transport.clone(), MissingSegments).await;
    assert_eq!(transport.sent_count(), 0);
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "preparation_failed");
    assert_eq!(result["submission"], "not_sent");
    assert!(result["transaction_hash"].is_null());
}

#[tokio::test]
async fn configure_reports_simulation_rejection_without_sending() {
    let transport = FixtureTransport::default();
    let (code, result) = run_configure(transport.clone(), Clock).await;
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "rejected");
    assert_eq!(result["submission"], "not_sent");
    assert!(result["transaction_hash"].is_null());
    assert_eq!(transport.sent_count(), 0);
}

enum ConfigureDeployment {
    Missing,
    HeaderOnly,
    MissingSegments,
    Clock,
}

async fn run_configure(
    transport: FixtureTransport,
    deployment: ConfigureDeployment,
) -> (u8, Value) {
    run_configure_with_transport(transport, deployment, WriteTransport::new).await
}

async fn run_configure_with_transport(
    mut transport: FixtureTransport,
    deployment: ConfigureDeployment,
    wrap: impl FnOnce(FixtureTransport) -> WriteTransport<FixtureTransport>,
) -> (u8, Value) {
    let program = programs::clock();
    let program_account = id(7);
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("curve.elf");
    std::fs::write(&path, program.elf()).unwrap();
    match deployment {
        Missing => {}
        HeaderOnly | MissingSegments => transport.deploy(program_account, program.id()),
        Clock => {
            use lee_core::program::PROGRAM_LOADER_ACCOUNT_ID;
            use program_loader_core::{LoaderActorState, MAX_SEGMENT_DATA_LEN, ProgramSegment};

            let elf = program.user_elf().unwrap();
            let chunks = elf.chunks(MAX_SEGMENT_DATA_LEN);
            let segment_id = |index: usize| id(77 + u8::try_from(index).unwrap());
            let count = chunks.len();
            for (index, bytes) in chunks.enumerate() {
                transport.save(
                    Actor::new(segment_id(index), PROGRAM_LOADER_ACCOUNT_ID),
                    ProgramSegment {
                        bytecode: bytes.to_vec(),
                        next_segment: (index + 1 < count).then(|| segment_id(index + 1)),
                    }
                    .to_loader_actor_state(),
                );
            }
            // The wallet loads all declared programs before it runs the root actor.
            transport.deploy(curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID, program.id());
            transport.deploy(program_account, program.id());
        }
    }
    let (mut wallet, signer) = launchpad_transport::write_wallet(home.path(), transport, wrap);
    if matches!(deployment, Clock | MissingSegments) {
        wallet.set_fee_params(wallet::FeeParams::default());
    }
    let cli = Cli::try_parse_from([
        "launchpad",
        "--namespace",
        &signer.to_string(),
        "--json",
        "configure",
        "--treasury",
        &id(4).to_string(),
        "--curve-program-path",
        path.to_str().unwrap(),
        "--curve-program-account",
        &program_account.to_string(),
    ])
    .unwrap();
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let code = run_cli(
        cli,
        || -> eyre::Result<FixtureTransport> { panic!("configure uses the wallet") },
        || Ok(wallet),
        &mut output,
        &mut errors,
    )
    .await
    .unwrap();
    assert!(errors.is_empty());
    (code, serde_json::from_slice(&output).unwrap())
}

async fn run_namespace_write(
    mut transport: FixtureTransport,
    command: &str,
    args: &[&str],
) -> (u8, Value) {
    let program = programs::clock();
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("curve.elf");
    std::fs::write(&path, program.elf()).unwrap();
    transport.deploy(id(7), program.id());
    let (wallet, admin) =
        launchpad_transport::write_wallet(home.path(), transport, WriteTransport::new);
    let cli =
        parse_namespace_write(command, args, &admin.to_string(), path.to_str().unwrap()).unwrap();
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
    (code, serde_json::from_slice(&output).unwrap())
}

fn parse_namespace_write(
    command: &str,
    args: &[&str],
    admin: &str,
    path: &str,
) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(
        [
            "launchpad",
            "--namespace",
            &id(8).to_string(),
            "--json",
            command,
            "--admin",
            admin,
            "--curve-program-path",
            path,
            "--curve-program-account",
            &id(7).to_string(),
        ]
        .into_iter()
        .chain(args.iter().copied()),
    )
}

async fn submitted_namespace_message(
    transport: &FixtureTransport,
    hash: common::HashType,
) -> curve_core::Message {
    use wallet::WalletSequencerClient;

    let (tx, _) = transport.get_transaction(hash).await.unwrap().unwrap();
    let (_, bytes) = tx.public_call().unwrap();
    borsh::from_slice(bytes).unwrap()
}

#[tokio::test]
async fn update_fee_accepts_a_rate_without_a_treasury() {
    let hash = common::HashType([25; 32]);
    let mut transport = FixtureTransport::default();
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (code, result) = run_namespace_write(
        transport.clone(),
        "update-fee",
        &["--protocol-fee-bps", "125"],
    )
    .await;

    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    assert!(matches!(
        submitted_namespace_message(&transport, hash).await,
        curve_core::Message::UpdateFee { namespace, protocol_fee_bps: 125 } if namespace == id(8)
    ));
}

#[tokio::test]
async fn update_treasury_accepts_an_account_without_a_fee_rate() {
    let hash = common::HashType([26; 32]);
    let mut transport = FixtureTransport::default();
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (code, result) = run_namespace_write(
        transport.clone(),
        "update-treasury",
        &["--treasury", &id(4).to_string()],
    )
    .await;

    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    assert!(matches!(
        submitted_namespace_message(&transport, hash).await,
        curve_core::Message::UpdateTreasury { namespace, treasury }
            if namespace == id(8) && treasury == id(4)
    ));
}

#[tokio::test]
async fn fee_and_treasury_updates_report_reverted_receipts_as_failure() {
    use common::{HashType, block::TransactionReceipt};

    let treasury = id(4).to_string();
    let hash = HashType([30; 32]);
    let reverted = TransactionReceipt {
        success: false,
        ..TransactionReceipt::EXEMPT
    };
    for (command, args) in [
        ("update-fee", ["--protocol-fee-bps", "125"]),
        ("update-treasury", ["--treasury", treasury.as_str()]),
    ] {
        let mut transport = FixtureTransport::default();
        transport.acknowledge(hash, Some(reverted));
        let (code, result) = run_namespace_write(transport.clone(), command, &args).await;

        assert_eq!(code, 1, "{command}: {result}");
        assert_eq!(result["status"], "reverted");
        assert_eq!(result["submission"], "acknowledged");
        assert_eq!(result["transaction_hash"], hex::encode(hash));
        assert_eq!(transport.sent_count(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn transfer_admin_needs_only_the_current_key_and_names_the_successor_after_execution() {
    use lee::{SignedTransaction as _, V03State, authenticate_transaction_at_head};
    use wallet::WalletSequencerClient;

    let hash = common::HashType([27; 32]);
    let reverted = TransactionReceipt {
        success: false,
        ..TransactionReceipt::EXEMPT
    };
    for (receipt, status, exit) in [
        (None, "pending", 3),
        (Some(reverted), "reverted", 1),
        (Some(TransactionReceipt::EXEMPT), "executed", 0),
    ] {
        let mut transport = FixtureTransport::default();
        transport.acknowledge(hash, receipt);
        let key = PublicAccountSecret::new([2; 32]);
        let new_admin = public_account_id(&key).to_string();
        let (code, result) = run_namespace_write(
            transport.clone(),
            "transfer-admin",
            &[
                "--new-admin",
                &new_admin,
                "--new-admin-initial-key",
                &initial_key(&key).to_string(),
            ],
        )
        .await;

        assert_eq!(code, exit, "{result}");
        assert_eq!(result["status"], status);
        assert_eq!(result["transaction_hash"], hex::encode(hash));
        if exit == 0 {
            assert_eq!(result["authority_holders"], serde_json::json!([new_admin]));
            let (tx, _) = transport.get_transaction(hash).await.unwrap().unwrap();
            let common::transaction::LeeTransaction::Public(tx) = tx else {
                panic!("expected a public transaction");
            };
            let admin = public_account_id(&PublicAccountSecret::new([1; 32]));
            assert_eq!(tx.check_stateless().unwrap(), [admin]);
            let head = V03State::new().with_zone(launchpad_transport::TEST_ZONE);
            authenticate_transaction_at_head(&tx, &head, |_, _| None).unwrap();
        } else {
            assert!(result.get("authority_holders").is_none(), "{result}");
        }
        assert_eq!(transport.sent_count(), 1);
    }
}

#[test]
fn transfer_admin_requires_a_hex_initial_key_descriptor() {
    use clap::error::ErrorKind;

    let new_admin = id(9).to_string();
    for (descriptor, expected) in [
        (None, ErrorKind::MissingRequiredArgument),
        (Some("xx"), ErrorKind::ValueValidation),
    ] {
        let mut args = vec!["--new-admin", new_admin.as_str()];
        if let Some(descriptor) = descriptor {
            args.extend(["--new-admin-initial-key", descriptor]);
        }
        let error = parse_namespace_write("transfer-admin", &args, &id(1).to_string(), "curve.elf")
            .unwrap_err();
        assert_eq!(error.kind(), expected);
        assert!(error.to_string().contains("--new-admin-initial-key"));
    }
}

#[tokio::test]
async fn transfer_admin_rejects_a_mismatched_initial_key_without_sending() {
    let mut transport = FixtureTransport::default();
    transport.acknowledge(common::HashType([27; 32]), Some(TransactionReceipt::EXEMPT));
    let key = initial_key(&PublicAccountSecret::new([2; 32])).to_string();
    let (code, result) = run_namespace_write(
        transport.clone(),
        "transfer-admin",
        &[
            "--new-admin",
            &id(9).to_string(),
            "--new-admin-initial-key",
            &key,
        ],
    )
    .await;

    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "preparation_failed");
    assert_eq!(result["submission"], "not_sent");
    assert_eq!(result["error"]["category"], "invalid_admin_initial_key");
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn renounce_admin_requires_confirmation_before_opening_the_wallet() {
    let home = tempfile::tempdir().unwrap();
    let missing = home.path().join("missing.elf");
    let cli = Cli::try_parse_from([
        "launchpad",
        "--namespace",
        &id(8).to_string(),
        "--json",
        "renounce-admin",
        "--admin",
        &id(1).to_string(),
        "--curve-program-path",
        missing.to_str().unwrap(),
        "--curve-program-account",
        &id(7).to_string(),
    ])
    .unwrap();
    let mut output = Vec::new();
    let code = run_cli(
        cli,
        || -> eyre::Result<FixtureTransport> { panic!("must not connect without confirmation") },
        || -> eyre::Result<PublicWriteWallet<FixtureTransport>> {
            panic!("must not open a wallet without confirmation")
        },
        &mut output,
        &mut Vec::new(),
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "preparation_failed");
    assert_eq!(result["submission"], "not_sent");
    let message = result["error"]["message"].as_str().unwrap();
    assert!(message.contains("permanently"), "{message}");
    assert!(message.contains("--confirm-renounce"), "{message}");
}

#[tokio::test]
async fn confirmed_renunciation_reports_the_execution_result_on_each_call() {
    use common::{HashType, block::TransactionReceipt};

    let mut transport = FixtureTransport::default();
    let reverted = TransactionReceipt {
        success: false,
        ..TransactionReceipt::EXEMPT
    };
    for (index, receipt, status, exit) in [
        (28, TransactionReceipt::EXEMPT, "executed", 0),
        (29, reverted, "reverted", 1),
    ] {
        let hash = HashType([index; 32]);
        transport.acknowledge(hash, Some(receipt));
        let (code, result) =
            run_namespace_write(transport.clone(), "renounce-admin", &["--confirm-renounce"]).await;

        assert_eq!(code, exit, "{result}");
        assert_eq!(result["status"], status);
        assert_eq!(result["transaction_hash"], hex::encode(hash));
    }
    assert_eq!(transport.sent_count(), 2);
}
