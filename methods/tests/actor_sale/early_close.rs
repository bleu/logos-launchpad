use super::*;
use curve_core::{EarlyCloseControl, EarlyClosePolicy, EndingPolicy, PausePolicy};
use factory_core::{CreatorAllocationRelease, Message as FactoryMessage};
use lee::error::LeeError;

const END: u64 = 300;
const END_MS: u64 = END * 1_000;

fn assert_manual_close(events: &[TransactionEvent], program: AccountId, pool: AccountId) {
    assert_eq!(
        sale_event_kinds(events, program, pool_subject(pool)),
        vec![SaleEventKindV1::Closed {
            reason: ClosureReasonV1::Manual,
            inclusion_bounds: EventTimeBoundsV1 {
                at_least: None,
                before: Some(END),
            },
        }]
    );
}

fn assert_no_close(events: &[TransactionEvent], program: AccountId, pool: AccountId) {
    assert!(
        sale_event_kinds(events, program, pool_subject(pool))
            .iter()
            .all(|kind| !matches!(kind, SaleEventKindV1::Closed { .. }))
    );
}

fn reject_outside_window(env: &mut FixedFactoryEnv, instruction: FactoryMessage, timestamp: u64) {
    let before = env.state.clone();
    let result = env.execute(instruction, timestamp);
    assert!(
        matches!(result, Err(LeeError::OutOfValidityWindow)),
        "{result:?}"
    );
    assert!(env.state == before);
}

fn weighted_env(policy: EarlyClosePolicy, buy: bool) -> FixedFactoryEnv {
    let (state, factory, pool, launch, escrow, key, actors, salt) =
        weighted_factory_env_with_salt(buy, lbp_core::TradeMode::BuyOnly, 0, [24; 32], policy);
    let (_, path) = allowlist_for(pool, public_account_id(&key));
    FixedFactoryEnv {
        state,
        factory,
        pool,
        launch,
        escrow,
        key,
        actors,
        salt,
        path,
    }
}

