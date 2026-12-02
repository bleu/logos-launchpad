use std::io::Write;

use clap::Parser;
use common::{HashType, block::TransactionReceipt};
use factory_core::{LbpCreationStage, TradeMode};
use launchpad_client::{EndingPolicy, TOKEN_PROGRAM_ACCOUNT_ID, WriteTransport};
use lee_core::account::Actor;
use lez_compat_core::token::{self, TokenKind, TokenState};
use serde_json::Value;
use wallet::WalletSequencerClient;

use super::{
    FixtureTransport, id, launchpad_transport::write_wallet, lbp_sale, reads::lbp_state, sale_args,
};
use crate::{args::Cli, run_command};

fn trade_args(engine: &str, command: &str) -> Vec<String> {
    let mut args = sale_args(engine);
    args[4] = command.into();
    args.extend(["--namespace-program-account".into(), id(5).to_string()]);
    args
}

fn trade_fixture(weighted: bool) -> FixtureTransport {
    custom_trade_fixture(weighted, |_| {}, |_| {})
}

fn custom_trade_fixture(
    weighted: bool,
    configure_launch: impl FnOnce(&mut factory_core::LbpLaunchState),
    configure_pool: impl FnOnce(&mut lbp_core::PoolAccount),
) -> FixtureTransport {
    let (factory, mut launch) = lbp_state(weighted);
    launch.creation_stage = LbpCreationStage::Complete;
    launch.trade_mode = TradeMode::BuyAndSell;
    launch.sell_fee_bps = 500;
    if weighted {
        launch.start_timestamp = 10;
        launch.end_timestamp = Some(110);
    } else {
        launch.ending_policy = EndingPolicy::Depletion;
        launch.end_timestamp = None;
    }
    configure_launch(&mut launch);
    let mut pool = lbp_sale::funded_pool(factory, &launch);
    if !weighted {
        pool.recorded_collateral = 500;
    }
    configure_pool(&mut pool);
    let mut node = FixtureTransport::default();
    node.save(factory, borsh::to_vec(&launch).unwrap());
    node.save(
        Actor::new(launch.pool_id, launch.lbp_program_id),
        borsh::to_vec(&pool).unwrap(),
    );
    save_namespace_config(&mut node, false);
    save_holding(
        &mut node,
        launch.pool_id,
        launch.token_definition_id,
        pool.remaining_inventory,
    );
    save_holding(
        &mut node,
        launch.pool_id,
        launch.collateral_definition_id,
        pool.recorded_collateral + pool.accrued_fees,
    );
    node
}

fn save_namespace_config(node: &mut FixtureTransport, frozen: bool) {
    node.save(
        Actor::new(curve_core::compute_config_pda(id(1), id(5)), id(5)),
        borsh::to_vec(&(*b"LZNSCONF", 3_u16, id(1), 200_u16, id(6), id(7), frozen)).unwrap(),
    );
}

fn save_holding(
    node: &mut FixtureTransport,
    owner: lee::AccountId,
    definition: lee::AccountId,
    balance: u128,
) {
    node.save(
        Actor::new(
            token::holding_address(TOKEN_PROGRAM_ACCOUNT_ID, owner, definition),
            TOKEN_PROGRAM_ACCOUNT_ID,
        ),
        borsh::to_vec(&TokenState::Holding {
            owner,
            definition,
            kind: TokenKind::Fungible,
            balance,
        })
        .unwrap(),
    );
}

#[tokio::test]
async fn sell_quote_rejects_a_vault_that_does_not_cover_recorded_collateral_and_fees() {
    let mut node = custom_trade_fixture(false, |_| {}, |pool| pool.accrued_fees = 20);
    let (_, launch) = lbp_state(false);
    save_holding(
        &mut node,
        launch.pool_id,
        launch.collateral_definition_id,
        519,
    );
    let (code, quote) = price(&node, "fixed-price", &["--sell", "--tokens", "100"]).await;

    assert_eq!(code, 1, "{quote}");
    assert_eq!(quote["error"]["category"], "quote_lbp_trade");
    assert!(
        quote["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Underfunded")
    );
}

