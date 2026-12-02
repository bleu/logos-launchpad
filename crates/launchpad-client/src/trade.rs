use common::HashType;
use integer_math::{Rounding, mul_div};
use lee::AccountId;
use wallet::WalletSequencerClient;

use crate::{
    BuyPolicy, ClientError, CurveTradeQuote, ExactInputTradeTerms, ExactOutputTradeTerms,
    LbpQuoteRequest, LbpSale, MembershipPath, ProgramHandle, PublicInvocation, PublicWriteWallet,
    Result, SaleSelection,
    allowlist::TradeMembership,
    build_fixed_price_buy_invocation, build_fixed_price_buy_with_collateral_invocation,
    build_fixed_price_sell_exact_output_invocation, build_fixed_price_sell_invocation,
    build_weighted_buy_invocation, build_weighted_buy_with_collateral_invocation,
    build_weighted_sell_exact_output_invocation, build_weighted_sell_invocation,
    curve::read_curve_config,
    curve_trade::prepare_curve_trade_with_membership,
    quote_curve_trade, quote_lbp_trade,
    quotes::check_lbp_backing,
    sale_info::read_lbp_trade_pool,
    submit_public_invocation,
    wallet_ops::{read_clock, read_clock_block_id},
};

const BASIS_POINTS: u128 = 10_000;
const DEFAULT_SLIPPAGE_BPS: u16 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trade {
    BuyExactOutput { tokens: u128 },
    BuyExactInput { collateral: u128 },
    SellExactInput { tokens: u128 },
    SellExactOutput { collateral: u128 },
}

impl Trade {
    pub(super) fn is_buy(self) -> bool {
        matches!(
            self,
            Self::BuyExactOutput { .. } | Self::BuyExactInput { .. }
        )
    }

