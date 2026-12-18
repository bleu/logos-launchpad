use crate::fixture::{
    AUTHORITY, CURVE, FACTORY, FactoryFixture, SALT, TOKEN, TREASURY, balance, curve_call, declare,
    execute, factory_fixture, id, key, role_holder, signed_role_call,
};
use curve_core::token_custody::token::TokenState;
use lee::Actor;
use lee_core::program::TransactionEvent;
use lez_compat_core::authority;

#[path = "settlement/faults.rs"]
mod faults;

fn saved(fixture: &FactoryFixture) -> factory_core::FactoryState {
    factory_core::FactoryState::decode(
        fixture
            .state
            .get_account_by_id(fixture.factory)
            .data
            .actor_state(FACTORY),
    )
    .unwrap()
}

fn pool_state(fixture: &FactoryFixture) -> curve_core::PoolAccount {
    curve_core::PoolAccount::decode(
        fixture
            .state
            .get_account_by_id(fixture.pool)
            .data
            .actor_state(CURVE),
    )
    .unwrap()
}

fn closed_sale(buy: bool) -> FactoryFixture {
    let mut fixture = factory_fixture();
    let creator = key(48);
    execute(
        &mut fixture.state,
        Actor::new(fixture.namespace, CURVE),
        declare(
            &fixture.actors,
            &[
                Actor::new(fixture.namespace, CURVE),
                Actor::new(fixture.namespace, AUTHORITY),
            ],
        ),
        curve_core::Message::UpdateFee {
            namespace: fixture.namespace,
            protocol_fee_bps: 1_000,
        },
        &[&key(47)],
    )
    .unwrap();
    fixture
        .call(
            &creator,
            factory_core::Message::CreateFactoryPool {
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
                uri: "ipfs://settlement".into(),
                sale_reserve: 400,
                creator_allocation: 50,
                virtual_token_reserve: 1_000,
                virtual_collateral_reserve: 1_000,
                end_timestamp: Some(301),
                curve_program_id: CURVE,
                collateral_definition_id: fixture.collateral,
                creator: id(&creator),
                now: 1,
            },
        )
        .unwrap();
    assert!(pool_state(&fixture).funded);
    assert_eq!(
        balance(&fixture.state, fixture.pool, fixture.definition),
        400
    );
    if buy {
        curve_call(
            &mut fixture.state,
            fixture.pool,
            &key(49),
            curve_core::Message::SwapExactOutput {
                membership: None,
                amount_out: 100,
                max_amount_in: 125,
                token_in: fixture.collateral,
                now: 1,
            },
        )
        .unwrap();
        assert_eq!(
            balance(&fixture.state, fixture.pool, fixture.collateral),
            125
        );
        assert_eq!(pool_state(&fixture).pool.fees_accrued, 13);
    }
    fixture.inclusion_timestamp_ms = 301_000;
    fixture
}

fn definition_state(fixture: &FactoryFixture) -> TokenState {
    TokenState::decode(
        fixture
            .state
            .get_account_by_id(fixture.definition)
            .data
            .actor_state(TOKEN),
    )
    .unwrap()
}

fn supply(fixture: &FactoryFixture) -> u128 {
    match definition_state(fixture) {
        TokenState::Definition(definition) => definition.total_supply,
        _ => panic!("expected token definition"),
    }
}

fn manual(fixture: &mut FactoryFixture) -> Result<(), lee::error::LeeError> {
    manual_events(fixture).map(|_| ())
}

fn manual_events(
    fixture: &mut FactoryFixture,
) -> Result<Vec<TransactionEvent>, lee::error::LeeError> {
    fixture.call_with_events(
        &key(48),
        factory_core::Message::WithdrawFactoryProceeds {
            creator: id(&key(48)),
            now: 301,
        },
    )
}

fn claim(fixture: &mut FactoryFixture) -> Result<(), lee::error::LeeError> {
    claim_events(fixture).map(|_| ())
}

fn claim_events(
    fixture: &mut FactoryFixture,
) -> Result<Vec<TransactionEvent>, lee::error::LeeError> {
    fixture.call_with_events(
        &key(48),
        factory_core::Message::ClaimCreatorAllocation {
            creator: id(&key(48)),
            now: 301,
        },
    )
}

fn rejected<T: std::fmt::Debug>(
    fixture: &mut FactoryFixture,
    operation: impl FnOnce(&mut FactoryFixture) -> Result<T, lee::error::LeeError>,
    reason: &str,
) {
    let before = fixture.state.clone();
    let result = operation(fixture);
    assert!(
        matches!(&result, Err(lee::error::LeeError::ProgramExecutionFailed(error)) if error.contains(reason)),
        "expected {reason}, got {result:?}"
    );
    assert!(
        fixture.state == before,
        "rejection changed accounts or signer nonce"
    );
}

