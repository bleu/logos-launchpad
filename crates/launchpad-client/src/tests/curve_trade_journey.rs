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

mod allowlist;
mod preparation;
mod quotes;

fn trade_client<C: WalletSequencerClient>(transport: &C) -> TradeClient<'_, C> {
    TradeClient::new(transport, &[DEPLOYMENT]).with_time(|| Ok(1))
}

fn pool_address() -> AccountId {
    factory_pool_addresses(sale()).pool
}

fn trade_state() -> (factory_core::FactoryState, curve_core::PoolAccount) {
    let mut state = valid_factory_state(sale());
    state.virtual_collateral_reserve = 1_000;
    state.creator_fee_bps = 500;
    state.creator_fee_recipient = lee::AccountId::new([17; 32]);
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
