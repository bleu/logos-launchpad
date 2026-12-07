use crate::Error;
use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::{
    account::{AccountId, Actor},
    program::{PdaSeed, ReceiveInput, Response, SyncMessage},
};
use lez_authority_core::{AuthoritySlot, Holder};

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum Message {
    Bootstrap {
        authority: AccountId,
    },
    Nominate {
        role: AccountId,
        next: AccountId,
    },
    Accept {
        role: AccountId,
        pda_seed: Option<PdaSeed>,
    },
    Check {
        role: AccountId,
        callback: Actor,
    },
    Assert {
        authority: AccountId,
        callback: Actor,
    },
    RecordNomination {
        next: AccountId,
        via: Option<AccountId>,
    },
    RecordAcceptance {
        via: Option<AccountId>,
        pda_seed: Option<PdaSeed>,
    },
    Renounce {
        role: AccountId,
    },
    Revoke {
        authority: AccountId,
    },
    BootstrapTransferOnly {
        authority: AccountId,
    },
    Resolve,
    Forward {
        program: AccountId,
        message: Vec<u8>,
    },
    ForwardWithConsent {
        program: AccountId,
        co_signer: AccountId,
        message: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct Authorized {
    pub role: AccountId,
    pub authority: AccountId,
}

pub fn verify(input: &ReceiveInput, role: Actor, authority: AccountId) -> Result<(), Error> {
    if input.from != Some(role) {
        return Err(Error::Unauthorized);
    }
    let reply: Authorized = borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?;
    if reply
        != (Authorized {
            role: role.account_id,
            authority,
        })
    {
        return Err(Error::Unauthorized);
    }
    Ok(())
}

/// Current holder data only; this reply does not approve an action.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct CurrentAuthority {
    pub role: AccountId,
    pub authority: AccountId,
}

pub fn verify_resolved(input: &ReceiveInput, expected_role: Actor) -> Result<AccountId, Error> {
    if input.from != Some(expected_role) {
        return Err(Error::Unauthorized);
    }
    let reply: CurrentAuthority =
        borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?;
    if reply.role != expected_role.account_id || reply.authority == AccountId::default() {
        return Err(Error::Unauthorized);
    }
    Ok(reply.authority)
}

#[derive(BorshSerialize, BorshDeserialize)]
struct Role {
    slot: AuthoritySlot,
    can_renounce: bool,
}

impl Role {
    fn decode(state: &[u8]) -> Result<Self, Error> {
        borsh::from_slice(state).map_err(|_| Error::InvalidState)
    }

    fn response(&self) -> Response {
        Response::set_state(borsh::to_vec(self).unwrap())
    }

    fn holder_account(&self) -> Result<AccountId, Error> {
        let holder = self.slot.holder().ok_or(Error::Renounced)?;
        if holder.account == AccountId::default() {
            return Err(Error::Unauthorized);
        }
        Ok(holder.account)
    }

    fn require_holder(&self, input: &ReceiveInput, authority: AccountId) -> Result<(), Error> {
        // Launchpad accepts an exact seat grant lent through another program for role actions.
        let seat = Actor::new(authority, input.receiver.program_account_id);
        if self.holder_account()? != authority || input.from != Some(seat) {
            return Err(Error::Unauthorized);
        }
        Ok(())
    }
}

/// Reads the current holder from role state. This does not authorize an action.
pub fn current_holder(state: &[u8]) -> Result<AccountId, Error> {
    Role::decode(state)?.holder_account()
}

fn forward(
    input: &ReceiveInput,
    program: AccountId,
    message: Vec<u8>,
    co_signer: Option<AccountId>,
) -> Result<Response, Error> {
    let consent = co_signer.map(|account| Actor::new(account, input.receiver.program_account_id));
    if !input.is_authorized() || consent.is_some_and(|actor| !input.grants.contains(&actor)) {
        return Err(Error::Unauthorized);
    }
    let mut call = SyncMessage::new(Actor::new(input.receiver.account_id, program), &());
    call.message = message;
    Ok(Response::keep_state().send(call.with_grants([input.receiver].into_iter().chain(consent))))
}

fn role_seat(input: &ReceiveInput) -> Result<AccountId, Error> {
    let seat = input.from.ok_or(Error::Unauthorized)?;
    if seat.program_account_id != input.receiver.program_account_id
        || seat == input.receiver
        || seat.account_id == AccountId::default()
        || !input.grants.contains(&seat)
    {
        return Err(Error::Unauthorized);
    }
    Ok(seat.account_id)
}

fn handover(input: &ReceiveInput, role: AccountId, message: Message) -> Result<Response, Error> {
    let target = Actor::new(role, input.receiver.program_account_id);
    if !input.is_authorized() || input.receiver == target {
        return Err(Error::Unauthorized);
    }
    Ok(Response::keep_state()
        .send(SyncMessage::new(target, &message).with_grants([input.receiver])))
}

pub fn handle(input: &ReceiveInput) -> Result<Response, Error> {
    let message: Message = borsh::from_slice(&input.message).map_err(|_| Error::InvalidMessage)?;
    let program = input.receiver.program_account_id;
    match message {
        Message::Forward { program, message } => forward(input, program, message, None),
        Message::ForwardWithConsent {
            program,
            co_signer,
            message,
        } => forward(input, program, message, Some(co_signer)),
        Message::Resolve => {
            let caller = input.from.ok_or(Error::Unauthorized)?;
            let authority = current_holder(&input.pre_state)?;
            Ok(Response::keep_state().send_sync(
                caller,
                &CurrentAuthority {
                    role: input.receiver.account_id,
                    authority,
                },
            ))
        }
        Message::Nominate { role, next } => handover(
            input,
            role,
            Message::RecordNomination {
                next,
                via: input.from.map(|sender| sender.program_account_id),
            },
        ),
        Message::RecordNomination { next, via } => {
            let caller = role_seat(input)?;
            let mut role = Role::decode(&input.pre_state)?;
            role.holder_account()?;
            role.slot
                .check(&caller, &via)
                .map_err(|_| Error::Unauthorized)?;
            role.slot
                .nominate((next != AccountId::default()).then_some(next))
                .map_err(|_| Error::Unauthorized)?;
            Ok(role.response())
        }
        Message::Accept { role, pda_seed } => handover(
            input,
            role,
            Message::RecordAcceptance {
                via: input.from.map(|sender| sender.program_account_id),
                pda_seed,
            },
        ),
        Message::RecordAcceptance { via, pda_seed } => {
            let account = role_seat(input)?;
            let mut role = Role::decode(&input.pre_state)?;
            role.holder_account()?;
            role.slot
                .accept(Holder { account, via }, pda_seed)
                .map_err(|_| Error::Unauthorized)?;
            Ok(role.response())
        }
        Message::Renounce { role } => {
            if !input.is_authorized() {
                return Err(Error::Unauthorized);
            }
            Ok(Response::keep_state().send_sync(
                Actor::new(role, program),
                &Message::Revoke {
                    authority: input.receiver.account_id,
                },
            ))
        }
        Message::Revoke { authority } => {
            let mut role = Role::decode(&input.pre_state)?;
            role.require_holder(input, authority)?;
            if !role.can_renounce {
                return Err(Error::Unauthorized);
            }
            role.slot.renounce(AuthoritySlot::Renounced);
            Ok(role.response())
        }
        Message::Bootstrap { authority } | Message::BootstrapTransferOnly { authority } => {
            if !input.is_authorized() || !input.grants.contains(&Actor::new(authority, program)) {
                return Err(Error::Unauthorized);
            }
            if !input.pre_state.is_empty() {
                return Err(Error::AlreadyInitialized);
            }
            if authority == AccountId::default() {
                return Err(Error::Unauthorized);
            }
            let mut slot = AuthoritySlot::Unset;
            slot.install(Holder {
                account: authority,
                via: None,
            })
            .map_err(|_| Error::AlreadyInitialized)?;
            Ok(Role {
                slot,
                can_renounce: matches!(message, Message::Bootstrap { .. }),
            }
            .response())
        }
        Message::Check { role, callback } => {
            if !input.is_authorized() {
                return Err(Error::Unauthorized);
            }
            Ok(Response::keep_state().send_sync(
                Actor::new(role, program),
                &Message::Assert {
                    authority: input.receiver.account_id,
                    callback,
                },
            ))
        }
        Message::Assert {
            authority,
            callback,
        } => {
            let role = Role::decode(&input.pre_state)?;
            role.require_holder(input, authority)?;
            Ok(Response::keep_state().send_sync(
                callback,
                &Authorized {
                    role: input.receiver.account_id,
                    authority,
                },
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_default_holder_in_stored_state_is_unauthorized() {
        let role = Role {
            slot: AuthoritySlot::held(Holder {
                account: AccountId::default(),
                via: None,
            }),
            can_renounce: false,
        };
        let state = borsh::to_vec(&role).unwrap();
        assert_eq!(current_holder(&state), Err(Error::Unauthorized));
    }
}
