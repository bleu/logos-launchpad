//! Calls and account addresses for the pinned Token and ATA programs.

pub use ata_core as ata;
use lee_core::{
    account::{AccountId, Actor},
    program::{PdaSeed, Response, SyncMessage},
};
pub use token_core as token;

include!(concat!(env!("OUT_DIR"), "/token_accounts.rs"));

pub fn holding_seed(owner: AccountId, definition: AccountId) -> PdaSeed {
    ata::compute_ata_seed(TOKEN_PROGRAM_ACCOUNT_ID, owner, definition)
}

pub fn holding_address(owner: AccountId, definition: AccountId) -> AccountId {
    ata::get_associated_token_account_id(&ATA_PROGRAM_ACCOUNT_ID, &holding_seed(owner, definition))
}

pub fn token_actor(account: AccountId) -> Actor {
    Actor::new(account, TOKEN_PROGRAM_ACCOUNT_ID)
}

pub fn ata_actor(owner: AccountId) -> Actor {
    Actor::new(owner, ATA_PROGRAM_ACCOUNT_ID)
}

pub fn create_holding(owner: AccountId, definition: AccountId) -> SyncMessage {
    SyncMessage::new(
        ata_actor(ATA_PROGRAM_ACCOUNT_ID),
        &ata::Message::Create {
            token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
            owner,
            definition,
        },
    )
}

pub fn transfer(
    owner: AccountId,
    definition: AccountId,
    recipient: AccountId,
    amount: u128,
) -> SyncMessage {
    transfer_to_holding(
        owner,
        definition,
        holding_address(recipient, definition),
        amount,
    )
}

pub fn transfer_to_holding(
    owner: AccountId,
    definition: AccountId,
    to: AccountId,
    amount: u128,
) -> SyncMessage {
    SyncMessage::new(
        ata_actor(owner),
        &ata::Message::Transfer {
            token_program_id: TOKEN_PROGRAM_ACCOUNT_ID,
            definition,
            to,
            amount,
        },
    )
}

pub fn transfer_from_pda(
    response: Response,
    owner: AccountId,
    seed: PdaSeed,
    definition: AccountId,
    recipient: AccountId,
    amount: u128,
) -> Response {
    if amount == 0 {
        return response;
    }
    response
        .send(create_holding(recipient, definition))
        .send(transfer(owner, definition, recipient, amount).with_pda_seeds([seed]))
}

pub fn holding_balance(bytes: &[u8], definition: AccountId) -> Option<u128> {
    match borsh::from_slice(bytes).ok()? {
        token::TokenState::Holding(holding) if holding.definition_id == definition => {
            Some(holding.balance)
        }
        _ => None,
    }
}

#[derive(borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct DirectPayment {
    pub pool: Actor,
    pub lbp: bool,
    pub token_in: AccountId,
    pub payment: u128,
    pub min_output: u128,
    pub exact_output: Option<u128>,
    pub output: AccountId,
    pub change: AccountId,
    pub now: u64,
}
