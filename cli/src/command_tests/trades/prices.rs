use super::*;

#[tokio::test]
async fn price_shows_the_same_total_offer_separately_from_the_requested_output() {
    let mut args = trade_args("price");
    args.extend(["--tokens", "799"].map(str::to_owned));
    let mut output = Vec::new();
    let code = run_command::<_, FixtureTransport>(
        Cli::try_parse_from(args).unwrap(),
        || Ok(same_total_fixture()),
        || panic!("price must not open a wallet"),
        |_| Ok(curve_profile(None, None)),
        &mut output,
        &mut Vec::new(),
        |_| panic!("price must not ask for trade approval"),
    )
    .await
    .unwrap();

    let quote: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 0, "{quote}");
    assert_eq!(quote["amount_out"], 799);
    assert_eq!(quote["amount_in"], 73);
    assert_eq!(quote["same_total_tokens"], 800);
}

#[tokio::test]
async fn price_previews_the_default_buy_limit_without_opening_a_wallet() {
    let transport = trade_fixture();
    let mut args = trade_args("price");
    args.extend(["--tokens", "400"].map(str::to_owned));
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let code = run_command::<_, FixtureTransport>(
        Cli::try_parse_from(args).unwrap(),
        || Ok(transport.clone()),
        || panic!("price must not open a wallet"),
        |path| {
            assert!(path.is_none());
            Ok(curve_profile(None, None))
        },
        &mut output,
        &mut errors,
        |_| panic!("price must not ask for trade approval"),
    )
    .await
    .unwrap();

    let quote: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 0, "{quote}");
    assert!(errors.is_empty());
    assert_eq!(quote["pool"], curve_pool().to_string());
    assert_eq!(quote["operation"], "buy_exact_output");
    assert_eq!(quote["early_close_policy"], "CreatorControlled");
    assert_eq!(quote["slippage_bps"], 100);
    assert_eq!(quote["creator_fee"], 14);
    assert_eq!(quote["creator_fee_bps"], 500);
    assert_eq!(quote["max_amount_in"], 272);
    assert_eq!(quote["namespace_fee"], 6);
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn price_quotes_a_sell_with_the_requested_slippage() {
    let transport = trade_fixture();
    let mut args = trade_args("price");
    args.extend(["--sell", "--tokens", "100", "--slippage-bps", "1000"].map(str::to_owned));
    let mut output = Vec::new();
    let code = run_command::<_, FixtureTransport>(
        Cli::try_parse_from(args).unwrap(),
        || Ok(transport.clone()),
        || panic!("price must not open a wallet"),
        |path| {
            assert!(path.is_none());
            Ok(curve_profile(None, None))
        },
        &mut output,
        &mut Vec::new(),
        |_| panic!("price must not ask for trade approval"),
    )
    .await
    .unwrap();

    let quote: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 0, "{quote}");
    assert_eq!(quote["operation"], "sell_exact_input");
    assert_eq!(quote["slippage_bps"], 1000);
    assert_eq!(quote["min_amount_out"], 39);
    assert_eq!(quote["creator_fee"], 3);
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn price_quotes_an_exact_collateral_receipt_without_opening_a_wallet() {
    let transport = trade_fixture();
    let mut args = trade_args("price");
    args.extend(["--sell", "--collateral", "40", "--slippage-bps", "1000"].map(str::to_owned));
    let mut output = Vec::new();
    let code = run_command::<_, FixtureTransport>(
        Cli::try_parse_from(args).unwrap(),
        || Ok(transport.clone()),
        || panic!("price must not open a wallet"),
        |path| {
            assert!(path.is_none());
            Ok(curve_profile(None, None))
        },
        &mut output,
        &mut Vec::new(),
        |_| panic!("price must not ask for trade approval"),
    )
    .await
    .unwrap();

    let quote: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 0, "{quote}");
    assert_eq!(quote["operation"], "sell_exact_output");
    assert_eq!(quote["amount_in"], 93);
    assert_eq!(quote["amount_out"], 40);
    assert_eq!(quote["slippage_bps"], 1000);
    assert_eq!(quote["max_amount_in"], 102);
    assert!(quote.get("min_amount_out").is_none());
    assert_eq!(transport.sent_count(), 0);
}
