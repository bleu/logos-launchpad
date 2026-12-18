use super::{PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID, tests::fixture};
use crate::{
    BlockAllocation, BuyPolicy, Error, Message, PoolAccount, PoolMode, QuoteRequest, TradeControl,
    TradeMode, handle, quote_trade,
};
use curve_core::{
    Config,
    events::{SaleEventKindV1, SaleEventV1, TradeFormV1},
    token_custody::{
        TOKEN_PROGRAM_ACCOUNT_ID, ata, ata_actor, holding_address, token, token_actor,
    },
};
use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, StateReply},
};

const OUTPUT: AccountId = AccountId::new([71; 32]);
const CHANGE: AccountId = AccountId::new([72; 32]);
const PAYMENT: u128 = 120;

fn sale(weighted: bool) -> (PoolAccount, Config) {
    let (mut state, mut config) = fixture();
    state.trade_control = TradeControl::Running;
    state.trade_mode = TradeMode::BuyAndSell;
    state.recorded_collateral = 800;
    state.creator_fee_bps = 200;
    config.protocol_fee_bps = 100;
    if weighted {
        state.mode = PoolMode::Weighted {
            token_weight_start: crate::WEIGHT_TOTAL * 3 / 4,
            token_weight_end: crate::WEIGHT_TOTAL / 4,
            collateral_seed: 100,
            pricing_collateral: state.recorded_collateral,
            checkpoint_time: 0,
            checkpoint_token_weight: 0,
        };
    }
    (state, config)
}

fn trade(token_in: AccountId, exact_output: Option<u128>) -> Message {
    Message::PrivateTrade {
        token_in,
        payment: PAYMENT,
        min_output: 1,
        exact_output,
        output: OUTPUT,
        change: CHANGE,
        now: 100,
    }
}

fn request(state: &PoolAccount, message: Message) -> ReceiveInput {
    let program = AccountId::new([8; 32]);
    let pool = crate::compute_pool_pda(
        state.namespace,
        program,
        state.token_definition_id,
        state.collateral_definition_id,
        state.factory_owner,
    );
    ReceiveInput {
        receiver: Actor::new(pool, program),
        from: Some(Actor::new(
            AccountId::new([55; 32]),
            PRIVATE_PAYMENT_PROGRAM_ACCOUNT_ID,
        )),
        grants: Default::default(),
        pre_state: borsh::to_vec(state).unwrap().into(),
        message: borsh::to_vec(&message).unwrap(),
    }
}

fn execute(
    state: &PoolAccount,
    config: &Config,
    message: Message,
    credit: u128,
    clock: u64,
) -> Result<Response, Error> {
    let Message::PrivateTrade { token_in, .. } = message else {
        unreachable!()
    };
    let mut input = request(state, message);
    let mut response = handle(&input, state.factory_program_id)?;
    let commit = response.sync_messages[1].clone();
    assert_eq!(commit.to, input.receiver);
    assert!(commit.grants.is_empty());
    let holding = |definition, amount| {
        token::TokenState::Holding(token::TokenHolding {
            definition_id: definition,
            balance: amount + if token_in == definition { credit } else { 0 },
        })
        .encode()
    };
    for (from, bytes) in [
        (
            Actor::new(
                curve_core::compute_config_pda(state.namespace, state.namespace_program_id),
                state.namespace_program_id,
            ),
            borsh::to_vec(config).unwrap(),
        ),
        (
            token_actor(holding_address(
                input.receiver.account_id,
                state.collateral_definition_id,
            )),
            holding(
                state.collateral_definition_id,
                state.collateral_liability()?,
            ),
        ),
        (
            token_actor(holding_address(
                input.receiver.account_id,
                state.token_definition_id,
            )),
            holding(state.token_definition_id, state.remaining_inventory),
        ),
    ] {
        assert_eq!(response.sync_messages[0].to, from);
        input.from = Some(from);
        input.pre_state = response.post_state.unwrap();
        input.message = borsh::to_vec(&StateReply {
            state: bytes.into(),
        })
        .unwrap();
        response = handle(&input, state.factory_program_id)?;
    }
    for reply in [
        (state.mode != PoolMode::FixedPrice).then_some(clock_core::Reply::Timestamp(clock * 1000)),
        (state.block_allocation.limit.is_some() && token_in == state.collateral_definition_id)
            .then_some(clock_core::Reply::BlockId(42)),
    ]
    .into_iter()
    .flatten()
    {
        assert_eq!(response.sync_messages[0].to, crate::pricing_clock::actor());
        input.from = Some(crate::pricing_clock::actor());
        input.pre_state = response.post_state.unwrap();
        input.message = borsh::to_vec(&reply).unwrap();
        response = handle(&input, state.factory_program_id)?;
    }
    assert!(response.sync_messages.is_empty());
    input.from = Some(input.receiver);
    input.pre_state = response.post_state.unwrap();
    input.message = commit.message;
    handle(&input, state.factory_program_id)
}

