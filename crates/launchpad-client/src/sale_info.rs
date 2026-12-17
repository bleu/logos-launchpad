use curve_core::token_custody::{
    token::{TokenDefinition, TokenState},
    token_actor,
};
use factory_core::{
    FactoryState, LbpCreationStage, LbpLaunchState, LbpSetupMode, compute_factory_pda,
};
use lbp_core::{CreatorAllocationRelease, FixedPrice, SettlementProgress};
use lee::AccountId;
use lee_core::account::Actor;
use wallet::WalletSequencerClient;

use crate::curve::{validate_factory_pool, validate_factory_state};
use crate::lbp::{validate_lbp_factory_state, validate_lbp_pool_binding};
use crate::{
    BuyPolicy, ClientError, CreationStage, EarlyClosePolicy, EndingPolicy, FactorySale,
    GraduationHook, GraduationPolicy, LbpSale, PausePolicy, Result, SettlementStage, TradeMode,
};

mod resolver;

pub(crate) use resolver::PoolSnapshot;
pub use resolver::{
    PoolProgram, ResolvedPool, TrustedDeployment, load_sale_info_by_pool, resolve_pool,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "engine", rename_all = "kebab-case")]
pub enum SaleSelection {
    BondingCurve(FactorySale),
    FixedPrice(LbpSale),
    Weighted(LbpSale),
}

#[derive(Debug)]
pub enum SaleInfo {
    BondingCurve(CurveSaleInfo),
    FixedPrice(FixedPriceSaleInfo),
    Weighted(WeightedSaleInfo),
}

#[derive(Debug)]
pub struct SavedSaleTerms {
    pub namespace: AccountId,
    pub factory: AccountId,
    pub launch_salt: [u8; 32],
    pub pool: AccountId,
    pub launch_token: AccountId,
    pub name: String,
    pub uri: String,
    pub collateral: AccountId,
    pub creator_role: AccountId,
    pub sale_inventory: u128,
    pub graduation_reserve: u128,
    pub creator_allocation: u128,
    pub deposit: u128,
    /// Total supply and authority at sale creation.
    pub total_supply: u128,
    pub mint_authority: Option<AccountId>,
    pub current_total_supply: u128,
    pub current_mint_authority: Option<AccountId>,
    pub buy_policy: BuyPolicy,
    pub pause_policy: PausePolicy,
    pub early_close_policy: EarlyClosePolicy,
    pub ending_policy: EndingPolicy,
    pub trade_mode: TradeMode,
    pub sell_fee_bps: u16,
    pub per_block_token_limit: Option<u128>,
    pub graduation_hook: Option<GraduationHook>,
    pub graduation_policy: GraduationPolicy,
    pub end_timestamp: Option<u64>,
}

#[derive(Debug)]
pub struct CurveSaleInfo {
    pub terms: SavedSaleTerms,
    pub setup_stage: CreationStage,
    pub settlement_stage: SettlementStage,
    pub creator_allocation_claimed: bool,
    pub initial_virtual_token_reserve: u128,
    pub initial_virtual_collateral_reserve: u128,
    pub pool: Option<Box<CurvePoolObservation>>,
}

#[derive(Debug)]
pub struct CurvePoolObservation {
    pub state: pool::Pool,
    pub funded: bool,
    pub early_close_exercised: bool,
    /// Net tokens sold, when the pool still holds its reserves.
    pub tokens_sold: Option<u128>,
}

#[derive(Debug)]
pub struct LbpSaleInfo {
    pub terms: SavedSaleTerms,
    pub setup_stage: LbpCreationStage,
    pub settlement_progress: SettlementProgress,
    pub start_timestamp: u64,
    pub allocation_release: CreatorAllocationRelease,
    pub creator_allocation_released: bool,
    pub pool: Option<LbpPoolObservation>,
}

#[derive(Debug)]
pub struct LbpPoolObservation {
    pub funded: bool,
    pub early_close_exercised: bool,
    pub paused: bool,
    pub closure_observed: bool,
    pub settlement_progress: SettlementProgress,
}