async fn price(node: &FixtureTransport, engine: &str, amounts: &[&str]) -> (u8, Value) {
    let mut args = trade_args(engine, "price");
    args.extend(amounts.iter().map(|arg| (*arg).to_owned()));
    let mut output = Vec::new();
    let code = run_command::<_, FixtureTransport>(
        Cli::try_parse_from(args).unwrap(),
        || Ok(node.clone()),
        || panic!("price must not open a wallet"),
        &mut output,
        &mut Vec::new(),
        |_| panic!("price must not ask for trade approval"),
    )
    .await
    .unwrap();
    (code, serde_json::from_slice(&output).unwrap())
}

fn clock_bytes(block_id: u64, timestamp: u64) -> Vec<u8> {
    borsh::to_vec(&clock_core::ClockAccountData {
        block_id,
        timestamp,
    })
    .unwrap()
}

fn save_clock(node: &mut FixtureTransport, block_id: u64, timestamp: u64) {
    node.save(clock_core::clock_actor(), clock_bytes(block_id, timestamp));
}

#[tokio::test]
async fn weighted_price_cannot_quote_without_the_canonical_clock() {
    let node = trade_fixture(true);
    let (code, result) = price(&node, "weighted", &["--collateral", "100"]).await;
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["error"]["category"], "read_clock");
    assert_eq!(node.sent_count(), 0);
}

#[tokio::test]
async fn weighted_buy_checks_the_allowance_for_the_saved_pricing_block() {
    let mut node = custom_trade_fixture(
        true,
        |launch| launch.per_block_token_limit = Some(400),
        |pool| {
            pool.block_allocation.record(11, 6).unwrap();
        },
    );
    save_clock(&mut node, 11, 60_000);
    let (code, result) = price(&node, "weighted", &["--collateral", "100"]).await;
    assert_eq!(code, 1, "{result}");
    assert!(
        result["error"]["message"]
            .as_str()
            .unwrap()
            .contains("BlockAllocationExceeded")
    );

    save_clock(&mut node, 12, 60_000);
    let (code, result) = price(&node, "weighted", &["--collateral", "100"]).await;
    assert_eq!(code, 0, "{result}");
    assert_eq!(result["pricing_time"], 60);
    assert_eq!(result["amount_out"], 395);
}

#[tokio::test]
async fn weighted_trades_do_not_price_from_surplus_or_sell_against_the_seed() {
    let mut node = custom_trade_fixture(true, |_| {}, |pool| pool.accrued_fees = 20);
    save_clock(&mut node, 11, 60_000);
    let (_, launch) = lbp_state(true);
    save_holding(
        &mut node,
        launch.pool_id,
        launch.collateral_definition_id,
        5_000,
    );

    let (code, quote) = price(&node, "weighted", &["--collateral", "100"]).await;
    assert_eq!(code, 0, "{quote}");
    assert_eq!(quote["amount_out"], 395);
    for args in [
        ["--sell", "--tokens", "50"],
        ["--sell", "--collateral", "3"],
    ] {
        let (code, result) = price(&node, "weighted", &args).await;
        assert_eq!(code, 1, "{result}");
        assert!(
            result["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Underfunded")
        );
    }
}

