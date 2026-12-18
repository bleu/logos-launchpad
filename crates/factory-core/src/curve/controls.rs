//! Authorized forwarding of curve controls.
use super::*;

pub(crate) fn begin_control(input: &ReceiveInput, command: Message) -> Result<Response, Error> {
    let mut state = FactoryState::decode(&input.pre_state)?;
    state.validate(input.receiver)?;
    if state.creation_stage != CreationStage::Active {
        return Err(Error::CreationPending);
    }
    let creator = match command {
        Message::SetPaused {
            emergency_authority,
            ..
        } => {
            state.pending = Some(Pending::pause(
                input,
                command,
                state.namespace,
                state.curve_program_id,
                emergency_authority,
            )?);
            return Ok(state.next());
        }
        Message::CloseSale { creator } => creator,
        _ => return Err(Error::InvalidMessage),
    };
    state.pending = Some(Pending {
        command,
        proof: true,
        reads: vec![],
        values: vec![],
    });
    Ok(state.response().send(
        SyncMessage::new(
            Actor::new(creator, AUTHORITY_PROGRAM_ACCOUNT_ID),
            &authority::Message::Check {
                role: state.creator_role_id,
                callback: input.receiver,
            },
        )
        .with_lent_grant(input),
    ))
}

pub(super) fn forward(state: &FactoryState, message: &curve_core::Message) -> Response {
    state.response().send(
        SyncMessage::new(Actor::new(state.pool_id, state.curve_program_id), message)
            .with_pda_seeds([compute_factory_seed(state.namespace, state.launch_salt)]),
    )
}
