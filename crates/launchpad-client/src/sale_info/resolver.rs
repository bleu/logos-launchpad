use factory_core::{FactoryState, LbpCreationStage, LbpLaunchState, LbpSetupMode};
use lee::AccountId;
use lee_core::{
    account::Actor,
    program::{PdaSeed, ProgramId},
};
use wallet::WalletSequencerClient;

use super::{
    SaleInfo, SaleSelection, curve_info, decode_curve_launch, decode_lbp_factory, lbp_info,
    read_factory_at, validate_lbp_snapshot,
};
use crate::{
    ClientError, CreationStage, FactorySale, LbpSale, Result, curve::validate_factory_pool,
    lbp::validate_lbp_factory_state,
};

/// Program accounts trusted for pool discovery, with an optional engine image pin for writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct TrustedDeployment {
    pub factory: AccountId,
    pub engine: PoolProgram,
    pub image_id: Option<ProgramId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PoolProgram {
    BondingCurve {
        program: AccountId,
    },
    Lbp {
        program: AccountId,
        namespace_program: AccountId,
    },
}

impl PoolProgram {
    fn program(self) -> AccountId {
        match self {
            Self::BondingCurve { program } | Self::Lbp { program, .. } => program,
        }
    }
}

/// The verified identity and observed state of one factory sale. This does not check trade readiness.
#[derive(Debug)]
pub struct ResolvedPool {
    pub selection: SaleSelection,
    pub deployment: TrustedDeployment,
    pub(crate) snapshot: PoolSnapshot,
}

#[derive(Debug)]
pub(crate) enum PoolSnapshot {
    BondingCurve {
        factory: Box<FactoryState>,
        pool: Box<curve_core::PoolAccount>,
    },
    Lbp {
        factory: Box<LbpLaunchState>,
        pool: Box<lbp_core::PoolAccount>,
    },
}

impl ResolvedPool {
    /// Read the current token definition alongside the saved sale terms.
    pub async fn into_sale_info(self, client: &impl WalletSequencerClient) -> Result<SaleInfo> {
        let definition = match self.selection {
            SaleSelection::BondingCurve(sale) => sale.token_definition,
            SaleSelection::FixedPrice(sale) | SaleSelection::Weighted(sale) => {
                sale.token_definition
            }
        };
        let current = super::read_definition(client, definition).await?;
        match self.snapshot {
            PoolSnapshot::BondingCurve { factory, pool } => {
                let address = pool.owner;
                curve_info(address, *factory, Some(*pool), current)
            }
            PoolSnapshot::Lbp { factory, pool } => {
                Ok(lbp_info(pool.factory_owner, *factory, Some(&pool), current))
            }
        }
    }
}

/// Read sale information for a factory pool that already exists, including an unfunded pool.
pub async fn load_sale_info_by_pool(
    client: &impl WalletSequencerClient,
    pool: AccountId,
    deployments: &[TrustedDeployment],
) -> Result<SaleInfo> {
    resolve_pool(client, pool, deployments)
        .await?
        .into_sale_info(client)
        .await
}

/// Resolve a pool against the supplied trusted program accounts.
pub async fn resolve_pool(
    client: &impl WalletSequencerClient,
    pool: AccountId,
    deployments: &[TrustedDeployment],
) -> Result<ResolvedPool> {
    let account = client
        .get_account(pool)
        .await
        .map_err(|source| ClientError::ReadPoolAccount {
            pool,
            source: Box::new(source),
        })?
        .ok_or(ClientError::PoolAccountMissing(pool))?;
    let mut slots = account
        .data
        .actor_states
        .iter()
        .filter_map(|(&program, bytes)| {
            if bytes.is_empty() {
                return None;
            }
            let deployment = deployments.iter().find(|d| d.engine.program() == program)?;
            Some((program, bytes, deployment.engine))
        });
    let (program, bytes, engine) = slots.next().ok_or(ClientError::PoolProgramUnknown)?;
    if slots.next().is_some()
        || deployments.iter().any(|d| {
            d.engine.program() == program
                && std::mem::discriminant(&d.engine) != std::mem::discriminant(&engine)
        })
    {
        return Err(ClientError::PoolDeploymentAmbiguous);
    }

    let actor = Actor::new(pool, program);
    match engine {
        PoolProgram::BondingCurve { .. } => {
            resolve_curve_pool(client, actor, bytes.as_ref(), deployments).await
        }
        PoolProgram::Lbp { .. } => {
            resolve_lbp_pool(client, actor, bytes.as_ref(), deployments).await
        }
    }
}

