//! Namespace changes require an authoritative role reply.
use crate::{
    AUTHORITY_PROGRAM_ACCOUNT_ID, Config, Error, MAX_FEE_BPS, Message, compute_admin_role,
    compute_config_pda,
};
use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use lez_compat_core::authority;

const ADMIN_COMMIT: [u8; 8] = *b"LZNSCMIT";

fn needs_commit(message: &Message) -> bool {
    matches!(
        message,
        Message::RenounceAdmin { .. } | Message::TransferAdmin { .. }
    )
}

fn role_grants<'a>(
    input: &'a ReceiveInput,
    authority: AccountId,
    message: &Message,
) -> impl Iterator<Item = Actor> + use<'a> {
    let candidate = match message {
        Message::TransferAdmin {
            new_admin,
            candidate: crate::AdminCandidate::Signer,
            ..
        } => Some(Actor::new(*new_admin, AUTHORITY_PROGRAM_ACCOUNT_ID)),
        _ => None,
    };
    [
        Some(Actor::new(authority, AUTHORITY_PROGRAM_ACCOUNT_ID)),
        candidate,
    ]
    .into_iter()
    .flatten()
    .filter(|actor| input.grants.contains(actor))
}

#[derive(BorshSerialize, BorshDeserialize)]
struct Pending {
    tag: [u8; 8],
    config: Config,
    authority: AccountId,
    message: Message,
    ready: bool,
}

impl Pending {
    fn response(&self) -> Response {
        Response::set_state(borsh::to_vec(self).unwrap())
    }
}

pub fn begin(input: &ReceiveInput, message: Message) -> Result<Response, Error> {
    let namespace = match message {
        Message::RenounceAdmin { namespace }
        | Message::TransferAdmin { namespace, .. }
        | Message::UpdateFee { namespace, .. }
        | Message::UpdateTreasury { namespace, .. } => namespace,
        _ => return Err(Error::InvalidMessage),
    };
    let program = input.receiver.program_account_id;
    let target = Actor::new(compute_config_pda(namespace, program), program);
    if input.receiver != target {
        let holder = Actor::new(input.receiver.account_id, AUTHORITY_PROGRAM_ACCOUNT_ID);
        let forwarded = input.from == Some(holder) && input.grants.contains(&holder);
        if !input.is_authorized() && !forwarded {
            return Err(Error::Unauthorized);
        }
        return Ok(Response::keep_state().send(
            SyncMessage::new(target, &message).with_grants(role_grants(
                input,
                input.receiver.account_id,
                &message,
            )),
        ));
    }
    let config = Config::decode(&input.pre_state)?;
    if config.namespace != namespace {
        return Err(Error::WrongAccount);
    }
    let sender = input.from.ok_or(Error::Unauthorized)?;
    if sender.program_account_id != program {
        return Err(Error::Unauthorized);
    }
    let authority = sender.account_id;
    let pending = Pending {
        tag: *b"LZNSPEND",
        config,
        authority,
        message,
        ready: false,
    };
    let mut response = pending.response().send(
        SyncMessage::new(
            Actor::new(authority, AUTHORITY_PROGRAM_ACCOUNT_ID),
            &authority::Message::Check {
                role: compute_admin_role(namespace, program),
                callback: input.receiver,
            },
        )
        .with_lent_grant(input),
    );
    if needs_commit(&pending.message) {
        response = response.send(
            SyncMessage::new(input.receiver, &ADMIN_COMMIT).with_grants(role_grants(
                input,
                authority,
                &pending.message,
            )),
        );
    }
    Ok(response)
}

pub fn resume(input: &ReceiveInput) -> Option<Result<Response, Error>> {
    if !input.pre_state.starts_with(b"LZNSPEND") {
        return None;
    }
    Some((|| {
        let mut pending: Pending =
            borsh::from_slice(&input.pre_state).map_err(|_| Error::InvalidState)?;
        let role = Actor::new(
            compute_admin_role(pending.config.namespace, input.receiver.program_account_id),
            AUTHORITY_PROGRAM_ACCOUNT_ID,
        );
        if pending.ready {
            if input.from != Some(input.receiver) || input.message != ADMIN_COMMIT {
                return Err(Error::Unauthorized);
            }
            if !needs_commit(&pending.message) {
                return Err(Error::InvalidState);
            }
        } else {
            authority::verify(input, role, pending.authority).map_err(|_| Error::Unauthorized)?;
            if needs_commit(&pending.message) {
                pending.ready = true;
                return Ok(pending.response());
            }
        }
        let holder = Actor::new(pending.authority, AUTHORITY_PROGRAM_ACCOUNT_ID);
        let grants = role_grants(input, pending.authority, &pending.message);
        let mut response = Response::keep_state();
        match pending.message {
            Message::UpdateFee {
                protocol_fee_bps, ..
            } => {
                if protocol_fee_bps >= u32::from(MAX_FEE_BPS) {
                    return Err(Error::InvalidFee);
                }
                pending.config.protocol_fee_bps = protocol_fee_bps as u16;
            }
            Message::UpdateTreasury { treasury, .. } => {
                if treasury == AccountId::default() {
                    return Err(Error::InvalidTreasury);
                }
                pending.config.treasury = treasury;
            }
            Message::RenounceAdmin { .. } => {
                response = response.send(
                    SyncMessage::new(
                        holder,
                        &authority::Message::Renounce {
                            role: role.account_id,
                        },
                    )
                    .with_lent_grant(input),
                );
            }
            Message::TransferAdmin {
                new_admin,
                candidate,
                ..
            } => {
                if new_admin == AccountId::default() {
                    return Err(Error::Unauthorized);
                }
                let message = match candidate {
                    crate::AdminCandidate::Signer => {
                        lez_compat_core::authority::Message::Transfer {
                            role: role.account_id,
                            successor: new_admin,
                        }
                    }
                    crate::AdminCandidate::Pda { program_id, seed } => {
                        if program_id == AccountId::default()
                            || AccountId::for_public_pda(
                                &program_id,
                                &lee_core::program::PdaSeed::new(seed),
                            ) != new_admin
                        {
                            return Err(Error::WrongAccount);
                        }
                        lez_compat_core::authority::Message::TransferPda {
                            role: role.account_id,
                            program: program_id,
                            seed: lee_core::program::PdaSeed::new(seed),
                        }
                    }
                };
                response = response.send(SyncMessage::new(holder, &message).with_grants(grants));
            }
            _ => return Err(Error::InvalidMessage),
        }
        response.post_state = Some(borsh::to_vec(&pending.config).unwrap().into());
        Ok(response)
    })())
}
