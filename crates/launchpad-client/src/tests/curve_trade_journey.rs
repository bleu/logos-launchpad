use common::{HashType, block::TransactionReceipt, transaction::LeeTransaction};
use lee_core::account::Actor;
use wallet::WalletSequencerClient;

use crate::{
    ClientError, CurveTrade, ProgramHandle, SaleSelection, TradeBound, TradeLimit, WriteTransport,
    allowlist::{AllowlistBundle, TradeMembership},
    prepare_curve_trade, prepare_trade, quote_curve_trade,
};

use super::{
    fixtures::{matching_factory_pool, pool_snapshot, sale, valid_factory_state},
    launchpad_transport::{FixtureTransport, write_wallet},
};

fn trade_state() -> (factory_core::FactoryState, curve_core::PoolAccount) {
    let mut state = valid_factory_state(sale());
    state.virtual_collateral_reserve = 1_000;
    state.sell_fee_bps = 500;
    let pool = matching_factory_pool(&state);
    (state, pool)
}

fn save_clock(transport: &mut FixtureTransport, block_id: u64) {
    transport.save(
        clock_core::clock_actor(),
        borsh::to_vec(&clock_core::ClockAccountData {
            block_id,
            timestamp: 1_000,
        })
        .unwrap(),
    );
}

fn capped_trade_fixture() -> FixtureTransport {
    let mut transport = trade_fixture();
    let (mut state, mut pool) = trade_state();
    state.per_block_token_limit = Some(500);
    pool.block_allocation.limit = Some(500);
    pool.block_allocation.observed_block = Some(12);
    pool.block_allocation.tokens_sold = 200;
    save_trade_state(&mut transport, &state, &pool);
    transport
}

#[tokio::test]
async fn a_capped_buy_rejects_a_clock_read_older_than_the_pool_allocation() {
    let mut transport = capped_trade_fixture();
    save_clock(&mut transport, 11);
    let result = quote_curve_trade(
        &transport,
        sale(),
        CurveTrade::BuyExactOutput { tokens: 400 },
        None,
        1,
    )
    .await;
    assert!(
        matches!(result, Err(ClientError::CurveAllocationClockBehind)),
        "{result:?}"
    );
}

fn save_trade_state(
    transport: &mut FixtureTransport,
    state: &factory_core::FactoryState,
    pool: &curve_core::PoolAccount,
) {
    let sale = sale();
    let owner = factory_core::compute_factory_pda(
        sale.namespace,
        sale.factory_program_id,
        sale.launch_salt,
    );
    transport.save(
        Actor::new(owner, sale.factory_program_id),
        borsh::to_vec(state).unwrap(),
    );
    transport.save(
        Actor::new(state.pool_id, sale.curve_program_id),
        borsh::to_vec(pool).unwrap(),
    );
}

fn trade_fixture() -> FixtureTransport {
    let (state, pool) = trade_state();
    let mut transport = FixtureTransport::default();
    save_trade_state(&mut transport, &state, &pool);
    save_namespace_config(&mut transport, &config_with_fee(200));
    transport
}

fn config_with_fee(bps: u16) -> curve_core::Config {
    let (_, mut config) = pool_snapshot();
    config.protocol_fee_bps = bps;
    config
}

fn namespace_config_actor() -> Actor {
    let sale = sale();
    Actor::new(
        curve_core::compute_config_pda(sale.namespace, sale.curve_program_id),
        sale.curve_program_id,
    )
}

fn save_namespace_config(transport: &mut FixtureTransport, config: &curve_core::Config) {
    transport.save(namespace_config_actor(), borsh::to_vec(config).unwrap());
}

