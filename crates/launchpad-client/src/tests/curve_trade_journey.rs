use common::{HashType, block::TransactionReceipt, transaction::LeeTransaction};
use lee::{
    AccountId, ProgramId, SignedTransaction as _, V03State, authenticate_transaction_at_head,
    signature::{PublicAccountSecret, public_account_id},
};
use lee_core::account::Actor;
use wallet::WalletSequencerClient;

use crate::{
    ClientError, PoolProgram, SaleSelection, Trade, TradeBound, TradeClient, TradeLimit,
    TradeParticipant, TradeRequest, TrustedDeployment, WriteTransport,
    allowlist::{AllowlistBundle, TradeMembership},
    curve::factory_pool_addresses,
};

use super::{
    fixtures::{
        CURVE_PROGRAM_ID, FACTORY_PROGRAM_ID, matching_factory_pool, pool_snapshot, sale,
        valid_factory_state,
    },
    launchpad_transport::{FixtureTransport, TEST_ZONE, write_wallet},
};

const ENGINE_IMAGE_ID: ProgramId = [17; 8];
const DEPLOYMENT: TrustedDeployment = TrustedDeployment {
    factory: FACTORY_PROGRAM_ID,
    engine: PoolProgram::BondingCurve {
        program: CURVE_PROGRAM_ID,
    },
    image_id: Some(ENGINE_IMAGE_ID),
};

fn trade_client<C: WalletSequencerClient>(transport: &C) -> TradeClient<'_, C> {
    TradeClient::new(transport, &[DEPLOYMENT]).with_time(|| Ok(1))
}

fn pool_address() -> AccountId {
    factory_pool_addresses(sale()).pool
}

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
    let result = trade_client(&transport)
        .quote(pool_address(), Trade::BuyExactOutput { tokens: 400 })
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
    assert_eq!(quote.bound, TradeBound::MaxInput(258));
    assert_eq!(quote.amounts.amount_in, 256);
    assert_eq!(quote.amounts.amount_out, 400);
    assert_eq!(quote.amounts.protocol_fee, 6);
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
    let trade = Trade::BuyExactOutput { tokens: 400 };
    assert_eq!(
        trade_client(&transport)
            .quote(pool_address(), trade)
            .await
            .unwrap()
            .bound,
        TradeBound::MaxInput(258)
    );
    let participant = AccountId::new([99; 32]);
    let result = trade_client(&transport)
        .prepare(pool_address(), trade, participant)
        .await;
    assert!(
        matches!(result, Err(ClientError::TradeMembershipRequired)),
        "{result:?}"
    );
}

fn allowlisted_trade_fixture(approved: AccountId) -> (FixtureTransport, TradeMembership) {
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
    let approved = public_account_id(&PublicAccountSecret::new([1; 32]));
    let (mut transport, membership) = allowlisted_trade_fixture(approved);
    let hash = HashType([44; 32]);
    transport.deploy(CURVE_PROGRAM_ID, ENGINE_IMAGE_ID);
    transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let expected_path = membership.path.clone();
    let pool_id = membership.pool;

    let prepared = trade_client(wallet.client())
        .prepare(
            pool_address(),
            Trade::BuyExactOutput { tokens: 400 },
            TradeParticipant {
                account: participant,
                membership: Some(membership),
            },
        )
        .await
        .unwrap();
    assert_eq!(prepared.quote().bound, TradeBound::MaxInput(258));
    assert_eq!(prepared.submit(&wallet).await.unwrap(), hash);

    let Some((LeeTransaction::Public(tx), _)) = transport.get_transaction(hash).await.unwrap()
    else {
        panic!("expected a signed public transaction");
    };
    assert_eq!(tx.check_stateless().unwrap(), [participant]);
    let head = V03State::new().with_zone(TEST_ZONE);
    authenticate_transaction_at_head(&tx, &head, |_, _| None).unwrap();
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
    let participant = AccountId::new([60; 32]);
    let (transport, membership) = allowlisted_trade_fixture(participant);
    let wrong_id = AccountId::new([61; 32]);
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
        let version = invalid.version;
        let result = trade_client(&transport)
            .prepare(
                pool_address(),
                Trade::BuyExactOutput { tokens: 400 },
                TradeParticipant {
                    account: participant,
                    membership: Some(invalid),
                },
            )
            .await;
        assert!(matches!(
            (version, result),
            (2, Err(ClientError::TradeMembershipVersion))
                | (1, Err(ClientError::TradeMembershipSaleMismatch))
        ));
    }
}

#[tokio::test]
async fn membership_address_must_match_the_selected_trader() {
    let participant = AccountId::new([60; 32]);
    let (transport, mut membership) = allowlisted_trade_fixture(participant);
    membership.address = AccountId::new([61; 32]);
    let result = trade_client(&transport)
        .prepare(
            pool_address(),
            Trade::BuyExactOutput { tokens: 400 },
            TradeParticipant {
                account: participant,
                membership: Some(membership),
            },
        )
        .await;
    assert!(matches!(
        result,
        Err(ClientError::TradeMembershipTraderMismatch)
    ));
}

