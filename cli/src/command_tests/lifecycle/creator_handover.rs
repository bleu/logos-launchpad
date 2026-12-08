use std::{io::Write, path::Path};

use clap::{Parser, error::ErrorKind};
use common::{HashType, block::TransactionReceipt, transaction::LeeTransaction};
use lee::{
    AccountId, Authority, SignedTransaction as _,
    signature::{PublicAccountSecret, public_account_id},
};
use lee_core::account::Actor;
use lez_compat_core::authority::Message as RoleInstruction;
use serde_json::Value;
use wallet::WalletSequencerClient;

use super::{
    Cli, FixtureTransport, PublicWriteWallet, SALT, curve_sale, curve_state,
    fee_collection_fixture, funded_lbp_sale, id, launchpad_transport, run_cli, test_wallet,
};

#[tokio::test]
async fn creator_handover_uses_independent_signers_for_the_saved_role() {
    let (mut node, role, creator) = handover_fixture();
    let nominee_key = PublicAccountSecret::new([2; 32]);
    let nominee = public_account_id(&nominee_key);
    node.save(
        Actor::native_balance(nominee),
        lee_core::native_token::encode_balance(1_000_000_000).into_inner(),
    );
    let (creator_arg, nominee_arg) = (creator.to_string(), nominee.to_string());
    let nominate = ["--creator", &creator_arg, "--nominee", &nominee_arg];
    let cancel = ["--creator", &creator_arg, "--cancel"];
    let accept = ["--nominee", &nominee_arg];

    let (_home, path, wallet, _) = test_wallet(&node);
    let (code, result) =
        run_handover(wallet, "accept-creator", &path, &accept, &mut Vec::new()).await;
    assert_eq!(code, 1, "{result}");
    assert_eq!(
        result["error"]["category"],
        "public_signing_key_unavailable"
    );
    assert_eq!(node.sent_count(), 0);

    for (index, flags, next) in [
        (41, &nominate[..], nominee),
        (43, &cancel[..], AccountId::default()),
        (44, &nominate[..], nominee),
    ] {
        let hash = HashType([index; 32]);
        node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
        let (_home, path, wallet, _) = test_wallet(&node);
        assert!(wallet.get_account_initial_key(nominee).is_none());
        let (code, result) =
            run_handover(wallet, "nominate-creator", &path, flags, &mut Vec::new()).await;
        assert_handover_receipt(code, &result, hash);
        assert_handover_transaction(
            &node,
            hash,
            creator,
            role,
            RoleInstruction::Nominate {
                role: role.account_id,
                next,
            },
        )
        .await;
    }

    let accept_hash = HashType([45; 32]);
    node.acknowledge(accept_hash, Some(TransactionReceipt::EXEMPT));
    let (_home, path, mut wallet, _) = test_wallet(&node);
    let key_chain = wallet.storage_mut().key_chain_mut();
    key_chain.remove_imported_public_account(&creator);
    key_chain.add_imported_public_account(nominee_key);
    assert!(wallet.get_account_initial_key(creator).is_none());
    let (code, result) =
        run_handover(wallet, "accept-creator", &path, &accept, &mut Vec::new()).await;
    assert_handover_receipt(code, &result, accept_hash);
    assert_handover_transaction(
        &node,
        accept_hash,
        nominee,
        role,
        RoleInstruction::Accept {
            role: role.account_id,
            pda_seed: None,
        },
    )
    .await;
    assert_eq!(node.sent_count(), 4);
}

#[tokio::test(start_paused = true)]
async fn pending_creator_nomination_reports_the_hash_and_recovery_command() {
    let (mut node, _, creator) = handover_fixture();
    let hash = HashType([46; 32]);
    node.acknowledge(hash, None);
    let (_home, path, wallet, _) = test_wallet(&node);
    let mut errors = Vec::new();
    let (code, result) = run_handover(
        wallet,
        "nominate-creator",
        &path,
        &[
            "--creator",
            &creator.to_string(),
            "--nominee",
            &id(22).to_string(),
        ],
        &mut errors,
    )
    .await;
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "pending");
    assert_eq!(result["submission"], "acknowledged");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    assert_eq!(result["executed_transaction_hashes"], serde_json::json!([]));
    assert!(
        String::from_utf8(errors)
            .unwrap()
            .contains(&format!("launchpad tx-status {hash}"))
    );
    assert_eq!(node.sent_count(), 1);
}