#[derive(Debug)]
pub struct FixedPriceSaleInfo {
    pub sale: LbpSaleInfo,
    pub price: FixedPrice,
}

#[derive(Debug)]
pub struct WeightedSaleInfo {
    pub sale: LbpSaleInfo,
    pub collateral_seed: u128,
    pub token_weight_start: u128,
    pub token_weight_end: u128,
}

/// Read saved sale terms and setup progress. This does not test whether trading is open.
pub async fn load_sale_info(
    transport: &impl WalletSequencerClient,
    selection: SaleSelection,
) -> Result<SaleInfo> {
    let (namespace, deployment, salt) = match selection {
        SaleSelection::BondingCurve(sale) => {
            (sale.namespace, sale.factory_program_id, sale.launch_salt)
        }
        SaleSelection::FixedPrice(sale) | SaleSelection::Weighted(sale) => {
            (sale.namespace, sale.factory_program_id, sale.launch_salt)
        }
    };
    let (factory, bytes) = read_sale_factory(transport, namespace, deployment, salt).await?;
    match selection {
        SaleSelection::BondingCurve(sale) => {
            curve_sale_info(transport, sale, factory, &bytes).await
        }
        SaleSelection::FixedPrice(sale) | SaleSelection::Weighted(sale) => {
            let weighted = matches!(selection, SaleSelection::Weighted(_));
            let state = decode_lbp_launch(sale, weighted, &bytes)?;
            let pool = if state.creation_stage == LbpCreationStage::Complete {
                Some(load_lbp_pool(transport, sale, &state, factory).await?)
            } else {
                None
            };
            let current = read_definition(transport, state.token_definition_id).await?;
            Ok(lbp_info(factory, state, pool.as_ref(), current))
        }
    }
}

async fn curve_sale_info(
    transport: &impl WalletSequencerClient,
    sale: FactorySale,
    factory: AccountId,
    bytes: &[u8],
) -> Result<SaleInfo> {
    let state = decode_curve_launch(bytes)?;
    validate_factory_state(sale, &state)?;
    let pool = if state.creation_stage == CreationStage::Active {
        Some(load_curve_pool(transport, sale, &state).await?)
    } else {
        None
    };
    let current = read_definition(transport, state.token_definition_id).await?;
    curve_info(factory, state, pool, current)
}

async fn read_definition(
    client: &impl WalletSequencerClient,
    definition: AccountId,
) -> Result<TokenDefinition> {
    let bytes = crate::wallet_ops::read_actor_with_client(client, token_actor(definition))
        .await
        .map_err(|source| ClientError::ReadTokenDefinition { definition, source })?;
    match borsh::from_slice(&bytes) {
        Ok(TokenState::Definition(current)) => Ok(current),
        _ => Err(ClientError::InvalidTokenDefinition(definition)),
    }
}

pub(super) enum SavedFactorySale {
    Curve(FactorySale, Box<FactoryState>),
    Lbp(LbpSale, Box<LbpLaunchState>),
}

pub(super) async fn load_funded_sale(
    transport: &impl WalletSequencerClient,
    namespace: AccountId,
    deployment: AccountId,
    salt: [u8; 32],
) -> Result<SavedFactorySale> {
    let (factory, sale) = read_saved_factory_sale(transport, namespace, deployment, salt).await?;
    match &sale {
        SavedFactorySale::Curve(sale, state) => {
            if state.creation_stage != CreationStage::Active {
                return Err(ClientError::PoolFundingPending);
            }
            let pool = load_curve_pool(transport, *sale, state).await?;
            pool.validate_address(Actor::new(state.pool_id, sale.curve_program_id))
                .map_err(ClientError::DecodeFactoryPool)?;
            if !pool.funded {
                return Err(ClientError::PoolFundingPending);
            }
        }
        SavedFactorySale::Lbp(sale, state) => {
            if state.creation_stage != LbpCreationStage::Complete
                || !load_lbp_pool(transport, *sale, state, factory)
                    .await?
                    .funded
            {
                return Err(ClientError::PoolFundingPending);
            }
        }
    }
    Ok(sale)
}

