//! Test fixture: omit the mint grant reply or fail a distribution credit.
use curve_core::token_custody::{holding_address, token};
use lee_core::{
    account::AccountId,
    program::{ReceiveInput, Response},
};

const FAULT_RECIPIENT: AccountId = AccountId::new([181; 32]);

lee_core::actor_entrypoint!(raw handle);

fn handle(input: &ReceiveInput) -> Response {
    if input.from_own_program()
        && let Ok(token::Internal::IncreaseBalance { definition, amount }) =
            borsh::from_slice(&input.message)
        && input.receiver.account_id == holding_address(FAULT_RECIPIENT, definition)
        && amount != 0
    {
        panic!("distribution credit fault");
    }
    if !input.from_own_program()
        && let Ok(token::Message::LendInitialHoldingGrant { .. }) =
            borsh::from_slice(&input.message)
    {
        return Response::keep_state();
    }
    token_program::handle_message(input)
}
