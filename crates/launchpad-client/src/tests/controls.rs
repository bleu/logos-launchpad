use common::{HashType, block::TransactionReceipt, transaction::LeeTransaction};
use lee::{AccountId, SignedTransaction as _};
use lee_core::{account::Actor, execution_state::Authority};
use lez_compat_core::authority::Message as RoleInstruction;
use wallet::WalletSequencerClient;

use crate::curve::factory_pool_addresses;
use crate::{
    ClientError, CreatorHandoverAction, WriteTransport, build_close_factory_sale_invocation,
    build_close_lbp_sale_invocation, build_set_factory_paused_invocation,
    build_set_lbp_paused_invocation, submit_creator_handover,
};

use super::{
    fixtures::{lbp_sale, matching_factory_pool, sale, valid_factory_state},
    launchpad_transport::{FixtureTransport, creator_role_state, write_wallet},
};

#[test]
fn sale_controls_grant_pause_to_namespace_emergency_authority_and_close_to_creator() {
    let creator = AccountId::new([9; 32]);
    let emergency_authority = AccountId::new([19; 32]);
    let curve = build_set_factory_paused_invocation(sale(), emergency_authority, true);
    let lbp = build_set_lbp_paused_invocation(lbp_sale(), emergency_authority, true);
    for (call, close, namespace, salt, factory_program, engine, namespace_program, role) in [
        (
            &curve,
            build_close_factory_sale_invocation(sale(), creator),
            sale().namespace,
            sale().launch_salt,
            sale().factory_program_id,
            sale().curve_program_id,
            sale().curve_program_id,
            factory_core::compute_curve_creator_role_pda(
                sale().namespace,
                sale().factory_program_id,
                sale().launch_salt,
            ),
        ),
        (
            &lbp,
            build_close_lbp_sale_invocation(lbp_sale(), creator),
            lbp_sale().namespace,
            lbp_sale().launch_salt,
            lbp_sale().factory_program_id,
            lbp_sale().lbp_program_id,
            lbp_sale().namespace_program_id,
            factory_core::compute_creator_role_pda(
                lbp_sale().namespace,
                lbp_sale().factory_program_id,
                lbp_sale().launch_salt,
            ),
        ),
    ] {
        let factory = factory_core::compute_factory_pda(namespace, factory_program, salt);
        assert_eq!(call.destination, Actor::new(factory, factory_program));
        assert_eq!(
            close.signer_grants(),
            [Actor::new(
                creator,
                curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID
            )]
        );
        assert_eq!(
            call.signer_grants(),
            [Actor::new(emergency_authority, namespace_program)]
        );
        assert_eq!(
            call.instruction,
            factory_core::Message::SetPaused {
                emergency_authority,
                paused: true
            }
        );
        assert_eq!(
            close.instruction,
            factory_core::Message::CloseSale { creator }
        );
        assert_eq!(close.destination, call.destination);
        let role = Actor::new(role, curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID);
        assert!(!call.actors.contains(&role));
        let config = Actor::new(
            curve_core::compute_config_pda(namespace, namespace_program),
            namespace_program,
        );
        let relay = Actor::new(factory, engine);
        for (invocation, actor) in [
            (call, config),
            (call, relay),
            (&close, relay),
            (&close, role),
        ] {
            assert!(
                invocation
                    .account_mentions()
                    .iter()
                    .any(|mention| mention.actor() == actor
                        && !mention.authorizes
                        && matches!(mention.identity, wallet::AccountIdentity::PublicPda { .. }))
            );
        }
    }
}

#[tokio::test]
async fn creator_handover_uses_only_the_key_for_each_step() {
    let sale = sale();
    let state = valid_factory_state(sale);
    let factory = Actor::new(
        factory_pool_addresses(sale).factory,
        sale.factory_program_id,
    );
    let pool = Actor::new(state.pool_id, sale.curve_program_id);
    let role_program = curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID;
    let role = Actor::new(state.creator_role_id, role_program);
    let image = programs::clock();
    let other = AccountId::new([73; 32]);

    for nominate in [true, false] {
        let mut transport = FixtureTransport::default();
        transport.deploy(role_program, image.id());
        transport.save(factory, borsh::to_vec(&state).unwrap());
        transport.save(pool, borsh::to_vec(&matching_factory_pool(&state)).unwrap());
        let home = tempfile::tempdir().unwrap();
        let (wallet, signer) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let submit = |action| {
            submit_creator_handover(
                &wallet,
                sale.factory_program_id,
                sale.namespace,
                sale.launch_salt,
                &image,
                action,
            )
        };
        assert!(wallet.get_account_initial_key(other).is_none());
        transport.save_live(
            role,
            creator_role_state(role, factory, if nominate { signer } else { other }),
        );
        assert!(matches!(
            submit(CreatorHandoverAction::Accept { nominee: other }).await,
            Err(ClientError::PublicSigningKeyUnavailable(id)) if id == other
        ));
        let (action, message) = if nominate {
            (
                CreatorHandoverAction::Nominate {
                    creator: signer,
                    next: other,
                },
                RoleInstruction::Nominate {
                    role: role.account_id,
                    next: other,
                },
            )
        } else {
            (
                CreatorHandoverAction::Accept { nominee: signer },
                RoleInstruction::Accept {
                    role: role.account_id,
                    pda_seed: None,
                },
            )
        };
        let hash = HashType([44; 32]);
        transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
        assert_eq!(submit(action).await.unwrap(), hash);
        let Some((LeeTransaction::Public(tx), _)) = transport.get_transaction(hash).await.unwrap()
        else {
            panic!("expected a public handover transaction");
        };
        let seat = Actor::new(signer, role_program);
        assert_eq!(tx.check_stateless().unwrap(), [signer]);
        assert_eq!(tx.message().execution.root.to, seat);
        assert_eq!(
            tx.message().public_context.actors,
            [(seat, Authority::Signer), (role, Authority::None)].into(),
        );
        assert_eq!(
            borsh::from_slice::<RoleInstruction>(&tx.message().execution.root.message).unwrap(),
            message,
        );
        let mut unfunded = matching_factory_pool(&state);
        unfunded.funded = false;
        transport.save_live(pool, borsh::to_vec(&unfunded).unwrap());
        assert!(matches!(
            submit(action).await,
            Err(ClientError::PoolFundingPending)
        ));
        assert_eq!(transport.sent_count(), 1);
    }
}