#[tokio::test]
async fn creator_handover_rejects_unfunded_curve_and_lbp_sales_without_sending() {
    let (curve_node, _, _) = handover_fixture();
    let sale = curve_sale();
    let address = factory_core::compute_factory_pda(sale.namespace, sale.factory_program_id, SALT);
    curve_node.save_live(
        Actor::new(address, sale.factory_program_id),
        borsh::to_vec(&curve_state(sale)).unwrap(),
    );
    let (lbp_node, _, _) = funded_lbp_sale(false);
    for (node, category) in [
        (curve_node, "pool_funding_pending"),
        (lbp_node, "sale_engine_mismatch"),
    ] {
        let (_home, path, wallet, signer) = test_wallet(&node);
        let (code, result) = run_handover(
            wallet,
            "accept-creator",
            &path,
            &["--nominee", &signer.to_string()],
            &mut Vec::new(),
        )
        .await;
        assert_eq!(code, 1, "{result}");
        assert_eq!(result["error"]["category"], category);
        assert_eq!(node.sent_count(), 0);
    }
}

#[test]
fn creator_nomination_requires_a_nonzero_nominee_or_explicit_cancellation() {
    let creator = id(18).to_string();
    let nominee = id(22).to_string();
    let zero = AccountId::default().to_string();
    for (extra, kind) in [
        (vec![], ErrorKind::MissingRequiredArgument),
        (
            vec!["--nominee", &nominee, "--cancel"],
            ErrorKind::ArgumentConflict,
        ),
        (vec!["--nominee", &zero], ErrorKind::ValueValidation),
    ] {
        let flags = ["--creator", &creator]
            .into_iter()
            .chain(extra)
            .collect::<Vec<_>>();
        let error =
            parse_handover("nominate-creator", Path::new("authority.elf"), &flags).unwrap_err();
        assert_eq!(error.kind(), kind, "{error}");
    }
    let error = parse_handover(
        "accept-creator",
        Path::new("authority.elf"),
        &["--nominee", &zero],
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ValueValidation, "{error}");
}

fn handover_fixture() -> (FixtureTransport, Actor, AccountId) {
    let (mut node, [address, _]) = fee_collection_fixture();
    let sale = curve_sale();
    let factory = Actor::new(address, sale.factory_program_id);
    let program = curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID;
    let role = Actor::new(curve_state(sale).creator_role_id, program);
    let creator = public_account_id(&PublicAccountSecret::new([1; 32]));
    node.deploy(program, programs::clock().id());
    node.save(
        role,
        launchpad_transport::creator_role_state(role, factory, creator),
    );
    (node, role, creator)
}

fn parse_handover(command: &str, path: &Path, flags: &[&str]) -> Result<Cli, clap::Error> {
    let sale = curve_sale();
    Cli::try_parse_from(
        [
            "launchpad",
            "--json",
            "--namespace",
            &sale.namespace.to_string(),
            command,
            "--factory-program-account",
            &sale.factory_program_id.to_string(),
            "--launch-salt",
            &hex::encode(SALT),
            "--role-authority-program-path",
            path.to_str().unwrap(),
        ]
        .into_iter()
        .chain(flags.iter().copied()),
    )
}

async fn run_handover(
    wallet: PublicWriteWallet<FixtureTransport>,
    command: &str,
    path: &Path,
    flags: &[&str],
    errors: &mut impl Write,
) -> (u8, Value) {
    let cli = parse_handover(command, path, flags).unwrap();
    let mut output = Vec::new();
    let code = run_cli(
        cli,
        || panic!("creator handover uses the wallet"),
        || Ok(wallet),
        &mut output,
        errors,
    )
    .await
    .unwrap();
    (code, serde_json::from_slice(&output).unwrap())
}

fn assert_handover_receipt(code: u8, result: &Value, hash: HashType) {
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert_eq!(result["submission"], "acknowledged");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    assert_eq!(
        result["executed_transaction_hashes"],
        serde_json::json!([hex::encode(hash)])
    );
    assert_eq!(result["launch_salt"], hex::encode(SALT));
    assert_eq!(result["authority_holders"], serde_json::json!([]));
}

async fn assert_handover_transaction(
    node: &FixtureTransport,
    hash: HashType,
    signer: AccountId,
    role: Actor,
    instruction: RoleInstruction,
) {
    let (LeeTransaction::Public(tx), _) = node.get_transaction(hash).await.unwrap().unwrap() else {
        panic!("expected a public transaction");
    };
    assert_eq!(tx.check_stateless().unwrap(), [signer]);
    let seat = Actor::new(signer, role.program_account_id);
    let message = tx.message();
    assert_eq!(
        message.public_context.actors,
        [(seat, Authority::Signer), (role, Authority::None)].into()
    );
    assert_eq!(message.execution.root.to, seat);
    assert_eq!(
        borsh::from_slice::<RoleInstruction>(&message.execution.root.message).unwrap(),
        instruction
    );
}
