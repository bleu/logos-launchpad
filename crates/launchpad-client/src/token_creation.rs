//! Create a fixed-supply token independently of any sale.
use common::HashType;
use curve_core::token_custody::{ATA_PROGRAM_ACCOUNT_ID, ata_actor, token, token_actor};
use factory_core::{
    Message, compute_definition_pda, compute_definition_seed, compute_initial_holding_seed,
};
use lee::AccountId;
use lee_core::account::Actor;
use wallet::WalletSequencerClient;

use crate::{
    AccountLocation, ClientError, ProgramHandle, PublicInvocation, PublicWriteWallet, Result,
    invocation::invocation, submit_public_invocation,
};

#[derive(Debug)]
pub struct TokenCreationReceipt {
    pub transaction_hash: HashType,
    pub token_definition_id: AccountId,
}

/// Recover the definition address even if the wallet did not receive the submission reply.
pub fn token_definition_id(
    factory_program_id: AccountId,
    creator: AccountId,
    token_salt: [u8; 32],
) -> AccountId {
    compute_definition_pda(creator, factory_program_id, token_salt)
}

pub fn build_create_token_invocation(
    factory_program_id: AccountId,
    creator: AccountId,
    token_salt: [u8; 32],
    name: String,
    total_supply: u128,
) -> Result<PublicInvocation<Message>> {
    if !(1..=token::MAX_NAME_LEN).contains(&name.len()) || total_supply == 0 {
        return Err(ClientError::FactoryPolicy(
            factory_core::Error::InvalidTerms,
        ));
    }
    let destination = Actor::new(creator, factory_program_id);
    let definition = token_definition_id(factory_program_id, creator, token_salt);
    let seed = compute_initial_holding_seed(creator, token_salt);
    let holding = AccountId::for_public_pda(&factory_program_id, &seed);
    Ok(invocation(
        destination,
        vec![
            token_actor(definition),
            token_actor(holding),
            ata_actor(ATA_PROGRAM_ACCOUNT_ID),
        ],
        vec![destination],
        Message::CreateToken {
            token_salt,
            name,
            total_supply,
        },
    )
    .with_pda(
        factory_program_id,
        compute_definition_seed(creator, token_salt),
    )
    .with_pda(factory_program_id, seed)
    .with_ata_holding(creator, definition))
}

/// Issue the entire supply to the public creator's ATA in one transaction.
pub async fn create_token(
    wallet: &PublicWriteWallet<impl WalletSequencerClient>,
    factory: &ProgramHandle,
    creator: AccountLocation,
    token_salt: [u8; 32],
    name: String,
    total_supply: u128,
) -> Result<TokenCreationReceipt> {
    let AccountLocation::Public(creator) = creator else {
        return Err(ClientError::UnsupportedPrivateAuthority);
    };
    let call =
        build_create_token_invocation(factory.account_id, creator, token_salt, name, total_supply)?;
    let transaction_hash = submit_public_invocation(wallet, factory, call).await?;
    Ok(TokenCreationReceipt {
        transaction_hash,
        token_definition_id: token_definition_id(factory.account_id, creator, token_salt),
    })
}