fn trusted_deployment(
    deployments: &[TrustedDeployment],
    factory: AccountId,
    engine: PoolProgram,
) -> Result<TrustedDeployment> {
    let mut matches = deployments
        .iter()
        .filter(|d| d.factory == factory && d.engine == engine);
    let deployment = matches.next().ok_or(ClientError::PoolDeploymentUntrusted)?;
    if matches.next().is_some() {
        return Err(ClientError::PoolDeploymentAmbiguous);
    }
    Ok(*deployment)
}

async fn read_pointed_factory(
    client: &impl WalletSequencerClient,
    factory: Actor,
    seed: [u8; 32],
) -> Result<Vec<u8>> {
    if AccountId::for_public_pda(&factory.program_account_id, &PdaSeed::new(seed))
        != factory.account_id
    {
        return Err(ClientError::FactorySaleMismatch);
    }
    read_factory_at(client, factory).await
}

async fn resolve_curve_pool(
    client: &impl WalletSequencerClient,
    actor: Actor,
    bytes: &[u8],
    deployments: &[TrustedDeployment],
) -> Result<ResolvedPool> {
    let pool = curve_core::PoolAccount::decode(bytes).map_err(ClientError::DecodeFactoryPool)?;
    let (factory_program, seed) = pool.owner_program;
    let deployment = trusted_deployment(
        deployments,
        factory_program,
        PoolProgram::BondingCurve {
            program: actor.program_account_id,
        },
    )?;
    pool.validate_address(actor)
        .map_err(|_| ClientError::FactorySaleMismatch)?;
    let factory_actor = Actor::new(pool.owner, deployment.factory);
    let bytes = read_pointed_factory(client, factory_actor, seed).await?;
    let factory = decode_curve_launch(&bytes)?;
    let sale = FactorySale {
        namespace: pool.namespace,
        factory_program_id: deployment.factory,
        curve_program_id: actor.program_account_id,
        launch_salt: factory.launch_salt,
        token_definition: factory.token_definition_id,
        collateral_definition: pool.token1_definition_id,
    };
    if factory.pool_id != actor.account_id
        || !matches!(
            factory.creation_stage,
            CreationStage::PoolPrepared | CreationStage::Active
        )
    {
        return Err(ClientError::FactorySaleMismatch);
    }
    validate_factory_pool(sale, &factory, &pool)?;
    Ok(ResolvedPool {
        selection: SaleSelection::BondingCurve(sale),
        deployment,
        snapshot: PoolSnapshot::BondingCurve {
            factory: Box::new(factory),
            pool: Box::new(pool),
        },
    })
}

async fn resolve_lbp_pool(
    client: &impl WalletSequencerClient,
    actor: Actor,
    bytes: &[u8],
    deployments: &[TrustedDeployment],
) -> Result<ResolvedPool> {
    let pool = lbp_core::PoolAccount::decode(bytes).map_err(ClientError::DecodeLbpPool)?;
    let deployment = trusted_deployment(
        deployments,
        pool.factory_program_id,
        PoolProgram::Lbp {
            program: actor.program_account_id,
            namespace_program: pool.namespace_program_id,
        },
    )?;
    let factory_actor = Actor::new(pool.factory_owner, deployment.factory);
    let bytes = read_pointed_factory(client, factory_actor, pool.factory_seed).await?;
    let factory = decode_lbp_factory(&bytes)?;
    let sale = LbpSale {
        namespace: pool.namespace,
        namespace_program_id: pool.namespace_program_id,
        factory_program_id: deployment.factory,
        lbp_program_id: actor.program_account_id,
        launch_salt: factory.launch_salt,
        token_definition: factory.token_definition_id,
        collateral_definition: pool.collateral_definition_id,
    };
    if factory.pool_id != actor.account_id
        || !matches!(
            factory.creation_stage,
            LbpCreationStage::PoolPrepared | LbpCreationStage::Complete
        )
    {
        return Err(ClientError::FactorySaleMismatch);
    }
    validate_lbp_factory_state(sale, &factory)?;
    validate_lbp_snapshot(sale, &factory, factory_actor.account_id, &pool)?;
    let selection = match factory.mode {
        LbpSetupMode::FixedPrice => SaleSelection::FixedPrice(sale),
        LbpSetupMode::Weighted { .. } => SaleSelection::Weighted(sale),
    };
    Ok(ResolvedPool {
        selection,
        deployment,
        snapshot: PoolSnapshot::Lbp {
            factory: Box::new(factory),
            pool: Box::new(pool),
        },
    })
}
