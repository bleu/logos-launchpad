use borsh::BorshSerialize;
use common::HashType;
use curve_core::Message as CurveInstruction;
use factory_core::Message as FactoryInstruction;
use lee::{AccountId, program::Program};
use lee_core::{account::Actor, program::ProgramId};
use program_loader_core::LoaderActorState as _;
use wallet::{WalletCore, WalletSequencerClient};

use crate::invocation::clock_actor;
use crate::{
    ClientError, FactorySale, PrivateAccountId, ProgramHandle, PublicInvocation, PublicWriteWallet,
    Result, write_transport,
};

/// The upstream wallet for private-flow helpers.
pub type LaunchpadWallet = wallet::WalletCore<sequencer_service_rpc::SequencerClient>;

#[derive(Debug, Clone, Copy)]
pub struct PrivateBuyRequest {
    pub amount_out: u128,
    pub max_collateral_in: u128,
    pub from_private: PrivateAccountId,
    pub to_private: PrivateAccountId,
    pub gas_reserve: u128,
}

pub fn validate_private_buy_request(request: PrivateBuyRequest) -> Result<()> {
    if request.gas_reserve == 0 {
        return Err(ClientError::ZeroPrivateBuyGasReserve);
    }
    if request.amount_out == 0 || request.max_collateral_in == 0 {
        return Err(ClientError::ZeroPrivateBuyAmount);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct PrivateBuyReceipt {
    pub transaction_hash: HashType,
    pub transient_public_account: AccountId,
    pub private_destination: AccountId,
}
pub struct PrivateBuyRoute<'a> {
    pub private_buy_program: &'a Program,
    pub curve_program: &'a Program,
}

/// Canonical public token holdings do not implement the full private route.
pub async fn submit_private_buy(
    _wallet: &mut LaunchpadWallet,
    _sale: FactorySale,
    _route: PrivateBuyRoute<'_>,
    request: PrivateBuyRequest,
) -> Result<PrivateBuyReceipt> {
    validate_private_buy_request(request)?;
    Err(ClientError::UnsupportedPrivateRoute)
}

pub trait PrivateInstruction: BorshSerialize + Clone {}
impl PrivateInstruction for CurveInstruction {}
impl PrivateInstruction for FactoryInstruction {}

pub fn build_private_authority_instruction<I: PrivateInstruction>(
    _action: &PublicInvocation<I>,
    _holder: AccountId,
) -> Result<()> {
    Err(ClientError::UnsupportedPrivateAuthority)
}
pub async fn submit_private_authority<I: PrivateInstruction>(
    _wallet: &mut LaunchpadWallet,
    _router: &ProgramHandle,
    _action_program: &ProgramHandle,
    _extra_dependencies: Vec<ProgramHandle>,
    _source: AccountId,
    _build: impl FnOnce(AccountId) -> Result<PublicInvocation<I>>,
) -> Result<PrivateBuyReceipt> {
    Err(ClientError::UnsupportedPrivateAuthority)
}

pub(super) async fn read_actor(
    wallet: &WalletCore<impl WalletSequencerClient>,
    actor: Actor,
) -> std::result::Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    read_actor_with_client(wallet.client(), actor).await
}

pub(super) async fn read_actor_with_client(
    client: &impl WalletSequencerClient,
    actor: Actor,
) -> std::result::Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let account = client
        .get_account_view(actor)
        .await
        .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?
        .ok_or_else(|| {
            Box::new(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "actor state is missing",
            )) as Box<dyn std::error::Error + Send + Sync>
        })?;
    Ok(account
        .data
        .actor_state(actor.program_account_id)
        .as_ref()
        .to_vec())
}

/// Submits through the Logos wallet. Returns the hash only after a successful execution receipt.
pub async fn submit_public_invocation<I: BorshSerialize>(
    wallet: &PublicWriteWallet<impl WalletSequencerClient>,
    program: &ProgramHandle,
    call: PublicInvocation<I>,
) -> Result<HashType> {
    submit_pinned_invocation(wallet, program.account_id, program.image_id(), call).await
}

pub(super) async fn submit_pinned_invocation<I: BorshSerialize>(
    wallet: &PublicWriteWallet<impl WalletSequencerClient>,
    program: AccountId,
    image_id: ProgramId,
    call: PublicInvocation<I>,
) -> Result<HashType> {
    if call.destination.program_account_id != program {
        return Err(ClientError::InvocationProgramMismatch);
    }
    let header_actor = Actor::new(program, lee_core::program::PROGRAM_LOADER_ACCOUNT_ID);
    let header_bytes = read_actor(wallet, header_actor)
        .await
        .map_err(ClientError::ReadProgramHeader)?;
    let header = lee_core::program::ProgramHeader::from_loader_actor_state(&header_bytes)
        .ok_or(ClientError::DecodeProgramHeader)?;
    if header.image_id != image_id {
        return Err(ClientError::InvocationImageMismatch);
    }
    let message = call.message_bytes()?;
    let root = call
        .actors
        .iter()
        .position(|a| *a == call.destination)
        .ok_or(ClientError::InvocationDestinationMissing)?;
    let actors = call.account_mentions();
    let hash = wallet
        .send_pub_tx_paid_by(actors, root, message, call.fee_payer)
        .await
        .map_err(public_send_error)?;
    wait_for_execution(wallet, hash).await?;
    Ok(hash)
}

fn public_send_error(source: wallet::ExecutionFailureKind) -> ClientError {
    if let Some(hash) = write_transport::attempted_hash(&source) {
        return ClientError::PublicWritePending {
            hash,
            acknowledged: false,
            source: Box::new(source),
        };
    }
    match source {
        wallet::ExecutionFailureKind::SimulatedRevert(_) => {
            ClientError::PublicWriteRejected(Box::new(source))
        }
        source => ClientError::PublicWritePreparation(Box::new(source)),
    }
}

async fn wait_for_execution(
    wallet: &WalletCore<impl WalletSequencerClient>,
    hash: HashType,
) -> Result<()> {
    use std::time::Duration;

    let receipt = tokio::time::timeout(Duration::from_secs(300), async {
        loop {
            if let Some(receipt) = wallet.client().get_transaction_receipt(hash).await? {
                break Ok::<_, Box<dyn std::error::Error + Send + Sync>>(receipt);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
    .await
    .map_err(|source| ClientError::PublicWritePending {
        hash,
        acknowledged: true,
        source: Box::new(source),
    })?
    .map_err(|source| ClientError::PublicWritePending {
        hash,
        acknowledged: true,
        source,
    })?;
    if !receipt.success {
        return Err(ClientError::PublicWriteReverted { hash });
    }
    Ok(())
}

/// Reads the block ID that a transaction in the next block observes from the canonical clock.
pub async fn load_clock_block_id(wallet: &WalletCore<impl WalletSequencerClient>) -> Result<u64> {
    read_clock_block_id(wallet.client()).await
}

pub(super) async fn read_clock_block_id(client: &impl WalletSequencerClient) -> Result<u64> {
    Ok(read_clock(client).await?.block_id)
}

pub(super) async fn read_clock(
    client: &impl WalletSequencerClient,
) -> Result<clock_core::ClockAccountData> {
    let data = read_actor_with_client(client, clock_actor())
        .await
        .map_err(ClientError::ReadClock)?;
    borsh::from_slice(&data).map_err(ClientError::DecodeClock)
}
