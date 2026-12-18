use clap::error::ErrorKind;
use clap::{CommandFactory, Parser};
use launchpad_client::{AccountLocation, ClientError};

use super::{BuyArgs, Cli, Command, parse_account_location, parse_private_account_id};

const PUBLIC: &str = "11111111111111111111111111111111";
const PRIVATE: &str = "Private/11111111111111111111111111111111";

#[test]
fn private_creator_lifecycle_is_rejected_before_wallet_access() {
    let salt = "11".repeat(32);
    for command in ["close-sale", "withdraw", "claim"] {
        let error = Cli::try_parse_from([
            "launchpad",
            command,
            "--launch-salt",
            &salt,
            "--creator",
            "Private/11111111111111111111111111111111",
            "--factory-program-path",
            "factory.bin",
            "--factory-program-account",
            "11111111111111111111111111111111",
        ])
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ValueValidation);
    }
}

#[test]
fn public_trades_reject_private_pool_and_namespace() {
    let error =
        Cli::try_parse_from(["launchpad", "buy", "--pool", PRIVATE, "--tokens", "1"]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::ValueValidation);
    assert!(error.to_string().contains("--pool"));

    let cli = Cli::try_parse_from([
        "launchpad",
        "buy",
        "--pool",
        PUBLIC,
        "--tokens",
        "1",
        "--namespace",
        PRIVATE,
    ])
    .unwrap();
    assert!(matches!(
        cli.validate_route().unwrap_err().downcast_ref(),
        Some(ClientError::UnsupportedPrivateRoute)
    ));
}

#[test]
fn public_trade_rejects_private_participant_before_wallet_access() {
    let cli = Cli::try_parse_from([
        "launchpad",
        "buy",
        "--pool",
        PUBLIC,
        "--tokens",
        "1",
        "--participant",
        PRIVATE,
    ])
    .unwrap();
    assert!(matches!(
        cli.validate_route().unwrap_err().downcast_ref(),
        Some(ClientError::UnsupportedPrivateRoute)
    ));
}

#[test]
fn configure_uses_the_namespace_and_rejects_removed_authority_flags() {
    let args = [
        "launchpad",
        "--namespace",
        PUBLIC,
        "configure",
        "--curve-program-path",
        "curve.bin",
        "--curve-program-account",
        PUBLIC,
        "--treasury",
        PUBLIC,
    ];
    let cli = Cli::try_parse_from(args).unwrap();
    cli.validate_route().unwrap();
    assert!(matches!(cli.namespace, Some(AccountLocation::Public(_))));
    assert!(matches!(cli.command, Command::Configure(_)));

    for (flag, value) in [
        ("--admin", PUBLIC),
        ("--authority-router-path", "router.bin"),
    ] {
        let error = Cli::try_parse_from(args.into_iter().chain([flag, value])).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnknownArgument);
        assert!(error.to_string().contains(flag));
    }
}

#[test]
fn namespace_info_accepts_only_the_deployed_curve_account() {
    let args = [
        "launchpad",
        "--namespace",
        PUBLIC,
        "namespace-info",
        "--curve-program-account",
        PUBLIC,
    ];
    let cli = Cli::try_parse_from(args).unwrap();
    assert!(matches!(cli.command, Command::NamespaceInfo(_)));
    let error = Cli::try_parse_from(
        args.into_iter()
            .chain(["--curve-program-path", "curve.bin"]),
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownArgument);
}

#[test]
fn launchpad_exposes_creator_and_participant_commands() {
    let cli = Cli::command();
    for command in [
        "create-token",
        "create-sale",
        "close-sale",
        "nominate-creator",
        "accept-creator",
        "withdraw",
        "claim",
        "buy",
        "sell",
        "price",
        "sale-info",
    ] {
        assert!(
            cli.find_subcommand(command).is_some(),
            "missing command: {command}"
        );
    }
    assert!(cli.find_subcommand("close").is_none());
    assert!(cli.find_subcommand("transfer-creator").is_none());
    assert!(cli.find_subcommand("buy-with-collateral").is_none());
}

