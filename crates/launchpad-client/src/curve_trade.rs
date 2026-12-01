use common::HashType;
use integer_math::{Rounding, mul_div};
use lee::AccountId;
use wallet::WalletSequencerClient;

use crate::{
    BuyPolicy, ClientError, ExactInputTradeTerms, ExactOutputTradeTerms, FactorySale,
    ProgramHandle, PublicInvocation, PublicWriteWallet, Result, build_buy_invocation,
    build_buy_with_collateral_invocation, build_sell_invocation,
    curve::{build_sell_exact_output_invocation, read_curve_config, read_factory_pool},
    quote_buy, quote_buy_with_collateral, quote_sell,
    quotes::quote_sell_exact_output,
    submit_public_invocation,
    wallet_ops::read_clock_block_id,
};

const BASIS_POINTS: u128 = 10_000;
const DEFAULT_SLIPPAGE_BPS: u16 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveTrade {
    BuyExactOutput { tokens: u128 },
    BuyExactInput { collateral: u128 },
    SellExactInput { tokens: u128 },
    SellExactOutput { collateral: u128 },
}

impl CurveTrade {
    fn is_buy(self) -> bool {
        matches!(
            self,
            Self::BuyExactOutput { .. } | Self::BuyExactInput { .. }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TradeLimit {
    /// Maximum input for an exact-output trade, minimum receipt for an exact-input trade.
    Absolute(u128),
    SlippageBps(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TradeBound {
    MaxInput(u128),
    MinOutput(u128),
}

#[derive(Debug)]
pub struct CurveTradeQuote {
    pub trade: CurveTrade,
    pub amounts: pool::SwapOutcome,
    pub limit: TradeLimit,
    pub bound: TradeBound,
}

/// Reads current sale state. The quote does not reserve inventory or block allocation.
/// `None` uses 100 basis points of slippage. `now` is a Unix second, not inclusion time.
pub async fn quote_curve_trade(
    client: &impl WalletSequencerClient,
    sale: FactorySale,
    trade: CurveTrade,
    limit: Option<TradeLimit>,
    now: u64,
) -> Result<CurveTradeQuote> {
    let (quote, _) = observe_trade(client, sale, trade, limit, now).await?;
    Ok(quote)
}

async fn observe_trade(
    client: &impl WalletSequencerClient,
    sale: FactorySale,
    trade: CurveTrade,
    limit: Option<TradeLimit>,
    now: u64,
) -> Result<(CurveTradeQuote, BuyPolicy)> {
    let limit = limit.unwrap_or(TradeLimit::SlippageBps(DEFAULT_SLIPPAGE_BPS));
    if matches!(limit, TradeLimit::SlippageBps(bps) if u128::from(bps) >= BASIS_POINTS) {
        return Err(ClientError::InvalidTradeSlippage);
    }
    let pool = read_factory_pool(client, sale).await?;
    let config = read_curve_config(sale.namespace, client, sale.curve_program_id).await?;
    let observed_block = if trade.is_buy() && pool.block_allocation.limit.is_some() {
        Some(read_clock_block_id(client).await?)
    } else {
        None
    };
    let amounts = match trade {
        CurveTrade::BuyExactOutput { tokens } => {
            quote_buy(&pool, &config, tokens, now, observed_block)?
        }
        CurveTrade::BuyExactInput { collateral } => {
            quote_buy_with_collateral(&pool, &config, collateral, now, observed_block)?
        }
        CurveTrade::SellExactInput { tokens } => quote_sell(&pool, &config, tokens, now)?,
        CurveTrade::SellExactOutput { collateral } => {
            quote_sell_exact_output(&pool, &config, collateral, now)?
        }
    };
    let bound = resolve_bound(trade, &amounts, limit)?;
    Ok((
        CurveTradeQuote {
            trade,
            amounts,
            limit,
            bound,
        },
        pool.buy_policy,
    ))
}

/// Holds the quote and the exact invocation it describes.
#[derive(Debug)]
pub struct PreparedCurveTrade {
    quote: CurveTradeQuote,
    invocation: PublicInvocation<curve_core::Message>,
}

impl PreparedCurveTrade {
    pub fn quote(&self) -> &CurveTradeQuote {
        &self.quote
    }

    /// Submits the reviewed limit without replacing it with a new quote.
    pub async fn submit(
        self,
        wallet: &PublicWriteWallet<impl WalletSequencerClient>,
        program: &ProgramHandle,
    ) -> Result<HashType> {
        submit_public_invocation(wallet, program, self.invocation).await
    }
}

/// Prepares an open buy or permitted sell. Use the buy builders for a membership proof.
pub async fn prepare_curve_trade(
    client: &impl WalletSequencerClient,
    sale: FactorySale,
    participant: AccountId,
    trade: CurveTrade,
    limit: Option<TradeLimit>,
    now: u64,
) -> Result<PreparedCurveTrade> {
    let (quote, buy_policy) = observe_trade(client, sale, trade, limit, now).await?;
    if trade.is_buy() && matches!(buy_policy, BuyPolicy::Allowlist(_)) {
        return Err(ClientError::TradeMembershipRequired);
    }
    let bound = match quote.bound {
        TradeBound::MaxInput(amount) | TradeBound::MinOutput(amount) => amount,
    };
    let invocation = match trade {
        CurveTrade::BuyExactOutput { tokens } => build_buy_invocation(
            sale,
            participant,
            ExactOutputTradeTerms {
                amount_out: tokens,
                max_amount_in: bound,
            },
            None,
            now,
        ),
        CurveTrade::BuyExactInput { collateral } => build_buy_with_collateral_invocation(
            sale,
            participant,
            ExactInputTradeTerms {
                amount_in: collateral,
                min_amount_out: bound,
            },
            None,
            now,
        ),
        CurveTrade::SellExactInput { tokens } => build_sell_invocation(
            sale,
            participant,
            ExactInputTradeTerms {
                amount_in: tokens,
                min_amount_out: bound,
            },
            now,
        ),
        CurveTrade::SellExactOutput { collateral } => build_sell_exact_output_invocation(
            sale,
            participant,
            ExactOutputTradeTerms {
                amount_out: collateral,
                max_amount_in: bound,
            },
            now,
        ),
    };
    Ok(PreparedCurveTrade { quote, invocation })
}

fn resolve_bound(
    trade: CurveTrade,
    amounts: &pool::SwapOutcome,
    limit: TradeLimit,
) -> Result<TradeBound> {
    let exact_output = matches!(
        trade,
        CurveTrade::BuyExactOutput { .. } | CurveTrade::SellExactOutput { .. }
    );
    let amount = match limit {
        TradeLimit::Absolute(amount) => amount,
        TradeLimit::SlippageBps(bps) => {
            let bps = u128::from(bps);
            let (quoted, multiplier, rounding) = if exact_output {
                (amounts.amount_in, BASIS_POINTS + bps, Rounding::Floor)
            } else {
                (amounts.amount_out, BASIS_POINTS - bps, Rounding::Ceil)
            };
            mul_div(quoted, multiplier, BASIS_POINTS, rounding)
                .map_err(|_| ClientError::TradeBoundOverflow)?
        }
    };
    let exceeded = pool::SwapError::SlippageExceeded;
    match trade {
        CurveTrade::BuyExactOutput { .. } if amounts.amount_in > amount => {
            Err(ClientError::QuoteBuy(exceeded))
        }
        CurveTrade::BuyExactInput { .. } if amounts.amount_out < amount => {
            Err(ClientError::QuoteBuyWithCollateral(exceeded))
        }
        CurveTrade::SellExactInput { .. } if amounts.amount_out < amount => {
            Err(ClientError::QuoteSell(exceeded))
        }
        CurveTrade::SellExactOutput { .. } if amounts.amount_in > amount => {
            Err(ClientError::QuoteSellExactOutput(exceeded))
        }
        _ if exact_output => Ok(TradeBound::MaxInput(amount)),
        _ => Ok(TradeBound::MinOutput(amount)),
    }
}