#[test]
fn private_trades_match_quotes_and_pay_blinded_holdings_directly() {
    for weighted in [false, true] {
        let (state, config) = sale(weighted);
        for (quote_request, exact) in [
            (
                QuoteRequest::BuyExactInput {
                    collateral_in: PAYMENT,
                    min_tokens_out: 1,
                },
                None,
            ),
            (
                QuoteRequest::BuyExactOutput {
                    tokens_out: 50,
                    max_collateral_in: PAYMENT,
                },
                Some(50),
            ),
            (
                QuoteRequest::SellExactInput {
                    tokens_in: PAYMENT,
                    min_collateral_out: 1,
                },
                None,
            ),
            (
                QuoteRequest::SellExactOutput {
                    collateral_out: 50,
                    max_tokens_in: PAYMENT,
                },
                Some(50),
            ),
        ] {
            let sell = quote_request.is_sell();
            let (token_in, token_out) = if sell {
                (state.token_definition_id, state.collateral_definition_id)
            } else {
                (state.collateral_definition_id, state.token_definition_id)
            };
            let quote = quote_trade(&state, quote_request, config.protocol_fee_bps, 150).unwrap();
            let response =
                execute(&state, &config, trade(token_in, exact), PAYMENT + 10, 150).unwrap();
            let updated = PoolAccount::decode(response.post_state.as_ref().unwrap()).unwrap();
            assert_eq!(updated.accrued_fees, quote.protocol_fee);
            assert_eq!(updated.accrued_creator_fees, quote.creator_fee);
            assert_eq!(
                updated.remaining_inventory,
                if sell {
                    800 + quote.amount_in
                } else {
                    800 - quote.amount_out
                }
            );
            assert_eq!(
                updated.recorded_collateral,
                if sell {
                    800 - quote.gross_collateral
                } else {
                    800 + quote.net_collateral
                }
            );
            assert_eq!(response.validity.timestamps.start(), Some(100_000));
            assert_eq!(response.validity.timestamps.end(), Some(200_000));
            if weighted {
                assert!(
                    matches!(updated.mode, PoolMode::Weighted {checkpoint_time: 150, pricing_collateral, ..} if pricing_collateral == updated.recorded_collateral)
                );
            }
            let event: SaleEventV1 =
                borsh::from_slice(&response.events.last().unwrap().data).unwrap();
            assert_eq!(
                event.kind,
                SaleEventKindV1::PrivateTrade {
                    form: if exact.is_some() {
                        TradeFormV1::ExactOutput
                    } else {
                        TradeFormV1::ExactInput
                    },
                    token_in: *token_in.value(),
                    token_out: *token_out.value(),
                    amount_in: quote.amount_in,
                    amount_out: quote.amount_out,
                    gross_output: if sell {
                        quote.gross_collateral
                    } else {
                        quote.amount_out
                    },
                    pricing_input: if sell {
                        quote.amount_in
                    } else {
                        quote.net_collateral
                    },
                    fee_definition: *state.collateral_definition_id.value(),
                    fee_amount: quote.protocol_fee,
                    fee_bps: config.protocol_fee_bps,
                    creator_fee: quote.creator_fee,
                    creator_fee_bps: quote.creator_fee_bps,
                    pricing_time: weighted.then_some(150),
                    payment: PAYMENT,
                    change: PAYMENT - quote.amount_in,
                }
            );
            let mut expected = vec![(token_out, OUTPUT, quote.amount_out)];
            if exact.is_some() {
                expected.push((token_in, CHANGE, PAYMENT - quote.amount_in));
            }
            assert_eq!(response.sync_messages.len(), expected.len());
            let pool = request(&state, Message::ReadState).receiver.account_id;
            for (call, (definition, to, amount)) in response.sync_messages.iter().zip(expected) {
                assert_eq!(call.to, ata_actor(pool));
                assert!(call.grants.is_empty());
                assert_eq!(
                    call.pda_seeds,
                    [crate::compute_pool_pda_seed(
                        state.namespace,
                        state.token_definition_id,
                        state.collateral_definition_id,
                        state.factory_owner
                    )]
                    .into()
                );
                assert_eq!(
                    borsh::from_slice::<ata::Message>(&call.message).unwrap(),
                    ata::Message::Transfer {
                        token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
                        definition,
                        to,
                        amount
                    }
                );
            }
        }
    }
}