#[test]
fn buy_accepts_an_exact_output_and_explicit_collateral_cap() {
    let cli = Cli::try_parse_from([
        "launchpad",
        "buy",
        "--pool",
        PUBLIC,
        "--tokens",
        "25",
        "--max-collateral",
        "100",
        "--participant",
        "Public/11111111111111111111111111111111",
    ])
    .expect("buy command should parse");
    assert!(matches!(
        cli.command,
        Command::Buy(BuyArgs {
            tokens: Some(25),
            collateral: None,
            max_collateral: Some(100),
            ..
        })
    ));
}

#[test]
fn private_buy_requires_private_source_and_explicit_gas_reserve() {
    let command = Cli::command();
    let private_buy = command
        .get_subcommands()
        .find(|subcommand| subcommand.get_name() == "private-buy")
        .expect("private buy command should exist");

    assert!(
        private_buy
            .get_arguments()
            .any(|argument| argument.get_long() == Some("from-private")
                && argument.is_required_set())
    );
    assert!(
        private_buy.get_arguments().any(
            |argument| argument.get_long() == Some("gas-reserve") && argument.is_required_set()
        )
    );
    assert!(
        private_buy
            .get_arguments()
            .any(|argument| argument.get_long() == Some("to-private")
                && argument.is_required_set())
    );
    assert!(
        private_buy
            .get_arguments()
            .any(
                |argument| argument.get_long() == Some("private-buy-program-path")
                    && argument.is_required_set()
            )
    );
}

#[test]
fn selectors_parse_at_the_cli_boundary() {
    assert!(matches!(
        parse_account_location("11111111111111111111111111111111"),
        Ok(AccountLocation::Public(_))
    ));
    assert!(matches!(
        parse_account_location("Private/11111111111111111111111111111111"),
        Ok(AccountLocation::Private(_))
    ));
    assert!(parse_account_location("Unknown/11111111111111111111111111111111").is_err());
    assert!(parse_private_account_id("11111111111111111111111111111111").is_ok());
    assert!(parse_private_account_id("Public/11111111111111111111111111111111").is_err());
}

#[test]
fn sell_accepts_a_pool_without_a_participant_override() {
    let cli = Cli::try_parse_from([
        "launchpad",
        "sell",
        "--pool",
        PUBLIC,
        "--tokens",
        "25",
        "--min-collateral",
        "10",
    ])
    .expect("sell command should parse");
    let Command::Sell(args) = cli.command else {
        panic!("expected sell");
    };
    assert_eq!(args.tokens, Some(25));
    assert_eq!(args.min_collateral, Some(10));
    assert!(args.trade.participant.is_none());
}

#[test]
fn collateral_buy_accepts_a_collateral_budget_and_token_floor() {
    let cli = Cli::try_parse_from([
        "launchpad",
        "buy",
        "--pool",
        PUBLIC,
        "--collateral",
        "25",
        "--min-tokens",
        "100",
        "--participant",
        "Public/11111111111111111111111111111111",
    ])
    .expect("collateral buy command should parse");
    assert!(matches!(
        cli.command,
        Command::Buy(BuyArgs {
            tokens: None,
            collateral: Some(25),
            min_tokens: Some(100),
            ..
        })
    ));
}

#[test]
fn withdraw_accepts_the_factory_lifecycle_context() {
    let cli = Cli::try_parse_from([
        "launchpad",
        "withdraw",
        "--launch-salt",
        &"11".repeat(32),
        "--creator",
        "Public/11111111111111111111111111111111",
        "--factory-program-path",
        "factory.bin",
        "--factory-program-account",
        "11111111111111111111111111111111",
    ])
    .expect("withdraw command should parse");
    assert!(matches!(cli.command, Command::Withdraw(_)));
}

