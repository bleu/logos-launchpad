use super::*;

#[tokio::test]
async fn a_capped_buy_rejects_a_clock_read_older_than_the_pool_allocation() {
    let mut transport = capped_trade_fixture();
    save_clock(&mut transport, 11);
    let result = trade_client(&transport)
        .quote(pool_address(), Trade::BuyExactOutput { tokens: 400 })
        .await;
    assert!(
        matches!(result, Err(ClientError::CurveAllocationClockBehind)),
        "{result:?}"
    );
}

#[tokio::test]
async fn exact_output_buy_offers_all_tokens_for_the_same_total_within_the_block_limit() {
    let mut transport = trade_fixture();
    let mut state = valid_factory_state(sale());
    state.virtual_token_reserve = 1_000;
    state.virtual_collateral_reserve = 10;
    state.per_block_token_limit = Some(800);
    let mut pool = matching_factory_pool(&state);
    pool.block_allocation.limit = Some(800);
    pool.block_allocation.observed_block = Some(12);
    pool.block_allocation.tokens_sold = 1;
    save_trade_state(&mut transport, &state, &pool);

    for (block, tokens, total, offer) in [
        (12, 799, 41, None),
        (13, 795, 40, None),
        (13, 799, 41, Some(800)),
        (13, 800, 41, None),
    ] {
        save_clock(&mut transport, block);
        let trade = Trade::BuyExactOutput { tokens };
        let quote = trade_client(&transport)
            .quote(pool_address(), trade)
            .await
            .unwrap();
        assert_eq!(quote.trade, trade);
        assert_eq!(quote.amounts.amount_out, tokens);
        assert_eq!(quote.amounts.amount_in, total);
        assert_eq!(quote.same_total_tokens, offer);
    }
}

#[tokio::test]
async fn the_last_curve_token_costs_one_unit_before_the_namespace_fee() {
    let mut transport = trade_fixture();
    let mut state = valid_factory_state(sale());
    state.virtual_token_reserve = 1_000;
    state.virtual_collateral_reserve = 10;
    let mut pool = matching_factory_pool(&state);
    // A buyer took 799 tokens for 40 net collateral.
    pool.pool.virtual_reserve0 = 201;
    pool.pool.virtual_reserve1 = 50;
    pool.pool.real_reserve0 = 1;
    pool.pool.real_reserve1 = 40;
    pool.pool.fees_accrued = 1;
    save_trade_state(&mut transport, &state, &pool);

    let prepared = trade_client(&transport)
        .prepare(
            pool_address(),
            Trade::BuyExactOutput { tokens: 1 },
            AccountId::new([60; 32]),
        )
        .await
        .unwrap();
    let quote = prepared.quote();
    assert_eq!(quote.amounts.amount_in, 2);
    assert_eq!(quote.amounts.protocol_fee, 1);
    assert_eq!(quote.bound, TradeBound::MaxInput(2));
    assert_eq!(quote.same_total_tokens, None);
}

#[tokio::test]
async fn exact_output_buy_defaults_to_one_percent_of_the_full_debit() {
    let transport = trade_fixture();
    let deployments = [TrustedDeployment {
        image_id: None,
        ..DEPLOYMENT
    }];
    let quote = TradeClient::new(&transport, &deployments)
        .with_time(|| Ok(1))
        .quote(pool_address(), Trade::BuyExactOutput { tokens: 400 })
        .await
        .unwrap();

    assert_eq!(quote.sale, SaleSelection::BondingCurve(sale()));
    assert_eq!(quote.limit, TradeLimit::SlippageBps(100));
    assert_eq!(quote.bound, TradeBound::MaxInput(272));
    assert_eq!(quote.amounts.amount_in, 270);
    assert_eq!(quote.amounts.amount_out, 400);
    assert_eq!(quote.amounts.protocol_fee, 6);
    assert_eq!(quote.amounts.creator_fee, 14);
    assert_eq!(quote.amounts.creator_fee_bps, 500);
}

#[tokio::test]
async fn quote_caps_creator_fee_after_a_namespace_increase() {
    let mut transport = trade_fixture();
    save_namespace_config(&mut transport, &config_with_fee(9_500));
    let quote = trade_client(&transport)
        .quote(pool_address(), Trade::BuyExactOutput { tokens: 400 })
        .await
        .unwrap();
    assert_eq!(quote.amounts.amount_in, 2_500_000);
    assert_eq!(quote.amounts.creator_fee, 124_750);
    assert_eq!(quote.amounts.creator_fee_bps, 499);
}