#[tokio::test]
async fn lbp_buy_only_sales_reject_both_sell_forms() {
    for (weighted, engine) in [(false, "fixed-price"), (true, "weighted")] {
        let mut node = custom_trade_fixture(
            weighted,
            |launch| launch.trade_mode = TradeMode::BuyOnly,
            |_| {},
        );
        if weighted {
            save_clock(&mut node, 11, 60_000);
        }
        for args in [
            ["--sell", "--tokens", "100"],
            ["--sell", "--collateral", "10"],
        ] {
            let (code, result) = price(&node, engine, &args).await;
            assert_eq!(code, 1, "{result}");
            assert!(
                result["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("TradeDirectionUnsupported")
            );
        }
    }
}

#[tokio::test]
async fn fixed_price_paused_and_frozen_sales_do_not_quote() {
    let mut node = custom_trade_fixture(
        false,
        |launch| {
            launch.pause_policy = launchpad_client::PausePolicy::AuthorityControlled;
        },
        |pool| pool.trade_control = launchpad_client::TradeControl::Paused,
    );
    let (code, result) = price(&node, "fixed-price", &["--collateral", "257"]).await;
    assert_eq!(code, 1, "{result}");
    assert!(
        result["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Paused")
    );

    node = trade_fixture(false);
    save_namespace_config(&mut node, true);
    let (code, result) = price(&node, "fixed-price", &["--collateral", "257"]).await;
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["error"]["category"], "namespace_frozen");
}

#[tokio::test]
async fn allowlisted_buy_can_be_quoted_but_needs_membership_before_approval() {
    let node = custom_trade_fixture(
        false,
        |launch| {
            launch.buy_policy =
                launchpad_client::BuyPolicy::Allowlist(launchpad_client::AllowlistPolicy {
                    version: 1,
                    namespace: *launch.namespace.value(),
                    sale_policy_id: *launch.pool_id.value(),
                    root: [19; 32],
                });
        },
        |_| {},
    );
    let (code, quote) = price(&node, "fixed-price", &["--tokens", "100"]).await;
    assert_eq!(code, 0, "{quote}");
    assert_eq!(quote["amount_in"], 256);
    let (code, result, _) = write_trade(&node, "fixed-price", "buy", &["--tokens", "100"], |_| {
        panic!("proofless buy must not ask for approval")
    })
    .await;
    assert_eq!(code, 1, "{result}");
    assert_eq!(result["error"]["category"], "trade_membership_required");
    assert_eq!(node.sent_count(), 0);
}

#[tokio::test]
async fn fixed_price_does_not_partially_fill_an_oversized_buy() {
    let node = trade_fixture(false);
    let (code, result) = price(&node, "fixed-price", &["--collateral", "2044"]).await;
    assert_eq!(code, 1, "{result}");
    assert!(
        result["error"]["message"]
            .as_str()
            .unwrap()
            .contains("InvalidAmount")
    );
}

#[tokio::test]
async fn weighted_price_explains_a_saved_second_outside_the_sale_window() {
    let mut node = trade_fixture(true);
    for (millis, second) in [(9_999, 9), (110_000, 110)] {
        save_clock(&mut node, 11, millis);
        let (code, result) = price(&node, "weighted", &["--collateral", "100"]).await;
        assert_eq!(code, 1, "{result}");
        assert_eq!(
            result["error"]["message"],
            format!("saved chain second {second} is outside the sale window")
        );
    }
}

#[tokio::test]
async fn weighted_price_uses_the_saved_chain_second() {
    let mut node = trade_fixture(true);
    // 100 in, 2 in fees. The collateral and token weights are 40:60, then 50:50.
    for (millis, second, expected_tokens) in [(10_999, 10, 292), (60_999, 60, 395)] {
        save_clock(&mut node, 11, millis);
        let (code, quote) = price(&node, "weighted", &["--collateral", "100"]).await;

        assert_eq!(code, 0, "{quote}");
        assert_eq!(quote["pricing_time"], second);
        assert_eq!(quote["amount_out"], expected_tokens);
    }
    assert_eq!(node.sent_count(), 0);
}

