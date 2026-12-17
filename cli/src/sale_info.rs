use std::{io::Write, path::PathBuf};

use clap::{Args, ValueEnum};
use eyre::Result;
use launchpad_client::{
    CreationStage, FactorySale, LbpCreationStage, LbpSale, LbpSaleInfo, LbpSettlementProgress,
    SaleInfo, SaleSelection, SavedSaleTerms, SettlementStage,
};
use lee::AccountId;
use serde_json::{Value, json};

use super::args::{TradeModeArg, parse_launch_salt, parse_public_account_id};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(super) enum Engine {
    BondingCurve,
    FixedPrice,
    Weighted,
}

#[derive(Debug, Args)]
pub(super) struct SaleInfoArgs {
    /// Pool address. For setup before a pool exists, use the explicit sale identity instead.
    #[arg(long, value_parser = parse_public_account_id, conflicts_with = "SaleIdentityArgs", required_unless_present = "SaleIdentityArgs")]
    pub(super) pool: Option<AccountId>,
    /// Deployment profile (default: launchpad_profile.json next to wallet_config.json).
    #[arg(
        long,
        value_name = "PATH",
        requires = "pool",
        conflicts_with = "SaleIdentityArgs"
    )]
    pub(super) profile: Option<PathBuf>,
    #[command(flatten)]
    pub(super) identity: Option<SaleIdentityArgs>,
}

#[derive(Debug, Args)]
pub(crate) struct SaleIdentityArgs {
    #[arg(long, value_enum)]
    pub(super) engine: Engine,
    /// Explicit 32-byte hexadecimal sale salt within the selected namespace.
    #[arg(long, value_parser = parse_launch_salt)]
    pub(super) launch_salt: [u8; 32],
    #[arg(long, value_parser = parse_public_account_id)]
    pub(super) collateral_definition: AccountId,
    #[arg(long, value_parser = parse_public_account_id)]
    pub(super) factory_program_account: AccountId,
    /// Deployed curve or LBP program account, for the selected engine.
    #[arg(long, value_parser = parse_public_account_id)]
    pub(super) engine_program_account: AccountId,
    /// Deployed namespace program account for LBP sales.
    #[arg(long, value_parser = parse_public_account_id, required_if_eq_any([("engine", "fixed-price"), ("engine", "weighted")]))]
    pub(super) namespace_program_account: Option<AccountId>,
}

impl SaleIdentityArgs {
    pub(super) fn selection(&self, namespace: AccountId) -> Result<SaleSelection> {
        self.engine.selection(
            namespace,
            self.launch_salt,
            self.collateral_definition,
            self.factory_program_account,
            self.engine_program_account,
            self.namespace_program_account,
        )
    }
}

impl Engine {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::BondingCurve => "bonding-curve",
            Self::FixedPrice => "fixed-price",
            Self::Weighted => "weighted",
        }
    }

    pub(super) fn selection(
        self,
        namespace: AccountId,
        launch_salt: [u8; 32],
        collateral_definition: AccountId,
        factory_program_id: AccountId,
        engine_program_id: AccountId,
        namespace_program_id: Option<AccountId>,
    ) -> Result<SaleSelection> {
        let sale = match self {
            Engine::BondingCurve => SaleSelection::BondingCurve(FactorySale {
                namespace,
                factory_program_id,
                curve_program_id: engine_program_id,
                launch_salt,
                collateral_definition,
            }),
            Engine::FixedPrice | Engine::Weighted => {
                let sale = LbpSale {
                    namespace,
                    factory_program_id,
                    namespace_program_id: namespace_program_id.ok_or_else(|| {
                        eyre::eyre!("--namespace-program-account is required for LBP sales")
                    })?,
                    lbp_program_id: engine_program_id,
                    launch_salt,
                    collateral_definition,
                };
                match self {
                    Engine::FixedPrice => SaleSelection::FixedPrice(sale),
                    Engine::Weighted => SaleSelection::Weighted(sale),
                    Engine::BondingCurve => unreachable!(),
                }
            }
        };
        Ok(sale)
    }
}

pub(super) fn check_namespace(expected: Option<AccountId>, resolved: AccountId) -> Result<()> {
    if let Some(expected) = expected {
        eyre::ensure!(
            expected == resolved,
            "--namespace does not match the resolved sale namespace {resolved}"
        );
    }
    Ok(())
}

