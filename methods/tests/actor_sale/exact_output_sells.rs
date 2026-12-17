use super::*;
use lee::error::LeeError;

const RECEIPT: u128 = 11;
const CREATOR_FEE_BPS: u16 = 777;
const CREATOR_FEE: u128 = 2;

#[test]
fn signed_exact_output_sell_fixed_price_pays_exact_collateral() {
    let mut env = fixed_factory_env_with_creator_fee(
        Some(200),
        factory_core::CreatorAllocationRelease::AfterEnd,
        curve_core::PausePolicy::AuthorityControlled,
        lbp_core::EndingPolicy::Scheduled,
        None,
        lbp_core::TradeMode::BuyAndSell,
        CREATOR_FEE_BPS,
    );
    env.buy(100, 170);
    let trader = env.creator();
    let before = env.state.clone();
    let sell = |max_amount_in| lbp_core::Message::SellExactOutput {
        amount_out: RECEIPT,
        max_amount_in,
        now: 100,
    };
    fixed_rejected(&mut env.state, env.pool, &env.key, sell(9), "Slippage");

    let events =
        fixed_execute_events_at(&mut env.state, env.pool, &env.key, sell(11), 100_000).unwrap();
    let expected = ExactSell {
        engine: PricingEngineV1::FixedPrice,
        pool: env.pool,
        trader,
        launch: env.launch,
        debit: 10,
        gross: 14,
        fee: 1,
        fee_bps: 333,
        pricing_time: None,
    };
    expected.assert_trade(&before, &env.state, &events);
    expected.assert_lbp_accounting(&before, &env.state);
}

#[test]
fn signed_exact_output_sell_curve_pays_exact_collateral() {
    let FixedFactoryEnv {
        mut state,
        pool,
        key,
        launch,
        ..
    } = curve_event_env_with_terms(curve_core::EndingPolicy::Either, Some(200), CREATOR_FEE_BPS);
    let trader = public_account_id(&key);
    curve_execute_events_at(
        &mut state,
        pool,
        &key,
        CurveMessage::SwapExactInput {
            membership: None,
            token_in: COLLATERAL,
            amount_in: 100,
            min_amount_out: 1,
            now: 1,
        },
        1_000,
    )
    .unwrap();
    let before = state.clone();
    let sell = |max_amount_in| CurveMessage::SellExactOutput {
        amount_out: RECEIPT,
        max_amount_in,
        now: 1,
    };
    let rejected = curve_execute_events_at(&mut state, pool, &key, sell(129), 1_000);
    assert_program_rejection(rejected, "InvalidPool");
    assert!(state == before);

    let events = curve_execute_events_at(&mut state, pool, &key, sell(131), 1_000).unwrap();
    ExactSell {
        engine: PricingEngineV1::Curve,
        pool,
        trader,
        launch,
        debit: 130,
        gross: 15,
        fee: 2,
        fee_bps: 1_000,
        pricing_time: None,
    }
    .assert_trade(&before, &state, &events);
    let read = |state: &V03State| {
        PoolAccount::decode(state.get_account_by_id(pool).data.actor_state(CURVE))
            .unwrap()
            .pool
    };
    let (initial, sale) = (read(&before), read(&state));
    assert_eq!(sale.real_reserve0, initial.real_reserve0 + 130);
    assert_eq!(sale.real_reserve1, initial.real_reserve1 - 15);
    assert_eq!(sale.fees_accrued, initial.fees_accrued + 2);
    assert_eq!(sale.initial_k, initial.initial_k);
    assert_eq!(sale.k, initial.k);
    assert_eq!(
        sale.creator_fees_accrued,
        initial.creator_fees_accrued + CREATOR_FEE
    );
}

