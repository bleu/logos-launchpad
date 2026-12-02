use std::{
    cell::Cell,
    io::{self, Write},
};

use clap::Parser;
use common::{HashType, block::TransactionReceipt};
use launchpad_client::WriteTransport;
use lee_core::account::Actor;
use serde_json::Value;
use wallet::WalletSequencerClient;

use super::{
    curve_fixture::{curve_sale, curve_state, funded_curve_pool},
    id,
    launchpad_transport::{FixtureTransport, write_wallet},
};
use crate::{args::Cli, run_command};

fn trade_fixture() -> FixtureTransport {
    trade_fixture_with_mode(factory_core::TradeMode::BuyAndSell)
}

mod membership;

fn trade_fixture_with_mode(mode: factory_core::TradeMode) -> FixtureTransport {
    trade_fixture_with_policy(mode, launchpad_client::BuyPolicy::Open)
}

fn trade_fixture_with_policy(
    mode: factory_core::TradeMode,
    policy: launchpad_client::BuyPolicy,
) -> FixtureTransport {
    let sale = curve_sale();
    let mut state = curve_state(sale);
    state.trade_mode = mode;
    state.buy_policy = policy;
    state.virtual_collateral_reserve = 1_000;
    state.sell_fee_bps = 500;
    let factory = Actor::new(
        factory_core::compute_factory_pda(
            sale.namespace,
            sale.factory_program_id,
            sale.launch_salt,
        ),
        sale.factory_program_id,
    );
    let mut pool = funded_curve_pool(&state, factory);
    if mode == factory_core::TradeMode::BuyOnly {
        pool.allowed_input_token = Some(pool::TokenSide::Token1);
    }
    pool.pool.real_reserve1 = 100;
    let mut transport = FixtureTransport::default();
    transport.save(factory, borsh::to_vec(&state).unwrap());
    transport.save(
        Actor::new(state.pool_id, sale.curve_program_id),
        borsh::to_vec(&pool).unwrap(),
    );
    let (actor, bytes) = namespace_config(200);
    transport.save(actor, bytes);
    transport
}

fn namespace_config(bps: u16) -> (Actor, Vec<u8>) {
    let sale = curve_sale();
    let actor = Actor::new(
        curve_core::compute_config_pda(sale.namespace, sale.curve_program_id),
        sale.curve_program_id,
    );
    let bytes = borsh::to_vec(&(
        *b"LZNSCONF",
        3_u16,
        sale.namespace,
        bps,
        id(5),
        id(6),
        false,
    ))
    .unwrap();
    (actor, bytes)
}

fn trade_args(command: &str) -> Vec<String> {
    let sale = curve_sale();
    [
        "launchpad",
        "--json",
        command,
        "--namespace",
        &sale.namespace.to_string(),
        "--launch-salt",
        &hex::encode(sale.launch_salt),
        "--collateral-definition",
        &sale.collateral_definition.to_string(),
        "--factory-program-account",
        &sale.factory_program_id.to_string(),
        "--curve-program-account",
        &sale.curve_program_id.to_string(),
    ]
    .map(str::to_owned)
    .into()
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
        &mut output,
        &mut errors,
        |_| panic!("price must not ask for trade approval"),
    )
    .await
    .unwrap();

    let quote: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 0, "{quote}");
    assert!(errors.is_empty());
    assert_eq!(quote["operation"], "buy_exact_output");
    assert_eq!(quote["slippage_bps"], 100);
    assert_eq!(quote["max_amount_in"], 258);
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
    assert_eq!(quote["retained_sell_fee"], 3);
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

fn write_args(command: &str, path: &std::path::Path, participant: lee::AccountId) -> Vec<String> {
    let mut args = trade_args(command);
    let path = path.to_str().unwrap();
    args.extend(
        [
            "--factory-program-path",
            path,
            "--curve-program-path",
            path,
            "--participant",
            &participant.to_string(),
        ]
        .map(str::to_owned),
    );
    args
}

fn write_setup() -> (FixtureTransport, tempfile::TempDir, std::path::PathBuf) {
    write_setup_with(trade_fixture())
}

fn write_setup_with(
    mut transport: FixtureTransport,
) -> (FixtureTransport, tempfile::TempDir, std::path::PathBuf) {
    let home = tempfile::tempdir().unwrap();
    let program = programs::clock();
    let path = home.path().join("curve.elf");
    std::fs::write(&path, program.elf()).unwrap();
    transport.deploy(curve_sale().curve_program_id, program.id());
    (transport, home, path)
}

