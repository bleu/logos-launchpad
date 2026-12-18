use std::time::{SystemTime, UNIX_EPOCH};

use common::HashType;
use integer_math::{Rounding, mul_div};
use lee::AccountId;
use lee_core::program::ProgramId;
use wallet::WalletSequencerClient;

use crate::{
    BuyPolicy, ClientError, EarlyClosePolicy, ExactInputTradeTerms, ExactOutputTradeTerms,
    LbpQuoteRequest, LbpSale, MembershipPath, PublicInvocation, PublicWriteWallet, Result,
    SaleSelection,
    allowlist::TradeMembership,
    build_fixed_price_buy_invocation, build_fixed_price_buy_with_collateral_invocation,
    build_fixed_price_sell_exact_output_invocation, build_fixed_price_sell_invocation,
    build_weighted_buy_invocation, build_weighted_buy_with_collateral_invocation,
    build_weighted_sell_exact_output_invocation, build_weighted_sell_invocation,
    curve::read_curve_config,
    curve_trade::{CurveTradeQuote, build_curve_trade, observe_curve_trade},
    quote_lbp_trade,
    quotes::check_lbp_backing,
    sale_info::{PoolSnapshot, ResolvedPool, TrustedDeployment, resolve_pool},
    wallet_ops::{read_clock, read_clock_block_id, submit_pinned_invocation},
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
    pub sale: SaleSelection,
    pub trade: Trade,
    pub amounts: TradeAmounts,
    /// All remaining Curve tokens at the same total debit. Request this output separately to opt in.
    pub same_total_tokens: Option<u128>,
    pub limit: TradeLimit,
    pub bound: TradeBound,
    pub early_close_policy: EarlyClosePolicy,
    /// Saved chain second for a weighted quote.
    pub pricing_time: Option<u64>,
}

#[derive(Debug)]
pub struct TradeAmounts {
    pub amount_in: u128,
    pub raw_amount_out: u128,
    pub amount_out: u128,
    pub protocol_fee: u128,
    pub creator_fee: u128,
    pub creator_fee_bps: u16,
}