#[test]
fn create_sale_requires_trade_mode_with_only_the_two_named_values() {
    let command = Cli::command();
    let create = command
        .get_subcommands()
        .find(|command| command.get_name() == "create-sale")
        .unwrap();
    let mode = create
        .get_arguments()
        .find(|arg| arg.get_long() == Some("trade-mode"))
        .expect("trade mode argument");
    assert!(mode.is_required_set());
    let values: Vec<_> = mode
        .get_value_parser()
        .possible_values()
        .unwrap()
        .map(|value| value.get_name().to_owned())
        .collect();
    assert_eq!(values, ["buy-only", "buy-and-sell"]);
}

#[test]
fn create_sale_accepts_the_factory_binary_and_creator_account() {
    let cli = Cli::try_parse_from([
        "launchpad",
        "create-sale",
        "--engine",
        "bonding-curve",
        "--trade-mode",
        "buy-and-sell",
        "--launch-salt",
        &"11".repeat(32),
        "--token-definition",
        PUBLIC,
        "--uri",
        "https://example.invalid/e2e-token.json",
        "--sale-reserve",
        "800",
        "--creator-allocation",
        "50",
        "--virtual-token-reserve",
        "2000",
        "--virtual-collateral-reserve",
        "100",
        "--collateral-definition",
        "11111111111111111111111111111111",
        "--creator",
        "Public/11111111111111111111111111111111",
        "--factory-program-path",
        "factory.bin",
        "--factory-program-account",
        "11111111111111111111111111111111",
        "--engine-program-account",
        "11111111111111111111111111111111",
    ])
    .expect("create sale command should parse");
    assert!(matches!(cli.command, Command::CreateSale(_)));
}

#[test]
fn create_sale_validates_creator_fees_and_controls() {
    let salt = "11".repeat(32);
    let recipient = lee::AccountId::new([1; 32]).to_string();
    let arguments = vec![
        "launchpad",
        "create-sale",
        "--engine",
        "bonding-curve",
        "--trade-mode",
        "buy-only",
        "--launch-salt",
        &salt,
        "--token-definition",
        PUBLIC,
        "--uri",
        "https://example.invalid/token",
        "--sale-reserve",
        "800",
        "--creator-allocation",
        "100",
        "--virtual-token-reserve",
        "2000",
        "--virtual-collateral-reserve",
        "100",
        "--collateral-definition",
        "11111111111111111111111111111111",
        "--creator",
        "Public/11111111111111111111111111111111",
        "--factory-program-path",
        "factory.bin",
        "--factory-program-account",
        "11111111111111111111111111111111",
        "--engine-program-account",
        "11111111111111111111111111111111",
    ];
    let cli = Cli::try_parse_from(&arguments).unwrap();
    let Command::CreateSale(args) = cli.command else {
        panic!("create sale")
    };
    assert_eq!(args.sale_request().creator_fee_bps, 0);
    let mut missing = arguments.clone();
    missing.extend(["--creator-fee-bps", "125"]);
    assert!(
        Cli::try_parse_from(missing)
            .unwrap()
            .validate_route()
            .is_err()
    );
    for rate in ["0", "125", "9999"] {
        let mut selected = arguments.clone();
        selected.extend([
            "--creator-fee-bps",
            rate,
            "--creator-fee-recipient",
            &recipient,
        ]);
        let Command::CreateSale(args) = Cli::try_parse_from(selected).unwrap().command else {
            panic!("create sale")
        };
        assert_eq!(
            args.sale_request().creator_fee_recipient.to_string(),
            recipient
        );
        assert_eq!(
            args.sale_request().creator_fee_bps,
            rate.parse::<u16>().unwrap()
        );
    }
    for rate in ["10000", "65535", "65536", "-1"] {
        let mut selected = arguments.clone();
        selected.extend([
            "--creator-fee-bps",
            rate,
            "--creator-fee-recipient",
            &recipient,
        ]);
        assert!(Cli::try_parse_from(selected).is_err());
    }

    assert_eq!(
        args.sale_request().ending_policy,
        launchpad_client::EndingPolicy::Depletion
    );
    assert_eq!(
        args.sale_request().early_close_policy,
        launchpad_client::EarlyClosePolicy::Disabled
    );
    for (options, expected) in [
        (
            vec!["--allow-early-close"],
            launchpad_client::EndingPolicy::Depletion,
        ),
        (
            vec!["--end-timestamp", "100"],
            launchpad_client::EndingPolicy::Either,
        ),
        (
            vec!["--ending-policy", "depletion", "--allow-early-close"],
            launchpad_client::EndingPolicy::Depletion,
        ),
        (
            vec!["--ending-policy", "scheduled", "--end-timestamp", "100"],
            launchpad_client::EndingPolicy::Scheduled,
        ),
        (
            vec!["--ending-policy", "either", "--end-timestamp", "100"],
            launchpad_client::EndingPolicy::Either,
        ),
    ] {
        let mut selected = arguments.clone();
        selected.extend(options);
        let cli = Cli::try_parse_from(selected).unwrap();
        cli.validate_route().unwrap();
        let Command::CreateSale(args) = cli.command else {
            panic!("create sale")
        };
        assert_eq!(args.sale_request().ending_policy, expected);
    }
    for ending in ["scheduled", "either", "manual", "unknown"] {
        let mut missing_end = arguments.clone();
        missing_end.extend(["--ending-policy", ending]);
        assert!(Cli::try_parse_from(missing_end).is_err());
    }
    let mut depletion_with_end = arguments.clone();
    depletion_with_end.extend(["--ending-policy", "depletion", "--end-timestamp", "100"]);
    assert!(
        Cli::try_parse_from(depletion_with_end)
            .unwrap()
            .validate_route()
            .is_err()
    );
    assert!(Cli::try_parse_from(arguments.iter().copied().chain(["--pausable"])).is_err());
    let mut creator_controls = arguments.clone();
    creator_controls.push("--allow-early-close");
    let Command::CreateSale(args) = Cli::try_parse_from(creator_controls).unwrap().command else {
        panic!("create sale")
    };
    assert_eq!(
        args.sale_request().early_close_policy,
        launchpad_client::EarlyClosePolicy::CreatorControlled
    );
}