#[tokio::test]
async fn fixed_price_quote_spends_the_full_input_without_a_wallet() {
    let node = trade_fixture(false);
    let (code, quote) = price(&node, "fixed-price", &["--collateral", "257"]).await;

    assert_eq!(code, 0, "{quote}");
    assert_eq!(quote["engine"], "fixed-price");
    assert_eq!(quote["amount_in"], 257);
    assert_eq!(quote["namespace_fee"], 6);
    assert_eq!(quote["amount_out"], 100);
    assert_eq!(quote["min_amount_out"], 99);
    assert_eq!(node.sent_count(), 0);
}

async fn write_trade(
    node: &FixtureTransport,
    engine: &str,
    command: &str,
    amounts: &[&str],
    approve: impl FnOnce(&mut dyn Write) -> eyre::Result<bool>,
) -> (u8, Value, String) {
    let home = tempfile::tempdir().unwrap();
    let program = programs::clock();
    let path = home.path().join("lbp.elf");
    std::fs::write(&path, program.elf()).unwrap();
    let mut transport = node.clone();
    transport.deploy(id(3), program.id());
    let (wallet, participant) = write_wallet(home.path(), transport, WriteTransport::new);
    let mut args = trade_args(engine, command);
    args.extend(
        [
            "--factory-program-path",
            path.to_str().unwrap(),
            "--engine-program-path",
            path.to_str().unwrap(),
            "--participant",
            &participant.to_string(),
        ]
        .into_iter()
        .chain(amounts.iter().copied())
        .map(str::to_owned),
    );
    let mut output = Vec::new();
    let mut review = Vec::new();
    let code = run_command::<FixtureTransport, _>(
        Cli::try_parse_from(args).unwrap(),
        || panic!("trade must quote through the write wallet client"),
        || Ok(wallet),
        &mut output,
        &mut review,
        approve,
    )
    .await
    .unwrap();
    (
        code,
        serde_json::from_slice(&output).unwrap(),
        String::from_utf8(review).unwrap(),
    )
}

async fn sent_instruction(node: &FixtureTransport, hash: HashType) -> lbp_core::Message {
    let (tx, _) = node.get_transaction(hash).await.unwrap().unwrap();
    let (_, bytes) = tx.public_call().unwrap();
    let lbp_core::Message::Execute { pool, instruction } = borsh::from_slice(bytes).unwrap() else {
        panic!("expected an LBP trade");
    };
    assert_eq!(pool, lbp_state(false).1.pool_id);
    *instruction
}

fn weighted_sell_fixture() -> FixtureTransport {
    let mut node = custom_trade_fixture(
        true,
        |_| {},
        |pool| {
            pool.recorded_collateral = 500;
            let lbp_core::PoolMode::Weighted {
                pricing_collateral, ..
            } = &mut pool.mode
            else {
                unreachable!();
            };
            *pricing_collateral = 500;
        },
    );
    save_clock(&mut node, 11, 60_000);
    node
}