fn finish_manual(fixture: &mut FactoryFixture) {
    for _ in 0..4 {
        if saved(fixture).settlement_stage == factory_core::SettlementStage::Complete {
            return;
        }
        manual(fixture).unwrap();
    }
    assert_eq!(
        saved(fixture).settlement_stage,
        factory_core::SettlementStage::Complete
    );
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn settlement_manual_pays_unsold_and_recorded_collateral_without_burning() {
    for buy in [false, true] {
        let mut fixture = closed_sale(buy);
        finish_manual(&mut fixture);
        let creator = id(&key(48));
        assert_eq!(
            balance(&fixture.state, creator, fixture.definition),
            if buy { 300 } else { 400 }
        );
        assert_eq!(
            balance(&fixture.state, creator, fixture.collateral),
            if buy { 1112 } else { 1000 }
        );
        assert_eq!(
            balance(&fixture.state, TREASURY, fixture.collateral),
            if buy { 13 } else { 0 }
        );
        assert_eq!(supply(&fixture), 450);
        assert_eq!(
            balance(
                &fixture.state,
                saved(&fixture).creator_escrow_id,
                fixture.definition
            ),
            50
        );
        rejected(&mut fixture, manual, "AlreadySettled");
        claim(&mut fixture).unwrap();
        assert_eq!(
            balance(&fixture.state, creator, fixture.definition),
            if buy { 350 } else { 450 }
        );
    }
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn settlement_pays_the_current_creator_before_and_after_acceptance() {
    let mut fixture = closed_sale(true);
    manual(&mut fixture).unwrap();
    manual(&mut fixture).unwrap();
    let former = key(48);
    let successor = key(49);
    let role = saved(&fixture).creator_role_id;
    signed_role_call(
        &mut fixture.state,
        &fixture.actors,
        &former,
        authority::Message::Nominate {
            role,
            next: id(&successor),
        },
    )
    .unwrap();
    assert_eq!(role_holder(&fixture.state, role), id(&former));
    let withdraw_as_successor = |fixture: &mut FactoryFixture| {
        fixture.call(
            &successor,
            factory_core::Message::WithdrawFactoryProceeds {
                creator: id(&successor),
                now: 301,
            },
        )
    };
    rejected(&mut fixture, withdraw_as_successor, "Unauthorized");
    let pending_state = fixture.state.clone();
    manual(&mut fixture).unwrap();
    assert_eq!(
        balance(&fixture.state, id(&former), fixture.definition),
        300
    );
    assert_eq!(
        balance(&fixture.state, id(&former), fixture.collateral),
        1_112
    );
    assert_eq!(
        balance(&fixture.state, id(&successor), fixture.definition),
        100
    );
    assert_eq!(
        balance(&fixture.state, id(&successor), fixture.collateral),
        875
    );

    fixture.state = pending_state;
    signed_role_call(
        &mut fixture.state,
        &fixture.actors,
        &successor,
        authority::Message::Accept {
            role,
            pda_seed: None,
        },
    )
    .unwrap();
    assert_eq!(role_holder(&fixture.state, role), id(&successor));
    rejected(&mut fixture, manual, "Unauthorized");
    withdraw_as_successor(&mut fixture).unwrap();
    rejected(&mut fixture, withdraw_as_successor, "AlreadySettled");
    assert_eq!(balance(&fixture.state, id(&former), fixture.definition), 0);
    assert_eq!(
        balance(&fixture.state, id(&former), fixture.collateral),
        1000
    );
    assert_eq!(
        balance(&fixture.state, id(&successor), fixture.definition),
        400
    );
    assert_eq!(
        balance(&fixture.state, id(&successor), fixture.collateral),
        987
    );
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn settlement_while_frozen_keeps_creator_checks_and_completes_fees_and_payouts() {
    let mut fixture = closed_sale(true);
    let emergency = key(52);
    fixture.actors.push(Actor::new(id(&emergency), CURVE));
    execute(
        &mut fixture.state,
        Actor::new(id(&emergency), CURVE),
        declare(&fixture.actors, &[Actor::new(id(&emergency), CURVE)]),
        curve_core::Message::SetFrozen {
            namespace: fixture.namespace,
            frozen: true,
        },
        &[&emergency],
    )
    .unwrap();
    let config = curve_core::Config::decode(
        fixture
            .state
            .get_account_by_id(curve_core::compute_config_pda(fixture.namespace, CURVE))
            .data
            .actor_state(CURVE),
    )
    .unwrap();
    assert!(config.emergency.is_frozen);
    claim(&mut fixture).unwrap();
    for _ in 0..3 {
        rejected(
            &mut fixture,
            |fixture| {
                fixture.call(
                    &key(49),
                    factory_core::Message::WithdrawFactoryProceeds {
                        creator: id(&key(49)),
                        now: 301,
                    },
                )
            },
            "Unauthorized",
        );
        manual(&mut fixture).unwrap();
    }
    assert_eq!(
        saved(&fixture).settlement_stage,
        factory_core::SettlementStage::Complete
    );
    assert_eq!(balance(&fixture.state, TREASURY, fixture.collateral), 13);
    assert_eq!(
        balance(&fixture.state, id(&key(48)), fixture.definition),
        350
    );
    assert_eq!(
        balance(&fixture.state, id(&key(48)), fixture.collateral),
        1_112
    );
    assert_eq!(balance(&fixture.state, fixture.pool, fixture.definition), 0);
    assert_eq!(balance(&fixture.state, fixture.pool, fixture.collateral), 0);
    assert_eq!(supply(&fixture), 450);
}
