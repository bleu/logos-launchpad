use common::{HashType, block::TransactionReceipt, transaction::LeeTransaction};
use curve_core::Message;
use launchpad_client::{
    AdminHandover, ClientError, NamespaceAction, NamespaceHandoverAction, ProgramHandle,
    WriteTransport, load_curve_config, submit_namespace_action, submit_namespace_handover,
};
use lee::{
    AccountId, SignedTransaction as _, V03State, authenticate_transaction_at_head,
    signature::{PublicAccountSecret, public_account_id},
};
use lee_core::{account::Actor, execution_state::Authority};
use lez_compat_core::authority::Message as RoleInstruction;
use wallet::WalletSequencerClient;

#[allow(dead_code)]
#[path = "../../../verify/fixtures/launchpad_transport.rs"]
mod launchpad_transport;
use launchpad_transport::{FixtureTransport, TEST_ZONE, write_wallet};

fn deployment(transport: &mut FixtureTransport) -> ProgramHandle {
    let curve = ProgramHandle {
        account_id: AccountId::new([7; 32]),
        image: programs::clock(),
    };
    transport.deploy(curve.account_id, curve.image_id());
    curve
}

async fn submitted(transport: &FixtureTransport, hash: HashType) -> LeeTransaction {
    transport.get_transaction(hash).await.unwrap().unwrap().0
}

#[tokio::test]
async fn initialization_sends_the_namespace_settings_with_its_signer() {
    let mut transport = FixtureTransport::default();
    let curve = deployment(&mut transport);
    let hash = HashType([11; 32]);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, namespace) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let treasury = AccountId::new([4; 32]);

    let receipt = submit_namespace_action(
        &wallet,
        &curve,
        namespace,
        NamespaceAction::Initialize {
            protocol_fee_bps: 25,
            treasury,
        },
    )
    .await
    .unwrap();

    assert_eq!(receipt.transaction_hash, hash);
    let LeeTransaction::Public(tx) = submitted(&transport, hash).await else {
        panic!("expected a public transaction");
    };
    assert_eq!(tx.check_stateless().unwrap(), [namespace]);
    let root = &tx.message().execution.root;
    assert_eq!(root.to, Actor::new(namespace, curve.account_id));
    assert!(matches!(
        borsh::from_slice::<Message>(&root.message).unwrap(),
        Message::InitializeNamespace {
            namespace: saved_namespace,
            protocol_fee_bps: 25,
            treasury: saved_treasury,
        } if saved_namespace == namespace && saved_treasury == treasury
    ));
}