async fn sent_instruction(transport: &FixtureTransport, hash: HashType) -> curve_core::Message {
    let (tx, _) = transport.get_transaction(hash).await.unwrap().unwrap();
    let (_, bytes) = tx.public_call().unwrap();
    let curve_core::Message::Execute { instruction, .. } = borsh::from_slice(bytes).unwrap() else {
        panic!("expected a signed curve trade");
    };
    *instruction
}

struct ReviewOutput<'a> {
    bytes: Vec<u8>,
    flushed: &'a Cell<bool>,
}

impl Write for ReviewOutput<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.flushed.set(false);
        self.bytes.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flushed.set(true);
        Ok(())
    }
}

#[tokio::test]
async fn buy_sends_the_cap_shown_before_approval() {
    let (mut transport, home, path) = write_setup();
    let hash = HashType([43; 32]);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = write_args("buy", &path, participant);
    args.extend(["--tokens", "400", "--max-collateral", "260"].map(str::to_owned));
    let cli = Cli::try_parse_from(args).unwrap();
    let mut output = Vec::new();
    let flushed = Cell::new(false);
    let mut review = ReviewOutput {
        bytes: Vec::new(),
        flushed: &flushed,
    };
    let code = run_command::<FixtureTransport, _>(
        cli,
        || panic!("buy must quote through the write wallet client"),
        || Ok(wallet),
        &mut output,
        &mut review,
        |_| {
            assert!(flushed.get());
            assert_eq!(transport.sent_count(), 0);
            Ok(true)
        },
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert!(review.flushed.get());
    let preview = String::from_utf8(review.bytes).unwrap();
    assert!(preview.contains("Spend 256 collateral; receive 400 launch tokens"));
    assert!(preview.contains("Namespace fee: 6 collateral"));
    assert!(preview.contains("Maximum spend: 260 collateral (explicit limit)"));
    assert_eq!(transport.sent_count(), 1);
    let instruction = sent_instruction(&transport, hash).await;
    assert!(matches!(
        instruction,
        curve_core::Message::SwapExactOutput {
            amount_out: 400,
            max_amount_in: 260,
            ..
        }
    ));
}

#[tokio::test]
async fn a_fee_change_during_approval_does_not_widen_the_cap_or_retry() {
    use launchpad_client::{ClientError, CurveTrade, TradeLimit, quote_curve_trade};

    let (mut transport, home, path) = write_setup();
    let hash = HashType([47; 32]);
    transport.acknowledge(
        hash,
        Some(TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        }),
    );
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = write_args("buy", &path, participant);
    args.extend(["--tokens", "400"].map(str::to_owned));
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("buy must quote through the write wallet client"),
        || Ok(wallet),
        &mut output,
        &mut review,
        |review| {
            let (actor, bytes) = namespace_config(1_000);
            transport.save_live(actor, bytes);
            crate::trade::confirm(review, Some(&b"y\n"[..]))
        },
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "reverted");
    assert_eq!(result["error"]["category"], "public_write_reverted");
    assert_eq!(transport.sent_count(), 1);
    assert!(
        String::from_utf8(review)
            .unwrap()
            .contains("Maximum spend: 258 collateral (100 bps slippage)")
    );
    assert!(matches!(
        sent_instruction(&transport, hash).await,
        curve_core::Message::SwapExactOutput {
            max_amount_in: 258,
            ..
        }
    ));
    assert!(matches!(
        quote_curve_trade(
            &transport,
            curve_sale(),
            CurveTrade::BuyExactOutput { tokens: 400 },
            Some(TradeLimit::Absolute(258)),
            1
        )
        .await,
        Err(ClientError::QuoteBuy(pool::SwapError::SlippageExceeded))
    ));
}