pub(super) fn show(
    info: SaleInfo,
    expected_namespace: Option<AccountId>,
    json_output: bool,
    output: &mut impl Write,
) -> Result<()> {
    let namespace = match &info {
        SaleInfo::BondingCurve(info) => info.terms.namespace,
        SaleInfo::FixedPrice(info) => info.sale.terms.namespace,
        SaleInfo::Weighted(info) => info.sale.terms.namespace,
    };
    check_namespace(expected_namespace, namespace)?;
    let view = match info {
        SaleInfo::BondingCurve(info) => json!({
            "engine": "bonding-curve",
            "setup_stage": match info.setup_stage {
                CreationStage::Minted => "minted",
                CreationStage::Allocated => "allocated",
                CreationStage::PoolPrepared => "pool_prepared",
                CreationStage::Active => "active",
            },
            "terms": terms(&info.terms),
            "settlement_stage": match info.settlement_stage {
                SettlementStage::Unstarted => "unstarted",
                SettlementStage::Ready => "ready",
                SettlementStage::Withdrawn { .. } => "withdrawn",
                SettlementStage::HookReady { .. } => "hook_ready",
                SettlementStage::Complete => "complete",
                SettlementStage::Graduated => "graduated",
            },
            "creator_allocation_claimed": info.creator_allocation_claimed,
            "initial_virtual_token_reserve": info.initial_virtual_token_reserve,
            "initial_virtual_collateral_reserve": info.initial_virtual_collateral_reserve,
            "pool_observation": info.pool.map(|pool| json!({
                "funded": pool.funded,
                "early_close_exercised": pool.early_close_exercised,
                "saved_lifecycle": match pool.state.lifecycle {
                    pool::PoolLifecycle::Open => "open",
                    pool::PoolLifecycle::Closed => "closed",
                    pool::PoolLifecycle::Withdrawn => "withdrawn",
                },
                "tokens_sold": pool.tokens_sold,
                "real_token_reserve": pool.state.real_reserve0,
                "real_collateral_reserve": pool.state.real_reserve1,
                "virtual_token_reserve": pool.state.virtual_reserve0,
                "virtual_collateral_reserve": pool.state.virtual_reserve1,
                "fees_accrued": pool.state.fees_accrued,
                "creator_fees_accrued": pool.state.creator_fees_accrued,
                "fees_collected": pool.state.fees_collected,
            })),
        }),
        SaleInfo::FixedPrice(info) => {
            let mut view = lbp_view("fixed-price", &info.sale);
            view["price"] = json!(info.price);
            view
        }
        SaleInfo::Weighted(info) => {
            let mut view = lbp_view("weighted", &info.sale);
            view["collateral_seed"] = json!(info.collateral_seed);
            view["token_weight_start"] = json!(info.token_weight_start);
            view["token_weight_end"] = json!(info.token_weight_end);
            view
        }
    };
    if json_output {
        writeln!(output, "{view}")?;
    } else {
        writeln!(output, "{}", serde_json::to_string_pretty(&view)?)?;
    }
    Ok(())
}

fn terms(terms: &SavedSaleTerms) -> Value {
    json!({
        "namespace": terms.namespace.to_string(),
        "factory": terms.factory.to_string(),
        "launch_salt": hex::encode(terms.launch_salt),
        "pool": terms.pool.to_string(),
        "token_definition": terms.launch_token.to_string(),
        "name": terms.name,
        "uri": terms.uri,
        "collateral_definition": terms.collateral.to_string(),
        "creator_role": terms.creator_role.to_string(),
        "sale_inventory": terms.sale_inventory,
        "graduation_reserve": terms.graduation_reserve,
        "creator_allocation": terms.creator_allocation,
        "total_supply": terms.total_supply,
        "buy_policy": terms.buy_policy,
        "pause_policy": terms.pause_policy,
        "early_close_policy": terms.early_close_policy,
        "ending_policy": terms.ending_policy,
        "trade_mode": TradeModeArg::from(terms.trade_mode),
        "creator_fee_bps": terms.creator_fee_bps,
        "creator_fee_recipient": (terms.creator_fee_recipient != AccountId::default()).then(|| terms.creator_fee_recipient.to_string()),
        "per_block_token_limit": terms.per_block_token_limit,
        "graduation_hook": terms.graduation_hook.as_ref().map(|hook| json!({
            "program_id": hook.program_id.to_string(),
            "configuration": hex::encode(&hook.configuration),
        })),
        "graduation_launch_bps": terms.graduation_policy.launch_bps,
        "graduation_collateral_bps": terms.graduation_policy.collateral_bps,
        "end_timestamp": terms.end_timestamp,
    })
}

fn settlement_progress(progress: LbpSettlementProgress) -> &'static str {
    match progress {
        LbpSettlementProgress::Unselected => "unselected",
        LbpSettlementProgress::ManualStarted => "manual_started",
        LbpSettlementProgress::ManualComplete => "manual_complete",
        LbpSettlementProgress::Graduated => "graduated",
    }
}

fn lbp_view(engine: &str, sale: &LbpSaleInfo) -> Value {
    json!({
        "engine": engine,
        "setup_stage": match sale.setup_stage {
            LbpCreationStage::Minted => "minted",
            LbpCreationStage::Allocated => "allocated",
            LbpCreationStage::PoolPrepared => "pool_prepared",
            LbpCreationStage::Complete => "complete",
        },
        "terms": terms(&sale.terms),
        "settlement_progress": settlement_progress(sale.settlement_progress),
        "pool_observation": sale.pool.as_ref().map(|pool| json!({
            "funded": pool.funded,
            "fees_accrued": pool.accrued_fees,
            "creator_fees_accrued": pool.accrued_creator_fees,
            "paused": pool.paused,
            "early_close_exercised": pool.early_close_exercised,
            "closure_observed": pool.closure_observed,
            "settlement_progress": settlement_progress(pool.settlement_progress),
        })),
        "start_timestamp": sale.start_timestamp,
        "allocation_release": sale.allocation_release,
        "creator_allocation_released": sale.creator_allocation_released,
    })
}