#[tokio::test]
async fn exact_output_buy_defaults_to_one_percent_of_the_full_debit() {
    let quote = quote_curve_trade(
        &trade_fixture(),
        sale(),
        CurveTrade::BuyExactOutput { tokens: 400 },
        None,
        1,
    )
    .await
    .unwrap();

    assert_eq!(quote.limit, TradeLimit::SlippageBps(100));
    assert_eq!(quote.bound, TradeBound::MaxInput(258));
    assert_eq!(quote.amounts.amount_in, 256);
    assert_eq!(quote.amounts.amount_out, 400);
    assert_eq!(quote.amounts.protocol_fee, 6);
}

#[tokio::test]
async fn an_allowlisted_buy_can_be_quoted_but_not_prepared_without_membership() {
    let sale = sale();
    let mut transport = trade_fixture();
    let (mut state, mut pool) = trade_state();
    let policy = crate::AllowlistPolicy {
        version: 1,
        namespace: *sale.namespace.value(),
        sale_policy_id: *state.pool_id.value(),
        root: [19; 32],
    };
    state.buy_policy = crate::BuyPolicy::Allowlist(policy);
    pool.buy_policy = state.buy_policy.clone();
    save_trade_state(&mut transport, &state, &pool);
    let trade = CurveTrade::BuyExactOutput { tokens: 400 };
    assert_eq!(
        quote_curve_trade(&transport, sale, trade, None, 1)
            .await
            .unwrap()
            .bound,
        TradeBound::MaxInput(258)
    );
    let participant = lee::AccountId::new([99; 32]);
    let result = prepare_curve_trade(&transport, sale, participant, trade, None, 1).await;
    assert!(
        matches!(result, Err(ClientError::TradeMembershipRequired)),
        "{result:?}"
    );
}

fn allowlisted_trade_fixture(approved: lee::AccountId) -> (FixtureTransport, TradeMembership) {
    let mut transport = trade_fixture();
    let (mut state, mut pool) = trade_state();
    let selected_sale = SaleSelection::BondingCurve(sale());
    let bundle = AllowlistBundle::build(selected_sale, &[approved.to_string()]).unwrap();
    state.buy_policy = crate::BuyPolicy::Allowlist(bundle.policy);
    pool.buy_policy = state.buy_policy.clone();
    save_trade_state(&mut transport, &state, &pool);
    let member = bundle.members.into_iter().next().unwrap();
    let membership = TradeMembership {
        version: 1,
        namespace: sale().namespace,
        pool: state.pool_id,
        address: member.address,
        path: member.path,
    };
    (transport, membership)
}

#[tokio::test]
async fn approved_participant_submits_an_exact_output_buy_with_membership() {
    let key = lee::PrivateKey::try_new([1; 32]).unwrap();
    let approved = lee::AccountId::from(&lee::PublicKey::new_from_private_key(&key));
    let (mut transport, membership) = allowlisted_trade_fixture(approved);
    let program = ProgramHandle {
        account_id: sale().curve_program_id,
        image: programs::clock(),
    };
    let hash = HashType([44; 32]);
    transport.deploy(program.account_id, program.image_id());
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let expected_path = membership.path.clone();
    let pool_id = membership.pool;

    let prepared = prepare_trade(
        wallet.client(),
        SaleSelection::BondingCurve(sale()),
        participant,
        CurveTrade::BuyExactOutput { tokens: 400 },
        None,
        1,
        Some(membership),
    )
    .await
    .unwrap();
    assert_eq!(prepared.quote().bound, TradeBound::MaxInput(258));
    assert_eq!(prepared.submit(&wallet, &program).await.unwrap(), hash);

    let Some((LeeTransaction::Public(tx), _)) = transport.get_transaction(hash).await.unwrap()
    else {
        panic!("expected a signed public transaction");
    };
    assert_eq!(tx.check_stateless().unwrap(), [participant]);
    let bytes = tx.message.execution.root.message.as_ref();
    let curve_core::Message::Execute { pool, instruction } = borsh::from_slice(bytes).unwrap()
    else {
        panic!("expected a signed curve trade");
    };
    assert_eq!(pool, pool_id);
    assert!(matches!(
        *instruction,
        curve_core::Message::SwapExactOutput {
            amount_out: 400,
            max_amount_in: 258,
            membership: Some(path),
            ..
        } if path == expected_path
    ));
}

