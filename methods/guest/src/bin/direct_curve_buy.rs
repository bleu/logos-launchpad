use curve_core::{
    Message,
    token_custody::{holding_address, token, token_actor},
};
use lee_core::{
    account::Actor,
    program::{ReceiveInput, Response, SyncMessage},
};

lee_core::actor_entrypoint!(raw handle);

fn handle(input: &ReceiveInput) -> Response {
    assert!(input.from.is_none());
    let (pool, buy): (Actor, Message) = borsh::from_slice(&input.message).expect("expected a buy");
    let Message::PrivateBuy {
        collateral,
        payment,
        ..
    } = &buy
    else {
        panic!("expected a private buy");
    };
    let source = token_actor(input.receiver.account_id);
    assert!(input.grants.contains(&source));
    let debit = token::Message::Transfer {
        to: holding_address(pool.account_id, *collateral),
        amount: *payment,
    };
    // The pool trusts this guest to send the fixed debit before the trade.
    Response::keep_state()
        .send(SyncMessage::new(source, &debit).with_grants([source]))
        .send(SyncMessage::new(pool, &buy))
}