#[tokio::test]
async fn only_allowlisted_buys_accept_membership() {
    let participant = AccountId::new([60; 32]);
    let (allowlisted, membership) = allowlisted_trade_fixture(participant);
    let open = trade_fixture();
    for (transport, trade) in [
        (&open, Trade::BuyExactOutput { tokens: 400 }),
        (&allowlisted, Trade::SellExactOutput { collateral: 40 }),
    ] {
        assert!(matches!(
            trade_client(transport)
                .prepare(
                    pool_address(),
                    trade,
                    TradeParticipant {
                        account: participant,
                        membership: Some(membership.clone()),
                    },
                )
                .await,
            Err(ClientError::TradeMembershipUnexpected)
        ));
    }
}

#[tokio::test]
async fn membership_path_must_match_the_current_root() {
    let participant = AccountId::new([60; 32]);
    let (mut transport, membership) = allowlisted_trade_fixture(participant);
    let (mut state, mut pool) = trade_state();
    state.buy_policy = crate::curve_buy_policy(sale(), Some([19; 32]));
    pool.buy_policy = state.buy_policy.clone();
    save_trade_state(&mut transport, &state, &pool);
    assert!(matches!(
        trade_client(&transport)
            .prepare(
                pool_address(),
                Trade::BuyExactOutput { tokens: 400 },
                TradeParticipant {
                    account: participant,
                    membership: Some(membership)
                }
            )
            .await,
        Err(ClientError::TradeMembershipInvalid)
    ));
}

#[tokio::test]
async fn valid_membership_does_not_give_the_wallet_trader_authority() {
    let approved = public_account_id(&PublicAccountSecret::new([2; 32]));
    let (mut transport, membership) = allowlisted_trade_fixture(approved);
    transport.deploy(CURVE_PROGRAM_ID, ENGINE_IMAGE_ID);
    let home = tempfile::tempdir().unwrap();
    let (wallet, other_trader) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    assert_ne!(approved, other_trader);

    let prepared = trade_client(wallet.client())
        .prepare(
            pool_address(),
            Trade::BuyExactOutput { tokens: 400 },
            TradeParticipant {
                account: approved,
                membership: Some(membership),
            },
        )
        .await
        .unwrap();
    let result = prepared.submit(&wallet).await;
    assert!(
        matches!(result, Err(ClientError::PublicWritePreparation(_))),
        "{result:?}"
    );
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn a_wallet_cannot_use_the_proof_with_another_public_account_it_controls() {
    let approved = public_account_id(&PublicAccountSecret::new([1; 32]));
    let (transport, membership) = allowlisted_trade_fixture(approved);
    let home = tempfile::tempdir().unwrap();
    let (mut wallet, _) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    let (other, _) = wallet.create_new_account_public(None);
    assert_ne!(other, approved);
    assert!(matches!(
        trade_client(wallet.client())
            .prepare(
                pool_address(),
                Trade::BuyExactOutput { tokens: 400 },
                TradeParticipant {
                    account: other,
                    membership: Some(membership)
                }
            )
            .await,
        Err(ClientError::TradeMembershipTraderMismatch)
    ));
    assert_eq!(transport.sent_count(), 0);
}

#[tokio::test]
async fn the_same_membership_can_be_used_for_a_later_exact_input_buy() {
    let approved = public_account_id(&PublicAccountSecret::new([1; 32]));
    let (mut transport, membership) = allowlisted_trade_fixture(approved);
    transport.deploy(CURVE_PROGRAM_ID, ENGINE_IMAGE_ID);
    let hashes = [HashType([45; 32]), HashType([46; 32])];
    for hash in hashes {
        transport.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    }
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), transport.clone(), WriteTransport::new);
    for (trade, hash) in [
        (Trade::BuyExactOutput { tokens: 400 }, hashes[0]),
        (Trade::BuyExactInput { collateral: 256 }, hashes[1]),
    ] {
        let prepared = trade_client(wallet.client())
            .prepare(
                pool_address(),
                trade,
                TradeParticipant {
                    account: participant,
                    membership: Some(membership.clone()),
                },
            )
            .await
            .unwrap();
        assert_eq!(prepared.submit(&wallet).await.unwrap(), hash);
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
    let quote = trade_client(&trade_fixture())
        .quote(
            pool_address(),
            TradeRequest {
                trade: Trade::BuyExactInput { collateral: 256 },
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
    let trade = Trade::BuyExactInput { collateral: 256 };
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
    for trade in [trade, Trade::BuyExactInput { collateral: 256 }] {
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
    let (mut state, mut pool) = trade_state();
    state.pause_policy = crate::PausePolicy::AuthorityControlled;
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
    assert_eq!(quote.amounts.retained_fee, 3);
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
    assert_eq!(quote.amounts.retained_fee, 3);
    assert_eq!(quote.amounts.amount_out, 43);
    assert_eq!(quote.bound, TradeBound::MinOutput(43));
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
                trade: Trade::BuyExactInput { collateral: 256 },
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
        limit: Some(TradeLimit::Absolute(256)),
    };
    let quote = client.quote(pool_address(), request).await.unwrap();
    assert_eq!(quote.bound, TradeBound::MaxInput(256));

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
    assert_eq!(quote.amounts.amount_in, 256);
    assert_eq!(approved_cap, 258);

    transport.save_live(
        namespace_config_actor(),
        borsh::to_vec(&config_with_fee(300)).unwrap(),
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
    assert_eq!(prepared.quote().amounts.amount_in, 258);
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