impl TradeQuote {
    fn from_curve(
        sale: SaleSelection,
        quote: CurveTradeQuote,
        early_close_policy: EarlyClosePolicy,
    ) -> Self {
        Self {
            sale,
            trade: quote.trade,
            amounts: TradeAmounts {
                amount_in: quote.amounts.amount_in,
                raw_amount_out: quote.amounts.raw_amount_out,
                amount_out: quote.amounts.amount_out,
                protocol_fee: quote.amounts.protocol_fee,
                creator_fee: quote.amounts.creator_fee,
                creator_fee_bps: quote.creator_fee_bps,
            },
            same_total_tokens: quote.same_total_tokens,
            limit: quote.limit,
            bound: quote.bound,
            early_close_policy,
            pricing_time: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TradeRequest {
    pub trade: Trade,
    /// Defaults to 100 basis points of slippage.
    pub limit: Option<TradeLimit>,
}

impl From<Trade> for TradeRequest {
    fn from(trade: Trade) -> Self {
        Self { trade, limit: None }
    }
}

pub struct TradeParticipant {
    pub account: AccountId,
    /// Required only for a buy in an allowlisted sale.
    pub membership: Option<TradeMembership>,
}

impl From<AccountId> for TradeParticipant {
    fn from(account: AccountId) -> Self {
        Self {
            account,
            membership: None,
        }
    }
}

/// Resolves public sales in trusted deployments by pool address.
pub struct TradeClient<'a, C> {
    transport: &'a C,
    deployments: &'a [TrustedDeployment],
    now: fn() -> Result<u64>,
}

impl<'a, C: WalletSequencerClient> TradeClient<'a, C> {
    pub fn new(transport: &'a C, deployments: &'a [TrustedDeployment]) -> Self {
        Self {
            transport,
            deployments,
            now: current_time,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_time(mut self, now: fn() -> Result<u64>) -> Self {
        self.now = now;
        self
    }

    /// Reads current state without reserving price or inventory.
    pub async fn quote(
        &self,
        pool: AccountId,
        request: impl Into<TradeRequest>,
    ) -> Result<TradeQuote> {
        let sale = resolve_pool(self.transport, pool, self.deployments).await?;
        let now = self.advisory_time(sale.selection)?;
        self.observe(&sale, request.into(), now).await
    }

    /// Prepares the exact invocation for review. This does not sign or send it.
    pub async fn prepare(
        &self,
        pool: AccountId,
        request: impl Into<TradeRequest>,
        participant: impl Into<TradeParticipant>,
    ) -> Result<PreparedTrade> {
        let sale = resolve_pool(self.transport, pool, self.deployments).await?;
        let image_id = sale
            .deployment
            .image_id
            .ok_or(ClientError::MissingTradeImagePin)?;
        let now = self.advisory_time(sale.selection)?;
        let quote = self.observe(&sale, request.into(), now).await?;
        let buy_policy = match &sale.snapshot {
            PoolSnapshot::BondingCurve { pool, .. } => &pool.buy_policy,
            PoolSnapshot::Lbp { pool, .. } => &pool.buy_policy,
        };
        let TradeParticipant {
            account,
            membership,
        } = participant.into();
        let path =
            check_trade_membership(quote.trade, buy_policy, sale.selection, account, membership)?;
        let (program, invocation) = match sale.selection {
            SaleSelection::BondingCurve(sale) => (
                sale.curve_program_id,
                TradeInvocation::Curve(build_curve_trade(
                    sale,
                    account,
                    quote.trade,
                    quote.bound,
                    path,
                    now.ok_or(ClientError::InvalidTradeTime)?,
                )),
            ),
            SaleSelection::FixedPrice(sale) | SaleSelection::Weighted(sale) => (
                sale.lbp_program_id,
                TradeInvocation::Lbp(build_lbp_trade(sale, account, &quote, now, path)),
            ),
        };
        Ok(PreparedTrade {
            quote,
            invocation,
            program,
            image_id,
        })
    }

    fn advisory_time(&self, sale: SaleSelection) -> Result<Option<u64>> {
        match sale {
            SaleSelection::Weighted(_) => Ok(None),
            _ => (self.now)().map(Some),
        }
    }

    async fn observe(
        &self,
        sale: &ResolvedPool,
        request: TradeRequest,
        now: Option<u64>,
    ) -> Result<TradeQuote> {
        let TradeRequest { trade, limit } = request;
        match (sale.selection, &sale.snapshot) {
            (
                SaleSelection::BondingCurve(selection),
                PoolSnapshot::BondingCurve { factory, pool },
            ) => {
                if factory.creation_stage != crate::CreationStage::Active || !pool.funded {
                    return Err(ClientError::PoolFundingPending);
                }
                if pool.early_close.is_exercised() {
                    return Err(ClientError::SaleClosedEarly);
                }
                let now = now.ok_or(ClientError::InvalidTradeTime)?;
                let quote =
                    observe_curve_trade(self.transport, selection, pool, trade, limit, now).await?;
                Ok(TradeQuote::from_curve(
                    sale.selection,
                    quote,
                    pool.early_close.policy(),
                ))
            }
            (
                SaleSelection::FixedPrice(selection) | SaleSelection::Weighted(selection),
                PoolSnapshot::Lbp { factory, pool },
            ) => {
                if factory.creation_stage != factory_core::LbpCreationStage::Complete
                    || !pool.funded
                {
                    return Err(ClientError::PoolFundingPending);
                }
                if pool.early_close.is_exercised() {
                    return Err(ClientError::SaleClosedEarly);
                }
                observe_lbp_trade(
                    self.transport,
                    sale.selection,
                    selection,
                    pool,
                    trade,
                    limit,
                    now,
                )
                .await
            }
            _ => Err(ClientError::FactorySaleMismatch),
        }
    }
}

pub(super) fn current_time() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .map_err(|_| ClientError::InvalidTradeTime)
}

/// Holds the quote and the exact invocation it describes.
#[derive(Debug)]
pub struct PreparedTrade {
    quote: TradeQuote,
    invocation: TradeInvocation,
    program: AccountId,
    image_id: ProgramId,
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
    ) -> Result<HashType> {
        match self.invocation {
            TradeInvocation::Curve(call) => {
                submit_pinned_invocation(wallet, self.program, self.image_id, call).await
            }
            TradeInvocation::Lbp(call) => {
                submit_pinned_invocation(wallet, self.program, self.image_id, call).await
            }
        }
    }
}

async fn observe_lbp_trade(
    client: &impl WalletSequencerClient,
    selection: SaleSelection,
    sale: LbpSale,
    pool: &lbp_core::PoolAccount,
    trade: Trade,
    limit: Option<TradeLimit>,
    fixed_price_time: Option<u64>,
) -> Result<TradeQuote> {
    let limit = trade_limit(limit)?;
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
        quote_lbp_trade(sale, pool, &config, request, now, observed_block).map_err(|error| {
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
    check_lbp_backing(client, sale, pool, &quote, request.is_sell()).await?;
    let amounts = TradeAmounts {
        amount_in: quote.amount_in,
        raw_amount_out: if request.is_sell() {
            quote.gross_collateral
        } else {
            quote.amount_out
        },
        amount_out: quote.amount_out,
        protocol_fee: quote.protocol_fee,
        creator_fee: quote.creator_fee,
        creator_fee_bps: quote.creator_fee_bps,
    };
    let bound = resolve_bound(trade, amounts.amount_in, amounts.amount_out, limit)?;
    Ok(TradeQuote {
        sale: selection,
        trade,
        amounts,
        limit,
        bound,
        same_total_tokens: None,
        early_close_policy: pool.early_close.policy(),
        pricing_time,
    })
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
