use super::fixture::{
    HOLDER, NS, PROGRAM, TOKEN0, TOKEN1, answer_reads, ata_transfers, event_kinds, handle,
    namespace, owner, pool_id, pool_state, start,
};
use crate::{
    Config, Message, PoolAccount,
    token_custody::{
        ATA_PROGRAM_ACCOUNT_ID, TOKEN_PROGRAM_ACCOUNT_ID, ata, ata_actor, holding_address,
    },
};
use lee_core::account::Actor;
use lee_core::program::ReceiveInput;

#[test]
fn curve_exact_output_sell_uses_the_first_gross_that_pays_the_receipt() {
    let mut state = pool_state();
    state.allowed_input_token = Some(pool::TokenSide::Token0);
    state.creator_fee_recipient = HOLDER;
    state.pool.creator_fee_bps = 250;
    let mut config = Config::decode(&namespace()).unwrap();
    config.protocol_fee_bps = 250;
    let response = answer_reads(
        start(
            &state,
            Message::SellExactOutput {
                amount_out: 38,
                max_amount_in: 700,
                now: 1,
            },
        )
        .unwrap(),
        &state,
        borsh::to_vec(&config).unwrap().into(),
        [800, 100],
    )
    .unwrap();

    assert!(matches!(
        event_kinds(&response).as_slice(),
        [sale_policy::events::SaleEventKindV1::Trade {
            form: sale_policy::events::TradeFormV1::ExactOutput,
            amount_in: 667,
            gross_output: 40,
            amount_out: 38,
            fee_amount: 1,
            creator_fee: 1,
            ..
        }]
    ));
}

#[test]
fn exact_output_sells_keep_the_initial_k() {
    let mut state = pool_state();
    state.creator_fee_recipient = HOLDER;
    state.pool.creator_fee_bps = 250;
    let mut config = Config::decode(&namespace()).unwrap();
    config.protocol_fee_bps = 250;
    let config: lee_core::account::ActorState = borsh::to_vec(&config).unwrap().into();
    let sell = |max_amount_in| Message::SellExactOutput {
        amount_out: 38,
        max_amount_in,
        now: 1,
    };
    let first = answer_reads(
        start(&state, sell(667)).unwrap(),
        &state,
        config.clone(),
        [800, 100],
    )
    .unwrap();
    let state = PoolAccount::decode(&first.post_state.unwrap()).unwrap();
    let second = answer_reads(
        start(&state, sell(3333)).unwrap(),
        &state,
        config,
        [1467, 62],
    )
    .unwrap();

    assert!(matches!(
        event_kinds(&second).as_slice(),
        [sale_policy::events::SaleEventKindV1::Trade {
            amount_in: 3333,
            amount_out: 38,
            ..
        }]
    ));
}

#[test]
fn exact_output_sell_requires_real_reserve_for_the_gross_collateral() {
    let mut state = pool_state();
    state.creator_fee_recipient = HOLDER;
    state.pool.creator_fee_bps = 250;
    state.pool.fees_accrued = 10;
    let mut config = Config::decode(&namespace()).unwrap();
    config.protocol_fee_bps = 250;
    let message = Message::SellExactOutput {
        amount_out: 38,
        max_amount_in: 667,
        now: 1,
    };
    // The receipt and namespace fee fit in 39, but the gross is 40.
    for (reserve, expected) in [(40, None), (39, Some(crate::Error::InvalidPool))] {
        state.pool.real_reserve1 = reserve;
        assert_eq!(
            answer_reads(
                start(&state, message.clone()).unwrap(),
                &state,
                borsh::to_vec(&config).unwrap().into(),
                [800, 100],
            )
            .err(),
            expected
        );
    }
}

#[test]
fn exact_output_sell_keeps_the_approved_cap_after_a_live_fee_change() {
    let mut state = pool_state();
    state.creator_fee_recipient = HOLDER;
    state.pool.creator_fee_bps = 250;
    let mut config = Config::decode(&namespace()).unwrap();
    for (fee_bps, cap, expected) in [
        (250, 667, None),
        (250, 666, Some(crate::Error::InvalidPool)),
        (1000, 667, Some(crate::Error::InvalidPool)),
    ] {
        config.protocol_fee_bps = fee_bps;
        let message = Message::SellExactOutput {
            amount_out: 38,
            max_amount_in: cap,
            now: 1,
        };
        assert_eq!(
            answer_reads(
                start(&state, message).unwrap(),
                &state,
                borsh::to_vec(&config).unwrap().into(),
                [800, 100],
            )
            .err(),
            expected,
            "namespace fee {fee_bps}, cap {cap}"
        );
    }
}

