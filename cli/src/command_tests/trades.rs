use std::{
    cell::Cell,
    io::{self, Write},
    path::Path,
};

use clap::Parser;
use common::{HashType, block::TransactionReceipt};
use launchpad_client::{PoolProgram, TrustedDeployment, WriteTransport};
use lee::AccountId;
use lee_core::{account::Actor, program::ProgramId};
use serde_json::Value;
use wallet::WalletSequencerClient;

use super::{
    curve_fixture::{curve_sale, curve_state, funded_curve_pool},
    id,
    launchpad_transport::{FixtureTransport, write_wallet},
};
use crate::{args::Cli, profile::DeploymentProfile, run_command};

fn trade_fixture() -> FixtureTransport {
    trade_fixture_with_mode(factory_core::TradeMode::BuyAndSell)
}

mod membership;
mod profile;

fn trade_fixture_with_mode(mode: factory_core::TradeMode) -> FixtureTransport {
    trade_fixture_with_policy(mode, launchpad_client::BuyPolicy::Open)
}

fn trade_fixture_with_policy(
    mode: factory_core::TradeMode,
    policy: launchpad_client::BuyPolicy,
) -> FixtureTransport {
    trade_fixture_with_reserve(mode, policy, 1_000)
}

fn same_total_fixture() -> FixtureTransport {
    trade_fixture_with_reserve(
        factory_core::TradeMode::BuyOnly,
        launchpad_client::BuyPolicy::Open,
        100,
    )
}

fn trade_fixture_with_reserve(
    mode: factory_core::TradeMode,
    policy: launchpad_client::BuyPolicy,
    virtual_collateral: u128,
) -> FixtureTransport {
    let sale = curve_sale();
    let mut state = curve_state(sale);
    state.creation_stage = factory_core::CreationStage::Active;
    state.trade_mode = mode;
    state.buy_policy = policy;
    state.virtual_collateral_reserve = virtual_collateral;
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

const SEQUENCER_URL: &str = "http://127.0.0.1:8080";

pub(super) fn trade_profile(
    deployment: TrustedDeployment,
    default_participant: Option<AccountId>,
) -> DeploymentProfile {
    DeploymentProfile {
        sequencer_url: SEQUENCER_URL.into(),
        deployments: vec![deployment],
        default_participant,
    }
}

fn curve_profile(
    image_id: Option<ProgramId>,
    default_participant: Option<AccountId>,
) -> DeploymentProfile {
    let sale = curve_sale();
    trade_profile(
        TrustedDeployment {
            factory: sale.factory_program_id,
            engine: PoolProgram::BondingCurve {
                program: sale.curve_program_id,
            },
            image_id,
        },
        default_participant,
    )
}

fn write_profile(participant: AccountId) -> DeploymentProfile {
    curve_profile(Some(programs::clock().id()), Some(participant))
}

fn save_curve_profile(path: &Path, image_id: Option<ProgramId>, participant: Option<AccountId>) {
    let sale = curve_sale();
    let profile = serde_json::json!({
        "sequencer_url": SEQUENCER_URL,
        "deployments": [{
            "factory": sale.factory_program_id.to_string(),
            "engine": {
                "kind": "bonding-curve",
                "program": sale.curve_program_id.to_string(),
            },
            "image_id": image_id,
        }],
        "default_participant": participant.map(|account| account.to_string()),
    });
    std::fs::write(path, serde_json::to_vec(&profile).unwrap()).unwrap();
}

pub(super) fn pool_trade_args(command: &str, pool: AccountId) -> Vec<String> {
    ["launchpad", "--json", command, "--pool", &pool.to_string()]
        .map(str::to_owned)
        .into()
}

fn curve_pool() -> AccountId {
    curve_state(curve_sale()).pool_id
}

fn trade_args(command: &str) -> Vec<String> {
    pool_trade_args(command, curve_pool())
}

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
    assert_eq!(quote["amount_in"], 69);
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

fn write_setup() -> (FixtureTransport, tempfile::TempDir) {
    write_setup_with(trade_fixture())
}

fn write_setup_with(mut transport: FixtureTransport) -> (FixtureTransport, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    transport.deploy(curve_sale().curve_program_id, programs::clock().id());
    (transport, home)
}

async fn sent_instruction(transport: &FixtureTransport, hash: HashType) -> curve_core::Message {
    let (tx, _) = transport.get_transaction(hash).await.unwrap().unwrap();
    let (actor, bytes) = tx.public_call().unwrap();
    assert_eq!(actor.program_account_id, curve_sale().curve_program_id);
    let curve_core::Message::Execute { pool, instruction } = borsh::from_slice(bytes).unwrap()
    else {
        panic!("expected a signed curve trade");
    };
    assert_eq!(pool, curve_pool());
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
async fn buy_shows_the_same_total_offer_but_yes_submits_only_the_requested_tokens() {
    for tokens in [799, 800] {
        let (mut transport, home) = write_setup_with(same_total_fixture());
        let hash = HashType([43; 32]);
        transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
        let (wallet, participant) =
            write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let mut args = trade_args("buy");
        args.extend(
            [
                "--tokens",
                &tokens.to_string(),
                "--max-collateral",
                "69",
                "--yes",
            ]
            .map(str::to_owned),
        );
        let mut review = Vec::new();
        let code = run_command::<FixtureTransport, _>(
            Cli::try_parse_from(args).unwrap(),
            || panic!("buy must use the wallet client"),
            || Ok(wallet),
            |_| Ok(write_profile(participant)),
            &mut Vec::new(),
            &mut review,
            |_| panic!("--yes must not prompt"),
        )
        .await
        .unwrap();

        assert_eq!(code, 0);
        let preview = String::from_utf8(review).unwrap();
        assert_eq!(
            preview.contains("--tokens 800 --max-collateral 69"),
            tokens == 799
        );
        assert_eq!(transport.sent_count(), 1);
        assert!(matches!(
            sent_instruction(&transport, hash).await,
            curve_core::Message::SwapExactOutput { amount_out, max_amount_in: 69, .. } if amount_out == tokens
        ));
    }
}

#[tokio::test]
async fn buy_uses_the_profile_participant_and_sends_the_reviewed_cap() {
    let (mut transport, home) = write_setup();
    let hash = HashType([43; 32]);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let path = home.path().join("profile.json");
    save_curve_profile(&path, Some(programs::clock().id()), Some(participant));
    let mut args = trade_args("buy");
    args.extend(
        [
            "--tokens",
            "400",
            "--max-collateral",
            "260",
            "--profile",
            path.to_str().unwrap(),
        ]
        .map(str::to_owned),
    );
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
        |selected| {
            assert_eq!(selected, Some(path.as_path()));
            DeploymentProfile::load(selected.unwrap(), SEQUENCER_URL)
        },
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
    assert!(preview.contains(&format!("Pool: {}.", curve_pool())));
    assert!(preview.contains(&format!("Participant: {participant}.")));
    assert!(preview.contains(&format!(
        "bonding-curve buy_exact_output quote for namespace {}",
        curve_sale().namespace
    )));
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
    use launchpad_client::{ClientError, Trade, TradeClient, TradeLimit, TradeRequest};

    let (mut transport, home) = write_setup();
    let hash = HashType([47; 32]);
    transport.acknowledge(
        hash,
        Some(TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        }),
    );
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = trade_args("buy");
    args.extend(["--tokens", "400"].map(str::to_owned));
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("buy must quote through the write wallet client"),
        || Ok(wallet),
        |_| Ok(write_profile(participant)),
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
        TradeClient::new(&transport, &curve_profile(None, None).deployments)
            .quote(
                curve_pool(),
                TradeRequest {
                    trade: Trade::BuyExactOutput { tokens: 400 },
                    limit: Some(TradeLimit::Absolute(258)),
                },
            )
            .await,
        Err(ClientError::QuoteBuy(pool::SwapError::SlippageExceeded))
    ));
}

