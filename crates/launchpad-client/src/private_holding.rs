use curve_core::token_custody::{TOKEN_PROGRAM_ACCOUNT_ID as TOKEN, holding_balance, token};
use lee::AccountId;
use lee_core::program::MessageData;
use wallet::{AccountIdentity, AccountMention, AsyncDelivery, WalletCore, WalletSequencerClient};

use crate::{ClientError, PrivateAccountId, Result};

pub struct PrivateHoldingSetup {
    pub accounts: Vec<AccountMention>,
    pub message: MessageData,
}

/// Use synced wallet state. A matching holding needs no setup transaction.
pub fn prepare_private_holding(
    wallet: &WalletCore<impl WalletSequencerClient>,
    destination: PrivateAccountId,
    definition: AccountId,
) -> Result<Option<PrivateHoldingSetup>> {
    let account = destination.account_id();
    let Some(identity @ AccountIdentity::PrivateOwned(_)) = wallet.resolve_private_account(account)
    else {
        return Err(ClientError::PrivateTokenDestinationUnavailable);
    };
    let state = wallet
        .private_account_state(account)
        .ok_or(ClientError::PrivateTokenDestinationUnavailable)?
        .data
        .actor_state(TOKEN);
    if !state.is_empty() {
        holding_balance(state, definition).ok_or(ClientError::InvalidPrivateHolding)?;
        return Ok(None);
    }
    let message = borsh::to_vec(&token::Message::InitializeHolding { definition })
        .map_err(ClientError::EncodeMessage)?;
    Ok(Some(PrivateHoldingSetup {
        accounts: vec![
            identity.select_program_actor_state(TOKEN),
            AccountIdentity::PublicNoSign(definition)
                .select_program_actor_state(TOKEN)
                .without_authorization(),
        ],
        message: message.into(),
    }))
}

/// Bind a fresh public-facing address to an existing private Token holding.
pub fn prepare_private_return(
    wallet: &WalletCore<impl WalletSequencerClient>,
    destination: PrivateAccountId,
    definition: AccountId,
) -> Result<(AccountId, AsyncDelivery)> {
    if prepare_private_holding(wallet, destination, definition)?.is_some() {
        return Err(ClientError::InvalidPrivateHolding);
    }
    let opening = rand::random();
    let account = destination.account_id();
    let mut mention = AccountIdentity::PrivateOwned(account)
        .select_program_actor_state(TOKEN)
        .without_authorization();
    mention.address_openings.insert(opening);
    let (_, mut delivery) = wallet
        .async_destination(mention)
        .map_err(|_| ClientError::PrivateTokenDestinationUnavailable)?;
    delivery.promotions.listed_only = true;
    Ok((account.blinded(&opening), delivery))
}
