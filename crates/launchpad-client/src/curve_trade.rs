use common::HashType;
use lee::AccountId;
use wallet::WalletSequencerClient;

use crate::{
    BuyPolicy, ExactInputTradeTerms, ExactOutputTradeTerms, FactorySale, ProgramHandle,
    PublicInvocation, PublicWriteWallet, Result, SaleSelection, Trade as CurveTrade, TradeBound,
    TradeLimit,
    allowlist::TradeMembership,
    build_buy_invocation, build_buy_with_collateral_invocation, build_sell_invocation,
    curve::{build_sell_exact_output_invocation, read_curve_config, read_factory_pool},
    quote_buy, quote_buy_with_collateral, quote_sell,
    quotes::quote_sell_exact_output,
    submit_public_invocation,
    trade::{check_trade_membership, resolve_bound, trade_limit},
    wallet_ops::read_clock_block_id,
};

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
    let limit = trade_limit(limit)?;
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
    let bound = resolve_bound(trade, amounts.amount_in, amounts.amount_out, limit)?;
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

    pub(super) fn into_parts(self) -> (CurveTradeQuote, PublicInvocation<curve_core::Message>) {
        (self.quote, self.invocation)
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

/// Prepares an open buy or permitted sell. Use [`crate::prepare_trade`] for allowlisted buys.
pub async fn prepare_curve_trade(
    client: &impl WalletSequencerClient,
    sale: FactorySale,
    participant: AccountId,
    trade: CurveTrade,
    limit: Option<TradeLimit>,
    now: u64,
) -> Result<PreparedCurveTrade> {
    prepare_curve_trade_with_membership(client, sale, participant, trade, limit, now, None).await
}

pub(super) async fn prepare_curve_trade_with_membership(
    client: &impl WalletSequencerClient,
    sale: FactorySale,
    participant: AccountId,
    trade: CurveTrade,
    limit: Option<TradeLimit>,
    now: u64,
    membership: Option<TradeMembership>,
) -> Result<PreparedCurveTrade> {
    let (quote, buy_policy) = observe_trade(client, sale, trade, limit, now).await?;
    let path = check_trade_membership(
        trade,
        &buy_policy,
        SaleSelection::BondingCurve(sale),
        participant,
        membership,
    )?;
    let bound = quote.bound.amount();
    let invocation = match trade {
        CurveTrade::BuyExactOutput { tokens } => build_buy_invocation(
            sale,
            participant,
            ExactOutputTradeTerms {
                amount_out: tokens,
                max_amount_in: bound,
            },
            path,
            now,
        ),
        CurveTrade::BuyExactInput { collateral } => build_buy_with_collateral_invocation(
            sale,
            participant,
            ExactInputTradeTerms {
                amount_in: collateral,
                min_amount_out: bound,
            },
            path,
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
