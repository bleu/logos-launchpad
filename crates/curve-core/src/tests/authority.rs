use super::fixture::{FACTORY, HOLDER, NS, PROGRAM, call, handle, owner, pool_id, pool_state};
use crate::{Error, Message};
use lee_core::account::Actor;

#[test]
fn factory_pool_controls_require_the_exact_bound_owner_actor() {
    for message in [
        Message::ActivatePool { now: 1 },
        Message::SetPaused { paused: true },
        Message::WithdrawReserves { now: 42 },
    ] {
        let mut state = pool_state();
        state.funded = !matches!(message, Message::ActivatePool { .. });
        state.trade_control = crate::TradeControl::Running;
        let request = call(
            pool_id(),
            borsh::to_vec(&state).unwrap().into(),
            Some(Actor::new(owner(), FACTORY)),
            message,
        );
        for sender in [
            None,
            Some(Actor::new(owner(), PROGRAM)),
            Some(Actor::new(HOLDER, FACTORY)),
            Some(Actor::new(NS, crate::AUTHORITY_PROGRAM_ACCOUNT_ID)),
        ] {
            let mut wrong = request.clone();
            wrong.from = sender;
            wrong.grants.insert(wrong.receiver);
            assert!(matches!(handle(&wrong), Err(Error::Unauthorized)));
        }
        assert!(handle(&request).is_ok());
        state.owner_program.1 = [63; 32];
        let mut wrong = request;
        wrong.pre_state = borsh::to_vec(&state).unwrap().into();
        assert!(matches!(handle(&wrong), Err(Error::Unauthorized)));
    }
}