#[tokio::test]
async fn buy_with_collateral_sends_the_selected_floor_without_prompting_with_yes() {
    for (limit, floor, preview_limit) in [
        (["--slippage-bps", "133"], 395, "133 bps slippage"),
        (["--min-tokens", "390"], 390, "explicit limit"),
    ] {
        let (mut transport, home, path) = write_setup();
        let hash = HashType([44; 32]);
        transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
        let (wallet, participant) =
            write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let mut args = write_args("buy", &path, participant);
        args.extend(
            ["--collateral", "256", "--yes"]
                .into_iter()
                .chain(limit)
                .map(str::to_owned),
        );
        let mut output = Vec::new();
        let mut review = Vec::new();
        let code = run_command::<FixtureTransport, _>(
            Cli::try_parse_from(args).unwrap(),
            || panic!("buy must quote through the write wallet client"),
            || Ok(wallet),
            &mut output,
            &mut review,
            |_| panic!("--yes must skip the prompt"),
        )
        .await
        .unwrap();

        let result: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(code, 0, "{result}");
        assert_eq!(result["status"], "executed");
        let preview = String::from_utf8(review).unwrap();
        assert!(preview.contains(&format!(
            "Minimum receipt: {floor} launch tokens ({preview_limit})"
        )));
        assert_eq!(transport.sent_count(), 1);
        let instruction = sent_instruction(&transport, hash).await;
        assert!(
            matches!(instruction, curve_core::Message::SwapExactInput { amount_in: 256, min_amount_out, token_in, .. } if min_amount_out == floor && token_in == curve_sale().collateral_definition)
        );
    }
}

#[tokio::test]
async fn sell_shows_both_fees_and_sends_the_explicit_net_floor() {
    let (mut transport, home, path) = write_setup();
    let sale = curve_sale();
    let hash = HashType([45; 32]);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = write_args("sell", &path, participant);
    args.extend(["--tokens", "100", "--min-collateral", "40"].map(str::to_owned));
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("sell must quote through the write wallet client"),
        || Ok(wallet),
        &mut output,
        &mut review,
        |_| {
            assert_eq!(transport.sent_count(), 0);
            Ok(true)
        },
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    let preview = String::from_utf8(review).unwrap();
    assert!(preview.contains("Spend 100 launch tokens; receive 43 collateral"));
    assert!(preview.contains("Namespace fee: 1 collateral; retained sell fee: 3 collateral"));
    assert!(preview.contains("Minimum receipt: 40 collateral (explicit limit)"));
    assert_eq!(transport.sent_count(), 1);
    let instruction = sent_instruction(&transport, hash).await;
    let definition = factory_core::compute_definition_pda(
        sale.namespace,
        sale.factory_program_id,
        sale.launch_salt,
    );
    assert!(
        matches!(instruction, curve_core::Message::SwapExactInput { amount_in: 100, min_amount_out: 40, token_in, .. } if token_in == definition)
    );
}

