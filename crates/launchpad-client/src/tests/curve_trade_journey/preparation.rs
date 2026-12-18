use super::*;

#[tokio::test]
async fn preparation_requires_a_saved_image_pin_even_with_a_loader_header() {
    let mut transport = trade_fixture();
    transport.deploy(CURVE_PROGRAM_ID, ENGINE_IMAGE_ID);
    let deployments = [TrustedDeployment {
        image_id: None,
        ..DEPLOYMENT
    }];
    let result = TradeClient::new(&transport, &deployments)
        .with_time(|| Ok(1))
        .prepare(
            pool_address(),
            Trade::BuyExactOutput { tokens: 400 },
            AccountId::new([60; 32]),
        )
        .await;
    assert!(
        matches!(result, Err(ClientError::MissingTradeImagePin)),
        "{result:?}"
    );
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn a_prepared_trade_rejects_a_different_loader_image_at_submit() {
    let mut transport = trade_fixture();
    transport.deploy(CURVE_PROGRAM_ID, [99; 8]);
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let prepared = trade_client(wallet.client())
        .prepare(
            pool_address(),
            Trade::BuyExactOutput { tokens: 400 },
            participant,
        )
        .await
        .unwrap();

    let result = prepared.submit(&wallet).await;
    assert!(
        matches!(result, Err(ClientError::InvocationImageMismatch)),
        "{result:?}"
    );
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn exact_input_preparation_rejects_receipts_below_the_approved_floor() {
    let transport = trade_fixture();
    let client = trade_client(&transport);
    let participant = AccountId::new([60; 32]);
    let buy = client
        .prepare(
            pool_address(),
            TradeRequest {
                trade: Trade::BuyExactInput { collateral: 270 },
                limit: Some(TradeLimit::Absolute(401)),
            },
            participant,
        )
        .await;
    assert!(matches!(
        buy,
        Err(ClientError::QuoteBuyWithCollateral(
            pool::SwapError::SlippageExceeded
        ))
    ));

    let sell = client
        .prepare(
            pool_address(),
            TradeRequest {
                trade: Trade::SellExactInput { tokens: 100 },
                limit: Some(TradeLimit::Absolute(44)),
            },
            participant,
        )
        .await;
    assert!(matches!(
        sell,
        Err(ClientError::QuoteSell(pool::SwapError::SlippageExceeded))
    ));
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn preparation_rechecks_a_buy_cap_after_a_fee_change() {
    let transport = trade_fixture();
    let client = trade_client(&transport);
    let request = TradeRequest {
        trade: Trade::BuyExactOutput { tokens: 400 },
        limit: Some(TradeLimit::Absolute(270)),
    };
    let quote = client.quote(pool_address(), request).await.unwrap();
    assert_eq!(quote.bound, TradeBound::MaxInput(270));

    transport.save_live(
        namespace_config_actor(),
        borsh::to_vec(&config_with_fee(300)).unwrap(),
    );
    assert!(matches!(
        client
            .prepare(pool_address(), request, AccountId::new([60; 32]))
            .await,
        Err(ClientError::QuoteBuy(pool::SwapError::SlippageExceeded))
    ));
}

#[tokio::test]
async fn prepared_exact_output_sell_keeps_its_cap_without_buy_membership() {
    let sale = sale();
    let mut transport = trade_fixture();
    let (mut state, mut pool) = trade_state();
    state.buy_policy = crate::curve_buy_policy(sale, Some([19; 32]));
    pool.buy_policy = state.buy_policy.clone();
    save_trade_state(&mut transport, &state, &pool);
    let hash = HashType([43; 32]);
    transport.deploy(CURVE_PROGRAM_ID, ENGINE_IMAGE_ID);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let prepared = trade_client(wallet.client())
        .prepare(
            pool_address(),
            TradeRequest {
                trade: Trade::SellExactOutput { collateral: 40 },
                limit: Some(TradeLimit::Absolute(100)),
            },
            participant,
        )
        .await
        .unwrap();
    assert_eq!(prepared.quote().bound, TradeBound::MaxInput(100));
    assert_eq!(prepared.submit(&wallet).await.unwrap(), hash);

    let (tx, _) = transport.get_transaction(hash).await.unwrap().unwrap();
    let (_, bytes) = tx.public_call().unwrap();
    assert_eq!(
        borsh::from_slice::<curve_core::Message>(bytes).unwrap(),
        curve_core::Message::Execute {
            pool: state.pool_id,
            instruction: Box::new(curve_core::Message::SellExactOutput {
                amount_out: 40,
                max_amount_in: 100,
                now: 1,
            }),
        }
    );
}

#[tokio::test]
async fn prepared_buy_sends_the_reviewed_cap_once_after_a_fee_change() {
    let mut transport = trade_fixture();
    let hash = HashType([42; 32]);
    transport.deploy(CURVE_PROGRAM_ID, ENGINE_IMAGE_ID);
    transport.acknowledge(
        hash,
        Some(TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        }),
    );
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let client = trade_client(wallet.client());
    let trade = Trade::BuyExactOutput { tokens: 400 };
    let quote = client.quote(pool_address(), trade).await.unwrap();
    let TradeBound::MaxInput(approved_cap) = quote.bound else {
        panic!("an exact-output buy must cap the spend");
    };
    assert_eq!(quote.amounts.amount_in, 270);
    assert_eq!(approved_cap, 272);

    transport.save_live(
        namespace_config_actor(),
        borsh::to_vec(&config_with_fee(275)).unwrap(),
    );
    let prepared = client
        .prepare(
            pool_address(),
            TradeRequest {
                trade,
                limit: Some(TradeLimit::Absolute(approved_cap)),
            },
            participant,
        )
        .await
        .unwrap();
    assert_eq!(prepared.quote().amounts.amount_in, 272);
    assert_eq!(prepared.quote().bound, TradeBound::MaxInput(approved_cap));

    transport.save_live(
        namespace_config_actor(),
        borsh::to_vec(&config_with_fee(1_000)).unwrap(),
    );

    assert!(matches!(
        prepared.submit(&wallet).await,
        Err(ClientError::PublicWriteReverted { hash: reverted }) if reverted == hash
    ));
    assert_eq!(transport.sent_count(), 1);
    let (tx, _) = transport.get_transaction(hash).await.unwrap().unwrap();
    let (_, bytes) = tx.public_call().unwrap();
    let curve_core::Message::Execute { instruction, .. } = borsh::from_slice(bytes).unwrap() else {
        panic!("expected a signed curve trade");
    };
    assert!(matches!(
        *instruction,
        curve_core::Message::SwapExactOutput {
            amount_out: 400,
            max_amount_in,
            ..
        } if max_amount_in == approved_cap
    ));
}