#[test]
fn neutral_input_restrictions_apply_to_both_buy_forms_and_sells() {
    let mut state = pool_state();
    state.allowed_input_token = Some(pool::TokenSide::Token0);
    for message in [
        Message::SwapExactInput {
            amount_in: 28,
            min_amount_out: 0,
            token_in: TOKEN1,
            membership: None,
            now: 1,
        },
        Message::SwapExactOutput {
            amount_out: 200,
            max_amount_in: 100,
            token_in: TOKEN1,
            membership: None,
            now: 1,
        },
    ] {
        assert!(matches!(
            answer_reads(
                start(&state, message).unwrap(),
                &state,
                namespace(),
                [800, 100]
            ),
            Err(crate::Error::Restricted)
        ));
    }
    // Factory BuyOnly pools save this input restriction.
    state.allowed_input_token = Some(pool::TokenSide::Token1);
    for message in [
        Message::SwapExactInput {
            amount_in: 250,
            min_amount_out: 0,
            token_in: TOKEN0,
            membership: None,
            now: 1,
        },
        Message::SellExactOutput {
            amount_out: 19,
            max_amount_in: 250,
            now: 1,
        },
    ] {
        assert!(matches!(
            answer_reads(
                start(&state, message).unwrap(),
                &state,
                namespace(),
                [800, 100]
            ),
            Err(crate::Error::Restricted)
        ));
    }
    state.allowed_input_token = None;
    assert!(
        answer_reads(
            start(
                &state,
                Message::SwapExactOutput {
                    amount_out: 19,
                    max_amount_in: 1000,
                    token_in: TOKEN0,
                    membership: None,
                    now: 1
                }
            )
            .unwrap(),
            &state,
            namespace(),
            [800, 100]
        )
        .is_err()
    );
}

#[test]
fn live_fee_changes_respect_buy_and_sell_slippage() {
    let state = pool_state();
    let mut high = Config::decode(&namespace()).unwrap();
    high.protocol_fee_bps = 1000;
    for message in [
        Message::SwapExactInput {
            amount_in: 250,
            min_amount_out: 19,
            token_in: TOKEN0,
            membership: None,
            now: 1,
        },
        Message::SwapExactInput {
            amount_in: 28,
            min_amount_out: 205,
            token_in: TOKEN1,
            membership: None,
            now: 1,
        },
        Message::SwapExactOutput {
            amount_out: 200,
            max_amount_in: 26,
            token_in: TOKEN1,
            membership: None,
            now: 1,
        },
    ] {
        assert!(
            answer_reads(
                start(&state, message.clone()).unwrap(),
                &state,
                namespace(),
                [800, 100]
            )
            .is_ok()
        );
        assert!(
            answer_reads(
                start(&state, message).unwrap(),
                &state,
                borsh::to_vec(&high).unwrap().into(),
                [800, 100]
            )
            .is_err()
        );
    }
}

#[test]
fn swaps_require_inclusion_before_expiry_without_client_time_freshness() {
    let mut state = pool_state();
    state.pool.close_timestamp = Some(1_700_000_042);
    for message in [
        Message::SwapExactInput {
            amount_in: 28,
            min_amount_out: 0,
            token_in: TOKEN1,
            membership: None,
            now: 1_700_000_001,
        },
        Message::SwapExactOutput {
            amount_out: 200,
            max_amount_in: 100,
            token_in: TOKEN1,
            membership: None,
            now: 1_700_000_001,
        },
    ] {
        let response = answer_reads(
            start(&state, message).unwrap(),
            &state,
            namespace(),
            [800, 100],
        )
        .unwrap();
        assert_eq!(response.validity.timestamps.start(), None);
        assert_eq!(response.validity.timestamps.end(), Some(1_700_000_042_000));
        assert_eq!(
            PoolAccount::decode(response.post_state.as_ref().unwrap())
                .unwrap()
                .pool
                .close_timestamp,
            state.pool.close_timestamp
        );
    }
}

