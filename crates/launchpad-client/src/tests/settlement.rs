use factory_core::SettlementStage;
use lee::AccountId;
use lee_core::account::Actor;

use crate::curve::factory_pool_addresses;
use crate::{
    build_claim_creator_allocation_invocation, build_collect_fees_invocation,
    build_withdraw_factory_proceeds_invocation,
};
use curve_core::token_custody::{holding_address, token_actor};

use super::fixtures::{CURVE_PROGRAM_ID, FACTORY_PROGRAM_ID, sale, valid_factory_state};

#[test]
fn settlement_admits_escrow_and_current_creator_and_treasury_holdings() {
    let creator = AccountId::new([9; 32]);
    let treasury = AccountId::new([10; 32]);
    let recipient = AccountId::new([17; 32]);
    let call = build_withdraw_factory_proceeds_invocation(sale(), creator, treasury, recipient, 0);
    let a = factory_pool_addresses(sale());
    let mentions = call.account_mentions();
    for account in [
        a.creator_escrow,
        holding_address(creator, sale().collateral_definition),
        holding_address(treasury, sale().collateral_definition),
        holding_address(recipient, sale().collateral_definition),
    ] {
        let mention = mentions
            .iter()
            .find(|m| m.actor().account_id == account)
            .unwrap();
        assert!(!mention.authorizes);
        assert!(matches!(
            &mention.identity,
            wallet::AccountIdentity::PublicPda { .. }
        ));
    }
}

#[test]
fn allocation_claim_admits_the_creator_output_holding() {
    let creator = AccountId::new([9; 32]);
    let call = build_claim_creator_allocation_invocation(sale(), creator, 0);
    let holding = holding_address(creator, factory_pool_addresses(sale()).token_definition);
    assert!(
        call.account_mentions()
            .iter()
            .any(|m| m.actor().account_id == holding
                && !m.authorizes
                && matches!(m.identity, wallet::AccountIdentity::PublicPda { .. }))
    );
}

#[test]
fn creator_claim_uses_factory_escrow_and_derived_recipient_ata() {
    let creator = AccountId::new([9; 32]);
    let a = factory_pool_addresses(sale());
    let call = build_claim_creator_allocation_invocation(sale(), creator, 0);
    assert_eq!(call.destination, Actor::new(a.factory, FACTORY_PROGRAM_ID));
    assert_eq!(
        call.signer_grants(),
        [Actor::new(
            creator,
            curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID
        )]
    );
    assert!(call.actors.contains(&token_actor(holding_address(
        a.creator_escrow,
        a.token_definition
    ))));
    assert!(
        call.actors
            .contains(&token_actor(holding_address(creator, a.token_definition)))
    );
}

#[test]
fn saved_settlement_stages_identify_completed_manual_work() {
    for (stage, complete) in [
        (SettlementStage::Complete, true),
        (SettlementStage::Graduated, true),
        (SettlementStage::Unstarted, false),
        (SettlementStage::Ready, false),
        (
            SettlementStage::Withdrawn {
                unsold: 0,
                collateral_due: 0,
            },
            false,
        ),
        (
            SettlementStage::HookReady {
                unsold: 0,
                collateral_due: 0,
            },
            false,
        ),
    ] {
        let mut state = valid_factory_state(sale());
        state.settlement_stage = stage;
        assert_eq!(
            state.settlement_stage.is_manual_settlement_complete(),
            complete,
            "{stage:?}"
        );
    }
}

#[test]
fn settlement_builders_use_factory_actor_and_creator_signature() {
    let creator = AccountId::new([9; 32]);
    let claim = build_claim_creator_allocation_invocation(sale(), creator, 0);
    let withdrawal = build_withdraw_factory_proceeds_invocation(
        sale(),
        creator,
        AccountId::new([4; 32]),
        AccountId::default(),
        0,
    );
    assert_eq!(claim.destination, withdrawal.destination);
    assert_eq!(
        claim.signer_grants(),
        [Actor::new(
            creator,
            curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID
        )]
    );
    assert_eq!(
        withdrawal.signer_grants(),
        [Actor::new(
            creator,
            curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID
        )]
    );
}

#[test]
fn collection_is_unsigned_and_factory_withdrawal_removes_duplicate_treasury_ata() {
    let creator = AccountId::new([2; 32]);
    let pool = AccountId::new([4; 32]);
    let collection = build_collect_fees_invocation(
        sale().namespace,
        CURVE_PROGRAM_ID,
        pool,
        sale().collateral_definition,
        creator,
        AccountId::new([17; 32]),
    );
    assert!(collection.actors.contains(&token_actor(holding_address(
        AccountId::new([17; 32]),
        sale().collateral_definition
    ))));
    assert!(collection.signer_grants().is_empty());
    assert_eq!(collection.destination, Actor::new(pool, CURVE_PROGRAM_ID));
    assert!(collection.actors.contains(&token_actor(holding_address(
        creator,
        sale().collateral_definition
    ))));
    let withdrawal =
        build_withdraw_factory_proceeds_invocation(sale(), creator, creator, creator, 0);
    assert_eq!(
        withdrawal.actors.len(),
        withdrawal
            .actors
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
    );
}

#[test]
fn collection_builder_omits_the_treasury_when_it_is_the_pool_vault() {
    let pool = AccountId::new([4; 32]);
    let call = build_collect_fees_invocation(
        sale().namespace,
        CURVE_PROGRAM_ID,
        pool,
        sale().collateral_definition,
        pool,
        AccountId::default(),
    );
    assert_eq!(
        call.actors.len(),
        call.actors
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
    );
    assert!(call.signer_grants().is_empty());
    assert_eq!(call.instruction, curve_core::Message::CollectFees);
}

#[test]
fn factory_withdrawal_routes_reserves_through_factory_policy() {
    let creator = AccountId::new([9; 32]);
    let a = factory_pool_addresses(sale());
    let call = build_withdraw_factory_proceeds_invocation(
        sale(),
        creator,
        AccountId::new([4; 32]),
        AccountId::default(),
        0,
    );
    assert_eq!(call.destination, Actor::new(a.factory, FACTORY_PROGRAM_ID));
    assert_eq!(
        call.signer_grants(),
        [Actor::new(
            creator,
            curve_core::AUTHORITY_PROGRAM_ACCOUNT_ID
        )]
    );
    assert_eq!(
        call.instruction,
        factory_core::Message::WithdrawFactoryProceeds { creator, now: 0 }
    );
}
