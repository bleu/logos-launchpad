//! Standalone token creation uses the creator's factory actor only during the transaction.
use super::*;
use curve_core::token_custody::{create_holding, holding_address, token, token_actor};

const PENDING: &[u8; 8] = b"LZTOKEN1";

pub(super) fn begin(
    input: &ReceiveInput,
    token_salt: [u8; 32],
    name: String,
    total_supply: u128,
) -> Result<Response, Error> {
    if !input.is_authorized() || input.from.is_some() {
        return Err(Error::Unauthorized);
    }
    if !input.pre_state.is_empty() {
        return Err(Error::AlreadyInitialized);
    }
    if !(1..=token::MAX_NAME_LEN).contains(&name.len()) || total_supply == 0 {
        return Err(Error::InvalidTerms);
    }
    let seed = compute_initial_holding_seed(input.receiver.account_id, token_salt);
    let holding = AccountId::for_public_pda(&input.receiver.program_account_id, &seed);
    let mut state = PENDING.to_vec();
    state.extend_from_slice(&input.message);
    Ok(Response::set_state(state).send(
        SyncMessage::new(
            token_actor(holding),
            &token::Message::LendInitialHoldingGrant { seed },
        )
        .with_pda_seeds([seed]),
    ))
}

pub(super) fn resume(input: &ReceiveInput) -> Option<Result<Response, Error>> {
    let command = input.pre_state.strip_prefix(PENDING)?;
    Some(issue(input, command))
}

fn issue(input: &ReceiveInput, command: &[u8]) -> Result<Response, Error> {
    let Ok(Message::CreateToken {
        token_salt,
        name,
        total_supply,
    }) = borsh::from_slice(command)
    else {
        return Err(Error::InvalidState);
    };
    let creator = input.receiver.account_id;
    let program = input.receiver.program_account_id;
    let seed = compute_initial_holding_seed(creator, token_salt);
    let holding = AccountId::for_public_pda(&program, &seed);
    let raw = token_actor(holding);
    if input.from != Some(raw) || !input.grants.contains(&raw) {
        return Err(Error::Unauthorized);
    }
    let grant: token::InitialHoldingGrant =
        borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?;
    if grant.holding != holding {
        return Err(Error::WrongAccount);
    }
    let definition = compute_definition_pda(creator, program, token_salt);
    Ok(Response::set_state(Vec::new())
        .send(
            SyncMessage::new(
                token_actor(definition),
                &token::Message::NewDefinition {
                    name,
                    total_supply,
                    mint_authority: None,
                    holding,
                },
            )
            .with_pda_seeds([compute_definition_seed(creator, token_salt)])
            .with_grants([raw]),
        )
        .send(create_holding(creator, definition))
        .send(
            SyncMessage::new(
                raw,
                &token::Message::Transfer {
                    to: holding_address(creator, definition),
                    amount: total_supply,
                },
            )
            .with_pda_seeds([seed]),
        ))
}
