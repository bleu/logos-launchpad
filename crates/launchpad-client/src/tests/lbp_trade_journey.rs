use common::{HashType, block::TransactionReceipt, transaction::LeeTransaction};
use curve_core::token_custody::{
    holding_address,
    token::{TokenHolding, TokenState},
    token_actor,
};
use lbp_core::Message;
use lee::{
    AccountId, SignedTransaction as _, V03State, authenticate_transaction_at_head,
    signature::{PublicAccountSecret, public_account_id},
};
use lee_core::account::Actor;
use wallet::WalletSequencerClient;

use crate::{
    BuyPolicy, MembershipPath, PoolProgram, SaleSelection, Trade, TradeBound, TradeClient,
    TradeLimit, TradeParticipant, TradeRequest, TrustedDeployment, WriteTransport,
    allowlist::{AllowlistBundle, TradeMembership},
};

use super::{
    fixtures::{lbp_sale, pool_snapshot, valid_lbp_factory_state},
    launchpad_transport::{FixtureTransport, TEST_ZONE, write_wallet},
    lbp_fixture::funded_pool,
};

fn save_holding(
    node: &mut FixtureTransport,
    owner: AccountId,
    definition: AccountId,
    balance: u128,
) {
    node.save(
        token_actor(holding_address(owner, definition)),
        TokenState::Holding(TokenHolding {
            definition_id: definition,
            balance,
        })
        .encode(),
    );
}

#[tokio::test]
async fn fixed_price_quotes_require_backing_for_both_fee_balances() {
    let sale = lbp_sale();
    let mut launch = valid_lbp_factory_state(false);
    launch.creator_fee_bps = 500;
    launch.creator_fee_recipient = AccountId::new([17; 32]);
    let factory = Actor::new(
        crate::lbp::lbp_addresses(sale).factory,
        sale.factory_program_id,
    );
    let mut pool = funded_pool(factory, &launch);
    pool.accrued_fees = 2;
    pool.accrued_creator_fees = 5;
    let mut node = FixtureTransport::default();
    node.save(factory, borsh::to_vec(&launch).unwrap());
    node.save(
        Actor::new(launch.pool_id, sale.lbp_program_id),
        borsh::to_vec(&pool).unwrap(),
    );
    node.save(
        Actor::new(
            curve_core::compute_config_pda(sale.namespace, sale.namespace_program_id),
            sale.namespace_program_id,
        ),
        borsh::to_vec(&pool_snapshot().1).unwrap(),
    );
    save_holding(
        &mut node,
        launch.pool_id,
        launch.token_definition_id,
        pool.remaining_inventory,
    );
    let deployments = [TrustedDeployment {
        factory: sale.factory_program_id,
        engine: PoolProgram::Lbp {
            program: sale.lbp_program_id,
            namespace_program: sale.namespace_program_id,
        },
        image_id: None,
    }];
    let trade = Trade::BuyExactInput { collateral: 100 };
    save_holding(
        &mut node,
        launch.pool_id,
        launch.collateral_definition_id,
        6,
    );
    let client = TradeClient::new(&node, &deployments).with_time(|| Ok(20));
    assert!(matches!(
        client.quote(launch.pool_id, trade).await,
        Err(crate::ClientError::QuoteLbpTrade(
            lbp_core::Error::Underfunded
        ))
    ));
    save_holding(
        &mut node,
        launch.pool_id,
        launch.collateral_definition_id,
        7,
    );
    let client = TradeClient::new(&node, &deployments).with_time(|| Ok(20));
    let quote = client.quote(launch.pool_id, trade).await.unwrap();
    assert_eq!(
        (
            quote.amounts.creator_fee_bps,
            quote.amounts.creator_fee,
            quote.amounts.amount_out
        ),
        (500, 5, 38)
    );
}

