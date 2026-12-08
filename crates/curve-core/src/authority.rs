//! Factory custody of curve pools.
use crate::{Error, PoolAccount};
use lee_core::{
    account::{AccountId, Actor},
    program::{PdaSeed, ReceiveInput},
};

pub(crate) fn owner(input: &ReceiveInput, state: &PoolAccount) -> Result<AccountId, Error> {
    let (program, seed) = state.owner_program;
    if input.from != Some(Actor::new(state.owner, program))
        || state.owner != AccountId::for_public_pda(&program, &PdaSeed::new(seed))
    {
        return Err(Error::Unauthorized);
    }
    Ok(state.owner)
}
