use pool::EndingPolicy;
use pool::{
    ExactInputSwap, ExactOutputSwap, FeeSide, Pool, PoolCreateParams, PoolLifecycle, SwapOutcome,
    TokenSide,
};
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Action {
    ExactInput {
        side: TokenSide,
        amount_in: u128,
        min_amount_out: u128,
        pool_fee_bps: u16,
        protocol_fee_bps: u16,
    },
    ExactOutput {
        side: TokenSide,
        amount_out: u128,
        max_amount_in: u128,
        pool_fee_bps: u16,
        protocol_fee_bps: u16,
    },
    Close,
    Withdraw,
    Collect,
}

fn checked_add(left: u128, right: u128) -> u128 {
    left.checked_add(right).expect("property addition fits")
}

fn amount_strategy() -> impl Strategy<Value = u128> {
    prop_oneof![
        8 => 0_u128..10_000,
        2 => prop::sample::select(vec![
            0,
            1,
            (1_u128 << 64) - 1,
            1_u128 << 64,
            u128::MAX - 1,
            u128::MAX,
        ]),
    ]
}

fn fee_strategy() -> impl Strategy<Value = (u16, u16)> {
    prop_oneof![
        8 => (Just(0_u16), 0_u16..=1_000),
        2 => prop::sample::select(vec![
            (0, 0),
            (10_000, 0),
            (0, 10_000),
            (10_000, 1),
            (u16::MAX, u16::MAX),
        ]),
    ]
}

fn side_strategy() -> impl Strategy<Value = TokenSide> {
    prop_oneof![Just(TokenSide::Token0), Just(TokenSide::Token1)]
}

fn action_strategy() -> impl Strategy<Value = Action> {
    prop_oneof![
        9 => (side_strategy(), amount_strategy(), amount_strategy(), fee_strategy()).prop_map(
            |(side, amount_in, min_amount_out, (pool_fee_bps, protocol_fee_bps))| {
                Action::ExactInput {
                    side,
                    amount_in,
                    min_amount_out,
                    pool_fee_bps,
                    protocol_fee_bps,
                }
            },
        ),
        9 => (side_strategy(), amount_strategy(), amount_strategy(), fee_strategy()).prop_map(
            |(side, amount_out, max_amount_in, (pool_fee_bps, protocol_fee_bps))| {
                Action::ExactOutput {
                    side,
                    amount_out,
                    max_amount_in,
                    pool_fee_bps,
                    protocol_fee_bps,
                }
            },
        ),
        1 => Just(Action::Close),
        1 => Just(Action::Withdraw),
        3 => Just(Action::Collect),
    ]
}

fn pool_strategy() -> impl Strategy<Value = Pool> {
    prop_oneof![
        9 => (
            1_u128..1_000_000,
            1_u128..1_000_000,
            1_u128..1_000_000,
            1_u128..1_000_000,
            0_u16..10_000,
        )
            .prop_map(|(real0, real1, virtual0, virtual1, creator_fee_bps)| {
                Pool::create(PoolCreateParams {
                    token0_amount: real0,
                    token1_amount: real1,
                    virtual_reserve0: virtual0,
                    virtual_reserve1: virtual1,
                    ending_policy: EndingPolicy::Manual,
                    creator_fee_bps,
                    close_timestamp: None,
                    close_on_depletion: None,
                })
                .expect("generated pool is valid")
            }),
        1 => prop::sample::select(vec![
            Pool::create(PoolCreateParams {
                token0_amount: 0,
                token1_amount: u128::MAX,
                virtual_reserve0: 1,
                virtual_reserve1: (1_u128 << 64) - 1,
                ending_policy: EndingPolicy::Manual,
                creator_fee_bps: 0,
                close_timestamp: None,
                close_on_depletion: None,
            })
            .expect("boundary pool"),
            Pool::create(PoolCreateParams {
                token0_amount: u128::MAX,
                token1_amount: u128::MAX,
                virtual_reserve0: (1_u128 << 64) - 1,
                virtual_reserve1: (1_u128 << 64) - 1,
                ending_policy: EndingPolicy::Manual,
                creator_fee_bps: 0,
                close_timestamp: None,
                close_on_depletion: None,
            })
            .expect("maximum-reserve pool"),
        ]),
    ]
}

fn reserves(pool: &Pool, side: TokenSide) -> (u128, u128, u128, u128) {
    match side {
        TokenSide::Token0 => (
            pool.virtual_reserve0,
            pool.virtual_reserve1,
            pool.real_reserve0,
            pool.real_reserve1,
        ),
        TokenSide::Token1 => (
            pool.virtual_reserve1,
            pool.virtual_reserve0,
            pool.real_reserve1,
            pool.real_reserve0,
        ),
    }
}

