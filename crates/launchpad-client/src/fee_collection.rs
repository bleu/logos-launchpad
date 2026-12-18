use common::HashType;
use curve_core::{
    compute_config_pda,
    token_custody::{ATA_PROGRAM_ACCOUNT_ID, ata_actor, token_actor},
};
use factory_core::{
    CreationStage, FactoryState, LbpCreationStage, LbpLaunchState, MAX_FEE_COLLECTION_SALES,
    Message, compute_factory_pda,
};
use lee::AccountId;
use lee_core::account::Actor;
use wallet::WalletSequencerClient;

use crate::curve::{read_curve_config, validate_factory_pool};
use crate::invocation::invocation;
use crate::lbp::validate_lbp_factory_state;
use crate::sale_info::load_lbp_pool;
use crate::wallet_ops::read_actor_with_client;
use crate::{
    ClientError, FactorySale, LbpSale, ProgramHandle, PublicWriteWallet, Result,
    submit_public_invocation,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeeCollectionReceipt {
    pub sales: Vec<AccountId>,
    pub transaction_hash: HashType,
}

/// Collect fees for the requested factory launch accounts in one public transaction.
/// The program reads accrued fees and the current treasury at execution.
pub async fn collect_fees(
    wallet: &PublicWriteWallet<impl WalletSequencerClient>,
    factory: &ProgramHandle,
    namespace: AccountId,
    namespace_program: AccountId,
    sales: &[AccountId],
    fee_payer: AccountId,
) -> Result<FeeCollectionReceipt> {
    let first = *sales.first().ok_or(ClientError::EmptyFeeCollection)?;
    if sales.len() > MAX_FEE_COLLECTION_SALES {
        return Err(ClientError::TooManyFeeCollectionSales {
            count: sales.len(),
            max: MAX_FEE_COLLECTION_SALES,
        });
    }
    for (index, &sale) in sales.iter().enumerate() {
        if sales[..index].contains(&sale) {
            return Err(ClientError::DuplicateFeeCollectionSale(sale));
        }
    }
    let client = wallet.client();
    let mut pools = Vec::with_capacity(sales.len());
    for &sale in sales {
        let actor = Actor::new(sale, factory.account_id);
        pools.push(
            load_collection_pool(client, actor, namespace, namespace_program)
                .await
                .map_err(|source| ClientError::InvalidFeeCollectionSale {
                    sale,
                    source: Box::new(source),
                })?,
        );
    }
    let config = read_curve_config(namespace, client, namespace_program).await?;
    let mut actors: Vec<_> = sales
        .iter()
        .map(|&sale| Actor::new(sale, factory.account_id))
        .collect();
    actors.push(Actor::new(
        compute_config_pda(namespace, namespace_program),
        namespace_program,
    ));
    actors.push(ata_actor(ATA_PROGRAM_ACCOUNT_ID));
    for &(pool, collateral, _) in &pools {
        actors.extend([pool, ata_actor(pool.account_id), token_actor(collateral)]);
    }
    let mut call = invocation(
        Actor::new(first, factory.account_id),
        actors,
        vec![],
        Message::CollectFees {
            namespace,
            namespace_program,
            sales: sales.to_vec(),
        },
    );
    for (pool, collateral, recipient) in pools {
        call = call
            .with_ata_holding(pool.account_id, collateral)
            .with_fee_holdings(config.treasury, recipient, collateral);
    }
    call.fee_payer = Some(fee_payer);
    let transaction_hash = submit_public_invocation(wallet, factory, call).await?;
    Ok(FeeCollectionReceipt {
        sales: sales.to_vec(),
        transaction_hash,
    })
}

async fn load_collection_pool(
    client: &impl WalletSequencerClient,
    actor: Actor,
    namespace: AccountId,
    namespace_program: AccountId,
) -> Result<(Actor, AccountId, AccountId)> {
    let bytes = read_actor_with_client(client, actor)
        .await
        .map_err(ClientError::ReadFactoryState)?;
    if bytes.is_empty() {
        return Err(ClientError::FactoryLaunchMissing);
    }
    if let Ok(launch) = LbpLaunchState::decode(&bytes) {
        if launch.namespace != namespace || launch.namespace_program_id != namespace_program {
            return Err(ClientError::FeeCollectionNamespaceMismatch);
        }
        let sale = LbpSale {
            namespace,
            namespace_program_id: namespace_program,
            factory_program_id: actor.program_account_id,
            lbp_program_id: launch.lbp_program_id,
            launch_salt: launch.launch_salt,
            token_definition: launch.token_definition_id,
            collateral_definition: launch.collateral_definition_id,
        };
        if actor.account_id
            != compute_factory_pda(namespace, actor.program_account_id, launch.launch_salt)
        {
            return Err(ClientError::FactorySaleMismatch);
        }
        validate_lbp_factory_state(sale, &launch)?;
        if launch.creation_stage != LbpCreationStage::Complete {
            return Err(ClientError::PoolFundingPending);
        }
        let pool = load_lbp_pool(client, sale, &launch).await?;
        if !pool.funded {
            return Err(ClientError::PoolFundingPending);
        }
        return Ok((
            Actor::new(launch.pool_id, launch.lbp_program_id),
            launch.collateral_definition_id,
            launch.creator_fee_recipient,
        ));
    }
    let launch = FactoryState::decode(&bytes).map_err(ClientError::DecodeFactoryState)?;
    if launch.namespace != namespace || launch.curve_program_id != namespace_program {
        return Err(ClientError::FeeCollectionNamespaceMismatch);
    }
    launch.validate(actor)?;
    if launch.creation_stage != CreationStage::Active {
        return Err(ClientError::PoolFundingPending);
    }
    let sale = FactorySale {
        namespace,
        factory_program_id: actor.program_account_id,
        curve_program_id: launch.curve_program_id,
        launch_salt: launch.launch_salt,
        token_definition: launch.token_definition_id,
        collateral_definition: launch.collateral_definition_id,
    };
    let pool_actor = Actor::new(launch.pool_id, launch.curve_program_id);
    let bytes = read_actor_with_client(client, pool_actor)
        .await
        .map_err(ClientError::ReadFactoryPool)?;
    let pool = curve_core::PoolAccount::decode(&bytes).map_err(ClientError::DecodeFactoryPool)?;
    pool.validate_address(pool_actor)
        .map_err(ClientError::DecodeFactoryPool)?;
    validate_factory_pool(sale, &launch, &pool)?;
    if !pool.funded {
        return Err(ClientError::PoolFundingPending);
    }
    Ok((
        pool_actor,
        launch.collateral_definition_id,
        launch.creator_fee_recipient,
    ))
}