#[test]
fn exact_input_sell_uses_live_collateral_fee_and_synchronous_token_transfers() {
    let state = pool_state();
    let response = answer_reads(
        start(
            &state,
            Message::SwapExactInput {
                amount_in: 250,
                min_amount_out: 19,
                token_in: TOKEN0,
                membership: None,
                now: 1,
            },
        )
        .unwrap(),
        &state,
        namespace(),
        [800, 100],
    )
    .unwrap();
    let updated = PoolAccount::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(
        (
            updated.pool.real_reserve0,
            updated.pool.real_reserve1,
            updated.pool.fees_accrued
        ),
        (1050, 80, 1)
    );
    let [debit, create, payout] = response.sync_messages.as_slice() else {
        panic!("expected the input transfer, output ATA creation and output transfer");
    };
    assert_eq!(debit.to, ata_actor(HOLDER));
    assert_eq!(debit.grants, [ata_actor(HOLDER)].into());
    assert_eq!(create.to, ata_actor(ATA_PROGRAM_ACCOUNT_ID));
    assert!(create.grants.is_empty());
    assert_eq!(payout.to, ata_actor(pool_id()));
    assert_eq!(
        [debit, create, payout]
            .map(|call| borsh::from_slice::<ata::Message>(&call.message).unwrap()),
        [
            ata::Message::Transfer {
                token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
                definition: TOKEN0,
                to: holding_address(pool_id(), TOKEN0),
                amount: 250,
            },
            ata::Message::Create {
                token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
                definition: TOKEN1,
                owner: HOLDER,
            },
            ata::Message::Transfer {
                token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
                definition: TOKEN1,
                to: holding_address(HOLDER, TOKEN1),
                amount: 19,
            },
        ]
    );
    assert!(
        response
            .sync_messages
            .last()
            .unwrap()
            .pda_seeds
            .contains(&crate::compute_pool_pda_seed(NS, TOKEN0, TOKEN1, owner()))
    );
    assert_eq!(response.validity.timestamps.start(), None);
    assert_eq!(response.validity.timestamps.end(), Some(42_000));
}

#[test]
fn exact_output_buy_caps_full_collateral_input_including_live_fees() {
    let state = pool_state();
    let mut config = Config::decode(&namespace()).unwrap();
    config.protocol_fee_bps = 1000;
    let message = Message::SwapExactOutput {
        amount_out: 200,
        max_amount_in: 28,
        token_in: TOKEN1,
        membership: None,
        now: 1,
    };
    let response = answer_reads(
        start(&state, message).unwrap(),
        &state,
        borsh::to_vec(&config).unwrap().into(),
        [800, 100],
    )
    .unwrap();
    let updated = PoolAccount::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(
        (
            updated.pool.real_reserve0,
            updated.pool.real_reserve1,
            updated.pool.fees_accrued
        ),
        (600, 125, 3)
    );
    let transfers = ata_transfers(&response);
    assert_eq!(
        transfers,
        vec![
            ata::Message::Transfer {
                token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
                definition: TOKEN1,
                to: holding_address(pool_id(), TOKEN1),
                amount: 28
            },
            ata::Message::Transfer {
                token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
                definition: TOKEN0,
                to: holding_address(HOLDER, TOKEN0),
                amount: 200
            }
        ]
    );
}

