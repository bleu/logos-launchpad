use super::{
    claim, closed_sale, finish_manual, manual, manual_events, pool_state, rejected, saved, supply,
};
use crate::fixture::{
    CURVE, FACTORY, FactoryFixture, SALT, TREASURY, balance, factory_fixture, holding_account, id,
    key,
};
use lee::AccountId;

fn set_holding(
    fixture: &mut FactoryFixture,
    owner: AccountId,
    definition: AccountId,
    stored_definition: AccountId,
    amount: u128,
) {
    fixture.state = fixture.state.clone().with_public_accounts([holding_account(
        owner,
        definition,
        stored_definition,
        amount,
    )]);
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn settlement_manual_credit_failure_is_atomic_and_retry_keeps_surplus() {
    let mut fixture = closed_sale(true);
    let collateral = fixture.collateral;
    manual(&mut fixture).unwrap();
    manual(&mut fixture).unwrap();
    let factory = fixture.factory;
    set_holding(&mut fixture, factory, collateral, collateral, 129);
    let creator = id(&key(48));
    let definition = fixture.definition;
    set_holding(&mut fixture, creator, collateral, definition, 1000);
    rejected(
        &mut fixture,
        manual,
        "account already holds another token state",
    );
    assert_eq!(balance(&fixture.state, creator, fixture.definition), 0);
    set_holding(&mut fixture, creator, collateral, collateral, 1000);
    finish_manual(&mut fixture);
    assert_eq!(balance(&fixture.state, creator, fixture.definition), 300);
    assert_eq!(balance(&fixture.state, creator, collateral), 1112);
    assert_eq!(balance(&fixture.state, factory, collateral), 17);
    assert_eq!(supply(&fixture), 450);
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn curve_funding_failure_rolls_back_creation_and_allows_same_create_retry() {
    let mut fixture = factory_fixture();
    let collateral = fixture.collateral;
    let creator = key(48);
    let create = factory_core::Message::CreateFactoryPool {
        buy_policy: curve_core::BuyPolicy::Open,
        pause_policy: curve_core::PausePolicy::Disabled,
        early_close_policy: curve_core::EarlyClosePolicy::Disabled,
        ending_policy: curve_core::EndingPolicy::Either,
        trade_mode: 0,
        sell_fee_bps: 0,
        per_block_token_limit: None,
        namespace: fixture.namespace,
        launch_salt: SALT,
        token_definition_id: fixture.definition,
        uri: "ipfs://recovery".into(),
        sale_reserve: 400,
        creator_allocation: 50,
        virtual_token_reserve: 1_000,
        virtual_collateral_reserve: 1_000,
        end_timestamp: Some(301),
        curve_program_id: CURVE,
        collateral_definition_id: collateral,
        creator: id(&creator),
        now: 1,
    };
    let pool = fixture.pool;
    let definition = fixture.definition;
    // The pool ATA can initialize, but funding requires an empty launch-token balance.
    set_holding(&mut fixture, pool, definition, definition, 1);
    rejected(
        &mut fixture,
        |fixture| fixture.call(&creator, create.clone()),
        "InvalidCustody",
    );
    rejected(
        &mut fixture,
        |fixture| {
            fixture.call(
                &creator,
                factory_core::Message::ContinueCreation {
                    creator: id(&creator),
                    now: 1,
                },
            )
        },
        "Unauthorized",
    );

    assert_eq!(balance(&fixture.state, id(&creator), definition), 450);
    set_holding(&mut fixture, pool, definition, definition, 0);
    fixture.call(&creator, create).unwrap();
    assert_eq!(balance(&fixture.state, id(&creator), definition), 0);
    let sale = saved(&fixture);
    assert_eq!(sale.creation_stage, factory_core::CreationStage::Active);
    assert!(pool_state(&fixture).funded);
    assert_eq!(balance(&fixture.state, fixture.factory, definition), 0);
    assert_eq!(balance(&fixture.state, pool, definition), 400);
    assert_eq!(balance(&fixture.state, pool, collateral), 0);
    assert_eq!(
        balance(&fixture.state, sale.creator_escrow_id, definition),
        50
    );
    assert_eq!(
        balance(
            &fixture.state,
            factory_core::compute_mint_pda(fixture.namespace, FACTORY, SALT),
            definition
        ),
        0
    );
    assert_eq!(supply(&fixture), 450);
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn settlement_reserve0_credit_failure_restores_fees_and_reserves() {
    let mut fixture = closed_sale(true);
    let collateral = fixture.collateral;
    manual(&mut fixture).unwrap();
    let factory = fixture.factory;
    let definition = fixture.definition;
    set_holding(&mut fixture, factory, definition, definition, u128::MAX);
    rejected(&mut fixture, manual, "balance overflow");
    assert_eq!(balance(&fixture.state, TREASURY, collateral), 0);
    assert_eq!(balance(&fixture.state, fixture.pool, definition), 300);
    set_holding(&mut fixture, factory, definition, definition, 0);
    manual(&mut fixture).unwrap();
    assert_eq!(balance(&fixture.state, factory, definition), 300);
    assert_eq!(balance(&fixture.state, factory, collateral), 112);
    assert_eq!(balance(&fixture.state, TREASURY, collateral), 13);
    assert_eq!(balance(&fixture.state, fixture.pool, definition), 0);
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn settlement_reserve1_credit_failure_restores_prior_reserve0_and_fee_payments() {
    let mut fixture = closed_sale(true);
    let collateral = fixture.collateral;
    manual(&mut fixture).unwrap();
    let factory = fixture.factory;
    set_holding(&mut fixture, factory, collateral, collateral, u128::MAX);
    rejected(&mut fixture, manual, "balance overflow");
    assert_eq!(balance(&fixture.state, TREASURY, collateral), 0);
    assert_eq!(
        balance(&fixture.state, fixture.pool, fixture.definition),
        300
    );
    assert_eq!(balance(&fixture.state, factory, fixture.definition), 0);
    set_holding(&mut fixture, factory, collateral, collateral, 0);
    manual(&mut fixture).unwrap();
    assert_eq!(balance(&fixture.state, factory, fixture.definition), 300);
    assert_eq!(balance(&fixture.state, factory, collateral), 112);
    assert_eq!(balance(&fixture.state, TREASURY, collateral), 13);
    assert_eq!(balance(&fixture.state, fixture.pool, collateral), 0);
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn settlement_fee_transfer_failure_rolls_back_and_retry_collects_once() {
    let mut fixture = closed_sale(true);
    let collateral = fixture.collateral;
    let mut events = manual_events(&mut fixture).unwrap();
    assert_eq!(
        saved(&fixture).settlement_stage,
        factory_core::SettlementStage::Ready
    );
    let definition = fixture.definition;
    set_holding(&mut fixture, TREASURY, collateral, definition, 0);
    rejected(
        &mut fixture,
        manual_events,
        "account already holds another token state",
    );
    assert_eq!(pool_state(&fixture).pool.fees_accrued, 13);
    set_holding(&mut fixture, TREASURY, collateral, collateral, 0);
    events.extend(manual_events(&mut fixture).unwrap());
    assert_eq!(balance(&fixture.state, TREASURY, collateral), 13);
    assert_eq!(balance(&fixture.state, fixture.factory, collateral), 112);
    assert_eq!(pool_state(&fixture).pool.fees_accrued, 0);
    assert_eq!(
        saved(&fixture).settlement_stage,
        factory_core::SettlementStage::Withdrawn {
            unsold: 300,
            collateral_due: 112
        }
    );
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn settlement_allocation_credit_failure_preserves_escrow_and_retry_pays_once() {
    let mut fixture = closed_sale(true);
    let collateral = fixture.collateral;
    let creator = id(&key(48));
    let definition = fixture.definition;
    set_holding(&mut fixture, creator, definition, collateral, 0);
    rejected(
        &mut fixture,
        claim,
        "account already holds another token state",
    );
    assert!(!saved(&fixture).creator_allocation_claimed);
    assert_eq!(
        balance(
            &fixture.state,
            saved(&fixture).creator_escrow_id,
            definition
        ),
        50
    );
    set_holding(&mut fixture, creator, definition, definition, 0);
    claim(&mut fixture).unwrap();
    assert_eq!(balance(&fixture.state, creator, definition), 50);
    assert_eq!(
        balance(
            &fixture.state,
            saved(&fixture).creator_escrow_id,
            definition
        ),
        0
    );
    rejected(&mut fixture, claim, "AlreadyClaimed");
    finish_manual(&mut fixture);
    assert_eq!(balance(&fixture.state, creator, definition), 350);
}