#[test]
fn close_command_is_not_available() {
    assert!(Cli::try_parse_from(["launchpad", "close"]).is_err());
}

#[test]
fn price_accepts_a_pool_and_a_profile_override() {
    let cli = Cli::try_parse_from([
        "launchpad",
        "price",
        "--pool",
        PUBLIC,
        "--profile",
        "node-profile.json",
        "--tokens",
        "25",
    ])
    .expect("price command should parse");
    let Command::Price(args) = cli.command else {
        panic!("expected price");
    };
    assert_eq!(args.tokens, Some(25));
    assert_eq!(args.target.profile, Some("node-profile.json".into()));
}

#[test]
fn creator_lifecycle_commands_reject_the_removed_curve_program_path() {
    let salt = "11".repeat(32);
    for command in ["withdraw", "claim"] {
        let mut args = vec![
            "launchpad",
            command,
            "--launch-salt",
            &salt,
            "--factory-program-path",
            "factory.bin",
            "--factory-program-account",
            PUBLIC,
            "--creator",
            PUBLIC,
        ];
        assert!(Cli::try_parse_from(&args).is_ok());
        args.extend(["--curve-program-path", "curve.bin"]);
        assert_eq!(
            Cli::try_parse_from(args).unwrap_err().kind(),
            ErrorKind::UnknownArgument
        );
    }
}

#[test]
fn launch_salt_must_be_exactly_32_bytes() {
    let account = "11111111111111111111111111111111";
    let error = Cli::try_parse_from([
        "launchpad",
        "sale-info",
        "--engine",
        "bonding-curve",
        "--launch-salt",
        "00",
        "--token-definition",
        account,
        "--collateral-definition",
        account,
        "--factory-program-account",
        account,
        "--engine-program-account",
        account,
    ])
    .expect_err("short launch salts must be rejected");
    assert!(error.to_string().contains("exactly 32 bytes"));
}
