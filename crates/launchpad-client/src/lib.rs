//! Transaction builders, quotes and launch workflows for LEZ actors.
//! Public timestamps use Unix seconds; native clock conversion belongs to program handlers.
#![cfg_attr(not(test), warn(unused_crate_dependencies))]

mod curve;
mod curve_trade;
mod error;
mod fee_collection;
mod invocation;
mod lbp;
mod lifecycle;
mod namespace;
mod namespace_builders;
mod private_attempt;
mod private_collection;
mod private_holding;
mod quotes;
mod sale_info;
mod token_creation;
mod trade;
mod types;
mod wallet_ops;
mod write_transport;

#[cfg(test)]
mod tests;

pub mod allowlist;

pub use curve::{
    CreateSaleRequest, build_buy_invocation, build_buy_with_collateral_invocation,
    build_claim_creator_allocation_invocation, build_close_factory_sale_invocation,
    build_collect_fees_invocation, build_create_sale_invocation, build_sell_invocation,
    build_set_factory_paused_invocation, build_withdraw_factory_proceeds_invocation,
    curve_buy_policy, load_curve_config, load_factory_pool, load_factory_state,
};
pub use curve_core::token_custody::{ATA_PROGRAM_ACCOUNT_ID, TOKEN_PROGRAM_ACCOUNT_ID};
pub use curve_core::{AllowlistPolicy, BuyPolicy, EndingPolicy, MembershipPath, TradeControl};
pub use error::{ClientError, Result};
pub use factory_core::{
    CreationStage, CreatorAllocationRelease, EarlyClosePolicy, FixedPrice, FixedPriceInputs,
    LbpCreationStage, MAX_FEE_COLLECTION_SALES, SaleStart, SettlementStage, TradeMode,
    WeightedInputs,
};
pub use fee_collection::{FeeCollectionReceipt, collect_fees};
pub use lbp_core::{
    QuoteRequest as LbpQuoteRequest, SettlementProgress as LbpSettlementProgress,
    TradeQuote as LbpTradeQuote,
};

pub use invocation::{
    PublicInvocation, build_accept_role_invocation, build_nominate_role_invocation,
};
pub use lbp::{
    build_close_lbp_sale_invocation, build_create_fixed_price_invocation,
    build_create_weighted_invocation, build_fixed_price_buy_invocation,
    build_fixed_price_buy_with_collateral_invocation,
    build_fixed_price_sell_exact_output_invocation, build_fixed_price_sell_invocation,
    build_set_lbp_paused_invocation, build_weighted_buy_invocation,
    build_weighted_buy_with_collateral_invocation, build_weighted_sell_exact_output_invocation,
    build_weighted_sell_invocation, lbp_buy_policy,
};
pub use lifecycle::{
    CreatorHandoverAction, FactorySession, LbpCreateRequest, LifecycleReceipt,
    claim_creator_allocation, close_sale, create_lbp_sale, next_creation_invocation,
    set_sale_paused, submit_creator_handover, withdraw_factory_proceeds,
};
pub use namespace::{
    AdminHandover, NamespaceAction, NamespaceHandoverAction, NamespaceReceipt,
    submit_namespace_action, submit_namespace_handover,
};
pub use namespace_builders::{
    build_accept_admin_invocation, build_initialize_namespace_invocation,
    build_nominate_admin_invocation, build_renounce_admin_invocation, build_update_fee_invocation,
    build_update_treasury_invocation,
};
pub use private_attempt::{
    PrivateAttempt, PrivateAttemptError, PrivateAttemptJournal, PrivateAttemptStatus,
    PrivateSubmission,
};
pub use private_collection::{
    PrivateReturns, PrivateStep, PrivateTradeProgress, PrivateTradeSession,
};
#[cfg(feature = "standalone-test")]
pub use private_holding::{DirectCurveBuy, prepare_direct_curve_buy};
pub use private_holding::{PrivateHoldingSetup, prepare_private_holding, prepare_private_return};
pub use quotes::{quote_buy, quote_buy_with_collateral, quote_lbp_trade, quote_sell};
pub use sale_info::{
    CurvePoolObservation, CurveSaleInfo, FixedPriceSaleInfo, LbpPoolObservation, LbpSaleInfo,
    PoolProgram, SaleInfo, SaleSelection, SavedSaleTerms, TrustedDeployment, WeightedSaleInfo,
    load_sale_info, load_sale_info_by_pool,
};
pub use token_creation::{
    TokenCreationReceipt, build_create_token_invocation, create_token, token_definition_id,
};
pub use trade::{
    PreparedTrade, Trade, TradeAmounts, TradeBound, TradeClient, TradeLimit, TradeParticipant,
    TradeQuote, TradeRequest,
};
pub use types::{
    AccountLocation, ExactInputTradeTerms, ExactOutputTradeTerms, FactorySale, LbpSale,
    PrivateAccountId,
};

pub use wallet_ops::{
    LaunchpadWallet, PrivateBuyReceipt, PrivateBuyRequest, PrivateBuyRoute, PrivateInstruction,
    build_private_authority_instruction, load_clock_block_id, submit_private_authority,
    submit_private_buy, submit_public_invocation, validate_private_buy_request,
};
pub use write_transport::{PublicWriteWallet, WriteTransport};

use lee::{AccountId, program::Program};
use lee_core::program::ProgramId;
use std::path::Path;

fn sale_buy_policy(
    namespace: AccountId,
    allowlist_root: Option<[u8; 32]>,
    pool: impl FnOnce() -> AccountId,
) -> BuyPolicy {
    match allowlist_root {
        Some(root) => BuyPolicy::Allowlist(AllowlistPolicy {
            version: 1,
            namespace: *namespace.value(),
            sale_policy_id: *pool().value(),
            root,
        }),
        None => BuyPolicy::Open,
    }
}

/// A deployed program address and its expected binary image. PDAs use `account_id`.
#[derive(Debug, Clone)]
pub struct ProgramHandle {
    pub account_id: AccountId,
    pub image: Program,
}
impl ProgramHandle {
    pub fn image_id(&self) -> ProgramId {
        self.image.id()
    }
}

pub fn parse_account_id(raw: &str) -> Result<AccountId> {
    raw.parse::<AccountLocation>()
        .map(AccountLocation::account_id)
}

pub fn load_program(path: &Path) -> Result<Program> {
    let bytecode = std::fs::read(path).map_err(|source| ClientError::ReadProgram {
        path: path.to_owned(),
        source,
    })?;
    Program::new(bytecode.into()).map_err(|source| ClientError::InvalidProgram {
        path: path.to_owned(),
        source: Box::new(source),
    })
}