#[tokio::test]
async fn a_clock_change_after_approval_does_not_replace_the_weighted_trade() {
    let mut node = trade_fixture(true);
    save_clock(&mut node, 11, 60_000);
    let hash = HashType([59; 32]);
    node.acknowledge(
        hash,
        Some(TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        }),
    );
    let (code, result, review) =
        write_trade(&node, "weighted", "buy", &["--collateral", "100"], |_| {
            node.save_live(clock_core::clock_actor(), clock_bytes(12, 110_000));
            Ok(true)
        })
        .await;

    assert_eq!(code, 1, "{result}");
    assert_eq!(result["status"], "reverted");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    assert!(review.contains("Saved chain second: 60"));
    assert!(matches!(
        sent_instruction(&node, hash).await,
        lbp_core::Message::BuyWeightedExactInput {
            amount_in: 100,
            min_amount_out: 392,
            membership: None
        }
    ));
    assert_eq!(node.sent_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn pending_weighted_sell_keeps_the_original_hash_after_a_lost_reply() {
    let mut node = weighted_sell_fixture();
    let (send_hash, received_hash) = std::sync::mpsc::channel();
    node.accept_and_lose_reply(None, move |hash| send_hash.send(hash).unwrap());
    let (code, result, review) = write_trade(
        &node,
        "weighted",
        "sell",
        &["--collateral", "94", "--max-tokens", "212", "--yes"],
        |_| panic!("--yes must skip the prompt"),
    )
    .await;

    let hash = received_hash.try_recv().unwrap();
    assert_eq!(code, 3, "{result}");
    assert_eq!(result["status"], "pending");
    assert_eq!(result["submission"], "unknown");
    assert_eq!(result["transaction_hash"], hex::encode(hash));
    assert!(review.contains("Maximum spend: 212 launch tokens"));
    assert!(matches!(
        sent_instruction(&node, hash).await,
        lbp_core::Message::SellWeightedExactOutput {
            amount_out: 94,
            max_amount_in: 212
        }
    ));
    assert_eq!(node.sent_count(), 1);
}

#[tokio::test]
async fn weighted_exact_output_sell_sends_the_reviewed_token_cap() {
    let mut node = weighted_sell_fixture();
    let hash = HashType([58; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (code, result, review) = write_trade(
        &node,
        "weighted",
        "sell",
        &["--collateral", "94", "--max-tokens", "212"],
        |_| Ok(true),
    )
    .await;

    assert_eq!(code, 0, "{result}");
    assert!(
        review.contains("Spend 208 launch tokens; receive 94 collateral"),
        "{review}"
    );
    assert!(matches!(
        sent_instruction(&node, hash).await,
        lbp_core::Message::SellWeightedExactOutput {
            amount_out: 94,
            max_amount_in: 212
        }
    ));
}

#[tokio::test]
async fn weighted_exact_input_sell_floors_the_net_receipt() {
    let mut node = weighted_sell_fixture();
    let hash = HashType([57; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (code, result, review) =
        write_trade(&node, "weighted", "sell", &["--tokens", "201"], |_| {
            Ok(true)
        })
        .await;

    assert_eq!(code, 0, "{result}");
    assert!(
        review.contains("Spend 201 launch tokens; receive 93 collateral"),
        "{review}"
    );
    assert!(matches!(
        sent_instruction(&node, hash).await,
        lbp_core::Message::SellWeightedExactInput {
            amount_in: 201,
            min_amount_out: 93
        }
    ));
}

#[tokio::test]
async fn weighted_exact_output_buy_sends_the_reviewed_cap() {
    let mut node = trade_fixture(true);
    save_clock(&mut node, 11, 60_000);
    let hash = HashType([56; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (code, result, review) = write_trade(
        &node,
        "weighted",
        "buy",
        &["--tokens", "200", "--max-collateral", "38"],
        |_| Ok(true),
    )
    .await;

    assert_eq!(code, 0, "{result}");
    assert!(review.contains("Spend 35 collateral; receive 200 launch tokens"));
    assert!(review.contains("Maximum spend: 38 collateral (explicit limit)"));
    assert!(matches!(
        sent_instruction(&node, hash).await,
        lbp_core::Message::BuyWeightedExactOutput {
            amount_out: 200,
            max_amount_in: 38,
            membership: None
        }
    ));
}

#[tokio::test]
async fn weighted_exact_input_buy_sends_the_reviewed_floor() {
    let mut node = trade_fixture(true);
    save_clock(&mut node, 11, 60_000);
    let hash = HashType([55; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (code, result, review) =
        write_trade(&node, "weighted", "buy", &["--collateral", "100"], |_| {
            Ok(true)
        })
        .await;

    assert_eq!(code, 0, "{result}");
    assert!(review.contains("Saved chain second: 60"));
    assert!(review.contains("Spend 100 collateral; receive 395 launch tokens"));
    assert!(review.contains("Minimum receipt: 392 launch tokens (100 bps slippage)"));
    assert!(matches!(
        sent_instruction(&node, hash).await,
        lbp_core::Message::BuyWeightedExactInput {
            amount_in: 100,
            min_amount_out: 392,
            membership: None
        }
    ));
}

#[tokio::test]
async fn fixed_price_exact_output_sell_sends_the_reviewed_token_cap() {
    let mut node = trade_fixture(false);
    let hash = HashType([54; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (code, result, review) = write_trade(
        &node,
        "fixed-price",
        "sell",
        &["--collateral", "232", "--max-tokens", "103"],
        |_| Ok(true),
    )
    .await;

    assert_eq!(code, 0, "{result}");
    assert!(review.contains("Spend 100 launch tokens; receive 232 collateral"));
    assert!(review.contains("Maximum spend: 103 launch tokens (explicit limit)"));
    assert!(matches!(
        sent_instruction(&node, hash).await,
        lbp_core::Message::SellExactOutput {
            amount_out: 232,
            max_amount_in: 103,
            ..
        }
    ));
}

#[tokio::test]
async fn fixed_price_exact_input_sell_floors_the_net_receipt() {
    let mut node = trade_fixture(false);
    let hash = HashType([53; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (code, result, review) =
        write_trade(&node, "fixed-price", "sell", &["--tokens", "100"], |_| {
            Ok(true)
        })
        .await;

    assert_eq!(code, 0, "{result}");
    assert!(review.contains("Spend 100 launch tokens; receive 232 collateral"));
    assert!(review.contains("Namespace fee: 5 collateral; retained sell fee: 13 collateral"));
    assert!(review.contains("Minimum receipt: 230 collateral (100 bps slippage)"));
    assert!(matches!(
        sent_instruction(&node, hash).await,
        lbp_core::Message::SellExactInput {
            amount_in: 100,
            min_amount_out: 230,
            ..
        }
    ));
}

#[tokio::test]
async fn fixed_price_buy_reports_the_direction_of_the_failed_limit() {
    let node = trade_fixture(false);
    for (args, category) in [
        (
            ["--tokens", "100", "--max-collateral", "255"],
            "slippage_cap",
        ),
        (
            ["--collateral", "257", "--min-tokens", "101"],
            "slippage_floor",
        ),
    ] {
        let (code, result, _) = write_trade(&node, "fixed-price", "buy", &args, |_| {
            panic!("invalid trade must not ask for approval")
        })
        .await;
        assert_eq!(code, 1, "{result}");
        assert_eq!(result["error"]["category"], category);
    }
    assert_eq!(node.sent_count(), 0);
}

#[tokio::test]
async fn fixed_price_exact_output_buy_caps_the_full_debit() {
    let mut node = trade_fixture(false);
    let hash = HashType([52; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (code, result, review) = write_trade(
        &node,
        "fixed-price",
        "buy",
        &["--tokens", "100", "--max-collateral", "260"],
        |_| Ok(true),
    )
    .await;

    assert_eq!(code, 0, "{result}");
    assert!(review.contains("Spend 256 collateral; receive 100 launch tokens"));
    assert!(review.contains("Maximum spend: 260 collateral (explicit limit)"));
    assert!(matches!(
        sent_instruction(&node, hash).await,
        lbp_core::Message::BuyExactOutput {
            amount_out: 100,
            max_amount_in: 260,
            membership: None,
            ..
        }
    ));
}

#[tokio::test]
async fn fixed_price_buy_sends_the_reviewed_floor() {
    let mut node = trade_fixture(false);
    let hash = HashType([51; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let (code, result, review) = write_trade(
        &node,
        "fixed-price",
        "buy",
        &["--collateral", "257"],
        |_| {
            assert_eq!(node.sent_count(), 0);
            Ok(true)
        },
    )
    .await;

    assert_eq!(code, 0, "{result}");
    assert_eq!(result["status"], "executed");
    assert!(review.contains("Spend 257 collateral; receive 100 launch tokens"));
    assert!(review.contains("Minimum receipt: 99 launch tokens (100 bps slippage)"));
    assert_eq!(node.sent_count(), 1);
    assert!(matches!(
        sent_instruction(&node, hash).await,
        lbp_core::Message::BuyExactInput {
            amount_in: 257,
            min_amount_out: 99,
            membership: None,
            ..
        }
    ));
}

#[tokio::test]
async fn lbp_buys_read_membership_files_for_both_amount_forms() {
    use launchpad_client::{
        BuyPolicy, LbpSale, SaleSelection,
        allowlist::{AllowlistBundle, TradeMembership},
    };
    use lbp_core::Message;

    let key = lee::PrivateKey::try_new([1; 32]).unwrap();
    let address = lee::AccountId::from(&lee::PublicKey::new_from_private_key(&key));
    for (weighted, engine) in [(false, "fixed-price"), (true, "weighted")] {
        let (factory, launch) = lbp_state(weighted);
        let sale = LbpSale {
            namespace: launch.namespace,
            factory_program_id: factory.program_account_id,
            lbp_program_id: launch.lbp_program_id,
            namespace_program_id: id(5),
            collateral_definition: launch.collateral_definition_id,
            launch_salt: launch.launch_salt,
        };
        let selection = if weighted {
            SaleSelection::Weighted(sale)
        } else {
            SaleSelection::FixedPrice(sale)
        };
        let bundle = AllowlistBundle::build(selection, &[address.to_string()]).unwrap();
        let mut node = custom_trade_fixture(
            weighted,
            |launch| {
                launch.buy_policy = BuyPolicy::Allowlist(bundle.policy);
            },
            |_| {},
        );
        if weighted {
            save_clock(&mut node, 11, 60_000);
        }
        let membership = TradeMembership {
            version: 1,
            namespace: sale.namespace,
            pool: launch.pool_id,
            address,
            path: bundle.members.into_iter().next().unwrap().path,
        };
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("membership.json");
        std::fs::write(&path, serde_json::to_vec(&membership).unwrap()).unwrap();

        for (i, (flags, limit)) in [
            (
                ["--tokens", "100", "--max-collateral", "260"],
                "Maximum spend: 260 collateral",
            ),
            (
                ["--collateral", "257", "--min-tokens", "99"],
                "Minimum receipt: 99 launch tokens",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let hash = HashType([60 + i as u8; 32]);
            node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
            let args: Vec<_> = flags
                .into_iter()
                .chain(["--membership-file", path.to_str().unwrap()])
                .collect();
            let (code, result, review) = write_trade(&node, engine, "buy", &args, |_| {
                assert_eq!(node.sent_count(), i);
                Ok(true)
            })
            .await;
            assert_eq!(code, 0, "{engine}: {result}");
            assert_eq!(result["status"], "executed");
            assert!(review.contains(limit));
            assert_eq!(review.contains("Saved chain second: 60"), weighted);
            let proof = match (weighted, i, sent_instruction(&node, hash).await) {
                (
                    false,
                    0,
                    Message::BuyExactOutput {
                        membership,
                        amount_out: 100,
                        max_amount_in: 260,
                        ..
                    },
                )
                | (
                    true,
                    0,
                    Message::BuyWeightedExactOutput {
                        membership,
                        amount_out: 100,
                        max_amount_in: 260,
                    },
                )
                | (
                    false,
                    1,
                    Message::BuyExactInput {
                        membership,
                        amount_in: 257,
                        min_amount_out: 99,
                        ..
                    },
                )
                | (
                    true,
                    1,
                    Message::BuyWeightedExactInput {
                        membership,
                        amount_in: 257,
                        min_amount_out: 99,
                    },
                ) => membership,
                _ => panic!("expected a {engine} buy with the reviewed limit"),
            };
            assert!(proof.as_ref() == Some(&membership.path));
        }
        assert_eq!(node.sent_count(), 2);
    }
}
