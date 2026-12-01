use curve_core::Config;
use lee::AccountId;
use lee_core::account::Actor;
use lez_compat_core::token::{self, TokenKind, TokenState};
use wallet::WalletSequencerClient;

use crate::lbp::{lbp_addresses, validate_lbp_pool_binding};
use crate::wallet_ops::read_actor_with_client;
use crate::{
    ClientError, LbpQuoteRequest, LbpSale, LbpTradeQuote, Result, TOKEN_PROGRAM_ACCOUNT_ID,
};

/// Quotes use the live namespace rate and freeze state. Weighted pricing time is not inclusion proof.
/// Capped buys need `observed_block` from [`load_clock_block_id`](crate::load_clock_block_id). The allowance check holds only
/// for inclusion in the next block and does not reserve allocation.
pub fn quote_lbp_trade(
    sale: LbpSale,
    pool_account: &lbp_core::PoolAccount,
    config: &Config,
    request: LbpQuoteRequest,
    pricing_time: u64,
    observed_block: Option<u64>,
) -> Result<LbpTradeQuote> {
    if config.namespace != sale.namespace {
        return Err(ClientError::PoolSelectionMismatch);
    }
    validate_lbp_pool_binding(sale, pool_account)?;
    if config.emergency.is_frozen {
        return Err(ClientError::NamespaceFrozen);
    }
    let quote = lbp_core::quote_trade(pool_account, request, config.protocol_fee_bps, pricing_time)
        .map_err(ClientError::QuoteLbpTrade)?;
    let mut allocation = pool_account.block_allocation;
    if !request.is_sell() && allocation.limit.is_some() {
        let block = observed_block.ok_or(ClientError::BlockIdRequired)?;
        allocation
            .record(block, quote.amount_out)
            .map_err(|error| ClientError::QuoteLbpTrade(error.into()))?;
    }
    Ok(quote)
}

pub(super) async fn check_lbp_backing(
    client: &impl WalletSequencerClient,
    sale: LbpSale,
    pool: &lbp_core::PoolAccount,
    quote: &LbpTradeQuote,
    sell: bool,
) -> Result<()> {
    let owner = lbp_addresses(sale).pool;
    let collateral = read_pool_holding(client, owner, pool.collateral_definition_id).await?;
    let tokens = read_pool_holding(client, owner, pool.token_definition_id).await?;
    let arithmetic = ClientError::QuoteLbpTrade(lbp_core::Error::Arithmetic);
    let liabilities = pool
        .recorded_collateral
        .checked_add(pool.accrued_fees)
        .ok_or(arithmetic)?;
    let required_tokens = if sell || matches!(pool.mode, lbp_core::PoolMode::Weighted { .. }) {
        pool.remaining_inventory
    } else {
        quote.amount_out
    };
    if collateral < liabilities || tokens < required_tokens {
        return Err(ClientError::QuoteLbpTrade(lbp_core::Error::Underfunded));
    }
    let input_vault = if sell { tokens } else { collateral };
    input_vault
        .checked_add(quote.amount_in)
        .ok_or(ClientError::QuoteLbpTrade(lbp_core::Error::Arithmetic))?;
    Ok(())
}

async fn read_pool_holding(
    client: &impl WalletSequencerClient,
    owner: AccountId,
    definition: AccountId,
) -> Result<u128> {
    let holding = token::holding_address(TOKEN_PROGRAM_ACCOUNT_ID, owner, definition);
    let actor = Actor::new(holding, TOKEN_PROGRAM_ACCOUNT_ID);
    let data = read_actor_with_client(client, actor)
        .await
        .map_err(|source| ClientError::ReadTradeHolding { holding, source })?;
    match TokenState::decode(&data) {
        Ok(TokenState::Holding {
            owner: saved_owner,
            definition: saved_definition,
            kind: TokenKind::Fungible,
            balance,
        }) if saved_owner == owner && saved_definition == definition => Ok(balance),
        _ => Err(ClientError::InvalidTradeHolding(holding)),
    }
}

/// Quotes an exact-output purchase against a snapshot of the current pool and fee config.
/// The participant supplies the cap in the purchase message.
pub fn quote_buy(
    pool_account: &curve_core::PoolAccount,
    config: &Config,
    amount_out: u128,
    now: u64,
    observed_block: Option<u64>,
) -> Result<pool::SwapOutcome> {
    if config.emergency.is_frozen {
        return Err(ClientError::NamespaceFrozen);
    }
    if !pool_account.funded {
        return Err(ClientError::PoolFundingPending);
    }
    if pool_account.trade_control.is_paused() {
        return Err(ClientError::PoolPaused);
    }
    if pool_account
        .allowed_input_token
        .is_some_and(|side| side != pool::TokenSide::Token1)
    {
        return Err(ClientError::InputTokenRestricted);
    }
    pool_account
        .pool
        .validate_policy()
        .map_err(|_| ClientError::QuoteBuy(pool::SwapError::InvalidPolicy))?;
    let mut pool = pool_account.pool.clone();
    let quote = pool
        .swap_exact_output(pool::ExactOutputSwap {
            token_in: pool::TokenSide::Token1,
            amount_out,
            max_amount_in: u128::MAX,
            pool_fee_bps: 0,
            protocol_fee_bps: config.protocol_fee_bps,
            now,
        })
        .map_err(ClientError::QuoteBuy)?;
    check_curve_allocation(pool_account, observed_block, quote.amount_out)?;
    Ok(quote)
}

