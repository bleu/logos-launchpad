use super::{
    admin_call, create_controls_sale, emergency_key, fresh_sale, namespace_config, saved_pool,
};
use crate::fixture::{
    CURVE, FACTORY, FactoryFixture, TREASURY, balance, curve_call, curve_call_at, declare, execute,
    execute_at, execute_invocation, factory_fixture, holding, holding_account, id, key,
    rejected_without_changes, signed_role_call,
};
use launchpad_client::{
    build_close_factory_sale_invocation, build_collect_fees_invocation,
    build_set_factory_paused_invocation,
};
use lee::{Actor, V03State, test_utils::TestSigner};

fn trade(
    fixture: &mut FactoryFixture,
    message: curve_core::Message,
) -> Result<(), lee::error::LeeError> {
    curve_call_at(
        &mut fixture.state,
        fixture.pool,
        &key(49),
        message,
        fixture.inclusion_timestamp_ms,
    )
}

fn collect(fixture: &mut FactoryFixture) -> Result<(), lee::error::LeeError> {
    collect_from(
        &mut fixture.state,
        fixture.namespace,
        fixture.pool,
        fixture.collateral,
    )
}

fn collect_from(
    state: &mut V03State,
    namespace: lee::AccountId,
    pool: lee::AccountId,
    collateral: lee::AccountId,
) -> Result<(), lee::error::LeeError> {
    let treasury = namespace_config(state, namespace).treasury;
    let call = build_collect_fees_invocation(
        namespace,
        CURVE,
        pool,
        collateral,
        treasury,
        lee::AccountId::default(),
    );
    assert_eq!(call.required_signers().count(), 0);
    execute_invocation(state, &call, &[], 1_000)
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn fresh_factory_sale_modes_apply_live_fees_and_collect_all_to_current_treasury_once() {
    for mode in [0, 1] {
        let mut fixture = fresh_sale(mode, None);
        let collateral = fixture.collateral;
        admin_call(
            &mut fixture.state,
            &fixture.actors,
            &key(47),
            curve_core::Message::UpdateFee {
                namespace: fixture.namespace,
                protocol_fee_bps: 1_000,
            },
        )
        .unwrap();
        trade(
            &mut fixture,
            curve_core::Message::SwapExactInput {
                membership: None,
                amount_in: 100,
                min_amount_out: 82,
                token_in: collateral,
                now: 1,
            },
        )
        .unwrap();
        assert_eq!(balance(&fixture.state, id(&key(49)), collateral), 900);
        assert_eq!(
            balance(&fixture.state, id(&key(49)), fixture.definition),
            82
        );
        assert_eq!(balance(&fixture.state, fixture.pool, collateral), 100);
        assert_eq!(saved_pool(&fixture).pool.real_reserve0, 318);
        assert_eq!(saved_pool(&fixture).pool.real_reserve1, 90);
        assert_eq!(saved_pool(&fixture).pool.fees_accrued, 10);
        admin_call(
            &mut fixture.state,
            &fixture.actors,
            &key(47),
            curve_core::Message::UpdateFee {
                namespace: fixture.namespace,
                protocol_fee_bps: 2_000,
            },
        )
        .unwrap();
        let sell = curve_core::Message::SwapExactInput {
            membership: None,
            amount_in: 82,
            min_amount_out: 72,
            token_in: fixture.definition,
            now: 1,
        };
        if mode == 0 {
            rejected_without_changes(
                &mut fixture.state,
                |state| curve_call(state, fixture.pool, &key(49), sell),
                "Restricted",
            );
        } else {
            trade(&mut fixture, sell).unwrap();
            assert_eq!(balance(&fixture.state, id(&key(49)), collateral), 972);
            assert_eq!(balance(&fixture.state, id(&key(49)), fixture.definition), 0);
            assert_eq!(saved_pool(&fixture).pool.real_reserve0, 400);
            assert_eq!(saved_pool(&fixture).pool.real_reserve1, 0);
            assert_eq!(saved_pool(&fixture).pool.fees_accrued, 28);
        }
        admin_call(
            &mut fixture.state,
            &fixture.actors,
            &key(47),
            curve_core::Message::UpdateTreasury {
                namespace: fixture.namespace,
                treasury: id(&key(48)),
            },
        )
        .unwrap();
        for _ in 0..2 {
            collect(&mut fixture).unwrap();
            assert_eq!(saved_pool(&fixture).pool.fees_accrued, 0);
            assert_eq!(balance(&fixture.state, TREASURY, collateral), 0);
            assert_eq!(
                balance(&fixture.state, id(&key(48)), collateral),
                if mode == 0 { 1_010 } else { 1_028 }
            );
            assert_eq!(
                balance(&fixture.state, fixture.pool, collateral),
                if mode == 0 { 90 } else { 0 }
            );
        }
    }
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn failed_swap_and_fee_payout_restore_full_runtime_state_before_successful_retry() {
    let mut fixture = fresh_sale(1, None);
    let collateral = fixture.collateral;
    admin_call(
        &mut fixture.state,
        &fixture.actors,
        &key(47),
        curve_core::Message::UpdateFee {
            namespace: fixture.namespace,
            protocol_fee_bps: 1_000,
        },
    )
    .unwrap();
    let valid = fixture.state.clone();
    fixture.state = fixture.state.clone().with_public_accounts([holding_account(
        id(&key(49)),
        collateral,
        collateral,
        0,
    )]);
    rejected_without_changes(
        &mut fixture.state,
        |state| {
            curve_call(
                state,
                fixture.pool,
                &key(49),
                curve_core::Message::SwapExactInput {
                    membership: None,
                    amount_in: 100,
                    min_amount_out: 82,
                    token_in: collateral,
                    now: 1,
                },
            )
        },
        "insufficient balance",
    );
    fixture.state = valid;
    trade(
        &mut fixture,
        curve_core::Message::SwapExactInput {
            membership: None,
            amount_in: 100,
            min_amount_out: 82,
            token_in: collateral,
            now: 1,
        },
    )
    .unwrap();
    let valid = fixture.state.clone();
    let treasury_holding = holding(TREASURY, collateral);
    assert!(
        fixture
            .state
            .get_account_by_id_ref(treasury_holding.account_id)
            .is_none()
    );
    fixture.state = fixture.state.clone().with_public_accounts([holding_account(
        TREASURY,
        collateral,
        fixture.definition,
        0,
    )]);
    rejected_without_changes(
        &mut fixture.state,
        |state| collect_from(state, fixture.namespace, fixture.pool, collateral),
        "account already holds another token state",
    );
    fixture.state = valid;
    collect(&mut fixture).unwrap();
    assert_eq!(balance(&fixture.state, id(&key(49)), collateral), 900);
    assert_eq!(
        balance(&fixture.state, id(&key(49)), fixture.definition),
        82
    );
    assert_eq!(balance(&fixture.state, fixture.pool, collateral), 90);
    assert_eq!(balance(&fixture.state, TREASURY, collateral), 10);
    assert_eq!(saved_pool(&fixture).pool.fees_accrued, 0);
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn frozen_factory_sales_block_buys_and_sells_but_keep_admin_roles_and_fee_collection() {
    for mode in [0, 1] {
        let mut fixture = fresh_sale(mode, None);
        let collateral = fixture.collateral;
        let emergency = emergency_key();
        admin_call(
            &mut fixture.state,
            &fixture.actors,
            &key(47),
            curve_core::Message::UpdateFee {
                namespace: fixture.namespace,
                protocol_fee_bps: 1_000,
            },
        )
        .unwrap();
        trade(
            &mut fixture,
            curve_core::Message::SwapExactInput {
                membership: None,
                amount_in: 100,
                min_amount_out: 82,
                token_in: collateral,
                now: 1,
            },
        )
        .unwrap();
        admin_call(
            &mut fixture.state,
            &fixture.actors,
            &emergency,
            curve_core::Message::SetFrozen {
                namespace: fixture.namespace,
                frozen: true,
            },
        )
        .unwrap();
        for message in [
            curve_core::Message::SwapExactInput {
                membership: None,
                amount_in: 100,
                min_amount_out: 1,
                token_in: collateral,
                now: 1,
            },
            curve_core::Message::SwapExactInput {
                membership: None,
                amount_in: 82,
                min_amount_out: 1,
                token_in: fixture.definition,
                now: 1,
            },
            curve_core::Message::SwapExactOutput {
                membership: None,
                amount_out: 1,
                max_amount_in: 100,
                token_in: collateral,
                now: 1,
            },
        ] {
            rejected_without_changes(
                &mut fixture.state,
                |state| curve_call(state, fixture.pool, &key(49), message),
                "Frozen",
            );
        }
        for message in [
            curve_core::Message::UpdateFee {
                namespace: fixture.namespace,
                protocol_fee_bps: 2_000,
            },
            curve_core::Message::UpdateTreasury {
                namespace: fixture.namespace,
                treasury: id(&key(48)),
            },
        ] {
            admin_call(&mut fixture.state, &fixture.actors, &key(47), message).unwrap();
        }
        fixture.handoff_creator(&key(48), &key(49));
        collect(&mut fixture).unwrap();
        assert_eq!(balance(&fixture.state, id(&key(48)), collateral), 1_010);
        assert_eq!(balance(&fixture.state, fixture.pool, collateral), 90);
        assert_eq!(saved_pool(&fixture).pool.fees_accrued, 0);
        admin_call(
            &mut fixture.state,
            &fixture.actors,
            &emergency,
            curve_core::Message::SetFrozen {
                namespace: fixture.namespace,
                frozen: false,
            },
        )
        .unwrap();
        if mode == 0 {
            trade(
                &mut fixture,
                curve_core::Message::SwapExactInput {
                    membership: None,
                    amount_in: 100,
                    min_amount_out: 63,
                    token_in: collateral,
                    now: 1,
                },
            )
            .unwrap();
            assert_eq!(
                balance(&fixture.state, id(&key(49)), fixture.definition),
                145
            );
            assert_eq!(balance(&fixture.state, id(&key(49)), collateral), 800);
        } else {
            let definition = fixture.definition;
            trade(
                &mut fixture,
                curve_core::Message::SwapExactInput {
                    membership: None,
                    amount_in: 82,
                    min_amount_out: 72,
                    token_in: definition,
                    now: 1,
                },
            )
            .unwrap();
            assert_eq!(balance(&fixture.state, id(&key(49)), fixture.definition), 0);
            assert_eq!(balance(&fixture.state, id(&key(49)), collateral), 972);
        }
    }
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn buying_all_factory_d_closes_both_sale_modes_and_rejects_later_trades() {
    for mode in [0, 1] {
        let mut fixture = fresh_sale(mode, None);
        let collateral = fixture.collateral;
        trade(
            &mut fixture,
            curve_core::Message::SwapExactOutput {
                membership: None,
                amount_out: 400,
                max_amount_in: 667,
                token_in: collateral,
                now: 1,
            },
        )
        .unwrap();
        assert_eq!(
            saved_pool(&fixture).pool.lifecycle,
            pool::PoolLifecycle::Closed
        );
        assert_eq!(
            balance(&fixture.state, id(&key(49)), fixture.definition),
            400
        );
        assert_eq!(balance(&fixture.state, id(&key(49)), collateral), 333);
        assert_eq!(balance(&fixture.state, fixture.pool, fixture.definition), 0);
        assert_eq!(balance(&fixture.state, fixture.pool, collateral), 667);
        assert_eq!(
            balance(&fixture.state, fixture.factory, fixture.definition),
            0
        );
        rejected_without_changes(
            &mut fixture.state,
            |state| {
                curve_call(
                    state,
                    fixture.pool,
                    &key(49),
                    curve_core::Message::SwapExactInput {
                        membership: None,
                        amount_in: 1,
                        min_amount_out: 0,
                        token_in: collateral,
                        now: 1,
                    },
                )
            },
            "InvalidPool",
        );
        if mode == 1 {
            rejected_without_changes(
                &mut fixture.state,
                |state| {
                    curve_call(
                        state,
                        fixture.pool,
                        &key(49),
                        curve_core::Message::SwapExactInput {
                            membership: None,
                            amount_in: 1,
                            min_amount_out: 0,
                            token_in: fixture.definition,
                            now: 1,
                        },
                    )
                },
                "InvalidPool",
            );
        }
    }
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn pool_treasury_alias_collects_fees_without_self_transfer_or_reserve_change() {
    let mut fixture = fresh_sale(1, None);
    let collateral = fixture.collateral;
    admin_call(
        &mut fixture.state,
        &fixture.actors,
        &key(47),
        curve_core::Message::UpdateFee {
            namespace: fixture.namespace,
            protocol_fee_bps: 1_000,
        },
    )
    .unwrap();
    trade(
        &mut fixture,
        curve_core::Message::SwapExactInput {
            membership: None,
            amount_in: 100,
            min_amount_out: 82,
            token_in: collateral,
            now: 1,
        },
    )
    .unwrap();
    admin_call(
        &mut fixture.state,
        &fixture.actors,
        &key(47),
        curve_core::Message::UpdateTreasury {
            namespace: fixture.namespace,
            treasury: fixture.pool,
        },
    )
    .unwrap();
    collect(&mut fixture).unwrap();
    assert_eq!(saved_pool(&fixture).pool.fees_accrued, 0);
    assert_eq!(saved_pool(&fixture).pool.real_reserve1, 90);
    assert_eq!(balance(&fixture.state, fixture.pool, collateral), 100);
    assert_eq!(balance(&fixture.state, TREASURY, collateral), 0);
    let collected = fixture.state.clone();
    collect(&mut fixture).unwrap();
    assert!(
        fixture.state == collected,
        "zero-fee retry changed runtime state"
    );
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn factory_expiry_rejects_current_and_stale_trades_and_can_close_while_frozen() {
    let mut fixture = fresh_sale(1, Some(301));
    let collateral = fixture.collateral;
    trade(
        &mut fixture,
        curve_core::Message::SwapExactInput {
            membership: None,
            amount_in: 100,
            min_amount_out: 90,
            token_in: collateral,
            now: 1,
        },
    )
    .unwrap();
    fixture.inclusion_timestamp_ms = 301_000;
    for now in [1, 301] {
        for token_in in [collateral, fixture.definition] {
            let before = fixture.state.clone();
            let result = trade(
                &mut fixture,
                curve_core::Message::SwapExactInput {
                    membership: None,
                    amount_in: 10,
                    min_amount_out: 1,
                    token_in,
                    now,
                },
            );
            if now == 1 {
                assert!(
                    matches!(result, Err(lee::error::LeeError::OutOfValidityWindow)),
                    "{result:?}"
                );
            } else {
                assert!(
                    matches!(&result, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("InvalidPool")),
                    "{result:?}"
                );
            }
            assert!(
                fixture.state == before,
                "expired trade changed runtime state or nonce"
            );
        }
    }
    admin_call(
        &mut fixture.state,
        &fixture.actors,
        &emergency_key(),
        curve_core::Message::SetFrozen {
            namespace: fixture.namespace,
            frozen: true,
        },
    )
    .unwrap();
    for _ in 0..2 {
        fixture
            .call(
                &key(48),
                factory_core::Message::WithdrawFactoryProceeds {
                    creator: id(&key(48)),
                    now: 301,
                },
            )
            .unwrap();
    }
    assert_eq!(
        saved_pool(&fixture).pool.lifecycle,
        pool::PoolLifecycle::Withdrawn
    );
    assert_eq!(balance(&fixture.state, fixture.pool, fixture.definition), 0);
    assert_eq!(balance(&fixture.state, fixture.pool, collateral), 0);
    assert_eq!(
        balance(&fixture.state, fixture.factory, fixture.definition),
        310
    );
    assert_eq!(balance(&fixture.state, fixture.factory, collateral), 100);
    assert_eq!(
        balance(&fixture.state, id(&key(49)), fixture.definition),
        90
    );
    assert_eq!(balance(&fixture.state, id(&key(49)), collateral), 900);
    admin_call(
        &mut fixture.state,
        &fixture.actors,
        &emergency_key(),
        curve_core::Message::SetFrozen {
            namespace: fixture.namespace,
            frozen: false,
        },
    )
    .unwrap();
    for token_in in [collateral, fixture.definition] {
        rejected_without_changes(
            &mut fixture.state,
            |state| {
                curve_call(
                    state,
                    fixture.pool,
                    &key(49),
                    curve_core::Message::SwapExactInput {
                        membership: None,
                        amount_in: 1,
                        min_amount_out: 0,
                        token_in,
                        now: 301,
                    },
                )
            },
            "InvalidPool",
        );
    }
}

fn set_sale_paused(
    fixture: &mut FactoryFixture,
    signer: &TestSigner,
    paused: bool,
) -> Result<(), lee::error::LeeError> {
    let call = build_set_factory_paused_invocation(fixture.sale(), id(signer), paused);
    execute_invocation(
        &mut fixture.state,
        &call,
        &[signer],
        fixture.inclusion_timestamp_ms,
    )
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn curve_pause_uses_current_emergency_authority_blocks_all_swaps_and_preserves_frozen_settlement() {
    let mut fixture = fresh_sale(1, Some(301));
    let collateral = fixture.collateral;
    let creator = key(48);
    let successor = key(49);
    let emergency = emergency_key();
    let next_emergency = key(53);
    fixture.actors.push(Actor::new(id(&next_emergency), CURVE));
    admin_call(
        &mut fixture.state,
        &fixture.actors,
        &key(47),
        curve_core::Message::UpdateFee {
            namespace: fixture.namespace,
            protocol_fee_bps: 1_000,
        },
    )
    .unwrap();
    trade(
        &mut fixture,
        curve_core::Message::SwapExactInput {
            membership: None,
            amount_in: 100,
            min_amount_out: 82,
            token_in: collateral,
            now: 1,
        },
    )
    .unwrap();
    fixture.handoff_creator(&creator, &successor);
    for paused in [false, true, true] {
        for signer in [&creator, &successor, &key(47)] {
            let before = fixture.state.clone();
            let result = set_sale_paused(&mut fixture, signer, paused);
            assert!(
                matches!(&result, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("Unauthorized")),
                "{result:?}"
            );
            assert!(fixture.state == before);
        }
        rejected_without_changes(
            &mut fixture.state,
            |state| {
                execute(
                    state,
                    Actor::new(fixture.pool, CURVE),
                    declare(&fixture.actors, &[Actor::new(id(&emergency), CURVE)]),
                    curve_core::Message::SetPaused { paused },
                    &[&emergency],
                )
            },
            "Unauthorized",
        );
        set_sale_paused(&mut fixture, &emergency, paused).unwrap();
    }
    assert_eq!(
        saved_pool(&fixture).trade_control,
        curve_core::TradeControl::Paused
    );
    for token_in in [collateral, fixture.definition] {
        for instruction in [
            curve_core::Message::SwapExactInput {
                membership: None,
                amount_in: 1,
                min_amount_out: 0,
                token_in,
                now: 1,
            },
            curve_core::Message::SwapExactOutput {
                membership: None,
                amount_out: 1,
                max_amount_in: 100,
                token_in,
                now: 1,
            },
        ] {
            rejected_without_changes(
                &mut fixture.state,
                |state| curve_call(state, fixture.pool, &successor, instruction),
                "Paused",
            );
        }
    }
    collect(&mut fixture).unwrap();
    assert_eq!(balance(&fixture.state, TREASURY, collateral), 10);
    assert_eq!(saved_pool(&fixture).pool.fees_accrued, 0);
    admin_call(
        &mut fixture.state,
        &fixture.actors,
        &emergency,
        curve_core::Message::SetFrozen {
            namespace: fixture.namespace,
            frozen: true,
        },
    )
    .unwrap();
    admin_call(
        &mut fixture.state,
        &fixture.actors,
        &emergency,
        curve_core::Message::TransferEmergencyAuthority {
            namespace: fixture.namespace,
            new_authority: id(&next_emergency),
        },
    )
    .unwrap();
    for paused in [true, false] {
        let stale = build_set_factory_paused_invocation(fixture.sale(), id(&emergency), paused);
        let now = fixture.inclusion_timestamp_ms;
        rejected_without_changes(
            &mut fixture.state,
            |state| execute_invocation(state, &stale, &[&emergency], now),
            "Unauthorized",
        );
    }
    set_sale_paused(&mut fixture, &next_emergency, false).unwrap();
    assert!(!saved_pool(&fixture).trade_control.is_paused());
    assert!(
        namespace_config(&fixture.state, fixture.namespace)
            .emergency
            .is_frozen
    );
    rejected_without_changes(
        &mut fixture.state,
        |state| {
            curve_call(
                state,
                fixture.pool,
                &successor,
                curve_core::Message::SwapExactInput {
                    membership: None,
                    amount_in: 1,
                    min_amount_out: 0,
                    token_in: collateral,
                    now: 1,
                },
            )
        },
        "Frozen",
    );
    set_sale_paused(&mut fixture, &next_emergency, true).unwrap();
    fixture.inclusion_timestamp_ms = 301_000;
    let before = fixture.state.clone();
    let result = set_sale_paused(&mut fixture, &next_emergency, false);
    assert!(
        matches!(result, Err(lee::error::LeeError::OutOfValidityWindow)),
        "{result:?}"
    );
    assert!(fixture.state == before);
    for _ in 0..3 {
        fixture
            .call(
                &successor,
                factory_core::Message::WithdrawFactoryProceeds {
                    creator: id(&successor),
                    now: 301,
                },
            )
            .unwrap();
    }
    assert_eq!(
        saved_pool(&fixture).trade_control,
        curve_core::TradeControl::Paused
    );
    assert_eq!(
        saved_pool(&fixture).pool.lifecycle,
        pool::PoolLifecycle::Withdrawn
    );
    assert_eq!(balance(&fixture.state, fixture.pool, collateral), 0);
    assert_eq!(balance(&fixture.state, fixture.factory, collateral), 0);
    assert_eq!(balance(&fixture.state, id(&successor), collateral), 990);
    let resume = build_set_factory_paused_invocation(fixture.sale(), id(&next_emergency), false);
    rejected_without_changes(
        &mut fixture.state,
        |state| execute_invocation(state, &resume, &[&next_emergency], 301_000),
        "Closed",
    );
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn depleted_curve_rejects_pause_and_resume_without_changes() {
    let mut depleted = fresh_sale(1, None);
    let collateral = depleted.collateral;
    trade(
        &mut depleted,
        curve_core::Message::SwapExactOutput {
            membership: None,
            amount_out: 400,
            max_amount_in: 667,
            token_in: collateral,
            now: 1,
        },
    )
    .unwrap();
    for paused in [false, true] {
        let before = depleted.state.clone();
        let result = set_sale_paused(&mut depleted, &emergency_key(), paused);
        assert!(
            matches!(&result, Err(lee::error::LeeError::ProgramExecutionFailed(reason)) if reason.contains("Closed")),
            "{result:?}"
        );
        assert!(depleted.state == before);
    }
}

#[test]
#[ignore = "requires fresh application, Role Authority, Token/ATA and clock ELFs"]
fn curve_early_close_requires_the_current_creator_and_factory_relay() {
    use curve_core::{EarlyClosePolicy, Message};
    use lez_compat_core::authority::Message as RoleMessage;

    let mut fixture = factory_fixture();
    create_controls_sale(
        &mut fixture,
        1,
        Some(301),
        EarlyClosePolicy::CreatorControlled,
    );
    assert_eq!(
        saved_pool(&fixture).early_close.policy(),
        EarlyClosePolicy::CreatorControlled
    );
    assert!(!saved_pool(&fixture).early_close.is_exercised());
    let creator = key(48);
    let successor = key(49);
    let sale = fixture.sale();
    let now = fixture.inclusion_timestamp_ms;
    let role =
        factory_core::compute_curve_creator_role_pda(sale.namespace, FACTORY, sale.launch_salt);
    signed_role_call(
        &mut fixture.state,
        &fixture.actors,
        &creator,
        RoleMessage::Nominate {
            role,
            next: id(&successor),
        },
    )
    .unwrap();
    let close = build_close_factory_sale_invocation(sale, id(&successor));
    rejected_without_changes(
        &mut fixture.state,
        |state| execute_invocation(state, &close, &[&successor], now),
        "Unauthorized",
    );
    signed_role_call(
        &mut fixture.state,
        &fixture.actors,
        &successor,
        RoleMessage::Accept {
            role,
            pda_seed: None,
        },
    )
    .unwrap();
    set_sale_paused(&mut fixture, &emergency_key(), true).unwrap();

    let stale = build_close_factory_sale_invocation(sale, id(&creator));
    rejected_without_changes(
        &mut fixture.state,
        |state| execute_invocation(state, &stale, &[&creator], now),
        "Unauthorized",
    );
    let seat = Actor::new(id(&successor), CURVE);
    for (target, message) in [
        (Actor::new(fixture.pool, CURVE), Message::CloseEarly),
        (
            seat,
            Message::Execute {
                pool: fixture.pool,
                instruction: Box::new(Message::CloseEarly),
            },
        ),
    ] {
        rejected_without_changes(
            &mut fixture.state,
            |state| {
                execute_at(
                    state,
                    target,
                    declare(&fixture.actors, &[seat]),
                    message,
                    &[&successor],
                    now,
                )
            },
            "Unauthorized",
        );
    }
    execute_invocation(&mut fixture.state, &close, &[&successor], now).unwrap();
    assert!(saved_pool(&fixture).early_close.is_exercised());
    rejected_without_changes(
        &mut fixture.state,
        |state| execute_invocation(state, &close, &[&successor], now),
        "Closed",
    );
}