fn assert_successful_swap(before: &Pool, after: &Pool, side: TokenSide, outcome: SwapOutcome) {
    let (old_virtual_in, old_virtual_out, old_real_in, old_real_out) = reserves(before, side);
    let (new_virtual_in, new_virtual_out, new_real_in, new_real_out) = reserves(after, side);
    assert!(outcome.amount_in > 0);
    assert_eq!(
        after.fees_accrued,
        checked_add(before.fees_accrued, outcome.protocol_fee)
    );
    assert_eq!(after.fees_collected, before.fees_collected);
    assert_eq!(
        after.creator_fees_accrued,
        checked_add(before.creator_fees_accrued, outcome.creator_fee)
    );
    let vault = |p: &Pool| {
        checked_add(
            checked_add(p.real_reserve1, p.fees_accrued),
            p.creator_fees_accrued,
        )
    };
    let old_vault = vault(before);
    let new_vault = vault(after);
    if side == TokenSide::Token1 {
        assert_eq!(new_vault, checked_add(old_vault, outcome.amount_in));
    } else {
        assert_eq!(checked_add(new_vault, outcome.amount_out), old_vault);
    }
    if outcome.protocol_fee_side == FeeSide::Output {
        assert_eq!(outcome.amount_in, outcome.effective_amount_in);
        assert_eq!(
            outcome.raw_amount_out,
            checked_add(
                checked_add(outcome.amount_out, outcome.protocol_fee),
                outcome.creator_fee
            )
        );
    } else {
        assert_eq!(
            outcome.amount_in,
            checked_add(
                checked_add(outcome.effective_amount_in, outcome.protocol_fee),
                outcome.creator_fee
            )
        );
        assert_eq!(outcome.raw_amount_out, outcome.amount_out);
    }
    assert_eq!(
        new_virtual_in,
        checked_add(old_virtual_in, outcome.effective_amount_in)
    );
    assert_eq!(
        checked_add(new_virtual_out, outcome.raw_amount_out),
        old_virtual_out
    );
    assert_eq!(
        new_real_in,
        checked_add(old_real_in, outcome.effective_amount_in)
    );
    assert_eq!(
        checked_add(new_real_out, outcome.raw_amount_out),
        old_real_out
    );
    assert_eq!(after.initial_k, before.initial_k);
    assert_eq!(after.k, before.initial_k);
    assert!(after.virtual_reserve1 >= after.k.div_ceil(after.virtual_reserve0));
}

#[test]
fn collateral_buy_fee_rounds_up_before_pricing() {
    let mut pool = Pool::create(PoolCreateParams {
        token0_amount: 800,
        token1_amount: 800,
        virtual_reserve0: 1_000,
        virtual_reserve1: 1_000,
        ending_policy: EndingPolicy::Manual,
        creator_fee_bps: 0,
        close_timestamp: None,
        close_on_depletion: None,
    })
    .expect("valid pool");
    let outcome = pool
        .swap_exact_input(ExactInputSwap {
            token_in: TokenSide::Token1,
            amount_in: 101,
            min_amount_out: 0,
            pool_fee_bps: 0,
            protocol_fee_bps: 100,
            now: 0,
        })
        .expect("swap succeeds");

    assert_eq!(outcome.effective_amount_in, 99);
    assert_eq!(outcome.protocol_fee, 2);
    assert_eq!(outcome.protocol_fee_side, FeeSide::Input);
}

#[test]
fn manual_close_and_withdraw_are_permanent_and_post_close_swaps_fail_atomically() {
    let mut pool = Pool::create(PoolCreateParams {
        token0_amount: 800,
        token1_amount: 200,
        virtual_reserve0: 1_000,
        virtual_reserve1: 100,
        ending_policy: EndingPolicy::Manual,
        creator_fee_bps: 0,
        close_timestamp: None,
        close_on_depletion: None,
    })
    .expect("valid pool");
    assert_eq!(pool.close_pool(0), Ok(()));
    let closed = pool.clone();
    assert!(
        pool.swap_exact_input(ExactInputSwap {
            token_in: TokenSide::Token0,
            amount_in: 10,
            min_amount_out: 0,
            pool_fee_bps: 0,
            protocol_fee_bps: 0,
            now: 0
        })
        .is_err()
    );
    assert_eq!(pool, closed);
    assert_eq!(pool.withdraw_reserves(0), Ok((800, 200)));
    let retired = pool.clone();
    assert!(pool.withdraw_reserves(0).is_err());
    assert_eq!(pool, retired);
}