#[test]
fn weighted_creator_close_at_last_millisecond_then_claims_and_settles_before_end() {
    let mut env = weighted_env(EarlyClosePolicy::CreatorControlled, true);
    let creator = env.creator();
    let close = FactoryMessage::CloseSale { creator };
    let claim = lbp_allocation_message(true, creator);
    let settle = lbp_manual_message(true, creator);
    for instruction in [claim.clone(), settle.clone()] {
        reject_outside_window(&mut env, instruction, END_MS - 1);
    }
    reject_outside_window(&mut env, close.clone(), END_MS);

    let buyer_key = PublicAccountSecret::new([99; 32]);
    let buyer = public_account_id(&buyer_key);
    env.state = env
        .state
        .with_public_accounts([token_holding(buyer, COLLATERAL, 100)]);
    let planned_trade = fixed_transaction(
        &env.state,
        env.pool,
        &buyer_key,
        lbp_core::Message::BuyWeightedExactInput {
            membership: None,
            amount_in: 10,
            min_amount_out: 1,
        },
    );
    env.state
        .clone()
        .transition_from_public_transaction(&planned_trade, 1, END_MS - 1)
        .unwrap();
    let before = fixed_pool(&env.state, env.pool);
    assert!(before.remaining_inventory > 0);
    let creator_collateral = balance(&env.state, creator, COLLATERAL);
    let creator_tokens = balance(&env.state, creator, env.launch);
    let state_before_close = env.state.clone();
    let events = env.execute_events(close.clone(), END_MS - 1).unwrap();
    assert_manual_close(&events, LBP, env.pool);
    let mut expected = before.clone();
    expected.early_close = EarlyCloseControl::Exercised;
    expected.closure_observed = true;
    assert_eq!(fixed_pool(&env.state, env.pool), expected);
    assert_eq!(
        lbp_launch(&env).early_close_policy,
        EarlyClosePolicy::CreatorControlled
    );
    for owner in [creator, env.pool, env.escrow, TREASURY] {
        for definition in [COLLATERAL, env.launch] {
            let id = holding(owner, definition).account_id;
            assert_eq!(
                env.state.get_account_by_id(id),
                state_before_close.get_account_by_id(id)
            );
        }
    }
    reject_factory(&mut env, close, END_MS - 1, "Closed");
    let closed = env.state.clone();
    let stale = env
        .state
        .transition_from_public_transaction(&planned_trade, 1, END_MS - 1);
    assert!(
        matches!(stale, Err(LeeError::ProgramExecutionFailed(ref error)) if error.contains("Closed")),
        "{stale:?}"
    );
    assert!(env.state == closed);

    for instruction in [claim, settle] {
        let events = env.execute_events(instruction.clone(), END_MS - 1).unwrap();
        assert_no_close(&events, LBP, env.pool);
        assert!(
            env.execute_events(instruction, END_MS - 1)
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(
        balance(&env.state, creator, COLLATERAL),
        creator_collateral + before.recorded_collateral
    );
    assert_eq!(
        balance(&env.state, creator, env.launch),
        creator_tokens + 200 + before.remaining_inventory
    );
    assert_eq!(
        balance(&env.state, TREASURY, COLLATERAL),
        before.accrued_fees
    );
}

#[test]
fn funded_weighted_sale_can_close_and_settle_before_start_with_swaps_frozen() {
    let mut env = weighted_env(EarlyClosePolicy::CreatorControlled, false);
    let creator = env.creator();
    let timestamp = 110_000;
    env.state = fixed_config(clock_state(env.state, timestamp), 100, TREASURY, true);
    let settle = lbp_manual_message(true, creator);
    reject_outside_window(&mut env, settle.clone(), timestamp);
    let events = env
        .execute_events(FactoryMessage::CloseSale { creator }, timestamp)
        .unwrap();
    assert_manual_close(&events, LBP, env.pool);
    let collateral = balance(&env.state, creator, COLLATERAL);
    let events = env.execute_events(settle.clone(), timestamp).unwrap();
    assert_no_close(&events, LBP, env.pool);
    assert!(env.execute_events(settle, timestamp).unwrap().is_empty());
    assert_eq!(balance(&env.state, creator, env.launch), 800);
    assert_eq!(balance(&env.state, creator, COLLATERAL), collateral + 100);
    assert_eq!(balance(&env.state, env.escrow, env.launch), 200);
}

#[test]
fn curve_creator_close_requires_opt_in_and_unlocks_proceeds_before_expiry() {
    for policy in [
        EarlyClosePolicy::Disabled,
        EarlyClosePolicy::CreatorControlled,
    ] {
        let mut env = curve_factory_env_with_fee([24; 32], 0, policy);
        let creator = env.creator();
        let close = FactoryMessage::CloseSale { creator };
        if policy == EarlyClosePolicy::Disabled {
            reject_factory(&mut env, close, 200_000, "EarlyCloseDisabled");
            continue;
        }
        let pool_id = env.pool;
        let pool = |state: &V03State| {
            PoolAccount::decode(state.get_account_by_id(pool_id).data.actor_state(CURVE)).unwrap()
        };
        let initial = pool(&env.state);
        let proceeds = FactoryMessage::WithdrawFactoryProceeds { creator, now: 200 };
        reject_outside_window(&mut env, proceeds.clone(), 200_000);
        let events = env.execute_events(close, 200_000).unwrap();
        assert_manual_close(&events, CURVE, env.pool);
        let mut expected = initial;
        expected.early_close = EarlyCloseControl::Exercised;
        expected.closure_observed = true;
        expected.pool.lifecycle = pool::PoolLifecycle::Closed;
        assert_eq!(pool(&env.state), expected);
        let collateral = balance(&env.state, creator, COLLATERAL);
        let tokens = balance(&env.state, creator, env.launch);
        for _ in 0..3 {
            let events = env.execute_events(proceeds.clone(), 200_000).unwrap();
            assert_no_close(&events, CURVE, env.pool);
        }
        assert_eq!(
            saved_curve_factory(&env).settlement_stage,
            factory_core::SettlementStage::Complete
        );
        assert_eq!(
            balance(&env.state, creator, COLLATERAL),
            collateral + expected.pool.real_reserve1
        );
        assert_eq!(
            balance(&env.state, creator, env.launch),
            tokens + expected.pool.real_reserve0
        );
    }
}

#[test]
fn fixed_creator_close_respects_opt_in_and_automatic_depletion() {
    for (policy, ending_policy) in [
        (EarlyClosePolicy::Disabled, EndingPolicy::Scheduled),
        (EarlyClosePolicy::CreatorControlled, EndingPolicy::Either),
        (EarlyClosePolicy::CreatorControlled, EndingPolicy::Scheduled),
    ] {
        let mut env = fixed_factory_env_with_early_close(
            Some(END),
            CreatorAllocationRelease::AfterEnd,
            PausePolicy::AuthorityControlled,
            ending_policy,
            lbp_core::TradeMode::BuyOnly,
            0,
            policy,
        );
        let creator = env.creator();
        let close = FactoryMessage::CloseSale { creator };
        if policy == EarlyClosePolicy::Disabled {
            reject_factory(&mut env, close, 100_000, "EarlyCloseDisabled");
            continue;
        }
        env.state = env
            .state
            .with_public_accounts([token_holding(creator, COLLATERAL, 2_000)]);
        env.buy(800, 2_000);
        if ending_policy == EndingPolicy::Either {
            reject_factory(&mut env, close, 100_000, "Closed");
            continue;
        }
        env.execute(
            FactoryMessage::SetPaused {
                creator,
                paused: true,
            },
            100_000,
        )
        .unwrap();
        let events = env.execute_events(close, 100_000).unwrap();
        assert_manual_close(&events, LBP, env.pool);
        reject_factory(
            &mut env,
            FactoryMessage::SetPaused {
                creator,
                paused: false,
            },
            100_000,
            "Closed",
        );
        let events = env
            .execute_events(lbp_manual_message(false, creator), 100_000)
            .unwrap();
        assert_no_close(&events, LBP, env.pool);
        assert_eq!(
            fixed_pool(&env.state, env.pool).settlement_progress,
            lbp_core::SettlementProgress::ManualComplete
        );
    }
}

#[test]
fn weighted_creator_cannot_close_without_creation_opt_in() {
    let mut env = weighted_env(EarlyClosePolicy::Disabled, false);
    let creator = env.creator();
    reject_factory(
        &mut env,
        FactoryMessage::CloseSale { creator },
        150_000,
        "EarlyCloseDisabled",
    );
}