#[test]
fn private_trades_require_the_pinned_guest_and_valid_payment_terms() {
    let (state, _) = sale(false);
    let buy = trade(state.collateral_definition_id, None);
    let mut input = request(&state, buy.clone());
    input.grants.insert(input.receiver);
    for from in [
        None,
        Some(Actor::new(OUTPUT, input.receiver.program_account_id)),
        Some(Actor::new(OUTPUT, AccountId::default())),
    ] {
        input.from = from;
        assert_eq!(
            handle(&input, state.factory_program_id).err(),
            Some(Error::Unauthorized)
        );
    }
    input.message = borsh::to_vec(&Message::Execute {
        pool: input.receiver.account_id,
        instruction: Box::new(buy),
    })
    .unwrap();
    assert_eq!(
        handle(&input, state.factory_program_id).err(),
        Some(Error::Unauthorized)
    );
    assert_eq!(
        handle(
            &request(&state, trade(OUTPUT, None)),
            state.factory_program_id
        )
        .err(),
        Some(Error::InvalidDefinition)
    );
    for case in 0..5 {
        let mut message = trade(state.collateral_definition_id, Some(50));
        if let Message::PrivateTrade {
            payment,
            output,
            change,
            min_output,
            ..
        } = &mut message
        {
            match case {
                0 => *payment = 0,
                1 => *output = AccountId::default(),
                2 => *change = AccountId::default(),
                3 => *change = *output,
                _ => *min_output = 51,
            }
        }
        assert_eq!(
            handle(&request(&state, message), state.factory_program_id).err(),
            Some(Error::InvalidMessage)
        );
    }
}

#[test]
fn surplus_cannot_cover_slippage_for_private_buys_or_sells() {
    for weighted in [false, true] {
        let (state, config) = sale(weighted);
        for definition in [state.token_definition_id, state.collateral_definition_id] {
            for exact in [None, Some(50)] {
                let mut message = trade(definition, exact);
                if let Message::PrivateTrade {
                    payment,
                    min_output,
                    ..
                } = &mut message
                {
                    if exact.is_some() {
                        *payment = 10;
                    } else {
                        *min_output = 300;
                    }
                }
                assert_eq!(
                    execute(&state, &config, message, 500, 150).err(),
                    Some(Error::Slippage)
                );
            }
        }
    }
}

#[test]
fn private_trades_enforce_mode_clock_limits_and_vault_coverage() {
    for weighted in [false, true] {
        let (mut state, mut config) = sale(weighted);
        let buy = trade(state.collateral_definition_id, Some(50));
        let sell = trade(state.token_definition_id, Some(50));
        for message in [buy.clone(), sell.clone()] {
            assert_eq!(
                execute(&state, &config, message.clone(), PAYMENT - 1, 150).err(),
                Some(Error::Underfunded)
            );
            config.emergency.is_frozen = true;
            assert_eq!(
                execute(&state, &config, message.clone(), PAYMENT, 150).err(),
                Some(Error::Frozen)
            );
            config.emergency.is_frozen = false;
            if weighted {
                assert_eq!(
                    execute(&state, &config, message, PAYMENT, 200).err(),
                    Some(Error::Closed)
                );
            }
        }
        state.trade_mode = TradeMode::BuyOnly;
        assert_eq!(
            execute(&state, &config, sell.clone(), PAYMENT, 150).err(),
            Some(Error::TradeDirectionUnsupported)
        );
        state.block_allocation = BlockAllocation::new(Some(50)).unwrap();
        state.block_allocation.record(42, 1).unwrap();
        assert_eq!(
            execute(&state, &config, buy.clone(), PAYMENT, 150).err(),
            Some(Error::BlockAllocationExceeded)
        );
        state.trade_mode = TradeMode::BuyAndSell;
        state.buy_policy = BuyPolicy::Allowlist(crate::AllowlistPolicy {
            version: 1,
            namespace: *state.namespace.value(),
            sale_policy_id: *request(&state, Message::ReadState)
                .receiver
                .account_id
                .value(),
            root: [9; 32],
        });
        assert_eq!(
            execute(&state, &config, buy, PAYMENT, 150).err(),
            Some(Error::Unauthorized)
        );
        let response = execute(&state, &config, sell, PAYMENT, 150).unwrap();
        let updated = PoolAccount::decode(response.post_state.as_ref().unwrap()).unwrap();
        assert_eq!(updated.block_allocation, state.block_allocation);
    }
}