#[tokio::test]
async fn curve_quotes_disclose_opt_in_and_reject_an_exercised_early_close() {
    use curve_core::{EarlyCloseControl, EarlyClosePolicy};

    let mut transport = trade_fixture();
    let (state, mut pool) = trade_state();
    let buy = Trade::BuyExactOutput { tokens: 100 };
    pool.early_close = EarlyCloseControl::Disabled;
    save_trade_state(&mut transport, &state, &pool);
    assert!(matches!(
        trade_client(&transport).quote(pool_address(), buy).await,
        Err(ClientError::FactorySaleMismatch)
    ));

    pool.early_close = EarlyCloseControl::new(state.early_close_policy);
    save_trade_state(&mut transport, &state, &pool);
    let quote = trade_client(&transport)
        .quote(pool_address(), buy)
        .await
        .unwrap();
    assert_eq!(
        quote.early_close_policy,
        EarlyClosePolicy::CreatorControlled
    );

    pool.early_close.exercise().unwrap();
    pool.closure_observed = true;
    pool.pool.lifecycle = pool::PoolLifecycle::Closed;
    save_trade_state(&mut transport, &state, &pool);
    for trade in [
        buy,
        Trade::BuyExactInput { collateral: 100 },
        Trade::SellExactInput { tokens: 100 },
        Trade::SellExactOutput { collateral: 100 },
    ] {
        let client = trade_client(&transport);
        assert!(matches!(
            client.quote(pool_address(), trade).await,
            Err(ClientError::SaleClosedEarly)
        ));
        assert!(matches!(
            client
                .prepare(pool_address(), trade, AccountId::new([9; 32]))
                .await,
            Err(ClientError::SaleClosedEarly)
        ));
    }
}

#[tokio::test]
async fn exact_input_buy_rounds_the_minimum_receipt_up() {
    let quote = trade_client(&trade_fixture())
        .quote(
            pool_address(),
            TradeRequest {
                trade: Trade::BuyExactInput { collateral: 270 },
                limit: Some(TradeLimit::SlippageBps(133)),
            },
        )
        .await
        .unwrap();

    assert_eq!(quote.amounts.amount_out, 400);
    assert_eq!(quote.bound, TradeBound::MinOutput(395));
}

#[tokio::test]
async fn slippage_limits_accept_zero_and_9999_but_reject_10000() {
    let transport = trade_fixture();
    let trade = Trade::BuyExactInput { collateral: 270 };
    for (bps, floor) in [(0, 400), (9_999, 1)] {
        let quote = trade_client(&transport)
            .quote(
                pool_address(),
                TradeRequest {
                    trade,
                    limit: Some(TradeLimit::SlippageBps(bps)),
                },
            )
            .await
            .unwrap();
        assert_eq!(quote.bound, TradeBound::MinOutput(floor));
    }
    assert!(matches!(
        trade_client(&transport)
            .quote(
                pool_address(),
                TradeRequest {
                    trade,
                    limit: Some(TradeLimit::SlippageBps(10_000))
                }
            )
            .await,
        Err(ClientError::InvalidTradeSlippage)
    ));
}

#[tokio::test]
async fn capped_buys_use_the_canonical_clock_and_apply_the_remaining_allowance() {
    let mut transport = capped_trade_fixture();
    let trade = Trade::BuyExactOutput { tokens: 400 };
    assert!(matches!(
        trade_client(&transport).quote(pool_address(), trade).await,
        Err(ClientError::ReadClock(_))
    ));

    save_clock(&mut transport, 12);
    for trade in [trade, Trade::BuyExactInput { collateral: 270 }] {
        assert!(matches!(
            trade_client(&transport).quote(pool_address(), trade).await,
            Err(ClientError::CurveBlockAllocationExceeded)
        ));
    }

    save_clock(&mut transport, 13);
    let quote = trade_client(&transport)
        .quote(pool_address(), trade)
        .await
        .unwrap();
    assert_eq!(quote.amounts.amount_out, 400);
}

#[tokio::test]
async fn trades_cannot_spend_more_than_the_real_reserve() {
    use pool::SwapError::InsufficientRealOutputReserve;

    let transport = trade_fixture();
    for trade in [
        Trade::BuyExactOutput { tokens: 801 },
        Trade::BuyExactInput { collateral: 1_000 },
        Trade::SellExactInput { tokens: 800 },
    ] {
        let result = trade_client(&transport).quote(pool_address(), trade).await;
        assert!(
            matches!(
                (trade, &result),
                (
                    Trade::BuyExactOutput { .. },
                    Err(ClientError::QuoteBuy(InsufficientRealOutputReserve))
                ) | (
                    Trade::BuyExactInput { .. },
                    Err(ClientError::QuoteBuyWithCollateral(
                        InsufficientRealOutputReserve
                    ))
                ) | (
                    Trade::SellExactInput { .. },
                    Err(ClientError::QuoteSell(InsufficientRealOutputReserve))
                )
            ),
            "{trade:?}: {result:?}"
        );
    }
}

