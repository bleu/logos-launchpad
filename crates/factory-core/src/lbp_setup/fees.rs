use super::*;

pub(crate) fn begin_fee_collection(
    input: &ReceiveInput,
    mut state: LbpLaunchState,
    command: Message,
) -> Result<Response, Error> {
    state.validate_factory(input.receiver)?;
    let Message::CollectFees {
        namespace,
        namespace_program,
        ..
    } = &command
    else {
        return Err(Error::InvalidMessage);
    };
    if state.namespace != *namespace || state.namespace_program_id != *namespace_program {
        return Err(Error::WrongAccount);
    }
    if state.creation_stage != LbpCreationStage::Complete {
        return Err(Error::CreationPending);
    }
    state.pending = Some(fee_collection::pool_read(
        command,
        Actor::new(state.pool_id, state.lbp_program_id),
        &lbp_core::Message::ReadState,
    ));
    Ok(state.next())
}