#[tokio::test]
async fn buy_without_a_terminal_requires_yes_and_sends_nothing() {
    let (transport, home, path) = write_setup();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = write_args("buy", &path, participant);
    args.extend(["--tokens", "400"].map(str::to_owned));
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("buy must quote through the write wallet client"),
        || Ok(wallet),
        &mut output,
        &mut review,
        |review| crate::trade::confirm(review, None::<io::Empty>),
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["submission"], "not_sent");
    assert!(
        result["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--yes")
    );
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn declining_the_quote_cancels_the_trade() {
    let (transport, home, path) = write_setup();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = write_args("sell", &path, participant);
    args.extend(["--tokens", "100"].map(str::to_owned));
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("sell must quote through the write wallet client"),
        || Ok(wallet),
        &mut output,
        &mut review,
        |review| crate::trade::confirm(review, Some(&b"n\n"[..])),
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "cancelled");
    assert_eq!(result["submission"], "not_sent");
    let review = String::from_utf8(review).unwrap();
    assert!(review.contains("Minimum receipt: 43 collateral (100 bps slippage)"));
    assert!(review.ends_with("Submit this trade? [y/N] "));
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn pending_trade_reports_the_original_submission_without_repeating_it() {
    let hash = HashType([46; 32]);
    for acknowledged in [true, false] {
        let (mut transport, home, path) = write_setup();
        if acknowledged {
            transport.acknowledge(hash, None);
        } else {
            transport.accept_and_lose_reply(None, |_| {});
        }
        let (wallet, participant) =
            write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let mut args = write_args("buy", &path, participant);
        args.extend(["--tokens", "400", "--max-collateral", "260", "--yes"].map(str::to_owned));
        let mut output = Vec::new();
        let code = run_command::<FixtureTransport, _>(
            Cli::try_parse_from(args).unwrap(),
            || panic!("buy must quote through the write wallet client"),
            || Ok(wallet),
            &mut output,
            &mut Vec::new(),
            |_| panic!("--yes must skip the prompt"),
        )
        .await
        .unwrap();

        let result: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(code, 3, "{result}");
        assert_eq!(result["status"], "pending");
        assert_eq!(transport.sent_count(), 1);
        if acknowledged {
            assert_eq!(result["submission"], "acknowledged");
            assert_eq!(result["transaction_hash"], hex::encode(hash));
        } else {
            assert_eq!(result["submission"], "unknown");
            let hash = result["transaction_hash"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();
            assert!(transport.get_transaction(hash).await.unwrap().is_some());
        }
    }
}

#[tokio::test]
async fn invalid_trades_stop_before_review_and_report_why() {
    use factory_core::TradeMode::{BuyAndSell, BuyOnly};

    let cases: [(_, _, &[&str], _); 7] = [
        (
            BuyAndSell,
            "sell",
            &["--collateral", "96"],
            "collateral_reserve_overshoot",
        ),
        (
            BuyAndSell,
            "sell",
            &["--collateral", "40", "--max-tokens", "92"],
            "slippage_cap",
        ),
        (
            BuyOnly,
            "sell",
            &["--tokens", "100"],
            "input_token_restricted",
        ),
        (
            BuyAndSell,
            "sell",
            &["--tokens", "800"],
            "collateral_reserve_overshoot",
        ),
        (
            BuyAndSell,
            "buy",
            &["--tokens", "801"],
            "sale_reserve_overshoot",
        ),
        (
            BuyAndSell,
            "buy",
            &["--tokens", "400", "--max-collateral", "255"],
            "slippage_cap",
        ),
        (BuyAndSell, "buy", &["--tokens", "400"], "read_factory_pool"),
    ];
    for (mode, command, flags, expected) in cases {
        let (transport, home, path) = write_setup_with(trade_fixture_with_mode(mode));
        let (wallet, participant) =
            write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let mut args = write_args(command, &path, participant);
        if expected == "read_factory_pool" {
            let collateral_arg = args
                .iter()
                .position(|arg| arg == "--collateral-definition")
                .unwrap();
            args[collateral_arg + 1] = id(83).to_string();
        }
        args.extend(flags.iter().map(|flag| (*flag).to_owned()));
        let mut output = Vec::new();
        let mut review = Vec::new();
        let code = run_command::<FixtureTransport, _>(
            Cli::try_parse_from(args).unwrap(),
            || panic!("trade must quote through the write wallet client"),
            || Ok(wallet),
            &mut output,
            &mut review,
            |_| panic!("an invalid trade must not ask for approval"),
        )
        .await
        .unwrap();

        let result: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(code, 1, "{result}");
        assert_eq!(result["status"], "preparation_failed");
        assert_eq!(result["submission"], "not_sent");
        assert_eq!(result["error"]["category"], expected);
        assert!(review.is_empty());
        assert_eq!(transport.sent_count(), 0);
    }
}

#[test]
fn buy_rejects_missing_or_conflicting_amount_flags() {
    use clap::error::ErrorKind::{ArgumentConflict, MissingRequiredArgument};

    let cases: &[(&[&str], _)] = &[
        (&[], MissingRequiredArgument),
        (&["--tokens", "100", "--collateral", "50"], ArgumentConflict),
        (&["--tokens", "100", "--min-tokens", "50"], ArgumentConflict),
        (
            &["--collateral", "100", "--max-collateral", "50"],
            ArgumentConflict,
        ),
        (
            &[
                "--tokens",
                "100",
                "--max-collateral",
                "60",
                "--min-tokens",
                "50",
            ],
            ArgumentConflict,
        ),
    ];
    for &(flags, expected) in cases {
        let mut args = write_args("buy", std::path::Path::new("guest.elf"), id(10));
        args.extend(flags.iter().copied().map(str::to_owned));
        assert_eq!(
            Cli::try_parse_from(args).unwrap_err().kind(),
            expected,
            "{flags:?}"
        );
    }
}

#[tokio::test]
async fn exact_output_sell_sends_the_reviewed_cap_once_after_a_fee_change() {
    use launchpad_client::{ClientError, CurveTrade, TradeLimit, quote_curve_trade};

    let (mut transport, home, path) = write_setup();
    let hash = HashType([48; 32]);
    transport.acknowledge(
        hash,
        Some(TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        }),
    );
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = write_args("sell", &path, participant);
    args.extend(["--collateral", "40", "--max-tokens", "100"].map(str::to_owned));
    let mut output = Vec::new();
    let flushed = Cell::new(false);
    let mut review = ReviewOutput {
        bytes: Vec::new(),
        flushed: &flushed,
    };
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("sell must quote through the write wallet client"),
        || Ok(wallet),
        &mut output,
        &mut review,
        |_| {
            assert!(flushed.get());
            assert_eq!(transport.sent_count(), 0);
            let (actor, bytes) = namespace_config(1_000);
            transport.save_live(actor, bytes);
            Ok(true)
        },
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "reverted");
    let preview = String::from_utf8(review.bytes).unwrap();
    assert!(preview.contains("Spend 93 launch tokens; receive 40 collateral"));
    assert!(preview.contains("Receipt is after both fees"));
    assert!(preview.contains("Maximum spend: 100 launch tokens (explicit limit)"));
    assert_eq!(transport.sent_count(), 1);
    assert!(matches!(
        sent_instruction(&transport, hash).await,
        curve_core::Message::SellExactOutput {
            amount_out: 40,
            max_amount_in: 100,
            ..
        }
    ));
    assert!(matches!(
        quote_curve_trade(
            &transport,
            curve_sale(),
            CurveTrade::SellExactOutput { collateral: 40 },
            Some(TradeLimit::Absolute(100)),
            1,
        )
        .await,
        Err(ClientError::QuoteSellExactOutput(
            pool::SwapError::SlippageExceeded
        ))
    ));
}