pub(super) async fn read_saved_factory_sale(
    transport: &impl WalletSequencerClient,
    namespace: AccountId,
    deployment: AccountId,
    salt: [u8; 32],
) -> Result<(AccountId, SavedFactorySale)> {
    let (factory, bytes) = read_sale_factory(transport, namespace, deployment, salt).await?;
    if let Ok(state) = LbpLaunchState::decode(&bytes) {
        let sale = LbpSale {
            namespace,
            namespace_program_id: state.namespace_program_id,
            factory_program_id: deployment,
            lbp_program_id: state.lbp_program_id,
            launch_salt: salt,
            token_definition: state.token_definition_id,
            collateral_definition: state.collateral_definition_id,
        };
        validate_lbp_factory_state(sale, &state)?;
        return Ok((factory, SavedFactorySale::Lbp(sale, Box::new(state))));
    }
    let state = decode_curve_launch(&bytes)?;
    let sale = FactorySale {
        namespace,
        factory_program_id: deployment,
        curve_program_id: state.curve_program_id,
        launch_salt: salt,
        token_definition: state.token_definition_id,
        collateral_definition: state.collateral_definition_id,
    };
    validate_factory_state(sale, &state)?;
    Ok((factory, SavedFactorySale::Curve(sale, Box::new(state))))
}

pub(super) async fn load_curve_pool(
    transport: &impl WalletSequencerClient,
    sale: FactorySale,
    state: &FactoryState,
) -> Result<curve_core::PoolAccount> {
    let actor = Actor::new(state.pool_id, sale.curve_program_id);
    let account = transport
        .get_account_view(actor)
        .await
        .map_err(|error| ClientError::ReadFactoryPool(Box::new(error)))?
        .ok_or_else(|| {
            ClientError::ReadFactoryPool(Box::new(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "actor state is missing",
            )))
        })?;
    let saved =
        curve_core::PoolAccount::decode(account.data.actor_state(sale.curve_program_id).as_ref())
            .map_err(ClientError::DecodeFactoryPool)?;
    validate_factory_pool(sale, state, &saved)?;
    Ok(saved)
}

fn curve_info(
    factory: AccountId,
    state: FactoryState,
    pool: Option<curve_core::PoolAccount>,
    current: TokenDefinition,
) -> Result<SaleInfo> {
    let pool = pool
        .map(|saved| -> Result<_> {
            let tokens_sold =
                if !saved.funded || saved.pool.lifecycle == pool::PoolLifecycle::Withdrawn {
                    None
                } else {
                    Some(
                        state
                            .sale_reserve
                            .checked_sub(saved.pool.real_reserve0)
                            .ok_or(ClientError::FactorySaleMismatch)?,
                    )
                };
            Ok(Box::new(CurvePoolObservation {
                state: saved.pool,
                funded: saved.funded,
                early_close_exercised: saved.early_close.is_exercised(),
                tokens_sold,
            }))
        })
        .transpose()?;
    Ok(SaleInfo::BondingCurve(CurveSaleInfo {
        terms: SavedSaleTerms {
            namespace: state.namespace,
            factory,
            launch_salt: state.launch_salt,
            pool: state.pool_id,
            launch_token: state.token_definition_id,
            name: state.name,
            uri: state.uri,
            collateral: state.collateral_definition_id,
            creator_role: state.creator_role_id,
            sale_inventory: state.sale_reserve,
            graduation_reserve: state.graduation_reserve,
            creator_allocation: state.creator_allocation,
            deposit: state.deposit,
            total_supply: state.total_supply,
            mint_authority: state.mint_authority,
            current_total_supply: current.total_supply,
            current_mint_authority: current.authority,
            buy_policy: state.buy_policy,
            pause_policy: state.pause_policy,
            early_close_policy: state.early_close_policy,
            ending_policy: state.ending_policy,
            trade_mode: state.trade_mode,
            sell_fee_bps: state.sell_fee_bps,
            per_block_token_limit: state.per_block_token_limit,
            graduation_hook: state.graduation_hook,
            graduation_policy: state.graduation_policy,
            end_timestamp: state.end_timestamp,
        },
        setup_stage: state.creation_stage,
        settlement_stage: state.settlement_stage,
        creator_allocation_claimed: state.creator_allocation_claimed,
        initial_virtual_token_reserve: state.virtual_token_reserve,
        initial_virtual_collateral_reserve: state.virtual_collateral_reserve,
        pool,
    }))
}

