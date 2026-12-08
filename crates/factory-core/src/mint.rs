use super::*;
use curve_core::token_custody::{create_holding, holding_address, token, token_actor};

pub(super) fn holding_grant_request(mint: AccountId, seed: PdaSeed) -> Read {
    Read::new(
        token_actor(mint),
        &token::Message::LendInitialHoldingGrant { seed },
    )
}

pub(super) fn issue(
    input: &ReceiveInput,
    response: Response,
    namespace: AccountId,
    salt: [u8; 32],
    name: String,
    total_supply: u128,
) -> Result<Response, Error> {
    let program = input.receiver.program_account_id;
    let mint = compute_mint_pda(namespace, program, salt);
    let raw = token_actor(mint);
    if input.from != Some(raw) || !input.grants.contains(&raw) {
        return Err(Error::Unauthorized);
    }
    let grant: token::InitialHoldingGrant =
        borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?;
    if grant.holding != mint {
        return Err(Error::WrongAccount);
    }
    let definition = compute_definition_pda(namespace, program, salt);
    Ok(response
        .send(
            SyncMessage::new(
                token_actor(definition),
                &token::Message::NewDefinition {
                    name,
                    total_supply,
                    mint_authority: None,
                    holding: mint,
                },
            )
            .with_pda_seeds([compute_definition_seed(namespace, salt)])
            .with_grants([raw]),
        )
        .send(create_holding(mint, definition))
        .send(
            SyncMessage::new(
                raw,
                &token::Message::Transfer {
                    to: holding_address(mint, definition),
                    amount: total_supply,
                },
            )
            .with_pda_seeds([compute_mint_seed(namespace, salt)]),
        ))
}