#[test]
fn fee_counter_overflow_rejects_both_buy_forms_without_mutation() {
    for exact_output in [false, true] {
        let mut pool = Pool::create(PoolCreateParams {
            token0_amount: 800,
            token1_amount: 100,
            virtual_reserve0: 1000,
            virtual_reserve1: 100,
            ending_policy: EndingPolicy::Manual,
            creator_fee_bps: 0,
            close_timestamp: None,
            close_on_depletion: None,
        })
        .unwrap();
        pool.fees_collected = u128::MAX;
        let before = pool.clone();
        let result = if exact_output {
            pool.swap_exact_output(ExactOutputSwap {
                token_in: TokenSide::Token1,
                amount_out: 200,
                max_amount_in: 100,
                pool_fee_bps: 0,
                protocol_fee_bps: 100,
                now: 0,
            })
        } else {
            pool.swap_exact_input(ExactInputSwap {
                token_in: TokenSide::Token1,
                amount_in: 100,
                min_amount_out: 0,
                pool_fee_bps: 0,
                protocol_fee_bps: 100,
                now: 0,
            })
        };
        assert_eq!(result, Err(pool::SwapError::Arithmetic));
        assert_eq!(pool, before);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn randomized_interleavings_preserve_solvency_conservation_and_atomicity(
        mut pool in pool_strategy(),
        actions in prop::collection::vec(action_strategy(), 1..=128),
    ) {
        let initial_k = pool.k;

        for action in actions {
            let before = pool.clone();
            match action {
                Action::ExactInput {
                    side,
                    amount_in,
                    min_amount_out,
                    pool_fee_bps,
                    protocol_fee_bps,
                } => match pool.swap_exact_input(ExactInputSwap {
                    token_in: side,
                    amount_in,
                    min_amount_out,
                    pool_fee_bps,
                    protocol_fee_bps,
                    now: 0,
                }) {
                    Ok(outcome) => assert_successful_swap(&before, &pool, side, outcome),
                    Err(_) => prop_assert_eq!(&pool, &before),
                },
                Action::ExactOutput {
                    side,
                    amount_out,
                    max_amount_in,
                    pool_fee_bps,
                    protocol_fee_bps,
                } => match pool.swap_exact_output(ExactOutputSwap {
                    token_in: side,
                    amount_out,
                    max_amount_in,
                    pool_fee_bps,
                    protocol_fee_bps,
                    now: 0,
                }) {
                    Ok(outcome) => {
                        prop_assert_eq!(outcome.amount_out, amount_out);
                        assert_successful_swap(&before, &pool, side, outcome);
                    }
                    Err(_) => prop_assert_eq!(&pool, &before),
                },
                Action::Collect => {
                    let (amount, creator) = pool.collect_fees().unwrap();
                    prop_assert_eq!(creator, before.creator_fees_accrued);
                    prop_assert_eq!(amount, before.fees_accrued);
                    prop_assert_eq!(pool.fees_accrued, 0);
                    prop_assert_eq!(pool.fees_collected, checked_add(before.fees_collected, amount));
                    let mut expected = before.clone();
                    expected.fees_accrued = 0;
                    expected.creator_fees_accrued = 0;
                    expected.fees_collected = checked_add(expected.fees_collected, amount);
                    prop_assert_eq!(&pool, &expected);
                    prop_assert_eq!(pool.collect_fees().unwrap(), (0, 0));
                }
                Action::Close => {
                    let _ = pool.close_pool(0);
                    prop_assert_ne!(pool.lifecycle, PoolLifecycle::Open);
                    prop_assert_eq!(pool.k, before.k);
                    prop_assert_eq!(pool.real_reserve0, before.real_reserve0);
                    prop_assert_eq!(pool.real_reserve1, before.real_reserve1);
                }
                Action::Withdraw => match pool.withdraw_reserves(0) {
                    Ok((amount0, amount1)) => {
                        prop_assert_eq!((amount0, amount1), (before.real_reserve0, before.real_reserve1));
                        prop_assert_eq!((pool.real_reserve0, pool.real_reserve1), (0, 0));
                        prop_assert_eq!(pool.lifecycle, PoolLifecycle::Withdrawn);
                    }
                    Err(_) => prop_assert_eq!(&pool, &before),
                },
            }

            prop_assert_eq!(pool.initial_k, initial_k);
            prop_assert_eq!(pool.k, initial_k);
        }
    }
}