async fn submit_lbp_buy(weighted: bool, trade: Trade, limit: u128) -> (Message, MembershipPath) {
    let sale = lbp_sale();
    let selection = if weighted {
        SaleSelection::Weighted(sale)
    } else {
        SaleSelection::FixedPrice(sale)
    };
    let approved = public_account_id(&PublicAccountSecret::new([1; 32]));
    let bundle = AllowlistBundle::build(selection, &[approved.to_string()]).unwrap();
    let mut launch = valid_lbp_factory_state(weighted);
    launch.buy_policy = BuyPolicy::Allowlist(bundle.policy);
    let factory = Actor::new(
        factory_core::compute_factory_pda(
            sale.namespace,
            sale.factory_program_id,
            sale.launch_salt,
        ),
        sale.factory_program_id,
    );
    let pool = funded_pool(factory, &launch);
    let mut node = FixtureTransport::default();
    node.save(factory, borsh::to_vec(&launch).unwrap());
    node.save(
        Actor::new(launch.pool_id, sale.lbp_program_id),
        borsh::to_vec(&pool).unwrap(),
    );
    node.save(
        Actor::new(
            curve_core::compute_config_pda(sale.namespace, sale.namespace_program_id),
            sale.namespace_program_id,
        ),
        borsh::to_vec(&pool_snapshot().1).unwrap(),
    );
    if weighted {
        node.save(
            clock_core::clock_actor(),
            borsh::to_vec(&clock_core::ClockAccountData {
                block_id: 12,
                timestamp: 20_000,
            })
            .unwrap(),
        );
    }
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
        pool.recorded_collateral,
    );
    let image_id = [18; 8];
    let deployments = [TrustedDeployment {
        factory: sale.factory_program_id,
        engine: PoolProgram::Lbp {
            program: sale.lbp_program_id,
            namespace_program: sale.namespace_program_id,
        },
        image_id: Some(image_id),
    }];
    node.deploy(sale.lbp_program_id, image_id);
    let hash = HashType([44; 32]);
    node.acknowledge(hash, Some(TransactionReceipt::EXEMPT));
    let home = tempfile::tempdir().unwrap();
    let (wallet, participant) = write_wallet(home.path(), node.clone(), WriteTransport::new);
    let path = bundle.members.into_iter().next().unwrap().path;
    let client = TradeClient::new(wallet.client(), &deployments);
    let client = if weighted {
        client.with_time(|| panic!("weighted trades use the chain clock"))
    } else {
        client.with_time(|| Ok(20))
    };
    let prepared = client
        .prepare(
            launch.pool_id,
            TradeRequest {
                trade,
                limit: Some(TradeLimit::Absolute(limit)),
            },
            TradeParticipant {
                account: participant,
                membership: Some(TradeMembership {
                    version: 1,
                    namespace: sale.namespace,
                    pool: launch.pool_id,
                    address: approved,
                    path: path.clone(),
                }),
            },
        )
        .await
        .unwrap();
    let quote = prepared.quote();
    assert_eq!(quote.sale, selection);
    assert_eq!(quote.pricing_time, weighted.then_some(20));
    assert_eq!(
        quote.bound,
        match trade {
            Trade::BuyExactOutput { .. } => TradeBound::MaxInput(limit),
            Trade::BuyExactInput { .. } => TradeBound::MinOutput(limit),
            _ => unreachable!(),
        }
    );
    assert_eq!(prepared.submit(&wallet).await.unwrap(), hash);
    let Some((LeeTransaction::Public(tx), _)) = node.get_transaction(hash).await.unwrap() else {
        panic!("expected a signed public transaction");
    };
    assert_eq!(tx.check_stateless().unwrap(), [approved]);
    let head = V03State::new().with_zone(TEST_ZONE);
    authenticate_transaction_at_head(&tx, &head, |_, _| None).unwrap();
    let Message::Execute { pool, instruction } =
        borsh::from_slice(tx.message.execution.root.message.as_ref()).unwrap()
    else {
        panic!("expected a signed LBP trade");
    };
    assert_eq!(pool, launch.pool_id);
    (*instruction, path)
}

#[tokio::test]
async fn fixed_price_exact_output_buy_carries_membership_and_cap() {
    let (instruction, path) =
        submit_lbp_buy(false, Trade::BuyExactOutput { tokens: 100 }, 260).await;
    assert_eq!(
        instruction,
        Message::BuyExactOutput {
            membership: Some(path),
            amount_out: 100,
            max_amount_in: 260,
            now: 20,
        }
    );
}

#[tokio::test]
async fn fixed_price_exact_input_buy_carries_membership_and_floor() {
    let (instruction, path) =
        submit_lbp_buy(false, Trade::BuyExactInput { collateral: 260 }, 100).await;
    assert_eq!(
        instruction,
        Message::BuyExactInput {
            membership: Some(path),
            amount_in: 260,
            min_amount_out: 100,
            now: 20,
        }
    );
}

#[tokio::test]
async fn weighted_exact_output_buy_carries_membership_and_cap() {
    let (instruction, path) =
        submit_lbp_buy(true, Trade::BuyExactOutput { tokens: 100 }, 1_000).await;
    assert_eq!(
        instruction,
        Message::BuyWeightedExactOutput {
            membership: Some(path),
            amount_out: 100,
            max_amount_in: 1_000,
        }
    );
}

#[tokio::test]
async fn weighted_exact_input_buy_carries_membership_and_floor() {
    let (instruction, path) =
        submit_lbp_buy(true, Trade::BuyExactInput { collateral: 260 }, 1).await;
    assert!(
        matches!(instruction, Message::BuyWeightedExactInput {
        membership: Some(actual),
        amount_in: 260,
        min_amount_out: 1,
    } if actual == path),
        "expected weighted buy with the approved proof and reviewed floor"
    );
}