async fn read_sale_factory(
    transport: &impl WalletSequencerClient,
    namespace: AccountId,
    deployment: AccountId,
    salt: [u8; 32],
) -> Result<(AccountId, Vec<u8>)> {
    let factory = compute_factory_pda(namespace, deployment, salt);
    let bytes = read_factory_at(transport, Actor::new(factory, deployment)).await?;
    Ok((factory, bytes))
}

async fn read_factory_at(transport: &impl WalletSequencerClient, actor: Actor) -> Result<Vec<u8>> {
    let account = transport
        .get_account_view(actor)
        .await
        .map_err(|error| ClientError::ReadFactoryState(Box::new(error)))?
        .ok_or(ClientError::FactoryLaunchMissing)?;
    let bytes = account.data.actor_state(actor.program_account_id);
    if bytes.is_empty() {
        return Err(ClientError::FactoryLaunchMissing);
    }
    Ok(bytes.to_vec())
}

fn decode_curve_launch(bytes: &[u8]) -> Result<FactoryState> {
    FactoryState::decode(bytes).map_err(|error| {
        if LbpLaunchState::decode(bytes).is_ok() {
            ClientError::SaleEngineMismatch
        } else {
            ClientError::DecodeFactoryState(error)
        }
    })
}

fn decode_lbp_factory(bytes: &[u8]) -> Result<LbpLaunchState> {
    LbpLaunchState::decode(bytes).map_err(|error| {
        if FactoryState::decode(bytes).is_ok() {
            ClientError::SaleEngineMismatch
        } else {
            ClientError::DecodeFactoryState(error)
        }
    })
}

fn decode_lbp_launch(sale: LbpSale, weighted: bool, bytes: &[u8]) -> Result<LbpLaunchState> {
    let state = decode_lbp_factory(bytes)?;
    validate_lbp_factory_state(sale, &state)?;
    if weighted != matches!(state.mode, LbpSetupMode::Weighted { .. }) {
        return Err(ClientError::SaleEngineMismatch);
    }
    Ok(state)
}

pub(super) async fn load_lbp_pool(
    transport: &impl WalletSequencerClient,
    sale: LbpSale,
    launch: &LbpLaunchState,
    factory: AccountId,
) -> Result<lbp_core::PoolAccount> {
    let pool_actor = Actor::new(launch.pool_id, sale.lbp_program_id);
    let account = transport
        .get_account_view(pool_actor)
        .await
        .map_err(|error| ClientError::ReadFactoryPool(Box::new(error)))?
        .ok_or_else(|| {
            ClientError::ReadFactoryPool(Box::new(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "actor state is missing",
            )))
        })?;
    let state =
        lbp_core::PoolAccount::decode(account.data.actor_state(sale.lbp_program_id).as_ref())
            .map_err(ClientError::DecodeLbpPool)?;
    validate_lbp_snapshot(sale, launch, factory, &state)?;
    Ok(state)
}