#[test]
fn final_buys_keep_pretrade_expiry_bounds_and_match_pure_pool_quotes() {
    for exact_output in [false, true] {
        let mut state = pool_state();
        state.pool = pool::Pool::create(pool::PoolCreateParams {
            token0_amount: 80,
            token1_amount: 100,
            virtual_reserve0: 100,
            virtual_reserve1: 100,
            ending_policy: crate::EndingPolicy::Either,
            creator_fee_bps: 0,
            close_timestamp: Some(42),
            close_on_depletion: Some(pool::TokenSide::Token0),
        })
        .unwrap();
        let mut expected = state.pool.clone();
        let (message, quote) = if exact_output {
            (
                Message::SwapExactOutput {
                    amount_out: 80,
                    max_amount_in: 1000,
                    token_in: TOKEN1,
                    membership: None,
                    now: 41,
                },
                expected
                    .swap_exact_output(pool::ExactOutputSwap {
                        token_in: pool::TokenSide::Token1,
                        amount_out: 80,
                        max_amount_in: 1000,
                        pool_fee_bps: 0,
                        protocol_fee_bps: 100,
                        now: 41,
                    })
                    .unwrap(),
            )
        } else {
            (
                Message::SwapExactInput {
                    amount_in: 405,
                    min_amount_out: 80,
                    token_in: TOKEN1,
                    membership: None,
                    now: 41,
                },
                expected
                    .swap_exact_input(pool::ExactInputSwap {
                        token_in: pool::TokenSide::Token1,
                        amount_in: 405,
                        min_amount_out: 80,
                        pool_fee_bps: 0,
                        protocol_fee_bps: 100,
                        now: 41,
                    })
                    .unwrap(),
            )
        };
        assert_eq!(quote.amount_out, 80);
        let response = answer_reads(
            start(&state, message).unwrap(),
            &state,
            namespace(),
            [80, 100],
        )
        .unwrap();
        assert_eq!(response.validity.timestamps.start(), None);
        assert_eq!(response.validity.timestamps.end(), Some(42_000));
        assert!(response.validity.timestamps.is_valid_for(41_999));
        assert!(!response.validity.timestamps.is_valid_for(42_000));
        let closed = PoolAccount::decode(response.post_state.as_ref().unwrap()).unwrap();
        assert_eq!(closed.pool, expected);
        assert!(closed.closure_observed);
        assert_eq!(closed.pool.lifecycle, pool::PoolLifecycle::Closed);
        let events = event_kinds(&response);
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[1],
            crate::events::SaleEventKindV1::Closed {
                reason: crate::events::ClosureReasonV1::Depleted {
                    definition: *TOKEN0.value()
                },
                inclusion_bounds: crate::events::EventTimeBoundsV1 {
                    at_least: None,
                    before: Some(42)
                },
            }
        );
        let withdrawn = answer_reads(
            start(&closed, Message::WithdrawReserves { now: 1 }).unwrap(),
            &closed,
            namespace(),
            [0, expected.real_reserve1 + expected.fees_accrued],
        )
        .unwrap();
        assert_eq!(withdrawn.validity.timestamps.start(), None);
        assert!(
            event_kinds(&withdrawn)
                .iter()
                .all(|event| !matches!(event, crate::events::SaleEventKindV1::Closed { .. }))
        );
    }
}

#[test]
fn capped_curve_buys_share_one_allowance_and_bind_inclusion() {
    let mut state = pool_state();
    state.block_allocation = crate::BlockAllocation::new(Some(200)).unwrap();

    let execute = |state: &PoolAccount, message, block| {
        let response = answer_reads(
            start(state, message)?,
            state,
            namespace(),
            [
                state.pool.real_reserve0,
                state.pool.real_reserve1 + state.pool.fees_accrued,
            ],
        )?;
        let reply = borsh::to_vec(&clock_core::Reply::BlockId(block)).unwrap();
        let call = |from| ReceiveInput {
            receiver: Actor::new(pool_id(), PROGRAM),
            from: Some(from),
            grants: Default::default(),
            pre_state: response.post_state.clone().unwrap(),
            message: reply.clone(),
        };
        assert!(matches!(
            handle(&call(Actor::new(HOLDER, PROGRAM))),
            Err(crate::Error::Unauthorized)
        ));
        let ready = handle(&call(clock_core::clock_actor()))?;
        let commit = &response.sync_messages[1];
        handle(&ReceiveInput {
            receiver: commit.to,
            from: Some(commit.to),
            grants: commit.grants.clone(),
            pre_state: ready.post_state.unwrap(),
            message: commit.message.clone(),
        })
    };

    let buy = Message::SwapExactOutput {
        token_in: TOKEN1,
        amount_out: 200,
        max_amount_in: 100,
        now: 1,
        membership: None,
    };
    let first = execute(&state, buy, 8).unwrap();
    assert_eq!(first.validity.blocks.start(), Some(9));
    assert_eq!(first.validity.blocks.end(), Some(10));
    state = PoolAccount::decode(&first.post_state.unwrap()).unwrap();
    assert_eq!(state.block_allocation.tokens_sold, 200);

    let buy = Message::SwapExactInput {
        token_in: TOKEN1,
        amount_in: 10,
        min_amount_out: 1,
        now: 1,
        membership: None,
    };
    assert!(matches!(
        execute(&state, buy.clone(), 8),
        Err(crate::Error::BlockAllocationExceeded)
    ));
    let next = execute(&state, buy, 9).unwrap();
    let state = PoolAccount::decode(&next.post_state.unwrap()).unwrap();
    assert_eq!(state.block_allocation.observed_block, Some(9));
    assert!((1..200).contains(&state.block_allocation.tokens_sold));
}
