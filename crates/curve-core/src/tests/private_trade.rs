use super::fixture::{
    HOLDER, NS, PROGRAM, TOKEN0, TOKEN1, answer_reads, ata_transfers, call, event_kinds, handle,
    namespace, owner, pool_id, pool_state, reply_to, start,
};
use crate::{
    Error, Message, PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID, PoolAccount,
    events::{SaleEventKindV1, TradeFormV1},
    token_custody::{TOKEN_PROGRAM_ACCOUNT_ID, ata, ata_actor},
};
use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response},
};

const OUTPUT: AccountId = AccountId::new([71; 32]);
const CHANGE: AccountId = AccountId::new([72; 32]);

fn buy(payment: u128, min_output: u128, exact_output: Option<u128>) -> Message {
    trade(TOKEN1, payment, min_output, exact_output)
}

fn trade(
    token_in: AccountId,
    payment: u128,
    min_output: u128,
    exact_output: Option<u128>,
) -> Message {
    Message::PrivateTrade {
        token_in,
        payment,
        min_output,
        exact_output,
        output: OUTPUT,
        change: CHANGE,
        now: 1,
    }
}

fn request(state: &PoolAccount, message: Message) -> ReceiveInput {
    call(
        pool_id(),
        borsh::to_vec(state).unwrap().into(),
        Some(Actor::new(HOLDER, PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID)),
        message,
    )
}

fn execute(state: &PoolAccount, message: Message, credited: u128) -> Result<Response, Error> {
    let balances = if matches!(message, Message::PrivateTrade { token_in, .. } if token_in == TOKEN0)
    {
        [800 + credited, 100]
    } else {
        [800, 100 + credited]
    };
    let response = handle(&request(state, message))?;
    answer_reads(response, state, namespace(), balances)
}

fn transfer(definition: AccountId, to: AccountId, amount: u128) -> ata::Message {
    ata::Message::Transfer {
        token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
        definition,
        to,
        amount,
    }
}

#[test]
fn only_the_payment_program_can_start_a_private_trade() {
    let state = pool_state();
    let message = buy(28, 0, None);
    let mut input = request(&state, message.clone());
    input.grants.insert(input.receiver);
    input.grants.insert(ata_actor(HOLDER));
    for from in [
        None,
        Some(Actor::new(HOLDER, PROGRAM)),
        Some(Actor::new(HOLDER, AccountId::default())),
    ] {
        input.from = from;
        assert!(matches!(handle(&input), Err(Error::Unauthorized)));
    }
    input.from = None;
    input.message = borsh::to_vec(&Message::Execute {
        pool: pool_id(),
        instruction: Box::new(message),
    })
    .unwrap();
    assert!(matches!(handle(&input), Err(Error::Unauthorized)));
}

#[test]
fn private_buys_reject_wrong_assets_short_credit_and_allowlists() {
    let mut state = pool_state();
    let wrong = trade(HOLDER, 28, 0, None);
    assert!(matches!(
        execute(&state, wrong, 28),
        Err(Error::InvalidToken)
    ));
    assert!(matches!(
        execute(&state, buy(28, 0, Some(100)), 27),
        Err(Error::Underfunded)
    ));
    state.buy_policy = allowlist();
    for exact_output in [None, Some(100)] {
        assert!(matches!(
            handle(&request(&state, buy(28, 0, exact_output))),
            Err(Error::Unauthorized)
        ));
    }
}

fn allowlist() -> crate::BuyPolicy {
    crate::BuyPolicy::Allowlist(crate::AllowlistPolicy {
        version: 1,
        namespace: *NS.value(),
        sale_policy_id: *pool_id().value(),
        root: [8; 32],
    })
}