#[tokio::test]
async fn buy_with_collateral_uses_the_override_and_sends_the_selected_floor_with_yes() {
    for (limit, floor, preview_limit) in [
        (["--slippage-bps", "133"], 395, "133 bps slippage"),
        (["--min-tokens", "390"], 390, "explicit limit"),
    ] {
        let (mut transport, home) = write_setup();
        let hash = HashType([44; 32]);
        transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
        let (wallet, participant) =
            write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let mut args = trade_args("buy");
        args.extend(
            [
                "--collateral",
                "256",
                "--yes",
                "--participant",
                &participant.to_string(),
            ]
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
            |_| Ok(write_profile(id(90))),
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
        assert!(preview.contains(&format!("Participant: {participant}.")));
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
    let (mut transport, home) = write_setup();
    let sale = curve_sale();
    let hash = HashType([45; 32]);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = trade_args("sell");
    args.extend(["--tokens", "100", "--min-collateral", "40"].map(str::to_owned));
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("sell must quote through the write wallet client"),
        || Ok(wallet),
        |_| Ok(write_profile(participant)),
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
    let (transport, home) = write_setup();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = trade_args("buy");
    args.extend(["--tokens", "400"].map(str::to_owned));
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("buy must quote through the write wallet client"),
        || Ok(wallet),
        |_| Ok(write_profile(participant)),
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
    let (transport, home) = write_setup();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = trade_args("sell");
    args.extend(["--tokens", "100"].map(str::to_owned));
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("sell must quote through the write wallet client"),
        || Ok(wallet),
        |_| Ok(write_profile(participant)),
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
        let (mut transport, home) = write_setup();
        if acknowledged {
            transport.acknowledge(hash, None);
        } else {
            transport.accept_and_lose_reply(None, |_| {});
        }
        let (wallet, participant) =
            write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let mut args = trade_args("buy");
        args.extend(["--tokens", "400", "--max-collateral", "260", "--yes"].map(str::to_owned));
        let mut output = Vec::new();
        let code = run_command::<FixtureTransport, _>(
            Cli::try_parse_from(args).unwrap(),
            || panic!("buy must quote through the write wallet client"),
            || Ok(wallet),
            |_| Ok(write_profile(participant)),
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
            let hash = result["transaction_hash"].as_str().unwrap();
            let cli = Cli::try_parse_from(["launchpad", "--json", "tx-status", hash]).unwrap();
            let mut status = Vec::new();
            let code = run_command::<_, FixtureTransport>(
                cli,
                || Ok(transport.clone()),
                || panic!("tx-status must not open a wallet"),
                |_| panic!("tx-status must not load a profile"),
                &mut status,
                &mut Vec::new(),
                |_| panic!("tx-status must not ask for trade approval"),
            )
            .await
            .unwrap();

            let status: Value = serde_json::from_slice(&status).unwrap();
            assert_eq!(code, 3, "{status}");
            assert_eq!(status["status"], "included");
            assert_eq!(status["transaction_hash"], hash);
            assert_eq!(transport.sent_count(), 1);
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
        (
            BuyAndSell,
            "buy",
            &["--tokens", "400"],
            "pool_account_missing",
        ),
    ];
    for (mode, command, flags, expected) in cases {
        let (transport, home) = write_setup_with(trade_fixture_with_mode(mode));
        let (wallet, participant) =
            write_wallet(home.path(), transport.clone(), WriteTransport::new);
        let pool = if expected == "pool_account_missing" {
            id(83)
        } else {
            curve_pool()
        };
        let mut args = pool_trade_args(command, pool);
        args.extend(flags.iter().map(|flag| (*flag).to_owned()));
        let mut output = Vec::new();
        let mut review = Vec::new();
        let code = run_command::<FixtureTransport, _>(
            Cli::try_parse_from(args).unwrap(),
            || panic!("trade must quote through the write wallet client"),
            || Ok(wallet),
            |_| Ok(write_profile(participant)),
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
fn trades_require_a_pool_and_reject_the_removed_identity_and_program_flags() {
    use clap::error::ErrorKind::{MissingRequiredArgument, UnknownArgument};

    for command in ["price", "buy", "sell"] {
        assert_eq!(
            Cli::try_parse_from(["launchpad", command, "--tokens", "100"])
                .unwrap_err()
                .kind(),
            MissingRequiredArgument,
        );
        for flag in [
            "--engine",
            "--launch-salt",
            "--collateral-definition",
            "--factory-program-account",
            "--engine-program-account",
            "--curve-program-account",
            "--namespace-program-account",
            "--factory-program-path",
            "--engine-program-path",
            "--curve-program-path",
            "--authority-router-path",
        ] {
            let mut args = trade_args(command);
            args.extend(["--tokens", "100", flag, "unused"].map(str::to_owned));
            let error = Cli::try_parse_from(args).unwrap_err();
            assert_eq!(error.kind(), UnknownArgument, "{command} {flag}: {error}");
        }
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
        let mut args = trade_args("buy");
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
    use launchpad_client::{ClientError, Trade, TradeClient, TradeLimit, TradeRequest};

    let (mut transport, home) = write_setup();
    let hash = HashType([48; 32]);
    transport.acknowledge(
        hash,
        Some(TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        }),
    );
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = trade_args("sell");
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
        |_| Ok(write_profile(participant)),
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
        TradeClient::new(&transport, &curve_profile(None, None).deployments)
            .quote(
                curve_pool(),
                TradeRequest {
                    trade: Trade::SellExactOutput { collateral: 40 },
                    limit: Some(TradeLimit::Absolute(100)),
                },
            )
            .await,
        Err(ClientError::QuoteSellExactOutput(
            pool::SwapError::SlippageExceeded
        ))
    ));
}

#[tokio::test]
async fn exact_output_sell_uses_the_cap_from_the_requested_slippage() {
    let (mut transport, home) = write_setup();
    let hash = HashType([49; 32]);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let mut args = trade_args("sell");
    args.extend(["--collateral", "40", "--slippage-bps", "1000", "--yes"].map(str::to_owned));
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("sell must quote through the write wallet client"),
        || Ok(wallet),
        |_| Ok(write_profile(participant)),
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
        let mut args = trade_args("sell");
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
        let mut args = trade_args(command);
        args.extend([input, "100", absolute, "50", "--slippage-bps", "100"].map(str::to_owned));
        assert_eq!(
            Cli::try_parse_from(args).unwrap_err().kind(),
            ErrorKind::ArgumentConflict
        );
    }
}

#[test]
fn cli_accepts_the_same_slippage_range_as_the_sdk() {
    let mut args = trade_args("buy");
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