#[test]
fn signed_exact_output_sell_weighted_keeps_pricing_time_and_inclusion_window_separate() {
    let (before, _, pool, launch, _, key, _, _) = weighted_factory_env_with_creator_fee(
        true,
        None,
        lbp_core::TradeMode::BuyAndSell,
        CREATOR_FEE_BPS,
    );
    let trader = public_account_id(&key);
    let sell = |max_amount_in| lbp_core::Message::SellWeightedExactOutput {
        amount_out: RECEIPT,
        max_amount_in,
    };
    let mut rejected = before.clone();
    let result = fixed_execute_events_at(&mut rejected, pool, &key, sell(58), 150_000);
    assert_program_rejection(result, "Slippage");
    assert!(rejected == before);

    let tx = fixed_transaction(&before, pool, &key, sell(60));
    let expected = ExactSell {
        engine: PricingEngineV1::Weighted,
        pool,
        trader,
        launch,
        debit: 59,
        gross: 14,
        fee: 1,
        fee_bps: 100,
        pricing_time: Some(150),
    };
    for timestamp in [150_000, 299_999] {
        let mut state = before.clone();
        let events = state
            .transition_from_public_transaction(&tx, 1, timestamp)
            .unwrap();
        expected.assert_trade(&before, &state, &events);
        expected.assert_lbp_accounting(&before, &state);
        let sale = fixed_pool(&state, pool);
        assert!(matches!(
            sale.mode,
            lbp_core::PoolMode::Weighted { collateral_seed: 100, pricing_collateral, .. }
                if pricing_collateral == sale.recorded_collateral && pricing_collateral >= 100
        ));
    }
    for timestamp in [149_999, 300_000] {
        let mut rejected = before.clone();
        assert!(matches!(
            rejected.transition_from_public_transaction(&tx, 1, timestamp),
            Err(LeeError::OutOfValidityWindow)
        ));
        assert!(rejected == before);
    }

    let mut stale = fixed_config(before, 2_000, TREASURY, false);
    let saved = stale.clone();
    let result = stale.transition_from_public_transaction(&tx, 1, 150_000);
    assert_program_rejection(result, "Slippage");
    assert!(stale == saved);
}

fn assert_program_rejection(result: Result<Vec<TransactionEvent>, LeeError>, reason: &str) {
    assert!(
        matches!(&result, Err(LeeError::ProgramExecutionFailed(error)) if error.contains(reason)),
        "expected {reason}, got {result:?}"
    );
}

struct ExactSell {
    engine: PricingEngineV1,
    pool: AccountId,
    trader: AccountId,
    launch: AccountId,
    debit: u128,
    gross: u128,
    fee: u128,
    fee_bps: u16,
    pricing_time: Option<u64>,
}

impl ExactSell {
    fn assert_trade(&self, before: &V03State, after: &V03State, events: &[TransactionEvent]) {
        for (definition, sender, recipient, amount) in [
            (self.launch, self.trader, self.pool, self.debit),
            (COLLATERAL, self.pool, self.trader, RECEIPT),
        ] {
            assert_eq!(
                balance(after, sender, definition),
                balance(before, sender, definition) - amount
            );
            assert_eq!(
                balance(after, recipient, definition),
                balance(before, recipient, definition) + amount
            );
        }
        let program = if self.engine == PricingEngineV1::Curve {
            CURVE
        } else {
            LBP
        };
        let decoded = sale_events(events, program, pool_subject(self.pool));
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].engine, self.engine);
        assert_eq!(
            decoded[0].kind,
            SaleEventKindV1::Trade {
                trader: self.trader.to_bytes(),
                form: TradeFormV1::ExactOutput,
                token_in: self.launch.to_bytes(),
                token_out: COLLATERAL.to_bytes(),
                amount_in: self.debit,
                pricing_input: self.debit,
                gross_output: self.gross,
                amount_out: RECEIPT,
                fee_definition: COLLATERAL.to_bytes(),
                fee_amount: self.fee,
                fee_bps: self.fee_bps,
                creator_fee: CREATOR_FEE,
                creator_fee_bps: CREATOR_FEE_BPS,
                pricing_time: self.pricing_time,
            }
        );
    }

    fn assert_lbp_accounting(&self, before: &V03State, after: &V03State) {
        let (before, after) = (fixed_pool(before, self.pool), fixed_pool(after, self.pool));
        assert_eq!(
            after.remaining_inventory,
            before.remaining_inventory + self.debit
        );
        assert_eq!(
            after.recorded_collateral,
            before.recorded_collateral - self.gross
        );
        assert_eq!(after.accrued_fees, before.accrued_fees + self.fee);
        assert_eq!(
            after.accrued_creator_fees,
            before.accrued_creator_fees + CREATOR_FEE
        );
    }
}