#[tokio::test]
async fn exact_output_sell_uses_the_cap_from_the_requested_slippage() {
    let (mut transport, home, path) = write_setup();
    let hash = HashType([49; 32]);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = write_args("sell", &path, participant);
    args.extend(["--collateral", "40", "--slippage-bps", "1000", "--yes"].map(str::to_owned));
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("sell must quote through the write wallet client"),
        || Ok(wallet),
        &mut output,
        &mut review,
        |_| panic!("--yes must skip the prompt"),
    )
    .await
    .unwrap();

    let result: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(code, 0, "{result}");
    assert!(
        String::from_utf8(review)
            .unwrap()
            .contains("Maximum spend: 102 launch tokens (1000 bps slippage)")
    );
    assert_eq!(transport.sent_count(), 1);
    assert!(matches!(
        sent_instruction(&transport, hash).await,
        curve_core::Message::SellExactOutput {
            amount_out: 40,
            max_amount_in: 102,
            ..
        }
    ));
}

#[test]
fn sell_rejects_missing_or_conflicting_amount_flags() {
    use clap::error::ErrorKind::{ArgumentConflict, MissingRequiredArgument};

    let cases: &[(&[&str], _)] = &[
        (&[], MissingRequiredArgument),
        (&["--tokens", "100", "--collateral", "40"], ArgumentConflict),
        (
            &["--tokens", "100", "--max-tokens", "110"],
            ArgumentConflict,
        ),
        (
            &["--collateral", "40", "--min-collateral", "30"],
            ArgumentConflict,
        ),
    ];
    for &(flags, expected) in cases {
        let mut args = write_args("sell", std::path::Path::new("guest.elf"), id(10));
        args.extend(flags.iter().copied().map(str::to_owned));
        assert_eq!(
            Cli::try_parse_from(args).unwrap_err().kind(),
            expected,
            "{flags:?}"
        );
    }
}

#[test]
fn numeric_limits_conflict_with_slippage_for_each_trade_form() {
    use clap::error::ErrorKind;

    for (command, input, absolute) in [
        ("buy", "--tokens", "--max-collateral"),
        ("buy", "--collateral", "--min-tokens"),
        ("sell", "--tokens", "--min-collateral"),
        ("sell", "--collateral", "--max-tokens"),
    ] {
        let mut args = write_args(command, std::path::Path::new("guest.elf"), id(10));
        args.extend([input, "100", absolute, "50", "--slippage-bps", "100"].map(str::to_owned));
        assert_eq!(
            Cli::try_parse_from(args).unwrap_err().kind(),
            ErrorKind::ArgumentConflict
        );
    }
}

#[test]
fn cli_accepts_the_same_slippage_range_as_the_sdk() {
    let mut args = write_args("buy", std::path::Path::new("guest.elf"), id(10));
    args.extend(["--tokens", "100", "--slippage-bps"].map(str::to_owned));
    for bps in ["0", "9999"] {
        Cli::try_parse_from(args.iter().map(String::as_str).chain([bps])).unwrap();
    }
    assert_eq!(
        Cli::try_parse_from(args.iter().map(String::as_str).chain(["10000"]))
            .unwrap_err()
            .kind(),
        clap::error::ErrorKind::ValueValidation,
    );
}