    fn is_exact_output(self) -> bool {
        matches!(
            self,
            Self::BuyExactOutput { .. } | Self::SellExactOutput { .. }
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

impl TradeBound {
    pub(super) fn amount(self) -> u128 {
        match self {
            Self::MaxInput(amount) | Self::MinOutput(amount) => amount,
        }
    }
}

#[derive(Debug)]
pub struct TradeQuote {
    pub trade: Trade,
    pub amounts: TradeAmounts,
    pub limit: TradeLimit,
    pub bound: TradeBound,
    /// Saved chain second for a weighted quote.
    pub pricing_time: Option<u64>,
}

#[derive(Debug)]
pub struct TradeAmounts {
    pub amount_in: u128,
    pub raw_amount_out: u128,
    pub amount_out: u128,
    pub protocol_fee: u128,
    pub retained_fee: u128,
}

impl From<CurveTradeQuote> for TradeQuote {
    fn from(quote: CurveTradeQuote) -> Self {
        Self {
            trade: quote.trade,
            amounts: TradeAmounts {
                amount_in: quote.amounts.amount_in,
                raw_amount_out: quote.amounts.raw_amount_out,
                amount_out: quote.amounts.amount_out,
                protocol_fee: quote.amounts.protocol_fee,
                retained_fee: quote.amounts.retained_fee,
            },
            limit: quote.limit,
            bound: quote.bound,
            pricing_time: None,
        }
    }
}

/// Reads sale state without reserving price or inventory. `None` uses 100 basis points of slippage.
/// `now` is an advisory Unix second. Weighted quotes ignore it and read the canonical clock.
pub async fn quote_trade(
    client: &impl WalletSequencerClient,
    sale: SaleSelection,
    trade: Trade,
    limit: Option<TradeLimit>,
    now: u64,
) -> Result<TradeQuote> {
    match sale {
        SaleSelection::BondingCurve(sale) => Ok(quote_curve_trade(client, sale, trade, limit, now)
            .await?
            .into()),
        SaleSelection::FixedPrice(sale) => {
            Ok(observe_lbp_trade(client, sale, trade, limit, Some(now))
                .await?
                .0)
        }
        SaleSelection::Weighted(sale) => {
            Ok(observe_lbp_trade(client, sale, trade, limit, None).await?.0)
        }
    }
}

/// Holds the quote and the exact invocation it describes.
#[derive(Debug)]
pub struct PreparedTrade {
    quote: TradeQuote,
    invocation: TradeInvocation,
}

#[derive(Debug)]
enum TradeInvocation {
    Curve(PublicInvocation<curve_core::Message>),
    Lbp(PublicInvocation<lbp_core::Message>),
}

impl PreparedTrade {
    pub fn quote(&self) -> &TradeQuote {
        &self.quote
    }

    /// Submits the reviewed limit without replacing it with a new quote.
    pub async fn submit(
        self,
        wallet: &PublicWriteWallet<impl WalletSequencerClient>,
        program: &ProgramHandle,
    ) -> Result<HashType> {
        match self.invocation {
            TradeInvocation::Curve(call) => submit_public_invocation(wallet, program, call).await,
            TradeInvocation::Lbp(call) => submit_public_invocation(wallet, program, call).await,
        }
    }
}

/// Prepares a public trade with the reviewed limit.
/// Supply `membership` only for an allowlisted buy. It must match the saved sale policy and trader.
/// Weighted trades ignore `now` and do not carry a caller timestamp.
pub async fn prepare_trade(
    client: &impl WalletSequencerClient,
    sale: SaleSelection,
    participant: AccountId,
    trade: Trade,
    limit: Option<TradeLimit>,
    now: u64,
    membership: Option<TradeMembership>,
) -> Result<PreparedTrade> {
    let (lbp, fixed_price_time) = match sale {
        SaleSelection::BondingCurve(sale) => {
            let prepared = prepare_curve_trade_with_membership(
                client,
                sale,
                participant,
                trade,
                limit,
                now,
                membership,
            )
            .await?;
            let (quote, call) = prepared.into_parts();
            return Ok(PreparedTrade {
                quote: quote.into(),
                invocation: TradeInvocation::Curve(call),
            });
        }
        SaleSelection::FixedPrice(sale) => (sale, Some(now)),
        SaleSelection::Weighted(sale) => (sale, None),
    };
    let (quote, buy_policy) =
        observe_lbp_trade(client, lbp, trade, limit, fixed_price_time).await?;
    let path = check_trade_membership(trade, &buy_policy, sale, participant, membership)?;
    let call = build_lbp_trade(lbp, participant, &quote, fixed_price_time, path);
    Ok(PreparedTrade {
        quote,
        invocation: TradeInvocation::Lbp(call),
    })
}

async fn observe_lbp_trade(
    client: &impl WalletSequencerClient,
    sale: LbpSale,
    trade: Trade,
    limit: Option<TradeLimit>,
    fixed_price_time: Option<u64>,
) -> Result<(TradeQuote, BuyPolicy)> {
    let limit = trade_limit(limit)?;
    let pool = read_lbp_trade_pool(client, sale, fixed_price_time.is_none()).await?;
    let config = read_curve_config(sale.namespace, client, sale.namespace_program_id).await?;
    let (now, observed_block, pricing_time) = if let Some(now) = fixed_price_time {
        let block = if trade.is_buy() && pool.block_allocation.limit.is_some() {
            Some(read_clock_block_id(client).await?)
        } else {
            None
        };
        (now, block, None)
    } else {
        let clock = read_clock(client).await?;
        let second = clock.timestamp / 1000;
        (second, Some(clock.block_id), Some(second))
    };
    let request = match trade {
        Trade::BuyExactInput { collateral } => LbpQuoteRequest::BuyExactInput {
            collateral_in: collateral,
            min_tokens_out: 0,
        },
        Trade::BuyExactOutput { tokens } => LbpQuoteRequest::BuyExactOutput {
            tokens_out: tokens,
            max_collateral_in: u128::MAX,
        },
        Trade::SellExactInput { tokens } => LbpQuoteRequest::SellExactInput {
            tokens_in: tokens,
            min_collateral_out: 0,
        },
        Trade::SellExactOutput { collateral } => LbpQuoteRequest::SellExactOutput {
            collateral_out: collateral,
            max_tokens_in: u128::MAX,
        },
    };
    let quote =
        quote_lbp_trade(sale, &pool, &config, request, now, observed_block).map_err(|error| {
            if matches!(error, ClientError::QuoteLbpTrade(lbp_core::Error::Closed))
                && let Some(second) = pricing_time
                && pool
                    .trade_bounds()
                    .is_ok_and(|bounds| !bounds.contains(second))
            {
                return ClientError::WeightedQuoteOutsideWindow { second };
            }
            error
        })?;
    check_lbp_backing(client, sale, &pool, &quote, request.is_sell()).await?;
    let amounts = TradeAmounts {
        amount_in: quote.amount_in,
        raw_amount_out: if request.is_sell() {
            quote.gross_collateral
        } else {
            quote.amount_out
        },
        amount_out: quote.amount_out,
        protocol_fee: quote.protocol_fee,
        retained_fee: quote.retained_fee,
    };
    let bound = resolve_bound(trade, amounts.amount_in, amounts.amount_out, limit)?;
    Ok((
        TradeQuote {
            trade,
            amounts,
            limit,
            bound,
            pricing_time,
        },
        pool.buy_policy,
    ))
}

fn build_lbp_trade(
    sale: LbpSale,
    participant: AccountId,
    quote: &TradeQuote,
    fixed_price_time: Option<u64>,
    membership: Option<MembershipPath>,
) -> PublicInvocation<lbp_core::Message> {
    let bound = quote.bound.amount();
    match quote.trade {
        Trade::BuyExactInput { collateral } => {
            let terms = ExactInputTradeTerms {
                amount_in: collateral,
                min_amount_out: bound,
            };
            match fixed_price_time {
                Some(now) => build_fixed_price_buy_with_collateral_invocation(
                    sale,
                    participant,
                    terms,
                    membership,
                    now,
                ),
                None => build_weighted_buy_with_collateral_invocation(
                    sale,
                    participant,
                    terms,
                    membership,
                ),
            }
        }
        Trade::BuyExactOutput { tokens } => {
            let terms = ExactOutputTradeTerms {
                amount_out: tokens,
                max_amount_in: bound,
            };
            match fixed_price_time {
                Some(now) => {
                    build_fixed_price_buy_invocation(sale, participant, terms, membership, now)
                }
                None => build_weighted_buy_invocation(sale, participant, terms, membership),
            }
        }
        Trade::SellExactInput { tokens } => {
            let terms = ExactInputTradeTerms {
                amount_in: tokens,
                min_amount_out: bound,
            };
            match fixed_price_time {
                Some(now) => build_fixed_price_sell_invocation(sale, participant, terms, now),
                None => build_weighted_sell_invocation(sale, participant, terms),
            }
        }
        Trade::SellExactOutput { collateral } => {
            let terms = ExactOutputTradeTerms {
                amount_out: collateral,
                max_amount_in: bound,
            };
            match fixed_price_time {
                Some(now) => {
                    build_fixed_price_sell_exact_output_invocation(sale, participant, terms, now)
                }
                None => build_weighted_sell_exact_output_invocation(sale, participant, terms),
            }
        }
    }
}

pub(super) fn check_trade_membership(
    trade: Trade,
    buy_policy: &BuyPolicy,
    sale: SaleSelection,
    participant: AccountId,
    membership: Option<TradeMembership>,
) -> Result<Option<MembershipPath>> {
    if !trade.is_buy() || matches!(buy_policy, BuyPolicy::Open) {
        return match membership {
            Some(_) => Err(ClientError::TradeMembershipUnexpected),
            None => Ok(None),
        };
    }
    let membership = membership.ok_or(ClientError::TradeMembershipRequired)?;
    membership
        .verify_for(sale, buy_policy, participant)
        .map(Some)
}

pub(super) fn trade_limit(limit: Option<TradeLimit>) -> Result<TradeLimit> {
    let limit = limit.unwrap_or(TradeLimit::SlippageBps(DEFAULT_SLIPPAGE_BPS));
    if matches!(limit, TradeLimit::SlippageBps(bps) if u128::from(bps) >= BASIS_POINTS) {
        return Err(ClientError::InvalidTradeSlippage);
    }
    Ok(limit)
}

pub(super) fn resolve_bound(
    trade: Trade,
    amount_in: u128,
    amount_out: u128,
    limit: TradeLimit,
) -> Result<TradeBound> {
    let exact_output = trade.is_exact_output();
    let amount = match limit {
        TradeLimit::Absolute(amount) => amount,
        TradeLimit::SlippageBps(bps) => {
            let bps = u128::from(bps);
            let (quoted, multiplier, rounding) = if exact_output {
                (amount_in, BASIS_POINTS + bps, Rounding::Floor)
            } else {
                (amount_out, BASIS_POINTS - bps, Rounding::Ceil)
            };
            mul_div(quoted, multiplier, BASIS_POINTS, rounding)
                .map_err(|_| ClientError::TradeBoundOverflow)?
        }
    };
    let exceeded = pool::SwapError::SlippageExceeded;
    match trade {
        Trade::BuyExactOutput { .. } if amount_in > amount => Err(ClientError::QuoteBuy(exceeded)),
        Trade::BuyExactInput { .. } if amount_out < amount => {
            Err(ClientError::QuoteBuyWithCollateral(exceeded))
        }
        Trade::SellExactInput { .. } if amount_out < amount => {
            Err(ClientError::QuoteSell(exceeded))
        }
        Trade::SellExactOutput { .. } if amount_in > amount => {
            Err(ClientError::QuoteSellExactOutput(exceeded))
        }
        _ if exact_output => Ok(TradeBound::MaxInput(amount)),
        _ => Ok(TradeBound::MinOutput(amount)),
    }
}