fn validate_lbp_snapshot(
    sale: LbpSale,
    launch: &LbpLaunchState,
    factory: AccountId,
    state: &lbp_core::PoolAccount,
) -> Result<()> {
    validate_lbp_pool_binding(sale, state)?;
    state
        .validate_address(Actor::new(launch.pool_id, sale.lbp_program_id))
        .map_err(|_| ClientError::FactorySaleMismatch)?;
    let mode_matches = match (launch.mode, state.mode) {
        (LbpSetupMode::FixedPrice, lbp_core::PoolMode::FixedPrice) => true,
        (
            LbpSetupMode::Weighted {
                collateral_seed,
                token_weight_start,
                token_weight_end,
            },
            lbp_core::PoolMode::Weighted {
                collateral_seed: seed,
                token_weight_start: start,
                token_weight_end: end,
                ..
            },
        ) => (collateral_seed, token_weight_start, token_weight_end) == (seed, start, end),
        _ => false,
    };
    let adapter = launch.graduation_hook.as_ref().map(|hook| {
        Actor::new(
            factory_core::compute_graduation_pda(hook.program_id, factory),
            hook.program_id,
        )
    });
    if !mode_matches
        || state.price != launch.price
        || state.start_timestamp != launch.start_timestamp
        || state.end_timestamp != launch.end_timestamp
        || state.sale_inventory != launch.sale_inventory
        || state.creator_allocation != launch.creator_allocation
        || state.creator_allocation_release != launch.allocation_release
        || state.buy_policy != launch.buy_policy
        || state.trade_control.policy() != launch.pause_policy
        || state.early_close.policy() != launch.early_close_policy
        || state.ending_policy != launch.ending_policy
        || state.trade_mode != launch.trade_mode
        || state.sell_fee_bps != launch.sell_fee_bps
        || state.block_allocation.limit != launch.per_block_token_limit
        || state.graduation_adapter != adapter
        || state.graduation_policy != launch.graduation_policy
    {
        return Err(ClientError::FactorySaleMismatch);
    }
    Ok(())
}

fn lbp_info(
    factory: AccountId,
    state: LbpLaunchState,
    pool: Option<&lbp_core::PoolAccount>,
    current: TokenDefinition,
) -> SaleInfo {
    let pool = pool.map(|state| LbpPoolObservation {
        funded: state.funded,
        early_close_exercised: state.early_close.is_exercised(),
        paused: state.trade_control.is_paused(),
        closure_observed: state.closure_observed,
        settlement_progress: state.settlement_progress,
    });
    match state.mode {
        LbpSetupMode::FixedPrice => SaleInfo::FixedPrice(FixedPriceSaleInfo {
            price: state.price,
            sale: lbp_sale_info(factory, state, pool, current),
        }),
        LbpSetupMode::Weighted {
            collateral_seed,
            token_weight_start,
            token_weight_end,
        } => SaleInfo::Weighted(WeightedSaleInfo {
            sale: lbp_sale_info(factory, state, pool, current),
            collateral_seed,
            token_weight_start,
            token_weight_end,
        }),
    }
}

fn lbp_sale_info(
    factory: AccountId,
    state: LbpLaunchState,
    pool: Option<LbpPoolObservation>,
    current: TokenDefinition,
) -> LbpSaleInfo {
    LbpSaleInfo {
        terms: SavedSaleTerms {
            namespace: state.namespace,
            factory,
            launch_salt: state.launch_salt,
            pool: state.pool_id,
            launch_token: state.token_definition_id,
            name: state.name,
            uri: state.uri,
            collateral: state.collateral_definition_id,
            creator_role: state.creator_role_id,
            sale_inventory: state.sale_inventory,
            graduation_reserve: state.graduation_reserve,
            creator_allocation: state.creator_allocation,
            deposit: state.deposit,
            total_supply: state.total_supply,
            mint_authority: state.mint_authority,
            current_total_supply: current.total_supply,
            current_mint_authority: current.authority,
            buy_policy: state.buy_policy,
            pause_policy: state.pause_policy,
            early_close_policy: state.early_close_policy,
            ending_policy: state.ending_policy,
            trade_mode: state.trade_mode,
            sell_fee_bps: state.sell_fee_bps,
            per_block_token_limit: state.per_block_token_limit,
            graduation_hook: state.graduation_hook,
            graduation_policy: state.graduation_policy,
            end_timestamp: state.end_timestamp,
        },
        setup_stage: state.creation_stage,
        settlement_progress: state.settlement_progress,
        start_timestamp: state.start_timestamp,
        allocation_release: state.allocation_release,
        creator_allocation_released: state.creator_allocation_released,
        pool,
    }
}