#[tokio::test]
async fn membership_file_version_and_sale_must_match() {
    let participant = lee::AccountId::new([60; 32]);
    let (transport, membership) = allowlisted_trade_fixture(participant);
    let wrong_id = lee::AccountId::new([61; 32]);
    for invalid in [
        TradeMembership {
            version: 2,
            ..membership.clone()
        },
        TradeMembership {
            namespace: wrong_id,
            ..membership.clone()
        },
        TradeMembership {
            pool: wrong_id,
            ..membership
        },
    ] {
        assert!(
            prepare_trade(
                &transport,
                SaleSelection::BondingCurve(sale()),
                participant,
                CurveTrade::BuyExactOutput { tokens: 400 },
                None,
                1,
                Some(invalid),
            )
            .await
            .is_err()
        );
    }
}

#[tokio::test]
async fn membership_address_must_match_the_selected_trader() {
    let participant = lee::AccountId::new([60; 32]);
    let (transport, mut membership) = allowlisted_trade_fixture(participant);
    membership.address = lee::AccountId::new([61; 32]);
    let result = prepare_trade(
        &transport,
        SaleSelection::BondingCurve(sale()),
        participant,
        CurveTrade::BuyExactOutput { tokens: 400 },
        None,
        1,
        Some(membership),
    )
    .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn only_allowlisted_buys_accept_membership() {
    let participant = lee::AccountId::new([60; 32]);
    let (allowlisted, membership) = allowlisted_trade_fixture(participant);
    let open = trade_fixture();
    for (transport, trade) in [
        (&open, CurveTrade::BuyExactOutput { tokens: 400 }),
        (&allowlisted, CurveTrade::SellExactOutput { collateral: 40 }),
    ] {
        assert!(
            prepare_trade(
                transport,
                SaleSelection::BondingCurve(sale()),
                participant,
                trade,
                None,
                1,
                Some(membership.clone()),
            )
            .await
            .is_err()
        );
    }
}

#[tokio::test]
async fn membership_path_must_match_the_current_root() {
    let participant = lee::AccountId::new([60; 32]);
    let (mut transport, membership) = allowlisted_trade_fixture(participant);
    let (mut state, mut pool) = trade_state();
    state.buy_policy = crate::curve_buy_policy(sale(), Some([19; 32]));
    pool.buy_policy = state.buy_policy.clone();
    save_trade_state(&mut transport, &state, &pool);
    assert!(matches!(
        prepare_trade(
            &transport,
            SaleSelection::BondingCurve(sale()),
            participant,
            CurveTrade::BuyExactOutput { tokens: 400 },
            None,
            1,
            Some(membership),
        )
        .await,
        Err(ClientError::TradeMembershipInvalid)
    ));
}

#[tokio::test]
async fn valid_membership_does_not_give_the_wallet_trader_authority() {
    let key = lee::PrivateKey::try_new([2; 32]).unwrap();
    let approved = lee::AccountId::from(&lee::PublicKey::new_from_private_key(&key));
    let (mut transport, membership) = allowlisted_trade_fixture(approved);
    let program = ProgramHandle {
        account_id: sale().curve_program_id,
        image: programs::clock(),
    };
    transport.deploy(program.account_id, program.image_id());
    let home = tempfile::tempdir().unwrap();
    let (wallet, other_trader) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    assert_ne!(approved, other_trader);

    let prepared = prepare_trade(
        wallet.client(),
        SaleSelection::BondingCurve(sale()),
        approved,
        CurveTrade::BuyExactOutput { tokens: 400 },
        None,
        1,
        Some(membership),
    )
    .await
    .unwrap();
    let result = prepared.submit(&wallet, &program).await;
    assert!(
        matches!(result, Err(ClientError::PublicWritePreparation(_))),
        "{result:?}"
    );
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn a_wallet_cannot_use_the_proof_with_another_public_account_it_controls() {
    let key = lee::PrivateKey::try_new([1; 32]).unwrap();
    let approved = lee::AccountId::from(&lee::PublicKey::new_from_private_key(&key));
    let (transport, membership) = allowlisted_trade_fixture(approved);
    let home = tempfile::tempdir().unwrap();
    let (mut wallet, _) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let (other, _) = wallet.create_new_account_public(None);
    assert_ne!(other, approved);
    assert!(matches!(
        prepare_trade(
            wallet.client(),
            SaleSelection::BondingCurve(sale()),
            other,
            CurveTrade::BuyExactOutput { tokens: 400 },
            None,
            1,
            Some(membership),
        )
        .await,
        Err(ClientError::TradeMembershipTraderMismatch)
    ));
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn the_same_membership_can_be_used_for_a_later_exact_input_buy() {
    let key = lee::PrivateKey::try_new([1; 32]).unwrap();
    let approved = lee::AccountId::from(&lee::PublicKey::new_from_private_key(&key));
    let (mut transport, membership) = allowlisted_trade_fixture(approved);
    let program = ProgramHandle {
        account_id: sale().curve_program_id,
        image: programs::clock(),
    };
    transport.deploy(program.account_id, program.image_id());
    let hashes = [HashType([45; 32]), HashType([46; 32])];
    for hash in hashes {
        transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    }
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    for (trade, hash) in [
        (CurveTrade::BuyExactOutput { tokens: 400 }, hashes[0]),
        (CurveTrade::BuyExactInput { collateral: 256 }, hashes[1]),
    ] {
        let prepared = prepare_trade(
            wallet.client(),
            SaleSelection::BondingCurve(sale()),
            participant,
            trade,
            None,
            1,
            Some(membership.clone()),
        )
        .await
        .unwrap();
        assert_eq!(prepared.submit(&wallet, &program).await.unwrap(), hash);
    }
    assert_eq!(transport.sent_count(), 2);
    let (first, _) = transport.get_transaction(hashes[0]).await.unwrap().unwrap();
    let (second, _) = transport.get_transaction(hashes[1]).await.unwrap().unwrap();
    assert_ne!(first.hash(), second.hash());
    let (_, bytes) = second.public_call().unwrap();
    let curve_core::Message::Execute { instruction, .. } = borsh::from_slice(bytes).unwrap() else {
        panic!("expected a signed curve trade");
    };
    assert!(matches!(
        *instruction,
        curve_core::Message::SwapExactInput {
            amount_in: 256,
            min_amount_out: 396,
            membership: Some(path),
            ..
        } if path == membership.path
    ));
}

#[tokio::test]
async fn exact_input_buy_rounds_the_minimum_receipt_up() {
    let quote = quote_curve_trade(
        &trade_fixture(),
        sale(),
        CurveTrade::BuyExactInput { collateral: 256 },
        Some(TradeLimit::SlippageBps(133)),
        1,
    )
    .await
    .unwrap();

    assert_eq!(quote.amounts.amount_out, 400);
    assert_eq!(quote.bound, TradeBound::MinOutput(395));
}

#[tokio::test]
async fn slippage_limits_accept_zero_and_9999_but_reject_10000() {
    let transport = trade_fixture();
    let trade = CurveTrade::BuyExactInput { collateral: 256 };
    for (bps, floor) in [(0, 400), (9_999, 1)] {
        let quote = quote_curve_trade(
            &transport,
            sale(),
            trade,
            Some(TradeLimit::SlippageBps(bps)),
            1,
        )
        .await
        .unwrap();
        assert_eq!(quote.bound, TradeBound::MinOutput(floor));
    }
    assert!(matches!(
        quote_curve_trade(
            &transport,
            sale(),
            trade,
            Some(TradeLimit::SlippageBps(10_000)),
            1
        )
        .await,
        Err(ClientError::InvalidTradeSlippage)
    ));
}

#[tokio::test]
async fn capped_buys_use_the_canonical_clock_and_apply_the_remaining_allowance() {
    let mut transport = capped_trade_fixture();
    let trade = CurveTrade::BuyExactOutput { tokens: 400 };
    assert!(matches!(
        quote_curve_trade(&transport, sale(), trade, None, 1).await,
        Err(ClientError::ReadClock(_))
    ));

    save_clock(&mut transport, 12);
    for trade in [trade, CurveTrade::BuyExactInput { collateral: 256 }] {
        assert!(matches!(
            quote_curve_trade(&transport, sale(), trade, None, 1).await,
            Err(ClientError::CurveBlockAllocationExceeded)
        ));
    }

    save_clock(&mut transport, 13);
    let quote = quote_curve_trade(&transport, sale(), trade, None, 1)
        .await
        .unwrap();
    assert_eq!(quote.amounts.amount_out, 400);
}

#[tokio::test]
async fn trades_cannot_spend_more_than_the_real_reserve() {
    use pool::SwapError::InsufficientRealOutputReserve;

    let transport = trade_fixture();
    for trade in [
        CurveTrade::BuyExactOutput { tokens: 801 },
        CurveTrade::BuyExactInput { collateral: 1_000 },
        CurveTrade::SellExactInput { tokens: 800 },
    ] {
        let result = quote_curve_trade(&transport, sale(), trade, None, 1).await;
        assert!(
            matches!(
                (trade, &result),
                (
                    CurveTrade::BuyExactOutput { .. },
                    Err(ClientError::QuoteBuy(InsufficientRealOutputReserve))
                ) | (
                    CurveTrade::BuyExactInput { .. },
                    Err(ClientError::QuoteBuyWithCollateral(
                        InsufficientRealOutputReserve
                    ))
                ) | (
                    CurveTrade::SellExactInput { .. },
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
    let trade = CurveTrade::SellExactInput { tokens: 100 };
    assert!(matches!(
        quote_curve_trade(&transport, sale(), trade, None, 1).await,
        Err(ClientError::InputTokenRestricted)
    ));
}

#[tokio::test]
async fn a_paused_frozen_or_ended_sale_cannot_be_quoted() {
    let trade = CurveTrade::BuyExactOutput { tokens: 400 };
    let mut transport = trade_fixture();
    let (mut state, mut pool) = trade_state();
    state.pause_policy = crate::PausePolicy::AuthorityControlled;
    pool.trade_control = crate::TradeControl::Paused;
    save_trade_state(&mut transport, &state, &pool);
    assert!(matches!(
        quote_curve_trade(&transport, sale(), trade, None, 1).await,
        Err(ClientError::PoolPaused)
    ));

    let mut transport = trade_fixture();
    let (_, mut config) = pool_snapshot();
    config.emergency.is_frozen = true;
    save_namespace_config(&mut transport, &config);
    assert!(matches!(
        quote_curve_trade(&transport, sale(), trade, None, 1).await,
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
        quote_curve_trade(&transport, sale(), trade, None, 100).await,
        Err(ClientError::QuoteBuy(pool::SwapError::Closed))
    ));
}

#[tokio::test]
async fn quote_rejects_a_pool_owned_by_a_different_factory() {
    let mut transport = trade_fixture();
    let (state, mut pool) = trade_state();
    pool.owner = lee::AccountId::new([99; 32]);
    save_trade_state(&mut transport, &state, &pool);
    let trade = CurveTrade::BuyExactOutput { tokens: 400 };
    assert!(matches!(
        quote_curve_trade(&transport, sale(), trade, None, 1).await,
        Err(ClientError::FactorySaleMismatch)
    ));
}

#[tokio::test]
async fn exact_output_sell_quotes_net_collateral_and_a_token_cap() {
    let transport = capped_trade_fixture();
    let trade = CurveTrade::SellExactOutput { collateral: 40 };
    let quote = quote_curve_trade(&transport, sale(), trade, None, 1)
        .await
        .unwrap();

    assert_eq!(quote.limit, TradeLimit::SlippageBps(100));
    assert_eq!(quote.bound, TradeBound::MaxInput(93));
    assert_eq!(quote.amounts.amount_in, 93);
    assert_eq!(quote.amounts.raw_amount_out, 44);
    assert_eq!(quote.amounts.amount_out, 40);
    assert_eq!(quote.amounts.protocol_fee, 1);
    assert_eq!(quote.amounts.retained_fee, 3);
    assert!(matches!(
        quote_curve_trade(&transport, sale(), trade, Some(TradeLimit::Absolute(92)), 1).await,
        Err(ClientError::QuoteSellExactOutput(
            pool::SwapError::SlippageExceeded
        ))
    ));
}

#[tokio::test]
async fn exact_input_sell_limits_the_net_receipt_after_both_fees() {
    let quote = quote_curve_trade(
        &trade_fixture(),
        sale(),
        CurveTrade::SellExactInput { tokens: 100 },
        None,
        1,
    )
    .await
    .unwrap();

    assert_eq!(quote.amounts.raw_amount_out, 47);
    assert_eq!(quote.amounts.protocol_fee, 1);
    assert_eq!(quote.amounts.retained_fee, 3);
    assert_eq!(quote.amounts.amount_out, 43);
    assert_eq!(quote.bound, TradeBound::MinOutput(43));
}

#[tokio::test]
async fn a_fee_change_can_make_an_explicit_buy_cap_stale() {
    let mut transport = trade_fixture();
    let trade = CurveTrade::BuyExactOutput { tokens: 400 };
    let cap = Some(TradeLimit::Absolute(256));
    let quote = quote_curve_trade(&transport, sale(), trade, cap, 1)
        .await
        .unwrap();
    assert_eq!(quote.bound, TradeBound::MaxInput(256));

    save_namespace_config(&mut transport, &config_with_fee(300));
    assert!(matches!(
        quote_curve_trade(&transport, sale(), trade, cap, 1).await,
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
    let program = ProgramHandle {
        account_id: sale.curve_program_id,
        image: programs::clock(),
    };
    let hash = HashType([43; 32]);
    transport.deploy(program.account_id, program.image_id());
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let prepared = prepare_curve_trade(
        wallet.client(),
        sale,
        participant,
        CurveTrade::SellExactOutput { collateral: 40 },
        Some(TradeLimit::Absolute(100)),
        1,
    )
    .await
    .unwrap();
    assert_eq!(prepared.quote().bound, TradeBound::MaxInput(100));
    assert_eq!(prepared.submit(&wallet, &program).await.unwrap(), hash);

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
    let sale = sale();
    let mut transport = trade_fixture();
    let program = ProgramHandle {
        account_id: sale.curve_program_id,
        image: programs::clock(),
    };
    let hash = HashType([42; 32]);
    transport.deploy(program.account_id, program.image_id());
    transport.acknowledge(
        hash,
        Some(TransactionReceipt {
            success: false,
            ..TransactionReceipt::EXEMPT
        }),
    );
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let prepared = prepare_curve_trade(
        wallet.client(),
        sale,
        participant,
        CurveTrade::BuyExactOutput { tokens: 400 },
        None,
        1,
    )
    .await
    .unwrap();
    assert_eq!(prepared.quote().bound, TradeBound::MaxInput(258));

    transport.save_live(
        namespace_config_actor(),
        borsh::to_vec(&config_with_fee(1_000)).unwrap(),
    );

    assert!(matches!(
        prepared.submit(&wallet, &program).await,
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
            max_amount_in: 258,
            ..
        }
    ));
}
