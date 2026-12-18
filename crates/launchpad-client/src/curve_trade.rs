use lee::AccountId;
use wallet::WalletSequencerClient;

use crate::{
    ExactInputTradeTerms, ExactOutputTradeTerms, FactorySale, PublicInvocation, Result, Trade,
    TradeBound, TradeLimit, build_buy_invocation, build_buy_with_collateral_invocation,
    build_sell_invocation,
    curve::{build_sell_exact_output_invocation, read_curve_config},
    quote_buy, quote_buy_with_collateral, quote_sell,
    quotes::quote_sell_exact_output,
    trade::{resolve_bound, trade_limit},
    wallet_ops::read_clock_block_id,
};

#[derive(Debug)]
pub(super) struct CurveTradeQuote {
    pub trade: Trade,
    pub amounts: pool::SwapOutcome,
    pub same_total_tokens: Option<u128>,
    pub creator_fee_bps: u16,
    pub limit: TradeLimit,
    pub bound: TradeBound,
}

pub(super) async fn observe_curve_trade(
    client: &impl WalletSequencerClient,
    sale: FactorySale,
    pool: &curve_core::PoolAccount,
    trade: Trade,
    limit: Option<TradeLimit>,
    now: u64,
) -> Result<CurveTradeQuote> {
    let limit = trade_limit(limit)?;
    let config = read_curve_config(sale.namespace, client, sale.curve_program_id).await?;
    let observed_block = if trade.is_buy() && pool.block_allocation.limit.is_some() {
        Some(read_clock_block_id(client).await?)
    } else {
        None
    };
    let amounts = match trade {
        Trade::BuyExactOutput { tokens } => quote_buy(pool, &config, tokens, now, observed_block)?,
        Trade::BuyExactInput { collateral } => {
            quote_buy_with_collateral(pool, &config, collateral, now, observed_block)?
        }
        Trade::SellExactInput { tokens } => quote_sell(pool, &config, tokens, now)?,
        Trade::SellExactOutput { collateral } => {
            quote_sell_exact_output(pool, &config, collateral, now)?
        }
    };
    let bound = resolve_bound(trade, amounts.amount_in, amounts.amount_out, limit)?;
    let remaining = pool.pool.real_reserve0;
    let same_total_tokens =
        (matches!(trade, Trade::BuyExactOutput { tokens } if tokens < remaining)
            && quote_buy(pool, &config, remaining, now, observed_block)
                .is_ok_and(|all| all.amount_in == amounts.amount_in))
        .then_some(remaining);
    let creator_fee_bps = curve_core::CreatorFeeRate::new(pool.pool.creator_fee_bps)
        .map_err(|_| crate::ClientError::FactorySaleMismatch)?
        .effective_bps(config.protocol_fee_bps);
    Ok(CurveTradeQuote {
        creator_fee_bps,
        trade,
        amounts,
        same_total_tokens,
        limit,
        bound,
    })
}

pub(super) fn build_curve_trade(
    sale: FactorySale,
    participant: AccountId,
    trade: Trade,
    bound: TradeBound,
    path: Option<crate::MembershipPath>,
    now: u64,
) -> PublicInvocation<curve_core::Message> {
    let bound = bound.amount();
    match trade {
        Trade::BuyExactOutput { tokens } => build_buy_invocation(
            sale,
            participant,
            ExactOutputTradeTerms {
                amount_out: tokens,
                max_amount_in: bound,
            },
            path,
            now,
        ),
        Trade::BuyExactInput { collateral } => build_buy_with_collateral_invocation(
            sale,
            participant,
            ExactInputTradeTerms {
                amount_in: collateral,
                min_amount_out: bound,
            },
            path,
            now,
        ),
        Trade::SellExactInput { tokens } => build_sell_invocation(
            sale,
            participant,
            ExactInputTradeTerms {
                amount_in: tokens,
                min_amount_out: bound,
            },
            now,
        ),
        Trade::SellExactOutput { collateral } => build_sell_exact_output_invocation(
            sale,
            participant,
            ExactOutputTradeTerms {
                amount_out: collateral,
                max_amount_in: bound,
            },
            now,
        ),
    }
}