#[test]
fn exact_input_sends_all_execution_output_and_ignores_surplus() {
    let state = pool_state();
    let public = answer_reads(
        start(
            &state,
            Message::SwapExactInput {
                token_in: TOKEN1,
                amount_in: 28,
                min_amount_out: 200,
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
    let response = execute(&state, buy(28, 200, None), 128).unwrap();
    assert_eq!(response.post_state, public.post_state);
    assert_eq!(response.validity.timestamps.end(), Some(42_000));
    let [
        SaleEventKindV1::PrivateTrade {
            amount_out,
            form: TradeFormV1::ExactInput,
            payment: 28,
            change: 0,
            ..
        },
    ] = event_kinds(&response)[..]
    else {
        panic!("expected one private trade")
    };
    assert!(amount_out > 200);
    assert_eq!(response.sync_messages.len(), 1);
    assert_eq!(
        ata_transfers(&response),
        [transfer(TOKEN0, OUTPUT, amount_out)]
    );
    assert!(matches!(
        execute(&state, buy(28, amount_out + 1, None), 28),
        Err(Error::InvalidPool)
    ));
}

#[test]
fn exact_output_returns_only_the_unspent_maximum_after_both_fees() {
    let mut state = pool_state();
    state.pool.creator_fee_bps = 200;
    state.creator_fee_recipient = owner();
    let response = execute(&state, buy(150, 0, Some(500)), 150).unwrap();
    let [
        SaleEventKindV1::PrivateTrade {
            form: TradeFormV1::ExactOutput,
            payment: 150,
            amount_in,
            fee_amount,
            creator_fee,
            change,
            ..
        },
    ] = event_kinds(&response)[..]
    else {
        panic!("expected one private trade")
    };
    assert!(creator_fee > 0 && fee_amount > 0 && change > 0);
    assert_eq!(amount_in, 100 + fee_amount + creator_fee);
    assert_eq!(change, 150 - amount_in);
    let updated = PoolAccount::decode(response.post_state.as_ref().unwrap()).unwrap();
    assert_eq!(updated.pool.real_reserve1, 200);
    assert_eq!(updated.pool.fees_accrued, fee_amount);
    assert_eq!(updated.pool.creator_fees_accrued, creator_fee);
    assert_eq!(response.sync_messages.len(), 2);
    for call in &response.sync_messages {
        assert_eq!(call.to, ata_actor(pool_id()));
        assert_eq!(
            call.pda_seeds,
            [crate::compute_pool_pda_seed(NS, TOKEN0, TOKEN1, owner())].into()
        );
        assert!(call.grants.is_empty());
    }
    assert_eq!(
        ata_transfers(&response),
        [
            transfer(TOKEN0, OUTPUT, 500),
            transfer(TOKEN1, CHANGE, change)
        ]
    );
    let exact = execute(&state, buy(amount_in, 0, Some(500)), amount_in).unwrap();
    assert_eq!(response.post_state, exact.post_state);
    assert_eq!(exact.sync_messages.len(), 1);
    assert_eq!(ata_transfers(&exact), [transfer(TOKEN0, OUTPUT, 500)]);
    assert!(matches!(
        execute(&state, buy(amount_in - 1, 0, Some(500)), 150),
        Err(Error::InvalidPool)
    ));
}

#[test]
fn private_buys_share_the_public_block_limit() {
    let mut state = pool_state();
    state.block_allocation = crate::BlockAllocation::new(Some(200)).unwrap();
    state.block_allocation.record(8, 1).unwrap();
    let response = execute(&state, buy(28, 0, Some(200)), 28).unwrap();
    let ready = reply_to(
        response.post_state.unwrap(),
        &response.sync_messages[0],
        borsh::to_vec(&clock_core::Reply::BlockId(8)).unwrap(),
    )
    .unwrap();
    let commit = &response.sync_messages[1];
    assert!(matches!(
        reply_to(ready.post_state.unwrap(), commit, commit.message.clone()),
        Err(Error::BlockAllocationExceeded)
    ));
}

#[test]
fn private_sells_pay_net_collateral_and_return_unused_launch_tokens() {
    let mut state = pool_state();
    state.buy_policy = allowlist();
    state.block_allocation = crate::BlockAllocation::new(Some(1)).unwrap();
    state.pool.creator_fee_bps = 200;
    state.creator_fee_recipient = owner();
    for (form, payment, exact_output, change) in [
        (TradeFormV1::ExactInput, 667, None, 0),
        (TradeFormV1::ExactOutput, 700, Some(38), 33),
    ] {
        let response = execute(
            &state,
            trade(TOKEN0, payment, 38, exact_output),
            payment + 10,
        )
        .unwrap();
        let updated = PoolAccount::decode(response.post_state.as_ref().unwrap()).unwrap();
        assert_eq!(updated.pool.real_reserve0, 1467);
        assert_eq!(updated.pool.real_reserve1, 60);
        assert_eq!(updated.pool.fees_accrued, 1);
        assert_eq!(updated.pool.creator_fees_accrued, 1);
        assert_eq!(updated.block_allocation, state.block_allocation);
        let [
            SaleEventKindV1::PrivateTrade {
                form: actual_form,
                amount_in: 667,
                gross_output: 40,
                amount_out: 38,
                fee_definition,
                fee_amount: 1,
                creator_fee: 1,
                change: actual_change,
                ..
            },
        ] = event_kinds(&response)[..]
        else {
            panic!("expected a private sell")
        };
        assert_eq!(actual_form, form);
        assert_eq!(fee_definition, *TOKEN1.value());
        assert_eq!(actual_change, change);
        let mut transfers = vec![transfer(TOKEN1, OUTPUT, 38)];
        if change > 0 {
            transfers.push(transfer(TOKEN0, CHANGE, change));
        }
        assert_eq!(ata_transfers(&response), transfers);
        for call in &response.sync_messages {
            assert_eq!(
                call.pda_seeds,
                [crate::compute_pool_pda_seed(NS, TOKEN0, TOKEN1, owner())].into()
            );
        }
    }
}

#[test]
fn private_sells_enforce_limits_custody_and_buy_only_mode() {
    let mut state = pool_state();
    assert!(matches!(
        execute(&state, trade(TOKEN0, 667, 40, None), 667),
        Err(Error::InvalidPool)
    ));
    assert!(matches!(
        execute(&state, trade(TOKEN0, 666, 0, Some(39)), 700),
        Err(Error::InvalidPool)
    ));
    assert!(matches!(
        execute(&state, trade(TOKEN0, 700, 40, Some(39)), 700),
        Err(Error::InvalidMessage)
    ));
    for exact_output in [None, Some(39)] {
        let message = trade(TOKEN0, 700, 0, exact_output);
        assert!(matches!(
            execute(&state, message.clone(), 699),
            Err(Error::Underfunded)
        ));
        state.allowed_input_token = Some(pool::TokenSide::Token1);
        assert!(matches!(
            execute(&state, message, 700),
            Err(Error::Restricted)
        ));
        state.allowed_input_token = None;
    }
}