#[tokio::test]
async fn config_reads_use_saved_settings_and_reject_a_namespace_mismatch() {
    let mut transport = FixtureTransport::default();
    let curve = AccountId::new([7; 32]);
    let namespace = AccountId::new([5; 32]);
    let other_namespace = AccountId::new([6; 32]);
    let treasury = AccountId::new([4; 32]);
    let state = borsh::to_vec(&(
        *b"LZNSCONF",
        3_u16,
        namespace,
        175_u16,
        treasury,
        AccountId::new([3; 32]),
        false,
    ))
    .unwrap();
    for account_namespace in [namespace, other_namespace] {
        transport.save(
            Actor::new(
                curve_core::compute_config_pda(account_namespace, curve),
                curve,
            ),
            state.clone(),
        );
    }

    let config = load_curve_config(namespace, &transport, curve)
        .await
        .unwrap();
    assert_eq!(config.protocol_fee_bps, 175);
    assert_eq!(config.treasury, treasury);
    assert!(matches!(
        load_curve_config(other_namespace, &transport, curve).await,
        Err(ClientError::PoolSelectionMismatch)
    ));
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn fee_updates_send_only_the_requested_rate_even_when_repeated() {
    let mut transport = FixtureTransport::default();
    let curve = deployment(&mut transport);
    let hashes = [HashType([12; 32]), HashType([13; 32])];
    for hash in hashes {
        transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    }
    let home = tempfile::tempdir().unwrap();
    let (wallet, admin) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let namespace = AccountId::new([5; 32]);

    for hash in hashes {
        let receipt = submit_namespace_action(
            &wallet,
            &curve,
            namespace,
            NamespaceAction::UpdateFee {
                admin,
                protocol_fee_bps: 175,
            },
        )
        .await
        .unwrap();

        assert_eq!(receipt.transaction_hash, hash);
        let tx = submitted(&transport, hash).await;
        let (destination, bytes) = tx.public_call().unwrap();
        assert_eq!(destination, Actor::new(admin, curve.account_id));
        assert!(matches!(
            borsh::from_slice::<Message>(bytes).unwrap(),
            Message::UpdateFee { namespace: selected, protocol_fee_bps: 175 } if selected == namespace
        ));
    }
    assert_eq!(transport.sent_count(), 2);
}

#[tokio::test]
async fn treasury_updates_send_only_the_requested_destination() {
    let mut transport = FixtureTransport::default();
    let curve = deployment(&mut transport);
    let hash = HashType([14; 32]);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, admin) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let namespace = AccountId::new([5; 32]);
    let treasury = AccountId::new([6; 32]);

    let receipt = submit_namespace_action(
        &wallet,
        &curve,
        namespace,
        NamespaceAction::UpdateTreasury { admin, treasury },
    )
    .await
    .unwrap();

    assert_eq!(receipt.transaction_hash, hash);
    let tx = submitted(&transport, hash).await;
    let (destination, bytes) = tx.public_call().unwrap();
    assert_eq!(destination, Actor::new(admin, curve.account_id));
    assert!(matches!(
        borsh::from_slice::<Message>(bytes).unwrap(),
        Message::UpdateTreasury { namespace: selected, treasury: saved }
            if selected == namespace && saved == treasury
    ));
}

#[tokio::test]
async fn fee_and_treasury_updates_return_an_error_for_reverted_receipts() {
    let mut transport = FixtureTransport::default();
    let curve = deployment(&mut transport);
    let home = tempfile::tempdir().unwrap();
    let (wallet, admin) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let namespace = AccountId::new([5; 32]);
    let reverted = TransactionReceipt {
        success: false,
        ..TransactionReceipt::EXEMPT
    };
    for (hash, action) in [
        (
            HashType([17; 32]),
            NamespaceAction::UpdateFee {
                admin,
                protocol_fee_bps: 175,
            },
        ),
        (
            HashType([18; 32]),
            NamespaceAction::UpdateTreasury {
                admin,
                treasury: AccountId::new([6; 32]),
            },
        ),
    ] {
        transport.acknowledge(hash, Some(reverted));
        let result = submit_namespace_action(&wallet, &curve, namespace, action).await;
        assert!(
            matches!(result, Err(ClientError::PublicWriteReverted { hash: actual }) if actual == hash),
            "{action:?}: {result:?}"
        );
    }
    assert_eq!(transport.sent_count(), 2);
}

#[tokio::test]
async fn renunciation_sends_the_selected_namespace_with_the_admin_signature() {
    let mut transport = FixtureTransport::default();
    let curve = deployment(&mut transport);
    let hash = HashType([16; 32]);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, admin) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let namespace = AccountId::new([5; 32]);

    let receipt = submit_namespace_action(
        &wallet,
        &curve,
        namespace,
        NamespaceAction::RenounceAdmin { admin },
    )
    .await
    .unwrap();

    assert_eq!(receipt.transaction_hash, hash);
    assert_eq!(receipt.admin_handover, None);
    let LeeTransaction::Public(tx) = submitted(&transport, hash).await else {
        panic!("expected a public transaction");
    };
    assert_eq!(tx.check_stateless().unwrap(), [admin]);
    let root = &tx.message().execution.root;
    assert_eq!(root.to, Actor::new(admin, curve.account_id));
    assert!(matches!(
        borsh::from_slice::<Message>(&root.message).unwrap(),
        Message::RenounceAdmin { namespace: selected } if selected == namespace
    ));
}