#[tokio::test]
async fn buy_only_rejects_a_sell_against_valid_saved_state() {
    let mut transport = trade_fixture();
    let (mut state, mut pool) = trade_state();
    state.trade_mode = crate::TradeMode::BuyOnly;
    pool.allowed_input_token = Some(pool::TokenSide::Token1);
    save_trade_state(&mut transport, &state, &pool);
    let trade = Trade::SellExactInput { tokens: 100 };
    assert!(matches!(
        trade_client(&transport).quote(pool_address(), trade).await,
        Err(ClientError::InputTokenRestricted)
    ));
}

#[tokio::test]
async fn a_paused_frozen_or_ended_sale_cannot_be_quoted() {
    let trade = Trade::BuyExactOutput { tokens: 400 };
    let mut transport = trade_fixture();
    let (state, mut pool) = trade_state();
    pool.trade_control = crate::TradeControl::Paused;
    save_trade_state(&mut transport, &state, &pool);
    assert!(matches!(
        trade_client(&transport).quote(pool_address(), trade).await,
        Err(ClientError::PoolPaused)
    ));

    let mut transport = trade_fixture();
    let (_, mut config) = pool_snapshot();
    config.emergency.is_frozen = true;
    save_namespace_config(&mut transport, &config);
    assert!(matches!(
        trade_client(&transport).quote(pool_address(), trade).await,
        Err(ClientError::NamespaceFrozen)
    ));

    let mut transport = trade_fixture();
    let (mut state, mut pool) = trade_state();
    state.ending_policy = crate::EndingPolicy::Either;
    state.end_timestamp = Some(100);
    pool.pool.ending_policy = state.ending_policy;
    pool.pool.close_timestamp = state.end_timestamp;
    save_trade_state(&mut transport, &state, &pool);
    assert!(matches!(
        trade_client(&transport)
            .with_time(|| Ok(100))
            .quote(pool_address(), trade)
            .await,
        Err(ClientError::QuoteBuy(pool::SwapError::Closed))
    ));
}

#[tokio::test]
async fn quote_rejects_a_pool_owned_by_a_different_factory() {
    let mut transport = trade_fixture();
    let (state, mut pool) = trade_state();
    pool.owner = AccountId::new([99; 32]);
    save_trade_state(&mut transport, &state, &pool);
    let trade = Trade::BuyExactOutput { tokens: 400 };
    assert!(matches!(
        trade_client(&transport).quote(pool_address(), trade).await,
        Err(ClientError::FactorySaleMismatch)
    ));
}

#[tokio::test]
async fn exact_output_sell_quotes_net_collateral_and_a_token_cap() {
    let transport = capped_trade_fixture();
    let trade = Trade::SellExactOutput { collateral: 40 };
    let quote = trade_client(&transport)
        .quote(pool_address(), trade)
        .await
        .unwrap();

    assert_eq!(quote.limit, TradeLimit::SlippageBps(100));
    assert_eq!(quote.bound, TradeBound::MaxInput(93));
    assert_eq!(quote.amounts.amount_in, 93);
    assert_eq!(quote.amounts.raw_amount_out, 44);
    assert_eq!(quote.amounts.amount_out, 40);
    assert_eq!(quote.amounts.protocol_fee, 1);
    assert_eq!(quote.amounts.creator_fee, 3);
    assert!(matches!(
        trade_client(&transport)
            .quote(
                pool_address(),
                TradeRequest {
                    trade,
                    limit: Some(TradeLimit::Absolute(92))
                }
            )
            .await,
        Err(ClientError::QuoteSellExactOutput(
            pool::SwapError::SlippageExceeded
        ))
    ));
}

#[tokio::test]
async fn exact_input_sell_limits_the_net_receipt_after_both_fees() {
    let quote = trade_client(&trade_fixture())
        .quote(pool_address(), Trade::SellExactInput { tokens: 100 })
        .await
        .unwrap();

    assert_eq!(quote.amounts.raw_amount_out, 47);
    assert_eq!(quote.amounts.protocol_fee, 1);
    assert_eq!(quote.amounts.creator_fee, 3);
    assert_eq!(quote.amounts.amount_out, 43);
    assert_eq!(quote.bound, TradeBound::MinOutput(43));
}