/// Quotes an exact-input sale against a snapshot of the current pool and fee config.
/// The participant supplies the floor in the sale message.
pub fn quote_sell(
    pool_account: &curve_core::PoolAccount,
    config: &Config,
    amount_in: u128,
    now: u64,
) -> Result<pool::SwapOutcome> {
    check_curve_sell(pool_account, config)?;
    pool_account
        .pool
        .validate_policy()
        .map_err(|_| ClientError::QuoteSell(pool::SwapError::InvalidPolicy))?;
    let mut pool = pool_account.pool.clone();
    pool.swap_exact_input(pool::ExactInputSwap {
        token_in: pool::TokenSide::Token0,
        amount_in,
        min_amount_out: 0,
        pool_fee_bps: 0,
        protocol_fee_bps: config.protocol_fee_bps,
        now,
    })
    .map_err(ClientError::QuoteSell)
}

pub(super) fn quote_sell_exact_output(
    pool_account: &curve_core::PoolAccount,
    config: &Config,
    amount_out: u128,
    now: u64,
) -> Result<pool::SwapOutcome> {
    check_curve_sell(pool_account, config)?;
    pool_account
        .pool
        .clone()
        .sell_exact_output(pool::ExactOutputSell {
            amount_out,
            max_amount_in: u128::MAX,
            protocol_fee_bps: config.protocol_fee_bps,
            now,
        })
        .map_err(ClientError::QuoteSellExactOutput)
}

fn check_curve_sell(pool_account: &curve_core::PoolAccount, config: &Config) -> Result<()> {
    if config.emergency.is_frozen {
        return Err(ClientError::NamespaceFrozen);
    }
    if !pool_account.funded {
        return Err(ClientError::PoolFundingPending);
    }
    if pool_account.trade_control.is_paused() {
        return Err(ClientError::PoolPaused);
    }
    if pool_account
        .allowed_input_token
        .is_some_and(|side| side != pool::TokenSide::Token0)
    {
        return Err(ClientError::InputTokenRestricted);
    }
    Ok(())
}

/// Quotes an exact-input purchase spending collateral against a pool snapshot.
pub fn quote_buy_with_collateral(
    pool_account: &curve_core::PoolAccount,
    config: &Config,
    collateral_in: u128,
    now: u64,
    observed_block: Option<u64>,
) -> Result<pool::SwapOutcome> {
    if config.emergency.is_frozen {
        return Err(ClientError::NamespaceFrozen);
    }
    if !pool_account.funded {
        return Err(ClientError::PoolFundingPending);
    }
    if pool_account.trade_control.is_paused() {
        return Err(ClientError::PoolPaused);
    }
    if pool_account
        .allowed_input_token
        .is_some_and(|side| side != pool::TokenSide::Token1)
    {
        return Err(ClientError::InputTokenRestricted);
    }
    pool_account
        .pool
        .validate_policy()
        .map_err(|_| ClientError::QuoteBuyWithCollateral(pool::SwapError::InvalidPolicy))?;
    let mut pool = pool_account.pool.clone();
    let quote = pool
        .swap_exact_input(pool::ExactInputSwap {
            token_in: pool::TokenSide::Token1,
            amount_in: collateral_in,
            min_amount_out: 0,
            pool_fee_bps: 0,
            protocol_fee_bps: config.protocol_fee_bps,
            now,
        })
        .map_err(ClientError::QuoteBuyWithCollateral)?;
    check_curve_allocation(pool_account, observed_block, quote.amount_out)?;
    Ok(quote)
}

fn check_curve_allocation(
    state: &curve_core::PoolAccount,
    observed_block: Option<u64>,
    amount_out: u128,
) -> Result<()> {
    if state.block_allocation.limit.is_some() {
        let block = observed_block.ok_or(ClientError::BlockIdRequired)?;
        if state
            .block_allocation
            .observed_block
            .is_some_and(|previous| block < previous)
        {
            return Err(ClientError::CurveAllocationClockBehind);
        }
        if state
            .block_allocation
            .remaining(block)
            .is_some_and(|remaining| amount_out > remaining)
        {
            return Err(ClientError::CurveBlockAllocationExceeded);
        }
    }
    Ok(())
}