#[tokio::test]
async fn each_handover_step_uses_only_its_own_signer_and_reports_its_outcome() {
    let program = curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID;
    let image = programs::clock();
    let namespace = AccountId::new([5; 32]);
    let curve = AccountId::new([7; 32]);
    let role = curve_core::compute_admin_role(namespace, curve);
    let role_actor = Actor::new(role, program);
    let mut transport = FixtureTransport::default();
    transport.deploy(program, image.id());
    transport.save(role_actor, vec![1]);
    let home = tempfile::tempdir().unwrap();
    let (wallet, signer) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let other = public_account_id(&PublicAccountSecret::new([2; 32]));
    assert!(wallet.get_account_initial_key(other).is_none());
    let head = V03State::new().with_zone(TEST_ZONE);
    let other_head = head.clone().with_zone([8; 32]);
    let zero = AccountId::default();

    for (index, action, outcome, message) in [
        (
            1,
            NamespaceHandoverAction::Nominate {
                admin: signer,
                next: other,
            },
            AdminHandover::Nominated { nominee: other },
            RoleInstruction::Nominate { role, next: other },
        ),
        (
            2,
            NamespaceHandoverAction::Nominate {
                admin: signer,
                next: zero,
            },
            AdminHandover::Cancelled,
            RoleInstruction::Nominate { role, next: zero },
        ),
        (
            3,
            NamespaceHandoverAction::Accept { nominee: signer },
            AdminHandover::Accepted { admin: signer },
            RoleInstruction::Accept {
                role,
                pda_seed: None,
            },
        ),
    ] {
        let hash = HashType([index; 32]);
        transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
        let receipt = submit_namespace_handover(&wallet, &image, namespace, curve, action)
            .await
            .unwrap();
        assert_eq!(receipt.transaction_hash, hash);
        assert_eq!(receipt.admin_handover, Some(outcome));

        let LeeTransaction::Public(tx) = submitted(&transport, hash).await else {
            panic!("expected a public transaction");
        };
        assert_eq!(tx.check_stateless().unwrap(), [signer]);
        authenticate_transaction_at_head(&tx, &head, |_, _| None).unwrap();
        assert!(authenticate_transaction_at_head(&tx, &other_head, |_, _| None).is_err());
        let seat = Actor::new(signer, program);
        assert_eq!(tx.message().execution.root.to, seat);
        assert_eq!(
            tx.message().public_context.actors,
            [(seat, Authority::Signer), (role_actor, Authority::None)].into(),
        );
        assert_eq!(
            borsh::from_slice::<RoleInstruction>(&tx.message().execution.root.message).unwrap(),
            message,
        );
    }
    assert_eq!(transport.sent_count(), 3);
}

#[tokio::test]
async fn acceptance_requires_the_nominees_key_before_it_can_send() {
    let image = programs::clock();
    let mut transport = FixtureTransport::default();
    transport.deploy(curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID, image.id());
    let home = tempfile::tempdir().unwrap();
    let (wallet, _) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let nominee = public_account_id(&PublicAccountSecret::new([2; 32]));
    let result = submit_namespace_handover(
        &wallet,
        &image,
        AccountId::new([5; 32]),
        AccountId::new([7; 32]),
        NamespaceHandoverAction::Accept { nominee },
    )
    .await;

    assert!(matches!(result, Err(ClientError::PublicSigningKeyUnavailable(id)) if id == nominee));
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn handover_rejects_an_unexpected_image_at_the_pinned_role_authority_account() {
    let image = programs::clock();
    let curve = AccountId::new([7; 32]);
    let mut transport = FixtureTransport::default();
    transport.deploy(curve, image.id());
    transport.deploy(curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID, [0; 8]);
    let home = tempfile::tempdir().unwrap();
    let (wallet, nominee) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let result = submit_namespace_handover(
        &wallet,
        &image,
        AccountId::new([5; 32]),
        curve,
        NamespaceHandoverAction::Accept { nominee },
    )
    .await;

    assert!(matches!(result, Err(ClientError::InvocationImageMismatch)));
    assert_eq!(transport.sent_count(), 0);
}
